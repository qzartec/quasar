use flate2::read::DeflateDecoder;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

pub const TRAILER_MAGIC: &[u8; 8] = b"QSRSETUP";
pub const TRAILER_LEN: u64 = 88;
const MAX_ZIP_ENTRIES: usize = 20_000;
const MAX_UNPACKED_TOTAL: u64 = 2 * 1024 * 1024 * 1024;
const MAX_MANIFEST_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trailer {
    pub payload_offset: u64,
    pub payload_len: u64,
    pub payload_sha256: [u8; 32],
    pub version: String,
}

impl Trailer {
    pub fn read_from_file(file: &mut File) -> Result<Self, String> {
        let total_len = file
            .seek(SeekFrom::End(0))
            .map_err(|e| format!("Failed to seek installer binary: {e}"))?;
        if total_len < TRAILER_LEN {
            return Err("Installer binary is missing its embedded release payload.".into());
        }
        file.seek(SeekFrom::Start(total_len - TRAILER_LEN))
            .map_err(|e| format!("Failed to seek payload trailer: {e}"))?;
        let mut buf = [0u8; TRAILER_LEN as usize];
        file.read_exact(&mut buf)
            .map_err(|e| format!("Failed to read payload trailer: {e}"))?;
        if &buf[0..8] != TRAILER_MAGIC {
            return Err("Installer binary does not contain a valid QSRSETUP payload trailer.".into());
        }
        let payload_offset = u64::from_le_bytes(buf[8..16].try_into().unwrap());
        let payload_len = u64::from_le_bytes(buf[16..24].try_into().unwrap());
        let mut payload_sha256 = [0u8; 32];
        payload_sha256.copy_from_slice(&buf[24..56]);
        let version_raw = &buf[56..88];
        let version_end = version_raw.iter().position(|&b| b == 0).unwrap_or(version_raw.len());
        let version = std::str::from_utf8(&version_raw[..version_end])
            .map_err(|_| "Invalid UTF-8 version in payload trailer.".to_owned())?
            .trim()
            .to_owned();
        let expected_end = payload_offset
            .checked_add(payload_len)
            .and_then(|v| v.checked_add(TRAILER_LEN))
            .ok_or_else(|| "Payload trailer bounds overflow.".to_owned())?;
        if payload_offset == 0 || payload_len == 0 || expected_end != total_len {
            return Err("Payload trailer bounds do not match installer file size.".into());
        }
        Ok(Self {
            payload_offset,
            payload_len,
            payload_sha256,
            version,
        })
    }

    pub fn verify_payload_sha256(&self, file: &mut File) -> Result<(), String> {
        file.seek(SeekFrom::Start(self.payload_offset))
            .map_err(|e| format!("Failed to seek embedded payload: {e}"))?;
        let mut hasher = Sha256::new();
        let mut remaining = self.payload_len;
        let mut buf = vec![0u8; 64 * 1024];
        while remaining > 0 {
            let chunk = (remaining as usize).min(buf.len());
            file.read_exact(&mut buf[..chunk])
                .map_err(|e| format!("Failed reading embedded payload: {e}"))?;
            hasher.update(&buf[..chunk]);
            remaining -= chunk as u64;
        }
        let digest = hasher.finalize();
        if digest.as_slice() != self.payload_sha256 {
            return Err("Embedded release payload SHA-256 verification failed.".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct ZipEntry {
    pub name: String,
    pub compression: u16,
    pub crc32: u32,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub local_header_offset: u64,
}

fn read_u16_le(slice: &[u8], offset: usize) -> Result<u16, String> {
    let bytes: [u8; 2] = slice
        .get(offset..offset + 2)
        .ok_or_else(|| "Truncated ZIP header.".to_owned())?
        .try_into()
        .unwrap();
    Ok(u16::from_le_bytes(bytes))
}

fn read_u32_le(slice: &[u8], offset: usize) -> Result<u32, String> {
    let bytes: [u8; 4] = slice
        .get(offset..offset + 4)
        .ok_or_else(|| "Truncated ZIP header.".to_owned())?
        .try_into()
        .unwrap();
    Ok(u32::from_le_bytes(bytes))
}

pub fn list_zip_entries(
    file: &mut File,
    base_offset: u64,
    payload_len: u64,
) -> Result<Vec<ZipEntry>, String> {
    if payload_len < 22 {
        return Err("Embedded ZIP archive is truncated.".into());
    }
    let tail_len = payload_len.min(65_557) as usize;
    let tail_start = base_offset + payload_len - tail_len as u64;
    file.seek(SeekFrom::Start(tail_start))
        .map_err(|e| format!("Failed to seek ZIP EOCD: {e}"))?;
    let mut tail = vec![0u8; tail_len];
    file.read_exact(&mut tail)
        .map_err(|e| format!("Failed to read ZIP EOCD: {e}"))?;
    let mut eocd_pos = None;
    for pos in (0..=tail_len - 22).rev() {
        if &tail[pos..pos + 4] == b"PK\x05\x06" {
            let comment_len = read_u16_le(&tail, pos + 20)? as usize;
            if pos + 22 + comment_len == tail_len {
                eocd_pos = Some(pos);
                break;
            }
        }
    }
    let pos = eocd_pos.ok_or_else(|| "Missing ZIP End of Central Directory.".to_owned())?;
    let entry_count = read_u16_le(&tail, pos + 10)? as usize;
    let cd_size = u64::from(read_u32_le(&tail, pos + 12)?);
    let cd_offset = u64::from(read_u32_le(&tail, pos + 16)?);
    if entry_count > MAX_ZIP_ENTRIES {
        return Err("ZIP archive exceeds maximum entry limit.".into());
    }
    if cd_offset
        .checked_add(cd_size)
        .map_or(true, |end| end > payload_len)
    {
        return Err("ZIP Central Directory exceeds payload bounds.".into());
    }
    file.seek(SeekFrom::Start(base_offset + cd_offset))
        .map_err(|e| format!("Failed to seek ZIP Central Directory: {e}"))?;
    let mut cd = vec![0u8; cd_size as usize];
    file.read_exact(&mut cd)
        .map_err(|e| format!("Failed to read ZIP Central Directory: {e}"))?;

    let mut entries = Vec::with_capacity(entry_count);
    let mut cursor = 0usize;
    let mut total_unpacked = 0u64;
    for _ in 0..entry_count {
        if cursor + 46 > cd.len() || &cd[cursor..cursor + 4] != b"PK\x01\x02" {
            return Err("Malformed ZIP Central Directory entry.".into());
        }
        let compression = read_u16_le(&cd, cursor + 10)?;
        let crc32 = read_u32_le(&cd, cursor + 16)?;
        let compressed_size = u64::from(read_u32_le(&cd, cursor + 20)?);
        let uncompressed_size = u64::from(read_u32_le(&cd, cursor + 24)?);
        let name_len = read_u16_le(&cd, cursor + 28)? as usize;
        let extra_len = read_u16_le(&cd, cursor + 30)? as usize;
        let comment_len = read_u16_le(&cd, cursor + 32)? as usize;
        let local_header_offset = u64::from(read_u32_le(&cd, cursor + 42)?);
        let name_start = cursor + 46;
        let name_end = name_start + name_len;
        if name_end + extra_len + comment_len > cd.len() {
            return Err("ZIP entry metadata exceeds Central Directory bounds.".into());
        }
        let name = std::str::from_utf8(&cd[name_start..name_end])
            .map_err(|_| "Non-UTF-8 entry name in ZIP archive.".to_owned())?
            .to_owned();
        if !name.ends_with('/') {
            total_unpacked = total_unpacked
                .checked_add(uncompressed_size)
                .ok_or_else(|| "Unpacked release exceeds size limit.".to_owned())?;
            if total_unpacked > MAX_UNPACKED_TOTAL
                || (name == "manifest.json" && uncompressed_size > MAX_MANIFEST_BYTES)
            {
                return Err("Unpacked release exceeds size limit.".into());
            }
            if compression != 0 && compression != 8 {
                return Err(format!("Unsupported ZIP compression method {compression} for {name}"));
            }
            entries.push(ZipEntry {
                name,
                compression,
                crc32,
                compressed_size,
                uncompressed_size,
                local_header_offset,
            });
        }
        cursor = name_end + extra_len + comment_len;
    }
    Ok(entries)
}

pub fn extract_zip_entry_to_writer<W: std::io::Write>(
    file: &mut File,
    base_offset: u64,
    payload_len: u64,
    entry: &ZipEntry,
    writer: &mut W,
) -> Result<[u8; 32], String> {
    if entry.local_header_offset + 30 > payload_len {
        return Err(format!("ZIP local header out of bounds: {}", entry.name));
    }
    file.seek(SeekFrom::Start(base_offset + entry.local_header_offset))
        .map_err(|e| format!("Failed to seek ZIP entry {}: {e}", entry.name))?;
    let mut lh = [0u8; 30];
    file.read_exact(&mut lh)
        .map_err(|e| format!("Failed to read ZIP local header {}: {e}", entry.name))?;
    if &lh[0..4] != b"PK\x03\x04" {
        return Err(format!("Invalid ZIP local header signature: {}", entry.name));
    }
    let name_len = u64::from(read_u16_le(&lh, 26)?);
    let extra_len = u64::from(read_u16_le(&lh, 28)?);
    let data_offset = entry
        .local_header_offset
        .checked_add(30)
        .and_then(|v| v.checked_add(name_len))
        .and_then(|v| v.checked_add(extra_len))
        .ok_or_else(|| "ZIP data offset overflow.".to_owned())?;
    if data_offset
        .checked_add(entry.compressed_size)
        .map_or(true, |end| end > payload_len)
    {
        return Err(format!("ZIP entry data out of bounds: {}", entry.name));
    }
    file.seek(SeekFrom::Start(base_offset + data_offset))
        .map_err(|e| format!("Failed to seek ZIP data {}: {e}", entry.name))?;

    let mut crc = crc32fast::Hasher::new();
    let mut sha = Sha256::new();
    let mut written = 0u64;
    let mut buf = [0u8; 64 * 1024];

    if entry.compression == 0 {
        let mut remaining = entry.compressed_size;
        while remaining > 0 {
            let chunk = (remaining as usize).min(buf.len());
            file.read_exact(&mut buf[..chunk])
                .map_err(|e| format!("Failed reading stored ZIP entry {}: {e}", entry.name))?;
            written += chunk as u64;
            if written > entry.uncompressed_size {
                return Err(format!("ZIP entry exceeds declared size: {}", entry.name));
            }
            crc.update(&buf[..chunk]);
            sha.update(&buf[..chunk]);
            writer
                .write_all(&buf[..chunk])
                .map_err(|e| format!("Failed writing {}: {e}", entry.name))?;
            remaining -= chunk as u64;
        }
    } else {
        let limited = file.take(entry.compressed_size);
        let mut decoder = DeflateDecoder::new(limited);
        loop {
            let n = decoder
                .read(&mut buf)
                .map_err(|e| format!("Failed decompressing {}: {e}", entry.name))?;
            if n == 0 {
                break;
            }
            written += n as u64;
            if written > entry.uncompressed_size {
                return Err(format!("ZIP entry exceeds declared size: {}", entry.name));
            }
            crc.update(&buf[..n]);
            sha.update(&buf[..n]);
            writer
                .write_all(&buf[..n])
                .map_err(|e| format!("Failed writing {}: {e}", entry.name))?;
        }
    }
    if written != entry.uncompressed_size {
        return Err(format!("ZIP entry size mismatch: {}", entry.name));
    }
    if crc.finalize() != entry.crc32 {
        return Err(format!("ZIP entry CRC-32 mismatch: {}", entry.name));
    }
    let digest = sha.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    Ok(out)
}

pub fn sha256_hex(bytes: &[u8; 32]) -> String {
    let mut s = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

pub fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| format!("Failed to open {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    Ok(sha256_hex(&out))
}


