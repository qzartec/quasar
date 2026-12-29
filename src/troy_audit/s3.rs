//! S3 and S3-compatible storage backend for QUASAR's embedded Troy Disk Auditor.
//!
//! Implements:
//! - [`S3ScanDriver`]: prefix-sharded parallel flat `ListObjectsV2` streaming scanner with
//!   virtual directory synthesis, zero-byte `dir/` marker merging, `x-amz-bucket-region`
//!   redirect handling, `503 SlowDown` / `429` exponential backoff with dynamic concurrency
//!   reduction (`8 -> 4 -> 2`), `GLACIER` / `DEEP_ARCHIVE` -> `NodeFlags::CLOUD_ONLY`,
//!   and cooperative `stop_and_show_partial`.
//! - [`S3StorageBackend`]: `StorageOpsBackend` with server-side `CopyObject` (<= 5 GiB) and
//!   parallel multipart `UploadPartCopy` (> 5 GiB, 64 MiB parts), non-seeking streaming
//!   Multipart Upload (16 MiB parts, up to 4 concurrent, guaranteed `AbortMultipartUpload`
//!   on cancel/error), batch `DeleteObjects` (up to 1,000 keys/request checking per-key
//!   `Errors`), bucket-root protection, `HeadObject` move verification, and 16 KiB Range
//!   Quick Preview.

#![allow(dead_code)]

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use aws_sdk_s3::config::{BehaviorVersion, Credentials, Region};
use aws_sdk_s3::error::{ProvideErrorMetadata, SdkError};
use aws_sdk_s3::primitives::ByteStream;
use aws_sdk_s3::types::{
    CompletedMultipartUpload, CompletedPart, Delete, ObjectIdentifier, ObjectStorageClass,
};
use aws_sdk_s3::Client;
use tokio::sync::Semaphore;
use troy_platform::{
    BackupSourceItem, DeleteBatchReport, DeleteMode, ServerSideTransferOutcome, StorageOpsBackend,
    StorageWalkEntry, StorageWriteStream, TargetVerification, PREVIEW_HEAD_BYTES,
};
use troy_scanner::{
    CancellationToken, ScanDriver, ScanError, ScanSink, StreamScanEntry, StreamScanMetadata,
};
use troy_ui::RemoteDirEntry;

use crate::troy_audit::types::{AuditAuthInput, AuditProtocol, QuasarEndpoint, RevealRequest};

/// Default initial parallel prefix-listing concurrency (`8 -> 4 -> 2` on throttling).
pub const S3_INITIAL_SCAN_CONCURRENCY: usize = 8;
/// Minimum parallel scan concurrency after repeated `503 SlowDown` / `429` responses.
pub const S3_MIN_SCAN_CONCURRENCY: usize = 2;
/// Maximum keys per `ListObjectsV2` page.
const S3_MAX_LIST_KEYS: i32 = 1000;
/// Maximum keys per `DeleteObjects` batch request.
pub const S3_DELETE_BATCH_MAX: usize = 1000;
/// S3 single `CopyObject` upper limit (5 GiB). Objects larger than this use multipart `UploadPartCopy`.
pub const S3_SINGLE_COPY_LIMIT: u64 = 5 * 1024 * 1024 * 1024;
/// Default part size for multipart `UploadPartCopy` (64 MiB).
pub const S3_MULTIPART_COPY_PART_SIZE: u64 = 64 * 1024 * 1024;
/// Default part size for streaming `UploadPart` (16 MiB).
pub const S3_MULTIPART_UPLOAD_PART_SIZE: usize = 16 * 1024 * 1024;
/// Maximum concurrent `UploadPart` / `UploadPartCopy` tasks.
pub const S3_MAX_UPLOAD_CONCURRENCY: usize = 4;
/// Maximum retries on `503 SlowDown` / `429` / transient errors per S3 request.
const S3_MAX_THROTTLE_RETRIES: usize = 5;

/// Optional host callback invoked when the user triggers Reveal on an S3 object/prefix.
pub type S3RevealHandler = Arc<dyn Fn(RevealRequest) -> Result<(), String> + Send + Sync>;

/// Configuration for [`S3ScanDriver`] and [`S3StorageBackend`].
#[derive(Clone)]
pub struct S3AuditConfig {
    pub profile_name: String,
    pub endpoint_url: Option<String>,
    pub region: String,
    pub bucket: String,
    pub prefix: String,
    pub force_path_style: bool,
    pub auth: AuditAuthInput,
    pub initial_concurrency: usize,
    pub min_concurrency: usize,
    pub backoff_base_ms: u64,
    pub multipart_part_size: usize,
    pub multipart_upload_concurrency: usize,
    pub multipart_copy_threshold: u64,
    pub multipart_copy_part_size: u64,
    pub allow_region_redirect: bool,
    pub disable_sdk_retries: bool,
}

impl S3AuditConfig {
    /// Constructs a production-default [`S3AuditConfig`] from a [`QuasarEndpoint::S3`].
    pub fn from_endpoint(endpoint: &QuasarEndpoint, auth: AuditAuthInput) -> Result<Self> {
        match endpoint {
            QuasarEndpoint::S3 {
                profile_name,
                endpoint_url,
                region,
                bucket,
                prefix,
                force_path_style,
            } => {
                anyhow::ensure!(!bucket.trim().is_empty(), "S3 bucket name cannot be empty");
                let normalized_region = if region.trim().is_empty() {
                    "us-east-1".to_string()
                } else {
                    region.trim().to_string()
                };
                Ok(Self {
                    profile_name: profile_name.clone(),
                    endpoint_url: endpoint_url.clone(),
                    region: normalized_region,
                    bucket: bucket.trim().to_string(),
                    prefix: normalize_s3_prefix(prefix),
                    force_path_style: *force_path_style,
                    auth,
                    initial_concurrency: S3_INITIAL_SCAN_CONCURRENCY,
                    min_concurrency: S3_MIN_SCAN_CONCURRENCY,
                    backoff_base_ms: 150,
                    multipart_part_size: S3_MULTIPART_UPLOAD_PART_SIZE,
                    multipart_upload_concurrency: S3_MAX_UPLOAD_CONCURRENCY,
                    multipart_copy_threshold: S3_SINGLE_COPY_LIMIT,
                    multipart_copy_part_size: S3_MULTIPART_COPY_PART_SIZE,
                    allow_region_redirect: endpoint_url.is_none(),
                    disable_sdk_retries: false,
                })
            }
            other => anyhow::bail!(
                "S3AuditConfig requires QuasarEndpoint::S3, got {}",
                other.protocol().badge()
            ),
        }
    }

    /// Reconstructs the corresponding [`QuasarEndpoint::S3`].
    #[must_use]
    pub fn to_endpoint(&self) -> QuasarEndpoint {
        QuasarEndpoint::S3 {
            profile_name: self.profile_name.clone(),
            endpoint_url: self.endpoint_url.clone(),
            region: self.region.clone(),
            bucket: self.bucket.clone(),
            prefix: self.prefix.clone(),
            force_path_style: self.force_path_style,
        }
    }

    fn credentials(&self) -> Credentials {
        match &self.auth {
            AuditAuthInput::S3Keys {
                access_key_id,
                secret_access_key,
                session_token,
            } => Credentials::new(
                access_key_id.clone(),
                secret_access_key.as_str().to_owned(),
                session_token.as_ref().map(|t| t.as_str().to_owned()),
                None,
                "quasar-troy-s3",
            ),
            _ => Credentials::new("", "", None, None, "quasar-troy-s3-anon"),
        }
    }

    fn build_client(&self, region: &str) -> Result<(Client, Option<crate::network_proxy::HttpBridge>)> {
        let custom_endpoint = self
            .endpoint_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let is_loopback = custom_endpoint.is_some_and(is_loopback_url);
        let uses_proxy = !is_loopback
            && crate::network_proxy::connection_uses_proxy_for_s3(
                custom_endpoint.unwrap_or(""),
                region,
                &self.bucket,
            );
        let bridge = if uses_proxy {
            Some(crate::network_proxy::HttpBridge::start()?)
        } else {
            None
        };

        let mut config_builder = aws_sdk_s3::Config::builder()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new(region.to_owned()))
            .credentials_provider(self.credentials())
            .force_path_style(self.force_path_style);

        if !is_loopback {
            let proxy = match &bridge {
                Some(bridge) => aws_smithy_http_client::proxy::ProxyConfig::all(bridge.url())
                    .map_err(|e| anyhow::anyhow!("Invalid S3 proxy configuration: {e}"))?,
                None => aws_smithy_http_client::proxy::ProxyConfig::disabled(),
            };
            let http = aws_smithy_http_client::Builder::new().build_with_connector_fn(
                move |settings, _runtime| {
                    let mut connector =
                        aws_smithy_http_client::Connector::builder().proxy_config(proxy.clone());
                    if let Some(settings) = settings {
                        connector = connector.connector_settings(settings.clone());
                    }
                    connector
                        .tls_provider(aws_smithy_http_client::tls::Provider::Rustls(
                            aws_smithy_http_client::tls::rustls_provider::CryptoMode::AwsLc,
                        ))
                        .build()
                },
            );
            config_builder = config_builder.http_client(http);
        }

        if let Some(endpoint) = custom_endpoint {
            config_builder = config_builder.endpoint_url(endpoint.to_owned());
        }
        if self.disable_sdk_retries {
            config_builder =
                config_builder.retry_config(aws_sdk_s3::config::retry::RetryConfig::disabled());
        }
        Ok((Client::from_conf(config_builder.build()), bridge))
    }
}

fn is_loopback_url(url_str: &str) -> bool {
    url::Url::parse(url_str)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .is_some_and(|h| {
            h.eq_ignore_ascii_case("localhost") || h == "127.0.0.1" || h == "::1" || h == "[::1]"
        })
}

/// Adaptive throttling controller for S3 requests (`8 -> 4 -> 2` concurrency step-down on `503`/`429`).
pub struct S3ThrottleController {
    concurrency: AtomicUsize,
    min_concurrency: usize,
    throttle_events: AtomicU64,
    backoff_base_ms: u64,
}

impl S3ThrottleController {
    #[must_use]
    pub fn new(initial: usize, min: usize, backoff_base_ms: u64) -> Self {
        let min_c = min.max(1);
        let init_c = initial.max(min_c);
        Self {
            concurrency: AtomicUsize::new(init_c),
            min_concurrency: min_c,
            throttle_events: AtomicU64::new(0),
            backoff_base_ms: backoff_base_ms.max(1),
        }
    }

    /// Current allowed concurrent worker count.
    #[must_use]
    pub fn current_concurrency(&self) -> usize {
        self.concurrency.load(Ordering::Acquire)
    }

    /// Total number of `503 SlowDown` / `429` throttle events observed.
    #[must_use]
    pub fn throttle_events(&self) -> u64 {
        self.throttle_events.load(Ordering::Acquire)
    }

    /// Records a throttle response, halves concurrency (`8 -> 4 -> 2`), and returns the
    /// jittered exponential backoff delay for retry `attempt`.
    pub fn record_throttle(&self, attempt: usize) -> Duration {
        self.throttle_events.fetch_add(1, Ordering::AcqRel);
        let mut cur = self.concurrency.load(Ordering::Acquire);
        loop {
            let next = (cur / 2).max(self.min_concurrency);
            if next == cur {
                break;
            }
            match self.concurrency.compare_exchange(
                cur,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(actual) => cur = actual,
            }
        }
        let exp = self
            .backoff_base_ms
            .saturating_mul(1u64 << attempt.min(5));
        let jitter_range = (self.backoff_base_ms / 2).max(1);
        let jitter = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::from(d.subsec_nanos()) % jitter_range);
        Duration::from_millis(exp.saturating_add(jitter))
    }
}

/// Normalizes an S3 prefix: forward slashes, no leading `/`, trailing `/` when non-empty.
#[must_use]
pub fn normalize_s3_prefix(raw: &str) -> String {
    let cleaned = raw.replace('\\', "/");
    let trimmed = cleaned.trim().trim_matches('/');
    if trimmed.is_empty() {
        String::new()
    } else {
        format!("{trimmed}/")
    }
}

/// Normalizes an S3 object key from a `Path` (stripping leading `/`, optional `s3://<bucket>/`
/// or `<bucket>/` prefix, and backslashes).
#[must_use]
pub fn normalize_s3_key(bucket: &str, path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let mut s = raw.trim();
    if let Some(rest) = s.strip_prefix("s3://") {
        s = rest;
        if !bucket.is_empty() {
            if let Some(after_bucket) = s.strip_prefix(bucket) {
                if after_bucket.is_empty() || after_bucket.starts_with('/') {
                    s = after_bucket;
                }
            }
        }
    }
    s = s.trim_start_matches('/');
    if !bucket.is_empty() {
        let bucket_slash = format!("{bucket}/");
        if let Some(after_bucket) = s.strip_prefix(&bucket_slash) {
            s = after_bucket;
        } else if s == bucket {
            return String::new();
        }
    }
    s.to_string()
}

/// Percent-encodes an S3 key for `x-amz-copy-source`, preserving `/` separators.
#[must_use]
pub fn encode_s3_copy_source_key(key: &str) -> String {
    let mut out = String::with_capacity(key.len() + 16);
    for byte in key.as_bytes() {
        match *byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                out.push(*byte as char);
            }
            b => {
                use std::fmt::Write as _;
                let _ = write!(&mut out, "%{b:02X}");
            }
        }
    }
    out
}

/// Returns `true` for offline/archive S3 storage class names (`GLACIER`, `DEEP_ARCHIVE`).
#[must_use]
pub fn is_archive_storage_class_name(name: Option<&str>) -> bool {
    matches!(
        name.map(|s| s.to_ascii_uppercase()).as_deref(),
        Some("GLACIER" | "DEEP_ARCHIVE")
    )
}

/// Returns `true` for offline/archive S3 storage classes that require restore before download.
#[must_use]
pub fn is_archive_storage_class(class: Option<&ObjectStorageClass>) -> bool {
    match class {
        Some(ObjectStorageClass::Glacier | ObjectStorageClass::DeepArchive) => true,
        Some(other) => is_archive_storage_class_name(Some(other.as_str())),
        None => false,
    }
}

fn sdk_status<E>(err: &SdkError<E>) -> Option<u16> {
    err.raw_response().map(|r| r.status().as_u16())
}

fn extract_redirect_region<E>(err: &SdkError<E>) -> Option<String> {
    if !matches!(sdk_status(err), Some(301 | 307 | 400)) {
        return None;
    }
    err.raw_response()?
        .headers()
        .get("x-amz-bucket-region")
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .map(str::to_owned)
}

fn is_throttle_error<E: ProvideErrorMetadata>(err: &SdkError<E>) -> bool {
    if matches!(sdk_status(err), Some(429 | 503)) {
        return true;
    }
    err.as_service_error()
        .and_then(|s| s.code())
        .is_some_and(|code| {
            code.eq_ignore_ascii_case("SlowDown")
                || code.eq_ignore_ascii_case("Throttling")
                || code.eq_ignore_ascii_case("ThrottlingException")
                || code.eq_ignore_ascii_case("RequestLimitExceeded")
        })
}

fn is_retryable_s3_error<E: ProvideErrorMetadata>(err: &SdkError<E>) -> bool {
    if is_throttle_error(err) {
        return true;
    }
    if matches!(sdk_status(err), Some(429 | 500 | 502 | 503 | 504)) {
        return true;
    }
    matches!(
        err,
        SdkError::TimeoutError(_) | SdkError::DispatchFailure(_) | SdkError::ResponseError(_)
    )
}

fn is_access_denied_error<E: ProvideErrorMetadata>(err: &SdkError<E>) -> bool {
    sdk_status(err) == Some(403)
        || err
            .as_service_error()
            .and_then(|s| s.code())
            .is_some_and(|c| c.eq_ignore_ascii_case("AccessDenied"))
}

fn s3_retry_delay(attempt: usize) -> Duration {
    const BASE_MS: [u64; 4] = [0, 300, 1_000, 3_000];
    let base = BASE_MS[attempt.min(BASE_MS.len() - 1)];
    if base == 0 {
        return Duration::ZERO;
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0u128, |d| d.as_nanos()) as u64;
    let jitter = nanos % (base / 4).max(1);
    Duration::from_millis(base.saturating_add(jitter))
}

fn sdk_error_to_io_error<E: ProvideErrorMetadata + std::fmt::Display>(err: &SdkError<E>) -> io::Error {
    let msg = format_sdk_error(err);
    let kind = if is_not_found_error(err) {
        io::ErrorKind::NotFound
    } else if is_access_denied_error(err) {
        io::ErrorKind::PermissionDenied
    } else if matches!(err, SdkError::TimeoutError(_)) {
        io::ErrorKind::TimedOut
    } else if is_retryable_s3_error(err) {
        io::ErrorKind::ConnectionReset
    } else {
        io::ErrorKind::Other
    };
    io::Error::new(kind, msg)
}

fn is_not_found_error<E: ProvideErrorMetadata>(err: &SdkError<E>) -> bool {
    sdk_status(err) == Some(404)
        || err
            .as_service_error()
            .and_then(|s| s.code())
            .is_some_and(|c| c.eq_ignore_ascii_case("NotFound") || c.eq_ignore_ascii_case("NoSuchKey"))
}

fn format_sdk_error<E: ProvideErrorMetadata + std::fmt::Display>(err: &SdkError<E>) -> String {
    let mut parts = Vec::new();
    if let Some(status) = sdk_status(err) {
        parts.push(format!("HTTP {status}"));
    }
    if let Some(svc) = err.as_service_error() {
        if let Some(code) = svc.code() {
            parts.push(code.to_string());
        }
        if let Some(msg) = svc.message() {
            parts.push(msg.to_string());
        }
    }
    if parts.is_empty() {
        err.to_string()
    } else {
        parts.join(": ")
    }
}

/// Process-wide cache of `x-amz-bucket-region` redirects keyed by `(normalized_endpoint, bucket)`
/// so follow-up scans, storage backends, and Backup browse operations skip repeat 301 redirects.
static S3_RESOLVED_REGION_CACHE: OnceLock<Mutex<HashMap<(String, String), String>>> =
    OnceLock::new();

fn s3_region_cache_key(config: &S3AuditConfig) -> (String, String) {
    let endpoint = config
        .endpoint_url
        .as_deref()
        .unwrap_or("")
        .trim()
        .trim_end_matches('/')
        .to_ascii_lowercase();
    (endpoint, config.bucket.clone())
}

fn lookup_cached_s3_region(config: &S3AuditConfig) -> Option<String> {
    let cache = S3_RESOLVED_REGION_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    cache
        .lock()
        .ok()
        .and_then(|g| g.get(&s3_region_cache_key(config)).cloned())
}

fn store_cached_s3_region(config: &S3AuditConfig, region: &str) {
    let trimmed = region.trim();
    if trimmed.is_empty() {
        return;
    }
    let cache = S3_RESOLVED_REGION_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(mut g) = cache.lock() {
        if g.len() >= 128 && !g.contains_key(&s3_region_cache_key(config)) {
            g.clear();
        }
        g.insert(s3_region_cache_key(config), trimmed.to_owned());
    }
}

/// Shared hot-swappable S3 client state supporting automatic `x-amz-bucket-region` redirect.
struct ManagedS3Client {
    config: S3AuditConfig,
    inner: Mutex<Option<(String, Client, Option<crate::network_proxy::HttpBridge>)>>,
    resolved_region: Mutex<String>,
}

impl ManagedS3Client {
    fn new(config: S3AuditConfig) -> Self {
        let initial_region = if config.allow_region_redirect {
            lookup_cached_s3_region(&config).unwrap_or_else(|| config.region.clone())
        } else {
            config.region.clone()
        };
        Self {
            config,
            inner: Mutex::new(None),
            resolved_region: Mutex::new(initial_region),
        }
    }

    fn current_region(&self) -> String {
        self.resolved_region
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn client(&self) -> Result<Client> {
        let region = self.current_region();
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((cur_reg, client, _)) = guard.as_ref() {
            if cur_reg == &region {
                return Ok(client.clone());
            }
        }
        let (client, bridge) = self.config.build_client(&region)?;
        *guard = Some((region, client.clone(), bridge));
        Ok(client)
    }

    fn switch_region(&self, new_region: &str) -> Result<Client> {
        store_cached_s3_region(&self.config, new_region);
        let mut reg_guard = self
            .resolved_region
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *reg_guard = new_region.to_owned();
        drop(reg_guard);
        self.client()
    }

    async fn call_with_region_redirect<T, E, F, Fut>(
        &self,
        mut op: F,
    ) -> io::Result<Result<T, SdkError<E>>>
    where
        F: FnMut(Client) -> Fut,
        Fut: std::future::Future<Output = Result<T, SdkError<E>>>,
    {
        let mut redirected = false;
        loop {
            let client = self
                .client()
                .map_err(|e| io::Error::other(e.to_string()))?;
            match op(client).await {
                Ok(out) => return Ok(Ok(out)),
                Err(err) => {
                    if self.config.allow_region_redirect && !redirected {
                        if let Some(new_region) = extract_redirect_region(&err) {
                            redirected = true;
                            self.switch_region(&new_region)
                                .map_err(|e| io::Error::other(e.to_string()))?;
                            continue;
                        }
                    }
                    return Ok(Err(err));
                }
            }
        }
    }

    async fn call_with_retry_and_redirect<T, E, F, Fut>(
        &self,
        mut op: F,
    ) -> io::Result<Result<T, SdkError<E>>>
    where
        E: ProvideErrorMetadata,
        F: FnMut(Client) -> Fut,
        Fut: std::future::Future<Output = Result<T, SdkError<E>>>,
    {
        let mut redirected = false;
        let mut attempt = 0usize;
        loop {
            let client = self
                .client()
                .map_err(|e| io::Error::other(e.to_string()))?;
            match op(client).await {
                Ok(out) => return Ok(Ok(out)),
                Err(err) => {
                    if self.config.allow_region_redirect && !redirected {
                        if let Some(new_region) = extract_redirect_region(&err) {
                            redirected = true;
                            self.switch_region(&new_region)
                                .map_err(|e| io::Error::other(e.to_string()))?;
                            continue;
                        }
                    }
                    if is_retryable_s3_error(&err) && attempt < 4 {
                        let delay = s3_retry_delay(attempt);
                        attempt += 1;
                        if !delay.is_zero() {
                            tokio::time::sleep(delay).await;
                        }
                        continue;
                    }
                    return Ok(Err(err));
                }
            }
        }
    }
}

/// Shared process-wide Tokio runtime for all Troy S3 scans, storage ops, and Backup browsing
/// (eliminates spawning/destroying 4 OS worker threads on every S3 scan or folder click).
fn shared_s3_runtime() -> io::Result<Arc<tokio::runtime::Runtime>> {
    static RUNTIME: OnceLock<std::result::Result<Arc<tokio::runtime::Runtime>, String>> =
        OnceLock::new();
    match RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .thread_name("quasar-troy-s3")
            .build()
            .map(Arc::new)
            .map_err(|e| e.to_string())
    }) {
        Ok(rt) => Ok(Arc::clone(rt)),
        Err(msg) => Err(io::Error::other(msg.clone())),
    }
}

/// Prefix-sharded parallel flat `ListObjectsV2` [`ScanDriver`] for S3-compatible buckets.
pub struct S3ScanDriver {
    config: S3AuditConfig,
    throttle: Arc<S3ThrottleController>,
    resolved_region: Arc<Mutex<String>>,
    shared_managed: Option<Arc<ManagedS3Client>>,
}

impl S3ScanDriver {
    /// Creates a new [`S3ScanDriver`] with the provided [`S3AuditConfig`].
    #[must_use]
    pub fn new(config: S3AuditConfig) -> Self {
        let throttle = Arc::new(S3ThrottleController::new(
            config.initial_concurrency,
            config.min_concurrency,
            config.backoff_base_ms,
        ));
        let initial_region = if config.allow_region_redirect {
            lookup_cached_s3_region(&config).unwrap_or_else(|| config.region.clone())
        } else {
            config.region.clone()
        };
        let resolved_region = Arc::new(Mutex::new(initial_region));
        Self {
            config,
            throttle,
            resolved_region,
            shared_managed: None,
        }
    }

    /// Exposes the adaptive throttling controller (telemetry & tests).
    #[must_use]
    pub fn throttle_controller(&self) -> &Arc<S3ThrottleController> {
        &self.throttle
    }

    /// Returns the active region (reflecting any `x-amz-bucket-region` redirect observed).
    #[must_use]
    pub fn resolved_region(&self) -> String {
        self.resolved_region
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn object_to_stream_entry(
        start_prefix: &str,
        key: &str,
        size: u64,
        storage_class: Option<&ObjectStorageClass>,
    ) -> Option<StreamScanEntry> {
        let rel = key.strip_prefix(start_prefix).unwrap_or(key);
        let trimmed = rel.trim_start_matches('/');
        if trimmed.is_empty() {
            return None;
        }
        // Merge zero-byte directory marker objects (`folder/`) cleanly into virtual directories.
        if key.ends_with('/') && size == 0 {
            let dir_rel = trimmed.trim_end_matches('/');
            if dir_rel.is_empty() {
                return None;
            }
            return Some(StreamScanEntry::dir(dir_rel));
        }
        let mut entry = StreamScanEntry::file(trimmed, size, size);
        entry.is_cloud_only = is_archive_storage_class(storage_class);
        Some(entry)
    }
}

async fn send_list_objects_v2(
    managed: &ManagedS3Client,
    throttle: &S3ThrottleController,
    bucket: &str,
    prefix: &str,
    delimiter: Option<&str>,
    continuation_token: Option<&str>,
    cancel: &CancellationToken,
) -> Result<aws_sdk_s3::operation::list_objects_v2::ListObjectsV2Output, ScanError> {
    let mut attempt = 0usize;
    let mut redirected = false;
    loop {
        if cancel.is_stopping() {
            return Err(ScanError::Cancelled);
        }
        let client = managed.client().map_err(|e| ScanError::Io {
            path: PathBuf::from(format!("s3://{bucket}/{prefix}")),
            message: e.to_string(),
        })?;
        let mut req = client
            .list_objects_v2()
            .bucket(bucket)
            .prefix(prefix)
            .max_keys(S3_MAX_LIST_KEYS);
        if let Some(d) = delimiter {
            req = req.delimiter(d);
        }
        if let Some(tok) = continuation_token {
            req = req.continuation_token(tok);
        }
        match req.send().await {
            Ok(output) => return Ok(output),
            Err(err) => {
                if managed.config.allow_region_redirect && !redirected {
                    if let Some(new_region) = extract_redirect_region(&err) {
                        redirected = true;
                        managed.switch_region(&new_region).map_err(|e| ScanError::Io {
                            path: PathBuf::from(format!("s3://{bucket}/{prefix}")),
                            message: e.to_string(),
                        })?;
                        continue;
                    }
                }
                if is_retryable_s3_error(&err) && attempt < S3_MAX_THROTTLE_RETRIES {
                    let delay = if is_throttle_error(&err) {
                        throttle.record_throttle(attempt)
                    } else {
                        s3_retry_delay(attempt)
                    };
                    attempt += 1;
                    if !delay.is_zero() {
                        tokio::time::sleep(delay).await;
                    }
                    continue;
                }
                if is_access_denied_error(&err) {
                    return Err(ScanError::AccessDenied {
                        path: PathBuf::from(format!("s3://{bucket}/{prefix}")),
                    });
                }
                return Err(ScanError::Io {
                    path: PathBuf::from(format!("s3://{bucket}/{prefix}")),
                    message: format_sdk_error(&err),
                });
            }
        }
    }
}

impl ScanDriver for S3ScanDriver {
    fn driver_name(&self) -> &str {
        "S3-parallel"
    }

    fn scan_stream(
        &self,
        root: &Path,
        cancel: &CancellationToken,
        sink: &mut dyn ScanSink,
    ) -> Result<(), ScanError> {
        let root_str = root.to_string_lossy();
        let start_prefix = if self.config.prefix.is_empty() {
            let derived = normalize_s3_key(&self.config.bucket, root);
            if derived.is_empty() || root_str == "/" {
                String::new()
            } else {
                normalize_s3_prefix(&derived)
            }
        } else {
            self.config.prefix.clone()
        };

        sink.set_metadata(StreamScanMetadata {
            protocol_mode: "S3-parallel".to_string(),
            volume_stats: None,
            is_admin: false,
            logical_size_only: true,
        });
        sink.report_current_path(&format!("s3://{}/{}", self.config.bucket, start_prefix));

        let runtime = shared_s3_runtime().map_err(|e| ScanError::Io {
            path: root.to_path_buf(),
            message: format!("failed to start S3 async runtime: {e}"),
        })?;
        let managed = self
            .shared_managed
            .as_ref()
            .map(Arc::clone)
            .unwrap_or_else(|| Arc::new(ManagedS3Client::new(self.config.clone())));
        let bucket = self.config.bucket.clone();
        let throttle = Arc::clone(&self.throttle);

        // Step 1: Shallow `Delimiter="/"` probe to discover top-level `CommonPrefixes`
        // and emit direct child objects immediately.
        let mut common_prefixes: Vec<String> = Vec::new();
        let mut seen_prefixes: HashSet<String> = HashSet::new();
        let mut token: Option<String> = None;

        loop {
            if cancel.is_stopping() || sink.is_stopping() {
                return Err(ScanError::Cancelled);
            }
            let page = runtime.block_on(send_list_objects_v2(
                &managed,
                &throttle,
                &bucket,
                &start_prefix,
                Some("/"),
                token.as_deref(),
                cancel,
            ))?;

            let mut batch = Vec::new();
            for obj in page.contents() {
                let Some(key) = obj.key() else {
                    continue;
                };
                let size = obj.size().unwrap_or(0).max(0) as u64;
                if let Some(entry) =
                    Self::object_to_stream_entry(&start_prefix, key, size, obj.storage_class())
                {
                    batch.push(entry);
                }
            }
            if !batch.is_empty() {
                sink.push_batch(&batch)?;
            }

            for cp in page.common_prefixes() {
                if let Some(p) = cp.prefix() {
                    if !p.is_empty() && seen_prefixes.insert(p.to_owned()) {
                        common_prefixes.push(p.to_owned());
                        let rel = p
                            .strip_prefix(&start_prefix)
                            .unwrap_or(p)
                            .trim_matches('/');
                        if !rel.is_empty() {
                            sink.push_entry(StreamScanEntry::dir(rel))?;
                        }
                    }
                }
            }

            if page.is_truncated() == Some(true) {
                token = page.next_continuation_token().map(str::to_owned);
                if token.is_none() {
                    break;
                }
            } else {
                break;
            }
        }

        // Sync resolved region after initial probe.
        {
            let mut rr = self
                .resolved_region
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *rr = managed.current_region();
        }

        if common_prefixes.is_empty() {
            return Ok(());
        }

        enum S3WorkerMsg {
            Batch(Vec<StreamScanEntry>),
            AccessDenied(PathBuf),
            Fatal(ScanError),
        }

        let queue = Arc::new(Mutex::new(VecDeque::from(common_prefixes)));
        let (batch_tx, batch_rx) = mpsc::sync_channel::<S3WorkerMsg>(32);
        let worker_count = self.config.initial_concurrency.clamp(1, 8);
        let active_workers = Arc::new(AtomicUsize::new(0));
        let stop_flag = Arc::new(AtomicBool::new(false));

        let managed_rt = Arc::clone(&managed);
        let throttle_rt = Arc::clone(&throttle);
        let bucket_rt = bucket.clone();
        let start_prefix_rt = start_prefix.clone();
        let stop_rt = Arc::clone(&stop_flag);
        let cancel_rt = cancel.clone();

        let coordinator = runtime.spawn(async move {
            let mut handles = Vec::with_capacity(worker_count);
            for worker_idx in 0..worker_count {
                let q = Arc::clone(&queue);
                let tx = batch_tx.clone();
                let m = Arc::clone(&managed_rt);
                let th = Arc::clone(&throttle_rt);
                let b = bucket_rt.clone();
                let sp = start_prefix_rt.clone();
                let stop = Arc::clone(&stop_rt);
                let active = Arc::clone(&active_workers);
                let c = cancel_rt.clone();

                handles.push(tokio::spawn(async move {
                    loop {
                        if stop.load(Ordering::Acquire) || c.is_stopping() {
                            break;
                        }
                        // Respect dynamic concurrency reduction (`8 -> 4 -> 2`) on throttling.
                        let limit = th.current_concurrency();
                        if worker_idx >= limit && active.load(Ordering::Acquire) >= limit {
                            tokio::time::sleep(Duration::from_millis(10)).await;
                            let has_more = !q.lock().unwrap_or_else(|e| e.into_inner()).is_empty();
                            if !has_more {
                                break;
                            }
                            continue;
                        }

                        let next_prefix = {
                            let mut guard = q.lock().unwrap_or_else(|e| e.into_inner());
                            guard.pop_front()
                        };
                        let Some(shard_prefix) = next_prefix else {
                            break;
                        };

                        active.fetch_add(1, Ordering::AcqRel);
                        let mut shard_token: Option<String> = None;
                        let shard_res: Result<(), ScanError> = async {
                            loop {
                                if stop.load(Ordering::Acquire) || c.is_stopping() {
                                    return Err(ScanError::Cancelled);
                                }
                                let page = send_list_objects_v2(
                                    &m,
                                    &th,
                                    &b,
                                    &shard_prefix,
                                    None,
                                    shard_token.as_deref(),
                                    &c,
                                )
                                .await?;

                                let mut batch = Vec::with_capacity(page.contents().len());
                                for obj in page.contents() {
                                    let Some(key) = obj.key() else {
                                        continue;
                                    };
                                    let size = obj.size().unwrap_or(0).max(0) as u64;
                                    if let Some(entry) = S3ScanDriver::object_to_stream_entry(
                                        &sp,
                                        key,
                                        size,
                                        obj.storage_class(),
                                    ) {
                                        batch.push(entry);
                                    }
                                }
                                if !batch.is_empty() && tx.send(S3WorkerMsg::Batch(batch)).is_err() {
                                    return Err(ScanError::Cancelled);
                                }

                                if page.is_truncated() == Some(true) {
                                    shard_token =
                                        page.next_continuation_token().map(str::to_owned);
                                    if shard_token.is_none() {
                                        break;
                                    }
                                } else {
                                    break;
                                }
                            }
                            Ok(())
                        }
                        .await;
                        active.fetch_sub(1, Ordering::AcqRel);

                        if let Err(err) = shard_res {
                            match err {
                                ScanError::Cancelled => break,
                                ScanError::AccessDenied { path } => {
                                    if tx.send(S3WorkerMsg::AccessDenied(path)).is_err() {
                                        break;
                                    }
                                    continue;
                                }
                                other => {
                                    let _ = tx.send(S3WorkerMsg::Fatal(other));
                                    stop.store(true, Ordering::Release);
                                    break;
                                }
                            }
                        }
                    }
                }));
            }
            drop(batch_tx);
            for h in handles {
                let _ = h.await;
            }
        });

        let mut scan_err: Option<ScanError> = None;
        loop {
            if cancel.is_stopping() || sink.is_stopping() {
                stop_flag.store(true, Ordering::Release);
                scan_err = Some(ScanError::Cancelled);
                break;
            }
            match batch_rx.recv_timeout(Duration::from_millis(25)) {
                Ok(S3WorkerMsg::Batch(batch)) => {
                    if let Err(err) = sink.push_batch(&batch) {
                        stop_flag.store(true, Ordering::Release);
                        scan_err = Some(err);
                        break;
                    }
                }
                Ok(S3WorkerMsg::AccessDenied(path)) => {
                    sink.report_access_denied(path);
                }
                Ok(S3WorkerMsg::Fatal(err)) => {
                    stop_flag.store(true, Ordering::Release);
                    scan_err = Some(err);
                    break;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        drop(batch_rx);
        if cancel.is_stopping() || sink.is_stopping() {
            coordinator.abort();
        } else {
            let _ = runtime.block_on(coordinator);
        }

        // Update resolved region if any worker encountered a redirect.
        {
            let mut rr = self
                .resolved_region
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *rr = managed.current_region();
        }

        if let Some(err) = scan_err {
            return Err(err);
        }
        if cancel.is_stopping() || sink.is_stopping() {
            return Err(ScanError::Cancelled);
        }
        Ok(())
    }
}

/// Non-seeking streaming reader over an S3 `GetObject` body via bounded channel.
struct S3ChannelReader {
    rx: mpsc::Receiver<io::Result<Vec<u8>>>,
    current: Vec<u8>,
    offset: usize,
    eof: bool,
}

impl Read for S3ChannelReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.eof {
            return Ok(0);
        }
        loop {
            if self.offset < self.current.len() {
                let avail = &self.current[self.offset..];
                let take = avail.len().min(buf.len());
                buf[..take].copy_from_slice(&avail[..take]);
                self.offset += take;
                return Ok(take);
            }
            match self.rx.recv_timeout(Duration::from_secs(30)) {
                Ok(Ok(chunk)) => {
                    if chunk.is_empty() {
                        continue;
                    }
                    self.current = chunk;
                    self.offset = 0;
                }
                Ok(Err(err)) => {
                    self.eof = true;
                    return Err(err);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    self.eof = true;
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "S3 GetObject stream stalled for 30s",
                    ));
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    self.eof = true;
                    return Ok(0);
                }
            }
        }
    }
}

/// Non-seeking streaming S3 Multipart Upload writer (`16 MiB` parts, up to 4 concurrent,
/// single `PutObject` for small objects `<= part_size`, guaranteed `AbortMultipartUpload`
/// on cancel, error, or un-committed `Drop`).
pub struct S3MultipartWriteStream {
    runtime: Arc<tokio::runtime::Runtime>,
    managed: Arc<ManagedS3Client>,
    bucket: String,
    key: String,
    part_size: usize,
    concurrency_sem: Arc<Semaphore>,
    buffer: Vec<u8>,
    upload_id: Option<String>,
    next_part_number: i32,
    in_flight: Vec<tokio::task::JoinHandle<io::Result<(i32, String)>>>,
    completed_parts: BTreeMap<i32, String>,
    finalized: bool,
}

impl S3MultipartWriteStream {
    fn new(
        runtime: Arc<tokio::runtime::Runtime>,
        managed: Arc<ManagedS3Client>,
        bucket: String,
        key: String,
        part_size: usize,
        max_concurrency: usize,
    ) -> Self {
        Self {
            runtime,
            managed,
            bucket,
            key,
            part_size: part_size.max(1024),
            concurrency_sem: Arc::new(Semaphore::new(max_concurrency.clamp(1, 8))),
            buffer: Vec::with_capacity(part_size.min(1024 * 1024)),
            upload_id: None,
            next_part_number: 1,
            in_flight: Vec::new(),
            completed_parts: BTreeMap::new(),
            finalized: false,
        }
    }

    fn ensure_multipart_started(&mut self) -> io::Result<String> {
        if let Some(ref id) = self.upload_id {
            return Ok(id.clone());
        }
        let managed = Arc::clone(&self.managed);
        let bucket = self.bucket.clone();
        let key = self.key.clone();
        let upload_id = self.runtime.block_on(async move {
            let out = managed
                .call_with_retry_and_redirect(|client| {
                    let b = bucket.clone();
                    let k = key.clone();
                    async move { client.create_multipart_upload().bucket(&b).key(&k).send().await }
                })
                .await?
                .map_err(|e| sdk_error_to_io_error(&e))?;
            out.upload_id()
                .map(str::to_owned)
                .ok_or_else(|| io::Error::other("S3 CreateMultipartUpload returned no UploadId"))
        })?;
        self.upload_id = Some(upload_id.clone());
        Ok(upload_id)
    }

    fn dispatch_part(&mut self, bytes: Vec<u8>) -> io::Result<()> {
        let upload_id = self.ensure_multipart_started()?;
        let part_number = self.next_part_number;
        self.next_part_number = self
            .next_part_number
            .checked_add(1)
            .ok_or_else(|| io::Error::other("S3 multipart part count overflow"))?;

        self.reap_finished_parts()?;

        let permit = self
            .runtime
            .block_on(Arc::clone(&self.concurrency_sem).acquire_owned())
            .map_err(|_| io::Error::other("S3 upload concurrency semaphore closed"))?;
        let managed = Arc::clone(&self.managed);
        let bucket = self.bucket.clone();
        let key = self.key.clone();

        let handle = self.runtime.spawn(async move {
            let _permit = permit;
            let res = managed
                .call_with_retry_and_redirect(|client| {
                    let b = bucket.clone();
                    let k = key.clone();
                    let uid = upload_id.clone();
                    let body = ByteStream::from(bytes.clone());
                    async move {
                        client
                            .upload_part()
                            .bucket(&b)
                            .key(&k)
                            .upload_id(&uid)
                            .part_number(part_number)
                            .body(body)
                            .send()
                            .await
                    }
                })
                .await?
                .map_err(|e| sdk_error_to_io_error(&e))?;
            let etag = res
                .e_tag()
                .map(str::to_owned)
                .unwrap_or_else(|| format!("\"part-{part_number}\""));
            Ok((part_number, etag))
        });
        self.in_flight.push(handle);
        Ok(())
    }

    fn reap_finished_parts(&mut self) -> io::Result<()> {
        let mut remaining = Vec::with_capacity(self.in_flight.len());
        for handle in self.in_flight.drain(..) {
            if handle.is_finished() {
                let res = self
                    .runtime
                    .block_on(handle)
                    .map_err(|e| io::Error::other(format!("upload task join error: {e}")))??;
                self.completed_parts.insert(res.0, res.1);
            } else {
                remaining.push(handle);
            }
        }
        self.in_flight = remaining;
        Ok(())
    }

    fn abort_upload_if_started(&mut self) {
        for handle in self.in_flight.drain(..) {
            handle.abort();
        }
        if let Some(upload_id) = self.upload_id.take() {
            if let Ok(client) = self.managed.client() {
                let bucket = self.bucket.clone();
                let key = self.key.clone();
                let _ = self.runtime.block_on(async move {
                    let _ = client
                        .abort_multipart_upload()
                        .bucket(&bucket)
                        .key(&key)
                        .upload_id(&upload_id)
                        .send()
                        .await;
                });
            }
        }
    }
}

impl Write for S3MultipartWriteStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.finalized {
            return Err(io::Error::other("S3 write stream already finalized"));
        }
        let mut slice = buf;
        while !slice.is_empty() {
            let space = self.part_size.saturating_sub(self.buffer.len());
            let take = slice.len().min(space);
            self.buffer.extend_from_slice(&slice[..take]);
            slice = &slice[take..];
            if self.buffer.len() >= self.part_size {
                let part = std::mem::take(&mut self.buffer);
                if let Err(err) = self.dispatch_part(part) {
                    self.abort_upload_if_started();
                    self.finalized = true;
                    return Err(err);
                }
            }
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.reap_finished_parts()
    }
}

impl StorageWriteStream for S3MultipartWriteStream {
    fn commit(mut self: Box<Self>) -> io::Result<()> {
        if self.finalized {
            return Ok(());
        }
        self.finalized = true;

        if self.upload_id.is_none() {
            let payload = std::mem::take(&mut self.buffer);
            let managed = Arc::clone(&self.managed);
            let bucket = self.bucket.clone();
            let key = self.key.clone();
            return self.runtime.block_on(async move {
                managed
                    .call_with_retry_and_redirect(|client| {
                        let b = bucket.clone();
                        let k = key.clone();
                        let body = ByteStream::from(payload.clone());
                        async move { client.put_object().bucket(&b).key(&k).body(body).send().await }
                    })
                    .await?
                    .map_err(|e| sdk_error_to_io_error(&e))?;
                Ok(())
            });
        }

        // Multipart completion path: flush trailing part, await all parts, CompleteMultipartUpload.
        if !self.buffer.is_empty() {
            let tail = std::mem::take(&mut self.buffer);
            if let Err(err) = self.dispatch_part(tail) {
                self.abort_upload_if_started();
                return Err(err);
            }
        }

        let handles = std::mem::take(&mut self.in_flight);
        for handle in handles {
            match self.runtime.block_on(handle) {
                Ok(Ok((part_num, etag))) => {
                    self.completed_parts.insert(part_num, etag);
                }
                Ok(Err(err)) => {
                    self.abort_upload_if_started();
                    return Err(err);
                }
                Err(join_err) => {
                    self.abort_upload_if_started();
                    return Err(io::Error::other(format!("upload part task failed: {join_err}")));
                }
            }
        }

        let Some(upload_id) = self.upload_id.clone() else {
            return Err(io::Error::other("missing S3 multipart upload_id"));
        };
        let parts: Vec<CompletedPart> = self
            .completed_parts
            .iter()
            .map(|(&num, etag)| {
                CompletedPart::builder()
                    .part_number(num)
                    .e_tag(etag.clone())
                    .build()
            })
            .collect();
        let completed = CompletedMultipartUpload::builder()
            .set_parts(Some(parts))
            .build();
        let managed = Arc::clone(&self.managed);
        let bucket = self.bucket.clone();
        let key = self.key.clone();

        let res = self.runtime.block_on(async move {
            managed
                .call_with_retry_and_redirect(|client| {
                    let b = bucket.clone();
                    let k = key.clone();
                    let uid = upload_id.clone();
                    let comp = completed.clone();
                    async move {
                        client
                            .complete_multipart_upload()
                            .bucket(&b)
                            .key(&k)
                            .upload_id(&uid)
                            .multipart_upload(comp)
                            .send()
                            .await
                    }
                })
                .await?
                .map_err(|e| sdk_error_to_io_error(&e))
        });
        match res {
            Ok(_) => {
                self.upload_id = None;
                Ok(())
            }
            Err(err) => {
                self.abort_upload_if_started();
                Err(err)
            }
        }
    }

    fn abort(mut self: Box<Self>) -> io::Result<()> {
        self.finalized = true;
        self.buffer.clear();
        self.abort_upload_if_started();
        Ok(())
    }
}

impl Drop for S3MultipartWriteStream {
    fn drop(&mut self) {
        if !self.finalized {
            self.finalized = true;
            self.abort_upload_if_started();
        }
    }
}

/// S3 [`StorageOpsBackend`] implementation supporting streaming Copy, ZIP64 upload,
/// server-side `CopyObject` / multipart `UploadPartCopy`, verified Move, batch `DeleteObjects`,
/// bucket-root protection, and 16 KiB Range preview.
pub struct S3StorageBackend {
    label: String,
    config: S3AuditConfig,
    runtime: Arc<tokio::runtime::Runtime>,
    managed: Arc<ManagedS3Client>,
    throttle: Arc<S3ThrottleController>,
    reveal_handler: Option<S3RevealHandler>,
}

impl S3StorageBackend {
    /// Creates a new [`S3StorageBackend`] for `config` sharing the process-wide Tokio runtime.
    pub fn new(config: S3AuditConfig, reveal_handler: Option<S3RevealHandler>) -> io::Result<Self> {
        let runtime = shared_s3_runtime()?;
        let label = format!("S3: {}", config.bucket);
        let throttle = Arc::new(S3ThrottleController::new(
            config.initial_concurrency,
            config.min_concurrency,
            config.backoff_base_ms,
        ));
        let managed = Arc::new(ManagedS3Client::new(config.clone()));
        Ok(Self {
            label,
            config,
            runtime,
            managed,
            throttle,
            reveal_handler,
        })
    }

    /// Creates an [`S3ScanDriver`] sharing this backend's warm HTTP keep-alive client,
    /// adaptive throttle controller, and resolved bucket region for `prefix`.
    #[must_use]
    pub fn create_scan_driver(&self, prefix: &str) -> S3ScanDriver {
        let mut cfg = self.config.clone();
        cfg.prefix = normalize_s3_prefix(prefix);
        S3ScanDriver {
            config: cfg,
            throttle: Arc::clone(&self.throttle),
            resolved_region: Arc::new(Mutex::new(self.managed.current_region())),
            shared_managed: Some(Arc::clone(&self.managed)),
        }
    }

    /// Returns the underlying [`S3AuditConfig`].
    #[must_use]
    pub fn config(&self) -> &S3AuditConfig {
        &self.config
    }

    /// Lists immediate child prefixes (`Delimiter="/"`) under `prefix` for non-blocking
    /// subfolder browsing in `QuasarDestinationPicker`.
    pub fn browse_prefixes(&self, prefix: &str) -> Result<Vec<RemoteDirEntry>, String> {
        let norm_prefix = normalize_s3_prefix(prefix);
        let cancel = CancellationToken::new();
        let mut out = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let page = self
                .runtime
                .block_on(send_list_objects_v2(
                    &self.managed,
                    &self.throttle,
                    &self.config.bucket,
                    &norm_prefix,
                    Some("/"),
                    token.as_deref(),
                    &cancel,
                ))
                .map_err(|e| e.to_string())?;
            for cp in page.common_prefixes() {
                if let Some(full) = cp.prefix() {
                    let name = full
                        .strip_prefix(&norm_prefix)
                        .unwrap_or(full)
                        .trim_matches('/')
                        .to_string();
                    if !name.is_empty() {
                        out.push(RemoteDirEntry {
                            name,
                            full_path: full.to_owned(),
                            is_dir: true,
                        });
                    }
                }
            }
            if page.is_truncated() == Some(true) {
                token = page.next_continuation_token().map(str::to_owned);
                if token.is_none() {
                    break;
                }
            } else {
                break;
            }
        }
        Ok(out)
    }

    fn head_object(
        &self,
        key: &str,
    ) -> io::Result<Option<(u64, Option<String>, Option<aws_sdk_s3::types::StorageClass>)>> {
        let managed = Arc::clone(&self.managed);
        let bucket = self.config.bucket.clone();
        let key_owned = key.to_owned();
        self.runtime.block_on(async move {
            match managed
                .call_with_region_redirect(|client| {
                    let b = bucket.clone();
                    let k = key_owned.clone();
                    async move { client.head_object().bucket(&b).key(&k).send().await }
                })
                .await?
            {
                Ok(out) => {
                    let size = out.content_length().unwrap_or(0).max(0) as u64;
                    let etag = out.e_tag().map(str::to_owned);
                    let sc = out.storage_class().cloned();
                    Ok(Some((size, etag, sc)))
                }
                Err(err) if is_not_found_error(&err) => Ok(None),
                Err(err) => Err(io::Error::other(format_sdk_error(&err))),
            }
        })
    }

    fn server_side_copy_single(&self, src_key: &str, dst_key: &str) -> io::Result<()> {
        let managed = Arc::clone(&self.managed);
        let bucket = self.config.bucket.clone();
        let copy_source = format!(
            "{}/{}",
            self.config.bucket,
            encode_s3_copy_source_key(src_key)
        );
        let dst = dst_key.to_owned();
        self.runtime.block_on(async move {
            managed
                .call_with_region_redirect(|client| {
                    let b = bucket.clone();
                    let d = dst.clone();
                    let cs = copy_source.clone();
                    async move {
                        client
                            .copy_object()
                            .bucket(&b)
                            .key(&d)
                            .copy_source(&cs)
                            .send()
                            .await
                    }
                })
                .await?
                .map_err(|e| io::Error::other(format_sdk_error(&e)))?;
            Ok(())
        })
    }

    fn server_side_copy_multipart(
        &self,
        src_key: &str,
        dst_key: &str,
        total_size: u64,
    ) -> io::Result<()> {
        let managed = Arc::clone(&self.managed);
        let bucket = self.config.bucket.clone();
        let dst = dst_key.to_owned();
        let copy_source = format!(
            "{}/{}",
            self.config.bucket,
            encode_s3_copy_source_key(src_key)
        );
        let part_size = self.config.multipart_copy_part_size.max(1024);
        let max_conc = self.config.multipart_upload_concurrency.clamp(1, 8);

        self.runtime.block_on(async move {
            let create = managed
                .call_with_region_redirect(|client| {
                    let b = bucket.clone();
                    let d = dst.clone();
                    async move {
                        client
                            .create_multipart_upload()
                            .bucket(&b)
                            .key(&d)
                            .send()
                            .await
                    }
                })
                .await?
                .map_err(|e| io::Error::other(format_sdk_error(&e)))?;
            let client = managed
                .client()
                .map_err(|e| io::Error::other(e.to_string()))?;
            let upload_id = create
                .upload_id()
                .map(str::to_owned)
                .ok_or_else(|| io::Error::other("CreateMultipartUpload returned no UploadId"))?;

            let sem = Arc::new(Semaphore::new(max_conc));
            let mut handles = Vec::new();
            let mut offset = 0u64;
            let mut part_num = 1i32;

            while offset < total_size {
                let end = (offset.saturating_add(part_size) - 1).min(total_size - 1);
                let range_header = format!("bytes={offset}-{end}");
                let permit = Arc::clone(&sem)
                    .acquire_owned()
                    .await
                    .map_err(|_| io::Error::other("multipart copy semaphore closed"))?;
                let c = client.clone();
                let b = bucket.clone();
                let d = dst.clone();
                let cs = copy_source.clone();
                let uid = upload_id.clone();
                let pn = part_num;

                handles.push(tokio::spawn(async move {
                    let _permit = permit;
                    let res = c
                        .upload_part_copy()
                        .bucket(&b)
                        .key(&d)
                        .upload_id(&uid)
                        .part_number(pn)
                        .copy_source(&cs)
                        .copy_source_range(&range_header)
                        .send()
                        .await
                        .map_err(|e| io::Error::other(format_sdk_error(&e)))?;
                    let etag = res
                        .copy_part_result()
                        .and_then(|r| r.e_tag())
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("\"copy-part-{pn}\""));
                    Ok::<(i32, String), io::Error>((pn, etag))
                }));

                offset = end.saturating_add(1);
                part_num = part_num
                    .checked_add(1)
                    .ok_or_else(|| io::Error::other("S3 multipart copy part count overflow"))?;
            }

            let mut parts_map = BTreeMap::new();
            let mut first_err: Option<io::Error> = None;
            for h in handles {
                match h.await {
                    Ok(Ok((pn, etag))) => {
                        parts_map.insert(pn, etag);
                    }
                    Ok(Err(e)) => {
                        if first_err.is_none() {
                            first_err = Some(e);
                        }
                    }
                    Err(e) => {
                        if first_err.is_none() {
                            first_err = Some(io::Error::other(format!("copy task panicked: {e}")));
                        }
                    }
                }
            }

            if let Some(err) = first_err {
                let _ = client
                    .abort_multipart_upload()
                    .bucket(&bucket)
                    .key(&dst)
                    .upload_id(&upload_id)
                    .send()
                    .await;
                return Err(err);
            }

            let parts: Vec<CompletedPart> = parts_map
                .into_iter()
                .map(|(pn, etag)| CompletedPart::builder().part_number(pn).e_tag(etag).build())
                .collect();
            let completed = CompletedMultipartUpload::builder()
                .set_parts(Some(parts))
                .build();
            if let Err(err) = client
                .complete_multipart_upload()
                .bucket(&bucket)
                .key(&dst)
                .upload_id(&upload_id)
                .multipart_upload(completed)
                .send()
                .await
            {
                let _ = client
                    .abort_multipart_upload()
                    .bucket(&bucket)
                    .key(&dst)
                    .upload_id(&upload_id)
                    .send()
                    .await;
                return Err(io::Error::other(format_sdk_error(&err)));
            }
            Ok(())
        })
    }

    fn delete_single_key(&self, key: &str) -> io::Result<()> {
        let managed = Arc::clone(&self.managed);
        let bucket = self.config.bucket.clone();
        let key_owned = key.to_owned();
        self.runtime.block_on(async move {
            managed
                .call_with_region_redirect(|client| {
                    let b = bucket.clone();
                    let k = key_owned.clone();
                    async move { client.delete_object().bucket(&b).key(&k).send().await }
                })
                .await?
                .map_err(|e| io::Error::other(format_sdk_error(&e)))?;
            Ok(())
        })
    }

    fn list_keys_under_prefix(&self, prefix: &str) -> io::Result<Vec<(String, u64)>> {
        let cancel = CancellationToken::new();
        let mut keys = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let page = self
                .runtime
                .block_on(send_list_objects_v2(
                    &self.managed,
                    &self.throttle,
                    &self.config.bucket,
                    prefix,
                    None,
                    token.as_deref(),
                    &cancel,
                ))
                .map_err(|e| io::Error::other(e.to_string()))?;
            for obj in page.contents() {
                if let Some(k) = obj.key() {
                    let sz = obj.size().unwrap_or(0).max(0) as u64;
                    keys.push((k.to_owned(), sz));
                }
            }
            if page.is_truncated() == Some(true) {
                token = page.next_continuation_token().map(str::to_owned);
                if token.is_none() {
                    break;
                }
            } else {
                break;
            }
        }
        Ok(keys)
    }
}

impl StorageOpsBackend for S3StorageBackend {
    fn backend_label(&self) -> &str {
        &self.label
    }

    fn probe_free_space(&self, _path: &Path) -> io::Result<Option<u64>> {
        Ok(None)
    }

    fn open_read(&self, path: &Path) -> io::Result<Box<dyn Read + Send>> {
        let key = normalize_s3_key(&self.config.bucket, path);
        if key.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "cannot read S3 bucket root as an object",
            ));
        }
        let managed = Arc::clone(&self.managed);
        let bucket = self.config.bucket.clone();
        let key_for_init = key.clone();
        let managed_for_init = Arc::clone(&managed);
        let bucket_for_init = bucket.clone();

        let (mut body, etag, content_length) = self.runtime.block_on(async move {
            let resp = managed_for_init
                .call_with_retry_and_redirect(|client| {
                    let b = bucket_for_init.clone();
                    let k = key_for_init.clone();
                    async move { client.get_object().bucket(&b).key(&k).send().await }
                })
                .await?
                .map_err(|e| sdk_error_to_io_error(&e))?;
            let etag = resp.e_tag().map(str::to_owned);
            let content_length = resp.content_length().and_then(|n| u64::try_from(n).ok());
            Ok::<_, io::Error>((resp.body, etag, content_length))
        })?;

        let (tx, rx) = mpsc::sync_channel::<io::Result<Vec<u8>>>(16);
        self.runtime.spawn(async move {
            let mut bytes_sent: u64 = 0;
            let mut resume_attempts: usize = 0;
            loop {
                let drop_reason: Option<String> = match body.try_next().await {
                    Ok(Some(bytes)) => {
                        bytes_sent = bytes_sent.saturating_add(bytes.len() as u64);
                        resume_attempts = 0;
                        if tx.send(Ok(bytes.to_vec())).is_err() {
                            break;
                        }
                        continue;
                    }
                    Ok(None) => {
                        if let Some(total) = content_length {
                            if bytes_sent < total {
                                Some(format!(
                                    "premature EOF at {bytes_sent}/{total} bytes"
                                ))
                            } else {
                                break;
                            }
                        } else {
                            break;
                        }
                    }
                    Err(err) => Some(err.to_string()),
                };

                let Some(reason) = drop_reason else {
                    break;
                };
                if resume_attempts >= 4 {
                    let _ = tx.send(Err(io::Error::new(
                        io::ErrorKind::ConnectionReset,
                        format!("S3 GetObject stream interrupted after {bytes_sent} bytes: {reason}"),
                    )));
                    break;
                }
                let delay = s3_retry_delay(resume_attempts);
                resume_attempts += 1;
                if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }

                let resume_res = managed
                    .call_with_retry_and_redirect(|client| {
                        let b = bucket.clone();
                        let k = key.clone();
                        let etag_c = etag.clone();
                        async move {
                            let mut req = client.get_object().bucket(&b).key(&k);
                            if bytes_sent > 0 {
                                req = req.range(format!("bytes={bytes_sent}-"));
                                if let Some(ref e) = etag_c {
                                    req = req.if_match(e);
                                }
                            }
                            req.send().await
                        }
                    })
                    .await;

                match resume_res {
                    Ok(Ok(resumed)) => {
                        body = resumed.body;
                    }
                    Ok(Err(sdk_err)) => {
                        if sdk_status(&sdk_err) == Some(412) {
                            let _ = tx.send(Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                format!(
                                    "S3 object changed during Range resume (ETag mismatch): {}",
                                    format_sdk_error(&sdk_err)
                                ),
                            )));
                        } else {
                            let _ = tx.send(Err(sdk_error_to_io_error(&sdk_err)));
                        }
                        break;
                    }
                    Err(io_err) => {
                        let _ = tx.send(Err(io_err));
                        break;
                    }
                }
            }
        });

        Ok(Box::new(S3ChannelReader {
            rx,
            current: Vec::new(),
            offset: 0,
            eof: false,
        }))
    }

    fn create_write_stream(
        &self,
        path: &Path,
        _expected_size: Option<u64>,
    ) -> io::Result<Box<dyn StorageWriteStream>> {
        let key = normalize_s3_key(&self.config.bucket, path);
        if key.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "cannot write to S3 bucket root without object key",
            ));
        }
        Ok(Box::new(S3MultipartWriteStream::new(
            Arc::clone(&self.runtime),
            Arc::clone(&self.managed),
            self.config.bucket.clone(),
            key,
            self.config.multipart_part_size,
            self.config.multipart_upload_concurrency,
        )))
    }

    fn mkdir_all(&self, _path: &Path) -> io::Result<()> {
        // S3 prefixes are virtual; creating empty directories requires no extra round-trips.
        Ok(())
    }

    fn verify_target(
        &self,
        path: &Path,
        _expected_size: Option<u64>,
    ) -> io::Result<TargetVerification> {
        let key = normalize_s3_key(&self.config.bucket, path);
        if key.is_empty() {
            return Ok(TargetVerification {
                exists: false,
                size_bytes: 0,
                checksum_or_etag: None,
            });
        }
        match self.head_object(&key)? {
            Some((size_bytes, checksum_or_etag, _)) => Ok(TargetVerification {
                exists: true,
                size_bytes,
                checksum_or_etag,
            }),
            None => Ok(TargetVerification {
                exists: false,
                size_bytes: 0,
                checksum_or_etag: None,
            }),
        }
    }

    fn try_server_side_copy_or_move(
        &self,
        src: &Path,
        dst: &Path,
        is_move: bool,
    ) -> io::Result<ServerSideTransferOutcome> {
        let src_key = normalize_s3_key(&self.config.bucket, src);
        let dst_key = normalize_s3_key(&self.config.bucket, dst);
        if src_key.is_empty() || dst_key.is_empty() {
            return Ok(ServerSideTransferOutcome::Unsupported);
        }
        if is_move {
            if let Err(reason) = self.is_protected_path(src) {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, reason));
            }
        }
        if src_key == dst_key {
            return Ok(ServerSideTransferOutcome::Completed);
        }

        let Some((src_size, _src_etag, storage_class)) = self.head_object(&src_key)? else {
            return Ok(ServerSideTransferOutcome::Unsupported);
        };
        if is_archive_storage_class_name(storage_class.as_ref().map(|c| c.as_str())) {
            return Err(io::Error::other(format!(
                "S3 object '{src_key}' is archived (GLACIER/DEEP_ARCHIVE) and must be restored first"
            )));
        }

        if src_size <= self.config.multipart_copy_threshold {
            self.server_side_copy_single(&src_key, &dst_key)?;
        } else {
            self.server_side_copy_multipart(&src_key, &dst_key, src_size)?;
        }

        if is_move {
            // Strictly verify destination via HeadObject (existence + size + ETag) BEFORE deleting source!
            let Some((dst_size, dst_etag, _)) = self.head_object(&dst_key)? else {
                return Err(io::Error::other(format!(
                    "S3 move verification failed: destination '{dst_key}' not found after copy"
                )));
            };
            if dst_size != src_size || dst_etag.is_none() {
                return Err(io::Error::other(format!(
                    "S3 move verification mismatch for '{dst_key}' (expected {src_size} bytes, got {dst_size})"
                )));
            }
            self.delete_single_key(&src_key)?;
        }

        Ok(ServerSideTransferOutcome::Completed)
    }

    fn delete_batch(&self, paths: &[(PathBuf, u64)], _mode: DeleteMode) -> DeleteBatchReport {
        let mut report = DeleteBatchReport::default();
        // Map every expanded S3 key back to its originating requested path + estimated bytes.
        let mut key_targets: Vec<(String, PathBuf, u64)> = Vec::new();
        let mut requested_paths: Vec<(PathBuf, u64)> = Vec::new();

        for (path, bytes) in paths {
            if let Err(reason) = self.is_protected_path(path) {
                report.failed.push((path.clone(), reason));
                continue;
            }
            let key = normalize_s3_key(&self.config.bucket, path);
            // Check whether key refers to a direct object or a prefix with children.
            let prefix_with_slash = if key.ends_with('/') {
                key.clone()
            } else {
                format!("{key}/")
            };
            let mut expanded = Vec::new();
            match self.head_object(&key) {
                Ok(Some((sz, _, _))) => expanded.push((key.clone(), sz)),
                Ok(None) => {}
                Err(err) => {
                    report.failed.push((path.clone(), err.to_string()));
                    continue;
                }
            }
            match self.list_keys_under_prefix(&prefix_with_slash) {
                Ok(nested) => {
                    for (nk, sz) in nested {
                        if nk != key {
                            expanded.push((nk, sz));
                        }
                    }
                }
                Err(err) => {
                    report.failed.push((path.clone(), err.to_string()));
                    continue;
                }
            }
            if expanded.is_empty() {
                // Still send exact key to DeleteObjects so server response is authoritative.
                expanded.push((key.clone(), *bytes));
            }
            requested_paths.push((path.clone(), *bytes));
            for (ek, sz) in expanded {
                key_targets.push((ek, path.clone(), sz));
            }
        }

        if key_targets.is_empty() {
            return report;
        }

        let mut failed_by_orig: BTreeMap<PathBuf, String> = BTreeMap::new();
        let mut freed_by_orig: BTreeMap<PathBuf, u64> = BTreeMap::new();

        for chunk in key_targets.chunks(S3_DELETE_BATCH_MAX) {
            let objects: Vec<ObjectIdentifier> = chunk
                .iter()
                .filter_map(|(k, _, _)| ObjectIdentifier::builder().key(k.clone()).build().ok())
                .collect();
            let delete_spec = match Delete::builder().set_objects(Some(objects)).quiet(false).build() {
                Ok(d) => d,
                Err(err) => {
                    for (_, orig, _) in chunk {
                        failed_by_orig
                            .entry(orig.clone())
                            .or_insert_with(|| err.to_string());
                    }
                    continue;
                }
            };
            let bucket = self.config.bucket.clone();
            let managed = Arc::clone(&self.managed);
            let res = self.runtime.block_on(async move {
                managed
                    .call_with_region_redirect(|client| {
                        let b = bucket.clone();
                        let spec = delete_spec.clone();
                        async move { client.delete_objects().bucket(&b).delete(spec).send().await }
                    })
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| format_sdk_error(&e))
            });
            match res {
                Ok(output) => {
                    let mut chunk_errors: BTreeMap<String, String> = BTreeMap::new();
                    for err in output.errors() {
                        if let Some(k) = err.key() {
                            let code = err.code().unwrap_or("Error");
                            let msg = err.message().unwrap_or("delete failed");
                            chunk_errors.insert(k.to_owned(), format!("{code}: {msg}"));
                        }
                    }
                    for (k, orig, sz) in chunk {
                        if let Some(msg) = chunk_errors.get(k) {
                            failed_by_orig
                                .entry(orig.clone())
                                .or_insert_with(|| msg.clone());
                        } else {
                            let entry = freed_by_orig.entry(orig.clone()).or_insert(0);
                            *entry = entry.saturating_add(*sz);
                        }
                    }
                }
                Err(err_msg) => {
                    for (_, orig, _) in chunk {
                        failed_by_orig
                            .entry(orig.clone())
                            .or_insert_with(|| err_msg.clone());
                    }
                }
            }
        }

        for (orig, fallback_bytes) in requested_paths {
            if let Some(err_msg) = failed_by_orig.remove(&orig) {
                report.failed.push((orig, err_msg));
            } else {
                let freed = freed_by_orig.get(&orig).copied().unwrap_or(fallback_bytes);
                report.succeeded.push(orig);
                report.total_freed_bytes = report.total_freed_bytes.saturating_add(freed);
            }
        }
        report
    }

    fn preview_head_16k(&self, path: &Path) -> io::Result<Vec<u8>> {
        let key = normalize_s3_key(&self.config.bucket, path);
        if key.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "cannot preview S3 bucket root",
            ));
        }
        let managed = Arc::clone(&self.managed);
        let bucket = self.config.bucket.clone();
        let range = format!("bytes=0-{}", PREVIEW_HEAD_BYTES - 1);
        self.runtime.block_on(async move {
            match managed
                .call_with_region_redirect(|client| {
                    let b = bucket.clone();
                    let k = key.clone();
                    let r = range.clone();
                    async move { client.get_object().bucket(&b).key(&k).range(&r).send().await }
                })
                .await?
            {
                Ok(resp) => {
                    let collected = resp
                        .body
                        .collect()
                        .await
                        .map_err(|e| io::Error::other(e.to_string()))?;
                    let mut bytes = collected.into_bytes().to_vec();
                    bytes.truncate(PREVIEW_HEAD_BYTES);
                    Ok(bytes)
                }
                Err(err) if sdk_status(&err) == Some(416) => {
                    // Empty 0-byte object returns 416 Range Not Satisfiable.
                    Ok(Vec::new())
                }
                Err(err) if is_not_found_error(&err) => {
                    Err(io::Error::new(io::ErrorKind::NotFound, format_sdk_error(&err)))
                }
                Err(err) => Err(io::Error::other(format_sdk_error(&err))),
            }
        })
    }

    fn reveal_in_host(&self, path: &Path) -> Result<(), String> {
        let key = normalize_s3_key(&self.config.bucket, path);
        let req = RevealRequest {
            protocol: AuditProtocol::S3,
            endpoint: self.config.to_endpoint(),
            path: path.to_path_buf(),
            remote_path: key,
        };
        match &self.reveal_handler {
            Some(handler) => handler(req),
            None => Err("No QUASAR S3 Browser reveal handler attached".to_string()),
        }
    }

    fn is_protected_path(&self, path: &Path) -> Result<(), String> {
        let key = normalize_s3_key(&self.config.bucket, path);
        if key.trim_matches('/').is_empty() {
            return Err(format!(
                "Protected S3 bucket root cannot be deleted or overwritten: s3://{}",
                self.config.bucket
            ));
        }
        Ok(())
    }

    fn walk_source(&self, source: &BackupSourceItem) -> io::Result<Vec<StorageWalkEntry>> {
        let key = normalize_s3_key(&self.config.bucket, &source.path);
        if !source.is_dir {
            let size = self
                .head_object(&key)?
                .map_or(source.allocated_bytes, |(sz, _, _)| sz);
            return Ok(vec![StorageWalkEntry {
                source_path: PathBuf::from(&key),
                relative_path: PathBuf::from(&source.name),
                size_bytes: size,
                is_dir: false,
            }]);
        }
        let prefix = normalize_s3_prefix(&key);
        let listed = self.list_keys_under_prefix(&prefix)?;
        let mut out = Vec::new();
        for (obj_key, sz) in listed {
            if obj_key.ends_with('/') && sz == 0 {
                continue;
            }
            let tail = obj_key.strip_prefix(&prefix).unwrap_or(&obj_key);
            if tail.is_empty() {
                continue;
            }
            let base_name = source.name.replace('\\', "/");
            let base_trimmed = base_name.trim_matches('/');
            let tail_clean = tail.replace('\\', "/");
            let tail_trimmed = tail_clean.trim_start_matches('/');
            let rel_path = if base_trimmed.is_empty() {
                PathBuf::from(tail_trimmed)
            } else {
                PathBuf::from(format!("{base_trimmed}/{tail_trimmed}"))
            };
            out.push(StorageWalkEntry {
                source_path: PathBuf::from(&obj_key),
                relative_path: rel_path,
                size_bytes: sz,
                is_dir: false,
            });
        }
        Ok(out)
    }
}


