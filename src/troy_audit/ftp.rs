//! Adaptive FTP / FTPS (`MLSD` + `LIST` fallback) streaming [`ScanDriver`] and
//! [`StorageOpsBackend`] for Troy Disk Auditor in QUASAR Terminal.
//!
//! Features:
//! - Automatic `FEAT` capability discovery (`MLST`/`MLSD`, `UTF8` + `OPTS UTF8 ON`, `EPSV`,
//!   `SIZE`, `REST STREAM`, `AVBL`).
//! - Primary RFC 3659 `MLSD` parser (direct `MLSD <path>` with automatic `CWD` + `MLSD` fallback
//!   on servers that reject path arguments) and legacy Unix/DOS `LIST` fallback parser.
//! - Symlink skip (never recursed) + `MAX_FTP_SCAN_DEPTH` (128) cycle guard.
//! - Shared `rustls` `ClientSessionStore` across the bounded `1..=4` connection pool so FTPS
//!   data connections reuse the control TLS session.
//! - Automatic connection-limit backoff on `421` / `530` (shrinks pool concurrency down to `1`
//!   without failing an in-progress scan).
//! - Non-seeking streaming `RETR` / `STOR` handles supporting direct Copy & `StreamingZipWriter`
//!   ZIP64 uploads with zero local temporary files, `RNFR`/`RNTO` O(1) server-side move,
//!   16 KiB Quick Preview, post-order recursive `DELE`/`RMD`, and root `/` protection.

#![allow(dead_code)]

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Shutdown, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::{
    ClientSessionStore, Resumption, Tls12ClientSessionValue, Tls13ClientSessionValue,
    WebPkiServerVerifier,
};
use rustls::crypto::WebPkiSupportedAlgorithms;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, NamedGroup, RootCertStore,
    SignatureScheme, StreamOwned,
};
use sha2::{Digest, Sha256};
use troy_platform::{
    BackupSourceItem, DeleteBatchReport, DeleteMode, ServerSideTransferOutcome, StorageOpsBackend,
    StorageWalkEntry, StorageWriteStream, TargetVerification, PREVIEW_HEAD_BYTES,
};
use troy_scanner::{
    CancellationToken, ScanDriver, ScanError, ScanSink, StreamScanEntry, StreamScanMetadata,
    VolumeStats,
};
use troy_ui::RemoteDirEntry;
use zeroize::Zeroizing;

use crate::ftp::{allow_pasv_fallback, ftps_pin_key, list_trusted_certs, validate_arg, Security};
use crate::troy_audit::types::{
    AuditAuthInput, AuditCapabilities, AuditProtocol, QuasarEndpoint, RevealRequest,
};

/// Default FTP scan pool concurrency (bounded to `1..=4`).
pub const DEFAULT_FTP_POOL_CONCURRENCY: usize = 2;

/// Maximum allowed FTP scan pool concurrency to avoid tripping server connection limits.
pub const MAX_FTP_POOL_CONCURRENCY: usize = 4;

/// Maximum idle lifetime before a pooled FTP control session is discarded instead of reused.
const FTP_POOL_IDLE_TTL: Duration = Duration::from_secs(90);

/// Maximum directory nesting depth before stopping recursion (cycle guard).
pub const MAX_FTP_SCAN_DEPTH: usize = 128;

/// Default TCP connect timeout for FTP control/data sockets.
pub const DEFAULT_FTP_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// Default socket read/write timeout for FTP control/data I/O.
pub const DEFAULT_FTP_IO_TIMEOUT: Duration = Duration::from_secs(30);

/// Maximum number of TLS 1.3 tickets retained in the shared FTPS session store.
const MAX_FTPS_TLS13_TICKETS: usize = 8;

/// Maximum reply lines accepted from a single FTP server response (DoS guard).
const MAX_FTP_REPLY_LINES: usize = 4096;

/// Maximum length of a single FTP control line in bytes.
const MAX_FTP_LINE_BYTES: usize = 16 * 1024;

/// Maximum listing payload accepted for a single directory (64 MiB safety cap).
const MAX_FTP_LISTING_BYTES: usize = 64 * 1024 * 1024;

/// Callback invoked when the user triggers "Reveal in Host" from Disk Auditor on an FTP item.
pub type RevealCallback = Arc<dyn Fn(RevealRequest) -> Result<(), String> + Send + Sync>;

// ---------------------------------------------------------------------------
// Path normalization & root protection
// ---------------------------------------------------------------------------

/// Normalizes an FTP POSIX-style path, rejecting NUL, CR/LF, and `..` traversal segments.
pub fn normalize_ftp_path(raw: &str) -> Result<String, String> {
    let replaced = raw.replace('\\', "/");
    if replaced.contains('\0') || replaced.contains('\r') || replaced.contains('\n') {
        return Err("FTP path contains forbidden control characters".to_string());
    }
    let trimmed = replaced.trim();
    if trimmed.is_empty() || matches!(trimmed, "/" | "." | "./" | "~" | "/~" | "~/" | "/~/") {
        return Ok("/".to_string());
    }
    let trimmed = trimmed
        .strip_prefix("/~/")
        .or_else(|| trimmed.strip_prefix("~/"))
        .unwrap_or(trimmed);
    let mut parts: Vec<&str> = Vec::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(format!(
                "FTP path traversal ('..') is forbidden: '{raw}'"
            ));
        }
        parts.push(seg);
    }
    if parts.is_empty() {
        Ok("/".to_string())
    } else {
        Ok(format!("/{}", parts.join("/")))
    }
}

/// Joins a base FTP path with a child segment or relative subpath safely.
pub fn join_ftp_path(base: &str, child: &str) -> Result<String, String> {
    let norm_base = normalize_ftp_path(base)?;
    let child_clean = child.replace('\\', "/");
    if child_clean.contains('\0') || child_clean.contains('\r') || child_clean.contains('\n') {
        return Err("FTP child path contains forbidden control characters".to_string());
    }
    let child_trimmed = child_clean.trim_matches('/');
    if child_trimmed.is_empty() || child_trimmed == "." {
        return Ok(norm_base);
    }
    let combined = if norm_base == "/" {
        format!("/{child_trimmed}")
    } else {
        format!("{norm_base}/{child_trimmed}")
    };
    normalize_ftp_path(&combined)
}

/// Rejects deleting or overwriting the FTP root `/` or malformed paths.
pub fn check_protected_ftp_path(path: &Path) -> Result<(), String> {
    let raw = path.to_string_lossy();
    let normalized = normalize_ftp_path(&raw)?;
    if normalized == "/" {
        return Err("Refusing destructive operation on protected FTP root '/'".to_string());
    }
    Ok(())
}

fn path_to_ftp_string(path: &Path) -> io::Result<String> {
    normalize_ftp_path(&path.to_string_lossy())
        .map_err(|msg| io::Error::new(io::ErrorKind::InvalidInput, msg))
}

fn ftp_parent_dir(path: &str) -> Option<String> {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() || trimmed == "/" {
        return None;
    }
    match trimmed.rfind('/') {
        Some(0) => Some("/".to_string()),
        Some(idx) => Some(trimmed[..idx].to_string()),
        None => None,
    }
}

// ---------------------------------------------------------------------------
// Capabilities & FEAT / MLSD / LIST parsers
// ---------------------------------------------------------------------------

/// Server capabilities discovered via RFC 2389 `FEAT`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FtpCapabilities {
    pub mlsd: bool,
    pub utf8: bool,
    pub epsv: bool,
    pub size: bool,
    pub rest_stream: bool,
    pub avbl: bool,
    pub raw_features: Vec<String>,
}

impl FtpCapabilities {
    /// Parses the lines returned by an FTP `FEAT` command (reply code `211`).
    #[must_use]
    pub fn parse_feat_reply(lines: &[String]) -> Self {
        let mut caps = Self::default();
        for line in lines {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            // Strip leading status code if present on first/last line (e.g. `211-Features:`).
            let candidate = if trimmed.len() >= 4
                && trimmed.as_bytes()[0..3].iter().all(u8::is_ascii_digit)
                && matches!(trimmed.as_bytes()[3], b'-' | b' ')
            {
                continue;
            } else {
                trimmed
            };
            caps.raw_features.push(candidate.to_string());
            let upper = candidate.to_ascii_uppercase();
            let first_token = upper.split_whitespace().next().unwrap_or("");
            match first_token {
                "MLST" | "MLSD" => caps.mlsd = true,
                "UTF8" => caps.utf8 = true,
                "EPSV" => caps.epsv = true,
                "SIZE" => caps.size = true,
                "AVBL" => caps.avbl = true,
                "REST" if upper.contains("STREAM") => caps.rest_stream = true,
                _ => {
                    if upper.starts_with("MLST ") || upper.starts_with("MLSD ") {
                        caps.mlsd = true;
                    }
                }
            }
        }
        caps
    }

    /// Protocol mode badge string for UI display.
    #[must_use]
    pub const fn protocol_mode_badge(&self) -> &'static str {
        if self.mlsd {
            "FTP-MLSD"
        } else {
            "FTP-LIST"
        }
    }

    /// Converts FTP capabilities into shared QUASAR [`AuditCapabilities`].
    #[must_use]
    pub fn to_audit_capabilities(&self) -> AuditCapabilities {
        AuditCapabilities {
            supports_allocated_blocks: false,
            supports_hardlink_dedup: false,
            supports_owner_stream: true,
            supports_free_space: self.avbl,
            supports_server_side_copy: false,
            supports_server_side_move: true,
            supports_trash: false,
            logical_size_only: true,
            protocol_mode_badge: self.protocol_mode_badge().to_string(),
        }
    }
}

/// Single parsed directory entry from `MLSD` or `LIST`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FtpAuditEntry {
    pub name: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub size: u64,
    pub owner: Option<String>,
    pub unique_id: Option<String>,
}

/// Parses an RFC 3659 `MLSD` payload into [`FtpAuditEntry`] records.
///
/// Preserves spaces and UTF-8/Cyrillic characters in filenames, skips `.`/`..`/`cdir`/`pdir`,
/// and marks symbolic links (`is_symlink = true`, `is_dir = false`) so they are never recursed.
#[must_use]
pub fn parse_mlsd_audit_entries(data: &[u8]) -> Vec<FtpAuditEntry> {
    let text = String::from_utf8_lossy(data);
    let mut entries = Vec::new();
    for raw_line in text.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        if let Some(entry) = parse_mlsd_audit_line(line) {
            entries.push(entry);
        }
    }
    entries
}

/// Parses a single RFC 3659 `MLSD` / `MLST` fact line (`facts SP filename`).
#[must_use]
pub fn parse_mlsd_audit_line(line: &str) -> Option<FtpAuditEntry> {
    let trimmed = line.trim_start_matches(' ');
    let (facts, raw_name) = trimmed.split_once(' ')?;
    let name = raw_name.trim_end_matches('\r');
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains('/')
        || name.contains('\0')
    {
        return None;
    }

    let mut is_dir = false;
    let mut is_symlink = false;
    let mut saw_type = false;
    let mut size: u64 = 0;
    let mut owner: Option<String> = None;
    let mut uid_fallback: Option<String> = None;
    let mut unique_id: Option<String> = None;

    for fact in facts.split(';') {
        if fact.is_empty() {
            continue;
        }
        let Some((key, val)) = fact.split_once('=') else {
            continue;
        };
        let key_lower = key.trim().to_ascii_lowercase();
        let val_trimmed = val.trim();
        match key_lower.as_str() {
            "type" => {
                saw_type = true;
                let v = val_trimmed.to_ascii_lowercase();
                if v == "cdir" || v == "pdir" {
                    return None;
                } else if v == "dir" {
                    is_dir = true;
                } else if v == "file" {
                    is_dir = false;
                } else if v.contains("slink") || v.contains("symlink") || v == "link" {
                    is_symlink = true;
                    is_dir = false;
                } else {
                    return None;
                }
            }
            "size" | "sizd" => {
                if let Ok(parsed) = val_trimmed.parse::<u64>() {
                    size = parsed;
                }
            }
            "unix.ownername" | "unix.owner" => {
                if !val_trimmed.is_empty() {
                    owner = Some(val_trimmed.to_string());
                }
            }
            "unix.uid" => {
                if !val_trimmed.is_empty() {
                    uid_fallback = Some(val_trimmed.to_string());
                }
            }
            "unique" => {
                if !val_trimmed.is_empty() {
                    unique_id = Some(val_trimmed.to_string());
                }
            }
            _ => {}
        }
    }

    if !saw_type {
        return None;
    }

    Some(FtpAuditEntry {
        name: name.to_string(),
        is_dir: is_dir && !is_symlink,
        is_symlink,
        size: if is_dir || is_symlink { 0 } else { size },
        owner: owner.or(uid_fallback),
        unique_id,
    })
}

/// Parses a legacy FTP `LIST` payload (Unix `ls -l` or DOS/Windows IIS format) into
/// [`FtpAuditEntry`] records.
///
/// Symbolic links (`l... name -> target`) are flagged with `is_symlink = true, is_dir = false`
/// and are never recursed.
#[must_use]
pub fn parse_list_audit_entries(data: &[u8]) -> Vec<FtpAuditEntry> {
    let text = String::from_utf8_lossy(data);
    let mut entries = Vec::new();
    for raw_line in text.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        if line.starts_with("total ") || line.starts_with("TOTAL ") {
            continue;
        }
        if let Some(entry) = parse_unix_list_audit_line(line).or_else(|| parse_dos_list_audit_line(line))
        {
            entries.push(entry);
        }
    }
    entries
}

fn parse_recursive_listing(
    data: &[u8],
    root: &str,
    baseline: &[FtpAuditEntry],
    stop: &AtomicBool,
) -> Option<Vec<FtpAuditEntry>> {
    let text = std::str::from_utf8(data).ok()?;
    if !text.ends_with('\n') {
        return None;
    }
    let mut expected: HashMap<_, _> = baseline.iter().map(|e| (e.name.as_str(), e)).collect();
    if expected.len() != baseline.len() {
        return None;
    }
    let mut pending = HashSet::new();
    let mut seen = HashSet::new();
    let mut entries = Vec::new();
    let mut section = String::new();
    let mut started = false;
    let mut nested = false;
    let mut path_bytes = 0usize;
    for line in text.lines() {
        if stop.load(Ordering::Acquire) || line.len() > MAX_FTP_LINE_BYTES {
            return None;
        }
        if line.is_empty() {
            continue;
        }
        if let Some(total) = line.strip_prefix("total ") {
            total.trim().parse::<u64>().ok()?;
            continue;
        }
        if line.starts_with('d') && (line.ends_with(" .") || line.ends_with(" .."))
            && line.split_ascii_whitespace().count() == 9
        {
            continue;
        }
        let Some(mut entry) = parse_unix_listing(line, true) else {
            let header = line.strip_suffix(':')?;
            let relative = if header == "." || header == root {
                ""
            } else if let Some(abs) = header.strip_prefix('/') {
                if root == "/" { abs } else { header.strip_prefix(root)?.strip_prefix('/')? }
            } else {
                header.strip_prefix("./").unwrap_or(header)
            };
            if relative.is_empty() {
                if started {
                    return None;
                }
            } else {
                if !pending.remove(relative) {
                    return None;
                }
                nested = true;
            }
            section = relative.to_owned();
            seen.clear();
            started = true;
            continue;
        };
        started = true;
        if entry.name.contains(['\\', '\r', '\n']) || entry.name.trim() != entry.name
            || !seen.insert(entry.name.clone())
        {
            return None;
        }
        if section.is_empty() {
            let original = expected.remove(entry.name.as_str())?;
            if (entry.is_dir, entry.is_symlink, entry.size)
                != (original.is_dir, original.is_symlink, original.size)
            {
                return None;
            }
            entry.owner = original.owner.clone();
        } else {
            entry.name = format!("{section}/{}", entry.name);
        }
        path_bytes = path_bytes.checked_add(entry.name.len())?;
        if path_bytes > MAX_FTP_LISTING_BYTES || entry.name.len() > MAX_FTP_LINE_BYTES {
            return None;
        }
        if entry.is_dir {
            if entry.name.split('/').count() > MAX_FTP_SCAN_DEPTH {
                return None;
            }
            pending.insert(entry.name.clone());
        }
        entries.push(entry);
    }
    (nested && expected.is_empty() && pending.is_empty()).then_some(entries)
}

fn parse_unix_list_audit_line(line: &str) -> Option<FtpAuditEntry> {
    parse_unix_listing(line, false)
}

fn parse_unix_listing(line: &str, strict: bool) -> Option<FtpAuditEntry> {
    let bytes = line.as_bytes();
    if bytes.len() < 10 {
        return None;
    }
    let kind = bytes[0] as char;
    if !matches!(kind, '-' | 'd' | 'l' | 'b' | 'c' | 'p' | 's') {
        return None;
    }
    // Validate permission string looks like `rwx` / `-` / `s` / `t` / `S` / `T`.
    if !bytes[1..10]
        .iter()
        .all(|&b| matches!(b, b'r' | b'w' | b'x' | b'-' | b's' | b'S' | b't' | b'T'))
    {
        return None;
    }

    // Tokenize the first 8 whitespace-separated columns while keeping byte offsets so
    // filenames containing multiple consecutive spaces are preserved intact.
    let mut spans: Vec<(usize, usize)> = Vec::with_capacity(9);
    let mut idx = 0usize;
    while idx < bytes.len() && spans.len() < 8 {
        while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
            idx += 1;
        }
        if idx >= bytes.len() {
            break;
        }
        let start = idx;
        while idx < bytes.len() && !bytes[idx].is_ascii_whitespace() {
            idx += 1;
        }
        spans.push((start, idx));
    }
    if spans.len() < 8 {
        return None;
    }
    if strict && (bytes.get(idx) != Some(&b' ') || bytes.get(idx + 1).is_some_and(u8::is_ascii_whitespace)) {
        return None;
    }
    // Skip single separating whitespace before filename (preserving leading spaces in name if any
    // beyond the first separator, or trim standard column padding).
    while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
        idx += 1;
    }
    if idx >= bytes.len() {
        return None;
    }
    let raw_name = &line[idx..];
    let owner_token = &line[spans[2].0..spans[2].1];
    let size_token = &line[spans[4].0..spans[4].1];

    // Standard Unix `ls -l`: perms links owner group size month day time/year name
    // Some servers omit group (7 columns before name): perms links owner size month day time/year name
    let (size, name_str) = if let Ok(sz) = size_token.parse::<u64>() {
        (sz, raw_name)
    } else if strict {
        return None;
    } else if let Ok(sz) = line[spans[3].0..spans[3].1].parse::<u64>() {
        // 7-column form: spans[7] is already the start of the filename!
        (sz, &line[spans[7].0..])
    } else {
        (0, raw_name)
    };

    let clean_name = if kind == 'l' {
        if strict && name_str.matches(" -> ").count() != 1 {
            return None;
        }
        name_str.split(" -> ").next().unwrap_or(name_str)
    } else {
        name_str
    };
    if clean_name.is_empty()
        || clean_name == "."
        || clean_name == ".."
        || clean_name.contains('/')
        || clean_name.contains('\0')
    {
        return None;
    }

    let is_symlink = kind == 'l';
    let is_dir = kind == 'd';
    Some(FtpAuditEntry {
        name: clean_name.to_string(),
        is_dir,
        is_symlink,
        size: if is_dir || is_symlink { 0 } else { size },
        owner: (!owner_token.is_empty()).then(|| owner_token.to_string()),
        unique_id: None,
    })
}

fn parse_dos_list_audit_line(line: &str) -> Option<FtpAuditEntry> {
    // Example: `04-12-26  03:45PM       <DIR>          Documents and Settings`
    // Example: `04-12-26  03:45PM               12345  report 2026.pdf`
    let bytes = line.as_bytes();
    let mut spans: Vec<(usize, usize)> = Vec::with_capacity(4);
    let mut idx = 0usize;
    while idx < bytes.len() && spans.len() < 3 {
        while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
            idx += 1;
        }
        if idx >= bytes.len() {
            break;
        }
        let start = idx;
        while idx < bytes.len() && !bytes[idx].is_ascii_whitespace() {
            idx += 1;
        }
        spans.push((start, idx));
    }
    if spans.len() < 3 {
        return None;
    }
    let date_tok = &line[spans[0].0..spans[0].1];
    if !(date_tok.contains('-') || date_tok.contains('/'))
        || !date_tok.as_bytes().first().is_some_and(u8::is_ascii_digit)
    {
        return None;
    }
    while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
        idx += 1;
    }
    if idx >= bytes.len() {
        return None;
    }
    let name = &line[idx..];
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\0') {
        return None;
    }
    let size_or_dir = &line[spans[2].0..spans[2].1];
    let (is_dir, size) = if size_or_dir.eq_ignore_ascii_case("<DIR>") {
        (true, 0)
    } else {
        (false, size_or_dir.parse::<u64>().ok()?)
    };
    Some(FtpAuditEntry {
        name: name.to_string(),
        is_dir,
        is_symlink: false,
        size,
        owner: None,
        unique_id: None,
    })
}

// ---------------------------------------------------------------------------
// Shared FTPS TLS session store & verifier
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
struct AuditFtpsSessionStoreState {
    kx_hint: Option<(ServerName<'static>, NamedGroup)>,
    tls12: Option<(ServerName<'static>, Tls12ClientSessionValue)>,
    tls13: VecDeque<(ServerName<'static>, Tls13ClientSessionValue)>,
}

/// Shared `rustls` TLS session store enabling FTPS TLS session resumption across all
/// control and data connections in the `1..=4` FTP pool.
#[derive(Debug, Default)]
pub struct AuditFtpsSessionStore {
    state: Mutex<AuditFtpsSessionStoreState>,
}

impl ClientSessionStore for AuditFtpsSessionStore {
    fn set_kx_hint(&self, server_name: ServerName<'static>, group: NamedGroup) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.kx_hint = Some((server_name, group));
    }

    fn kx_hint(&self, server_name: &ServerName<'_>) -> Option<NamedGroup> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state
            .kx_hint
            .as_ref()
            .filter(|(name, _)| name == server_name)
            .map(|(_, group)| *group)
    }

    fn set_tls12_session(&self, server_name: ServerName<'static>, value: Tls12ClientSessionValue) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.tls12 = Some((server_name, value));
    }

    fn tls12_session(&self, server_name: &ServerName<'_>) -> Option<Tls12ClientSessionValue> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state
            .tls12
            .as_ref()
            .filter(|(name, _)| name == server_name)
            .map(|(_, value)| value.clone())
    }

    fn remove_tls12_session(&self, server_name: &ServerName<'static>) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state
            .tls12
            .as_ref()
            .is_some_and(|(name, _)| name == server_name)
        {
            state.tls12 = None;
        }
    }

    fn insert_tls13_ticket(
        &self,
        server_name: ServerName<'static>,
        value: Tls13ClientSessionValue,
    ) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        while state.tls13.len() >= MAX_FTPS_TLS13_TICKETS {
            state.tls13.pop_front();
        }
        state.tls13.push_back((server_name, value));
    }

    fn take_tls13_ticket(&self, server_name: &ServerName<'_>) -> Option<Tls13ClientSessionValue> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let index = state
            .tls13
            .iter()
            .rposition(|(name, _)| name == server_name)?;
        state.tls13.remove(index).map(|(_, value)| value)
    }
}

struct AuditFtpsVerifier {
    inner: Arc<WebPkiServerVerifier>,
    algorithms: WebPkiSupportedAlgorithms,
    pinned_fingerprint: Option<String>,
    control_leaf: Mutex<Option<(Vec<u8>, String)>>,
}

impl std::fmt::Debug for AuditFtpsVerifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AuditFtpsVerifier")
    }
}

fn cert_sha256_fingerprint(der: &CertificateDer<'_>) -> String {
    format!("SHA256:{:x}", Sha256::digest(der.as_ref()))
}

impl ServerCertVerifier for AuditFtpsVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let fp = cert_sha256_fingerprint(end_entity);
        // Data connections must match the exact leaf certificate seen on the control connection.
        if let Ok(guard) = self.control_leaf.lock() {
            if let Some((expected_der, expected_fp)) = guard.as_ref() {
                if end_entity.as_ref() == expected_der.as_slice() && fp == *expected_fp {
                    return Ok(ServerCertVerified::assertion());
                }
                return Err(rustls::Error::General(
                    "FTPS data channel certificate does not match control channel certificate"
                        .to_string(),
                ));
            }
        }
        // Honor previously trusted certificate pinned by QUASAR for this host:port.
        if self.pinned_fingerprint.as_deref() == Some(fp.as_str()) {
            if let Ok(mut guard) = self.control_leaf.lock() {
                *guard = Some((end_entity.as_ref().to_vec(), fp));
            }
            return Ok(ServerCertVerified::assertion());
        }
        let verified = self.inner.verify_server_cert(
            end_entity,
            intermediates,
            server_name,
            ocsp_response,
            now,
        )?;
        if let Ok(mut guard) = self.control_leaf.lock() {
            *guard = Some((end_entity.as_ref().to_vec(), fp));
        }
        Ok(verified)
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, certificate, signature, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, certificate, signature, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

struct AuditFtpTlsContext {
    config: Arc<ClientConfig>,
    server_name: ServerName<'static>,
}

impl AuditFtpTlsContext {
    fn new(host: &str, port: u16) -> io::Result<Self> {
        let trimmed_host = host
            .trim()
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .unwrap_or(host.trim());
        let server_name = ServerName::try_from(trimmed_host.to_owned())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, format!("invalid FTPS server name: {e}")))?;
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut roots = RootCertStore::empty();
        let (loaded, _) =
            roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        if loaded == 0 {
            return Err(io::Error::other(
                "no native root certificates available for FTPS verification",
            ));
        }
        let inner = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone())
            .build()
            .map_err(|e| io::Error::other(format!("FTPS verifier init failed: {e}")))?;
        let pin_key = ftps_pin_key(host, port);
        let pinned_fingerprint = list_trusted_certs()
            .ok()
            .and_then(|certs| {
                certs
                    .into_iter()
                    .find(|c| c.endpoint.eq_ignore_ascii_case(&pin_key))
                    .map(|c| c.fingerprint)
            });
        let verifier = Arc::new(AuditFtpsVerifier {
            inner,
            algorithms: provider.signature_verification_algorithms,
            pinned_fingerprint,
            control_leaf: Mutex::new(None),
        });
        let session_store = Arc::new(AuditFtpsSessionStore::default());
        let mut config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| io::Error::other(format!("FTPS TLS config error: {e}")))?
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_no_client_auth();
        config.resumption = Resumption::store(session_store);
        Ok(Self {
            config: Arc::new(config),
            server_name,
        })
    }

    fn upgrade(&self, mut socket: TcpStream) -> io::Result<FtpTransportStream> {
        let mut tls = ClientConnection::new(self.config.clone(), self.server_name.clone())
            .map_err(|e| io::Error::other(format!("FTPS handshake setup failed: {e}")))?;
        while tls.is_handshaking() {
            tls.complete_io(&mut socket)?;
        }
        Ok(FtpTransportStream::Encrypted(Box::new(StreamOwned::new(
            tls, socket,
        ))))
    }
}

enum FtpTransportStream {
    Plain(TcpStream),
    Encrypted(Box<StreamOwned<ClientConnection, TcpStream>>),
}

impl FtpTransportStream {
    fn peer_ip(&self) -> io::Result<IpAddr> {
        match self {
            Self::Plain(sock) => Ok(sock.peer_addr()?.ip()),
            Self::Encrypted(tls) => Ok(tls.sock.peer_addr()?.ip()),
        }
    }

    fn shutdown_transfer(&mut self, upload: bool) -> io::Result<()> {
        match self {
            Self::Plain(sock) => {
                let _ = sock.shutdown(Shutdown::Write);
                Ok(())
            }
            Self::Encrypted(tls) => {
                tls.conn.send_close_notify();
                if upload {
                    tls.flush()?;
                } else {
                    let _ = tls.flush();
                }
                let _ = tls.sock.shutdown(Shutdown::Write);
                Ok(())
            }
        }
    }

    fn into_inner_tcp(self) -> io::Result<TcpStream> {
        match self {
            Self::Plain(sock) => Ok(sock),
            Self::Encrypted(_) => Err(io::Error::other("stream is already TLS-encrypted")),
        }
    }
}

impl Read for FtpTransportStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(sock) => sock.read(buf),
            Self::Encrypted(tls) => match tls.read(buf) {
                Ok(n) => Ok(n),
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(0),
                Err(e) => Err(e),
            },
        }
    }
}

impl Write for FtpTransportStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(sock) => sock.write(buf),
            Self::Encrypted(tls) => tls.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(sock) => sock.flush(),
            Self::Encrypted(tls) => tls.flush(),
        }
    }
}

// ---------------------------------------------------------------------------
// Configuration & Low-level FTP protocol client
// ---------------------------------------------------------------------------

/// Connection configuration for [`FtpScanDriver`] and [`FtpStorageOpsBackend`].
#[derive(Clone)]
pub struct FtpAuditConfig {
    pub label: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: Zeroizing<String>,
    pub security: Security,
    pub root_path: String,
    pub max_concurrency: usize,
    pub connect_timeout: Duration,
    pub io_timeout: Duration,
}

impl std::fmt::Debug for FtpAuditConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FtpAuditConfig")
            .field("label", &self.label)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("password", &"[REDACTED]")
            .field("security", &self.security)
            .field("root_path", &self.root_path)
            .field("max_concurrency", &self.max_concurrency)
            .finish()
    }
}

impl FtpAuditConfig {
    /// Builds an [`FtpAuditConfig`] from a shared [`QuasarEndpoint::Ftp`] and ephemeral auth.
    pub fn from_endpoint(
        endpoint: &QuasarEndpoint,
        auth: &AuditAuthInput,
    ) -> Result<Self, String> {
        let QuasarEndpoint::Ftp {
            profile_name,
            host,
            port,
            username,
            security,
            root_path,
        } = endpoint
        else {
            return Err("FtpAuditConfig requires QuasarEndpoint::Ftp".to_string());
        };
        let (eff_user, eff_pass) = match auth {
            AuditAuthInput::Password(p) | AuditAuthInput::Passphrase(p) => {
                (username.clone(), p.clone())
            }
            AuditAuthInput::Credentials {
                username: u,
                password: p,
                ..
            } => (
                if u.is_empty() { username.clone() } else { u.clone() },
                p.clone(),
            ),
            _ => (username.clone(), Zeroizing::new(String::new())),
        };
        let norm_root = normalize_ftp_path(root_path)?;
        Ok(Self {
            label: if profile_name.is_empty() {
                format!("FTP {host}")
            } else {
                format!("FTP {profile_name}")
            },
            host: host.clone(),
            port: if *port == 0 { security.port() } else { *port },
            username: if eff_user.is_empty() {
                "anonymous".to_string()
            } else {
                eff_user
            },
            password: eff_pass,
            security: *security,
            root_path: norm_root,
            max_concurrency: DEFAULT_FTP_POOL_CONCURRENCY,
            connect_timeout: DEFAULT_FTP_CONNECT_TIMEOUT,
            io_timeout: DEFAULT_FTP_IO_TIMEOUT,
        })
    }

    /// Returns the matching [`QuasarEndpoint::Ftp`] for reveal requests.
    #[must_use]
    pub fn to_endpoint(&self) -> QuasarEndpoint {
        QuasarEndpoint::Ftp {
            profile_name: self.label.clone(),
            host: self.host.clone(),
            port: self.port,
            username: self.username.clone(),
            security: self.security,
            root_path: self.root_path.clone(),
        }
    }

    fn effective_concurrency(&self) -> usize {
        self.max_concurrency.clamp(1, MAX_FTP_POOL_CONCURRENCY)
    }
}

#[derive(Debug, Clone)]
struct FtpReply {
    code: u16,
    lines: Vec<String>,
}

impl FtpReply {
    fn first_line(&self) -> &str {
        self.lines.first().map(String::as_str).unwrap_or("")
    }

    fn summary(&self) -> String {
        format!("{} {}", self.code, self.first_line())
    }

    fn is_connection_limit(&self) -> bool {
        if self.code == 421 {
            return true;
        }
        if self.code == 530 {
            let joined = self.lines.join(" ").to_ascii_lowercase();
            return joined.contains("too many")
                || joined.contains("max")
                || joined.contains("limit")
                || joined.contains("concurrent")
                || joined.contains("per ip")
                || joined.contains("busy");
        }
        false
    }
}

#[derive(Debug)]
enum FtpSessionError {
    ConnectionLimit(String),
    Io(io::Error),
    Protocol(u16, String),
}

impl From<io::Error> for FtpSessionError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

fn classify_ftp_io_message(msg: &str) -> io::ErrorKind {
    let lower = msg.to_ascii_lowercase();
    if lower.contains("timed out") || lower.contains("timeout") {
        io::ErrorKind::TimedOut
    } else if lower.contains("connection reset") || lower.contains("forcibly closed") {
        io::ErrorKind::ConnectionReset
    } else if lower.contains("broken pipe") {
        io::ErrorKind::BrokenPipe
    } else if lower.contains("connection refused") {
        io::ErrorKind::ConnectionRefused
    } else if lower.contains("connection aborted") {
        io::ErrorKind::ConnectionAborted
    } else if lower.contains("unexpected eof") || lower.contains("closed by peer") {
        io::ErrorKind::UnexpectedEof
    } else if lower.contains("permission denied") || lower.contains("access denied") {
        io::ErrorKind::PermissionDenied
    } else if lower.contains("not found") || lower.contains("no such file") {
        io::ErrorKind::NotFound
    } else {
        io::ErrorKind::Other
    }
}

fn ftp_protocol_io_error(code: u16, msg: String) -> io::Error {
    let kind = match code {
        421 | 425 | 426 | 450 | 451 => io::ErrorKind::ConnectionReset,
        530 | 532 => io::ErrorKind::PermissionDenied,
        550 | 553 => {
            let lower = msg.to_ascii_lowercase();
            if lower.contains("denied") || lower.contains("permission") || lower.contains("forbidden") {
                io::ErrorKind::PermissionDenied
            } else if lower.contains("not found") || lower.contains("no such") {
                io::ErrorKind::NotFound
            } else {
                io::ErrorKind::Other
            }
        }
        _ => classify_ftp_io_message(&msg),
    };
    io::Error::new(kind, format!("FTP error {code}: {msg}"))
}

impl FtpSessionError {
    fn into_io_error(self) -> io::Error {
        match self {
            Self::ConnectionLimit(msg) => io::Error::new(io::ErrorKind::ConnectionRefused, msg),
            Self::Io(e) => e,
            Self::Protocol(code, msg) => ftp_protocol_io_error(code, msg),
        }
    }
}

type FtpProxyRoute = (crate::network_proxy::Route, Zeroizing<String>);

fn connect_control_tcp(
    host: &str,
    port: u16,
    connect_timeout: Duration,
    io_timeout: Duration,
) -> io::Result<(bool, Option<FtpProxyRoute>, TcpStream)> {
    let host_trimmed = host.trim_start_matches('[').trim_end_matches(']');
    let (uses_proxy, proxy_route, stream_res) =
        crate::network_proxy::connect_snapshot_route(host_trimmed, port, connect_timeout);
    let sock = stream_res.map_err(|e| {
        if let Some(io_err) = e.downcast_ref::<io::Error>() {
            io::Error::new(io_err.kind(), format!("{e:#}"))
        } else {
            let text = format!("{e:#}");
            io::Error::new(classify_ftp_io_message(&text), text)
        }
    })?;
    let _ = sock.set_nodelay(true);
    let _ = sock.set_read_timeout(Some(io_timeout));
    let _ = sock.set_write_timeout(Some(io_timeout));
    Ok((uses_proxy, proxy_route, sock))
}

/// Parses an RFC 2428 `EPSV` reply (`229 Entering Extended Passive Mode (|||port|)`).
pub fn parse_epsv_port(reply_line: &str) -> Option<u16> {
    let open = reply_line.find('(')?;
    let close = reply_line[open + 1..].find(')')? + open + 1;
    let inner = &reply_line[open + 1..close];
    let mut chars = inner.chars();
    let delim = chars.next()?;
    let parts: Vec<&str> = inner.split(delim).collect();
    if parts.len() < 4 {
        return None;
    }
    let port = parts[3].parse::<u16>().ok()?;
    (port > 0).then_some(port)
}

/// Parses an RFC 959 `PASV` reply (`227 Entering Passive Mode (h1,h2,h3,h4,p1,p2)`).
///
/// Only the port is extracted; callers always connect to the control peer's IP to prevent
/// PASV redirection attacks.
pub fn parse_pasv_port(reply_line: &str) -> Option<u16> {
    let open = reply_line.find('(')?;
    let close = reply_line[open + 1..].find(')')? + open + 1;
    let nums: Vec<u16> = reply_line[open + 1..close]
        .split(',')
        .map(|s| s.trim().parse::<u16>().ok())
        .collect::<Option<Vec<_>>>()?;
    if nums.len() != 6 || nums.iter().any(|&n| n > 255) {
        return None;
    }
    let port = (nums[4] << 8) | nums[5];
    (port > 0).then_some(port)
}

/// Self-contained synchronous FTP / FTPS control session.
struct RawFtpSession {
    reader: BufReader<FtpTransportStream>,
    host: String,
    peer_ip: IpAddr,
    uses_proxy: bool,
    proxy_route: Option<FtpProxyRoute>,
    security: Security,
    tls: Option<Arc<AuditFtpTlsContext>>,
    connect_timeout: Duration,
    io_timeout: Duration,
    caps: FtpCapabilities,
    mlsd_requires_cwd: bool,
    mlsd_failed_permanently: bool,
    epsv_unsupported: bool,
    binary_mode: bool,
}

impl RawFtpSession {
    fn connect_and_login(
        cfg: &FtpAuditConfig,
        tls: Option<Arc<AuditFtpTlsContext>>,
    ) -> Result<Self, FtpSessionError> {
        if !crate::enterprise_policy::current().allow_ftp {
            return Err(FtpSessionError::Io(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "FTP/FTPS access is disabled by enterprise policy",
            )));
        }
        validate_arg(&cfg.username)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
        validate_arg(cfg.password.as_str())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;

        let host_trimmed = cfg.host.trim_start_matches('[').trim_end_matches(']');
        let (uses_proxy, proxy_route, tcp) =
            connect_control_tcp(host_trimmed, cfg.port, cfg.connect_timeout, cfg.io_timeout)?;
        let _ = crate::sftp::enable_tcp_keepalive(&tcp, 30);
        let peer_ip = tcp.peer_addr()?.ip();
        let stream = match cfg.security {
            Security::Implicit => {
                let tls_ctx = tls.as_ref().ok_or_else(|| {
                    io::Error::other("missing TLS context for implicit FTPS")
                })?;
                tls_ctx.upgrade(tcp)?
            }
            Security::Plain | Security::Explicit => FtpTransportStream::Plain(tcp),
        };

        let mut session = Self {
            reader: BufReader::new(stream),
            host: host_trimmed.to_owned(),
            peer_ip,
            uses_proxy,
            proxy_route,
            security: cfg.security,
            tls,
            connect_timeout: cfg.connect_timeout,
            io_timeout: cfg.io_timeout,
            caps: FtpCapabilities::default(),
            mlsd_requires_cwd: false,
            mlsd_failed_permanently: false,
            epsv_unsupported: false,
            binary_mode: false,
        };

        let greeting = session.read_reply()?;
        if greeting.is_connection_limit() {
            return Err(FtpSessionError::ConnectionLimit(greeting.summary()));
        }
        if greeting.code != 220 {
            return Err(FtpSessionError::Protocol(greeting.code, greeting.summary()));
        }

        if cfg.security == Security::Explicit {
            let auth_reply = session.command("AUTH TLS")?;
            if auth_reply.code != 234 {
                return Err(FtpSessionError::Protocol(
                    auth_reply.code,
                    format!("AUTH TLS rejected: {}", auth_reply.summary()),
                ));
            }
            let tls_ctx = session.tls.clone().ok_or_else(|| {
                io::Error::other("missing TLS context for explicit FTPS")
            })?;
            let plain_tcp = session.reader.into_inner().into_inner_tcp()?;
            let encrypted = tls_ctx.upgrade(plain_tcp)?;
            session.reader = BufReader::new(encrypted);
        }

        let user_reply = session.command(&format!("USER {}", cfg.username))?;
        if user_reply.is_connection_limit() {
            return Err(FtpSessionError::ConnectionLimit(user_reply.summary()));
        }
        match user_reply.code {
            230 => {}
            331 => {
                // Never log PASS command or reply containing secrets.
                session.send_raw_line(&format!("PASS {}", cfg.password.as_str()))?;
                let pass_reply = session.read_reply()?;
                if pass_reply.is_connection_limit() {
                    return Err(FtpSessionError::ConnectionLimit(pass_reply.summary()));
                }
                if pass_reply.code != 230 {
                    return Err(FtpSessionError::Protocol(
                        pass_reply.code,
                        "FTP authentication failed".to_string(),
                    ));
                }
            }
            code => {
                return Err(FtpSessionError::Protocol(code, user_reply.summary()));
            }
        }

        if cfg.security != Security::Plain {
            let pbsz = session.command("PBSZ 0")?;
            if pbsz.code != 200 {
                return Err(FtpSessionError::Protocol(pbsz.code, pbsz.summary()));
            }
            let prot = session.command("PROT P")?;
            if prot.code != 200 {
                return Err(FtpSessionError::Protocol(prot.code, prot.summary()));
            }
        }

        // Discover capabilities via FEAT.
        if let Ok(feat_reply) = session.command("FEAT") {
            if feat_reply.code == 211 {
                session.caps = FtpCapabilities::parse_feat_reply(&feat_reply.lines);
            }
        }
        if session.caps.utf8 {
            let _ = session.command("OPTS UTF8 ON");
        }
        if let Ok(reply) = session.command("TYPE I") {
            if reply.code == 200 {
                session.binary_mode = true;
            }
        }

        Ok(session)
    }

    fn send_raw_line(&mut self, cmd: &str) -> io::Result<()> {
        let writer = self.reader.get_mut();
        writer.write_all(cmd.as_bytes())?;
        writer.write_all(b"\r\n")?;
        writer.flush()
    }

    fn command(&mut self, cmd: &str) -> Result<FtpReply, FtpSessionError> {
        self.send_raw_line(cmd)?;
        let reply = self.read_reply()?;
        if reply.is_connection_limit() {
            return Err(FtpSessionError::ConnectionLimit(reply.summary()));
        }
        Ok(reply)
    }

    fn read_reply(&mut self) -> io::Result<FtpReply> {
        let mut lines = Vec::new();
        let mut raw = Vec::new();

        raw.clear();
        let n = read_bounded_line(&mut self.reader, &mut raw, MAX_FTP_LINE_BYTES)?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "FTP control connection closed unexpectedly",
            ));
        }
        let first = String::from_utf8_lossy(&raw)
            .trim_end_matches(&['\r', '\n'][..])
            .to_string();
        if first.len() < 3 || !first.as_bytes()[0..3].iter().all(u8::is_ascii_digit) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("malformed FTP reply line: {first}"),
            ));
        }
        let code: u16 = first[0..3]
            .parse()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid FTP reply code"))?;
        let multiline = first.as_bytes().get(3) == Some(&b'-');
        lines.push(first.clone());

        if multiline {
            let end_prefix = format!("{code:03} ");
            while lines.len() < MAX_FTP_REPLY_LINES {
                raw.clear();
                let read = read_bounded_line(&mut self.reader, &mut raw, MAX_FTP_LINE_BYTES)?;
                if read == 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "FTP control connection closed mid-multiline reply",
                    ));
                }
                let line = String::from_utf8_lossy(&raw)
                    .trim_end_matches(&['\r', '\n'][..])
                    .to_string();
                let done = line.starts_with(&end_prefix);
                lines.push(line);
                if done {
                    break;
                }
            }
        }

        Ok(FtpReply { code, lines })
    }

    fn open_passive_data_tcp(&mut self) -> io::Result<TcpStream> {
        let port = if !self.epsv_unsupported {
            let epsv = self.command("EPSV").map_err(FtpSessionError::into_io_error)?;
            if epsv.code == 229 {
                parse_epsv_port(epsv.first_line()).ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("could not parse EPSV port from '{}'", epsv.first_line()),
                    )
                })?
            } else if matches!(epsv.code, 500 | 501 | 502 | 522) {
                self.epsv_unsupported = true;
                self.request_pasv_port()?
            } else {
                return Err(io::Error::other(format!("EPSV failed: {}", epsv.summary())));
            }
        } else {
            self.request_pasv_port()?
        };

        let tcp = if self.uses_proxy {
            if let Some((route, password)) = &self.proxy_route {
                crate::network_proxy::connect_explicit_route(
                    route,
                    password,
                    &self.host,
                    port,
                    self.connect_timeout,
                )
                .map_err(|e| io::Error::other(format!("{e:#}")))?
            } else {
                crate::network_proxy::connect(&self.host, port, self.connect_timeout)
                    .map_err(|e| io::Error::other(format!("{e:#}")))?
            }
        } else {
            crate::network_proxy::direct(&self.peer_ip.to_string(), port, self.connect_timeout)
                .map_err(|e| io::Error::other(format!("{e:#}")))?
        };
        let _ = tcp.set_nodelay(true);
        let _ = tcp.set_read_timeout(Some(self.io_timeout));
        let _ = tcp.set_write_timeout(Some(self.io_timeout));
        Ok(tcp)
    }

    fn request_pasv_port(&mut self) -> io::Result<u16> {
        let pasv = self.command("PASV").map_err(FtpSessionError::into_io_error)?;
        if pasv.code != 227 {
            return Err(io::Error::other(format!("PASV failed: {}", pasv.summary())));
        }
        if !allow_pasv_fallback(&self.host, self.peer_ip, self.uses_proxy) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "PASV fallback unavailable on IPv6 control socket",
            ));
        }
        parse_pasv_port(pasv.first_line()).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("could not parse PASV port from '{}'", pasv.first_line()),
            )
        })
    }

    fn upgrade_data_stream(&self, tcp: TcpStream) -> io::Result<FtpTransportStream> {
        if self.security == Security::Plain {
            Ok(FtpTransportStream::Plain(tcp))
        } else {
            let tls_ctx = self
                .tls
                .as_ref()
                .ok_or_else(|| io::Error::other("missing FTPS TLS context for data channel"))?;
            tls_ctx.upgrade(tcp)
        }
    }

    fn read_data_listing(&mut self, cmd: &str) -> Result<Vec<u8>, FtpSessionError> {
        self.read_listing_until(cmd, None)
    }

    fn read_listing_until(
        &mut self,
        cmd: &str,
        stop: Option<&AtomicBool>,
    ) -> Result<Vec<u8>, FtpSessionError> {
        let data_tcp = self.open_passive_data_tcp()?;
        self.send_raw_line(cmd)?;
        let pre = self.read_reply()?;
        if pre.is_connection_limit() {
            return Err(FtpSessionError::ConnectionLimit(pre.summary()));
        }
        if !matches!(pre.code, 125 | 150) {
            drop(data_tcp);
            return Err(FtpSessionError::Protocol(pre.code, pre.summary()));
        }
        let mut data_stream = self.upgrade_data_stream(data_tcp)?;
        let mut buf = Vec::new();
        let mut chunk = [0u8; 16 * 1024];
        loop {
            if stop.is_some_and(|s| s.load(Ordering::Acquire)) {
                return Err(io::Error::from(io::ErrorKind::Interrupted).into());
            }
            let n = data_stream.read(&mut chunk)?;
            if n == 0 {
                break;
            }
            if buf.len().saturating_add(n) > MAX_FTP_LISTING_BYTES {
                return Err(FtpSessionError::Io(io::Error::other(
                    "FTP directory listing exceeded 64 MiB safety limit",
                )));
            }
            buf.extend_from_slice(&chunk[..n]);
        }
        let _ = data_stream.shutdown_transfer(false);
        drop(data_stream);

        let done = self.read_reply()?;
        if !matches!(done.code, 226 | 250) {
            return Err(FtpSessionError::Protocol(done.code, done.summary()));
        }
        Ok(buf)
    }

    /// Lists `dir` using `MLSD <dir>` (with automatic fallback to `CWD <dir>` + `MLSD` and
    /// legacy `CWD <dir>` + `LIST`).
    fn list_directory(&mut self, dir: &str) -> Result<(Vec<FtpAuditEntry>, bool), FtpSessionError> {
        validate_arg(dir)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;

        if self.caps.mlsd && !self.mlsd_failed_permanently {
            if !self.mlsd_requires_cwd {
                let cmd = if dir == "/" {
                    "MLSD /".to_string()
                } else {
                    format!("MLSD {dir}")
                };
                match self.read_data_listing(&cmd) {
                    Ok(bytes) => return Ok((parse_mlsd_audit_entries(&bytes), true)),
                    Err(FtpSessionError::Protocol(code, _)) if matches!(code, 500 | 501 | 504 | 550) => {
                        // Retry via CWD + MLSD (many FTP servers disallow arguments to MLSD).
                        self.mlsd_requires_cwd = true;
                    }
                    Err(FtpSessionError::Protocol(502, _)) => {
                        self.mlsd_failed_permanently = true;
                    }
                    Err(other) => return Err(other),
                }
            }

            if self.mlsd_requires_cwd && !self.mlsd_failed_permanently {
                let cwd = self.command(&format!("CWD {dir}"))?;
                if cwd.code != 250 {
                    return Err(FtpSessionError::Protocol(cwd.code, cwd.summary()));
                }
                match self.read_data_listing("MLSD") {
                    Ok(bytes) => return Ok((parse_mlsd_audit_entries(&bytes), true)),
                    Err(FtpSessionError::Protocol(code, _)) if matches!(code, 500 | 502) => {
                        self.mlsd_failed_permanently = true;
                    }
                    Err(other) => return Err(other),
                }
            }
        }

        // Legacy fallback: CWD <dir> + LIST
        let cwd = self.command(&format!("CWD {dir}"))?;
        if cwd.code != 250 {
            return Err(FtpSessionError::Protocol(cwd.code, cwd.summary()));
        }
        let bytes = self.read_data_listing("LIST")?;
        Ok((parse_list_audit_entries(&bytes), false))
    }

    fn recursive_listing(
        &mut self,
        dir: &str,
        baseline: &[FtpAuditEntry],
        stop: &AtomicBool,
        unsupported: &AtomicBool,
    ) -> Result<Option<Vec<FtpAuditEntry>>, FtpSessionError> {
        validate_arg(dir).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        if self.caps.mlsd && !self.mlsd_requires_cwd && !self.mlsd_failed_permanently
            && self.command(&format!("CWD {dir}"))?.code != 250
        {
            return Ok(None);
        }
        match self.read_listing_until("LIST -aR", Some(stop)) {
            Ok(data) => Ok(parse_recursive_listing(&data, dir, baseline, stop)),
            Err(FtpSessionError::Protocol(500 | 501 | 502 | 504, _)) => {
                unsupported.store(true, Ordering::Release);
                Ok(None)
            }
            Err(FtpSessionError::Protocol(450 | 550 | 553, _)) => Ok(None),
            Err(err) => Err(err),
        }
    }

    fn avbl(&mut self, path: &str) -> io::Result<Option<u64>> {
        if !self.caps.avbl {
            return Ok(None);
        }
        validate_arg(path)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
        let reply = self
            .command(&format!("AVBL {path}"))
            .map_err(FtpSessionError::into_io_error)?;
        if reply.code == 213 {
            let text = reply.first_line();
            let num_str = text.get(4..).unwrap_or("").trim();
            if let Ok(bytes) = num_str.parse::<u64>() {
                return Ok(Some(bytes));
            }
        }
        Ok(None)
    }

    fn size(&mut self, path: &str) -> io::Result<Option<u64>> {
        validate_arg(path)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
        let reply = self
            .command(&format!("SIZE {path}"))
            .map_err(FtpSessionError::into_io_error)?;
        if reply.code == 213 {
            let num_str = reply.first_line().get(4..).unwrap_or("").trim();
            if let Ok(sz) = num_str.parse::<u64>() {
                return Ok(Some(sz));
            }
        }
        if self.caps.mlsd {
            let mlst = self
                .command(&format!("MLST {path}"))
                .map_err(FtpSessionError::into_io_error)?;
            if mlst.code == 250 {
                for line in mlst.lines.iter().skip(1) {
                    if let Some(entry) = parse_mlsd_audit_line(line) {
                        return Ok(Some(entry.size));
                    }
                }
            }
        }
        Ok(None)
    }

    fn mkdir_all(&mut self, path: &str) -> io::Result<()> {
        let normalized = normalize_ftp_path(path)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        if normalized == "/" {
            return Ok(());
        }
        let mut current = String::new();
        for seg in normalized.split('/').filter(|s| !s.is_empty()) {
            current.push('/');
            current.push_str(seg);
            validate_arg(&current)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
            let reply = self
                .command(&format!("MKD {current}"))
                .map_err(FtpSessionError::into_io_error)?;
            // 257 = created; 521 / 550 = commonly returned when directory already exists.
            if !matches!(reply.code, 257 | 521 | 550) {
                return Err(io::Error::other(format!(
                    "MKD {current} failed: {}",
                    reply.summary()
                )));
            }
        }
        Ok(())
    }

    fn rename(&mut self, from: &str, to: &str) -> io::Result<bool> {
        validate_arg(from)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
        validate_arg(to)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
        let r1 = self
            .command(&format!("RNFR {from}"))
            .map_err(FtpSessionError::into_io_error)?;
        if r1.code != 350 {
            if matches!(r1.code, 500 | 502 | 550 | 553) {
                return Ok(false);
            }
            return Err(io::Error::other(format!("RNFR failed: {}", r1.summary())));
        }
        let r2 = self
            .command(&format!("RNTO {to}"))
            .map_err(FtpSessionError::into_io_error)?;
        if r2.code == 250 {
            Ok(true)
        } else if matches!(r2.code, 500 | 502 | 550 | 553) {
            Ok(false)
        } else {
            Err(io::Error::other(format!("RNTO failed: {}", r2.summary())))
        }
    }

    fn delete_file(&mut self, path: &str) -> io::Result<()> {
        validate_arg(path)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
        let r = self
            .command(&format!("DELE {path}"))
            .map_err(FtpSessionError::into_io_error)?;
        if matches!(r.code, 250 | 200) {
            Ok(())
        } else {
            Err(io::Error::other(format!("DELE {path} failed: {}", r.summary())))
        }
    }

    fn remove_dir(&mut self, path: &str) -> io::Result<()> {
        validate_arg(path)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
        let r = self
            .command(&format!("RMD {path}"))
            .map_err(FtpSessionError::into_io_error)?;
        if matches!(r.code, 250 | 200) {
            Ok(())
        } else {
            Err(io::Error::other(format!("RMD {path} failed: {}", r.summary())))
        }
    }

    fn open_retr(mut self, path: &str) -> io::Result<FtpReadStream> {
        validate_arg(path)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
        if !self.binary_mode {
            if let Ok(reply) = self.command("TYPE I") {
                if reply.code == 200 {
                    self.binary_mode = true;
                }
            }
        }
        let data_tcp = self.open_passive_data_tcp()?;
        self.send_raw_line(&format!("RETR {path}"))?;
        let pre = self.read_reply()?;
        if !matches!(pre.code, 125 | 150) {
            drop(data_tcp);
            return Err(io::Error::other(format!(
                "RETR {path} rejected: {}",
                pre.summary()
            )));
        }
        let data = self.upgrade_data_stream(data_tcp)?;
        Ok(FtpReadStream {
            control: Some(self),
            data: Some(data),
            eof: false,
        })
    }

    fn open_stor(
        mut self,
        final_path: &str,
        pool: Option<Arc<FtpConnectionPool>>,
    ) -> io::Result<FtpWriteStream> {
        validate_arg(final_path)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
        let temp_path = make_ftp_part_path(final_path);
        validate_arg(&temp_path)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
        if !self.binary_mode {
            if let Ok(reply) = self.command("TYPE I") {
                if reply.code == 200 {
                    self.binary_mode = true;
                }
            }
        }
        let data_tcp = self.open_passive_data_tcp()?;
        self.send_raw_line(&format!("STOR {temp_path}"))?;
        let pre = self.read_reply()?;
        if !matches!(pre.code, 125 | 150) {
            drop(data_tcp);
            return Err(ftp_protocol_io_error(
                pre.code,
                format!("STOR {temp_path} rejected: {}", pre.summary()),
            ));
        }
        let data = self.upgrade_data_stream(data_tcp)?;
        Ok(FtpWriteStream {
            control: Some(self),
            data: Some(data),
            pool,
            temp_remote_path: temp_path,
            final_remote_path: final_path.to_string(),
            finalized: false,
        })
    }
}

static FTP_PART_NONCE: AtomicU64 = AtomicU64::new(1);

fn make_ftp_part_path(final_remote: &str) -> String {
    let seq = FTP_PART_NONCE.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0u128, |d| d.as_nanos()) as u64;
    let nonce = nanos
        ^ (u64::from(std::process::id()) << 32)
        ^ seq.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    format!("{final_remote}.troy.{nonce:016x}.part")
}

fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    out: &mut Vec<u8>,
    max_len: usize,
) -> io::Result<usize> {
    out.clear();
    let mut total = 0usize;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok(total);
        }
        let newline_pos = available.iter().position(|&b| b == b'\n');
        let take = newline_pos.map_or(available.len(), |pos| pos + 1);
        if total.saturating_add(take) > max_len {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "FTP control line exceeded safety limit",
            ));
        }
        out.extend_from_slice(&available[..take]);
        reader.consume(take);
        total += take;
        if newline_pos.is_some() {
            return Ok(total);
        }
    }
}

// ---------------------------------------------------------------------------
// Streaming RETR reader & STOR StorageWriteStream (zero local temp files)
// ---------------------------------------------------------------------------

/// Non-seeking streaming reader over an FTP/FTPS `RETR` data channel.
pub struct FtpReadStream {
    control: Option<RawFtpSession>,
    data: Option<FtpTransportStream>,
    eof: bool,
}

impl Read for FtpReadStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.eof {
            return Ok(0);
        }
        let Some(data) = self.data.as_mut() else {
            self.eof = true;
            return Ok(0);
        };
        let n = data.read(buf)?;
        if n == 0 {
            self.eof = true;
            if let Some(mut d) = self.data.take() {
                let _ = d.shutdown_transfer(false);
            }
            if let Some(mut ctrl) = self.control.take() {
                let reply = ctrl.read_reply()?;
                if !matches!(reply.code, 226 | 250) {
                    return Err(io::Error::other(format!(
                        "RETR completion failed: {}",
                        reply.summary()
                    )));
                }
            }
        }
        Ok(n)
    }
}

impl Drop for FtpReadStream {
    fn drop(&mut self) {
        // If stopped early (e.g. 16 KiB Quick Preview), close data & control sockets cleanly
        // without blocking waiting for the server to finish sending remaining megabytes.
        drop(self.data.take());
        drop(self.control.take());
    }
}

/// Non-seeking [`StorageWriteStream`] streaming directly into FTP/FTPS `STOR`.
///
/// Works directly with cross-protocol Copy and `troy_platform::StreamingZipWriter` ZIP64
/// archives with zero local temporary files.
pub struct FtpWriteStream {
    control: Option<RawFtpSession>,
    data: Option<FtpTransportStream>,
    pool: Option<Arc<FtpConnectionPool>>,
    temp_remote_path: String,
    final_remote_path: String,
    finalized: bool,
}

impl FtpWriteStream {
    fn cleanup_temp_via_fresh_pool(&self) {
        if let Some(ref pool) = self.pool {
            if let Ok(mut fresh) = pool.checkout_dedicated() {
                let _ = fresh.delete_file(&self.temp_remote_path);
            }
        }
    }

    fn cleanup_temp(&mut self) {
        drop(self.data.take());
        let deleted = if let Some(mut ctrl) = self.control.take() {
            let _ = ctrl.read_reply();
            ctrl.delete_file(&self.temp_remote_path).is_ok()
        } else {
            false
        };
        if !deleted {
            self.cleanup_temp_via_fresh_pool();
        }
    }
}

impl Write for FtpWriteStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let data = self
            .data
            .as_mut()
            .ok_or_else(|| io::Error::other("FTP write stream already finalized"))?;
        data.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(data) = self.data.as_mut() {
            data.flush()?;
        }
        Ok(())
    }
}

impl StorageWriteStream for FtpWriteStream {
    fn commit(mut self: Box<Self>) -> io::Result<()> {
        self.finalized = true;
        if let Some(mut data) = self.data.take() {
            if let Err(err) = data.flush() {
                drop(data);
                self.cleanup_temp();
                return Err(err);
            }
            if let Err(err) = data.shutdown_transfer(true) {
                drop(data);
                self.cleanup_temp();
                return Err(err);
            }
        }
        let mut ctrl = self
            .control
            .take()
            .ok_or_else(|| io::Error::other("FTP control channel missing on commit"))?;
        let reply = match ctrl.read_reply() {
            Ok(r) => r,
            Err(err) => {
                drop(ctrl);
                self.cleanup_temp_via_fresh_pool();
                return Err(err);
            }
        };
        if !matches!(reply.code, 226 | 250) {
            if ctrl.delete_file(&self.temp_remote_path).is_err() {
                self.cleanup_temp_via_fresh_pool();
            }
            return Err(ftp_protocol_io_error(
                reply.code,
                format!("STOR {} failed on commit: {}", self.final_remote_path, reply.summary()),
            ));
        }

        let mut renamed = ctrl.rename(&self.temp_remote_path, &self.final_remote_path);
        if matches!(renamed, Ok(false)) {
            let _ = ctrl.delete_file(&self.final_remote_path);
            renamed = ctrl.rename(&self.temp_remote_path, &self.final_remote_path);
        }
        match renamed {
            Ok(true) => Ok(()),
            Ok(false) => {
                if ctrl.delete_file(&self.temp_remote_path).is_err() {
                    self.cleanup_temp_via_fresh_pool();
                }
                Err(io::Error::other(format!(
                    "FTP atomic rename {} -> {} rejected by server",
                    self.temp_remote_path, self.final_remote_path
                )))
            }
            Err(err) => {
                if ctrl.delete_file(&self.temp_remote_path).is_err() {
                    self.cleanup_temp_via_fresh_pool();
                }
                Err(err)
            }
        }
    }

    fn abort(mut self: Box<Self>) -> io::Result<()> {
        self.finalized = true;
        self.cleanup_temp();
        Ok(())
    }
}

impl Drop for FtpWriteStream {
    fn drop(&mut self) {
        if !self.finalized {
            self.finalized = true;
            self.cleanup_temp();
        }
    }
}

// ---------------------------------------------------------------------------
// Adaptive 1..4 Connection Pool with 421/530 auto-backoff
// ---------------------------------------------------------------------------

fn is_stale_ftp_io_error(err: &io::Error) -> bool {
    if matches!(
        err.kind(),
        io::ErrorKind::UnexpectedEof
            | io::ErrorKind::BrokenPipe
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::TimedOut
            | io::ErrorKind::NotConnected
    ) {
        return true;
    }
    let lower = err.to_string().to_ascii_lowercase();
    lower.contains("421")
        || lower.contains("closed unexpectedly")
        || lower.contains("connection reset")
        || lower.contains("broken pipe")
}

/// Bounded `1..=4` FTP/FTPS connection pool with shared FTPS TLS session resumption and
/// immediate automatic concurrency backoff on `421` / `530` server connection limits.
pub struct FtpConnectionPool {
    config: FtpAuditConfig,
    tls: Mutex<Option<Arc<AuditFtpTlsContext>>>,
    max_limit: AtomicUsize,
    active_count: AtomicUsize,
    backoff_events: AtomicUsize,
    recursive_unsupported: AtomicBool,
    idle: Mutex<Vec<(RawFtpSession, Instant)>>,
}

impl FtpConnectionPool {
    /// Creates a new bounded connection pool for `config`.
    #[must_use]
    pub fn new(config: FtpAuditConfig) -> Self {
        let initial = config.effective_concurrency();
        Self {
            config,
            tls: Mutex::new(None),
            max_limit: AtomicUsize::new(initial),
            active_count: AtomicUsize::new(0),
            backoff_events: AtomicUsize::new(0),
            recursive_unsupported: AtomicBool::new(false),
            idle: Mutex::new(Vec::new()),
        }
    }

    /// Current adaptive pool concurrency limit (`1..=4`).
    #[must_use]
    pub fn current_limit(&self) -> usize {
        self.max_limit.load(Ordering::Acquire)
    }

    /// Number of times `421`/`530` connection-limit auto-backoff was triggered.
    #[must_use]
    pub fn backoff_count(&self) -> usize {
        self.backoff_events.load(Ordering::Acquire)
    }

    fn get_or_init_tls(&self) -> io::Result<Option<Arc<AuditFtpTlsContext>>> {
        if self.config.security == Security::Plain {
            return Ok(None);
        }
        let mut guard = self
            .tls
            .lock()
            .map_err(|_| io::Error::other("FTP TLS mutex poisoned"))?;
        if let Some(ctx) = guard.as_ref() {
            return Ok(Some(ctx.clone()));
        }
        let created = Arc::new(AuditFtpTlsContext::new(&self.config.host, self.config.port)?);
        *guard = Some(created.clone());
        Ok(Some(created))
    }

    /// Shrinks the pool concurrency limit down toward `1` after a `421`/`530` rejection.
    fn record_connection_limit_backoff(&self) {
        self.backoff_events.fetch_add(1, Ordering::AcqRel);
        let active = self.active_count.load(Ordering::Acquire);
        let target = active.saturating_sub(1).max(1);
        let mut cur = self.max_limit.load(Ordering::Acquire);
        while cur > target {
            let next = target.min(cur.saturating_sub(1)).max(1);
            match self.max_limit.compare_exchange(
                cur,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(observed) => cur = observed,
            }
        }
        // Trim excess idle connections if pool shrank.
        if let Ok(mut idle) = self.idle.lock() {
            let limit = self.max_limit.load(Ordering::Acquire);
            while idle.len() > limit {
                idle.pop();
            }
        }
    }

    fn acquire_tagged(&self) -> Result<(RawFtpSession, bool), FtpSessionError> {
        if let Ok(mut idle) = self.idle.lock() {
            while let Some((sess, returned_at)) = idle.pop() {
                if returned_at.elapsed() <= FTP_POOL_IDLE_TTL {
                    self.active_count.fetch_add(1, Ordering::AcqRel);
                    return Ok((sess, true));
                }
                drop(sess);
            }
        }
        let tls = self.get_or_init_tls()?;
        self.active_count.fetch_add(1, Ordering::AcqRel);
        match RawFtpSession::connect_and_login(&self.config, tls) {
            Ok(sess) => Ok((sess, false)),
            Err(FtpSessionError::ConnectionLimit(msg)) => {
                self.record_connection_limit_backoff();
                self.active_count.fetch_sub(1, Ordering::AcqRel);
                Err(FtpSessionError::ConnectionLimit(msg))
            }
            Err(other) => {
                self.active_count.fetch_sub(1, Ordering::AcqRel);
                Err(other)
            }
        }
    }

    fn acquire(&self) -> Result<RawFtpSession, FtpSessionError> {
        self.acquire_tagged().map(|(s, _)| s)
    }

    fn release(&self, session: RawFtpSession) {
        self.active_count.fetch_sub(1, Ordering::AcqRel);
        let limit = self.max_limit.load(Ordering::Acquire);
        if let Ok(mut idle) = self.idle.lock() {
            if idle.len() < limit {
                idle.push((session, Instant::now()));
            }
        }
    }

    fn release_failed(&self) {
        self.active_count.fetch_sub(1, Ordering::AcqRel);
    }

    /// Acquires a fresh or idle session and detaches it from the pool for a streaming transfer,
    /// returning `(session, reused_from_idle)`.
    fn checkout_dedicated_tagged(&self) -> io::Result<(RawFtpSession, bool)> {
        match self.acquire_tagged() {
            Ok((sess, reused)) => {
                // Transfer ownership out of the pool's active count once detached.
                self.active_count.fetch_sub(1, Ordering::AcqRel);
                Ok((sess, reused))
            }
            Err(err) => Err(err.into_io_error()),
        }
    }

    /// Acquires a fresh or idle session and detaches it from the pool for a streaming transfer.
    fn checkout_dedicated(&self) -> io::Result<RawFtpSession> {
        self.checkout_dedicated_tagged().map(|(s, _)| s)
    }
}

// ---------------------------------------------------------------------------
// Adaptive Parallel BFS FtpScanDriver
// ---------------------------------------------------------------------------

struct FtpBfsQueue {
    pending: VecDeque<(String, String, usize)>, // (remote_abs_path, rel_path, depth)
    in_flight: usize,
    visited: HashSet<String>,
    stopping: bool,
}

enum FtpWorkerMessage {
    Batch {
        current_path: String,
        entries: Vec<StreamScanEntry>,
    },
    AccessDenied(PathBuf),
    Fatal(String),
}

/// Adaptive FTP/FTPS streaming [`ScanDriver`] using a `1..=4` connection pool with automatic
/// `421`/`530` backoff, `MLSD` primary + `LIST` fallback, symlink skip, and depth cap.
pub struct FtpScanDriver {
    pool: Arc<FtpConnectionPool>,
}

impl FtpScanDriver {
    /// Creates a new [`FtpScanDriver`] from `config`.
    #[must_use]
    pub fn new(config: FtpAuditConfig) -> Self {
        Self {
            pool: Arc::new(FtpConnectionPool::new(config)),
        }
    }

    /// Creates an [`FtpScanDriver`] sharing an existing [`FtpConnectionPool`].
    #[must_use]
    pub fn with_pool(pool: Arc<FtpConnectionPool>) -> Self {
        Self { pool }
    }

    /// Exposes the underlying pool (for diagnostics, concurrency/backoff inspection, or reuse).
    #[must_use]
    pub fn pool(&self) -> &Arc<FtpConnectionPool> {
        &self.pool
    }
}

impl ScanDriver for FtpScanDriver {
    fn driver_name(&self) -> &str {
        "ftp"
    }

    fn scan_stream(
        &self,
        root: &Path,
        cancel: &CancellationToken,
        sink: &mut dyn ScanSink,
    ) -> Result<(), ScanError> {
        let root_str = normalize_ftp_path(&root.to_string_lossy()).map_err(|_| {
            ScanError::InvalidPath {
                path: root.to_path_buf(),
            }
        })?;
        if cancel.is_cancelled() {
            return Err(ScanError::Cancelled);
        }

        // Immediately surface the initial path so Troy's UI shows feedback while connecting.
        sink.report_current_path(&root_str);

        // Establish primary control connection first to probe FEAT capabilities & AVBL.
        let (mut primary, mut primary_reused) =
            self.pool.acquire_tagged().map_err(|e| ScanError::Io {
                path: root.to_path_buf(),
                message: format!("FTP connect failed: {}", e.into_io_error()),
            })?;
        let avbl_free = match primary.avbl(&root_str) {
            Ok(val) => val,
            Err(err) if primary_reused && is_stale_ftp_io_error(&err) => {
                self.pool.release_failed();
                let (fresh, reused_again) =
                    self.pool.acquire_tagged().map_err(|e| ScanError::Io {
                        path: root.to_path_buf(),
                        message: format!("FTP reconnect failed: {}", e.into_io_error()),
                    })?;
                primary = fresh;
                primary_reused = reused_again;
                primary.avbl(&root_str).ok().flatten()
            }
            Err(_) => None,
        };
        let caps = primary.caps.clone();
        let volume_stats = avbl_free.map(|free_bytes| VolumeStats {
            total_bytes: free_bytes,
            free_bytes,
            ..VolumeStats::default()
        });

        sink.set_metadata(StreamScanMetadata {
            protocol_mode: caps.protocol_mode_badge().to_string(),
            volume_stats,
            is_admin: false,
            logical_size_only: true,
        });

        let desired_workers = self.pool.current_limit().clamp(1, MAX_FTP_POOL_CONCURRENCY);
        let shared = Arc::new((
            Mutex::new(FtpBfsQueue {
                pending: VecDeque::from([(root_str.clone(), String::new(), 0usize)]),
                in_flight: 0,
                visited: HashSet::from([root_str.clone()]),
                stopping: false,
            }),
            Condvar::new(),
        ));

        let stop_flag = Arc::new(AtomicBool::new(false));
        let (tx, rx) = crossbeam_channel::bounded::<FtpWorkerMessage>(64);
        let used_list_fallback = Arc::new(AtomicBool::new(!caps.mlsd));

        let mut handles = Vec::with_capacity(desired_workers);
        let mut primary_opt = Some(primary);

        for worker_idx in 0..desired_workers {
            let pool = Arc::clone(&self.pool);
            let shared_q = Arc::clone(&shared);
            let stop = Arc::clone(&stop_flag);
            let tx_w = tx.clone();
            let list_flag = Arc::clone(&used_list_fallback);
            let initial_session = if worker_idx == 0 {
                primary_opt.take()
            } else {
                None
            };

            let handle = thread::Builder::new()
                .name(format!("troy-ftp-scan-{worker_idx}"))
                .spawn(move || {
                    let mut session = match initial_session {
                        Some(s) => s,
                        None => {
                            {
                                let (lock, cv) = &*shared_q;
                                let Ok(mut q) = lock.lock() else { return };
                                loop {
                                    let work = q.pending.len() + q.in_flight;
                                    if work == 0 || q.stopping || stop.load(Ordering::Acquire)
                                        || worker_idx >= pool.current_limit()
                                    {
                                        return;
                                    }
                                    if work > worker_idx && !q.pending.is_empty() {
                                        break;
                                    }
                                    let Ok((guard, _)) = cv.wait_timeout(q, Duration::from_millis(50))
                                    else { return };
                                    q = guard;
                                }
                            }
                            match pool.acquire() {
                                Ok(s) => s,
                                Err(FtpSessionError::ConnectionLimit(_)) => {
                                    // Pool automatically backed off; remaining workers finish the BFS.
                                    return;
                                }
                                Err(e) => {
                                    // Secondary worker dial failure: fall back gracefully if worker 0 is alive.
                                    let _ = e;
                                    return;
                                }
                            }
                        }
                    };

                    let mut session_healthy = true;
                    let mut session_released = false;
                    let mut session_reused = worker_idx == 0 && primary_reused;
                    let mut worker0_limit_retries: u32 = 0;
                    let mut worker_net_retries: u32 = 0;
                    let mut try_recursive = true;
                    loop {
                        if stop.load(Ordering::Acquire) {
                            break;
                        }
                        // If pool shrank below this worker's index, retire cleanly once idle.
                        if worker_idx > 0 && worker_idx >= pool.current_limit() {
                            break;
                        }

                        let task = {
                            let (lock, cv) = &*shared_q;
                            let mut q = match lock.lock() {
                                Ok(g) => g,
                                Err(_) => break,
                            };
                            loop {
                                if q.stopping || stop.load(Ordering::Acquire) {
                                    break None;
                                }
                                if let Some(item) = q.pending.pop_front() {
                                    q.in_flight += 1;
                                    break Some(item);
                                }
                                if q.in_flight == 0 {
                                    break None;
                                }
                                let (new_g, _) =
                                    match cv.wait_timeout(q, Duration::from_millis(50)) {
                                        Ok(pair) => pair,
                                        Err(_) => return,
                                    };
                                q = new_g;
                            }
                        };

                        let Some((dir_abs, rel_prefix, depth)) = task else {
                            break;
                        };

                        let mut bulk_failed = false;
                        let list_res = session.list_directory(&dir_abs).and_then(|(entries, mlsd)| {
                            if depth == 0 && try_recursive && !stop.load(Ordering::Acquire)
                                && !pool.recursive_unsupported.load(Ordering::Acquire)
                                && entries.iter().any(|entry| entry.is_dir)
                                && !entries.iter().any(|entry| entry.name == "-aR")
                            {
                                try_recursive = false;
                                match session.recursive_listing(
                                    &dir_abs, &entries, &stop, &pool.recursive_unsupported,
                                ) {
                                    Ok(Some(all)) => return Ok((all, false, true)),
                                    Ok(None) => {}
                                    Err(err) => {
                                        bulk_failed = true;
                                        return Err(err);
                                    }
                                }
                            }
                            Ok((entries, mlsd, false))
                        });
                        match list_res {
                            Ok((entries, used_mlsd, recursive)) => {
                                session_reused = false;
                                if !used_mlsd {
                                    list_flag.store(true, Ordering::Release);
                                }
                                let mut subdirs = Vec::new();
                                let mut stream_entries = Vec::with_capacity(entries.len().min(1024));

                                for entry in entries {
                                    if stop.load(Ordering::Acquire) {
                                        break;
                                    }
                                    if stream_entries.len() == 1024 {
                                        let batch = std::mem::replace(&mut stream_entries, Vec::with_capacity(1024));
                                        if tx_w.send(FtpWorkerMessage::Batch {
                                            current_path: dir_abs.clone(),
                                            entries: batch,
                                        }).is_err() {
                                            break;
                                        }
                                    }
                                    let child_rel = if rel_prefix.is_empty() {
                                        entry.name.clone()
                                    } else {
                                        format!("{rel_prefix}/{}", entry.name)
                                    };

                                    if entry.is_symlink {
                                        // Record symlink metadata but NEVER recurse into it.
                                        stream_entries.push(StreamScanEntry {
                                            relative_path: child_rel,
                                            is_dir: false,
                                            is_symlink: true,
                                            is_cloud_only: false,
                                            is_restricted: false,
                                            allocated_bytes: 0,
                                            logical_bytes: 0,
                                            file_id: None,
                                            nlink: 1,
                                            owner: entry.owner,
                                        });
                                        continue;
                                    }

                                    if entry.is_dir {
                                        stream_entries.push(StreamScanEntry {
                                            relative_path: child_rel.clone(),
                                            is_dir: true,
                                            is_symlink: false,
                                            is_cloud_only: false,
                                            is_restricted: false,
                                            allocated_bytes: 0,
                                            logical_bytes: 0,
                                            file_id: None,
                                            nlink: 1,
                                            owner: entry.owner,
                                        });
                                        if !recursive && depth < MAX_FTP_SCAN_DEPTH {
                                            if let Ok(child_abs) = join_ftp_path(&dir_abs, &entry.name) {
                                                subdirs.push((child_abs, child_rel, depth + 1));
                                            }
                                        }
                                    } else {
                                        stream_entries.push(StreamScanEntry {
                                            relative_path: child_rel,
                                            is_dir: false,
                                            is_symlink: false,
                                            is_cloud_only: false,
                                            is_restricted: false,
                                            allocated_bytes: entry.size,
                                            logical_bytes: entry.size,
                                            file_id: None,
                                            nlink: 1,
                                            owner: entry.owner,
                                        });
                                    }
                                }

                                {
                                    let (lock, cv) = &*shared_q;
                                    if let Ok(mut q) = lock.lock() {
                                        for (sub_abs, sub_rel, sub_depth) in subdirs {
                                            if q.visited.insert(sub_abs.clone()) {
                                                q.pending.push_back((sub_abs, sub_rel, sub_depth));
                                            }
                                        }
                                        q.in_flight = q.in_flight.saturating_sub(1);
                                        cv.notify_all();
                                    }
                                }

                                if tx_w
                                    .send(FtpWorkerMessage::Batch {
                                        current_path: dir_abs,
                                        entries: stream_entries,
                                    })
                                    .is_err()
                                {
                                    break;
                                }
                            }
                            Err(FtpSessionError::ConnectionLimit(msg)) => {
                                pool.record_connection_limit_backoff();
                                if worker_idx == 0 {
                                    worker0_limit_retries += 1;
                                    if worker0_limit_retries <= 3 && !stop.load(Ordering::Acquire) {
                                        // Re-queue directory and reconnect worker 0 after backoff.
                                        {
                                            let (lock, cv) = &*shared_q;
                                            if let Ok(mut q) = lock.lock() {
                                                q.pending.push_front((dir_abs, rel_prefix, depth));
                                                q.in_flight = q.in_flight.saturating_sub(1);
                                                cv.notify_all();
                                            }
                                        }
                                        pool.release_failed();
                                        session_released = true;
                                        let backoff_ms = 200u64 << (worker0_limit_retries - 1);
                                        let deadline = Instant::now() + Duration::from_millis(backoff_ms);
                                        while Instant::now() < deadline && !stop.load(Ordering::Acquire) {
                                            thread::sleep(Duration::from_millis(25));
                                        }
                                        if stop.load(Ordering::Acquire) {
                                            session_healthy = false;
                                            break;
                                        }
                                        match pool.acquire() {
                                            Ok(fresh) => {
                                                session = fresh;
                                                session_released = false;
                                                continue;
                                            }
                                            Err(err) => {
                                                let (lock, cv) = &*shared_q;
                                                if let Ok(mut q) = lock.lock() {
                                                    q.stopping = true;
                                                    cv.notify_all();
                                                }
                                                session_healthy = false;
                                                let _ = tx_w.send(FtpWorkerMessage::Fatal(format!(
                                                    "FTP connection limit reconnect failed: {}",
                                                    err.into_io_error()
                                                )));
                                                break;
                                            }
                                        }
                                    }
                                    // Retries exhausted on primary worker -> fail explicitly.
                                    let (lock, cv) = &*shared_q;
                                    if let Ok(mut q) = lock.lock() {
                                        q.in_flight = q.in_flight.saturating_sub(1);
                                        q.stopping = true;
                                        cv.notify_all();
                                    }
                                    session_healthy = false;
                                    let _ = tx_w.send(FtpWorkerMessage::Fatal(format!(
                                        "FTP server rejected connection (421/530 limit): {msg}"
                                    )));
                                    break;
                                }
                                // Secondary worker: put directory back on queue so worker 0 processes it.
                                let (lock, cv) = &*shared_q;
                                if let Ok(mut q) = lock.lock() {
                                    q.pending.push_front((dir_abs, rel_prefix, depth));
                                    q.in_flight = q.in_flight.saturating_sub(1);
                                    cv.notify_all();
                                }
                                session_healthy = false;
                                break;
                            }
                            Err(FtpSessionError::Protocol(code, msg)) if matches!(code, 550 | 450 | 530) => {
                                if depth == 0 {
                                    let (lock, cv) = &*shared_q;
                                    if let Ok(mut q) = lock.lock() {
                                        q.in_flight = q.in_flight.saturating_sub(1);
                                        q.stopping = true;
                                        cv.notify_all();
                                    }
                                    session_healthy = false;
                                    let _ = tx_w.send(FtpWorkerMessage::Fatal(format!(
                                        "FTP scan root '{dir_abs}' is inaccessible ({code}): {msg}"
                                    )));
                                    break;
                                }
                                {
                                    let (lock, cv) = &*shared_q;
                                    if let Ok(mut q) = lock.lock() {
                                        q.in_flight = q.in_flight.saturating_sub(1);
                                        cv.notify_all();
                                    }
                                }
                                let _ = tx_w.send(FtpWorkerMessage::AccessDenied(PathBuf::from(
                                    dir_abs,
                                )));
                            }
                            Err(err) => {
                                let io_err = err.into_io_error();
                                let transient = bulk_failed
                                    || session_reused
                                    || is_stale_ftp_io_error(&io_err)
                                    || troy_platform::backup::is_transient_network_io_error(&io_err);
                                if transient && worker_net_retries < 3 && !stop.load(Ordering::Acquire) {
                                    worker_net_retries += 1;
                                    session_reused = false;
                                    {
                                        let (lock, cv) = &*shared_q;
                                        if let Ok(mut q) = lock.lock() {
                                            q.pending.push_front((dir_abs, rel_prefix, depth));
                                            q.in_flight = q.in_flight.saturating_sub(1);
                                            cv.notify_all();
                                        }
                                    }
                                    if bulk_failed {
                                        let _ = session.reader.get_mut().shutdown_transfer(false);
                                    }
                                    pool.release_failed();
                                    session_released = true;
                                    match pool.acquire() {
                                        Ok(fresh) => {
                                            session = fresh;
                                            session_released = false;
                                            continue;
                                        }
                                        Err(reconn_err) => {
                                            if worker_idx > 0 {
                                                session_healthy = false;
                                                break;
                                            }
                                            let (lock, cv) = &*shared_q;
                                            if let Ok(mut q) = lock.lock() {
                                                q.stopping = true;
                                                cv.notify_all();
                                            }
                                            session_healthy = false;
                                            let _ = tx_w.send(FtpWorkerMessage::Fatal(
                                                reconn_err.into_io_error().to_string(),
                                            ));
                                            break;
                                        }
                                    }
                                }
                                if worker_idx > 0 {
                                    let (lock, cv) = &*shared_q;
                                    if let Ok(mut q) = lock.lock() {
                                        q.pending.push_front((dir_abs, rel_prefix, depth));
                                        q.in_flight = q.in_flight.saturating_sub(1);
                                        cv.notify_all();
                                    }
                                    session_healthy = false;
                                    break;
                                }
                                {
                                    let (lock, cv) = &*shared_q;
                                    if let Ok(mut q) = lock.lock() {
                                        q.in_flight = q.in_flight.saturating_sub(1);
                                        q.stopping = true;
                                        cv.notify_all();
                                    }
                                }
                                session_healthy = false;
                                let _ = tx_w.send(FtpWorkerMessage::Fatal(io_err.to_string()));
                                break;
                            }
                        }
                    }

                    if !session_released {
                        if session_healthy {
                            pool.release(session);
                        } else {
                            pool.release_failed();
                        }
                    }
                })
                .map_err(|e| ScanError::Io {
                    path: root.to_path_buf(),
                    message: format!("failed to spawn FTP scan worker: {e}"),
                })?;
            handles.push(handle);
        }
        drop(tx);

        let mut fatal_error: Option<String> = None;
        let mut last_progress = Instant::now();

        loop {
            if cancel.is_cancelled() || sink.is_stopping() {
                stop_flag.store(true, Ordering::Release);
                let (lock, cv) = &*shared;
                if let Ok(mut q) = lock.lock() {
                    q.stopping = true;
                    cv.notify_all();
                }
                break;
            }

            match rx.recv_timeout(Duration::from_millis(25)) {
                Ok(FtpWorkerMessage::Batch {
                    current_path,
                    entries,
                }) => {
                    if last_progress.elapsed() >= Duration::from_millis(33) {
                        sink.report_current_path(&current_path);
                        last_progress = Instant::now();
                    }
                    if let Err(err) = sink.push_batch(&entries) {
                        stop_flag.store(true, Ordering::Release);
                        let (lock, cv) = &*shared;
                        if let Ok(mut q) = lock.lock() {
                            q.stopping = true;
                            cv.notify_all();
                        }
                        drop(rx);
                        if cancel.is_cancelled() {
                            let _ = thread::Builder::new()
                                .name("troy-ftp-scan-reap".into())
                                .spawn(move || {
                                    for h in handles {
                                        let _ = h.join();
                                    }
                                });
                            return Err(ScanError::Cancelled);
                        }
                        for h in handles {
                            let _ = h.join();
                        }
                        return if sink.is_partial_stop() && !cancel.is_cancelled() {
                            Ok(())
                        } else {
                            Err(err)
                        };
                    }
                }
                Ok(FtpWorkerMessage::AccessDenied(path)) => {
                    sink.report_access_denied(path);
                }
                Ok(FtpWorkerMessage::Fatal(msg)) => {
                    fatal_error = Some(msg);
                    stop_flag.store(true, Ordering::Release);
                    let (lock, cv) = &*shared;
                    if let Ok(mut q) = lock.lock() {
                        q.stopping = true;
                        cv.notify_all();
                    }
                    break;
                }
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => continue,
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
            }
        }

        drop(rx);
        if cancel.is_cancelled() {
            let _ = thread::Builder::new()
                .name("troy-ftp-scan-reap".into())
                .spawn(move || {
                    for h in handles {
                        let _ = h.join();
                    }
                });
            return Err(ScanError::Cancelled);
        }

        for h in handles {
            let _ = h.join();
        }

        // Update mode badge if runtime fell back from MLSD to LIST.
        if used_list_fallback.load(Ordering::Acquire) && caps.mlsd {
            sink.set_metadata(StreamScanMetadata {
                protocol_mode: "FTP-LIST".to_string(),
                volume_stats,
                is_admin: false,
                logical_size_only: true,
            });
        }

        if cancel.is_cancelled() {
            return Err(ScanError::Cancelled);
        }
        if sink.is_partial_stop() {
            return Ok(());
        }
        if let Some(msg) = fatal_error {
            return Err(ScanError::Io {
                path: root.to_path_buf(),
                message: msg,
            });
        }
        let leftover_pending = shared
            .0
            .lock()
            .map(|q| !q.pending.is_empty())
            .unwrap_or(false);
        if leftover_pending {
            return Err(ScanError::Io {
                path: root.to_path_buf(),
                message: "FTP scan ended with unprocessed directories".to_string(),
            });
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// FtpStorageOpsBackend
// ---------------------------------------------------------------------------

/// [`StorageOpsBackend`] implementation for FTP / FTPS supporting:
/// - `AVBL` free-space probe,
/// - streaming `RETR` / `STOR` (zero local temp files for Copy & `StreamingZipWriter` ZIP64),
/// - `RNFR` / `RNTO` O(1) server-side move,
/// - post-order recursive `DELE` / `RMD` with symlink skip & root `/` protection,
/// - 16 KiB Quick Preview (`preview_head_16k`),
/// - host File Manager reveal callback.
pub struct FtpStorageOpsBackend {
    pool: Arc<FtpConnectionPool>,
    reveal_callback: Option<RevealCallback>,
}

impl FtpStorageOpsBackend {
    /// Creates a new FTP storage operations backend from `config`.
    #[must_use]
    pub fn new(config: FtpAuditConfig, reveal_callback: Option<RevealCallback>) -> Self {
        Self {
            pool: Arc::new(FtpConnectionPool::new(config)),
            reveal_callback,
        }
    }

    /// Creates a backend sharing an existing [`FtpConnectionPool`].
    #[must_use]
    pub fn with_pool(
        pool: Arc<FtpConnectionPool>,
        reveal_callback: Option<RevealCallback>,
    ) -> Self {
        Self {
            pool,
            reveal_callback,
        }
    }

    /// Exposes the underlying [`FtpConnectionPool`].
    #[must_use]
    pub fn pool(&self) -> &Arc<FtpConnectionPool> {
        &self.pool
    }

    fn with_session<T, F>(&self, mut f: F) -> io::Result<T>
    where
        F: FnMut(&mut RawFtpSession) -> io::Result<T>,
    {
        for attempt in 0..2 {
            let (mut session, reused) = self
                .pool
                .acquire_tagged()
                .map_err(FtpSessionError::into_io_error)?;
            match f(&mut session) {
                Ok(val) => {
                    self.pool.release(session);
                    return Ok(val);
                }
                Err(err) => {
                    self.pool.release_failed();
                    if reused && attempt == 0 && is_stale_ftp_io_error(&err) {
                        continue;
                    }
                    return Err(err);
                }
            }
        }
        Err(io::Error::other("FTP operation failed after reconnect"))
    }

    /// Lists immediate subdirectories of `path` and best-effort queries `AVBL` free bytes on
    /// ONE single pooled FTP control session (eliminates spawning a full multi-worker scan
    /// when clicking folders inside the Backup destination picker).
    pub fn list_subfolders_with_free_space(
        &self,
        path: &str,
    ) -> Result<(Vec<RemoteDirEntry>, Option<u64>), String> {
        let norm = normalize_ftp_path(path)?;
        self.with_session(|s| {
            let (entries, _) = s
                .list_directory(&norm)
                .map_err(FtpSessionError::into_io_error)?;
            let free_bytes = s.avbl(&norm).ok().flatten();
            let mut dirs = Vec::new();
            for entry in entries {
                if entry.is_dir && !entry.is_symlink {
                    if let Ok(full_path) = join_ftp_path(&norm, &entry.name) {
                        dirs.push(RemoteDirEntry {
                            name: entry.name,
                            full_path,
                            is_dir: true,
                        });
                    }
                }
            }
            dirs.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
            Ok((dirs, free_bytes))
        })
        .map_err(|e| e.to_string())
    }

    fn collect_post_order_delete_plan(
        session: &mut RawFtpSession,
        root_dir: &str,
        files_out: &mut Vec<String>,
        dirs_out: &mut Vec<String>,
    ) -> io::Result<()> {
        let mut stack: Vec<(String, usize, bool)> = vec![(root_dir.to_string(), 0, false)];
        let mut visited: HashSet<String> = HashSet::from([root_dir.to_string()]);
        while let Some((dir, depth, expanded)) = stack.pop() {
            if expanded {
                dirs_out.push(dir);
                continue;
            }
            stack.push((dir.clone(), depth, true));
            let (entries, _) = session
                .list_directory(&dir)
                .map_err(FtpSessionError::into_io_error)?;
            for entry in entries {
                let child = join_ftp_path(&dir, &entry.name)
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
                if entry.is_symlink || !entry.is_dir {
                    files_out.push(child);
                } else if depth < MAX_FTP_SCAN_DEPTH && visited.insert(child.clone()) {
                    stack.push((child, depth + 1, false));
                }
            }
        }
        Ok(())
    }
}

impl StorageOpsBackend for FtpStorageOpsBackend {
    fn backend_label(&self) -> &str {
        &self.pool.config.label
    }

    fn probe_free_space(&self, path: &Path) -> io::Result<Option<u64>> {
        let remote = path_to_ftp_string(path)?;
        self.with_session(|s| s.avbl(&remote))
    }

    fn open_read(&self, path: &Path) -> io::Result<Box<dyn Read + Send>> {
        let remote = path_to_ftp_string(path)?;
        for attempt in 0..2 {
            let (session, reused) = self.pool.checkout_dedicated_tagged()?;
            match session.open_retr(&remote) {
                Ok(stream) => return Ok(Box::new(stream)),
                Err(err) if reused && attempt == 0 && is_stale_ftp_io_error(&err) => continue,
                Err(err) => return Err(err),
            }
        }
        Err(io::Error::other("FTP RETR failed after reconnect"))
    }

    fn create_write_stream(
        &self,
        path: &Path,
        _expected_size: Option<u64>,
    ) -> io::Result<Box<dyn StorageWriteStream>> {
        let remote = path_to_ftp_string(path)?;
        if remote == "/" {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "cannot open FTP write stream on root '/'",
            ));
        }
        for attempt in 0..2 {
            let (mut session, reused) = self.pool.checkout_dedicated_tagged()?;
            if let Some(parent) = ftp_parent_dir(&remote) {
                if parent != "/" {
                    if let Err(err) = session.mkdir_all(&parent) {
                        if reused && attempt == 0 && is_stale_ftp_io_error(&err) {
                            continue;
                        }
                    }
                }
            }
            match session.open_stor(&remote, Some(Arc::clone(&self.pool))) {
                Ok(stream) => return Ok(Box::new(stream)),
                Err(err) if reused && attempt == 0 && is_stale_ftp_io_error(&err) => continue,
                Err(err) => return Err(err),
            }
        }
        Err(io::Error::other("FTP STOR failed after reconnect"))
    }

    fn mkdir_all(&self, path: &Path) -> io::Result<()> {
        let remote = path_to_ftp_string(path)?;
        self.with_session(|s| s.mkdir_all(&remote))
    }

    fn verify_target(
        &self,
        path: &Path,
        _expected_size: Option<u64>,
    ) -> io::Result<TargetVerification> {
        let remote = path_to_ftp_string(path)?;
        self.with_session(|s| match s.size(&remote)? {
            Some(size_bytes) => Ok(TargetVerification {
                exists: true,
                size_bytes,
                checksum_or_etag: None,
            }),
            None => Ok(TargetVerification {
                exists: false,
                size_bytes: 0,
                checksum_or_etag: None,
            }),
        })
    }

    fn try_server_side_copy_or_move(
        &self,
        src: &Path,
        dst: &Path,
        is_move: bool,
    ) -> io::Result<ServerSideTransferOutcome> {
        // FTP has no standard server-side copy command; RNFR + RNTO provides O(1) move.
        if !is_move {
            return Ok(ServerSideTransferOutcome::Unsupported);
        }
        let src_str = path_to_ftp_string(src)?;
        let dst_str = path_to_ftp_string(dst)?;
        if src_str == "/" || dst_str == "/" {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "cannot move FTP root '/'",
            ));
        }
        let moved = self.with_session(|s| {
            if let Some(parent) = ftp_parent_dir(&dst_str) {
                if parent != "/" {
                    let _ = s.mkdir_all(&parent);
                }
            }
            s.rename(&src_str, &dst_str)
        })?;
        if moved {
            Ok(ServerSideTransferOutcome::Completed)
        } else {
            Ok(ServerSideTransferOutcome::Unsupported)
        }
    }

    fn delete_batch(&self, paths: &[(PathBuf, u64)], _mode: DeleteMode) -> DeleteBatchReport {
        let mut report = DeleteBatchReport::default();
        for (path, estimated_bytes) in paths {
            if let Err(reason) = self.is_protected_path(path) {
                report.failed.push((path.clone(), reason));
                continue;
            }
            let remote = match path_to_ftp_string(path) {
                Ok(p) => p,
                Err(e) => {
                    report.failed.push((path.clone(), e.to_string()));
                    continue;
                }
            };
            let res = self.with_session(|s| {
                // Try direct file delete first.
                if s.delete_file(&remote).is_ok() {
                    return Ok(());
                }
                // Try empty directory removal.
                if s.remove_dir(&remote).is_ok() {
                    return Ok(());
                }
                // Otherwise enumerate directory recursively (skipping symlinks) and delete post-order.
                let mut files = Vec::new();
                let mut dirs = Vec::new();
                Self::collect_post_order_delete_plan(s, &remote, &mut files, &mut dirs)?;
                for f in &files {
                    s.delete_file(f)?;
                }
                for d in &dirs {
                    s.remove_dir(d)?;
                }
                Ok(())
            });
            match res {
                Ok(()) => {
                    report.succeeded.push(path.clone());
                    report.total_freed_bytes =
                        report.total_freed_bytes.saturating_add(*estimated_bytes);
                }
                Err(e) => {
                    report.failed.push((path.clone(), e.to_string()));
                }
            }
        }
        report
    }

    fn preview_head_16k(&self, path: &Path) -> io::Result<Vec<u8>> {
        let mut reader = self.open_read(path)?;
        let mut buf = Vec::with_capacity(PREVIEW_HEAD_BYTES.min(4096));
        reader
            .by_ref()
            .take(PREVIEW_HEAD_BYTES as u64)
            .read_to_end(&mut buf)?;
        Ok(buf)
    }

    fn reveal_in_host(&self, path: &Path) -> Result<(), String> {
        let remote_path = normalize_ftp_path(&path.to_string_lossy())?;
        let Some(cb) = self.reveal_callback.as_ref() else {
            return Err("FTP host reveal callback is not configured".to_string());
        };
        cb(RevealRequest {
            protocol: AuditProtocol::Ftp,
            endpoint: self.pool.config.to_endpoint(),
            path: PathBuf::from(&remote_path),
            remote_path,
        })
    }

    fn is_protected_path(&self, path: &Path) -> Result<(), String> {
        check_protected_ftp_path(path)
    }

    fn walk_source(&self, source: &BackupSourceItem) -> io::Result<Vec<StorageWalkEntry>> {
        let root_abs = path_to_ftp_string(&source.path)?;
        if !source.is_dir {
            return Ok(vec![StorageWalkEntry {
                source_path: PathBuf::from(root_abs),
                relative_path: PathBuf::from(&source.name),
                size_bytes: source.allocated_bytes,
                is_dir: false,
            }]);
        }

        let base_rel = PathBuf::from(&source.name);
        self.with_session(|s| {
            let mut out = Vec::new();
            let mut queue: VecDeque<(String, PathBuf, usize)> =
                VecDeque::from([(root_abs.clone(), base_rel.clone(), 0usize)]);
            let mut visited: HashSet<String> = HashSet::from([root_abs.clone()]);
            while let Some((dir_abs, rel_dir, depth)) = queue.pop_front() {
                let entries = match s.list_directory(&dir_abs) {
                    Ok((entries, _)) => entries,
                    Err(FtpSessionError::Protocol(code, _))
                        if depth > 0 && matches!(code, 450 | 530 | 550) =>
                    {
                        continue;
                    }
                    Err(err) => return Err(err.into_io_error()),
                };
                for entry in entries {
                    if entry.is_symlink {
                        continue;
                    }
                    let child_abs = join_ftp_path(&dir_abs, &entry.name)
                        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
                    let rel_dir_str = rel_dir.to_string_lossy().replace('\\', "/");
                    let rel_dir_trimmed = rel_dir_str.trim_end_matches('/');
                    let child_rel = if rel_dir_trimmed.is_empty() {
                        PathBuf::from(&entry.name)
                    } else {
                        PathBuf::from(format!("{rel_dir_trimmed}/{}", entry.name))
                    };
                    if entry.is_dir {
                        out.push(StorageWalkEntry {
                            source_path: PathBuf::from(&child_abs),
                            relative_path: child_rel.clone(),
                            size_bytes: 0,
                            is_dir: true,
                        });
                        if depth < MAX_FTP_SCAN_DEPTH && visited.insert(child_abs.clone()) {
                            queue.push_back((child_abs, child_rel, depth + 1));
                        }
                    } else {
                        out.push(StorageWalkEntry {
                            source_path: PathBuf::from(child_abs),
                            relative_path: child_rel,
                            size_bytes: entry.size,
                            is_dir: false,
                        });
                    }
                }
            }
            Ok(out)
        })
    }
}

// ---------------------------------------------------------------------------
// 20-thread-safe Unit & Loopback TCP Mock FTP Server Tests
// ---------------------------------------------------------------------------


