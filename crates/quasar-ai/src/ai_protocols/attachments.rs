use super::*;
use sha2::{Digest, Sha256};
use zeroize::Zeroize;
#[derive(Debug)]
struct ImagePhrase(&'static str);
impl std::fmt::Display for ImagePhrase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(crate::i18n::text(self.0))
    }
}
impl std::error::Error for ImagePhrase {}
pub const MAX_IMAGE_ATTACHMENTS: usize = 4;
pub const MAX_IMAGE_ATTACHMENT_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_IMAGE_ATTACHMENTS_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_IMAGE_REQUEST_BYTES: usize = 24 * 1024 * 1024;
#[derive(Clone)]
pub struct ImageAttachment {
    mime: String,
    bytes: std::sync::Arc<zeroize::Zeroizing<Vec<u8>>>,
    width: u32,
    height: u32,
    digest: String,
}
impl std::fmt::Debug for ImageAttachment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageAttachment")
            .field("mime", &self.mime)
            .field("bytes", &self.bytes.len())
            .field("dimensions", &(self.width, self.height))
            .field("sha256", &self.digest)
            .finish()
    }
}
pub fn validate_image_bytes(
    mime: &str,
    bytes: &[u8],
    max_bytes: usize,
) -> Result<(u32, u32, &'static str)> {
    ensure!(
        max_bytes > 0 && max_bytes <= 16 * 1024 * 1024,
        ImagePhrase("msg.7d02dd8ed91fa25c")
    );
    ensure!(
        !bytes.is_empty() && bytes.len() <= max_bytes,
        ImagePhrase("msg.7de6bf0f377e2646")
    );
    let canonical = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        "image/jpeg"
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        "image/webp"
    } else {
        bail!(ImagePhrase("msg.7a0f9e676009b07d"))
    };
    ensure!(
        mime == canonical || mime == "image/auto",
        ImagePhrase("msg.1f6f70fed2c99ac1")
    );
    let format = match canonical {
        "image/png" if bytes.starts_with(b"\x89PNG\r\n\x1a\n") => image::ImageFormat::Png,
        "image/jpeg" if bytes.starts_with(&[0xff, 0xd8, 0xff]) => image::ImageFormat::Jpeg,
        "image/webp" if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") => {
            image::ImageFormat::WebP
        }
        _ => bail!(ImagePhrase("msg.ddedf65fa10289f3")),
    };
    let (w, h) = image::ImageReader::with_format(std::io::Cursor::new(bytes), format)
        .into_dimensions()
        .map_err(|_| anyhow::anyhow!(ImagePhrase("msg.c2b225478a711046")))?;
    ensure!(
        w > 0 && h > 0 && w <= 8192 && h <= 8192 && u64::from(w) * u64::from(h) <= 32 * 1024 * 1024,
        ImagePhrase("msg.16b3261a0b0528db")
    );
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(256 * 1024 * 1024);
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
    reader.limits(limits);
    reader
        .decode()
        .map_err(|_| anyhow::anyhow!(ImagePhrase("msg.341414cfeae32a06")))?;
    Ok((w, h, canonical))
}

#[cfg_attr(not(test), allow(dead_code))]
impl ImageAttachment {
    pub fn from_bytes(mime: &str, mut bytes: Vec<u8>) -> Result<Self> {
        if !matches!(mime, "image/png" | "image/jpeg" | "image/webp") {
            bytes.zeroize();
            bail!(ImagePhrase("msg.817c27d2da7177cf"));
        }
        let (width, height, _) =
            match validate_image_bytes(mime, &bytes, MAX_IMAGE_ATTACHMENT_BYTES) {
                Ok(value) => value,
                Err(error) => {
                    bytes.zeroize();
                    return Err(error);
                }
            };
        let digest = format!("{:x}", Sha256::digest(&bytes));
        Ok(Self {
            mime: mime.into(),
            bytes: std::sync::Arc::new(zeroize::Zeroizing::new(bytes)),
            width,
            height,
            digest,
        })
    }
    pub fn mime(&self) -> &str {
        &self.mime
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn digest_sha256(&self) -> &str {
        &self.digest
    }
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn into_parts(self) -> (String, Vec<u8>) {
        let bytes = match std::sync::Arc::try_unwrap(self.bytes) {
            Ok(mut bytes) => std::mem::take(&mut *bytes),
            Err(shared) => shared.as_slice().to_vec(),
        };
        (self.mime, bytes)
    }
    pub(super) fn inline_data(&self) -> Value {
        use base64::Engine;
        json!({"mimeType":self.mime,"data":base64::engine::general_purpose::STANDARD.encode(self.bytes())})
    }
    pub(super) fn data_uri(&self) -> String {
        use base64::Engine;
        format!(
            "data:{};base64,{}",
            self.mime,
            base64::engine::general_purpose::STANDARD.encode(self.bytes())
        )
    }
}
pub(super) fn validate_attachments(images: &[ImageAttachment]) -> Result<()> {
    ensure!(
        images.len() <= MAX_IMAGE_ATTACHMENTS,
        ImagePhrase("msg.ee32b0382382e922")
    );
    ensure!(
        images
            .iter()
            .try_fold(0usize, |n, a| n.checked_add(a.bytes.len()))
            .is_some_and(|n| n <= MAX_IMAGE_ATTACHMENTS_BYTES),
        ImagePhrase("msg.b0ad82e3e14c677f")
    );
    Ok(())
}
#[derive(Clone)]
pub struct MediaBody {
    pub content_type: String,
    pub bytes: Vec<u8>,
}
impl std::fmt::Debug for MediaBody {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MediaBody")
            .field("content_type", &self.content_type)
            .field("byte_count", &self.bytes.len())
            .finish()
    }
}
impl Drop for MediaBody {
    fn drop(&mut self) {
        self.bytes.zeroize();
    }
}
pub(super) fn multipart(
    fields: &[(&str, String)],
    files: &[(&str, &ImageAttachment)],
) -> Result<MediaBody> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NONCE: AtomicU64 = AtomicU64::new(0);
    let boundary = loop {
        let candidate = format!(
            "qzartec-image-{}-{}",
            std::process::id(),
            NONCE.fetch_add(1, Ordering::Relaxed)
        );
        if !fields.iter().any(|(_, v)| v.contains(&candidate))
            && !files.iter().any(|(_, a)| {
                a.bytes
                    .windows(candidate.len())
                    .any(|w| w == candidate.as_bytes())
            })
        {
            break candidate;
        }
    };
    let mut bytes = Vec::new();
    for (name, value) in fields {
        ensure!(
            name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
            ImagePhrase("msg.af261059abb4ecd2")
        );
        bytes.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").as_bytes());
    }
    for (i, (name, attachment)) in files.iter().enumerate() {
        ensure!(
            name.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '[' | ']')),
            ImagePhrase("msg.5e6c01b16c9495b6")
        );
        let extension = match attachment.mime.as_str() {
            "image/png" => "png",
            "image/jpeg" => "jpg",
            "image/webp" => "webp",
            _ => bail!(ImagePhrase("msg.53f0cb97db77e389")),
        };
        bytes.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"image{i}.{extension}\"\r\nContent-Type: {}\r\n\r\n",attachment.mime).as_bytes());
        bytes.extend_from_slice(&attachment.bytes);
        bytes.extend_from_slice(b"\r\n");
    }
    bytes.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    ensure!(
        bytes.len() <= MAX_IMAGE_REQUEST_BYTES,
        ImagePhrase("msg.9de48cc05a67cd77")
    );
    Ok(MediaBody {
        content_type: format!("multipart/form-data; boundary={boundary}"),
        bytes,
    })
}
