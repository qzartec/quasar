use std::collections::HashSet;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::{OnceLock, RwLock};

const FNV1A_64_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV1A_64_PRIME: u64 = 0x0000_0100_0000_01b3;

#[derive(Default)]
struct KnownIdentityRegistry {
    hosts: HashSet<String>,
    users: HashSet<String>,
}

fn known_registry() -> &'static RwLock<KnownIdentityRegistry> {
    static REGISTRY: OnceLock<RwLock<KnownIdentityRegistry>> = OnceLock::new();
    REGISTRY.get_or_init(|| RwLock::new(KnownIdentityRegistry::default()))
}

fn normalize_known_token(raw: &str) -> Option<String> {
    let trimmed = raw
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']');
    if trimmed.len() < 2 || trimmed.len() > 253 {
        return None;
    }
    if trimmed.bytes().any(|b| b.is_ascii_control() || b.is_ascii_whitespace()) {
        return None;
    }
    Some(trimmed.to_ascii_lowercase())
}





pub fn register_known_hosts<'a>(hosts: impl IntoIterator<Item = &'a str>) {
    let Ok(mut reg) = known_registry().write() else {
        return;
    };
    for host in hosts {
        if let Some(norm) = normalize_known_token(host) {
            reg.hosts.insert(norm);
        }
    }
}

pub fn register_known_users<'a>(users: impl IntoIterator<Item = &'a str>) {
    let Ok(mut reg) = known_registry().write() else {
        return;
    };
    for user in users {
        if let Some(norm) = normalize_known_token(user) {
            reg.users.insert(norm);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamerModeConfig {
    pub enabled: bool,
    pub salt: u64,
}

impl Default for StreamerModeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            salt: 0x5155_4153_4152_0001,
        }
    }
}

impl StreamerModeConfig {
    pub fn mask_display(&self, input: &str) -> String {
        if self.enabled {
            mask_for_streamer_mode(input, self.salt)
        } else {
            input.to_string()
        }
    }
}

pub fn fnv1a_64_salted(bytes: &[u8], salt: u64) -> u64 {
    let mut hash = FNV1A_64_OFFSET ^ salt;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(FNV1A_64_PRIME);
    }
    hash
}

fn remap_ipv4(ip: Ipv4Addr, salt: u64) -> String {
    let octets = ip.octets();
    let hash = fnv1a_64_salted(&octets, salt);
    let mut b1 = ((hash >> 16) & 0xff) as u8;
    let b2 = ((hash >> 8) & 0xff) as u8;
    let b3 = ((hash & 0xfd) as u8).saturating_add(1);
    if octets == [10, b1, b2, b3] {
        b1 ^= 0x5a;
    }
    format!("10.{b1}.{b2}.{b3}")
}

fn remap_ipv6(ip: Ipv6Addr, salt: u64) -> String {
    let octets = ip.octets();
    let hash = fnv1a_64_salted(&octets, salt);
    let g1 = ((hash >> 32) & 0xffff) as u16;
    let g2 = ((hash >> 16) & 0xffff) as u16;
    let mut g3 = (hash & 0xffff) as u16;
    if g3 == 0 {
        g3 = 1;
    }
    let candidate = format!("2001:db8:{g1:x}:{g2:x}::{g3:x}");
    if candidate.parse::<Ipv6Addr>().ok() == Some(ip) {
        format!("2001:db8:{g1:x}:{g2:x}::{:x}", g3 ^ 0x00ff)
    } else {
        candidate
    }
}

fn remap_hostname(host: &str, salt: u64) -> String {
    let lower = host.to_ascii_lowercase();
    let hash = fnv1a_64_salted(lower.as_bytes(), salt);
    format!("host-{:08x}.masked.invalid", (hash & 0xffff_ffff) as u32)
}

fn remap_username(user: &str, salt: u64) -> String {
    let hash = fnv1a_64_salted(user.as_bytes(), salt);
    format!("user-{:06x}", (hash & 0x00ff_ffff) as u32)
}

fn mask_home_paths(input: &str, salt: u64) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        if let Some((prefix_len, sep)) = match_home_prefix(&input[i..]) {
            let prefix = &input[i..i + prefix_len];
            let user_start = i + prefix_len;
            let mut user_end = user_start;
            while user_end < bytes.len() {
                let b = bytes[user_end];
                if b == sep as u8
                    || b == b'/'
                    || b == b'\\'
                    || b.is_ascii_whitespace()
                    || matches!(b, b':' | b'"' | b'\'' | b')' | b']' | b'>' | b',' | b';')
                {
                    break;
                }
                user_end += 1;
            }
            if user_end > user_start {
                let user = &input[user_start..user_end];
                out.push_str(prefix);
                out.push_str(&remap_username(user, salt));
                i = user_end;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn match_home_prefix(slice: &str) -> Option<(usize, char)> {
    if slice.starts_with("/home/") {
        return Some((6, '/'));
    }
    if slice.starts_with("/Users/") {
        return Some((7, '/'));
    }
    let bytes = slice.as_bytes();
    if bytes.len() >= 9 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        if bytes[2..9].eq_ignore_ascii_case(b"\\users\\") {
            return Some((9, '\\'));
        }
        if bytes[2..9].eq_ignore_ascii_case(b"/users/") {
            return Some((9, '/'));
        }
    }
    None
}

fn is_file_extension(tld: &str) -> bool {
    matches!(
        tld,
        "rs" | "json"
            | "toml"
            | "yaml"
            | "yml"
            | "txt"
            | "log"
            | "md"
            | "sh"
            | "py"
            | "js"
            | "ts"
            | "css"
            | "html"
            | "xml"
            | "conf"
            | "cfg"
            | "ini"
            | "env"
            | "exe"
            | "dll"
            | "so"
            | "png"
            | "jpg"
            | "jpeg"
            | "svg"
            | "pdf"
            | "zip"
            | "tar"
            | "gz"
            | "xz"
            | "rpm"
            | "deb"
            | "lock"
    )
}

fn looks_like_hostname(token: &str) -> bool {
    if token.len() < 4 || token.len() > 253 || !token.contains('.') {
        return false;
    }
    let labels: Vec<&str> = token.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    let tld = labels[labels.len() - 1].to_ascii_lowercase();
    if tld.len() < 2 || tld.len() > 24 || !tld.bytes().all(|b| b.is_ascii_alphabetic()) {
        return false;
    }
    if labels.len() == 2 && is_file_extension(&tld) {
        return false;
    }
    let mut has_alpha_outside_tld = false;
    for (idx, label) in labels.iter().enumerate() {
        if label.is_empty() || label.len() > 63 {
            return false;
        }
        let bytes = label.as_bytes();
        if !bytes[0].is_ascii_alphanumeric() || !bytes[bytes.len() - 1].is_ascii_alphanumeric() {
            return false;
        }
        if !bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
        {
            return false;
        }
        if idx + 1 < labels.len() && bytes.iter().any(|b| b.is_ascii_alphabetic()) {
            has_alpha_outside_tld = true;
        }
    }
    has_alpha_outside_tld
}

fn looks_like_short_hostname(token: &str) -> bool {
    if token.is_empty() || token.len() > 63 {
        return false;
    }
    let bytes = token.as_bytes();
    if !bytes[0].is_ascii_alphanumeric() || !bytes[bytes.len() - 1].is_ascii_alphanumeric() {
        return false;
    }
    let mut has_alpha = false;
    for &b in bytes {
        if b.is_ascii_alphabetic() {
            has_alpha = true;
        } else if !b.is_ascii_digit() && b != b'-' {
            return false;
        }
    }
    has_alpha
}

fn looks_like_username(token: &str) -> bool {
    if token.is_empty() || token.len() > 128 {
        return false;
    }
    let bytes = token.as_bytes();
    if !bytes[0].is_ascii_alphanumeric() && bytes[0] != b'_' {
        return false;
    }
    bytes.iter().all(|&b| {
        b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'@' | b'+')
    })
}

fn mask_network_tokens(
    input: &str,
    salt: u64,
    extra_hosts: &HashSet<String>,
    extra_users: &HashSet<String>,
) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        if bytes[i] == b'[' {
            if let Some(rel_end) = input[i + 1..].find(']') {
                let inner = &input[i + 1..i + 1 + rel_end];
                let core = inner.split('%').next().unwrap_or(inner);
                if core.contains(':') {
                    if let Ok(v6) = core.parse::<Ipv6Addr>() {
                        out.push('[');
                        out.push_str(&remap_ipv6(v6, salt));
                        out.push(']');
                        i += rel_end + 2;
                        continue;
                    }
                }
            }
        }

        if is_token_byte(bytes[i]) {
            let start = i;
            let mut end = i;
            while end < bytes.len() && is_token_byte(bytes[end]) {
                end += 1;
            }
            let raw = &input[start..end];

            if raw.ends_with('@') && end < bytes.len() && bytes[end] == b'[' {
                let user_part = &raw[..raw.len() - 1];
                if looks_like_username(user_part) {
                    if let Some(rel_end) = input[end + 1..].find(']') {
                        let inner = &input[end + 1..end + 1 + rel_end];
                        let core = inner.split('%').next().unwrap_or(inner);
                        if core.contains(':') {
                            if let Ok(v6) = core.parse::<Ipv6Addr>() {
                                out.push_str(&remap_username(user_part, salt));
                                out.push_str("@[");
                                out.push_str(&remap_ipv6(v6, salt));
                                out.push(']');
                                i = end + rel_end + 2;
                                continue;
                            }
                        }
                    }
                }
            }

            let trimmed_end = raw.trim_end_matches(['.', ':']);
            let suffix = &raw[trimmed_end.len()..];

            if let Some(masked) =
                try_mask_token(trimmed_end, salt, extra_hosts, extra_users)
            {
                out.push_str(&masked);
                out.push_str(suffix);
                i = end;
                continue;
            }

            if let Some((left, right)) = trimmed_end.rsplit_once(':') {
                if !right.is_empty() && right.bytes().all(|b| b.is_ascii_digit()) {
                    if let Some(masked_left) =
                        try_mask_token(left, salt, extra_hosts, extra_users)
                    {
                        out.push_str(&masked_left);
                        out.push(':');
                        out.push_str(right);
                        out.push_str(suffix);
                        i = end;
                        continue;
                    }
                }
            }

            out.push_str(raw);
            i = end;
            continue;
        }

        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn is_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b':' | b'-' | b'_' | b'%' | b'@')
}

fn is_known_host(token: &str, extra_hosts: &HashSet<String>) -> bool {
    let lower = token.to_ascii_lowercase();
    if extra_hosts.contains(&lower) {
        return true;
    }
    known_registry()
        .read()
        .ok()
        .is_some_and(|reg| reg.hosts.contains(&lower))
}

fn is_known_user(token: &str, extra_users: &HashSet<String>) -> bool {
    let lower = token.to_ascii_lowercase();
    if extra_users.contains(&lower) {
        return true;
    }
    known_registry()
        .read()
        .ok()
        .is_some_and(|reg| reg.users.contains(&lower))
}

fn mask_host_only(host: &str, salt: u64, allow_short: bool, extra_hosts: &HashSet<String>) -> Option<String> {
    if host.is_empty() {
        return None;
    }
    if let Ok(v4) = host.parse::<Ipv4Addr>() {
        return Some(remap_ipv4(v4, salt));
    }
    let core = host.split('%').next().unwrap_or(host);
    if core.bytes().filter(|&b| b == b':').count() >= 2 {
        if let Ok(v6) = core.parse::<Ipv6Addr>() {
            return Some(remap_ipv6(v6, salt));
        }
    }
    if looks_like_hostname(host) || is_known_host(host, extra_hosts) {
        return Some(remap_hostname(host, salt));
    }
    if allow_short && looks_like_short_hostname(host) {
        return Some(remap_hostname(host, salt));
    }
    None
}

fn try_mask_token(
    token: &str,
    salt: u64,
    extra_hosts: &HashSet<String>,
    extra_users: &HashSet<String>,
) -> Option<String> {
    if token.is_empty() {
        return None;
    }
    if let Some((user_part, host_part)) = token.rsplit_once('@') {
        if looks_like_username(user_part) && !host_part.is_empty() {
            if let Some(masked_host) = mask_host_only(host_part, salt, true, extra_hosts) {
                return Some(format!(
                    "{}@{}",
                    remap_username(user_part, salt),
                    masked_host
                ));
            }
            if let Some((host_left, port)) = host_part.rsplit_once(':') {
                if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) {
                    if let Some(masked_host) = mask_host_only(host_left, salt, true, extra_hosts) {
                        return Some(format!(
                            "{}@{}:{}",
                            remap_username(user_part, salt),
                            masked_host,
                            port
                        ));
                    }
                }
            }
        }
    }
    if let Some(masked_host) = mask_host_only(token, salt, false, extra_hosts) {
        return Some(masked_host);
    }
    if is_known_user(token, extra_users) {
        return Some(remap_username(token, salt));
    }
    None
}

pub fn mask_for_streamer_mode_with_known(
    input: &str,
    salt: u64,
    known_hosts: &[&str],
    known_users: &[&str],
) -> String {
    let extra_hosts: HashSet<String> = known_hosts
        .iter()
        .filter_map(|h| normalize_known_token(h))
        .collect();
    let extra_users: HashSet<String> = known_users
        .iter()
        .filter_map(|u| normalize_known_token(u))
        .collect();
    let paths_masked = mask_home_paths(input, salt);
    mask_network_tokens(&paths_masked, salt, &extra_hosts, &extra_users)
}

pub fn mask_for_streamer_mode(input: &str, salt: u64) -> String {
    let empty = HashSet::new();
    let paths_masked = mask_home_paths(input, salt);
    mask_network_tokens(&paths_masked, salt, &empty, &empty)
}


