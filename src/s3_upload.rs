use super::{wait_cancel, Transfer};
use crate::transfer_stage::{local_stamp, Stamp};
use anyhow::{ensure, Context, Result};
use aws_sdk_s3::{
    error::{ProvideErrorMetadata, SdkError},
    primitives::{ByteStream, Length},
    types::{ChecksumAlgorithm, ChecksumType, CompletedMultipartUpload, CompletedPart},
    Client,
};
use std::{
    fs::{self, File},
    io::{Seek, SeekFrom},
    path::Path,
    sync::atomic::Ordering,
    time::Duration,
};

const PART_SIZE: u64 = 16 * 1024 * 1024;
const MAX_PART: u64 = 5 * 1024 * 1024 * 1024;
const MAX_PARTS: u64 = 10_000;
const STREAM_BUFFER_SIZE: usize = 64 * 1024;

#[derive(Debug)]
pub(super) struct UploadPhrase(pub(super) &'static str);
impl std::fmt::Display for UploadPhrase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(crate::i18n::text(self.0))
    }
}
impl std::error::Error for UploadPhrase {}

#[derive(Debug, Clone)]
pub(super) struct AlreadyExists {
    pub(super) key: String,
}
impl std::fmt::Display for AlreadyExists {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(crate::i18n::text("msg.da6e9874885a9410"))
    }
}
impl std::error::Error for AlreadyExists {}

#[derive(Debug, Clone)]
pub(super) struct BucketRegionRedirect {
    pub(super) region: String,
    pub(super) details: String,
}
impl std::fmt::Display for BucketRegionRedirect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.details)
    }
}
impl std::error::Error for BucketRegionRedirect {}

#[derive(Debug)]
struct UploadPart(i32);
impl std::fmt::Display for UploadPart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let number = self.0;
        f.write_str(&crate::tr_format!("msg.11c6790b0c0b07b7", number = number))
    }
}

#[derive(Debug)]
struct AbortFailure(String);
impl std::fmt::Display for AbortFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let failure = &self.0;
        f.write_str(&crate::tr_format!(
            "msg.8507c16a8b7c48c5",
            failure = failure
        ))
    }
}
impl std::error::Error for AbortFailure {}

#[derive(Debug)]
struct PublicationUnknown(String);
impl std::fmt::Display for PublicationUnknown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&crate::tr_format!("msg.b03f3f68e83e6ab1", path = self.0))
    }
}
impl std::error::Error for PublicationUnknown {}

pub(super) fn is_region_redirect_status(status: Option<u16>) -> bool {
    matches!(status, Some(301 | 307 | 400))
}

fn extract_region_from_location_header(raw: &str) -> Option<String> {
    let parsed = url::Url::parse(raw.trim()).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    let suffix = host.strip_suffix(".amazonaws.com")?;
    let candidate = if let Some((_, rest)) = suffix.rsplit_once(".s3.") {
        rest
    } else if let Some(rest) = suffix.strip_prefix("s3.") {
        rest
    } else if let Some((_, rest)) = suffix.rsplit_once(".s3-") {
        rest
    } else if let Some(rest) = suffix.strip_prefix("s3-") {
        rest
    } else {
        return None;
    };
    let region = candidate.split('.').next()?.trim();
    if !region.is_empty()
        && region.len() <= 64
        && region != "dualstack"
        && region != "accelerate"
        && region
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        Some(region.to_owned())
    } else {
        None
    }
}

pub(super) fn extract_bucket_region<E>(error: &SdkError<E>) -> Option<String> {
    let headers = error.raw_response()?.headers();
    if let Some(region) = headers
        .get("x-amz-bucket-region")
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return Some(region.to_owned());
    }
    headers
        .get("location")
        .and_then(extract_region_from_location_header)
}

pub(super) fn is_expired_token_error(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        let lower = cause.to_string().to_ascii_lowercase();
        lower.contains("expiredtoken")
            || lower.contains("invalidtoken")
            || lower.contains("tokenrefreshrequired")
            || lower.contains("token has expired")
    })
}

pub(super) fn sdk_error_status<E>(error: &SdkError<E>) -> Option<u16> {
    error.raw_response().map(|raw| raw.status().as_u16())
}

pub(super) fn is_precondition_failed<E>(error: &SdkError<E>) -> bool
where
    E: ProvideErrorMetadata,
{
    sdk_error_status(error) == Some(412)
        || error
            .as_service_error()
            .and_then(|err| err.code())
            .is_some_and(|code| code.eq_ignore_ascii_case("PreconditionFailed"))
}

pub(super) fn is_conditional_conflict<E>(error: &SdkError<E>) -> bool
where
    E: ProvideErrorMetadata,
{
    if is_precondition_failed(error) {
        return true;
    }
    sdk_error_status(error) == Some(409)
        || error
            .as_service_error()
            .and_then(|err| err.code())
            .is_some_and(|code| {
                code.eq_ignore_ascii_case("ConditionalRequestConflict")
                    || code.eq_ignore_ascii_case("OperationAborted")
            })
}

pub(super) fn is_conditional_unsupported<E>(error: &SdkError<E>) -> bool
where
    E: ProvideErrorMetadata,
{
    if !matches!(sdk_error_status(error), Some(400 | 501)) {
        return false;
    }
    let code = error.as_service_error().and_then(|err| err.code());
    let code_match = code.is_some_and(|code| {
        code.eq_ignore_ascii_case("NotImplemented")
            || code.eq_ignore_ascii_case("XNotImplemented")
            || code.eq_ignore_ascii_case("InvalidArgument")
            || code.eq_ignore_ascii_case("InvalidRequest")
            || code.eq_ignore_ascii_case("UnsupportedHeader")
    });
    let message_match = error
        .as_service_error()
        .and_then(|err| err.message())
        .is_some_and(|msg| {
            let lower = msg.to_ascii_lowercase();
            lower.contains("if-none-match")
                || lower.contains("conditional")
                || lower.contains("not implemented")
                || lower.contains("unsupported")
        });
    sdk_error_status(error) == Some(501) || (code_match && message_match)
}

pub(super) fn is_not_found<E>(error: &SdkError<E>) -> bool
where
    E: ProvideErrorMetadata,
{
    sdk_error_status(error) == Some(404)
        || error
            .as_service_error()
            .and_then(|err| err.code())
            .is_some_and(|code| {
                code.eq_ignore_ascii_case("NotFound") || code.eq_ignore_ascii_case("NoSuchKey")
            })
}

fn error_display_chain(error: &dyn std::error::Error) -> String {
    let mut out = error.to_string();
    let mut current = error.source();
    while let Some(source) = current {
        let part = source.to_string();
        if !part.is_empty() && !out.contains(&part) {
            out.push_str(": ");
            out.push_str(&part);
        }
        current = source.source();
    }
    out
}

pub(super) fn format_s3_sdk_error<E>(error: &SdkError<E>) -> String
where
    E: ProvideErrorMetadata + std::error::Error + 'static,
{
    let mut parts = Vec::new();
    if let Some(status) = sdk_error_status(error) {
        parts.push(format!("HTTP {status}"));
    }
    let mut has_service_detail = false;
    if let Some(service) = error.as_service_error() {
        let code = service.code().map(str::trim).filter(|s| !s.is_empty());
        let message = service.message().map(str::trim).filter(|s| !s.is_empty());
        match (code, message) {
            (Some(code), Some(message)) => {
                has_service_detail = true;
                parts.push(format!("{code}: {message}"));
            }
            (Some(code), None) => {
                has_service_detail = true;
                parts.push(code.to_owned());
            }
            (None, Some(message)) => {
                has_service_detail = true;
                parts.push(message.to_owned());
            }
            (None, None) => {}
        }
    }
    if let Some(region) = extract_bucket_region(error) {
        parts.push(format!("x-amz-bucket-region={region}"));
    }
    if let Some(request_id) = error
        .raw_response()
        .and_then(|raw| raw.headers().get("x-amz-request-id"))
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        parts.push(format!("x-amz-request-id={request_id}"));
    }
    if !has_service_detail {
        let chain = error_display_chain(error);
        if !chain.is_empty() {
            parts.push(chain);
        }
    }
    parts.join(" · ")
}

pub(super) fn sdk_error_to_anyhow<E>(
    error: SdkError<E>,
    context_phrase: &'static str,
    allow_redirect: bool,
) -> anyhow::Error
where
    E: ProvideErrorMetadata + std::error::Error + 'static,
{
    let details = format_s3_sdk_error(&error);
    if allow_redirect && is_region_redirect_status(sdk_error_status(&error)) {
        if let Some(region) = extract_bucket_region(&error) {
            return anyhow::Error::new(BucketRegionRedirect { region, details })
                .context(UploadPhrase(context_phrase));
        }
    }
    anyhow::anyhow!("{details}").context(UploadPhrase(context_phrase))
}

pub(super) fn is_retryable_part_error<E>(error: &SdkError<E>) -> bool {
    match error {
        SdkError::TimeoutError(_) | SdkError::DispatchFailure(_) => true,
        SdkError::ServiceError(service) => {
            let status = service.raw().status().as_u16();
            status == 429 || status == 408 || status >= 500
        }
        SdkError::ResponseError(response) => {
            let status = response.raw().status().as_u16();
            status == 429 || status == 408 || status >= 500
        }
        _ => false,
    }
}

fn is_checksum_unsupported_error<E>(error: &SdkError<E>) -> bool
where
    E: ProvideErrorMetadata,
{
    if !matches!(sdk_error_status(error), Some(400 | 501)) {
        return false;
    }
    let code = error.as_service_error().and_then(|err| err.code());
    let code_match = code.is_some_and(|code| {
        matches!(
            code,
            "InvalidArgument"
                | "NotImplemented"
                | "XNotImplemented"
                | "InvalidRequest"
                | "InvalidChecksumType"
        )
    });
    let message_match = error
        .as_service_error()
        .and_then(|err| err.message())
        .is_some_and(|msg| {
            let lower = msg.to_ascii_lowercase();
            lower.contains("checksum")
                || lower.contains("composite")
                || lower.contains("not implemented")
                || lower.contains("unsupported")
        });
    code_match || message_match || code.is_none()
}

pub(super) fn backoff_delay(attempt: usize) -> Duration {
    const SCHEDULE_MS: [u64; 4] = [0, 300, 1_000, 3_000];
    let base_ms = SCHEDULE_MS[attempt.min(SCHEDULE_MS.len() - 1)];
    if base_ms == 0 {
        return Duration::ZERO;
    }
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64)
        .unwrap_or(0);
    let jitter_span = (base_ms / 5).max(1);
    let jitter_offset = seed % (jitter_span * 2 + 1);
    let adjusted = base_ms
        .saturating_sub(jitter_span)
        .saturating_add(jitter_offset);
    Duration::from_millis(adjusted)
}

fn is_definite_client_rejection<E>(error: &SdkError<E>) -> bool {
    matches!(
        error,
        SdkError::ServiceError(service)
            if matches!(service.raw().status().as_u16(), 400..=499)
                && !matches!(service.raw().status().as_u16(), 408 | 429)
    )
}

async fn drive_with_file_progress<F, T>(
    fut: F,
    source: &File,
    base_offset: u64,
    part_len: u64,
    progress: &Transfer,
) -> T
where
    F: std::future::Future<Output = T>,
{
    tokio::pin!(fut);
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let max_offset = base_offset.saturating_add(part_len);
    loop {
        tokio::select! {
            biased;
            output = &mut fut => return output,
            _ = tick.tick() => {
                if let Ok(position) = (&*source).seek(SeekFrom::Current(0)) {
                    let clamped = position.clamp(base_offset, max_offset);
                    let previous = progress.bytes.swap(clamped, Ordering::Relaxed);
                    if previous != clamped {
                        crate::ui_widgets::wake_ui();
                    }
                }
            }
        }
    }
}

async fn publish<T, E>(
    request: impl std::future::Future<Output = std::result::Result<T, SdkError<E>>>,
    progress: &Transfer,
    path: &str,
    key: &str,
    check_overwrite: bool,
    allow_redirect: bool,
) -> Result<T>
where
    E: ProvideErrorMetadata + std::error::Error + Send + Sync + 'static,
{
    tokio::select! {
        biased;
        _ = wait_cancel(progress) => Err(PublicationUnknown(path.into()).into()),
        result = tokio::time::timeout(Duration::from_secs(120), request) => {
            match result {
                Ok(Ok(value)) => Ok(value),
                Ok(Err(error)) if check_overwrite && is_precondition_failed(&error) => {
                    Err(anyhow::Error::new(AlreadyExists { key: key.to_owned() }))
                }
                Ok(Err(error)) if allow_redirect && is_region_redirect_status(sdk_error_status(&error)) => {
                    if let Some(region) = extract_bucket_region(&error) {
                        Err(anyhow::Error::new(BucketRegionRedirect {
                            region,
                            details: format_s3_sdk_error(&error),
                        }))
                    } else if is_definite_client_rejection(&error) {
                        Err(anyhow::anyhow!("{}", format_s3_sdk_error(&error)))
                    } else {
                        Err(anyhow::anyhow!("{}", format_s3_sdk_error(&error)))
                            .context(PublicationUnknown(path.into()))
                    }
                }
                Ok(Err(error)) if is_definite_client_rejection(&error) => {
                    Err(anyhow::anyhow!("{}", format_s3_sdk_error(&error)))
                }
                Ok(Err(error)) => {
                    Err(anyhow::anyhow!("{}", format_s3_sdk_error(&error)))
                        .context(PublicationUnknown(path.into()))
                }
                Err(error) => Err(anyhow::Error::new(error)).context(PublicationUnknown(path.into())),
            }
        }
    }
}

pub(super) async fn file(
    client: &Client,
    bucket: &str,
    prefix: &str,
    progress: &Transfer,
    path: std::path::PathBuf,
    overwrite_confirmed: bool,
    custom_endpoint: bool,
) -> Result<Option<String>> {
    if cancelled(progress) {
        return Ok(None);
    }
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .context(UploadPhrase("msg.07cd5da8d2d123eb"))?;
    let key = format!("{prefix}{name}");
    ensure!(key.len() <= 1024, UploadPhrase("msg.b6c02959c051c3fe"));
    let (source, initial) = open_source(&path)?;
    ensure!(
        initial.size <= MAX_PART * MAX_PARTS,
        UploadPhrase("msg.a91d6dcaafa43b5f")
    );
    progress.total.store(initial.size, Ordering::Release);
    progress.bytes.store(0, Ordering::Release);
    crate::ui_widgets::wake_ui();
    let allow_redirect = !custom_endpoint;
    if initial.size <= PART_SIZE {
        let object_uri = format!("s3://{bucket}/{key}");
        let mut attempt = 0usize;
        let response = loop {
            ensure!(
                stamp_file(&source)? == initial,
                UploadPhrase("msg.d4954a320a4a10c5")
            );
            if cancelled(progress) {
                if attempt == 0 {
                    return Ok(None);
                }
                return Err(PublicationUnknown(object_uri).into());
            }
            progress.bytes.store(0, Ordering::Release);
            crate::ui_widgets::wake_ui();
            let body = if initial.size == 0 {
                ByteStream::from_static(b"")
            } else {
                (&source).seek(SeekFrom::Start(0))?;
                let stream_file = tokio::fs::File::from_std(source.try_clone()?);
                ByteStream::read_from()
                    .file(stream_file)
                    .offset(0)
                    .length(Length::Exact(initial.size))
                    .buffer_size(STREAM_BUFFER_SIZE)
                    .build()
                    .await
                    .context(UploadPhrase("msg.85ae6a6962b0cd50"))?
            };
            let mut request = client.put_object().bucket(bucket).key(&key).body(body);
            if !overwrite_confirmed {
                request = request.if_none_match("*");
            }
            let outcome = drive_with_file_progress(
                async {
                    tokio::select! {
                        biased;
                        _ = wait_cancel(progress) => None,
                        result = tokio::time::timeout(Duration::from_secs(120), request.send()) => Some(result),
                    }
                },
                &source,
                0,
                initial.size,
                progress,
            )
            .await;
            let Some(outcome) = outcome else {
                return Err(PublicationUnknown(object_uri).into());
            };
            match outcome {
                Ok(Ok(value)) => break value,
                Ok(Err(error)) if !overwrite_confirmed && is_precondition_failed(&error) => {
                    return Err(anyhow::Error::new(AlreadyExists { key: key.clone() }));
                }
                Ok(Err(error))
                    if allow_redirect && is_region_redirect_status(sdk_error_status(&error)) =>
                {
                    if let Some(region) = extract_bucket_region(&error) {
                        return Err(anyhow::Error::new(BucketRegionRedirect {
                            region,
                            details: format_s3_sdk_error(&error),
                        }));
                    }
                    if is_definite_client_rejection(&error) {
                        return Err(anyhow::anyhow!("{}", format_s3_sdk_error(&error)));
                    }
                    return Err(anyhow::anyhow!("{}", format_s3_sdk_error(&error)))
                        .context(PublicationUnknown(object_uri));
                }
                Ok(Err(error)) if attempt < 4 && is_retryable_part_error(&error) => {
                    let delay = backoff_delay(attempt);
                    attempt += 1;
                    tokio::select! {
                        biased;
                        _ = wait_cancel(progress) => return Err(PublicationUnknown(object_uri).into()),
                        _ = tokio::time::sleep(delay) => {}
                    }
                }
                Err(_) if attempt < 4 => {
                    let delay = backoff_delay(attempt);
                    attempt += 1;
                    tokio::select! {
                        biased;
                        _ = wait_cancel(progress) => return Err(PublicationUnknown(object_uri).into()),
                        _ = tokio::time::sleep(delay) => {}
                    }
                }
                Ok(Err(error)) if is_definite_client_rejection(&error) => {
                    return Err(anyhow::anyhow!("{}", format_s3_sdk_error(&error)));
                }
                Ok(Err(error)) => {
                    return Err(anyhow::anyhow!("{}", format_s3_sdk_error(&error)))
                        .context(PublicationUnknown(object_uri));
                }
                Err(elapsed) => {
                    return Err(anyhow::Error::new(elapsed))
                        .context(PublicationUnknown(object_uri));
                }
            }
        };
        progress.bytes.store(initial.size, Ordering::Release);
        crate::ui_widgets::wake_ui();
        return Ok(Some(receipt(
            bucket,
            &key,
            response.e_tag(),
            response.version_id(),
        )));
    }
    if !overwrite_confirmed {
        match tokio::time::timeout(
            Duration::from_secs(10),
            client.head_object().bucket(bucket).key(&key).send(),
        )
        .await
        {
            Ok(Ok(_)) => return Err(anyhow::Error::new(AlreadyExists { key })),
            Ok(Err(error))
                if allow_redirect && is_region_redirect_status(sdk_error_status(&error)) =>
            {
                if let Some(region) = extract_bucket_region(&error) {
                    return Err(anyhow::Error::new(BucketRegionRedirect {
                        region,
                        details: format_s3_sdk_error(&error),
                    })
                    .context(UploadPhrase("msg.63cd276ace4f76e5")));
                }
            }
            _ => {}
        }
    }
    let mut use_sha256_checksum = true;
    let opened = match tokio::time::timeout(
        Duration::from_secs(25),
        client
            .create_multipart_upload()
            .bucket(bucket)
            .key(&key)
            .checksum_algorithm(ChecksumAlgorithm::Sha256)
            .checksum_type(ChecksumType::Composite)
            .send(),
    )
    .await
    .context(UploadPhrase("msg.33b38f271ee75a8a"))?
    {
        Ok(opened) => opened,
        Err(error) if custom_endpoint && is_checksum_unsupported_error(&error) => {
            use_sha256_checksum = false;
            tokio::time::timeout(
                Duration::from_secs(25),
                client
                    .create_multipart_upload()
                    .bucket(bucket)
                    .key(&key)
                    .send(),
            )
            .await
            .context(UploadPhrase("msg.33b38f271ee75a8a"))?
            .map_err(|err| sdk_error_to_anyhow(err, "msg.63cd276ace4f76e5", allow_redirect))?
        }
        Err(error) => {
            return Err(sdk_error_to_anyhow(
                error,
                "msg.63cd276ace4f76e5",
                allow_redirect,
            ));
        }
    };
    let id = opened
        .upload_id()
        .context(UploadPhrase("msg.82c2c811786d873a"))?;
    let outcome = multipart(
        client,
        bucket,
        &key,
        id,
        &source,
        initial,
        progress,
        None,
        overwrite_confirmed,
        use_sha256_checksum,
        allow_redirect,
    )
    .await;
    if let Ok(Some(receipt)) = &outcome {
        return Ok(Some(receipt.clone()));
    }
    if outcome
        .as_ref()
        .err()
        .is_some_and(|error| error.downcast_ref::<PublicationUnknown>().is_some())
    {
        return outcome;
    }

    let mut last_abort_error: Option<String> = None;
    for attempt in 0..3usize {
        let aborted = tokio::time::timeout(
            Duration::from_secs(25),
            client
                .abort_multipart_upload()
                .bucket(bucket)
                .key(&key)
                .upload_id(id)
                .send(),
        )
        .await;
        match aborted {
            Ok(Ok(_)) => {
                last_abort_error = None;
                break;
            }
            Ok(Err(error)) => {
                let retryable = is_retryable_part_error(&error);
                last_abort_error = Some(format!(
                    "s3://{bucket}/{key} (upload_id={id}): {}",
                    format_s3_sdk_error(&error)
                ));
                if !retryable || attempt == 2 {
                    break;
                }
            }
            Err(error) => {
                last_abort_error = Some(format!("s3://{bucket}/{key} (upload_id={id}): {error}"));
                if attempt == 2 {
                    break;
                }
            }
        }
        tokio::time::sleep(backoff_delay(attempt)).await;
    }
    if let Some(failure) = last_abort_error {
        return match outcome {
            Err(error) => Err(error).context(AbortFailure(failure)),
            Ok(_) => Err(anyhow::anyhow!(AbortFailure(failure))),
        };
    }
    outcome.map(|_| None)
}

fn part_timeout(part_bytes: u64) -> Duration {
    let scaled_secs = part_bytes.div_ceil(64 * 1024);
    Duration::from_secs(scaled_secs.clamp(300, 6 * 3600))
}

#[allow(clippy::too_many_arguments)]
async fn multipart(
    client: &Client,
    bucket: &str,
    key: &str,
    id: &str,
    source: &File,
    initial: Stamp,
    progress: &Transfer,
    part_timeout_override: Option<Duration>,
    overwrite_confirmed: bool,
    use_sha256_checksum: bool,
    allow_redirect: bool,
) -> Result<Option<String>> {
    let part_size = part_size(initial.size);
    let mut parts = Vec::new();
    let mut offset = 0;
    while offset < initial.size {
        if cancelled(progress) {
            return Ok(None);
        }
        ensure!(
            stamp_file(source)? == initial,
            UploadPhrase("msg.f0ed0aa8fd0d5074")
        );
        let count = part_size.min(initial.size - offset);
        let number = parts.len() as i32 + 1;
        let timeout = part_timeout_override.unwrap_or_else(|| part_timeout(count));
        let response = {
            let mut attempt = 0usize;
            loop {
                if cancelled(progress) {
                    return Ok(None);
                }
                ensure!(
                    stamp_file(source)? == initial,
                    UploadPhrase("msg.f0ed0aa8fd0d5074")
                );
                progress.bytes.store(offset, Ordering::Release);
                crate::ui_widgets::wake_ui();
                (&*source).seek(SeekFrom::Start(offset))?;
                let part_file = tokio::fs::File::from_std(source.try_clone()?);
                let body = ByteStream::read_from()
                    .file(part_file)
                    .offset(offset)
                    .length(Length::Exact(count))
                    .buffer_size(STREAM_BUFFER_SIZE)
                    .build()
                    .await
                    .context(UploadPhrase("msg.85ae6a6962b0cd50"))?;
                let mut builder = client
                    .upload_part()
                    .bucket(bucket)
                    .key(key)
                    .upload_id(id)
                    .part_number(number)
                    .body(body);
                if use_sha256_checksum {
                    builder = builder.checksum_algorithm(ChecksumAlgorithm::Sha256);
                }
                let request = builder.send();
                let outcome = drive_with_file_progress(
                    async {
                        tokio::select! {
                            biased;
                            _ = wait_cancel(progress) => None,
                            result = tokio::time::timeout(timeout, request) => Some(result),
                        }
                    },
                    source,
                    offset,
                    count,
                    progress,
                )
                .await;
                let Some(outcome) = outcome else {
                    return Ok(None);
                };
                match outcome {
                    Ok(Ok(response)) => break response,
                    Ok(Err(error)) if attempt < 4 && is_retryable_part_error(&error) => {
                        attempt += 1;
                        progress.bytes.store(offset, Ordering::Release);
                        crate::ui_widgets::wake_ui();
                    }
                    Err(_) if attempt < 4 => {
                        attempt += 1;
                        progress.bytes.store(offset, Ordering::Release);
                        crate::ui_widgets::wake_ui();
                    }
                    Ok(Err(error)) => {
                        if allow_redirect && is_region_redirect_status(sdk_error_status(&error)) {
                            if let Some(region) = extract_bucket_region(&error) {
                                return Err(anyhow::Error::new(BucketRegionRedirect {
                                    region,
                                    details: format_s3_sdk_error(&error),
                                })
                                .context(UploadPart(number)));
                            }
                        }
                        return Err(anyhow::anyhow!("{}", format_s3_sdk_error(&error)))
                            .with_context(|| UploadPart(number));
                    }
                    Err(elapsed) => {
                        return Err(anyhow::Error::from(elapsed))
                            .with_context(|| UploadPart(number));
                    }
                }
                tokio::select! {
                    biased;
                    _ = wait_cancel(progress) => return Ok(None),
                    _ = tokio::time::sleep(backoff_delay(attempt - 1)) => {}
                }
            }
        };
        let etag = response
            .e_tag()
            .context(UploadPhrase("msg.6fc2368964739dae"))?;
        let mut part = CompletedPart::builder().part_number(number).e_tag(etag);
        if use_sha256_checksum {
            let checksum = response
                .checksum_sha256()
                .context(UploadPhrase("msg.d3193b6fe6443a8a"))?;
            part = part.checksum_sha256(checksum);
        }
        parts.push(part.build());
        offset += count;
        progress.bytes.store(offset, Ordering::Release);
        crate::ui_widgets::wake_ui();
    }
    ensure!(
        stamp_file(source)? == initial,
        UploadPhrase("msg.f0ed0aa8fd0d5074")
    );
    if cancelled(progress) {
        return Ok(None);
    }
    let completed = CompletedMultipartUpload::builder()
        .set_parts(Some(parts))
        .build();
    let mut complete = client
        .complete_multipart_upload()
        .bucket(bucket)
        .key(key)
        .upload_id(id)
        .multipart_upload(completed);
    if !overwrite_confirmed {
        complete = complete.if_none_match("*");
    }
    let response = publish(
        complete.send(),
        progress,
        &format!("s3://{bucket}/{key}"),
        key,
        !overwrite_confirmed,
        allow_redirect,
    )
    .await?;
    Ok(Some(receipt(
        bucket,
        key,
        response.e_tag(),
        response.version_id(),
    )))
}

fn receipt(bucket: &str, key: &str, etag: Option<&str>, version: Option<&str>) -> String {
    format!(
        "s3://{bucket}/{key} · ETag={} · VersionId={}",
        etag.unwrap_or("-"),
        version.unwrap_or("-")
    )
}

fn part_size(size: u64) -> u64 {
    PART_SIZE.max(size.div_ceil(MAX_PARTS))
}

fn open_source(path: &Path) -> Result<(File, Stamp)> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000);
    }
    let file = options
        .open(path)
        .context(UploadPhrase("msg.2fc6c99e377780dd"))?;
    let initial = stamp_file(&file)?;
    Ok((file, initial))
}

fn stamp_file(file: &File) -> Result<Stamp> {
    let metadata = file
        .metadata()
        .context(UploadPhrase("msg.2fc6c99e377780dd"))?;
    ensure!(
        metadata.is_file() && !crate::sftp::local_link(&metadata),
        UploadPhrase("msg.2fdbce7f4fe0b3c2")
    );
    Ok(local_stamp(&metadata))
}

fn cancelled(progress: &Transfer) -> bool {
    progress.cancel.load(Ordering::Relaxed)
}


