use crate::storage;
use anyhow::{bail, Context, Result};
use base64::Engine;
use eframe::egui;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use subtle::ConstantTimeEq;

const QUASAR_HOSTKEYS_FILE: &str = "sftp-hostkeys.json";
const QUASAR_HOSTKEYS_BACKUP: &str = "sftp-hostkeys.json.bak";
const QUASAR_HOSTKEYS_LOCK: &str = "sftp-hostkeys.lock";

pub fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xEFCD_AB89;
    let mut h2: u32 = 0x98BA_DCFE;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xC3D2_E1F0;

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 80];
    for chunk in padded.chunks_exact(64) {
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC_u32),
                _ => (b ^ c ^ d, 0xCA62_C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    for (idx, word) in [h0, h1, h2, h3, h4].into_iter().enumerate() {
        out[idx * 4..idx * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

pub fn hmac_sha1(key: &[u8], data: &[u8]) -> [u8; 20] {
    let mut key_block = [0u8; 64];
    if key.len() > 64 {
        key_block[..20].copy_from_slice(&sha1(key));
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut inner = Vec::with_capacity(64 + data.len());
    for byte in key_block {
        inner.push(byte ^ 0x36);
    }
    inner.extend_from_slice(data);
    let inner_hash = sha1(&inner);

    let mut outer = [0u8; 84];
    for (i, byte) in key_block.into_iter().enumerate() {
        outer[i] = byte ^ 0x5c;
    }
    outer[64..84].copy_from_slice(&inner_hash);
    sha1(&outer)
}



pub fn matches_openssh_hashed_token(token: &str, candidate: &str) -> bool {
    let Some(rest) = token.strip_prefix("|1|") else {
        return false;
    };
    let Some((salt_b64, hash_b64)) = rest.split_once('|') else {
        return false;
    };
    if hash_b64.contains('|') {
        return false;
    }
    let Ok(salt) = base64::engine::general_purpose::STANDARD.decode(salt_b64) else {
        return false;
    };
    let Ok(expected) = base64::engine::general_purpose::STANDARD.decode(hash_b64) else {
        return false;
    };
    if salt.len() != 20 || expected.len() != 20 {
        return false;
    }
    let computed = hmac_sha1(&salt, candidate.as_bytes());
    bool::from(computed.as_slice().ct_eq(expected.as_slice()))
}

fn normalize_host(host: &str) -> String {
    host.trim()
        .trim_matches(['[', ']'])
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

fn query_host_candidates(query: &str) -> Vec<String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let mut candidates = Vec::new();
    let mut push_unique = |value: String| {
        if !value.is_empty() && !candidates.contains(&value) {
            candidates.push(value);
        }
    };
    let stripped_dot = trimmed.trim_end_matches('.');
    push_unique(trimmed.to_owned());
    push_unique(trimmed.to_ascii_lowercase());
    push_unique(stripped_dot.to_owned());
    push_unique(stripped_dot.to_ascii_lowercase());
    if let Some(rest) = trimmed.strip_prefix('[') {
        if let Some((host_part, port_part)) = rest.split_once("]:") {
            let host = normalize_host(host_part);
            if let Ok(port) = port_part.parse::<u16>() {
                push_unique(format!("[{host}]:{port}"));
                if port == 22 {
                    push_unique(host);
                }
            }
        }
    } else if let Some((host_part, port_part)) = trimmed.rsplit_once(':') {
        if !host_part.contains(':') {
            if let Ok(port) = port_part.parse::<u16>() {
                let host = normalize_host(host_part);
                push_unique(format!("[{host}]:{port}"));
                if port == 22 {
                    push_unique(host);
                }
            }
        }
    }
    candidates
}

fn glob_matches(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_idx, mut match_idx) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi].eq_ignore_ascii_case(&t[ti])) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_idx = Some(pi);
            match_idx = ti;
            pi += 1;
        } else if let Some(star) = star_idx {
            pi = star + 1;
            match_idx += 1;
            ti = match_idx;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

pub fn matches_openssh_hashed_host(hosts_field: &str, query: &str) -> bool {
    let candidates = query_host_candidates(query);
    if candidates.is_empty() {
        return false;
    }
    hosts_field.split(',').any(|token| {
        let token = token.trim();
        token.starts_with("|1|")
            && candidates
                .iter()
                .any(|candidate| matches_openssh_hashed_token(token, candidate))
    })
}

fn token_matches_endpoint(token: &str, normalized_host: &str, port: u16) -> bool {
    if token.starts_with("|1|") {
        let target = if port == 22 {
            normalized_host.to_owned()
        } else {
            format!("[{normalized_host}]:{port}")
        };
        return matches_openssh_hashed_token(token, &target);
    }
    if let Some(rest) = token.strip_prefix('[') {
        if let Some((host_part, port_part)) = rest.split_once("]:") {
            return port_part.parse::<u16>().ok() == Some(port)
                && glob_matches(&normalize_host(host_part), normalized_host);
        }
        return false;
    }
    port == 22 && glob_matches(&normalize_host(token), normalized_host)
}

fn hosts_field_matches_endpoint(hosts_field: &str, normalized_host: &str, port: u16) -> bool {
    let mut matched = false;
    for raw_token in hosts_field.split(',') {
        let token = raw_token.trim();
        if token.is_empty() {
            continue;
        }
        if let Some(negated) = token.strip_prefix('!') {
            if token_matches_endpoint(negated, normalized_host, port) {
                return false;
            }
        } else if token_matches_endpoint(token, normalized_host, port) {
            matched = true;
        }
    }
    matched
}

pub fn sha256_fingerprint(raw_key: &[u8]) -> String {
    format!(
        "SHA256:{}",
        base64::engine::general_purpose::STANDARD_NO_PAD.encode(Sha256::digest(raw_key))
    )
}

fn host_key_type(key: &[u8]) -> Option<String> {
    let length = key
        .get(..4)
        .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
        .map(u32::from_be_bytes)? as usize;
    let end = 4usize.checked_add(length)?;
    let kind = key
        .get(4..end)
        .and_then(|bytes| std::str::from_utf8(bytes).ok())?;
    if kind.is_empty()
        || !kind
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-@._".contains(&byte))
    {
        return None;
    }
    Some(kind.to_owned())
}

#[derive(Clone, Serialize, Deserialize)]
struct QuasarHostKey {
    host: String,
    port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key_type: Option<String>,
    key: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntrySource {
    Quasar,
    OpenSsh,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum SourceFilter {
    #[default]
    All,
    Quasar,
    OpenSsh,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnownHostEntry {
    pub id: String,
    pub source: EntrySource,
    pub host_display: String,
    pub host_raw: String,
    pub port: Option<u16>,
    pub hashed: bool,
    pub marker: Option<String>,
    pub algorithm: String,
    pub fingerprint: String,
    pub raw_key: Vec<u8>,
    pub line_index: Option<usize>,
    pub raw_line: Option<String>,
}

impl KnownHostEntry {
    pub fn matches_filter(&self, query: &str) -> bool {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return true;
        }
        let lower = trimmed.to_ascii_lowercase();
        if self.host_display.to_ascii_lowercase().contains(&lower)
            || self.algorithm.to_ascii_lowercase().contains(&lower)
            || self.fingerprint.to_ascii_lowercase().contains(&lower)
        {
            return true;
        }
        if let Some(port) = self.port {
            let host_port = format!("{}:{port}", self.host_raw.to_ascii_lowercase());
            let bracketed = format!("[{}]:{port}", self.host_raw.to_ascii_lowercase());
            if host_port.contains(&lower) || bracketed.contains(&lower) {
                return true;
            }
        }
        if self.hashed && matches_openssh_hashed_host(&self.host_raw, trimmed) {
            return true;
        }
        false
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostKeyTrust {
    Trusted,
    Changed { previous_fingerprint: String },
    Unknown,
}

pub fn default_openssh_known_hosts_path() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|base| base.home_dir().join(".ssh").join("known_hosts"))
}

pub fn parse_openssh_known_hosts(text: &str) -> Vec<KnownHostEntry> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut entries = Vec::new();
    for (index, raw_line) in text.lines().enumerate() {
        let trimmed_end = raw_line.trim_end_matches('\r');
        let line = trimmed_end.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(first) = parts.next() else {
            continue;
        };
        let (marker, hosts_field) = if first.starts_with('@') {
            let Some(hosts) = parts.next() else {
                continue;
            };
            (Some(first.to_owned()), hosts)
        } else {
            (None, first)
        };
        let (Some(alg), Some(b64)) = (parts.next(), parts.next()) else {
            continue;
        };
        let Ok(raw_key) = base64::engine::general_purpose::STANDARD.decode(b64) else {
            continue;
        };
        let hashed = hosts_field
            .split(',')
            .any(|token| token.trim().starts_with("|1|"));
        let fingerprint = sha256_fingerprint(&raw_key);
        entries.push(KnownHostEntry {
            id: format!("openssh:{index}:{fingerprint}"),
            source: EntrySource::OpenSsh,
            host_display: hosts_field.to_owned(),
            host_raw: hosts_field.to_owned(),
            port: None,
            hashed,
            marker,
            algorithm: alg.to_owned(),
            fingerprint,
            raw_key,
            line_index: Some(index),
            raw_line: Some(trimmed_end.to_owned()),
        });
    }
    entries
}

pub fn load_entries_from(
    quasar_path: Option<&Path>,
    openssh_path: Option<&Path>,
) -> Result<Vec<KnownHostEntry>> {
    let mut entries = Vec::new();
    if let Some(path) = quasar_path {
        if path.try_exists()? {
            let bytes = std::fs::read(path)?;
            let hosts: Vec<QuasarHostKey> = serde_json::from_slice(&bytes).with_context(|| {
                format!(
                    "{}: {}",
                    crate::i18n::text("msg.f98b4cd65fd29548"),
                    path.display()
                )
            })?;
            for (index, item) in hosts.into_iter().enumerate() {
                let algorithm = item
                    .key_type
                    .clone()
                    .or_else(|| host_key_type(&item.key))
                    .unwrap_or_else(|| "unknown".into());
                let fingerprint = sha256_fingerprint(&item.key);
                let normalized = normalize_host(&item.host);
                let host_display = if item.port == 22 {
                    normalized.clone()
                } else {
                    format!("[{normalized}]:{}", item.port)
                };
                entries.push(KnownHostEntry {
                    id: format!("quasar:{index}:{normalized}:{}:{fingerprint}", item.port),
                    source: EntrySource::Quasar,
                    host_display,
                    host_raw: item.host,
                    port: Some(item.port),
                    hashed: false,
                    marker: None,
                    algorithm,
                    fingerprint,
                    raw_key: item.key,
                    line_index: None,
                    raw_line: None,
                });
            }
        }
    }
    if let Some(path) = openssh_path {
        if path.try_exists()? {
            let bytes = std::fs::read(path)?;
            let text = String::from_utf8_lossy(&bytes);
            entries.extend(parse_openssh_known_hosts(&text));
        }
    }
    Ok(entries)
}

#[allow(dead_code)]
pub fn load_all_entries() -> Result<Vec<KnownHostEntry>> {
    let quasar_path = storage::path(QUASAR_HOSTKEYS_FILE).ok();
    let openssh_path = default_openssh_known_hosts_path();
    load_entries_from(quasar_path.as_deref(), openssh_path.as_deref())
}

pub fn verify_trusted_host_key_with_paths(
    host: &str,
    port: u16,
    key: &[u8],
    quasar_path: Option<&Path>,
    openssh_path: Option<&Path>,
) -> Result<HostKeyTrust> {
    let normalized = normalize_host(host);
    let key_type = host_key_type(key);
    let mut mismatch_fp: Option<String> = None;

    let openssh_entries = if let Some(path) = openssh_path {
        if path.try_exists()? {
            let bytes = std::fs::read(path)?;
            let text = String::from_utf8_lossy(&bytes);
            parse_openssh_known_hosts(&text)
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };

    for entry in &openssh_entries {
        if entry.marker.as_deref() == Some("@revoked") && entry.raw_key.as_slice() == key {
            return Ok(HostKeyTrust::Changed {
                previous_fingerprint: entry.fingerprint.clone(),
            });
        }
    }

    if let Some(path) = quasar_path {
        if path.try_exists()? {
            let bytes = std::fs::read(path)?;
            let hosts: Vec<QuasarHostKey> = serde_json::from_slice(&bytes).with_context(|| {
                format!(
                    "{}: {}",
                    crate::i18n::text("msg.f98b4cd65fd29548"),
                    path.display()
                )
            })?;
            for saved in hosts {
                if normalize_host(&saved.host) == normalized && saved.port == port {
                    if saved.key.as_slice() == key {
                        return Ok(HostKeyTrust::Trusted);
                    }
                    let saved_type = saved.key_type.or_else(|| host_key_type(&saved.key));
                    if key_type.is_none() || saved_type == key_type || mismatch_fp.is_none() {
                        mismatch_fp = Some(sha256_fingerprint(&saved.key));
                    }
                }
            }
        }
    }

    for entry in openssh_entries {
        if entry.marker.is_some() {
            continue;
        }
        if hosts_field_matches_endpoint(&entry.host_raw, &normalized, port) {
            if entry.raw_key.as_slice() == key {
                return Ok(HostKeyTrust::Trusted);
            }
            if key_type.is_none()
                || key_type.as_deref() == Some(entry.algorithm.as_str())
                || mismatch_fp.is_none()
            {
                mismatch_fp = Some(entry.fingerprint);
            }
        }
    }

    if let Some(previous_fingerprint) = mismatch_fp {
        Ok(HostKeyTrust::Changed {
            previous_fingerprint,
        })
    } else {
        Ok(HostKeyTrust::Unknown)
    }
}

pub fn verify_trusted_host_key(host: &str, port: u16, key: &[u8]) -> Result<HostKeyTrust> {
    let quasar_path = storage::path(QUASAR_HOSTKEYS_FILE).ok();
    let openssh_path = default_openssh_known_hosts_path();
    verify_trusted_host_key_with_paths(
        host,
        port,
        key,
        quasar_path.as_deref(),
        openssh_path.as_deref(),
    )
}

fn backup_path_for(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".bak");
    PathBuf::from(os)
}

fn resolve_writable_known_hosts_target(path: &Path) -> Result<PathBuf> {
    let meta = std::fs::symlink_metadata(path)?;
    if !meta.file_type().is_symlink() {
        return Ok(path.to_path_buf());
    }
    let canonical = std::fs::canonicalize(path)?;
    let target_meta = std::fs::metadata(&canonical)?;
    if !target_meta.is_file() {
        bail!(crate::i18n::text("msg.439456a514bdf91b"));
    }
    #[cfg(windows)]
    if let Some(s) = canonical.to_str() {
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            if rest.as_bytes().get(1) == Some(&b':') {
                return Ok(PathBuf::from(rest));
            }
        }
    }
    Ok(canonical)
}

pub fn delete_entry_with_paths(
    entry: &KnownHostEntry,
    quasar_path: Option<&Path>,
    openssh_path: Option<&Path>,
    quasar_lock_path: Option<&Path>,
) -> Result<()> {
    match entry.source {
        EntrySource::Quasar => {
            let path = quasar_path.context(crate::i18n::text("msg.3385c3ab1e35c35b"))?;
            let _lock_file = if let Some(lock_path) = quasar_lock_path {
                if let Some(parent) = lock_path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let lock = std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create(true)
                    .truncate(false)
                    .open(lock_path)?;
                storage::lock_exclusive_with_timeout(&lock, std::time::Duration::from_secs(2))?;
                Some(lock)
            } else {
                None
            };
            let raw = std::fs::read(path)?;
            let mut hosts: Vec<QuasarHostKey> = serde_json::from_slice(&raw)?;
            let normalized = normalize_host(&entry.host_raw);
            let before = hosts.len();
            let mut removed = false;
            hosts.retain(|item| {
                if !removed
                    && normalize_host(&item.host) == normalized
                    && Some(item.port) == entry.port
                    && item.key == entry.raw_key
                {
                    removed = true;
                    false
                } else {
                    true
                }
            });
            if hosts.len() == before {
                bail!(crate::i18n::text("msg.3385c3ab1e35c35b"));
            }
            let backup = if path.file_name().and_then(|n| n.to_str()) == Some(QUASAR_HOSTKEYS_FILE)
            {
                path.with_file_name(QUASAR_HOSTKEYS_BACKUP)
            } else {
                backup_path_for(path)
            };
            storage::write_atomic(&backup, &raw, false, || Ok(()))?;
            let updated = serde_json::to_vec_pretty(&hosts)?;
            storage::write_atomic(path, &updated, false, || Ok(()))?;
            Ok(())
        }
        EntrySource::OpenSsh => {
            let path = openssh_path.context(crate::i18n::text("msg.3385c3ab1e35c35b"))?;
            let write_target = resolve_writable_known_hosts_target(path)?;
            let raw = std::fs::read(&write_target)?;
            let text = std::str::from_utf8(&raw)
                .context(crate::i18n::text("msg.42a7a958b1e0cb0b"))?;
            let line_ending = if text.contains("\r\n") { "\r\n" } else { "\n" };
            let has_trailing_newline = text.ends_with('\n');
            let target_line = entry
                .raw_line
                .as_deref()
                .context(crate::i18n::text("msg.3385c3ab1e35c35b"))?;
            let lines: Vec<&str> = text.lines().map(|l| l.trim_end_matches('\r')).collect();
            let remove_idx = entry
                .line_index
                .filter(|&idx| lines.get(idx).copied() == Some(target_line))
                .or_else(|| lines.iter().position(|&l| l == target_line))
                .context(crate::i18n::text("msg.3385c3ab1e35c35b"))?;
            let backup = backup_path_for(path);
            storage::write_atomic(&backup, &raw, false, || Ok(()))?;
            let mut out = String::with_capacity(raw.len());
            let mut written = 0usize;
            for (idx, line) in lines.iter().enumerate() {
                if idx == remove_idx {
                    continue;
                }
                if written > 0 {
                    out.push_str(line_ending);
                }
                out.push_str(line);
                written += 1;
            }
            if written > 0 && has_trailing_newline {
                out.push_str(line_ending);
            }
            storage::write_atomic(&write_target, out.as_bytes(), false, || Ok(()))?;
            Ok(())
        }
    }
}

#[allow(dead_code)]
pub fn delete_entry(entry: &KnownHostEntry) -> Result<()> {
    let quasar_path = storage::path(QUASAR_HOSTKEYS_FILE).ok();
    let quasar_lock = storage::path(QUASAR_HOSTKEYS_LOCK).ok();
    let openssh_path = default_openssh_known_hosts_path();
    delete_entry_with_paths(
        entry,
        quasar_path.as_deref(),
        openssh_path.as_deref(),
        quasar_lock.as_deref(),
    )
}

enum KnownHostsBgEvent {
    Loaded(Result<Vec<KnownHostEntry>, String>),
    Deleted {
        delete_result: Result<(), String>,
        reloaded: Result<Vec<KnownHostEntry>, String>,
    },
}

#[derive(Default)]
pub struct Manager {
    pub visible: bool,
    entries: Vec<KnownHostEntry>,
    loaded: bool,
    busy: bool,
    bg_rx: Option<Receiver<KnownHostsBgEvent>>,
    filter: String,
    source_filter: SourceFilter,
    confirm_delete: Option<KnownHostEntry>,
    error: String,
    notice: Option<String>,
    quasar_path_override: Option<PathBuf>,
    openssh_path_override: Option<PathBuf>,
}

impl Manager {
    pub fn open(&mut self) {
        self.visible = true;
        self.start_reload(None);
    }

    fn resolve_paths(&self) -> (Option<PathBuf>, Option<PathBuf>, Option<PathBuf>) {
        if self.quasar_path_override.is_some() || self.openssh_path_override.is_some() {
            (
                self.quasar_path_override.clone(),
                self.openssh_path_override.clone(),
                None,
            )
        } else {
            (
                storage::path(QUASAR_HOSTKEYS_FILE).ok(),
                default_openssh_known_hosts_path(),
                storage::path(QUASAR_HOSTKEYS_LOCK).ok(),
            )
        }
    }

    #[allow(dead_code)]
    pub fn reload(&mut self) {
        self.start_reload(None);
    }

    fn start_reload(&mut self, ctx: Option<egui::Context>) {
        self.error.clear();
        self.loaded = true;
        self.busy = true;
        let (quasar_path, openssh_path, _) = self.resolve_paths();
        let (tx, rx) = mpsc::channel();
        self.bg_rx = Some(rx);
        let spawn_res = std::thread::Builder::new()
            .name("known-hosts-load".to_owned())
            .spawn(move || {
                let outcome = load_entries_from(quasar_path.as_deref(), openssh_path.as_deref())
                    .map_err(|error| format!("{error:#}"));
                let _ = tx.send(KnownHostsBgEvent::Loaded(outcome));
                if let Some(ctx) = ctx {
                    ctx.request_repaint();
                }
                crate::ui_widgets::wake_ui();
            });
        if let Err(error) = spawn_res {
            self.busy = false;
            self.bg_rx = None;
            self.error = error.to_string();
        }
    }

    pub fn poll_background(&mut self) -> bool {
        let mut changed = false;
        let mut disconnected = false;
        let mut events = Vec::new();
        if let Some(rx) = &self.bg_rx {
            loop {
                match rx.try_recv() {
                    Ok(ev) => events.push(ev),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        for ev in events {
            changed = true;
            self.busy = false;
            match ev {
                KnownHostsBgEvent::Loaded(Ok(entries)) => {
                    self.entries = entries;
                    self.loaded = true;
                }
                KnownHostsBgEvent::Loaded(Err(err)) => {
                    self.error = err;
                    self.loaded = true;
                }
                KnownHostsBgEvent::Deleted {
                    delete_result,
                    reloaded,
                } => match delete_result {
                    Ok(()) => {
                        self.notice = Some(crate::i18n::text("msg.455d51a1c91b49c4").into());
                        match reloaded {
                            Ok(entries) => self.entries = entries,
                            Err(err) => self.error = err,
                        }
                    }
                    Err(err) => {
                        self.error = err;
                    }
                },
            }
        }
        if disconnected {
            self.bg_rx = None;
            self.busy = false;
        }
        changed
    }

    #[allow(dead_code)]
    pub fn is_busy(&self) -> bool {
        self.busy
    }

    pub fn filtered_indices(&self) -> Vec<usize> {
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                let source_ok = match self.source_filter {
                    SourceFilter::All => true,
                    SourceFilter::Quasar => entry.source == EntrySource::Quasar,
                    SourceFilter::OpenSsh => entry.source == EntrySource::OpenSsh,
                };
                source_ok && entry.matches_filter(&self.filter)
            })
            .map(|(index, _)| index)
            .collect()
    }

    fn perform_delete(&mut self, entry: KnownHostEntry, ctx: Option<egui::Context>) {
        self.error.clear();
        self.busy = true;
        let (quasar_path, openssh_path, quasar_lock) = self.resolve_paths();
        let (tx, rx) = mpsc::channel();
        self.bg_rx = Some(rx);
        let spawn_res = std::thread::Builder::new()
            .name("known-hosts-delete".to_owned())
            .spawn(move || {
                let delete_result = delete_entry_with_paths(
                    &entry,
                    quasar_path.as_deref(),
                    openssh_path.as_deref(),
                    quasar_lock.as_deref(),
                )
                .map_err(|error| format!("{error:#}"));
                let reloaded = if delete_result.is_ok() {
                    load_entries_from(quasar_path.as_deref(), openssh_path.as_deref())
                        .map_err(|error| format!("{error:#}"))
                } else {
                    Ok(Vec::new())
                };
                let _ = tx.send(KnownHostsBgEvent::Deleted {
                    delete_result,
                    reloaded,
                });
                if let Some(ctx) = ctx {
                    ctx.request_repaint();
                }
                crate::ui_widgets::wake_ui();
            });
        if let Err(error) = spawn_res {
            self.busy = false;
            self.bg_rx = None;
            self.error = error.to_string();
        }
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        self.poll_background();
        if let Some(message) = self.notice.take() {
            crate::ui_widgets::success_message(ctx, message);
        }
        if !self.visible {
            self.confirm_delete = None;
            return;
        }
        if !self.loaded && !self.busy {
            self.start_reload(Some(ctx.clone()));
        }
        let mut visible = self.visible;
        let mut close_clicked = false;
        crate::ui_dialogs::Window::new("msg.45c0ac83a98580ef")
            .id(egui::Id::unique("known-hosts-manager"))
            .open(&mut visible)
            .default_size([740.0_f32, 460.0_f32])
            .resizable(true)
            .collapsible(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    crate::ui_widgets::field_label(ui, crate::i18n::text("msg.27aadec3cebae4f3"));
                    let avail = (ui.available_width()
                        - crate::ui_widgets::CONTROL
                        - crate::ui_widgets::GAP
                        - 16.0_f32)
                        .max(80.0_f32);
                    crate::ui_widgets::pasteable_singleline_with_id(
                        ui,
                        ui.next_auto_id(),
                        egui::TextEdit::singleline(&mut self.filter)
                            .desired_width(avail)
                            .hint_text(crate::i18n::text(
                                "msg.a58f00fea61d0168",
                            )),
                    );
                    if crate::ui_widgets::icon_button(
                        ui,
                        crate::ui_widgets::Icon::Refresh,
                        crate::i18n::text("msg.bf174a22733e2209"),
                        false,
                        !self.busy,
                    )
                    .clicked()
                    {
                        self.start_reload(Some(ctx.clone()));
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.selectable_value(
                        &mut self.source_filter,
                        SourceFilter::All,
                        crate::i18n::text("msg.71e214e1477f66f0"),
                    );
                    ui.selectable_value(
                        &mut self.source_filter,
                        SourceFilter::Quasar,
                        "QUASAR (sftp-hostkeys.json)",
                    );
                    ui.selectable_value(
                        &mut self.source_filter,
                        SourceFilter::OpenSsh,
                        "OpenSSH (~/.ssh/known_hosts)",
                    );
                });
                crate::ui_widgets::error_notification(ui, &self.error);
                ui.separator();

                let filtered = self.filtered_indices();
                ui.small(crate::tr_format!(
                    "msg.5bce3041c70d1d92",
                    shown = filtered.len(),
                    total = self.entries.len()
                ));

                let footer_height =
                    crate::ui_widgets::CONTROL + 2.0_f32 * crate::ui_widgets::GAP + 8.0_f32;
                let table_height = (ui.available_height() - footer_height).max(96.0_f32);
                let row_height = crate::ui_widgets::CONTROL + 6.0_f32;
                let mut pending_delete: Option<KnownHostEntry> = None;

                egui::ScrollArea::both()
                    .id_salt("known-hosts-virtual-table")
                    .max_height(table_height)
                    .auto_shrink([true, false])
                    .show_rows(ui, row_height, filtered.len(), |ui, row_range| {
                        for row_idx in row_range {
                            let entry = &self.entries[filtered[row_idx]];
                            ui.push_id(&entry.id, |ui| {
                                ui.horizontal(|ui| {
                                    let source_text = match entry.source {
                                        EntrySource::Quasar => "QUASAR",
                                        EntrySource::OpenSsh => "OpenSSH",
                                    };
                                    let source_color = match entry.source {
                                        EntrySource::Quasar => egui::Color32::from_rgb(95, 195, 130),
                                        EntrySource::OpenSsh => egui::Color32::from_rgb(130, 175, 235),
                                    };
                                    ui.add_sized(
                                        [72.0, crate::ui_widgets::CONTROL],
                                        egui::Label::new(
                                            egui::RichText::new(source_text).small().color(source_color),
                                        ),
                                    );
                                    let host_label = if entry.hashed {
                                        format!("{} [HMAC-SHA1]", entry.host_display)
                                    } else {
                                        entry.host_display.clone()
                                    };
                                    let host_width = (ui.available_width() * 0.30).clamp(110.0, 240.0);
                                    ui.add_sized(
                                        [host_width, crate::ui_widgets::CONTROL],
                                        egui::Label::new(host_label).truncate(),
                                    )
                                    .on_hover_text(&entry.host_display);

                                    let alg_width = 130.0;
                                    ui.add_sized(
                                        [alg_width, crate::ui_widgets::CONTROL],
                                        egui::Label::new(
                                            egui::RichText::new(&entry.algorithm).small(),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(&entry.algorithm);

                                    let fp_width = (ui.available_width()
                                        - 2.0 * (crate::ui_widgets::CONTROL + crate::ui_widgets::GAP))
                                        .max(100.0);
                                    ui.add_sized(
                                        [fp_width, crate::ui_widgets::CONTROL],
                                        egui::Label::new(
                                            egui::RichText::new(&entry.fingerprint).monospace().small(),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(&entry.fingerprint);

                                    if crate::ui_widgets::icon_button(
                                        ui,
                                        crate::ui_widgets::Icon::Copy,
                                        crate::i18n::text("msg.38fdd16c00e52f1c"),
                                        false,
                                        true,
                                    )
                                    .clicked()
                                    {
                                        crate::ui_widgets::copy_text_with_toast(
                                            ctx,
                                            entry.fingerprint.clone(),
                                        );
                                    }
                                    if crate::ui_widgets::icon_button(
                                        ui,
                                        crate::ui_widgets::Icon::Delete,
                                        crate::i18n::text("msg.5f3a315499cbb8cf"),
                                        false,
                                        !self.busy,
                                    )
                                    .clicked()
                                    {
                                        pending_delete = Some(entry.clone());
                                    }
                                });
                            });
                            ui.separator();
                        }
                    });

                if let Some(entry) = pending_delete {
                    self.confirm_delete = Some(entry);
                }

                crate::ui_widgets::dialog_actions(ui, |ui| {
                    close_clicked = ui
                        .button(crate::i18n::text("msg.a7a4033657e89fc9"))
                        .clicked();
                });
            });

        if let Some(target) = self.confirm_delete.clone() {
            let mut modal_open = true;
            let mut confirmed = false;
            let mut cancelled = false;
            crate::ui_dialogs::Window::new("msg.a53e03c0df86e072")
                .id(egui::Id::unique("known-hosts-delete-confirm"))
                .modal(true)
                .compact_modal()
                .collapsible(false)
                .open(&mut modal_open)
                .default_width(480.0)
                .show(ctx, |ui| {
                    ui.label(crate::i18n::text(
                        "msg.6b30ea5e3cc2e5f1",
                    ));
                    ui.strong(&target.host_display);
                    ui.monospace(&target.fingerprint);
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        cancelled = ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked();
                        confirmed = crate::ui_widgets::destructive_enabled(
                            ui,
                            true,
                            crate::i18n::text("msg.5f3a315499cbb8cf"),
                        )
                        .clicked();
                    });
                });
            if !modal_open || cancelled {
                self.confirm_delete = None;
            } else if confirmed {
                self.confirm_delete = None;
                self.perform_delete(target, Some(ctx.clone()));
            }
        }

        if close_clicked {
            visible = false;
        }
        self.visible = visible;
    }
}


