use anyhow::{Context, Result};
use flate2::{write::DeflateEncoder, Compression};
use regex::Regex;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const REDACTED_SECRET: &str = "[REDACTED: sensitive data]";
const MAX_OPTIONAL_LOG_BYTES: usize = 512 * 1024;

pub const DEFAULT_README: &str = concat!(
    "QUASAR Terminal Diagnostic Bundle\n",
    "=================================\n\n",
    "Contents:\n",
    "- app-info.txt: application version, platform, and runtime counters\n",
    "- policy.txt: active enterprise policy summary\n",
    "- connection-error-log.txt: redacted connection and updater diagnostic entries\n",
    "- message-log.txt: redacted recent application notices\n",
    "- update-protocol.log: redacted updater handoff log (when present)\n\n",
    "Redaction:\n",
    "Private keys (PEM/PPK), Bearer tokens, passwords, secrets, API keys, private IP\n",
    "addresses, and saved session hostnames have been redacted before packaging.\n",
    "Credential vaults, key files, raw terminal dumps, and scrollback are excluded.\n"
);

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320u32 & mask);
        }
    }
    !crc
}

fn sanitize_entry_name(raw: &str) -> Option<String> {
    let normalized = raw.replace('\\', "/");
    let mut parts = Vec::new();
    for segment in normalized.split('/') {
        let seg = segment.trim();
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." || seg.contains('\0') {
            return None;
        }
        parts.push(seg);
    }
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("/"))
}

pub fn is_forbidden_diagnostic_path(name: &str) -> bool {
    let lower = name.replace('\\', "/").to_ascii_lowercase();
    let filename = lower.rsplit('/').next().unwrap_or(&lower);

    if filename == "credentials.vault.json"
        || filename == "vault.json"
        || filename.ends_with(".vault.json")
        || filename.ends_with(".ppk")
        || filename.ends_with(".pem")
        || filename.ends_with(".key")
    {
        return true;
    }
    if lower.contains("/.ssh/id_")
        || lower.starts_with(".ssh/id_")
        || filename.starts_with("id_rsa")
        || filename.starts_with("id_ed25519")
        || filename.starts_with("id_ecdsa")
        || filename.starts_with("id_dsa")
    {
        return true;
    }
    const FORBIDDEN_SUBSTRINGS: [&str; 12] = [
        "ai_key",
        "ai-key",
        "api_key",
        "api-key",
        "apikey",
        "keyring",
        "dpapi",
        "terminal_dump",
        "terminal-dump",
        "raw_terminal",
        "raw-terminal",
        "pty_dump",
    ];
    if FORBIDDEN_SUBSTRINGS.iter().any(|s| lower.contains(s)) {
        return true;
    }
    filename.contains("scrollback") || filename.contains("session_dump")
}

fn strip_pem_and_ppk_blocks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_pem = false;
    let mut in_ppk_priv = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if !in_pem && trimmed.starts_with("-----BEGIN ") && trimmed.contains("PRIVATE KEY") {
            in_pem = true;
            out.push_str(REDACTED_SECRET);
            out.push('\n');
            continue;
        }
        if in_pem {
            if trimmed.starts_with("-----END ") && trimmed.contains("PRIVATE KEY") {
                in_pem = false;
            }
            continue;
        }
        if !in_ppk_priv && trimmed.starts_with("Private-Lines:") {
            in_ppk_priv = true;
            out.push_str(REDACTED_SECRET);
            out.push('\n');
            continue;
        }
        if in_ppk_priv {
            if trimmed.starts_with("Private-MAC:") {
                in_ppk_priv = false;
            }
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    if !text.ends_with('\n') && out.ends_with('\n') {
        out.pop();
    }
    out
}

pub fn redact_diagnostic_text(content: &str, extra_hosts: &[&str]) -> String {
    static BEARER_RE: OnceLock<Option<Regex>> = OnceLock::new();
    static PASS_KV_RE: OnceLock<Option<Regex>> = OnceLock::new();

    let bearer_re = BEARER_RE
        .get_or_init(|| Regex::new(r"(?i)\bBearer\s+[A-Za-z0-9._~+/=-]{6,}\b").ok());
    let pass_kv_re = PASS_KV_RE.get_or_init(|| {
        Regex::new(r"(?i)\b(password|passwd|passphrase|secret|token|api[_-]?key|access[_-]?key|client[_-]?secret|auth[_-]?token)\s*[:=]\s*[^\s,;]+")
            .ok()
    });

    let stripped = strip_pem_and_ppk_blocks(content);
    let ai_redacted = crate::ai_security::redact_text(&stripped);
    let no_bearer = match bearer_re {
        Some(re) => re.replace_all(&ai_redacted, "Bearer [REDACTED]").into_owned(),
        None => ai_redacted,
    };
    let no_kv = match pass_kv_re {
        Some(re) => re.replace_all(&no_bearer, "$1=[REDACTED]").into_owned(),
        None => no_bearer,
    };
    crate::shell_lexer::mask_network_identifiers(&no_kv, extra_hosts)
}

#[allow(dead_code)]
pub fn extract_host_tokens(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for segment in raw.split(',') {
        let mut s = segment.trim();
        if s.is_empty() {
            continue;
        }
        if let Some((_, rest)) = s.split_once("://") {
            s = rest;
        }
        s = s.trim_start_matches(['\\', '/']);
        if let Some((_, after_at)) = s.rsplit_once('@') {
            s = after_at;
        }
        if let Some((before_slash, _)) = s.split_once(['/', '\\', '?', '#']) {
            s = before_slash;
        }
        let host = if let Some(rest) = s.strip_prefix('[') {
            rest.split_once(']').map(|(h, _)| h).unwrap_or(rest)
        } else if s.matches(':').count() == 1 {
            s.split_once(':').map(|(h, _)| h).unwrap_or(s)
        } else {
            s
        };
        let cleaned = host.trim().trim_end_matches('.');
        if cleaned.is_empty()
            || cleaned.eq_ignore_ascii_case("localhost")
            || cleaned.parse::<std::net::IpAddr>().is_ok()
        {
            continue;
        }
        out.push(cleaned.to_owned());
    }
    out
}

#[allow(dead_code)]
pub fn collect_extra_hosts<I, S>(host_sources: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut seen = std::collections::HashSet::new();
    let mut hosts = Vec::new();
    for source in host_sources {
        for host in extract_host_tokens(source.as_ref()) {
            let key = host.to_ascii_lowercase();
            if seen.insert(key) {
                hosts.push(host);
            }
        }
    }
    hosts
}

struct CentralEntry {
    name: Vec<u8>,
    crc32: u32,
    compressed_size: u32,
    uncompressed_size: u32,
    local_offset: u32,
}

pub fn build_redacted_diagnostic_zip(
    entries: &[(&str, &str)],
    extra_hosts: &[&str],
) -> Result<Vec<u8>> {
    let mut zip = Vec::new();
    let mut central = Vec::new();

    for &(raw_name, raw_content) in entries {
        let Some(name) = sanitize_entry_name(raw_name) else {
            continue;
        };
        if is_forbidden_diagnostic_path(&name) {
            continue;
        }
        let redacted = redact_diagnostic_text(raw_content, extra_hosts);
        let plain_bytes = redacted.as_bytes();
        let crc = crc32_ieee(plain_bytes);
        let uncompressed_size =
            u32::try_from(plain_bytes.len()).context("diagnostic entry exceeds zip size limit")?;

        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(plain_bytes)?;
        let compressed = encoder.finish()?;
        let compressed_size =
            u32::try_from(compressed.len()).context("compressed entry exceeds zip size limit")?;

        let name_bytes = name.into_bytes();
        let name_len = u16::try_from(name_bytes.len()).context("entry filename too long")?;
        let local_offset = u32::try_from(zip.len()).context("zip archive exceeds 4 GiB")?;

        zip.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        zip.extend_from_slice(&20u16.to_le_bytes());
        zip.extend_from_slice(&0x0800u16.to_le_bytes());
        zip.extend_from_slice(&8u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&crc.to_le_bytes());
        zip.extend_from_slice(&compressed_size.to_le_bytes());
        zip.extend_from_slice(&uncompressed_size.to_le_bytes());
        zip.extend_from_slice(&name_len.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&name_bytes);
        zip.extend_from_slice(&compressed);

        central.push(CentralEntry {
            name: name_bytes,
            crc32: crc,
            compressed_size,
            uncompressed_size,
            local_offset,
        });
    }

    let cd_offset = u32::try_from(zip.len()).context("central directory offset overflow")?;
    for item in &central {
        let name_len = u16::try_from(item.name.len()).context("entry filename too long")?;
        zip.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        zip.extend_from_slice(&20u16.to_le_bytes());
        zip.extend_from_slice(&20u16.to_le_bytes());
        zip.extend_from_slice(&0x0800u16.to_le_bytes());
        zip.extend_from_slice(&8u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&item.crc32.to_le_bytes());
        zip.extend_from_slice(&item.compressed_size.to_le_bytes());
        zip.extend_from_slice(&item.uncompressed_size.to_le_bytes());
        zip.extend_from_slice(&name_len.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u32.to_le_bytes());
        zip.extend_from_slice(&item.local_offset.to_le_bytes());
        zip.extend_from_slice(&item.name);
    }

    let cd_size = u32::try_from(zip.len())
        .context("zip size overflow")?
        .saturating_sub(cd_offset);
    let count = u16::try_from(central.len()).context("too many zip entries")?;

    zip.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    zip.extend_from_slice(&0u16.to_le_bytes());
    zip.extend_from_slice(&0u16.to_le_bytes());
    zip.extend_from_slice(&count.to_le_bytes());
    zip.extend_from_slice(&count.to_le_bytes());
    zip.extend_from_slice(&cd_size.to_le_bytes());
    zip.extend_from_slice(&cd_offset.to_le_bytes());
    zip.extend_from_slice(&0u16.to_le_bytes());

    Ok(zip)
}

fn read_bounded_optional_log(path: &Path, max_bytes: usize) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.file_type().is_symlink() {
        return None;
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    let file = opts.open(path).ok()?;
    let fd_meta = file.metadata().ok()?;
    if !fd_meta.is_file() {
        return None;
    }
    let mut raw = Vec::new();
    file.take(max_bytes as u64).read_to_end(&mut raw).ok()?;
    let text = String::from_utf8_lossy(&raw).into_owned();
    if text.trim().is_empty() {
        None
    } else {
        Some(text)
    }
}

#[derive(Clone, Debug, Default)]
pub struct DiagnosticBundleInput {
    pub app_info: String,
    pub policy_info: String,
    pub connection_error_log: String,
    pub message_log: Vec<String>,
    pub update_protocol_log: Option<String>,
    pub update_protocol_log_path: Option<PathBuf>,
    pub extra_hosts: Vec<String>,
    pub readme: Option<String>,
}

impl DiagnosticBundleInput {
    #[allow(dead_code)]
    pub fn extend_extra_hosts<I, S>(&mut self, hosts: I)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut combined: Vec<String> = self.extra_hosts.clone();
        combined.extend(hosts.into_iter().map(|s| s.as_ref().to_owned()));
        self.extra_hosts = collect_extra_hosts(combined);
    }

    pub fn build_zip(&self) -> Result<Vec<u8>> {
        let message_log_text = self.message_log.join("\n");
        let update_log_text = self
            .update_protocol_log
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                self.update_protocol_log_path
                    .as_deref()
                    .and_then(|path| read_bounded_optional_log(path, MAX_OPTIONAL_LOG_BYTES))
            });

        let mut entries: Vec<(&str, &str)> = Vec::with_capacity(6);
        entries.push(("README.txt", self.readme.as_deref().unwrap_or(DEFAULT_README)));
        if !self.app_info.trim().is_empty() {
            entries.push(("app-info.txt", self.app_info.as_str()));
        }
        if !self.policy_info.trim().is_empty() {
            entries.push(("policy.txt", self.policy_info.as_str()));
        }
        entries.push(("connection-error-log.txt", self.connection_error_log.as_str()));
        if !message_log_text.trim().is_empty() {
            entries.push(("message-log.txt", message_log_text.as_str()));
        }
        if let Some(ref update_log) = update_log_text {
            entries.push(("update-protocol.log", update_log.as_str()));
        }

        let host_refs: Vec<&str> = self
            .extra_hosts
            .iter()
            .map(String::as_str)
            .filter(|h| !h.trim().is_empty())
            .collect();
        build_redacted_diagnostic_zip(&entries, &host_refs)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn write_zip_exclusive(&self, target: &Path) -> Result<usize> {
        let bytes = self.build_zip()?;
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts
            .open(target)
            .with_context(|| format!("Failed to create diagnostic archive {}", target.display()))?;
        file.write_all(&bytes)?;
        file.flush()?;
        Ok(bytes.len())
    }
}


