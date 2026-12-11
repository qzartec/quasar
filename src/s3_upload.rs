use super::{wait_cancel, Transfer};
use crate::transfer_stage::{local_stamp, Stamp};
use anyhow::{ensure, Context, Result};
use aws_sdk_s3::{
    error::DisplayErrorContext,
    primitives::{ByteStream, Length},
    types::{ChecksumAlgorithm, ChecksumType, CompletedMultipartUpload, CompletedPart},
    Client,
};
use std::{
    fs::{self, File},
    io::Read,
    path::Path,
    sync::atomic::Ordering,
    time::Duration,
};

const PART_SIZE: u64 = 16 * 1024 * 1024;
const MAX_PART: u64 = 5 * 1024 * 1024 * 1024;
const MAX_PARTS: u64 = 10_000;

#[derive(Debug)]
pub(super) struct UploadPhrase(pub(super) &'static str);
impl std::fmt::Display for UploadPhrase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(crate::i18n::text(self.0))
    }
}
impl std::error::Error for UploadPhrase {}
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
fn is_retryable_part_error<E>(error: &aws_sdk_s3::error::SdkError<E>) -> bool {
    match error {
        aws_sdk_s3::error::SdkError::TimeoutError(_)
        | aws_sdk_s3::error::SdkError::DispatchFailure(_) => true,
        aws_sdk_s3::error::SdkError::ServiceError(service) => {
            let status = service.raw().status().as_u16();
            status == 429 || status == 408 || status >= 500
        }
        aws_sdk_s3::error::SdkError::ResponseError(response) => {
            let status = response.raw().status().as_u16();
            status == 429 || status == 408 || status >= 500
        }
        _ => false,
    }
}

fn backoff_delay(attempt: usize) -> Duration {
    let base_ms = 250u64.saturating_mul(1u64 << attempt.min(4));
    let jitter = (std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64)
        .unwrap_or(0))
        % 100;
    Duration::from_millis(base_ms + jitter)
}

fn is_definite_client_rejection<E>(error: &aws_sdk_s3::error::SdkError<E>) -> bool {
    matches!(
        error,
        aws_sdk_s3::error::SdkError::ServiceError(service)
            if matches!(service.raw().status().as_u16(), 400..=499)
                && !matches!(service.raw().status().as_u16(), 408 | 429)
    )
}

async fn publish<T, E>(
    request: impl std::future::Future<
        Output = std::result::Result<T, aws_sdk_s3::error::SdkError<E>>,
    >,
    progress: &Transfer,
    path: &str,
) -> Result<T>
where
    E: std::error::Error + Send + Sync + 'static,
{
    tokio::select! {
        biased;
        _ = wait_cancel(progress) => Err(PublicationUnknown(path.into()).into()),
        result = tokio::time::timeout(Duration::from_secs(120), request) => {
            match result {
                Ok(Ok(value)) => Ok(value),
                Ok(Err(error)) if is_definite_client_rejection(&error) => {
                    Err(anyhow::Error::new(error))
                }
                Ok(Err(error)) => Err(anyhow::Error::new(error)).context(PublicationUnknown(path.into())),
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
    progress.total.store(initial.size, Ordering::Relaxed);
    if initial.size <= PART_SIZE {
        let mut bytes = Vec::with_capacity(initial.size as usize);
        (&source)
            .take(initial.size + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 == initial.size && stamp_file(&source)? == initial,
            UploadPhrase("msg.d4954a320a4a10c5")
        );
        if cancelled(progress) {
            return Ok(None);
        }
        let response = publish(
            client
                .put_object()
                .bucket(bucket)
                .key(&key)
                .if_none_match("*")
                .body(ByteStream::from(bytes))
                .send(),
            progress,
            &format!("s3://{bucket}/{key}"),
        )
        .await?;
        progress.bytes.store(initial.size, Ordering::Relaxed);
        return Ok(Some(receipt(
            bucket,
            &key,
            response.e_tag(),
            response.version_id(),
        )));
    }
    // Fast pre-flight existence check before initiating a potentially multi-GB multipart upload.
    // Proceed on 404/403 (e.g. write-only credentials); CompleteMultipartUpload still enforces if_none_match("*").
    if let Ok(Ok(_)) = tokio::time::timeout(
        Duration::from_secs(10),
        client.head_object().bucket(bucket).key(&key).send(),
    )
    .await
    {
        anyhow::bail!(UploadPhrase("msg.a45ee17f681f2c89"));
    }
    let opened = tokio::time::timeout(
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
    .context(UploadPhrase("msg.63cd276ace4f76e5"))?;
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
                    DisplayErrorContext(&error)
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
                let part_file = tokio::fs::File::from_std(source.try_clone()?);
                let body = ByteStream::read_from()
                    .file(part_file)
                    .offset(offset)
                    .length(Length::Exact(count))
                    .build()
                    .await
                    .context(UploadPhrase("msg.85ae6a6962b0cd50"))?;
                let request = client
                    .upload_part()
                    .bucket(bucket)
                    .key(key)
                    .upload_id(id)
                    .part_number(number)
                    .checksum_algorithm(ChecksumAlgorithm::Sha256)
                    .body(body)
                    .send();
                let outcome = tokio::select! {
                    biased;
                    _ = wait_cancel(progress) => return Ok(None),
                    result = tokio::time::timeout(timeout, request) => result,
                };
                match outcome {
                    Ok(Ok(response)) => break response,
                    Ok(Err(error)) if attempt < 3 && is_retryable_part_error(&error) => {
                        attempt += 1;
                    }
                    Err(_) if attempt < 3 => {
                        attempt += 1;
                    }
                    Ok(Err(error)) => {
                        return Err(anyhow::anyhow!("{}", DisplayErrorContext(&error)))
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
        let checksum = response
            .checksum_sha256()
            .context(UploadPhrase("msg.d3193b6fe6443a8a"))?;
        parts.push(
            CompletedPart::builder()
                .part_number(number)
                .e_tag(etag)
                .checksum_sha256(checksum)
                .build(),
        );
        offset += count;
        progress.bytes.store(offset, Ordering::Relaxed);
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
    let response = publish(
        client
            .complete_multipart_upload()
            .bucket(bucket)
            .key(key)
            .upload_id(id)
            .if_none_match("*")
            .multipart_upload(completed)
            .send(),
        progress,
        &format!("s3://{bucket}/{key}"),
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


