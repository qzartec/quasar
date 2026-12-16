use anyhow::{anyhow, bail, Result};
use flate2::read::GzDecoder;

use std::{
    collections::HashMap,
    io::{Read, Write},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};

pub const TAR_MAX_SINGLE_FILE_BYTES: u64 = 64 * 1024 * 1024;
pub const TAR_SMALL_AVG_THRESHOLD: u64 = 256 * 1024;
pub const TAR_START_TIMEOUT: Duration = Duration::from_secs(30);
pub const TAR_STALL_TIMEOUT: Duration = Duration::from_secs(15);

const TAR_BLOCK_SIZE: usize = 512;
const TAR_MAX_OCTAL_SIZE: u64 = 0o77_777_777_777;

const COMPRESSED_EXTENSIONS: &[&str] = &[
    "zip", "gz", "zst", "xz", "bz2", "7z", "rar", "jpg", "jpeg", "png", "webp", "mp4", "mkv",
    "mp3", "pdf", "woff2", "rpm", "deb", "apk",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TarStreamDecision {
    pub use_tar: bool,
    pub use_gzip: bool,
}

fn is_already_compressed_name(name: &str) -> bool {
    let Some(dot_idx) = name.rfind('.') else {
        return false;
    };
    let ext = &name[dot_idx + 1..];
    if ext.is_empty() || ext.contains('/') || ext.contains('\\') {
        return false;
    }
    COMPRESSED_EXTENSIONS
        .iter()
        .any(|known| ext.eq_ignore_ascii_case(known))
}

pub fn decide_tar_stream(files: &[(String, u64)], is_resume: bool) -> TarStreamDecision {
    if is_resume || files.is_empty() {
        return TarStreamDecision {
            use_tar: false,
            use_gzip: false,
        };
    }

    let mut total_bytes = 0u64;
    let mut compressed_bytes = 0u64;
    for (name, size) in files {
        if *size >= TAR_MAX_SINGLE_FILE_BYTES {
            return TarStreamDecision {
                use_tar: false,
                use_gzip: false,
            };
        }
        total_bytes = total_bytes.saturating_add(*size);
        if is_already_compressed_name(name) {
            compressed_bytes = compressed_bytes.saturating_add(*size);
        }
    }

    let count = files.len();
    let avg_size = total_bytes / (count as u64);
    let use_tar = count >= 8 || (count >= 2 && avg_size <= TAR_SMALL_AVG_THRESHOLD);
    if !use_tar {
        return TarStreamDecision {
            use_tar: false,
            use_gzip: false,
        };
    }

    let mostly_compressed = total_bytes > 0
        && (compressed_bytes as u128).saturating_mul(100)
            >= (total_bytes as u128).saturating_mul(80);

    TarStreamDecision {
        use_tar: true,
        use_gzip: !mostly_compressed,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TarCapability {
    Available,
    Unavailable,
}

#[derive(Default)]
pub struct TarCapabilityCache {
    sessions: Mutex<HashMap<String, TarCapability>>,
}

impl TarCapabilityCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, session_key: &str) -> Option<TarCapability> {
        self.sessions
            .lock()
            .ok()
            .and_then(|guard| guard.get(session_key).copied())
    }

    pub fn set(&self, session_key: &str, capability: TarCapability) {
        if let Ok(mut guard) = self.sessions.lock() {
            guard.insert(session_key.to_owned(), capability);
        }
    }

    pub fn get_or_probe<F>(&self, session_key: &str, probe: F) -> TarCapability
    where
        F: FnOnce() -> bool,
    {
        if let Some(cached) = self.get(session_key) {
            return cached;
        }
        let cap = if probe() {
            TarCapability::Available
        } else {
            TarCapability::Unavailable
        };
        self.set(session_key, cap);
        cap
    }
}

pub struct TarStreamWatchdog {
    started_at: Instant,
    last_activity: Instant,
    received_any: bool,
    start_timeout: Duration,
    stall_timeout: Duration,
}

impl TarStreamWatchdog {
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            started_at: now,
            last_activity: now,
            received_any: false,
            start_timeout: TAR_START_TIMEOUT,
            stall_timeout: TAR_STALL_TIMEOUT,
        }
    }

    pub fn mark_progress(&mut self) {
        self.received_any = true;
        self.last_activity = Instant::now();
    }

    pub fn check(&self, cancel: &AtomicBool) -> Result<()> {
        if cancel.load(Ordering::Relaxed) {
            bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
        }
        let now = Instant::now();
        if !self.received_any {
            if now.duration_since(self.started_at) >= self.start_timeout {
                bail!(crate::file_ops::LocalizedFileError("msg.1def8274a1869212"));
            }
        } else if now.duration_since(self.last_activity) >= self.stall_timeout {
            bail!(crate::file_ops::LocalizedFileError("msg.1def8274a1869212"));
        }
        Ok(())
    }
}

impl Default for TarStreamWatchdog {
    fn default() -> Self {
        Self::new()
    }
}

pub fn run_with_tar_fallback<T, FStream, FFallback>(
    decision: TarStreamDecision,
    stream_op: FStream,
    fallback_op: FFallback,
) -> Result<T>
where
    FStream: FnOnce(bool) -> Result<T>,
    FFallback: FnOnce() -> Result<T>,
{
    if decision.use_tar {
        if let Ok(value) = stream_op(decision.use_gzip) {
            return Ok(value);
        }
    }
    fallback_op()
}

fn validate_tar_rel_path(path: &str) -> Result<String> {
    let normalized = path.replace('\\', "/");
    let trimmed = normalized.trim_end_matches('/');
    if trimmed.is_empty() || trimmed.starts_with('/') || trimmed.contains('\0') {
        bail!(crate::file_ops::LocalizedFileError("msg.d729ae2a568cc47b"));
    }
    for component in trimmed.split('/') {
        if component.is_empty() || component == "." || component == ".." {
            bail!(crate::file_ops::LocalizedFileError("msg.d729ae2a568cc47b"));
        }
    }
    Ok(trimmed.to_owned())
}

fn write_octal(field: &mut [u8], value: u64) -> Result<()> {
    let width = field.len().saturating_sub(1);
    let formatted = format!("{value:0width$o}");
    if formatted.len() > width {
        bail!(crate::file_ops::LocalizedFileError("msg.24090d24a628838f"));
    }
    field.fill(0);
    field[..formatted.len()].copy_from_slice(formatted.as_bytes());
    Ok(())
}

fn parse_octal(field: &[u8]) -> Result<u64> {
    let end = field
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(field.len());
    let text = std::str::from_utf8(&field[..end])
        .map_err(|_| anyhow!(crate::file_ops::LocalizedFileError("msg.053e94142fa0b947")))?
        .trim();
    if text.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(text, 8)
        .map_err(|_| anyhow!(crate::file_ops::LocalizedFileError("msg.053e94142fa0b947")))
}

fn header_checksum(header: &[u8; TAR_BLOCK_SIZE]) -> u32 {
    let mut sum = 0u32;
    for (idx, &byte) in header.iter().enumerate() {
        if (148..156).contains(&idx) {
            sum += u32::from(b' ');
        } else {
            sum += u32::from(byte);
        }
    }
    sum
}

fn encode_pax_record(key: &str, value: &str) -> Vec<u8> {
    let body = format!(" {key}={value}\n");
    let mut total = body.len() + 1;
    loop {
        let digits = total.to_string().len();
        let candidate = digits + body.len();
        if candidate == total {
            let mut out = Vec::with_capacity(total);
            out.extend_from_slice(total.to_string().as_bytes());
            out.extend_from_slice(body.as_bytes());
            return out;
        }
        total = candidate;
    }
}

fn ascii_fallback_name(path: &str, max_len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(path.len().min(max_len));
    for byte in path.bytes() {
        if out.len() >= max_len {
            break;
        }
        if byte.is_ascii_graphic() || byte == b' ' {
            out.push(byte);
        } else {
            out.push(b'_');
        }
    }
    if out.is_empty() {
        out.extend_from_slice(b"entry");
    }
    out
}

fn build_ustar_header(
    name_bytes: &[u8],
    mode: u32,
    size: u64,
    mtime: u64,
    typeflag: u8,
) -> Result<[u8; TAR_BLOCK_SIZE]> {
    let mut header = [0u8; TAR_BLOCK_SIZE];
    let copy_len = name_bytes.len().min(100);
    header[..copy_len].copy_from_slice(&name_bytes[..copy_len]);
    write_octal(&mut header[100..108], u64::from(mode & 0o7777))?;
    write_octal(&mut header[108..116], 0)?;
    write_octal(&mut header[116..124], 0)?;
    write_octal(&mut header[124..136], size.min(TAR_MAX_OCTAL_SIZE))?;
    write_octal(&mut header[136..148], mtime)?;
    header[148..156].fill(b' ');
    header[156] = typeflag;
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    write_octal(&mut header[329..337], 0)?;
    write_octal(&mut header[337..345], 0)?;

    let checksum = header_checksum(&header);
    let formatted = format!("{checksum:06o}\0 ");
    header[148..156].copy_from_slice(formatted.as_bytes());
    Ok(header)
}

pub struct UstarWriter<W: Write> {
    inner: W,
    finished: bool,
}

impl<W: Write> UstarWriter<W> {
    pub fn new(inner: W) -> Self {
        Self {
            inner,
            finished: false,
        }
    }

    fn write_padding(&mut self, written: u64) -> Result<()> {
        let rem = (written % (TAR_BLOCK_SIZE as u64)) as usize;
        if rem != 0 {
            let pad = TAR_BLOCK_SIZE - rem;
            let zeros = [0u8; TAR_BLOCK_SIZE];
            self.inner.write_all(&zeros[..pad])?;
        }
        Ok(())
    }

    fn write_pax_header(&mut self, rel_path: &str, size: u64) -> Result<()> {
        let mut pax_data = Vec::new();
        pax_data.extend_from_slice(&encode_pax_record("path", rel_path));
        if size > TAR_MAX_OCTAL_SIZE {
            pax_data.extend_from_slice(&encode_pax_record("size", &size.to_string()));
        }
        let pax_name = format!(
            "PaxHeaders/{}",
            String::from_utf8_lossy(&ascii_fallback_name(rel_path, 80))
        );
        let header = build_ustar_header(
            pax_name.as_bytes(),
            0o644,
            pax_data.len() as u64,
            0,
            b'x',
        )?;
        self.inner.write_all(&header)?;
        self.inner.write_all(&pax_data)?;
        self.write_padding(pax_data.len() as u64)?;
        Ok(())
    }

    pub fn append_file(
        &mut self,
        rel_path: &str,
        data: &[u8],
        mode: u32,
        mtime: u64,
    ) -> Result<()> {
        let clean = validate_tar_rel_path(rel_path)?;
        let size = data.len() as u64;
        let needs_pax = clean.len() > 100 || !clean.is_ascii() || size > TAR_MAX_OCTAL_SIZE;
        if needs_pax {
            self.write_pax_header(&clean, size)?;
        }
        let header_name = if needs_pax {
            ascii_fallback_name(&clean, 100)
        } else {
            clean.as_bytes().to_vec()
        };
        let header = build_ustar_header(&header_name, mode, size, mtime, b'0')?;
        self.inner.write_all(&header)?;
        self.inner.write_all(data)?;
        self.write_padding(size)?;
        Ok(())
    }

    pub fn append_dir(&mut self, rel_path: &str, mode: u32, mtime: u64) -> Result<()> {
        let clean = validate_tar_rel_path(rel_path)?;
        let dir_path = format!("{clean}/");
        let needs_pax = dir_path.len() > 100 || !dir_path.is_ascii();
        if needs_pax {
            self.write_pax_header(&dir_path, 0)?;
        }
        let header_name = if needs_pax {
            ascii_fallback_name(&dir_path, 100)
        } else {
            dir_path.as_bytes().to_vec()
        };
        let header = build_ustar_header(&header_name, mode, 0, mtime, b'5')?;
        self.inner.write_all(&header)?;
        Ok(())
    }

    pub fn finish(mut self) -> Result<W> {
        if !self.finished {
            let trailer = [0u8; TAR_BLOCK_SIZE * 2];
            self.inner.write_all(&trailer)?;
            self.inner.flush()?;
            self.finished = true;
        }
        Ok(self.inner)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TarEntry {
    pub path: String,
    
    pub mtime: u64,
    pub is_dir: bool,
    pub data: Vec<u8>,
}

fn parse_pax_records(payload: &[u8]) -> Result<HashMap<String, String>> {
    let mut map = HashMap::new();
    let mut pos = 0usize;
    while pos < payload.len() {
        let rest = &payload[pos..];
        let Some(space_rel) = rest.iter().position(|&b| b == b' ') else {
            bail!(crate::file_ops::LocalizedFileError("msg.053e94142fa0b947"));
        };
        let len_str = std::str::from_utf8(&rest[..space_rel])
            .map_err(|_| anyhow!(crate::file_ops::LocalizedFileError("msg.053e94142fa0b947")))?;
        let rec_len: usize = len_str
            .parse()
            .map_err(|_| anyhow!(crate::file_ops::LocalizedFileError("msg.053e94142fa0b947")))?;
        if rec_len == 0 || pos.saturating_add(rec_len) > payload.len() {
            bail!(crate::file_ops::LocalizedFileError("msg.24090d24a628838f"));
        }
        let record = &payload[pos..pos + rec_len];
        if !record.ends_with(b"\n") {
            bail!(crate::file_ops::LocalizedFileError("msg.053e94142fa0b947"));
        }
        let kv = &record[space_rel + 1..rec_len - 1];
        if let Some(eq) = kv.iter().position(|&b| b == b'=') {
            let key = String::from_utf8_lossy(&kv[..eq]).into_owned();
            let val = String::from_utf8_lossy(&kv[eq + 1..]).into_owned();
            map.insert(key, val);
        }
        pos += rec_len;
    }
    Ok(map)
}

fn read_cstr(field: &[u8]) -> String {
    let end = field
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(field.len());
    String::from_utf8_lossy(&field[..end]).into_owned()
}

pub struct UstarReader<R: Read> {
    inner: R,
}

impl<R: Read> UstarReader<R> {
    pub fn new(inner: R) -> Self {
        Self { inner }
    }

    fn read_exact_or_eof(&mut self, buf: &mut [u8]) -> Result<bool> {
        let mut filled = 0usize;
        while filled < buf.len() {
            let n = self.inner.read(&mut buf[filled..])?;
            if n == 0 {
                if filled == 0 {
                    return Ok(false);
                }
                bail!(crate::file_ops::LocalizedFileError("msg.053e94142fa0b947"));
            }
            filled += n;
        }
        Ok(true)
    }

    fn skip_padding(&mut self, size: u64) -> Result<()> {
        let rem = (size % (TAR_BLOCK_SIZE as u64)) as usize;
        if rem != 0 {
            let mut pad = [0u8; TAR_BLOCK_SIZE];
            let need = TAR_BLOCK_SIZE - rem;
            self.inner.read_exact(&mut pad[..need])?;
        }
        Ok(())
    }

    pub fn read_all(mut self, max_entry_bytes: usize) -> Result<Vec<TarEntry>> {
        let mut entries = Vec::new();
        let mut pending_pax: Option<HashMap<String, String>> = None;

        loop {
            let mut block = [0u8; TAR_BLOCK_SIZE];
            if !self.read_exact_or_eof(&mut block)? {
                break;
            }
            if block.iter().all(|&b| b == 0) {
                break;
            }
            let expected_sum = parse_octal(&block[148..156])? as u32;
            let actual_sum = header_checksum(&block);
            if expected_sum != actual_sum {
                bail!(crate::file_ops::LocalizedFileError("msg.053e94142fa0b947"));
            }

            let typeflag = block[156];
            let _mode = parse_octal(&block[100..108])? as u32;
            let mut size = parse_octal(&block[124..136])?;
            let mtime = parse_octal(&block[136..148])?;

            if typeflag == b'x' {
                let pax_len = usize::try_from(size)
                    .map_err(|_| anyhow!(crate::file_ops::LocalizedFileError("msg.24090d24a628838f")))?;
                if pax_len > 1024 * 1024 {
                    bail!(crate::file_ops::LocalizedFileError("msg.24090d24a628838f"));
                }
                let mut pax_buf = vec![0u8; pax_len];
                self.inner.read_exact(&mut pax_buf)?;
                self.skip_padding(size)?;
                pending_pax = Some(parse_pax_records(&pax_buf)?);
                continue;
            }

            let pax = pending_pax.take();
            if let Some(pax_size) = pax
                .as_ref()
                .and_then(|m| m.get("size"))
                .and_then(|s| s.parse::<u64>().ok())
            {
                size = pax_size;
            }

            let raw_path = if let Some(pax_path) = pax.as_ref().and_then(|m| m.get("path")) {
                pax_path.clone()
            } else {
                let name = read_cstr(&block[0..100]);
                let prefix = read_cstr(&block[345..500]);
                if prefix.is_empty() {
                    name
                } else {
                    format!("{prefix}/{name}")
                }
            };

            let clean_path = validate_tar_rel_path(&raw_path)?;
            let is_dir = typeflag == b'5';
            let data = if is_dir {
                if size > 0 {
                    let skip = usize::try_from(size).map_err(|_| {
                        anyhow!(crate::file_ops::LocalizedFileError("msg.24090d24a628838f"))
                    })?;
                    let mut discard = vec![0u8; skip];
                    self.inner.read_exact(&mut discard)?;
                    self.skip_padding(size)?;
                }
                Vec::new()
            } else if typeflag == b'0' || typeflag == 0 {
                let sz = usize::try_from(size).map_err(|_| {
                    anyhow!(crate::file_ops::LocalizedFileError("msg.24090d24a628838f"))
                })?;
                if sz > max_entry_bytes {
                    bail!(crate::file_ops::LocalizedFileError("msg.24090d24a628838f"));
                }
                let mut payload = vec![0u8; sz];
                self.inner.read_exact(&mut payload)?;
                self.skip_padding(size)?;
                payload
            } else {
                bail!(crate::file_ops::LocalizedFileError("msg.143bc7b0650072a7"));
            };

            entries.push(TarEntry {
                path: clean_path,
                
                mtime,
                is_dir,
                data,
            });
        }

        Ok(entries)
    }
}



pub fn decode_tar_stream(
    bytes: &[u8],
    use_gzip: bool,
    max_entry_bytes: usize,
) -> Result<Vec<TarEntry>> {
    if use_gzip {
        let decoder = GzDecoder::new(bytes);
        UstarReader::new(decoder).read_all(max_entry_bytes)
    } else {
        UstarReader::new(bytes).read_all(max_entry_bytes)
    }
}


