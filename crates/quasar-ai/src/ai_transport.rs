use crate::ai_failure::{error_envelope, HttpInferenceFailure, InferenceFailure};
use anyhow::{bail, ensure, Result};
use reqwest::{header::HeaderMap, Method};
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use url::Url;

pub const STREAM_CHUNK_IDLE_TIMEOUT: Duration = Duration::from_secs(45);
pub const STREAM_SOFT_CAP: Duration = Duration::from_secs(900);
const HEADER_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug)]
struct ServiceHttpStatus(u16);
impl std::fmt::Display for ServiceHttpStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let status = self.0;
        f.write_str(&crate::tr_format!("msg.4679ca4a616668a3", status = status))
    }
}
impl std::error::Error for ServiceHttpStatus {}
pub(crate) fn direct_http_status(error: &anyhow::Error) -> Option<u16> {
    error.chain().find_map(|cause| {
        if let Some(value) = cause.downcast_ref::<ServiceHttpStatus>() {
            Some(value.0)
        } else if let Some(value) = cause.downcast_ref::<HttpInferenceFailure>() {
            Some(value.status)
        } else {
            None
        }
    })
}

fn parse_ceil_seconds(raw: &str) -> Option<u32> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') || trimmed.starts_with('+') {
        return None;
    }
    if trimmed.bytes().all(|byte| byte.is_ascii_digit()) {
        return trimmed.parse::<u32>().ok();
    }
    let secs = trimmed.parse::<f64>().ok()?;
    if !secs.is_finite() || secs < 0.0 || secs > u32::MAX as f64 {
        return None;
    }
    let ceiled = secs.ceil();
    if ceiled > u32::MAX as f64 {
        return None;
    }
    Some(ceiled as u32)
}

fn parse_ceil_millis_to_seconds(raw: &str) -> Option<u32> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') || trimmed.starts_with('+') {
        return None;
    }
    if trimmed.bytes().all(|byte| byte.is_ascii_digit()) {
        let ms = trimmed.parse::<u64>().ok()?;
        return u32::try_from(ms.saturating_add(999) / 1000).ok();
    }
    let ms = trimmed.parse::<f64>().ok()?;
    if !ms.is_finite() || ms < 0.0 {
        return None;
    }
    let secs = (ms / 1000.0).ceil();
    if !secs.is_finite() || secs > u32::MAX as f64 {
        return None;
    }
    Some(secs as u32)
}

fn parse_go_duration_seconds(raw: &str) -> Option<u32> {
    let mut rest = raw.trim();
    if rest.is_empty() {
        return None;
    }
    let mut total_secs = 0.0_f64;
    let mut matched = false;
    while !rest.is_empty() {
        let num_end = rest
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(rest.len());
        if num_end == 0 {
            return None;
        }
        let num_str = &rest[..num_end];
        let val = num_str.parse::<f64>().ok()?;
        if !val.is_finite() || val < 0.0 {
            return None;
        }
        rest = &rest[num_end..];
        let unit_end = rest
            .find(|c: char| c.is_ascii_digit() || c == '.')
            .unwrap_or(rest.len());
        let unit = &rest[..unit_end];
        let factor = match unit {
            "ms" => 0.001,
            "s" => 1.0,
            "m" => 60.0,
            "h" => 3600.0,
            _ => return None,
        };
        total_secs += val * factor;
        matched = true;
        rest = &rest[unit_end..];
    }
    if !matched || !total_secs.is_finite() || total_secs > u32::MAX as f64 {
        return None;
    }
    let ceiled = total_secs.ceil();
    if ceiled > u32::MAX as f64 {
        return None;
    }
    Some(ceiled as u32)
}

fn retry_after_seconds_at(
    value: &reqwest::header::HeaderValue,
    now: chrono::DateTime<chrono::Utc>,
) -> Option<u32> {
    let text = value.to_str().ok()?.trim();
    if let Some(secs) = parse_ceil_seconds(text) {
        return Some(secs);
    }
    if let Ok(until) = chrono::DateTime::parse_from_rfc2822(text) {
        let remaining = until.signed_duration_since(now);
        let millis = remaining.num_milliseconds().max(0);
        return u32::try_from(millis.saturating_add(999) / 1000).ok();
    }
    if let Ok(until) = chrono::DateTime::parse_from_rfc3339(text) {
        let remaining = until.signed_duration_since(now);
        let millis = remaining.num_milliseconds().max(0);
        return u32::try_from(millis.saturating_add(999) / 1000).ok();
    }
    None
}

#[allow(dead_code)]
fn retry_after_seconds(value: &reqwest::header::HeaderValue) -> Option<u32> {
    retry_after_seconds_at(value, chrono::Utc::now())
}

fn parse_ratelimit_reset_value(
    value: &reqwest::header::HeaderValue,
    now: chrono::DateTime<chrono::Utc>,
) -> Option<u32> {
    let text = value.to_str().ok()?.trim();
    if text.is_empty() {
        return None;
    }
    if let Some(secs) = parse_go_duration_seconds(text) {
        return Some(secs);
    }
    if text.bytes().all(|b| b.is_ascii_digit()) {
        let raw = text.parse::<u64>().ok()?;
        if raw >= 1_000_000_000 {
            let now_secs = u64::try_from(now.timestamp().max(0)).ok()?;
            return u32::try_from(raw.saturating_sub(now_secs)).ok();
        }
        return u32::try_from(raw).ok();
    }
    parse_ceil_seconds(text)
}

pub(crate) fn parse_retry_after_headers_at(
    headers: &HeaderMap,
    now: chrono::DateTime<chrono::Utc>,
) -> Option<u32> {
    if let Some(value) = headers.get(reqwest::header::RETRY_AFTER) {
        if let Some(secs) = retry_after_seconds_at(value, now) {
            return Some(secs);
        }
    }
    if let Some(value) = headers.get("retry-after-ms") {
        if let Ok(text) = value.to_str() {
            if let Some(secs) = parse_ceil_millis_to_seconds(text) {
                return Some(secs);
            }
        }
    }
    let mut max_reset: Option<u32> = None;
    for name in [
        "x-ratelimit-reset-requests",
        "x-ratelimit-reset-tokens",
        "x-ratelimit-reset",
    ] {
        if let Some(value) = headers.get(name) {
            if let Some(secs) = parse_ratelimit_reset_value(value, now) {
                max_reset = Some(max_reset.map_or(secs, |prev| prev.max(secs)));
            }
        }
    }
    max_reset
}

pub(crate) fn parse_retry_after_headers(headers: &HeaderMap) -> Option<u32> {
    parse_retry_after_headers_at(headers, chrono::Utc::now())
}

fn is_stream_content_type(content_type: Option<&str>) -> bool {
    matches!(
        content_type,
        Some("text/event-stream" | "application/vnd.amazon.eventstream")
    )
}



async fn inference_http_error(
    status: u16,
    response: &mut reqwest::Response,
    lease: &RequestLease,
) -> anyhow::Error {
    const ERROR_BODY_LIMIT: usize = 16 * 1024;
    let status_error = || ServiceHttpStatus(status).into();
    let diagnosed = |reason| HttpInferenceFailure { status, reason }.into();
    match status {
        401 | 403 => diagnosed(InferenceFailure::Authorization),
        402 => diagnosed(InferenceFailure::QuotaExceeded),
        429 => diagnosed(InferenceFailure::RateLimit(parse_retry_after_headers(
            response.headers(),
        ))),
        503 | 529 => diagnosed(InferenceFailure::Overloaded(parse_retry_after_headers(
            response.headers(),
        ))),
        413 => diagnosed(InferenceFailure::ContextLimit),
        400 | 422 if response.content_length().is_none_or(|n| n <= ERROR_BODY_LIMIT as u64) => {
            let mut body = zeroize::Zeroizing::new(Vec::new());
            loop {
                let chunk = tokio::select! {
                    biased;
                    _ = lease.until_cancelled() => return status_error(),
                    chunk = response.chunk() => chunk,
                };
                match chunk {
                    Ok(Some(chunk)) if chunk.len() <= ERROR_BODY_LIMIT - body.len() => {
                        body.extend_from_slice(&chunk);
                    }
                    Ok(None) => break,
                    _ => return status_error(),
                }
            }
            error_envelope(&body).map_or_else(status_error, diagnosed)
        }
        _ => status_error(),
    }
}

fn inference_network_error(
    error: reqwest::Error,
    inference: bool,
    stream: bool,
    fallback: &'static str,
) -> anyhow::Error {
    if inference && error.is_timeout() {
        InferenceFailure::TimedOut.into()
    } else if inference && stream {
        InferenceFailure::PartialStream.into()
    } else {
        crate::ai_runtime::RuntimePhrase(fallback).into()
    }
}

fn in_flight_cancel_error(lease: &RequestLease, inference: bool) -> anyhow::Error {
    if inference && Instant::now() >= lease.expires && lease.check_scope().is_ok() {
        InferenceFailure::TimedOut.into()
    } else {
        crate::ai_runtime::RuntimePhrase("msg.c40e71651b5b63b4").into()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Operation {
    Inference,
    DecisionInference,
    ImageGeneration,
    Authentication,
    Discovery,
    Catalog,
    ImageDownload,
    ImageJobPoll,
    AccessCheck,
}
#[derive(Clone, PartialEq, Eq)]
pub struct Consent {
    pub target_id: u64,
    pub session_epoch: u64,
    pub ssh_fingerprint: String,
    pub connection_id: String,
    pub account_scope: String,
    pub credential_generation: u64,
    pub access_generation: u64,
    pub revision: u64,
    pub model_route: String,
    pub proxy_binding: String,
    pub operation: Operation,
    pub destinations: Vec<String>,
    pub ttl: Duration,
}
impl std::fmt::Debug for Consent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Consent")
            .field("operation", &self.operation)
            .field("destinations", &"[redacted]")
            .finish_non_exhaustive()
    }
}
#[path = "ai_image_download.rs"]
mod image_download;
pub use image_download::{canonical_artifact_destination, download_image};
struct State {
    enabled: bool,
    generation: u64,
    operations: std::collections::BTreeSet<Operation>,
}
#[derive(Clone)]
pub struct LeaseAuthority {
    state: Arc<Mutex<State>>,
}
#[derive(Clone)]
pub struct RequestLease {
    authority: LeaseAuthority,
    generation: u64,
    consent: Consent,
    expires: Instant,
    cancelled: Arc<AtomicBool>,
    requests: Arc<AtomicUsize>,
    last_poll: Arc<Mutex<Option<Instant>>>,
    usage: Arc<Mutex<Option<crate::ai_protocols::Usage>>>,
    partial_text: Arc<Mutex<Option<zeroize::Zeroizing<String>>>>,
}
impl Default for LeaseAuthority {
    fn default() -> Self {
        Self {
            state: Arc::new(Mutex::new(State {
                enabled: false,
                generation: 0,
                operations: Default::default(),
            })),
        }
    }
}
impl LeaseAuthority {
    pub fn set_enabled(&self, enabled: bool) {
        let mut s = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        s.enabled = enabled;
        s.operations = if enabled {
            [Operation::Inference].into_iter().collect()
        } else {
            Default::default()
        };
        s.generation = s.generation.wrapping_add(1);
    }
    pub fn enable_operation(&self, operation: Operation) {
        let mut s = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        s.enabled = true;
        s.operations.insert(operation);
        s.generation = s.generation.wrapping_add(1);
    }
    pub fn revoke(&self) {
        let mut s = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        s.generation = s.generation.wrapping_add(1);
    }
    pub fn issue(&self, mut consent: Consent) -> Result<RequestLease> {
        ensure!(
            consent.ttl > Duration::ZERO && consent.ttl <= STREAM_SOFT_CAP,
            crate::ai_runtime::RuntimePhrase("msg.f2e889ab385312fc")
        );
        ensure!(
            !consent.connection_id.is_empty() && !consent.model_route.is_empty(),
            crate::ai_runtime::RuntimePhrase("msg.2d3476662510c2c4")
        );
        ensure!(
            !consent.destinations.is_empty() && consent.destinations.len() <= 8,
            crate::ai_runtime::RuntimePhrase("msg.0603e181f3676f2b")
        );
        for d in &mut consent.destinations {
            *d = if consent.operation == Operation::ImageDownload {
                canonical_artifact_destination(&Url::parse(d).map_err(|_| {
                    anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.14f03ffaafda5afc"))
                })?)?
            } else {
                canonical_destination(&Url::parse(d).map_err(|_| {
                    anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.14f03ffaafda5afc"))
                })?)?
            }
            .to_string();
        }
        ensure!(
            consent.proxy_binding == crate::network_proxy::ai_binding(),
            crate::ai_runtime::RuntimePhrase("msg.6b86c48477ce27e0")
        );
        let s = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        ensure!(
            s.enabled && s.operations.contains(&consent.operation),
            crate::ai_runtime::RuntimePhrase("msg.84bf7b939c9c7602")
        );
        Ok(RequestLease {
            authority: self.clone(),
            generation: s.generation,
            expires: Instant::now() + consent.ttl,
            consent,
            cancelled: Arc::new(AtomicBool::new(false)),
            requests: Arc::new(AtomicUsize::new(0)),
            last_poll: Arc::new(Mutex::new(None)),
            usage: Arc::new(Mutex::new(None)),
            partial_text: Arc::new(Mutex::new(None)),
        })
    }
}
impl RequestLease {
    pub fn record_usage(&self, usage: Option<crate::ai_protocols::Usage>) {
        *self
            .usage
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = usage;
    }
    pub fn record_partial_text(&self, text: String) {
        if text.is_empty() {
            return;
        }
        *self
            .partial_text
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some(zeroize::Zeroizing::new(text));
    }
    pub fn take_partial_text(&self) -> Option<zeroize::Zeroizing<String>> {
        self.partial_text
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }
    pub fn attempt_usage(&self) -> Option<crate::ai_protocols::Usage> {
        if self.requests.load(Ordering::SeqCst) == 0 {
            return None;
        }
        Some(
            self.usage
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .unwrap_or_default(),
        )
    }
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }
    pub fn consent(&self) -> &Consent {
        &self.consent
    }
    pub fn check(&self) -> Result<()> {
        ensure!(
            Instant::now() < self.expires,
            crate::ai_runtime::RuntimePhrase("msg.ba2aca0f70ca471e")
        );
        self.check_scope()
    }

    pub(crate) fn is_expired(&self) -> bool {
        Instant::now() >= self.expires
    }

    pub(crate) fn check_scope(&self) -> Result<()> {
        let s = self
            .authority
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        ensure!(
            s.enabled
                && s.operations.contains(&self.consent.operation)
                && s.generation == self.generation
                && !self.cancelled.load(Ordering::SeqCst),
            crate::ai_runtime::RuntimePhrase("msg.ba2aca0f70ca471e")
        );
        ensure!(
            self.consent.proxy_binding == crate::network_proxy::ai_binding(),
            crate::ai_runtime::RuntimePhrase("msg.759258b3e8e2c206")
        );
        Ok(())
    }
    pub fn check_binding(&self, current: &Consent) -> Result<()> {
        self.check()?;
        ensure!(
            &self.consent == current,
            crate::ai_runtime::RuntimePhrase("msg.6413182581a32487")
        );
        Ok(())
    }
    async fn until_cancelled(&self) {
        loop {
            if self.check().is_err() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
    fn claim_send(&self) -> Result<()> {
        self.check()?;
        let limit = match self.consent.operation {
            Operation::Authentication => 128,
            Operation::ImageJobPoll => 64,
            _ => 1,
        };
        if self.consent.operation == Operation::ImageJobPoll {
            let mut last = self
                .last_poll
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            ensure!(
                last.is_none_or(|t| t.elapsed() >= Duration::from_secs(2)),
                crate::ai_runtime::RuntimePhrase("msg.f558a113d7b87827")
            );
            *last = Some(Instant::now());
        }
        let mut current = self.requests.load(Ordering::SeqCst);
        loop {
            if current >= limit {
                bail!(crate::ai_runtime::RuntimePhrase("msg.83a6d8b81f19152e"));
            }
            match self.requests.compare_exchange_weak(
                current,
                current + 1,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => break,
                Err(actual) => current = actual,
            }
        }
        self.check()
    }
    pub(crate) fn check_url(&self, url: &Url) -> Result<Url> {
        self.check()?;
        let canonical = if self.consent.operation == Operation::ImageDownload {
            canonical_artifact_destination(url)?
        } else {
            canonical_destination(url)?
        };
        ensure!(
            self.consent
                .destinations
                .iter()
                .any(|d| d == canonical.as_str()),
            crate::ai_runtime::RuntimePhrase("msg.cbc40470a75968be")
        );
        Ok(canonical)
    }
}
pub struct HttpRequest {
    pub method: Method,
    pub url: Url,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
    pub max_response_bytes: usize,
}
pub struct HttpResponse {
    pub status: u16,
    pub content_type: Option<String>,
    pub body: Vec<u8>,
}
impl Drop for HttpResponse {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.body.zeroize();
    }
}
fn zeroize_json(value: &mut serde_json::Value) {
    use zeroize::Zeroize;
    match value {
        serde_json::Value::String(s) => s.zeroize(),
        serde_json::Value::Array(a) => {
            for v in a {
                zeroize_json(v);
            }
        }
        serde_json::Value::Object(o) => {
            for v in o.values_mut() {
                zeroize_json(v);
            }
        }
        _ => {}
    }
}
impl Drop for HttpRequest {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.body.zeroize();
    }
}
pub fn canonical_destination(url: &Url) -> Result<Url> {
    ensure!(
        url.as_str().len() <= 8192
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none(),
        crate::ai_runtime::RuntimePhrase("msg.558aa9565be3cbcd")
    );
    let mut result = url.clone();
    let loopback = match url.host() {
        Some(url::Host::Ipv4(a)) => a.is_loopback(),
        Some(url::Host::Ipv6(a)) => a.is_loopback(),
        Some(url::Host::Domain("localhost")) => {
            result.set_host(Some("127.0.0.1")).map_err(|_| {
                anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.4cae461ae6a3fb67"))
            })?;
            true
        }
        _ => false,
    };
    ensure!(
        url.scheme() == "https" || (url.scheme() == "http" && loopback),
        crate::ai_runtime::RuntimePhrase("msg.19e0eafa0218598d")
    );
    ensure!(
        url.host().is_some(),
        crate::ai_runtime::RuntimePhrase("msg.f5331c1cf7bdd3e4")
    );
    let sso = url.scheme() == "https"
        && url.path() == "/federation/credentials"
        && url.host_str().is_some_and(|host| {
            host.strip_prefix("portal.sso.")
                .and_then(|s| {
                    s.strip_suffix(".amazonaws.com")
                        .or_else(|| s.strip_suffix(".amazonaws.com.cn"))
                })
                .is_some_and(|region| {
                    !region.is_empty()
                        && region.len() <= 32
                        && region
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
                })
        });
    let _catalog = url.scheme() == "https"
        && url.host_str() == Some("models.opencode.ai")
        && url.path() == "/experimental/v2.0/api.json";
    let google_page = url.scheme() == "https"
        && url.host_str() == Some("aiplatform.googleapis.com")
        && url
            .path()
            .strip_prefix("/v1beta1/publishers/")
            .and_then(|s| s.strip_suffix("/models"))
            .is_some_and(|p| {
                !p.is_empty() && p.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            });
    let aws_page = url.scheme() == "https"
        && matches!(url.path(), "/inference-profiles" | "/foundation-models")
        && url
            .host_str()
            .and_then(|h| h.strip_prefix("bedrock."))
            .and_then(|h| {
                h.strip_suffix(".amazonaws.com")
                    .or_else(|| h.strip_suffix(".amazonaws.com.cn"))
            })
            .is_some_and(|r| {
                !r.is_empty() && r.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            });
    let databricks_page = url.scheme() == "https" && url.path() == "/api/2.0/serving-endpoints";
    let sap_page = url.scheme() == "https"
        && (url.path() == "/v2/lm/deployments" || url.path().ends_with("/v2/lm/deployments"));
    let watsonx_page =
        url.scheme() == "https" && url.path() == "/ml/v1/foundation_model_specs";
    let azure_page = url.scheme() == "https"
        && url.host_str() == Some("management.azure.com")
        && {
            let p: Vec<_> = url.path().split('/').filter(|s| !s.is_empty()).collect();
            p.len() == 9
                && p[0] == "subscriptions"
                && p[2] == "resourceGroups"
                && p[4] == "providers"
                && p[5] == "Microsoft.CognitiveServices"
                && p[6] == "accounts"
        }
        && url.path().ends_with("/deployments");
    let mut keys = std::collections::BTreeSet::new();
    for (key, value) in url.query_pairs() {
        ensure!(
            keys.insert(key.to_string()),
            crate::ai_runtime::RuntimePhrase("msg.9cb4c75f44cbd89a")
        );
        let allowed = match key.as_ref() {
            "api-version" | "version" => {
                !sso && !value.is_empty()
                    && value.len() <= 64
                    && value
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
            }
            "alt" => url.path().ends_with(":streamGenerateContent") && value == "sse",
            "type" => {
                url.scheme() == "https"
                    && url.host_str() == Some("models.opencode.ai")
                    && url.path() == "/experimental/v2.0/api.json"
                    && value == "chat,decision,image"
            }
            "pageToken" => {
                google_page
                    && !value.is_empty()
                    && value.len() <= 8192
                    && !value.chars().any(char::is_control)
            }
            "nextToken" => {
                aws_page
                    && !value.is_empty()
                    && value.len() <= 2048
                    && !value.chars().any(|c| c.is_whitespace() || c.is_control())
            }
            "maxResults" => aws_page && value.parse::<u16>().is_ok_and(|n| n > 0 && n <= 1000),
            "page_token" => {
                databricks_page
                    && !value.is_empty()
                    && value.len() <= 8192
                    && !value.chars().any(char::is_control)
            }
            "$skip" => sap_page && value.len() <= 10 && value.parse::<u64>().is_ok(),
            "$top" => sap_page && value.parse::<u16>().is_ok_and(|n| n > 0 && n <= 1000),
            "start" => {
                watsonx_page
                    && !value.is_empty()
                    && value.len() <= 2048
                    && !value.chars().any(char::is_control)
            }
            "limit" => watsonx_page && value.parse::<u16>().is_ok_and(|n| n > 0 && n <= 1000),
            "$skiptoken" => {
                azure_page
                    && !value.is_empty()
                    && value.len() <= 8192
                    && !value.chars().any(char::is_control)
            }
            "account_id" => sso && value.len() == 12 && value.bytes().all(|c| c.is_ascii_digit()),
            "role_name" => {
                sso && !value.is_empty()
                    && value.len() <= 64
                    && value
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_+=,.@-".contains(&c))
            }
            _ => false,
        };
        ensure!(
            allowed,
            crate::ai_runtime::RuntimePhrase("msg.ca1b41487362e3a1")
        );
    }
    if sso {
        ensure!(
            keys.contains("account_id") && keys.contains("role_name") && keys.len() == 2,
            crate::ai_runtime::RuntimePhrase("msg.960d0c844d1b5a51")
        );
    }
    Ok(result)
}
pub struct StreamResponseMeta {
    pub status: u16,
    pub content_type: Option<String>,
}
pub async fn execute(request: HttpRequest, lease: &RequestLease) -> Result<HttpResponse> {
    ensure!(
        lease.consent.operation != Operation::ImageDownload,
        crate::ai_runtime::RuntimePhrase("msg.19c06757026a2dc6")
    );
    execute_inner(request, lease, false, None).await
}
pub async fn execute_streaming<F>(
    request: HttpRequest,
    lease: &RequestLease,
    on_chunk: F,
) -> Result<StreamResponseMeta>
where
    F: FnMut(&[u8]) -> Result<()>,
{
    ensure!(
        lease.consent.operation != Operation::ImageDownload,
        crate::ai_runtime::RuntimePhrase("msg.19c06757026a2dc6")
    );
    execute_streaming_with_timeouts(
        request,
        lease,
        STREAM_CHUNK_IDLE_TIMEOUT,
        STREAM_SOFT_CAP,
        on_chunk,
    )
    .await
}
async fn execute_streaming_with_timeouts<F>(
    request: HttpRequest,
    lease: &RequestLease,
    chunk_idle_timeout: Duration,
    soft_cap: Duration,
    mut on_chunk: F,
) -> Result<StreamResponseMeta>
where
    F: FnMut(&[u8]) -> Result<()>,
{
    let max_response_bytes = request.max_response_bytes;
    let inference = matches!(
        lease.consent.operation,
        Operation::Inference | Operation::DecisionInference
    );
    let (mut response, status, content_type) = send_authorized_request(
        request,
        lease,
        false,
        None,
        #[cfg(any(test, feature = "test-support"))]
        None,
    )
    .await?;
    let stream_ct = is_stream_content_type(content_type.as_deref()) || inference;
    let mut total_bytes: usize = 0;
    let soft_deadline = tokio::time::Instant::now() + soft_cap;
    loop {
        let remaining_soft = soft_deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining_soft.is_zero() {
            return Err(if inference && total_bytes > 0 {
                InferenceFailure::PartialStream.into()
            } else if inference {
                InferenceFailure::TimedOut.into()
            } else {
                crate::ai_runtime::RuntimePhrase("msg.f218f79416894dc0").into()
            });
        }
        let step_timeout = chunk_idle_timeout.min(remaining_soft);
        let next = tokio::select! {
            biased;
            _ = lease.until_cancelled() => return Err(in_flight_cancel_error(lease, inference)),
            timed = tokio::time::timeout(step_timeout, response.chunk()) => match timed {
                Ok(chunk) => chunk.map_err(|error| {
                    inference_network_error(error, inference, stream_ct, "msg.f218f79416894dc0")
                })?,
                Err(_) => return Err(if inference && total_bytes > 0 {
                    InferenceFailure::PartialStream.into()
                } else if inference {
                    InferenceFailure::TimedOut.into()
                } else {
                    crate::ai_runtime::RuntimePhrase("msg.f218f79416894dc0").into()
                }),
            },
        };
        lease.check()?;
        let Some(chunk) = next else { break };
        ensure!(
            total_bytes.saturating_add(chunk.len()) <= max_response_bytes,
            crate::ai_runtime::RuntimePhrase("msg.c5c6c41d805a86cd")
        );
        total_bytes += chunk.len();
        on_chunk(&chunk)?;
    }
    lease.check()?;
    Ok(StreamResponseMeta {
        status,
        content_type,
    })
}
pub enum OAuthResponse {
    Success(HttpResponse),
    AuthorizationPending,
    SlowDown,
    AccessDenied,
    ExpiredToken,
}
pub async fn execute_oauth(request: HttpRequest, lease: &RequestLease) -> Result<OAuthResponse> {
    use zeroize::Zeroize;
    ensure!(
        lease.consent.operation == Operation::Authentication,
        crate::ai_runtime::RuntimePhrase("msg.d8cc4a2243b3ee91")
    );
    let mut response = execute_inner(request, lease, true, None).await?;
    if response.status == 400 {
        let parsed = serde_json::from_slice::<serde_json::Value>(&response.body);
        response.body.zeroize();
        let value = parsed?;
        return match value["error"].as_str() {
            Some("authorization_pending") => Ok(OAuthResponse::AuthorizationPending),
            Some("slow_down") => Ok(OAuthResponse::SlowDown),
            Some("access_denied") => Ok(OAuthResponse::AccessDenied),
            Some("expired_token") => Ok(OAuthResponse::ExpiredToken),
            _ => bail!(crate::ai_runtime::RuntimePhrase("msg.a8fa85abcafcc28e")),
        };
    }
    Ok(OAuthResponse::Success(response))
}
pub async fn wait_for_poll(lease: &RequestLease, delay: Duration) -> Result<()> {
    ensure!(
        lease.consent.operation == Operation::Authentication
            && delay > Duration::ZERO
            && delay <= Duration::from_secs(120),
        crate::ai_runtime::RuntimePhrase("msg.2db1994741972b22")
    );
    lease.check()?;
    tokio::select! {biased;_=lease.until_cancelled()=>bail!(crate::ai_runtime::RuntimePhrase("msg.cc6f2e41b26c37de")),_=tokio::time::sleep(delay)=>{}};
    lease.check()
}
async fn execute_inner(
    request: HttpRequest,
    lease: &RequestLease,
    oauth_errors: bool,
    pins: Option<(&str, &[std::net::SocketAddr])>,
) -> Result<HttpResponse> {
    execute_inner_config(
        request,
        lease,
        oauth_errors,
        pins,
        #[cfg(any(test, feature = "test-support"))]
        None,
    )
    .await
}
#[cfg(any(test, feature = "test-support"))]
#[derive(Clone)]
pub struct FixtureRoute {
    origin: String,
    socket: std::net::SocketAddr,
    ca: Vec<u8>,
    operation: Operation,
}
#[cfg(any(test, feature = "test-support"))]
thread_local! {static OAUTH_FIXTURE_ROUTE:std::cell::RefCell<Option<FixtureRoute>>=const{std::cell::RefCell::new(None)};}
#[cfg(any(test, feature = "test-support"))]
pub struct OAuthFixtureScope {
    previous: Option<FixtureRoute>,
    _local: std::marker::PhantomData<std::rc::Rc<()>>,
}
#[cfg(any(test, feature = "test-support"))]
impl OAuthFixtureScope {
    pub fn new(origin: &Url, socket: std::net::SocketAddr, ca: &[u8]) -> Result<Self> {
        ensure!(
            origin.scheme() == "https"
                && origin.host_str() == Some("cdn.example.org")
                && origin.path() == "/"
                && origin.query().is_none()
                && origin.fragment().is_none()
                && origin.username().is_empty()
                && origin.password().is_none(),
            "Invalid exact synthetic OAuth TLS origin"
        );
        ensure!(
            socket.ip() == std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
                && socket.port() != 0
                && origin.port() == Some(socket.port())
                && ca.len() <= 65536,
            "OAuth fixture must target its selected loopback socket"
        );
        reqwest::Certificate::from_pem(ca)?;
        let route = FixtureRoute {
            origin: origin.origin().ascii_serialization(),
            socket,
            ca: ca.to_vec(),
            operation: Operation::Authentication,
        };
        let previous = OAUTH_FIXTURE_ROUTE.with(|slot| slot.replace(Some(route)));
        Ok(Self {
            previous,
            _local: std::marker::PhantomData,
        })
    }
}
#[cfg(any(test, feature = "test-support"))]
impl Drop for OAuthFixtureScope {
    fn drop(&mut self) {
        OAUTH_FIXTURE_ROUTE.with(|slot| {
            slot.replace(self.previous.take());
        });
    }
}

#[cfg(any(test, feature = "test-support"))]
#[derive(Clone)]
struct GoogleAdcFixture {
    token: std::net::SocketAddr,
    impersonation: std::net::SocketAddr,
    ca: Vec<u8>,
}
#[cfg(any(test, feature = "test-support"))]
thread_local! {static GOOGLE_ADC_FIXTURE:std::cell::RefCell<Option<GoogleAdcFixture>>=const{std::cell::RefCell::new(None)};}
#[cfg(any(test, feature = "test-support"))]
pub struct GoogleAdcFixtureScope {
    previous: Option<GoogleAdcFixture>,
    _local: std::marker::PhantomData<std::rc::Rc<()>>,
}
#[cfg(any(test, feature = "test-support"))]
impl GoogleAdcFixtureScope {
    pub fn new(
        token: std::net::SocketAddr,
        impersonation: std::net::SocketAddr,
        ca: &[u8],
    ) -> Result<Self> {
        ensure!(
            token != impersonation
                && [token, impersonation].iter().all(|socket| socket.ip()
                    == std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
                    && socket.port() != 0),
            "ADC fixture requires two distinct owned loopback sockets"
        );
        ensure!(
            !ca.is_empty() && ca.len() <= 65536,
            "ADC fixture CA exceeds bound or is empty"
        );
        let pem = std::str::from_utf8(ca)
            .map_err(|_| anyhow::anyhow!("ADC fixture CA is not UTF-8 PEM"))?
            .trim();
        ensure!(
            pem.starts_with("-----BEGIN CERTIFICATE-----")
                && pem.ends_with("-----END CERTIFICATE-----")
                && pem.matches("-----BEGIN ").count() == 1
                && pem.matches("-----END ").count() == 1,
            "ADC fixture requires exactly one certificate PEM"
        );
        use rustls::pki_types::pem::PemObject;
        let mut certificates = rustls::pki_types::CertificateDer::pem_slice_iter(ca);
        let certificate = certificates
            .next()
            .ok_or_else(|| anyhow::anyhow!("ADC fixture CA certificate missing"))?
            .map_err(|_| anyhow::anyhow!("ADC fixture CA PEM is malformed"))?;
        ensure!(
            certificates.next().is_none(),
            "ADC fixture requires exactly one certificate"
        );
        rustls::RootCertStore::empty()
            .add(certificate)
            .map_err(|_| anyhow::anyhow!("ADC fixture CA X.509 trust anchor is invalid"))?;
        reqwest::Certificate::from_pem(ca)?;
        ensure!(
            OAUTH_FIXTURE_ROUTE.with(|slot| slot.borrow().is_none()),
            "ADC and generic fixture scopes must not overlap"
        );
        let previous = GOOGLE_ADC_FIXTURE.with(|slot| {
            slot.replace(Some(GoogleAdcFixture {
                token,
                impersonation,
                ca: ca.to_vec(),
            }))
        });
        Ok(Self {
            previous,
            _local: std::marker::PhantomData,
        })
    }
}
#[cfg(any(test, feature = "test-support"))]
impl Drop for GoogleAdcFixtureScope {
    fn drop(&mut self) {
        GOOGLE_ADC_FIXTURE.with(|slot| {
            slot.replace(self.previous.take());
        });
    }
}
#[cfg(any(test, feature = "test-support"))]
impl GoogleAdcFixture {
    fn socket_for(&self, url: &Url, operation: &Operation) -> Result<std::net::SocketAddr> {
        ensure!(
            operation == &Operation::Authentication
                && url.scheme() == "https"
                && url.port().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
                && url.username().is_empty()
                && url.password().is_none(),
            "ADC fixture escaped Authentication scope"
        );
        match (url.origin().ascii_serialization().as_str(), url.path()) {
            ("https://oauth2.googleapis.com", "/token") => Ok(self.token),
            (
                "https://iamcredentials.googleapis.com",
                "/v1/projects/-/serviceAccounts/synthetic@example.invalid:generateAccessToken",
            ) => Ok(self.impersonation),
            _ => bail!("Request escaped exact synthetic ADC TLS destinations"),
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
pub struct InferenceFixtureScope {
    _scope: OAuthFixtureScope,
}
#[cfg(any(test, feature = "test-support"))]
impl InferenceFixtureScope {
    pub fn new(origin: &Url, socket: std::net::SocketAddr, ca: &[u8]) -> Result<Self> {
        let scope = OAuthFixtureScope::new(origin, socket, ca)?;
        OAUTH_FIXTURE_ROUTE.with(|slot| {
            slot.borrow_mut().as_mut().unwrap().operation = Operation::Inference;
        });
        Ok(Self { _scope: scope })
    }
}
#[cfg(any(test, feature = "test-support"))]
pub fn capture_fixture_route() -> Option<FixtureRoute> {
    OAUTH_FIXTURE_ROUTE.with(|slot| {
        slot.borrow()
            .as_ref()
            .filter(|route| route.operation == Operation::Inference)
            .cloned()
    })
}
#[cfg(any(test, feature = "test-support"))]
impl FixtureRoute {
    pub fn enter(self) -> Result<InferenceFixtureScope> {
        ensure!(
            self.operation == Operation::Inference,
            "Only an explicit inference fixture can enter a worker"
        );
        let previous = OAUTH_FIXTURE_ROUTE.with(|slot| slot.replace(Some(self)));
        Ok(InferenceFixtureScope {
            _scope: OAuthFixtureScope {
                previous,
                _local: std::marker::PhantomData,
            },
        })
    }
}

async fn send_authorized_request(
    mut request: HttpRequest,
    lease: &RequestLease,
    oauth_errors: bool,
    pins: Option<(&str, &[std::net::SocketAddr])>,
    #[cfg(any(test, feature = "test-support"))] fixture_ca: Option<&[u8]>,
) -> Result<(reqwest::Response, u16, Option<String>)> {
    ensure!(
        matches!(request.method, Method::GET | Method::POST | Method::DELETE),
        crate::ai_runtime::RuntimePhrase("msg.e2fd46f32f17e29d")
    );
    ensure!(
        request.body.len()
            <= if lease.consent.operation == Operation::ImageGeneration {
                crate::ai_protocols::MAX_IMAGE_REQUEST_BYTES
            } else {
                4 * 1024 * 1024
            }
            && request.max_response_bytes > 0
            && request.max_response_bytes <= 32 * 1024 * 1024,
        crate::ai_runtime::RuntimePhrase("msg.2e52e9526e05e11e")
    );
    ensure!(
        request.headers.len() <= 32,
        crate::ai_runtime::RuntimePhrase("msg.f4e6a37f25bfd64d")
    );
    let url = lease.check_url(&request.url)?;
    #[cfg(any(test, feature = "test-support"))]
    let oauth_fixture = OAUTH_FIXTURE_ROUTE.with(|slot| slot.borrow().clone());
    #[cfg(any(test, feature = "test-support"))]
    let google_adc_fixture = GOOGLE_ADC_FIXTURE.with(|slot| slot.borrow().clone());
    #[cfg(any(test, feature = "test-support"))]
    let google_adc_socket = if let Some(fixture) = &google_adc_fixture {
        ensure!(
            oauth_fixture.is_none() && pins.is_none() && request.method == Method::POST,
            "ADC fixture cannot overlap another transport scope or operation"
        );
        Some(fixture.socket_for(&url, &lease.consent.operation)?)
    } else {
        None
    };
    #[cfg(any(test, feature = "test-support"))]
    if let Some(fixture) = &oauth_fixture {
        ensure!(
            lease.consent.operation == fixture.operation
                && (fixture.operation == Operation::Authentication || !oauth_errors)
                && url.origin().ascii_serialization() == fixture.origin
                && pins.is_none(),
            "Request escaped exact synthetic OAuth TLS scope"
        );
    }

    if lease.consent.operation == Operation::ImageJobPoll {
        ensure!(
            request.method == Method::GET
                && request.body.is_empty()
                && lease.consent.target_id == 0
                && lease.consent.ttl <= Duration::from_secs(300),
            crate::ai_runtime::RuntimePhrase("msg.329b7a648b9112be")
        );
        let delay = {
            let last = lease
                .last_poll
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            last.map(|t| Duration::from_secs(2).saturating_sub(t.elapsed()))
                .unwrap_or(Duration::ZERO)
        };
        tokio::select! {biased;_=lease.until_cancelled()=>bail!(crate::ai_runtime::RuntimePhrase("msg.aaa890ef6e98d3c9")),_=tokio::time::sleep(delay)=>{}};
        lease.check()?;
    }
    if url.query_pairs().any(|(k, _)| {
        matches!(
            k.as_ref(),
            "pageToken"
                | "nextToken"
                | "maxResults"
                | "$skiptoken"
                | "page_token"
                | "$skip"
                | "$top"
                | "start"
                | "limit"
        )
    }) {
        ensure!(
            lease.consent.operation == Operation::Discovery
                && request.method == Method::GET
                && request.body.is_empty(),
            crate::ai_runtime::RuntimePhrase("msg.d746cf044b2d33e9")
        );
    }
    if url.host_str() == Some("models.opencode.ai") && url.path() == "/experimental/v2.0/api.json" {
        ensure!(
            lease.consent.operation == Operation::Catalog
                && request.method == Method::GET
                && request.body.is_empty(),
            crate::ai_runtime::RuntimePhrase("msg.9cc6d55807e0329c")
        );
    }

    if url.host_str().is_some_and(|h| h.starts_with("portal.sso."))
        && url.path() == "/federation/credentials"
    {
        ensure!(
            url.query().is_some(),
            crate::ai_runtime::RuntimePhrase("msg.6f8d066dad50d60d")
        );
    }
    for (name, value) in request.headers.iter_mut() {
        ensure!(
            value.as_bytes().len() <= 65536,
            crate::ai_runtime::RuntimePhrase("msg.29324c167767fb34")
        );
        if matches!(
            name.as_str(),
            "authorization"
                | "x-api-key"
                | "api-key"
                | "x-goog-api-key"
                | "cf-aig-authorization"
                | "cookie"
                | "x-amz-sso_bearer_token"
                | "x-amz-security-token"
        ) {
            value.set_sensitive(true);
        }
        ensure!(
            !matches!(
                name.as_str(),
                "host" | "proxy-authorization" | "connection" | "transfer-encoding"
            ),
            crate::ai_runtime::RuntimePhrase("msg.bd3c4eef3c7f0834")
        );
    }
    let builder = if let Some((host, addresses)) = pins {
        ensure!(
            lease.consent.operation == Operation::ImageDownload
                && crate::network_proxy::ai_direct_route_available()?,
            crate::ai_runtime::RuntimePhrase("msg.1726297ef9cf2686")
        );
        ensure!(
            request.method == Method::GET && request.headers.is_empty() && request.body.is_empty(),
            crate::ai_runtime::RuntimePhrase("msg.bb73cef41f838c74")
        );
        reqwest::Client::builder()
            .no_proxy()
            .resolve_to_addrs(host, addresses)
    } else {
        crate::network_proxy::ai_client(reqwest::Client::builder())?
    };
    #[cfg(any(test, feature = "test-support"))]
    let builder = if let Some(fixture) = &oauth_fixture {
        ensure!(
            crate::network_proxy::ai_direct_route_available()?,
            "OAuth fixture requires direct transport"
        );
        builder
            .no_proxy()
            .resolve_to_addrs("cdn.example.org", &[fixture.socket])
    } else {
        builder
    };
    #[cfg(any(test, feature = "test-support"))]
    let builder = if let Some(socket) = google_adc_socket {
        ensure!(
            crate::network_proxy::ai_direct_route_available()?,
            "ADC fixture requires direct transport"
        );
        builder.no_proxy().resolve_to_addrs(
            url.host_str()
                .ok_or_else(|| anyhow::anyhow!("ADC fixture host missing"))?,
            &[socket],
        )
    } else {
        builder
    };
    #[cfg(any(test, feature = "test-support"))]
    let fixture_ca = fixture_ca
        .or_else(|| oauth_fixture.as_ref().map(|fixture| fixture.ca.as_slice()))
        .or_else(|| {
            google_adc_fixture
                .as_ref()
                .map(|fixture| fixture.ca.as_slice())
        });
    #[cfg(any(test, feature = "test-support"))]
    let builder = if let Some(ca) = fixture_ca {
        builder
            .tls_built_in_root_certs(false)
            .add_root_certificate(reqwest::Certificate::from_pem(ca)?)
    } else {
        builder
    };
    let client = builder
        .use_rustls_tls()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(10))
        .user_agent("QzartecTerminal-AI/0.1")
        .build()
        .map_err(|_| anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.228a038fcea9df40")))?;
    lease.check()?;
    lease.claim_send()?;
    let send = client
        .request(request.method.clone(), url)
        .headers(std::mem::take(&mut request.headers))
        .body(std::mem::take(&mut request.body))
        .send();
    let inference = matches!(lease.consent.operation, Operation::Inference | Operation::DecisionInference);
    let mut response = tokio::select! {
        biased;
        _ = lease.until_cancelled() => return Err(in_flight_cancel_error(lease, inference)),
        timed = tokio::time::timeout(HEADER_TIMEOUT, send) => match timed {
            Ok(result) => result.map_err(|error| {
                inference_network_error(error, inference, false, "msg.3c34a599ed67c714")
            })?,
            Err(_) => return Err(if inference {
                InferenceFailure::TimedOut.into()
            } else {
                crate::ai_runtime::RuntimePhrase("msg.3c34a599ed67c714").into()
            }),
        },
    };
    lease.check()?;
    let status = response.status().as_u16();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| {
            v.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase()
        });
    ensure!(
        !(300..400).contains(&status),
        crate::ai_runtime::RuntimePhrase("msg.3bb3b8e037b31480")
    );
    if !(200..300).contains(&status) && !(oauth_errors && status == 400) {
        if inference {
            let error = inference_http_error(status, &mut response, lease).await;
            lease.check()?;
            return Err(error);
        }
        if status == 429 {
            return Err(HttpInferenceFailure {
                status,
                reason: InferenceFailure::RateLimit(parse_retry_after_headers(response.headers())),
            }
            .into());
        }
        if matches!(status, 503 | 529) {
            return Err(HttpInferenceFailure {
                status,
                reason: InferenceFailure::Overloaded(parse_retry_after_headers(response.headers())),
            }
            .into());
        }
        bail!(ServiceHttpStatus(status));
    }
    ensure!(
        response
            .content_length()
            .is_none_or(|n| n <= request.max_response_bytes as u64),
        crate::ai_runtime::RuntimePhrase("msg.c5c6c41d805a86cd")
    );
    Ok((response, status, content_type))
}

async fn execute_inner_config(
    request: HttpRequest,
    lease: &RequestLease,
    oauth_errors: bool,
    pins: Option<(&str, &[std::net::SocketAddr])>,
    #[cfg(any(test, feature = "test-support"))] fixture_ca: Option<&[u8]>,
) -> Result<HttpResponse> {
    let mut max_response_bytes = request.max_response_bytes;
    let inference = matches!(
        lease.consent.operation,
        Operation::Inference | Operation::DecisionInference
    );
    let (mut response, status, content_type) = send_authorized_request(
        request,
        lease,
        oauth_errors,
        pins,
        #[cfg(any(test, feature = "test-support"))]
        fixture_ca,
    )
    .await?;
    if status == 400 {
        max_response_bytes = max_response_bytes.min(65536);
    }
    let stream_ct = is_stream_content_type(content_type.as_deref());
    let chunk_idle = if inference || stream_ct {
        STREAM_CHUNK_IDLE_TIMEOUT
    } else {
        HEADER_TIMEOUT
    };
    let soft_cap = if inference || stream_ct {
        STREAM_SOFT_CAP
    } else {
        HEADER_TIMEOUT
    };
    let soft_deadline = tokio::time::Instant::now() + soft_cap;
    let mut body = zeroize::Zeroizing::new(Vec::new());
    loop {
        let remaining_soft = soft_deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining_soft.is_zero() {
            return Err(if inference && !body.is_empty() && stream_ct {
                InferenceFailure::PartialStream.into()
            } else if inference {
                InferenceFailure::TimedOut.into()
            } else {
                crate::ai_runtime::RuntimePhrase("msg.f218f79416894dc0").into()
            });
        }
        let step_timeout = chunk_idle.min(remaining_soft);
        let next = tokio::select! {
            biased;
            _ = lease.until_cancelled() => return Err(in_flight_cancel_error(lease, inference)),
            timed = tokio::time::timeout(step_timeout, response.chunk()) => match timed {
                Ok(chunk) => chunk.map_err(|error| {
                    inference_network_error(error, inference, stream_ct, "msg.f218f79416894dc0")
                })?,
                Err(_) => return Err(if inference && !body.is_empty() && stream_ct {
                    InferenceFailure::PartialStream.into()
                } else if inference {
                    InferenceFailure::TimedOut.into()
                } else {
                    crate::ai_runtime::RuntimePhrase("msg.f218f79416894dc0").into()
                }),
            },
        };
        lease.check()?;
        let Some(chunk) = next else { break };
        ensure!(
            body.len().saturating_add(chunk.len()) <= max_response_bytes,
            crate::ai_runtime::RuntimePhrase("msg.c5c6c41d805a86cd")
        );
        body.extend_from_slice(&chunk);
    }
    lease.check()?;
    if oauth_errors && (status == 400 || (200..300).contains(&status)) {
        if status == 400 {
            let mut value: serde_json::Value = serde_json::from_slice(&body).map_err(|_| {
                anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.6e78c4f212f93d38"))
            })?;
            let error = value["error"]
                .as_str()
                .filter(|s| {
                    matches!(
                        *s,
                        "authorization_pending" | "slow_down" | "access_denied" | "expired_token"
                    )
                })
                .map(str::to_owned);
            zeroize_json(&mut value);
            let error = error.ok_or_else(|| {
                anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.7965516698040feb"))
            })?;
            return Ok(HttpResponse {
                status: 400,
                content_type,
                body: serde_json::to_vec(&serde_json::json!({"error":error}))?,
            });
        }
        if let Ok(mut value) = serde_json::from_slice::<serde_json::Value>(&body) {
            let raw_error = value
                .get("error")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned);
            zeroize_json(&mut value);
            if let Some(raw_error) = raw_error {
                let allowed = matches!(
                    raw_error.as_str(),
                    "authorization_pending" | "slow_down" | "access_denied" | "expired_token"
                );
                if !allowed {
                    bail!(crate::ai_runtime::RuntimePhrase("msg.7965516698040feb"));
                }
                return Ok(HttpResponse {
                    status: 400,
                    content_type,
                    body: serde_json::to_vec(&serde_json::json!({"error":raw_error}))?,
                });
            }
        }
    }
    Ok(HttpResponse {
        status,
        content_type,
        body: std::mem::take(&mut *body),
    })
}



