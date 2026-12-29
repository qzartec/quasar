use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use crc32fast::Hasher as Crc32Hasher;
use crossbeam_channel::bounded;
use flate2::{Compress, Compression, FlushCompress, Status};
use serde::{Deserialize, Serialize};

const STREAM_CHUNK_SIZE: usize = 512 * 1024;
const INCOMPRESSIBLE_PROBE_BYTES: usize = 32 * 1024;
const EMPTY_FINAL_DEFLATE_BLOCK: [u8; 2] = [0x03, 0x00];

const SIG_LFH: u32 = 0x0403_4b50;
const SIG_DD: u32 = 0x0807_4b50;
const SIG_CD: u32 = 0x0201_4b50;
const SIG_ZIP64_EOCD: u32 = 0x0606_4b50;
const SIG_ZIP64_LOCATOR: u32 = 0x0706_4b50;
const SIG_EOCD: u32 = 0x0605_4b50;

const EXTRA_ID_ZIP64: u16 = 0x0001;
const EXTRA_ID_EXTENDED_TIMESTAMP: u16 = 0x5455;

const GP_FLAG_DATA_DESCRIPTOR: u16 = 1 << 3;
const GP_FLAG_UTF8: u16 = 1 << 11;

const UNIX_MODE_FILE_DEFAULT: u32 = 0o100_644;
const UNIX_MODE_DIR_DEFAULT: u32 = 0o040_755;
const UNIX_MODE_SYMLINK_DEFAULT: u32 = 0o120_777;
const UNIX_TYPE_MASK: u32 = 0o170_000;
const UNIX_TYPE_DIR: u32 = 0o040_000;
const DOS_ATTR_DIRECTORY: u8 = 0x10;
const VERSION_MADE_BY_UNIX_45: u16 = (3 << 8) | 45;
const VERSION_NEEDED_ZIP64: u16 = 45;
const VERSION_NEEDED_DEFLATE: u16 = 20;

const SHA256_K: [u32; 64] = [
    0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5, 0x3956_c25b, 0x59f1_11f1, 0x923f_82a4,
    0xab1c_5ed5, 0xd807_aa98, 0x1283_5b01, 0x2431_85be, 0x550c_7dc3, 0x72be_5d74, 0x80de_b1fe,
    0x9bdc_06a7, 0xc19b_f174, 0xe49b_69c1, 0xefbe_4786, 0x0fc1_9dc6, 0x240c_a1cc, 0x2de9_2c6f,
    0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da, 0x983e_5152, 0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7,
    0xc6e0_0bf3, 0xd5a7_9147, 0x06ca_6351, 0x1429_2967, 0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc,
    0x5338_0d13, 0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85, 0xa2bf_e8a1, 0xa81a_664b,
    0xc24b_8b70, 0xc76c_51a3, 0xd192_e819, 0xd699_0624, 0xf40e_3585, 0x106a_a070, 0x19a4_c116,
    0x1e37_6c08, 0x2748_774c, 0x34b0_bcb5, 0x391c_0cb3, 0x4ed8_aa4a, 0x5b9c_ca4f, 0x682e_6ff3,
    0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208, 0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7,
    0xc671_78f2,
];

#[derive(Debug, Clone)]
pub struct Sha256Hasher {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_len: u64,
}

impl Default for Sha256Hasher {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256Hasher {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: [
                0x6a09_e667, 0xbb67_ae85, 0x3c6e_f372, 0xa54f_f53a, 0x510e_527f, 0x9b05_688c,
                0x1f83_d9ab, 0x5be0_cd19,
            ],
            buf: [0u8; 64],
            buf_len: 0,
            total_len: 0,
        }
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress_block(&block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.compress_block(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    #[must_use]
    pub fn finalize(mut self) -> [u8; 32] {
        let bit_len = self.total_len.wrapping_mul(8);
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            self.buf[self.buf_len..64].fill(0);
            let block = self.buf;
            self.compress_block(&block);
            self.buf_len = 0;
        }
        self.buf[self.buf_len..56].fill(0);
        self.buf[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buf;
        self.compress_block(&block);

        let mut out = [0u8; 32];
        for (i, word) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    #[must_use]
    pub fn finalize_hex(self) -> String {
        let digest = self.finalize();
        let mut s = String::with_capacity(64);
        for b in digest {
            let hi = b >> 4;
            let lo = b & 0x0F;
            s.push(nibble_to_hex(hi));
            s.push(nibble_to_hex(lo));
        }
        s
    }

    fn compress_block(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for (i, slot) in w.iter_mut().enumerate().take(16) {
            let base = i * 4;
            *slot = u32::from_be_bytes([
                block[base],
                block[base + 1],
                block[base + 2],
                block[base + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }
}

const fn nibble_to_hex(n: u8) -> char {
    match n {
        0..=9 => (b'0' + n) as char,
        _ => (b'a' + (n - 10)) as char,
    }
}

#[must_use]
pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256Hasher::new();
    hasher.update(data);
    hasher.finalize()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ZipCompressionLevel {
    None,
    Weak,
    #[default]
    Medium,
    Strong,
    Maximum,
}

impl ZipCompressionLevel {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "No compression (Store)",
            Self::Weak => "Weak (Fast)",
            Self::Medium => "Medium (Balanced)",
            Self::Strong => "Strong (High)",
            Self::Maximum => "Maximum (Best)",
        }
    }

    pub const ALL: [Self; 5] = [
        Self::None,
        Self::Weak,
        Self::Medium,
        Self::Strong,
        Self::Maximum,
    ];

    #[must_use]
    pub const fn zip_method(self) -> u16 {
        match self {
            Self::None => 0,
            Self::Weak | Self::Medium | Self::Strong | Self::Maximum => 8,
        }
    }

    #[must_use]
    pub const fn flate2_level(self) -> Compression {
        match self {
            Self::None => Compression::none(),
            Self::Weak => Compression::new(1),
            Self::Medium => Compression::new(5),
            Self::Strong => Compression::new(7),
            Self::Maximum => Compression::new(9),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZipEntryMetadata {
    pub modified_unix_secs: Option<i64>,
    pub unix_mode: Option<u32>,
    pub dos_attrs: u8,
    pub preserve_backslash: bool,
    pub compute_sha256: bool,
}

const fn default_preserve_backslash() -> bool {
    cfg!(unix)
}

impl Default for ZipEntryMetadata {
    fn default() -> Self {
        Self {
            modified_unix_secs: None,
            unix_mode: None,
            dos_attrs: 0,
            preserve_backslash: default_preserve_backslash(),
            compute_sha256: false,
        }
    }
}

impl ZipEntryMetadata {
    #[must_use]
    pub fn posix() -> Self {
        Self {
            preserve_backslash: true,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn with_sha256(mut self, enabled: bool) -> Self {
        self.compute_sha256 = enabled;
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZipEntryDigest {
    pub uncompressed_size: u64,
    pub compressed_size: u64,
    pub crc32: u32,
    pub sha256: Option<[u8; 32]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZipVerificationSummary {
    pub file_size: u64,
    pub entry_count: u64,
    pub is_zip64: bool,
    pub cd_offset: u64,
    pub cd_size: u64,
    pub total_uncompressed_bytes: u64,
    pub total_compressed_bytes: u64,
}

struct CentralDirRecord {
    name: Box<[u8]>,
    compressed_size: u64,
    uncompressed_size: u64,
    local_header_offset: u64,
    modified_unix_secs: i64,
    crc32: u32,
    external_attrs: u32,
    method: u16,
    dos_time: u16,
    dos_date: u16,
}

fn current_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

#[must_use]
pub fn unix_secs_to_dos_datetime(unix_secs: i64) -> (u16, u16) {
    let days = unix_secs.div_euclid(86_400);
    let secs_of_day = unix_secs.rem_euclid(86_400) as u32;
    let hour = secs_of_day / 3600;
    let minute = (secs_of_day % 3600) / 60;
    let second = secs_of_day % 60;

    let z = days.saturating_add(719_468);
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64).saturating_add(era.saturating_mul(400));
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y.saturating_add(i64::from(m <= 2));

    if year < 1980 {
        return (0, (1 << 5) | 1);
    }
    if year > 2107 {
        return (
            (23 << 11) | (59 << 5) | 29,
            ((2107 - 1980) << 9) | (12 << 5) | 31,
        );
    }
    let dos_time = ((hour as u16) << 11) | ((minute as u16) << 5) | ((second / 2) as u16);
    let dos_date = (((year - 1980) as u16) << 9) | ((m as u16) << 5) | (d as u16);
    (dos_time, dos_date)
}

fn clamp_unix_mtime_i32(unix_secs: i64) -> i32 {
    unix_secs.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

fn append_extended_timestamp_extra(buf: &mut Vec<u8>, unix_secs: i64) {
    buf.extend_from_slice(&EXTRA_ID_EXTENDED_TIMESTAMP.to_le_bytes());
    buf.extend_from_slice(&5u16.to_le_bytes());
    buf.push(0x01);
    buf.extend_from_slice(&clamp_unix_mtime_i32(unix_secs).to_le_bytes());
}

fn validate_and_normalize_archive_path(
    raw: &str,
    preserve_backslash: bool,
    force_trailing_slash: bool,
) -> io::Result<String> {
    if raw.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "ZIP archive entry path cannot be empty",
        ));
    }
    if raw.as_bytes().contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "ZIP archive entry path contains NUL byte",
        ));
    }

    let mut normalized = if preserve_backslash {
        raw.to_string()
    } else {
        raw.replace('\\', "/")
    };

    if normalized.starts_with('/') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("ZIP archive entry path cannot be absolute: {raw}"),
        ));
    }

    let bytes = normalized.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("ZIP archive entry path cannot contain a drive prefix: {raw}"),
        ));
    }

    if force_trailing_slash && !normalized.ends_with('/') {
        normalized.push('/');
    }

    let trimmed = if force_trailing_slash {
        normalized.trim_end_matches('/')
    } else {
        normalized.as_str()
    };

    for segment in trimmed.split('/') {
        if segment == ".." {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("ZIP archive entry path contains parent traversal '..': {raw}"),
            ));
        }
        if segment.len() >= 2
            && segment.as_bytes()[0].is_ascii_alphabetic()
            && segment.as_bytes()[1] == b':'
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("ZIP archive entry path contains drive prefix segment: {raw}"),
            ));
        }
    }

    if normalized.len() > usize::from(u16::MAX) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "ZIP archive entry path exceeds maximum length of {} bytes (got {})",
                u16::MAX,
                normalized.len()
            ),
        ));
    }

    Ok(normalized)
}

fn compute_external_attrs(unix_mode: u32, dos_attrs: u8) -> u32 {
    (unix_mode << 16) | u32::from(dos_attrs)
}

fn read_full_chunk<R: Read>(reader: &mut R, buf: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

fn emit_nonfinal_stored_blocks(input: &[u8], out: &mut Vec<u8>) {
    out.clear();
    let segs = (input.len() / 0xFFFF) + 1;
    out.reserve(input.len() + segs * 5);
    let mut offset = 0;
    while offset < input.len() {
        let take = (input.len() - offset).min(0xFFFF);
        let len16 = take as u16;
        let nlen16 = !len16;
        out.push(0x00);
        out.extend_from_slice(&len16.to_le_bytes());
        out.extend_from_slice(&nlen16.to_le_bytes());
        out.extend_from_slice(&input[offset..offset + take]);
        offset += take;
    }
}

fn compress_raw_block(
    comp: &mut Compress,
    input: &[u8],
    out: &mut Vec<u8>,
    finish: bool,
) -> io::Result<()> {
    comp.reset();
    out.clear();
    out.reserve(input.len() + (input.len() >> 9) + 128);
    let flush = if finish {
        FlushCompress::Finish
    } else {
        FlushCompress::Sync
    };
    let mut pos = 0usize;
    loop {
        if out.len() == out.capacity() {
            out.reserve(16 * 1024);
        }
        let in_before = comp.total_in();
        let status = comp
            .compress_vec(&input[pos..], out, flush)
            .map_err(|e| io::Error::other(e.to_string()))?;
        pos += (comp.total_in() - in_before) as usize;
        if finish {
            if status == Status::StreamEnd {
                break;
            }
        } else if pos >= input.len() && out.len() < out.capacity() {
            break;
        }
    }
    Ok(())
}

fn parallel_deflate_workers() -> usize {
    let avail = thread::available_parallelism().map_or(4, usize::from);
    avail.saturating_sub(2).clamp(2, 8)
}

fn poisoned_error() -> io::Error {
    io::Error::other("ZIP archive stream is poisoned after an unrecovered write or rollback failure")
}

pub struct StreamingZipWriter<W: Write> {
    writer: W,
    entries: Vec<CentralDirRecord>,
    pos: u64,
    cd_offset: Option<u64>,
    read_buf: Vec<u8>,
    comp_buf: Vec<u8>,
    header_buf: Vec<u8>,
    inline_comp: Option<(ZipCompressionLevel, Compress)>,
    always_zip64_dd: bool,
    finished: bool,
    poisoned: bool,
}

impl<W: Write> StreamingZipWriter<W> {
    pub fn new(writer: W) -> Self {
        Self::with_zip64_descriptors(writer, true)
    }

    pub fn with_zip64_descriptors(writer: W, always_zip64_dd: bool) -> Self {
        Self {
            writer,
            entries: Vec::new(),
            pos: 0,
            cd_offset: None,
            read_buf: vec![0u8; STREAM_CHUNK_SIZE],
            comp_buf: Vec::with_capacity(STREAM_CHUNK_SIZE + 1024),
            header_buf: Vec::with_capacity(512),
            inline_comp: None,
            always_zip64_dd,
            finished: false,
            poisoned: false,
        }
    }

    #[must_use]
    pub const fn is_poisoned(&self) -> bool {
        self.poisoned
    }

    #[must_use]
    pub const fn is_finished(&self) -> bool {
        self.finished
    }

    fn write_tracked(&mut self, bytes: &[u8]) -> io::Result<()> {
        if let Err(err) = self.writer.write_all(bytes) {
            self.poisoned = true;
            return Err(err);
        }
        self.pos = self.pos.saturating_add(bytes.len() as u64);
        Ok(())
    }

    pub fn write_directory(&mut self, archive_path: &str) -> io::Result<()> {
        let meta = ZipEntryMetadata::default();
        self.write_directory_with_metadata(archive_path, &meta)?;
        Ok(())
    }

    pub fn write_directory_with_metadata(
        &mut self,
        archive_path: &str,
        meta: &ZipEntryMetadata,
    ) -> io::Result<ZipEntryDigest> {
        let normalized =
            validate_and_normalize_archive_path(archive_path, meta.preserve_backslash, true)?;
        let dir_mode = match meta.unix_mode {
            Some(m) => (m & !UNIX_TYPE_MASK) | UNIX_TYPE_DIR,
            None => UNIX_MODE_DIR_DEFAULT,
        };
        let dir_meta = ZipEntryMetadata {
            modified_unix_secs: meta.modified_unix_secs,
            unix_mode: Some(dir_mode),
            dos_attrs: meta.dos_attrs | DOS_ATTR_DIRECTORY,
            preserve_backslash: true,
            compute_sha256: meta.compute_sha256,
        };
        let mut empty = io::Cursor::new(&[][..]);
        self.write_stream_inner(
            &normalized,
            &mut empty,
            ZipCompressionLevel::None,
            &dir_meta,
            |_| Ok(()),
        )
    }

    pub fn write_symlink(
        &mut self,
        archive_path: &str,
        link_target: &str,
        meta: &ZipEntryMetadata,
    ) -> io::Result<ZipEntryDigest> {
        if link_target.is_empty() || link_target.as_bytes().contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "ZIP symlink target cannot be empty or contain NUL bytes",
            ));
        }
        let normalized =
            validate_and_normalize_archive_path(archive_path, meta.preserve_backslash, false)?;
        let sym_meta = ZipEntryMetadata {
            modified_unix_secs: meta.modified_unix_secs,
            unix_mode: Some(UNIX_MODE_SYMLINK_DEFAULT),
            dos_attrs: meta.dos_attrs & !DOS_ATTR_DIRECTORY,
            preserve_backslash: true,
            compute_sha256: meta.compute_sha256,
        };
        let mut target_cursor = io::Cursor::new(link_target.as_bytes());
        self.write_stream_inner(
            &normalized,
            &mut target_cursor,
            ZipCompressionLevel::None,
            &sym_meta,
            |_| Ok(()),
        )
    }

    pub fn write_bytes(
        &mut self,
        archive_path: &str,
        data: &[u8],
        level: ZipCompressionLevel,
    ) -> io::Result<()> {
        let mut cursor = io::Cursor::new(data);
        self.write_stream(archive_path, &mut cursor, level, |_| Ok(()))?;
        Ok(())
    }

    pub fn write_bytes_with_metadata(
        &mut self,
        archive_path: &str,
        data: &[u8],
        level: ZipCompressionLevel,
        meta: &ZipEntryMetadata,
    ) -> io::Result<ZipEntryDigest> {
        let mut cursor = io::Cursor::new(data);
        self.write_stream_with_metadata(archive_path, &mut cursor, level, meta, |_| Ok(()))
    }

    pub fn write_stream<R, F>(
        &mut self,
        archive_path: &str,
        reader: &mut R,
        level: ZipCompressionLevel,
        on_chunk: F,
    ) -> io::Result<u64>
    where
        R: Read,
        F: FnMut(u64) -> io::Result<()>,
    {
        let meta = ZipEntryMetadata::default();
        let digest = self.write_stream_with_metadata(archive_path, reader, level, &meta, on_chunk)?;
        Ok(digest.uncompressed_size)
    }

    pub fn write_stream_with_metadata<R, F>(
        &mut self,
        archive_path: &str,
        reader: &mut R,
        level: ZipCompressionLevel,
        meta: &ZipEntryMetadata,
        on_chunk: F,
    ) -> io::Result<ZipEntryDigest>
    where
        R: Read,
        F: FnMut(u64) -> io::Result<()>,
    {
        let normalized =
            validate_and_normalize_archive_path(archive_path, meta.preserve_backslash, false)?;
        self.write_stream_inner(&normalized, reader, level, meta, on_chunk)
    }

    fn write_stream_inner<R, F>(
        &mut self,
        normalized_path: &str,
        reader: &mut R,
        level: ZipCompressionLevel,
        meta: &ZipEntryMetadata,
        mut on_chunk: F,
    ) -> io::Result<ZipEntryDigest>
    where
        R: Read,
        F: FnMut(u64) -> io::Result<()>,
    {
        if self.poisoned {
            return Err(poisoned_error());
        }
        if self.finished {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "cannot write entries to an already finished ZIP archive",
            ));
        }

        let name_bytes = normalized_path.as_bytes();
        let name_len_u16 = name_bytes.len() as u16;
        let method = level.zip_method();
        let local_header_offset = self.pos;

        let gp_flags: u16 = GP_FLAG_DATA_DESCRIPTOR | GP_FLAG_UTF8;
        let modified_unix_secs = meta.modified_unix_secs.unwrap_or_else(current_unix_secs);
        let (dos_time, dos_date) = unix_secs_to_dos_datetime(modified_unix_secs);
        let unix_mode = meta.unix_mode.unwrap_or(UNIX_MODE_FILE_DEFAULT);
        let external_attrs = compute_external_attrs(unix_mode, meta.dos_attrs);

        let mut lfh_extra = Vec::with_capacity(32);
        if self.always_zip64_dd {
            lfh_extra.extend_from_slice(&EXTRA_ID_ZIP64.to_le_bytes());
            lfh_extra.extend_from_slice(&16u16.to_le_bytes());
            lfh_extra.extend_from_slice(&0u64.to_le_bytes());
            lfh_extra.extend_from_slice(&0u64.to_le_bytes());
        }
        append_extended_timestamp_extra(&mut lfh_extra, modified_unix_secs);
        let lfh_extra_len = lfh_extra.len() as u16;
        let lfh_ver_needed = if self.always_zip64_dd {
            VERSION_NEEDED_ZIP64
        } else {
            VERSION_NEEDED_DEFLATE
        };

        self.header_buf.clear();
        self.header_buf.extend_from_slice(&SIG_LFH.to_le_bytes());
        self.header_buf
            .extend_from_slice(&lfh_ver_needed.to_le_bytes());
        self.header_buf.extend_from_slice(&gp_flags.to_le_bytes());
        self.header_buf.extend_from_slice(&method.to_le_bytes());
        self.header_buf.extend_from_slice(&dos_time.to_le_bytes());
        self.header_buf.extend_from_slice(&dos_date.to_le_bytes());
        self.header_buf.extend_from_slice(&0u32.to_le_bytes());
        self.header_buf.extend_from_slice(&0u32.to_le_bytes());
        self.header_buf.extend_from_slice(&0u32.to_le_bytes());
        self.header_buf
            .extend_from_slice(&name_len_u16.to_le_bytes());
        self.header_buf
            .extend_from_slice(&lfh_extra_len.to_le_bytes());
        self.header_buf.extend_from_slice(name_bytes);
        self.header_buf.extend_from_slice(&lfh_extra);
        let lfh = std::mem::take(&mut self.header_buf);
        let lfh_res = self.write_tracked(&lfh);
        self.header_buf = lfh;
        lfh_res?;

        let data_start = self.pos;
        let mut crc = Crc32Hasher::new();
        let mut sha256 = if meta.compute_sha256 {
            Some(Sha256Hasher::new())
        } else {
            None
        };
        let mut uncompressed_size = 0u64;

        let body_res: io::Result<()> = match level {
            ZipCompressionLevel::None => loop {
                let n = read_full_chunk(reader, &mut self.read_buf)?;
                if n == 0 {
                    break Ok(());
                }
                let chunk = &self.read_buf[..n];
                crc.update(chunk);
                if let Some(ref mut h) = sha256 {
                    h.update(chunk);
                }
                if let Err(err) = self.writer.write_all(chunk) {
                    self.poisoned = true;
                    break Err(err);
                }
                self.pos = self.pos.saturating_add(n as u64);
                uncompressed_size = uncompressed_size.saturating_add(n as u64);
                on_chunk(n as u64)?;
            },
            _ => {
                let first_n = read_full_chunk(reader, &mut self.read_buf)?;
                if first_n < STREAM_CHUNK_SIZE {
                    let chunk = &self.read_buf[..first_n];
                    crc.update(chunk);
                    if let Some(ref mut h) = sha256 {
                        h.update(chunk);
                    }
                    let comp = match self.inline_comp.as_mut() {
                        Some((l, c)) if *l == level => c,
                        _ => {
                            let (_, c) = self
                                .inline_comp
                                .insert((level, Compress::new(level.flate2_level(), false)));
                            c
                        }
                    };
                    compress_raw_block(comp, chunk, &mut self.comp_buf, true)?;
                    if let Err(err) = self.writer.write_all(&self.comp_buf) {
                        self.poisoned = true;
                        Err(err)
                    } else {
                        self.pos = self.pos.saturating_add(self.comp_buf.len() as u64);
                        uncompressed_size = first_n as u64;
                        if first_n > 0 {
                            on_chunk(first_n as u64)?;
                        }
                        Ok(())
                    }
                } else {
                    match self.stream_parallel_deflate(
                        reader,
                        level,
                        &mut crc,
                        sha256.as_mut(),
                        &mut on_chunk,
                    ) {
                        Ok(total) => {
                            uncompressed_size = total;
                            Ok(())
                        }
                        Err(err) => Err(err),
                    }
                }
            }
        };

        if let Err(err) = body_res {
            self.poisoned = true;
            return Err(err);
        }

        let compressed_size = self.pos.saturating_sub(data_start);
        let crc32 = crc.finalize();
        let sha256_digest = sha256.map(Sha256Hasher::finalize);

        let exceeds_u32 = compressed_size >= u64::from(u32::MAX)
            || uncompressed_size >= u64::from(u32::MAX);
        if exceeds_u32 && !self.always_zip64_dd {
            self.poisoned = true;
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "entry exceeds 4 GiB without ZIP64 data descriptors enabled in LFH",
            ));
        }

        self.header_buf.clear();
        self.header_buf.extend_from_slice(&SIG_DD.to_le_bytes());
        self.header_buf.extend_from_slice(&crc32.to_le_bytes());
        if self.always_zip64_dd {
            self.header_buf
                .extend_from_slice(&compressed_size.to_le_bytes());
            self.header_buf
                .extend_from_slice(&uncompressed_size.to_le_bytes());
        } else {
            self.header_buf
                .extend_from_slice(&(compressed_size as u32).to_le_bytes());
            self.header_buf
                .extend_from_slice(&(uncompressed_size as u32).to_le_bytes());
        }
        let dd = std::mem::take(&mut self.header_buf);
        let dd_res = self.write_tracked(&dd);
        self.header_buf = dd;
        dd_res?;

        self.entries.push(CentralDirRecord {
            name: name_bytes.to_vec().into_boxed_slice(),
            compressed_size,
            uncompressed_size,
            local_header_offset,
            modified_unix_secs,
            crc32,
            external_attrs,
            method,
            dos_time,
            dos_date,
        });

        Ok(ZipEntryDigest {
            uncompressed_size,
            compressed_size,
            crc32,
            sha256: sha256_digest,
        })
    }

    fn stream_parallel_deflate<R, F>(
        &mut self,
        reader: &mut R,
        level: ZipCompressionLevel,
        crc: &mut Crc32Hasher,
        mut sha256: Option<&mut Sha256Hasher>,
        on_chunk: &mut F,
    ) -> io::Result<u64>
    where
        R: Read,
        F: FnMut(u64) -> io::Result<()>,
    {
        let workers = parallel_deflate_workers();
        let max_in_flight = workers * 2;

        let (work_tx, work_rx) = bounded::<(u64, Vec<u8>, usize, Vec<u8>)>(max_in_flight);
        let (done_tx, done_rx) =
            bounded::<io::Result<(u64, usize, Vec<u8>, Vec<u8>)>>(max_in_flight);
        let fast_store_mode = AtomicBool::new(false);
        let flate_lvl = level.flate2_level();

        thread::scope(|scope| {
            for _ in 0..workers {
                let rx = work_rx.clone();
                let tx = done_tx.clone();
                let fast_flag = &fast_store_mode;
                scope.spawn(move || {
                    let mut comp = Compress::new(flate_lvl, false);
                    let mut probe_buf = Vec::with_capacity(INCOMPRESSIBLE_PROBE_BYTES + 256);
                    let mut local_incomp_streak = 0u32;

                    while let Ok((seq, raw_buf, raw_len, mut out_buf)) = rx.recv() {
                        let slice = &raw_buf[..raw_len];

                        let mut use_stored = fast_flag.load(Ordering::Relaxed)
                            && raw_len >= INCOMPRESSIBLE_PROBE_BYTES;
                        if use_stored && seq.is_multiple_of(8) {
                            let sample = &slice[..INCOMPRESSIBLE_PROBE_BYTES];
                            if compress_raw_block(&mut comp, sample, &mut probe_buf, false).is_ok()
                                && probe_buf.len() + (INCOMPRESSIBLE_PROBE_BYTES / 50)
                                    < INCOMPRESSIBLE_PROBE_BYTES
                            {
                                use_stored = false;
                                fast_flag.store(false, Ordering::Relaxed);
                                local_incomp_streak = 0;
                            }
                        }

                        let res = if use_stored {
                            emit_nonfinal_stored_blocks(slice, &mut out_buf);
                            Ok(())
                        } else {
                            let r = compress_raw_block(&mut comp, slice, &mut out_buf, false);
                            if r.is_ok() {
                                if out_buf.len() + (raw_len >> 7) >= raw_len {
                                    emit_nonfinal_stored_blocks(slice, &mut out_buf);
                                    local_incomp_streak = local_incomp_streak.saturating_add(1);
                                    if local_incomp_streak >= 2 {
                                        fast_flag.store(true, Ordering::Relaxed);
                                    }
                                } else {
                                    local_incomp_streak = 0;
                                }
                            }
                            r
                        };

                        let msg = match res {
                            Ok(()) => Ok((seq, raw_len, raw_buf, out_buf)),
                            Err(e) => Err(e),
                        };
                        if tx.send(msg).is_err() {
                            break;
                        }
                    }
                });
            }
            drop(work_rx);
            drop(done_tx);

            let out_cap = STREAM_CHUNK_SIZE + (STREAM_CHUNK_SIZE >> 9) + 128;
            let mut raw_pool: Vec<Vec<u8>> = (0..max_in_flight)
                .map(|_| vec![0u8; STREAM_CHUNK_SIZE])
                .collect();
            let mut out_pool: Vec<Vec<u8>> = (0..max_in_flight)
                .map(|_| Vec::with_capacity(out_cap))
                .collect();

            let mut first_buf = raw_pool
                .pop()
                .unwrap_or_else(|| vec![0u8; STREAM_CHUNK_SIZE]);
            let first_out = out_pool.pop().unwrap_or_else(|| Vec::with_capacity(out_cap));
            first_buf.copy_from_slice(&self.read_buf);
            crc.update(&first_buf);
            if let Some(ref mut h) = sha256 {
                h.update(&first_buf);
            }

            let mut next_read_seq = 1u64;
            let mut next_write_seq = 0u64;
            let mut in_flight = 1usize;
            let mut eof = false;
            let mut uncompressed_total = 0u64;
            let mut ready: BTreeMap<u64, (usize, Vec<u8>)> = BTreeMap::new();

            if work_tx
                .send((0, first_buf, STREAM_CHUNK_SIZE, first_out))
                .is_err()
            {
                return Err(io::Error::other("parallel deflate worker closed"));
            }

            let mut work_tx_opt = Some(work_tx);

            let loop_res: io::Result<()> = (|| {
                while !eof || in_flight > 0 || !ready.is_empty() {
                    while !eof && (in_flight + ready.len()) < max_in_flight {
                        if in_flight >= workers
                            && (ready.contains_key(&next_write_seq) || !done_rx.is_empty())
                        {
                            break;
                        }
                        let mut buf = raw_pool
                            .pop()
                            .unwrap_or_else(|| vec![0u8; STREAM_CHUNK_SIZE]);
                        if buf.len() != STREAM_CHUNK_SIZE {
                            buf.resize(STREAM_CHUNK_SIZE, 0);
                        }
                        let n = read_full_chunk(reader, &mut buf)?;
                        if n == 0 {
                            eof = true;
                            raw_pool.push(buf);
                            work_tx_opt.take();
                            break;
                        }
                        crc.update(&buf[..n]);
                        if let Some(ref mut h) = sha256 {
                            h.update(&buf[..n]);
                        }
                        if n < STREAM_CHUNK_SIZE {
                            eof = true;
                        }
                        let out_buf = out_pool
                            .pop()
                            .unwrap_or_else(|| Vec::with_capacity(out_cap));
                        if let Some(ref tx) = work_tx_opt {
                            tx.send((next_read_seq, buf, n, out_buf))
                                .map_err(|_| io::Error::other("parallel deflate worker closed"))?;
                            next_read_seq += 1;
                            in_flight += 1;
                        }
                        if eof {
                            work_tx_opt.take();
                        }
                    }

                    while let Ok(item) = done_rx.try_recv() {
                        let (seq, raw_len, mut raw_buf, comp_buf) = item?;
                        in_flight -= 1;
                        raw_buf.resize(STREAM_CHUNK_SIZE, 0);
                        raw_pool.push(raw_buf);
                        ready.insert(seq, (raw_len, comp_buf));
                    }

                    if !ready.contains_key(&next_write_seq)
                        && in_flight > 0
                        && (eof || (in_flight + ready.len()) >= workers)
                    {
                        if let Ok(item) = done_rx.recv() {
                            let (seq, raw_len, mut raw_buf, comp_buf) = item?;
                            in_flight -= 1;
                            raw_buf.resize(STREAM_CHUNK_SIZE, 0);
                            raw_pool.push(raw_buf);
                            ready.insert(seq, (raw_len, comp_buf));
                        }
                    }

                    while let Some((raw_len, mut comp_buf)) = ready.remove(&next_write_seq) {
                        if let Err(err) = self.writer.write_all(&comp_buf) {
                            self.poisoned = true;
                            return Err(err);
                        }
                        self.pos = self.pos.saturating_add(comp_buf.len() as u64);
                        uncompressed_total = uncompressed_total.saturating_add(raw_len as u64);
                        comp_buf.clear();
                        out_pool.push(comp_buf);
                        on_chunk(raw_len as u64)?;
                        next_write_seq += 1;
                    }
                }
                Ok(())
            })();

            drop(work_tx_opt);
            drop(done_rx);

            loop_res?;
            self.write_tracked(&EMPTY_FINAL_DEFLATE_BLOCK)?;
            Ok(uncompressed_total)
        })
    }

    fn emit_central_directory_and_eocd(&mut self, cd_offset: u64) -> io::Result<()> {
        let gp_flags: u16 = GP_FLAG_DATA_DESCRIPTOR | GP_FLAG_UTF8;
        let mut zip64_extra = Vec::with_capacity(24);
        let mut extra = Vec::with_capacity(40);
        let mut record_buf = Vec::with_capacity(256);

        for rec in &self.entries {
            zip64_extra.clear();
            let uncomp_field = if rec.uncompressed_size >= u64::from(u32::MAX) {
                zip64_extra.extend_from_slice(&rec.uncompressed_size.to_le_bytes());
                u32::MAX
            } else {
                rec.uncompressed_size as u32
            };
            let comp_field = if rec.compressed_size >= u64::from(u32::MAX) {
                zip64_extra.extend_from_slice(&rec.compressed_size.to_le_bytes());
                u32::MAX
            } else {
                rec.compressed_size as u32
            };
            let offset_field = if rec.local_header_offset >= u64::from(u32::MAX) {
                zip64_extra.extend_from_slice(&rec.local_header_offset.to_le_bytes());
                u32::MAX
            } else {
                rec.local_header_offset as u32
            };

            extra.clear();
            if !zip64_extra.is_empty() {
                extra.extend_from_slice(&EXTRA_ID_ZIP64.to_le_bytes());
                extra.extend_from_slice(&(zip64_extra.len() as u16).to_le_bytes());
                extra.extend_from_slice(&zip64_extra);
            }
            append_extended_timestamp_extra(&mut extra, rec.modified_unix_secs);

            let ver_needed: u16 = if self.always_zip64_dd || !zip64_extra.is_empty() {
                VERSION_NEEDED_ZIP64
            } else {
                VERSION_NEEDED_DEFLATE
            };

            record_buf.clear();
            record_buf.extend_from_slice(&SIG_CD.to_le_bytes());
            record_buf.extend_from_slice(&VERSION_MADE_BY_UNIX_45.to_le_bytes());
            record_buf.extend_from_slice(&ver_needed.to_le_bytes());
            record_buf.extend_from_slice(&gp_flags.to_le_bytes());
            record_buf.extend_from_slice(&rec.method.to_le_bytes());
            record_buf.extend_from_slice(&rec.dos_time.to_le_bytes());
            record_buf.extend_from_slice(&rec.dos_date.to_le_bytes());
            record_buf.extend_from_slice(&rec.crc32.to_le_bytes());
            record_buf.extend_from_slice(&comp_field.to_le_bytes());
            record_buf.extend_from_slice(&uncomp_field.to_le_bytes());
            record_buf.extend_from_slice(&(rec.name.len() as u16).to_le_bytes());
            record_buf.extend_from_slice(&(extra.len() as u16).to_le_bytes());
            record_buf.extend_from_slice(&0u16.to_le_bytes());
            record_buf.extend_from_slice(&0u16.to_le_bytes());
            record_buf.extend_from_slice(&0u16.to_le_bytes());
            record_buf.extend_from_slice(&rec.external_attrs.to_le_bytes());
            record_buf.extend_from_slice(&offset_field.to_le_bytes());
            record_buf.extend_from_slice(&rec.name);
            record_buf.extend_from_slice(&extra);
            self.writer.write_all(&record_buf)?;
            self.pos = self.pos.saturating_add(record_buf.len() as u64);
        }

        let cd_size = self.pos.saturating_sub(cd_offset);
        let entry_count = self.entries.len() as u64;

        let needs_zip64_eocd = entry_count >= u64::from(u16::MAX)
            || cd_size >= u64::from(u32::MAX)
            || cd_offset >= u64::from(u32::MAX);

        self.header_buf.clear();
        if needs_zip64_eocd {
            let zip64_eocd_offset = self.pos;
            self.header_buf
                .extend_from_slice(&SIG_ZIP64_EOCD.to_le_bytes());
            self.header_buf.extend_from_slice(&44u64.to_le_bytes());
            self.header_buf
                .extend_from_slice(&VERSION_MADE_BY_UNIX_45.to_le_bytes());
            self.header_buf
                .extend_from_slice(&VERSION_NEEDED_ZIP64.to_le_bytes());
            self.header_buf.extend_from_slice(&0u32.to_le_bytes());
            self.header_buf.extend_from_slice(&0u32.to_le_bytes());
            self.header_buf
                .extend_from_slice(&entry_count.to_le_bytes());
            self.header_buf
                .extend_from_slice(&entry_count.to_le_bytes());
            self.header_buf.extend_from_slice(&cd_size.to_le_bytes());
            self.header_buf.extend_from_slice(&cd_offset.to_le_bytes());

            self.header_buf
                .extend_from_slice(&SIG_ZIP64_LOCATOR.to_le_bytes());
            self.header_buf.extend_from_slice(&0u32.to_le_bytes());
            self.header_buf
                .extend_from_slice(&zip64_eocd_offset.to_le_bytes());
            self.header_buf.extend_from_slice(&1u32.to_le_bytes());
        }

        let eocd_count = entry_count.min(u64::from(u16::MAX)) as u16;
        let eocd_cd_size = cd_size.min(u64::from(u32::MAX)) as u32;
        let eocd_cd_offset = cd_offset.min(u64::from(u32::MAX)) as u32;
        self.header_buf.extend_from_slice(&SIG_EOCD.to_le_bytes());
        self.header_buf.extend_from_slice(&0u16.to_le_bytes());
        self.header_buf.extend_from_slice(&0u16.to_le_bytes());
        self.header_buf.extend_from_slice(&eocd_count.to_le_bytes());
        self.header_buf.extend_from_slice(&eocd_count.to_le_bytes());
        self.header_buf
            .extend_from_slice(&eocd_cd_size.to_le_bytes());
        self.header_buf
            .extend_from_slice(&eocd_cd_offset.to_le_bytes());
        self.header_buf.extend_from_slice(&0u16.to_le_bytes());

        let tail = std::mem::take(&mut self.header_buf);
        let tail_res = self.writer.write_all(&tail);
        self.header_buf = tail;
        tail_res?;
        self.pos = self.pos.saturating_add(self.header_buf.len() as u64);

        self.writer.flush()?;
        Ok(())
    }

    pub fn try_finish(&mut self) -> io::Result<()> {
        if self.finished {
            return Ok(());
        }
        if self.poisoned {
            return Err(poisoned_error());
        }
        let cd_offset = self.cd_offset.unwrap_or(self.pos);
        self.cd_offset = Some(cd_offset);
        if let Err(err) = self.emit_central_directory_and_eocd(cd_offset) {
            self.poisoned = true;
            return Err(err);
        }
        self.finished = true;
        Ok(())
    }

    pub fn finish(mut self) -> io::Result<W> {
        self.try_finish()?;
        Ok(self.writer)
    }

    #[must_use]
    pub const fn bytes_written(&self) -> u64 {
        self.pos
    }

    #[must_use]
    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }

    pub fn inner_mut(&mut self) -> &mut W {
        &mut self.writer
    }

    pub fn into_inner(self) -> W {
        self.writer
    }
}

pub struct ZipStreamWriter<W: Write + Seek> {
    inner: StreamingZipWriter<W>,
}

impl<W: Write + Seek> ZipStreamWriter<W> {
    pub fn new(writer: W) -> Self {
        Self {
            inner: StreamingZipWriter::with_zip64_descriptors(writer, true),
        }
    }

    #[must_use]
    pub const fn is_poisoned(&self) -> bool {
        self.inner.is_poisoned()
    }

    #[must_use]
    pub const fn is_finished(&self) -> bool {
        self.inner.is_finished()
    }

    #[must_use]
    pub fn entry_count(&self) -> usize {
        self.inner.entry_count()
    }

    pub fn write_directory(&mut self, archive_path: &str) -> io::Result<()> {
        self.inner.write_directory(archive_path)
    }

    pub fn write_directory_with_metadata(
        &mut self,
        archive_path: &str,
        meta: &ZipEntryMetadata,
    ) -> io::Result<ZipEntryDigest> {
        self.inner.write_directory_with_metadata(archive_path, meta)
    }

    pub fn write_symlink(
        &mut self,
        archive_path: &str,
        link_target: &str,
        meta: &ZipEntryMetadata,
    ) -> io::Result<ZipEntryDigest> {
        self.inner.write_symlink(archive_path, link_target, meta)
    }

    pub fn write_bytes(
        &mut self,
        archive_path: &str,
        data: &[u8],
        level: ZipCompressionLevel,
    ) -> io::Result<()> {
        self.inner.write_bytes(archive_path, data, level)
    }

    pub fn write_bytes_with_metadata(
        &mut self,
        archive_path: &str,
        data: &[u8],
        level: ZipCompressionLevel,
        meta: &ZipEntryMetadata,
    ) -> io::Result<ZipEntryDigest> {
        self.inner
            .write_bytes_with_metadata(archive_path, data, level, meta)
    }

    pub fn write_stream<R, F>(
        &mut self,
        archive_path: &str,
        reader: &mut R,
        level: ZipCompressionLevel,
        on_chunk: F,
    ) -> io::Result<u64>
    where
        R: Read,
        F: FnMut(u64) -> io::Result<()>,
    {
        self.inner
            .write_stream(archive_path, reader, level, on_chunk)
    }

    pub fn write_stream_with_metadata<R, F>(
        &mut self,
        archive_path: &str,
        reader: &mut R,
        level: ZipCompressionLevel,
        meta: &ZipEntryMetadata,
        on_chunk: F,
    ) -> io::Result<ZipEntryDigest>
    where
        R: Read,
        F: FnMut(u64) -> io::Result<()>,
    {
        self.inner
            .write_stream_with_metadata(archive_path, reader, level, meta, on_chunk)
    }

    pub fn try_finish(&mut self) -> io::Result<()> {
        if self.inner.finished {
            return Ok(());
        }
        if self.inner.poisoned {
            return Err(poisoned_error());
        }
        let cd_start = self.inner.cd_offset.unwrap_or(self.inner.pos);
        self.inner.cd_offset = Some(cd_start);
        match self.inner.emit_central_directory_and_eocd(cd_start) {
            Ok(()) => {
                self.inner.finished = true;
                Ok(())
            }
            Err(err) => {
                self.inner.header_buf.clear();
                self.inner.comp_buf.clear();
                if self.inner.writer.seek(SeekFrom::Start(cd_start)).is_ok() {
                    self.inner.pos = cd_start;
                } else {
                    self.inner.poisoned = true;
                }
                Err(err)
            }
        }
    }

    pub fn finish(mut self) -> io::Result<W> {
        self.try_finish()?;
        Ok(self.inner.into_inner())
    }

    pub fn position(&mut self) -> io::Result<u64> {
        Ok(self.inner.pos)
    }

    pub fn rollback_to(&mut self, pos: u64) -> io::Result<()> {
        self.inner.header_buf.clear();
        self.inner.comp_buf.clear();
        if let Err(err) = self.inner.writer.seek(SeekFrom::Start(pos)) {
            self.inner.poisoned = true;
            return Err(err);
        }
        self.inner.pos = pos;
        self.inner
            .entries
            .retain(|rec| rec.local_header_offset < pos);
        self.inner.cd_offset = None;
        self.inner.finished = false;
        self.inner.poisoned = false;
        Ok(())
    }

    pub fn rollback_to_with<F>(&mut self, pos: u64, reset_writer: F) -> io::Result<()>
    where
        F: FnOnce(&mut W, u64) -> io::Result<()>,
    {
        self.inner.header_buf.clear();
        self.inner.comp_buf.clear();
        if let Err(err) = reset_writer(&mut self.inner.writer, pos) {
            self.inner.poisoned = true;
            return Err(err);
        }
        self.inner.pos = pos;
        self.inner
            .entries
            .retain(|rec| rec.local_header_offset < pos);
        self.inner.cd_offset = None;
        self.inner.finished = false;
        self.inner.poisoned = false;
        Ok(())
    }

    pub fn rewind_to(&mut self, pos: u64) -> io::Result<()> {
        self.rollback_to(pos)
    }

    pub fn inner_mut(&mut self) -> &mut W {
        &mut self.inner.writer
    }

    pub fn into_inner(self) -> W {
        self.inner.into_inner()
    }
}

fn read_u16_le(slice: &[u8], offset: usize) -> io::Result<u16> {
    let bytes: [u8; 2] = slice
        .get(offset..offset + 2)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "truncated ZIP u16 field"))?;
    Ok(u16::from_le_bytes(bytes))
}

fn read_u32_le(slice: &[u8], offset: usize) -> io::Result<u32> {
    let bytes: [u8; 4] = slice
        .get(offset..offset + 4)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "truncated ZIP u32 field"))?;
    Ok(u32::from_le_bytes(bytes))
}

fn read_u64_le(slice: &[u8], offset: usize) -> io::Result<u64> {
    let bytes: [u8; 8] = slice
        .get(offset..offset + 8)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "truncated ZIP u64 field"))?;
    Ok(u64::from_le_bytes(bytes))
}

fn parse_cd_zip64_extra(
    extra: &[u8],
    need_uncomp: bool,
    need_comp: bool,
    need_offset: bool,
) -> io::Result<(Option<u64>, Option<u64>, Option<u64>)> {
    let mut cursor = 0usize;
    while cursor + 4 <= extra.len() {
        let header_id = read_u16_le(extra, cursor)?;
        let data_size = usize::from(read_u16_le(extra, cursor + 2)?);
        let data_start = cursor + 4;
        let data_end = data_start.saturating_add(data_size);
        if data_end > extra.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "truncated ZIP extra field in Central Directory",
            ));
        }
        if header_id == EXTRA_ID_ZIP64 {
            let payload = &extra[data_start..data_end];
            let mut pos = 0usize;
            let uncomp = if need_uncomp {
                let v = read_u64_le(payload, pos)?;
                pos += 8;
                Some(v)
            } else {
                None
            };
            let comp = if need_comp {
                let v = read_u64_le(payload, pos)?;
                pos += 8;
                Some(v)
            } else {
                None
            };
            let offset = if need_offset {
                let v = read_u64_le(payload, pos)?;
                Some(v)
            } else {
                None
            };
            return Ok((uncomp, comp, offset));
        }
        cursor = data_end;
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "missing 0x0001 ZIP64 extra field for 32-bit sentinel in Central Directory",
    ))
}

pub fn verify_zip_archive_structure(
    path: &Path,
    expected_entries: u64,
) -> io::Result<ZipVerificationSummary> {
    let mut file = File::open(path)?;
    let file_size = file.metadata()?.len();
    verify_zip_reader_structure(&mut file, file_size, expected_entries)
}

pub fn verify_zip_reader_structure<R: Read + Seek>(
    reader: &mut R,
    file_size: u64,
    expected_entries: u64,
) -> io::Result<ZipVerificationSummary> {
    if file_size < 22 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "ZIP archive is smaller than minimum 22-byte EOCD record",
        ));
    }

    let tail_len = file_size.min(65_577) as usize;
    let tail_start = file_size - tail_len as u64;
    reader.seek(SeekFrom::Start(tail_start))?;
    let mut tail = vec![0u8; tail_len];
    reader.read_exact(&mut tail)?;

    let eocd_sig_bytes = SIG_EOCD.to_le_bytes();
    let mut eocd_rel = None;
    let mut i = tail_len.saturating_sub(22);
    loop {
        if tail[i..i + 4] == eocd_sig_bytes {
            let comment_len = usize::from(read_u16_le(&tail, i + 20)?);
            if i + 22 + comment_len == tail_len {
                eocd_rel = Some(i);
                break;
            }
        }
        if i == 0 {
            break;
        }
        i -= 1;
    }

    let eocd_rel = eocd_rel.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "ZIP End of Central Directory (EOCD) signature not found",
        )
    })?;
    let eocd_abs = tail_start + eocd_rel as u64;

    let eocd_entries = u64::from(read_u16_le(&tail, eocd_rel + 10)?);
    let eocd_cd_size = u64::from(read_u32_le(&tail, eocd_rel + 12)?);
    let eocd_cd_offset = u64::from(read_u32_le(&tail, eocd_rel + 16)?);

    let needs_zip64 = eocd_entries == u64::from(u16::MAX)
        || eocd_cd_size == u64::from(u32::MAX)
        || eocd_cd_offset == u64::from(u32::MAX);

    let (entry_count, cd_size, cd_offset, cd_end_limit, is_zip64) = if eocd_abs >= 20 {
        let locator_abs = eocd_abs - 20;
        let loc_rel = (locator_abs - tail_start) as usize;
        let locator = &tail[loc_rel..loc_rel + 20];

        if read_u32_le(locator, 0)? == SIG_ZIP64_LOCATOR {
            let zip64_eocd_offset = read_u64_le(locator, 8)?;
            if zip64_eocd_offset.saturating_add(56) > locator_abs {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "ZIP64 EOCD offset points past ZIP64 locator",
                ));
            }
            reader.seek(SeekFrom::Start(zip64_eocd_offset))?;
            let mut z64 = [0u8; 56];
            reader.read_exact(&mut z64)?;
            if read_u32_le(&z64, 0)? != SIG_ZIP64_EOCD {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid ZIP64 EOCD signature",
                ));
            }
            let record_size = read_u64_le(&z64, 4)?;
            if record_size < 44 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "ZIP64 EOCD record size is smaller than 44 bytes",
                ));
            }
            let z64_entries = read_u64_le(&z64, 32)?;
            let z64_cd_size = read_u64_le(&z64, 40)?;
            let z64_cd_offset = read_u64_le(&z64, 48)?;
            (z64_entries, z64_cd_size, z64_cd_offset, zip64_eocd_offset, true)
        } else if needs_zip64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "EOCD contains ZIP64 sentinel values but ZIP64 locator is missing",
            ));
        } else {
            (eocd_entries, eocd_cd_size, eocd_cd_offset, eocd_abs, false)
        }
    } else if needs_zip64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "EOCD contains ZIP64 sentinel values but archive is too small for ZIP64 locator",
        ));
    } else {
        (eocd_entries, eocd_cd_size, eocd_cd_offset, eocd_abs, false)
    };

    if entry_count != expected_entries {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "ZIP Central Directory entry count mismatch: expected {expected_entries}, found {entry_count}"
            ),
        ));
    }

    let cd_end = cd_offset.checked_add(cd_size).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "ZIP Central Directory offset + size overflow",
        )
    })?;
    if cd_end > cd_end_limit || cd_end > file_size {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "ZIP Central Directory extends past EOCD or file end",
        ));
    }

    reader.seek(SeekFrom::Start(cd_offset))?;
    let mut consumed = 0u64;
    let mut total_uncompressed_bytes = 0u64;
    let mut total_compressed_bytes = 0u64;
    let mut first_lfh_offset: Option<u64> = None;
    let mut last_lfh_offset: Option<u64> = None;
    let mut fixed = [0u8; 46];
    let mut var_buf = Vec::new();

    for _ in 0..entry_count {
        if consumed.saturating_add(46) > cd_size {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "ZIP Central Directory truncated mid-record",
            ));
        }
        reader.read_exact(&mut fixed)?;
        if read_u32_le(&fixed, 0)? != SIG_CD {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid Central Directory entry signature",
            ));
        }
        let gp_flags = read_u16_le(&fixed, 8)?;
        let comp32 = read_u32_le(&fixed, 20)?;
        let uncomp32 = read_u32_le(&fixed, 24)?;
        let name_len = usize::from(read_u16_le(&fixed, 28)?);
        let extra_len = usize::from(read_u16_le(&fixed, 30)?);
        let comment_len = usize::from(read_u16_le(&fixed, 32)?);
        let lfh_offset32 = read_u32_le(&fixed, 42)?;

        let var_len = name_len + extra_len + comment_len;
        if consumed.saturating_add(46 + var_len as u64) > cd_size {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "ZIP Central Directory variable fields exceed cd_size",
            ));
        }
        var_buf.resize(var_len, 0);
        reader.read_exact(&mut var_buf)?;
        consumed += 46 + var_len as u64;

        let name_slice = &var_buf[..name_len];
        if (gp_flags & GP_FLAG_UTF8) != 0 && std::str::from_utf8(name_slice).is_err() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "ZIP Central Directory entry has invalid UTF-8 filename",
            ));
        }

        let extra_slice = &var_buf[name_len..name_len + extra_len];
        let need_uncomp = uncomp32 == u32::MAX;
        let need_comp = comp32 == u32::MAX;
        let need_offset = lfh_offset32 == u32::MAX;

        let (uncomp, comp, lfh_offset) = if need_uncomp || need_comp || need_offset {
            let (z_uncomp, z_comp, z_offset) =
                parse_cd_zip64_extra(extra_slice, need_uncomp, need_comp, need_offset)?;
            (
                z_uncomp.unwrap_or_else(|| u64::from(uncomp32)),
                z_comp.unwrap_or_else(|| u64::from(comp32)),
                z_offset.unwrap_or_else(|| u64::from(lfh_offset32)),
            )
        } else {
            (
                u64::from(uncomp32),
                u64::from(comp32),
                u64::from(lfh_offset32),
            )
        };

        if lfh_offset >= cd_offset {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "ZIP Central Directory entry LFH offset points at or past Central Directory",
            ));
        }
        if first_lfh_offset.is_none() {
            first_lfh_offset = Some(lfh_offset);
        }
        last_lfh_offset = Some(lfh_offset);
        total_uncompressed_bytes = total_uncompressed_bytes.saturating_add(uncomp);
        total_compressed_bytes = total_compressed_bytes.saturating_add(comp);
    }

    if consumed != cd_size {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "ZIP Central Directory trailing bytes mismatch: consumed {consumed}, expected {cd_size}"
            ),
        ));
    }

    for lfh_off in [first_lfh_offset, last_lfh_offset].into_iter().flatten() {
        reader.seek(SeekFrom::Start(lfh_off))?;
        let mut sig = [0u8; 4];
        reader.read_exact(&mut sig)?;
        if u32::from_le_bytes(sig) != SIG_LFH {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "ZIP Local File Header signature mismatch at referenced offset",
            ));
        }
    }

    Ok(ZipVerificationSummary {
        file_size,
        entry_count,
        is_zip64,
        cd_offset,
        cd_size,
        total_uncompressed_bytes,
        total_compressed_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::read::DeflateDecoder;
    use std::io::Cursor;

    fn extract_single_entry_payload(zip_bytes: &[u8], method: u16) -> (u32, Vec<u8>) {
        assert_eq!(&zip_bytes[0..4], &SIG_LFH.to_le_bytes());
        let name_len = u16::from_le_bytes([zip_bytes[26], zip_bytes[27]]) as usize;
        let extra_len = u16::from_le_bytes([zip_bytes[28], zip_bytes[29]]) as usize;
        let data_start = 30 + name_len + extra_len;

        let cd_pos = zip_bytes
            .windows(4)
            .rposition(|w| w == SIG_CD.to_le_bytes())
            .expect("central directory");
        let crc = u32::from_le_bytes(zip_bytes[cd_pos + 16..cd_pos + 20].try_into().unwrap());
        let comp_size =
            u32::from_le_bytes(zip_bytes[cd_pos + 20..cd_pos + 24].try_into().unwrap()) as usize;
        let raw_stream = &zip_bytes[data_start..data_start + comp_size];

        if method == 0 {
            (crc, raw_stream.to_vec())
        } else {
            let mut dec = DeflateDecoder::new(raw_stream);
            let mut out = Vec::new();
            dec.read_to_end(&mut out).expect("valid RFC 1951 deflate");
            (crc, out)
        }
    }

    fn find_extra_field(extra: &[u8], target_id: u16) -> Option<&[u8]> {
        let mut cursor = 0;
        while cursor + 4 <= extra.len() {
            let id = u16::from_le_bytes([extra[cursor], extra[cursor + 1]]);
            let len = u16::from_le_bytes([extra[cursor + 2], extra[cursor + 3]]) as usize;
            let start = cursor + 4;
            let end = start + len;
            if end > extra.len() {
                return None;
            }
            if id == target_id {
                return Some(&extra[start..end]);
            }
            cursor = end;
        }
        None
    }

    #[test]
    fn sha256_matches_nist_vectors() {
        let empty = Sha256Hasher::default().finalize_hex();
        assert_eq!(
            empty,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );

        let mut h_abc = Sha256Hasher::new();
        h_abc.update(b"a");
        h_abc.update(b"bc");
        assert_eq!(
            h_abc.finalize_hex(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );

        let multi = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
        let mut h_multi = Sha256Hasher::new();
        h_multi.update(&multi[..20]);
        h_multi.update(&multi[20..]);
        assert_eq!(
            h_multi.finalize_hex(),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );

        let long_payload = vec![b'a'; 130];
        let mut h_long = Sha256Hasher::new();
        h_long.update(&long_payload[..5]);
        h_long.update(&long_payload[5..70]);
        h_long.update(&long_payload[70..]);
        assert_eq!(h_long.finalize(), sha256_bytes(&long_payload));
    }

    #[test]
    fn dos_datetime_conversion_handles_normal_and_boundary_dates() {
        let (t_2022, d_2022) = unix_secs_to_dos_datetime(1_640_995_200);
        assert_eq!(t_2022, 0);
        assert_eq!(d_2022, 0x5421);

        let (t_2025, d_2025) = unix_secs_to_dos_datetime(1_750_000_000);
        assert_ne!(d_2025, 0x5421);
        assert_ne!(t_2025, 0);

        let (t_min, d_min) = unix_secs_to_dos_datetime(0);
        assert_eq!(t_min, 0);
        assert_eq!(d_min, (1 << 5) | 1);

        let (t_max, d_max) = unix_secs_to_dos_datetime(5_000_000_000);
        assert_eq!(t_max, (23 << 11) | (59 << 5) | 29);
        assert_eq!(d_max, ((2107 - 1980) << 9) | (12 << 5) | 31);
    }

    #[test]
    fn writes_valid_zip_at_all_compression_levels() {
        for level in ZipCompressionLevel::ALL {
            assert!(!level.label().is_empty());
            let buf = Cursor::new(Vec::<u8>::new());
            let mut zw = ZipStreamWriter::new(buf);
            let payload = b"Troy Disk Auditor backup test payload! ".repeat(200);
            zw.write_bytes("folder/test.txt", &payload, level).unwrap();
            assert_eq!(zw.entry_count(), 1);
            assert!(!zw.is_poisoned());
            assert!(!zw.is_finished());
            let out = zw.finish().unwrap().into_inner();
            assert_eq!(&out[0..4], &SIG_LFH.to_le_bytes());
            assert!(out.windows(4).any(|w| w == SIG_EOCD.to_le_bytes()));
            if level != ZipCompressionLevel::None {
                assert!(out.len() < payload.len());
            }
            let (crc, decoded) = extract_single_entry_payload(&out, level.zip_method());
            assert_eq!(decoded, payload);
            assert_eq!(crc, crc32fast::hash(&payload));
        }
    }

    #[test]
    fn parallel_deflate_roundtrips_compressible_incompressible_and_mixed_multi_megabyte_streams() {
        let exact_comp = b"Structured text log line with repeating patterns 1234567890\n"
            .repeat((STREAM_CHUNK_SIZE * 2) / 60 + 1);
        let exact_comp = &exact_comp[..STREAM_CHUNK_SIZE * 2];

        let buf = Cursor::new(Vec::<u8>::new());
        let mut zw = ZipStreamWriter::new(buf);
        let mut reported = 0u64;
        let mut callbacks = 0usize;
        let mut cursor = Cursor::new(exact_comp);
        let meta = ZipEntryMetadata::default().with_sha256(true);
        let digest = zw
            .write_stream_with_metadata(
                "logs/exact.log",
                &mut cursor,
                ZipCompressionLevel::Medium,
                &meta,
                |n| {
                    reported += n;
                    callbacks += 1;
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(digest.uncompressed_size, exact_comp.len() as u64);
        assert_eq!(digest.crc32, crc32fast::hash(exact_comp));
        assert_eq!(digest.sha256, Some(sha256_bytes(exact_comp)));
        assert_eq!(reported, exact_comp.len() as u64);
        assert_eq!(callbacks, 2);
        let out = zw.finish().unwrap().into_inner();
        assert!(out.len() < exact_comp.len() / 4);
        let (crc, decoded) = extract_single_entry_payload(&out, 8);
        assert_eq!(decoded, exact_comp);
        assert_eq!(crc, crc32fast::hash(exact_comp));

        let total_mixed = STREAM_CHUNK_SIZE * 24 + 123_456;
        let mut mixed = vec![0u8; total_mixed];
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        for b in &mut mixed[..STREAM_CHUNK_SIZE * 16] {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            *b = (x & 0xFF) as u8;
        }
        for (i, b) in mixed[STREAM_CHUNK_SIZE * 16..].iter_mut().enumerate() {
            *b = (i % 4) as u8;
        }

        let mut zw2 = ZipStreamWriter::new(Cursor::new(Vec::<u8>::new()));
        let mut chunk_events = 0usize;
        let mut cur2 = Cursor::new(&mixed);
        zw2.write_stream(
            "media/mixed.bin",
            &mut cur2,
            ZipCompressionLevel::Strong,
            |_| {
                chunk_events += 1;
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(chunk_events, 25);
        let out2 = zw2.finish().unwrap().into_inner();
        let (crc2, decoded2) = extract_single_entry_payload(&out2, 8);
        assert_eq!(decoded2, mixed);
        assert_eq!(crc2, crc32fast::hash(&mixed));
    }

    #[test]
    fn parallel_deflate_cancellation_aborts_cleanly_and_allows_rewind() {
        let big = vec![b'A'; STREAM_CHUNK_SIZE * 6];
        let mut zw = ZipStreamWriter::new(Cursor::new(Vec::<u8>::new()));
        zw.write_bytes("empty.txt", b"", ZipCompressionLevel::Weak)
            .unwrap();
        let pos_before = zw.position().unwrap();

        let mut seen = 0usize;
        let mut cur = Cursor::new(&big);
        let err = zw
            .write_stream("huge.bin", &mut cur, ZipCompressionLevel::Maximum, |_| {
                seen += 1;
                if seen >= 2 {
                    Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"))
                } else {
                    Ok(())
                }
            })
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Interrupted);
        assert!(zw.is_poisoned());
        assert!(zw.try_finish().is_err());

        zw.rewind_to(pos_before).unwrap();
        assert!(!zw.is_poisoned());
        zw.inner_mut().get_mut().truncate(pos_before as usize);
        zw.write_bytes("after.txt", b"recovered", ZipCompressionLevel::Weak)
            .unwrap();
        let finished = zw.finish().unwrap().into_inner();
        let mut cur_verify = Cursor::new(&finished);
        let summary =
            verify_zip_reader_structure(&mut cur_verify, finished.len() as u64, 2).unwrap();
        assert_eq!(summary.entry_count, 2);
    }

    struct NonSeekSink {
        bytes: Vec<u8>,
    }

    impl Write for NonSeekSink {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.bytes.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn parse_and_verify_streaming_zip64(archive: &[u8]) -> Vec<(String, Vec<u8>, u32, Option<i32>)> {
        let eocd_pos = archive
            .windows(4)
            .rposition(|w| w == SIG_EOCD.to_le_bytes())
            .expect("EOCD signature");
        let entry_count =
            u16::from_le_bytes([archive[eocd_pos + 10], archive[eocd_pos + 11]]) as usize;
        let cd_size =
            u32::from_le_bytes(archive[eocd_pos + 12..eocd_pos + 16].try_into().unwrap()) as usize;
        let cd_offset =
            u32::from_le_bytes(archive[eocd_pos + 16..eocd_pos + 20].try_into().unwrap()) as usize;
        assert_eq!(cd_offset + cd_size, eocd_pos);

        let mut results = Vec::with_capacity(entry_count);
        let mut cd_cursor = cd_offset;
        for _ in 0..entry_count {
            assert_eq!(&archive[cd_cursor..cd_cursor + 4], &SIG_CD.to_le_bytes());
            let gp = u16::from_le_bytes([archive[cd_cursor + 8], archive[cd_cursor + 9]]);
            assert_eq!(gp & GP_FLAG_DATA_DESCRIPTOR, GP_FLAG_DATA_DESCRIPTOR);
            assert_eq!(gp & GP_FLAG_UTF8, GP_FLAG_UTF8);
            let method = u16::from_le_bytes([archive[cd_cursor + 10], archive[cd_cursor + 11]]);
            let cd_crc =
                u32::from_le_bytes(archive[cd_cursor + 16..cd_cursor + 20].try_into().unwrap());
            let cd_comp =
                u32::from_le_bytes(archive[cd_cursor + 20..cd_cursor + 24].try_into().unwrap())
                    as u64;
            let cd_uncomp =
                u32::from_le_bytes(archive[cd_cursor + 24..cd_cursor + 28].try_into().unwrap())
                    as u64;
            let name_len =
                u16::from_le_bytes([archive[cd_cursor + 28], archive[cd_cursor + 29]]) as usize;
            let extra_len =
                u16::from_le_bytes([archive[cd_cursor + 30], archive[cd_cursor + 31]]) as usize;
            let comment_len =
                u16::from_le_bytes([archive[cd_cursor + 32], archive[cd_cursor + 33]]) as usize;
            let ext_attrs =
                u32::from_le_bytes(archive[cd_cursor + 38..cd_cursor + 42].try_into().unwrap());
            let lfh_offset =
                u32::from_le_bytes(archive[cd_cursor + 42..cd_cursor + 46].try_into().unwrap())
                    as usize;
            let name =
                String::from_utf8(archive[cd_cursor + 46..cd_cursor + 46 + name_len].to_vec())
                    .expect("valid UTF-8 name");
            let cd_extra =
                &archive[cd_cursor + 46 + name_len..cd_cursor + 46 + name_len + extra_len];
            let mtime = find_extra_field(cd_extra, EXTRA_ID_EXTENDED_TIMESTAMP).map(|p| {
                assert_eq!(p[0], 0x01);
                i32::from_le_bytes(p[1..5].try_into().unwrap())
            });
            cd_cursor += 46 + name_len + extra_len + comment_len;

            assert_eq!(
                &archive[lfh_offset..lfh_offset + 4],
                &SIG_LFH.to_le_bytes()
            );
            let lfh_ver = u16::from_le_bytes([archive[lfh_offset + 4], archive[lfh_offset + 5]]);
            assert_eq!(lfh_ver, VERSION_NEEDED_ZIP64);
            let lfh_gp = u16::from_le_bytes([archive[lfh_offset + 6], archive[lfh_offset + 7]]);
            assert_eq!(lfh_gp & GP_FLAG_DATA_DESCRIPTOR, GP_FLAG_DATA_DESCRIPTOR);
            let lfh_name_len =
                u16::from_le_bytes([archive[lfh_offset + 26], archive[lfh_offset + 27]]) as usize;
            let lfh_extra_len =
                u16::from_le_bytes([archive[lfh_offset + 28], archive[lfh_offset + 29]]) as usize;
            let extra_start = lfh_offset + 30 + lfh_name_len;
            let lfh_extra = &archive[extra_start..extra_start + lfh_extra_len];
            let z64 = find_extra_field(lfh_extra, EXTRA_ID_ZIP64).expect("LFH 0x0001 extra");
            assert_eq!(z64.len(), 16);
            assert!(find_extra_field(lfh_extra, EXTRA_ID_EXTENDED_TIMESTAMP).is_some());

            let data_start = extra_start + lfh_extra_len;
            let data_end = data_start + cd_comp as usize;

            assert_eq!(&archive[data_end..data_end + 4], &SIG_DD.to_le_bytes());
            let dd_crc =
                u32::from_le_bytes(archive[data_end + 4..data_end + 8].try_into().unwrap());
            let dd_comp =
                u64::from_le_bytes(archive[data_end + 8..data_end + 16].try_into().unwrap());
            let dd_uncomp =
                u64::from_le_bytes(archive[data_end + 16..data_end + 24].try_into().unwrap());
            assert_eq!(dd_crc, cd_crc);
            assert_eq!(dd_comp, cd_comp);
            assert_eq!(dd_uncomp, cd_uncomp);

            let raw = &archive[data_start..data_end];
            let decoded = if method == 0 {
                raw.to_vec()
            } else {
                let mut dec = DeflateDecoder::new(raw);
                let mut out = Vec::new();
                dec.read_to_end(&mut out).expect("valid deflate payload");
                out
            };
            assert_eq!(decoded.len() as u64, cd_uncomp);
            assert_eq!(crc32fast::hash(&decoded), cd_crc);
            results.push((name, decoded, ext_attrs, mtime));
        }
        assert_eq!(cd_cursor, eocd_pos);
        results
    }

    #[test]
    fn streaming_zip_writer_works_without_seek_and_emits_valid_zip64_data_descriptors() {
        let mut szw = StreamingZipWriter::new(NonSeekSink { bytes: Vec::new() });
        szw.write_directory("пустая_папка").unwrap();
        let small = "Привет мир! Streaming ZIP64 without Seek.".as_bytes();
        let meta = ZipEntryMetadata {
            modified_unix_secs: Some(1_735_689_600),
            unix_mode: Some(0o100_755),
            dos_attrs: 0x20,
            preserve_backslash: true,
            compute_sha256: true,
        };
        let digest = szw
            .write_bytes_with_metadata("документы/readme.txt", small, ZipCompressionLevel::None, &meta)
            .unwrap();
        assert_eq!(digest.sha256, Some(sha256_bytes(small)));

        szw.write_symlink("links/current", "../target/app", &meta)
            .unwrap();

        let big = b"QUASAR remote backup stream block! 0123456789\n"
            .repeat((STREAM_CHUNK_SIZE * 2) / 46 + 1);
        let mut big_cursor = Cursor::new(&big);
        let written = szw
            .write_stream(
                "logs/server.log",
                &mut big_cursor,
                ZipCompressionLevel::Medium,
                |_| Ok(()),
            )
            .unwrap();
        assert_eq!(written, big.len() as u64);
        assert_eq!(szw.entry_count(), 4);
        assert!(szw.bytes_written() > 0);
        let _ = szw.inner_mut();

        szw.try_finish().unwrap();
        szw.try_finish().unwrap();
        assert!(szw.is_finished());
        let sink = szw.finish().unwrap();
        let entries = parse_and_verify_streaming_zip64(&sink.bytes);
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].0, "пустая_папка/");
        assert!(entries[0].1.is_empty());
        assert_eq!(entries[0].2 >> 16, UNIX_MODE_DIR_DEFAULT);
        assert_eq!(entries[0].2 & 0xFF, u32::from(DOS_ATTR_DIRECTORY));

        assert_eq!(entries[1].0, "документы/readme.txt");
        assert_eq!(entries[1].1, small);
        assert_eq!(entries[1].2 >> 16, 0o100_755);
        assert_eq!(entries[1].2 & 0xFF, 0x20);
        assert_eq!(entries[1].3, Some(1_735_689_600));

        assert_eq!(entries[2].0, "links/current");
        assert_eq!(entries[2].1, b"../target/app");
        assert_eq!(entries[2].2 >> 16, UNIX_MODE_SYMLINK_DEFAULT);

        assert_eq!(entries[3].0, "logs/server.log");
        assert_eq!(entries[3].1, big);

        let mut aborted = StreamingZipWriter::new(NonSeekSink { bytes: Vec::new() });
        aborted
            .write_bytes("partial.txt", b"incomplete", ZipCompressionLevel::None)
            .unwrap();
        let raw_aborted = aborted.into_inner();
        assert!(!raw_aborted
            .bytes
            .windows(4)
            .any(|w| w == SIG_EOCD.to_le_bytes()));
    }

    struct QuotaEnospcWriter {
        data: Vec<u8>,
        pos: u64,
        limit: usize,
        fail_flush: bool,
        fail_seek: bool,
    }

    impl QuotaEnospcWriter {
        fn new(limit: usize) -> Self {
            Self {
                data: Vec::new(),
                pos: 0,
                limit,
                fail_flush: false,
                fail_seek: false,
            }
        }
    }

    impl Write for QuotaEnospcWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let start = self.pos as usize;
            let end = start + buf.len();
            if end > self.limit {
                return Err(io::Error::new(
                    io::ErrorKind::StorageFull,
                    "simulated ENOSPC",
                ));
            }
            if end > self.data.len() {
                self.data.resize(end, 0);
            }
            self.data[start..end].copy_from_slice(buf);
            self.pos = end as u64;
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            if self.fail_flush {
                return Err(io::Error::new(
                    io::ErrorKind::StorageFull,
                    "simulated flush ENOSPC",
                ));
            }
            Ok(())
        }
    }

    impl Seek for QuotaEnospcWriter {
        fn seek(&mut self, style: SeekFrom) -> io::Result<u64> {
            if self.fail_seek {
                return Err(io::Error::other("simulated seek failure"));
            }
            let SeekFrom::Start(p) = style else {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "unsupported seek"));
            };
            self.pos = p;
            Ok(self.pos)
        }
    }

    #[test]
    fn enospc_mid_write_poisons_stream_and_idempotent_try_finish_recovers_after_freeing_space() {
        let sink = QuotaEnospcWriter::new(1024);
        let mut zw = ZipStreamWriter::new(sink);
        zw.write_bytes("ok.txt", b"hello world", ZipCompressionLevel::None)
            .unwrap();
        let checkpoint_pos = zw.position().unwrap();

        let big = vec![b'X'; 4096];
        let err = zw
            .write_bytes("too_big.bin", &big, ZipCompressionLevel::None)
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::StorageFull);
        assert!(zw.is_poisoned());
        assert!(zw.try_finish().is_err());

        zw.inner_mut().fail_flush = true;
        zw.rollback_to_with(checkpoint_pos, |w, p| {
            w.seek(SeekFrom::Start(p))?;
            w.data.truncate(p as usize);
            Ok(())
        })
        .unwrap();
        assert!(!zw.is_poisoned());
        assert_eq!(zw.entry_count(), 1);

        zw.inner_mut().fail_flush = false;
        zw.inner_mut().limit = checkpoint_pos as usize + 30;
        let finish_err = zw.try_finish().unwrap_err();
        assert_eq!(finish_err.kind(), io::ErrorKind::StorageFull);
        assert!(!zw.is_finished());

        zw.inner_mut().limit = 64 * 1024;
        zw.try_finish().unwrap();
        zw.try_finish().unwrap();
        assert!(zw.is_finished());

        let inner = zw.finish().unwrap();
        let mut cur = Cursor::new(&inner.data);
        let summary = verify_zip_reader_structure(&mut cur, inner.data.len() as u64, 1).unwrap();
        assert_eq!(summary.entry_count, 1);
        assert_eq!(summary.total_uncompressed_bytes, 11);
    }

    #[test]
    fn failed_rollback_keeps_writer_poisoned_and_blocks_finish() {
        let mut sink = QuotaEnospcWriter::new(128);
        sink.fail_seek = false;
        let mut zw = ZipStreamWriter::new(sink);
        zw.write_bytes("a.txt", b"abc", ZipCompressionLevel::None)
            .unwrap();
        let pos = zw.position().unwrap();
        let _ = zw.write_bytes("b.txt", &[0u8; 512], ZipCompressionLevel::None);
        assert!(zw.is_poisoned());

        zw.inner_mut().fail_seek = true;
        assert!(zw.rollback_to(pos).is_err());
        assert!(zw.is_poisoned());
        assert!(zw.finish().is_err());
    }

    #[test]
    fn name_validation_rejects_zip_slip_long_names_and_preserves_posix_backslash() {
        let mut zw = ZipStreamWriter::new(Cursor::new(Vec::<u8>::new()));

        let too_long = "a".repeat(usize::from(u16::MAX) + 1);
        assert_eq!(
            zw.write_bytes(&too_long, b"x", ZipCompressionLevel::None)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        for bad in [
            "",
            "/etc/passwd",
            "../evil.txt",
            "safe/../../evil.txt",
            "C:/Windows/win.ini",
            "c:secret.txt",
            "dir/D:drive.txt",
            "nul\0byte.txt",
        ] {
            assert_eq!(
                zw.write_bytes(bad, b"x", ZipCompressionLevel::None)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidInput,
                "expected rejection for {bad:?}"
            );
        }

        assert_eq!(
            zw.write_symlink("link", "", &ZipEntryMetadata::posix())
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            zw.write_symlink("link", "bad\0target", &ZipEntryMetadata::posix())
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );

        let posix_meta = ZipEntryMetadata::posix();
        zw.write_bytes_with_metadata(
            r"posix_dir/file\with\backslash.txt",
            b"posix-ok",
            ZipCompressionLevel::None,
            &posix_meta,
        )
        .unwrap();
        zw.write_directory_with_metadata(r"posix_dir/sub\dir", &posix_meta)
            .unwrap();

        let archive = zw.finish().unwrap().into_inner();
        let entries = parse_and_verify_streaming_zip64(&archive);
        assert_eq!(entries[0].0, r"posix_dir/file\with\backslash.txt");
        assert_eq!(entries[0].1, b"posix-ok");
        assert_eq!(entries[1].0, r"posix_dir/sub\dir/");
    }

    struct VirtualPatternReader {
        remaining: u64,
    }

    impl Read for VirtualPatternReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.remaining == 0 {
                return Ok(0);
            }
            let take = (buf.len() as u64).min(self.remaining) as usize;
            buf[..take].fill(0x5A);
            self.remaining -= take as u64;
            Ok(take)
        }
    }

    struct SparseZip64Sink {
        head: Vec<u8>,
        head_cap: usize,
        tail_start: u64,
        tail: Vec<u8>,
        pos: u64,
        len: u64,
    }

    impl SparseZip64Sink {
        fn new(head_cap: usize, tail_start: u64) -> Self {
            Self {
                head: Vec::with_capacity(head_cap),
                head_cap,
                tail_start,
                tail: Vec::new(),
                pos: 0,
                len: 0,
            }
        }
    }

    impl Write for SparseZip64Sink {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let start = self.pos;
            let end = start + buf.len() as u64;

            if start < self.head_cap as u64 {
                let h_start = start as usize;
                let h_end = (end.min(self.head_cap as u64)) as usize;
                if h_end > self.head.len() {
                    self.head.resize(h_end, 0);
                }
                self.head[h_start..h_end].copy_from_slice(&buf[..h_end - h_start]);
            }

            if end > self.tail_start {
                let slice_offset = self.tail_start.saturating_sub(start) as usize;
                let t_start = start.saturating_sub(self.tail_start) as usize;
                let t_data = &buf[slice_offset..];
                let t_end = t_start + t_data.len();
                if t_end > self.tail.len() {
                    self.tail.resize(t_end, 0);
                }
                self.tail[t_start..t_end].copy_from_slice(t_data);
            }

            self.pos = end;
            if self.pos > self.len {
                self.len = self.pos;
            }
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Seek for SparseZip64Sink {
        fn seek(&mut self, style: SeekFrom) -> io::Result<u64> {
            let SeekFrom::Start(p) = style else {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "unsupported seek"));
            };
            self.pos = p;
            Ok(self.pos)
        }
    }

    impl Read for SparseZip64Sink {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let avail = (self.len - self.pos).min(buf.len() as u64) as usize;
            let start = self.pos;
            if start < self.head.len() as u64 {
                let h_start = start as usize;
                let take = avail.min(self.head.len() - h_start);
                buf[..take].copy_from_slice(&self.head[h_start..h_start + take]);
                self.pos += take as u64;
                return Ok(take);
            }
            if start < self.tail_start {
                let until_tail = (self.tail_start - start).min(avail as u64) as usize;
                buf[..until_tail].fill(0x5A);
                self.pos += until_tail as u64;
                return Ok(until_tail);
            }
            let t_start = (start - self.tail_start) as usize;
            let take = avail.min(self.tail.len().saturating_sub(t_start));
            buf[..take].copy_from_slice(&self.tail[t_start..t_start + take]);
            self.pos += take as u64;
            Ok(take)
        }
    }

    #[test]
    fn test_zip64_stream_over_4gib_lfh_and_descriptor_valid() {
        let size_4_2_gib: u64 = 4_509_715_660;
        let name = "huge/disk_image.raw";
        let expected_lfh_len: u64 = 30 + name.len() as u64 + 20 + 9;
        let dd_offset = expected_lfh_len + size_4_2_gib;

        let sink = SparseZip64Sink::new(1024, dd_offset);
        let mut zw = ZipStreamWriter::new(sink);
        let mut reader = VirtualPatternReader {
            remaining: size_4_2_gib,
        };
        let mtime = 1_740_000_000i64;
        let meta = ZipEntryMetadata {
            modified_unix_secs: Some(mtime),
            unix_mode: Some(0o100_640),
            dos_attrs: 0,
            preserve_backslash: true,
            compute_sha256: false,
        };

        let digest = zw
            .write_stream_with_metadata(
                name,
                &mut reader,
                ZipCompressionLevel::None,
                &meta,
                |_| Ok(()),
            )
            .unwrap();
        assert_eq!(digest.uncompressed_size, size_4_2_gib);
        assert_eq!(digest.compressed_size, size_4_2_gib);

        zw.write_bytes("after_4gib.txt", b"tail-entry", ZipCompressionLevel::None)
            .unwrap();

        let mut sink = zw.finish().unwrap();

        assert_eq!(&sink.head[0..4], &SIG_LFH.to_le_bytes());
        assert_eq!(
            u16::from_le_bytes([sink.head[4], sink.head[5]]),
            VERSION_NEEDED_ZIP64
        );
        let lfh_extra_start = 30 + name.len();
        let lfh_extra_len = u16::from_le_bytes([sink.head[28], sink.head[29]]) as usize;
        let lfh_extra = &sink.head[lfh_extra_start..lfh_extra_start + lfh_extra_len];
        let lfh_z64 = find_extra_field(lfh_extra, EXTRA_ID_ZIP64).expect("LFH 0x0001");
        assert_eq!(lfh_z64.len(), 16);
        let lfh_ts = find_extra_field(lfh_extra, EXTRA_ID_EXTENDED_TIMESTAMP).expect("LFH 0x5455");
        assert_eq!(i32::from_le_bytes(lfh_ts[1..5].try_into().unwrap()), mtime as i32);

        assert_eq!(&sink.tail[0..4], &SIG_DD.to_le_bytes());
        assert_eq!(
            u32::from_le_bytes(sink.tail[4..8].try_into().unwrap()),
            digest.crc32
        );
        assert_eq!(
            u64::from_le_bytes(sink.tail[8..16].try_into().unwrap()),
            size_4_2_gib
        );
        assert_eq!(
            u64::from_le_bytes(sink.tail[16..24].try_into().unwrap()),
            size_4_2_gib
        );

        let total_len = sink.len;
        let summary = verify_zip_reader_structure(&mut sink, total_len, 2).unwrap();
        assert!(summary.is_zip64);
        assert_eq!(summary.entry_count, 2);
        assert_eq!(summary.total_uncompressed_bytes, size_4_2_gib + 10);
        assert_eq!(summary.total_compressed_bytes, size_4_2_gib + 10);
        assert!(summary.cd_offset > dd_offset + 24);
    }

    #[test]
    fn zip64_eocd_handles_over_65535_entries_and_verifies_on_disk() {
        let tmp = tempfile::TempDir::new().unwrap();
        let zip_path = tmp.path().join("many_entries.zip");
        let file = File::create(&zip_path).unwrap();
        let buf = io::BufWriter::new(file);
        let mut zw = ZipStreamWriter::new(buf);

        let count: u64 = 65_537;
        for i in 0..count {
            let name = format!("f/{i}");
            zw.write_bytes(&name, b"", ZipCompressionLevel::None)
                .unwrap();
        }
        let mut inner = zw.finish().unwrap();
        inner.flush().unwrap();
        inner.get_ref().sync_all().unwrap();

        let summary = verify_zip_archive_structure(&zip_path, count).unwrap();
        assert!(summary.is_zip64);
        assert_eq!(summary.entry_count, count);
        assert_eq!(summary.total_uncompressed_bytes, 0);

        let mismatch = verify_zip_archive_structure(&zip_path, count + 1).unwrap_err();
        assert_eq!(mismatch.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn verify_zip_reader_rejects_corrupt_archives() {
        let mut too_small = Cursor::new(vec![0u8; 10]);
        assert_eq!(
            verify_zip_reader_structure(&mut too_small, 10, 0)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );

        let mut no_eocd = Cursor::new(vec![0u8; 64]);
        assert_eq!(
            verify_zip_reader_structure(&mut no_eocd, 64, 0)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );

        let mut zw = ZipStreamWriter::new(Cursor::new(Vec::<u8>::new()));
        zw.write_bytes("ok.txt", b"data", ZipCompressionLevel::None)
            .unwrap();
        let valid = zw.finish().unwrap().into_inner();

        let mut bad_lfh = valid.clone();
        bad_lfh[0] = 0xFF;
        let mut cur_lfh = Cursor::new(&bad_lfh);
        assert_eq!(
            verify_zip_reader_structure(&mut cur_lfh, bad_lfh.len() as u64, 1)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );

        let mut bad_cd_sig = valid.clone();
        let cd_pos = bad_cd_sig
            .windows(4)
            .rposition(|w| w == SIG_CD.to_le_bytes())
            .unwrap();
        bad_cd_sig[cd_pos] = 0x00;
        let mut cur_cd = Cursor::new(&bad_cd_sig);
        assert_eq!(
            verify_zip_reader_structure(&mut cur_cd, bad_cd_sig.len() as u64, 1)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );

        let mut sentinel_no_loc = vec![0u8; 22];
        sentinel_no_loc[0..4].copy_from_slice(&SIG_EOCD.to_le_bytes());
        sentinel_no_loc[10..12].copy_from_slice(&u16::MAX.to_le_bytes());
        let mut cur_sent = Cursor::new(&sentinel_no_loc);
        assert_eq!(
            verify_zip_reader_structure(&mut cur_sent, 22, 1)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn non_zip64_streaming_writer_rejects_over_4gib_and_write_after_finish() {
        assert_eq!(ZipCompressionLevel::None.flate2_level(), Compression::none());

        let mut szw = StreamingZipWriter::with_zip64_descriptors(
            NonSeekSink { bytes: Vec::new() },
            false,
        );
        szw.write_bytes("small.txt", b"ok", ZipCompressionLevel::None)
            .unwrap();
        szw.try_finish().unwrap();
        assert_eq!(
            szw.write_bytes("after.txt", b"no", ZipCompressionLevel::None)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );

        struct DiscardSink;
        impl Write for DiscardSink {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                Ok(buf.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut szw_big = StreamingZipWriter::with_zip64_descriptors(DiscardSink, false);
        let mut reader = VirtualPatternReader {
            remaining: u64::from(u32::MAX) + 16,
        };
        let err = szw_big
            .write_stream("too_large.bin", &mut reader, ZipCompressionLevel::None, |_| {
                Ok(())
            })
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(szw_big.is_poisoned());
        assert!(szw_big.write_bytes("x.txt", b"x", ZipCompressionLevel::None).is_err());
        assert!(szw_big.try_finish().is_err());
    }

    #[test]
    fn covers_interrupted_reader_inline_deflate_errors_and_directory_modes() {
        struct FlakyReader {
            step: usize,
            fail_hard: bool,
        }
        impl Read for FlakyReader {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                self.step += 1;
                if self.step == 1 {
                    return Err(io::Error::new(io::ErrorKind::Interrupted, "retry me"));
                }
                if self.fail_hard {
                    return Err(io::Error::other("hard read error"));
                }
                if self.step == 2 {
                    buf[..4].copy_from_slice(b"test");
                    Ok(4)
                } else {
                    Ok(0)
                }
            }
        }

        let mut zw = ZipStreamWriter::new(Cursor::new(Vec::<u8>::new()));
        zw.write_directory("plain_dir").unwrap();
        let custom_dir_meta = ZipEntryMetadata {
            modified_unix_secs: Some(1_700_000_000),
            unix_mode: Some(0o700),
            dos_attrs: 0,
            preserve_backslash: true,
            compute_sha256: true,
        };
        zw.write_directory_with_metadata("custom_dir", &custom_dir_meta)
            .unwrap();

        let mut ok_reader = FlakyReader {
            step: 0,
            fail_hard: false,
        };
        let digest = zw
            .write_stream_with_metadata(
                "small_deflate.txt",
                &mut ok_reader,
                ZipCompressionLevel::Medium,
                &custom_dir_meta,
                |_| Ok(()),
            )
            .unwrap();
        assert_eq!(digest.uncompressed_size, 4);
        assert_eq!(digest.sha256, Some(sha256_bytes(b"test")));

        let mut bad_reader = FlakyReader {
            step: 0,
            fail_hard: true,
        };
        assert!(zw
            .write_stream("bad.txt", &mut bad_reader, ZipCompressionLevel::None, |_| Ok(()))
            .is_err());
        let raw = zw.into_inner().into_inner();
        assert!(!raw.is_empty());

        let mut zw_fail = ZipStreamWriter::new(QuotaEnospcWriter::new(90));
        assert!(zw_fail
            .write_bytes("deflate_enospc.txt", b"hello world deflate", ZipCompressionLevel::Weak)
            .is_err());
        assert!(zw_fail.is_poisoned());
        assert!(zw_fail
            .rollback_to_with(0, |_, _| Err(io::Error::other("rollback err")))
            .is_err());
        assert!(zw_fail.is_poisoned());

        let mut szw_fin_fail = StreamingZipWriter::new(QuotaEnospcWriter::new(120));
        szw_fin_fail
            .write_bytes("a.txt", b"hi", ZipCompressionLevel::None)
            .unwrap();
        assert!(szw_fin_fail.try_finish().is_err());
        assert!(szw_fin_fail.is_poisoned());

        let mut zw_fin_seek_fail = ZipStreamWriter::new(QuotaEnospcWriter::new(120));
        zw_fin_seek_fail
            .write_bytes("a.txt", b"hi", ZipCompressionLevel::None)
            .unwrap();
        zw_fin_seek_fail.inner_mut().fail_seek = true;
        assert!(zw_fin_seek_fail.try_finish().is_err());
        assert!(zw_fin_seek_fail.is_poisoned());

        let mut zw_par_enospc = ZipStreamWriter::new(QuotaEnospcWriter::new(128));
        let big_deflate = vec![b'Z'; STREAM_CHUNK_SIZE * 2];
        assert!(zw_par_enospc
            .write_bytes("big.bin", &big_deflate, ZipCompressionLevel::Weak)
            .is_err());
        assert!(zw_par_enospc.is_poisoned());

        let empty_zip = ZipStreamWriter::new(Cursor::new(Vec::<u8>::new()))
            .finish()
            .unwrap()
            .into_inner();
        assert_eq!(empty_zip.len(), 22);
        let mut cur_empty = Cursor::new(&empty_zip);
        let empty_summary = verify_zip_reader_structure(&mut cur_empty, 22, 0).unwrap();
        assert_eq!(empty_summary.entry_count, 0);
        assert!(!empty_summary.is_zip64);

        let mut z64_overflow = vec![0u8; 98];
        z64_overflow[0..4].copy_from_slice(&SIG_ZIP64_EOCD.to_le_bytes());
        z64_overflow[4..12].copy_from_slice(&44u64.to_le_bytes());
        z64_overflow[40..48].copy_from_slice(&100u64.to_le_bytes());
        z64_overflow[48..56].copy_from_slice(&u64::MAX.to_le_bytes());
        z64_overflow[56..60].copy_from_slice(&SIG_ZIP64_LOCATOR.to_le_bytes());
        z64_overflow[64..72].copy_from_slice(&0u64.to_le_bytes());
        z64_overflow[76..80].copy_from_slice(&SIG_EOCD.to_le_bytes());
        let mut cur_ovf = Cursor::new(&z64_overflow);
        assert!(verify_zip_reader_structure(&mut cur_ovf, 98, 0).is_err());
    }

    #[test]
    fn verify_zip_reader_covers_all_structural_corruption_paths() {
        assert!(read_u16_le(&[0], 0).is_err());
        assert!(read_u32_le(&[0, 1], 0).is_err());
        assert!(read_u64_le(&[0, 1, 2], 0).is_err());
        assert!(parse_cd_zip64_extra(&[0x01, 0x00, 0x10, 0x00, 0x00], true, false, false).is_err());
        assert!(parse_cd_zip64_extra(&[0x55, 0x54, 0x00, 0x00], true, false, false).is_err());
        let mut z64_full = Vec::new();
        z64_full.extend_from_slice(&EXTRA_ID_ZIP64.to_le_bytes());
        z64_full.extend_from_slice(&24u16.to_le_bytes());
        z64_full.extend_from_slice(&100u64.to_le_bytes());
        z64_full.extend_from_slice(&200u64.to_le_bytes());
        z64_full.extend_from_slice(&5_000_000_000u64.to_le_bytes());
        let parsed = parse_cd_zip64_extra(&z64_full, true, true, true).unwrap();
        assert_eq!(parsed, (Some(100), Some(200), Some(5_000_000_000)));

        let mut sent_no_loc_big = vec![0u8; 60];
        sent_no_loc_big[38..42].copy_from_slice(&SIG_EOCD.to_le_bytes());
        sent_no_loc_big[48..50].copy_from_slice(&u16::MAX.to_le_bytes());
        let mut cur = Cursor::new(&sent_no_loc_big);
        assert!(verify_zip_reader_structure(&mut cur, 60, 1).is_err());

        let mut bad_loc_offset = vec![0u8; 98];
        bad_loc_offset[56..60].copy_from_slice(&SIG_ZIP64_LOCATOR.to_le_bytes());
        bad_loc_offset[64..72].copy_from_slice(&50u64.to_le_bytes());
        bad_loc_offset[76..80].copy_from_slice(&SIG_EOCD.to_le_bytes());
        let mut cur = Cursor::new(&bad_loc_offset);
        assert!(verify_zip_reader_structure(&mut cur, 98, 0).is_err());

        let mut bad_z64_sig = vec![0u8; 98];
        bad_z64_sig[56..60].copy_from_slice(&SIG_ZIP64_LOCATOR.to_le_bytes());
        bad_z64_sig[64..72].copy_from_slice(&0u64.to_le_bytes());
        bad_z64_sig[76..80].copy_from_slice(&SIG_EOCD.to_le_bytes());
        let mut cur = Cursor::new(&bad_z64_sig);
        assert!(verify_zip_reader_structure(&mut cur, 98, 0).is_err());

        let mut bad_z64_len = vec![0u8; 98];
        bad_z64_len[0..4].copy_from_slice(&SIG_ZIP64_EOCD.to_le_bytes());
        bad_z64_len[4..12].copy_from_slice(&20u64.to_le_bytes());
        bad_z64_len[56..60].copy_from_slice(&SIG_ZIP64_LOCATOR.to_le_bytes());
        bad_z64_len[64..72].copy_from_slice(&0u64.to_le_bytes());
        bad_z64_len[76..80].copy_from_slice(&SIG_EOCD.to_le_bytes());
        let mut cur = Cursor::new(&bad_z64_len);
        assert!(verify_zip_reader_structure(&mut cur, 98, 0).is_err());

        let mut zw = ZipStreamWriter::new(Cursor::new(Vec::<u8>::new()));
        zw.write_bytes("ok.txt", b"hello", ZipCompressionLevel::None)
            .unwrap();
        let valid = zw.finish().unwrap().into_inner();
        let eocd_pos = valid
            .windows(4)
            .rposition(|w| w == SIG_EOCD.to_le_bytes())
            .unwrap();
        let cd_pos = valid
            .windows(4)
            .rposition(|w| w == SIG_CD.to_le_bytes())
            .unwrap();

        let mut cd_past_eocd = valid.clone();
        cd_past_eocd[eocd_pos + 12..eocd_pos + 16].copy_from_slice(&99_999u32.to_le_bytes());
        let mut cur = Cursor::new(&cd_past_eocd);
        assert!(verify_zip_reader_structure(&mut cur, cd_past_eocd.len() as u64, 1).is_err());

        let mut cd_trunc_fixed = valid.clone();
        cd_trunc_fixed[eocd_pos + 12..eocd_pos + 16].copy_from_slice(&10u32.to_le_bytes());
        let mut cur = Cursor::new(&cd_trunc_fixed);
        assert!(verify_zip_reader_structure(&mut cur, cd_trunc_fixed.len() as u64, 1).is_err());

        let mut cd_trunc_var = valid.clone();
        cd_trunc_var[eocd_pos + 12..eocd_pos + 16].copy_from_slice(&48u32.to_le_bytes());
        let mut cur = Cursor::new(&cd_trunc_var);
        assert!(verify_zip_reader_structure(&mut cur, cd_trunc_var.len() as u64, 1).is_err());

        let mut bad_utf8 = valid.clone();
        bad_utf8[cd_pos + 46] = 0xFF;
        let mut cur = Cursor::new(&bad_utf8);
        assert!(verify_zip_reader_structure(&mut cur, bad_utf8.len() as u64, 1).is_err());

        let mut bad_lfh_off = valid.clone();
        bad_lfh_off[cd_pos + 42..cd_pos + 46].copy_from_slice(&(cd_pos as u32).to_le_bytes());
        let mut cur = Cursor::new(&bad_lfh_off);
        assert!(verify_zip_reader_structure(&mut cur, bad_lfh_off.len() as u64, 1).is_err());

        let mut trailing_cd = valid.clone();
        trailing_cd.splice(eocd_pos..eocd_pos, [0u8, 0u8]);
        let new_eocd = eocd_pos + 2;
        let old_cd_size =
            u32::from_le_bytes(valid[eocd_pos + 12..eocd_pos + 16].try_into().unwrap());
        trailing_cd[new_eocd + 12..new_eocd + 16]
            .copy_from_slice(&(old_cd_size + 2).to_le_bytes());
        let mut cur = Cursor::new(&trailing_cd);
        assert!(verify_zip_reader_structure(&mut cur, trailing_cd.len() as u64, 1).is_err());
    }
}
