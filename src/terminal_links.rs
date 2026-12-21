use crate::enterprise_policy::{Policy, Preset};

const MAX_URI_BYTES: usize = 8192;
const MAX_DIRECT_AUTHORITY_LEN: usize = 100;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConfirmReason {
    SpoofedDomain,
    LongAuthority,
    SuspiciousAuthorityChars,
    PlainTextUrl,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RefusalReason {
    DangerousScheme,
    RemoteFileUri,
    UncFileUri,
    AirgappedPolicy,
    PolicyBlockedProtocol,
    InvalidUri,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LinkAction {
    OpenExternal(String),
    ConfirmExternal {
        uri: String,
        host: String,
        reason: ConfirmReason,
    },
    OpenInQuasar {
        scheme: String,
        uri: String,
    },
    RevealLocalFileConfirm {
        path: String,
    },
    CopyOnlyRefused {
        uri: String,
        reason: RefusalReason,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DetectedLink {
    pub start_col: u16,
    pub end_col: u16,
    pub uri: String,
    pub visible_text: Option<String>,
    pub is_osc8: bool,
    pub link_id: Option<u32>,
}

pub fn decide(
    uri: &str,
    visible_text: Option<&str>,
    is_local_session: bool,
    airgapped: bool,
) -> LinkAction {
    let policy = crate::enterprise_policy::current();
    decide_with_policy(uri, visible_text, is_local_session, airgapped, &policy)
}

pub fn decide_detected(
    link: &DetectedLink,
    is_local_session: bool,
    airgapped: bool,
) -> LinkAction {
    let action = decide(
        &link.uri,
        link.visible_text.as_deref(),
        is_local_session,
        airgapped,
    );
    if !link.is_osc8 {
        if let LinkAction::OpenExternal(uri) = action {
            let host = extract_http_authority(&uri)
                .and_then(extract_host_from_authority)
                .unwrap_or_default();
            return LinkAction::ConfirmExternal {
                uri,
                host,
                reason: ConfirmReason::PlainTextUrl,
            };
        }
    }
    action
}

pub fn decide_with_policy(
    uri: &str,
    visible_text: Option<&str>,
    is_local_session: bool,
    airgapped: bool,
    policy: &Policy,
) -> LinkAction {
    let trimmed = uri.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_URI_BYTES
        || trimmed.chars().any(char::is_control)
    {
        return LinkAction::CopyOnlyRefused {
            uri: trimmed.to_owned(),
            reason: RefusalReason::InvalidUri,
        };
    }

    let Some((raw_scheme, rest)) = trimmed.split_once(':') else {
        return LinkAction::CopyOnlyRefused {
            uri: trimmed.to_owned(),
            reason: RefusalReason::InvalidUri,
        };
    };
    if !is_valid_scheme(raw_scheme) {
        return LinkAction::CopyOnlyRefused {
            uri: trimmed.to_owned(),
            reason: RefusalReason::InvalidUri,
        };
    }
    let scheme = raw_scheme.to_ascii_lowercase();

    if is_refused_scheme(&scheme) {
        return LinkAction::CopyOnlyRefused {
            uri: trimmed.to_owned(),
            reason: RefusalReason::DangerousScheme,
        };
    }

    match scheme.as_str() {
        "file" => decide_file_uri(trimmed, rest, is_local_session),
        "http" | "https" => decide_http_uri(trimmed, rest, visible_text, airgapped, policy),
        "ssh" | "sftp" | "rdp" | "vnc" | "telnet" => {
            decide_quasar_uri(trimmed, &scheme, rest, policy)
        }
        _ => LinkAction::CopyOnlyRefused {
            uri: trimmed.to_owned(),
            reason: RefusalReason::DangerousScheme,
        },
    }
}

fn is_valid_scheme(raw: &str) -> bool {
    let mut bytes = raw.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    if !first.is_ascii_alphabetic() {
        return false;
    }
    bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
}

fn is_refused_scheme(scheme: &str) -> bool {
    matches!(
        scheme,
        "javascript"
            | "vbscript"
            | "data"
            | "blob"
            | "shell"
            | "search-ms"
            | "smb"
            | "cifs"
            | "nfs"
    ) || scheme.starts_with("ms-")
}

fn decide_file_uri(uri: &str, after_colon: &str, is_local_session: bool) -> LinkAction {
    if !is_local_session {
        return LinkAction::CopyOnlyRefused {
            uri: uri.to_owned(),
            reason: RefusalReason::RemoteFileUri,
        };
    }
    let Some(after_slashes) = after_colon.strip_prefix("//") else {
        return LinkAction::CopyOnlyRefused {
            uri: uri.to_owned(),
            reason: RefusalReason::InvalidUri,
        };
    };
    let slash_pos = after_slashes.find('/').unwrap_or(after_slashes.len());
    let authority = &after_slashes[..slash_pos];
    if !authority.is_empty() && !authority.eq_ignore_ascii_case("localhost") {
        return LinkAction::CopyOnlyRefused {
            uri: uri.to_owned(),
            reason: RefusalReason::UncFileUri,
        };
    }
    let raw_path = &after_slashes[slash_pos..];
    if raw_path.is_empty()
        || raw_path.starts_with("//")
        || raw_path.starts_with("/\\")
        || raw_path.contains("\\\\")
    {
        return LinkAction::CopyOnlyRefused {
            uri: uri.to_owned(),
            reason: RefusalReason::UncFileUri,
        };
    }
    let path_without_query = raw_path
        .split(['?', '#'])
        .next()
        .unwrap_or(raw_path);
    let Some(decoded) = percent_decode_utf8(path_without_query) else {
        return LinkAction::CopyOnlyRefused {
            uri: uri.to_owned(),
            reason: RefusalReason::InvalidUri,
        };
    };
    if decoded.starts_with("//") || decoded.starts_with("\\\\") || decoded.starts_with("/\\") {
        return LinkAction::CopyOnlyRefused {
            uri: uri.to_owned(),
            reason: RefusalReason::UncFileUri,
        };
    }
    if decoded.chars().any(char::is_control) {
        return LinkAction::CopyOnlyRefused {
            uri: uri.to_owned(),
            reason: RefusalReason::InvalidUri,
        };
    }
    let bytes = decoded.as_bytes();
    let normalized = if bytes.len() >= 3
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
    {
        decoded[1..].to_owned()
    } else {
        decoded
    };
    LinkAction::RevealLocalFileConfirm { path: normalized }
}

fn decide_http_uri(
    uri: &str,
    after_colon: &str,
    visible_text: Option<&str>,
    airgapped: bool,
    policy: &Policy,
) -> LinkAction {
    if airgapped || policy.preset == Preset::Airgapped {
        return LinkAction::CopyOnlyRefused {
            uri: uri.to_owned(),
            reason: RefusalReason::AirgappedPolicy,
        };
    }
    let Some(after_slashes) = after_colon.strip_prefix("//") else {
        return LinkAction::CopyOnlyRefused {
            uri: uri.to_owned(),
            reason: RefusalReason::InvalidUri,
        };
    };
    let authority_end = after_slashes
        .find(['/', '?', '#'])
        .unwrap_or(after_slashes.len());
    let raw_authority = &after_slashes[..authority_end];
    if raw_authority.is_empty() || raw_authority.chars().any(char::is_whitespace) {
        return LinkAction::CopyOnlyRefused {
            uri: uri.to_owned(),
            reason: RefusalReason::InvalidUri,
        };
    }

    let host = extract_host_from_authority(raw_authority).unwrap_or_default();
    if host.is_empty() {
        return LinkAction::CopyOnlyRefused {
            uri: uri.to_owned(),
            reason: RefusalReason::InvalidUri,
        };
    }

    if raw_authority.contains('@') || raw_authority.contains('%') || raw_authority.contains('\\') {
        return LinkAction::ConfirmExternal {
            uri: uri.to_owned(),
            host,
            reason: ConfirmReason::SuspiciousAuthorityChars,
        };
    }

    if raw_authority.len() > MAX_DIRECT_AUTHORITY_LEN {
        return LinkAction::ConfirmExternal {
            uri: uri.to_owned(),
            host,
            reason: ConfirmReason::LongAuthority,
        };
    }

    if let Some(visible) = visible_text {
        if check_domain_spoofing(visible, &host) {
            return LinkAction::ConfirmExternal {
                uri: uri.to_owned(),
                host,
                reason: ConfirmReason::SpoofedDomain,
            };
        }
    }

    LinkAction::OpenExternal(uri.to_owned())
}

fn decide_quasar_uri(uri: &str, scheme: &str, after_colon: &str, policy: &Policy) -> LinkAction {
    if !policy.allows_uri_scheme(scheme) {
        return LinkAction::CopyOnlyRefused {
            uri: uri.to_owned(),
            reason: RefusalReason::PolicyBlockedProtocol,
        };
    }
    let Some(after_slashes) = after_colon.strip_prefix("//") else {
        return LinkAction::CopyOnlyRefused {
            uri: uri.to_owned(),
            reason: RefusalReason::InvalidUri,
        };
    };
    let authority_end = after_slashes
        .find(['/', '?', '#'])
        .unwrap_or(after_slashes.len());
    let raw_authority = &after_slashes[..authority_end];
    let host_part = raw_authority
        .rsplit_once('@')
        .map_or(raw_authority, |(_, right)| right);
    if host_part.is_empty() || host_part.chars().any(char::is_whitespace) {
        return LinkAction::CopyOnlyRefused {
            uri: uri.to_owned(),
            reason: RefusalReason::InvalidUri,
        };
    }
    LinkAction::OpenInQuasar {
        scheme: scheme.to_owned(),
        uri: uri.to_owned(),
    }
}

fn extract_http_authority(uri: &str) -> Option<&str> {
    let (_, rest) = uri.split_once("://")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    (!authority.is_empty()).then_some(authority)
}

fn extract_host_from_authority(authority: &str) -> Option<String> {
    let after_userinfo = authority
        .rsplit_once('@')
        .map_or(authority, |(_, right)| right);
    let before_backslash = after_userinfo
        .split('\\')
        .next()
        .unwrap_or(after_userinfo);
    if let Some(bracketed) = before_backslash.strip_prefix('[') {
        let (addr, _) = bracketed.split_once(']')?;
        return (!addr.is_empty()).then(|| addr.to_ascii_lowercase());
    }
    let host = before_backslash
        .split(':')
        .next()
        .unwrap_or(before_backslash)
        .trim_end_matches('.');
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

fn check_domain_spoofing(visible: &str, real_host: &str) -> bool {
    let real = real_host.trim_end_matches('.').to_ascii_lowercase();
    for domain in extract_visible_domains(visible) {
        if !hosts_match(&domain, &real) {
            return true;
        }
    }
    false
}

fn hosts_match(visible_domain: &str, real_host: &str) -> bool {
    let vis = visible_domain.trim_end_matches('.').to_ascii_lowercase();
    let real = real_host.trim_end_matches('.').to_ascii_lowercase();
    if vis == real {
        return true;
    }
    let vis_no_www = vis.strip_prefix("www.").unwrap_or(&vis);
    let real_no_www = real.strip_prefix("www.").unwrap_or(&real);
    if vis_no_www == real_no_www {
        return true;
    }
    real.ends_with(&format!(".{vis_no_www}"))
}

fn extract_visible_domains(visible: &str) -> Vec<String> {
    let mut domains = Vec::new();
    for raw_token in visible.split_whitespace() {
        let token = raw_token.trim_matches(|ch: char| {
            matches!(
                ch,
                '[' | ']' | '(' | ')' | '<' | '>' | '"' | '\'' | ',' | ';' | '!' | '?' | '`'
            )
        });
        if token.is_empty() {
            continue;
        }
        let lower = token.to_ascii_lowercase();
        if let Some(after) = lower
            .strip_prefix("http://")
            .or_else(|| lower.strip_prefix("https://"))
        {
            let auth_end = after.find(['/', '?', '#']).unwrap_or(after.len());
            if let Some(host) = extract_host_from_authority(&after[..auth_end]) {
                domains.push(host);
            }
            continue;
        }
        if lower.contains('@') {
            continue;
        }
        let candidate = lower
            .split(['/', '?', '#'])
            .next()
            .unwrap_or(&lower)
            .split(':')
            .next()
            .unwrap_or(&lower)
            .trim_matches('.');
        if is_likely_domain(candidate) {
            domains.push(candidate.to_owned());
        }
    }
    domains
}

fn is_likely_domain(candidate: &str) -> bool {
    if candidate.len() < 4 || candidate.len() > 253 || !candidate.contains('.') {
        return false;
    }
    let labels: Vec<&str> = candidate.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    for &label in &labels {
        if label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return false;
        }
    }
    let tld = *labels.last().unwrap_or(&"");
    if tld.len() < 2 || tld.len() > 24 || !tld.bytes().all(|b| b.is_ascii_alphabetic()) {
        return false;
    }
    if matches!(
        tld,
        "txt"
            | "log"
            | "js"
            | "ts"
            | "json"
            | "yaml"
            | "yml"
            | "toml"
            | "xml"
            | "csv"
            | "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "svg"
            | "pdf"
            | "tar"
            | "gz"
            | "xz"
            | "bz2"
            | "exe"
            | "dll"
            | "deb"
            | "rpm"
            | "ini"
            | "cfg"
            | "conf"
            | "bak"
            | "lock"
    ) {
        return false;
    }
    true
}

fn percent_decode_utf8(input: &str) -> Option<String> {
    let mut out = Vec::with_capacity(input.len());
    let mut bytes = input.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let hi = char::from(bytes.next()?).to_digit(16)?;
            let lo = char::from(bytes.next()?).to_digit(16)?;
            let value = ((hi << 4) | lo) as u8;
            if value == 0 {
                return None;
            }
            out.push(value);
        } else {
            out.push(b);
        }
    }
    String::from_utf8(out).ok()
}

pub fn plain_urls_in_text(line: &str) -> Vec<(usize, usize, String)> {
    let mut results = Vec::new();
    let bytes = line.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() {
        let rest = &line[idx..];
        let rest_bytes = rest.as_bytes();
        let lower_prefix = if rest_bytes.len() >= 8
            && rest_bytes[..8].eq_ignore_ascii_case(b"https://")
        {
            Some(8)
        } else if rest_bytes.len() >= 7 && rest_bytes[..7].eq_ignore_ascii_case(b"http://") {
            Some(7)
        } else {
            None
        };
        let Some(scheme_len) = lower_prefix else {
            idx += rest.chars().next().map_or(1, char::len_utf8);
            continue;
        };
        let mut end = idx + scheme_len;
        while end < bytes.len() {
            let ch = line[end..].chars().next().unwrap_or('\0');
            if ch.is_whitespace()
                || ch.is_control()
                || matches!(ch, '<' | '>' | '"' | '\'' | '`')
            {
                break;
            }
            end += ch.len_utf8();
        }
        let trimmed_end = trim_url_trailing_punctuation(&line[idx..end]);
        let final_end = idx + trimmed_end;
        if trimmed_end > scheme_len {
            let candidate = &line[idx..final_end];
            if extract_http_authority(candidate)
                .and_then(extract_host_from_authority)
                .is_some()
            {
                results.push((idx, final_end, candidate.to_owned()));
            }
        }
        idx = final_end.max(idx + 1);
    }
    results
}

fn trim_url_trailing_punctuation(raw: &str) -> usize {
    let mut end = raw.len();
    loop {
        let slice = &raw[..end];
        let Some(last) = slice.chars().next_back() else {
            break;
        };
        let should_strip = match last {
            '.' | ',' | ';' | ':' | '!' | '?' => true,
            ')' => {
                let opens = slice.chars().filter(|&c| c == '(').count();
                let closes = slice.chars().filter(|&c| c == ')').count();
                closes > opens
            }
            ']' => {
                let opens = slice.chars().filter(|&c| c == '[').count();
                let closes = slice.chars().filter(|&c| c == ']').count();
                closes > opens
            }
            '}' => {
                let opens = slice.chars().filter(|&c| c == '{').count();
                let closes = slice.chars().filter(|&c| c == '}').count();
                closes > opens
            }
            _ => false,
        };
        if should_strip {
            end -= last.len_utf8();
        } else {
            break;
        }
    }
    end
}

pub fn detect_plain_url_in_row(
    screen: &vt100::Screen,
    row: u16,
    col: u16,
    cols: u16,
) -> Option<DetectedLink> {
    let mut line = String::new();
    let mut byte_to_col: Vec<(usize, u16, u16)> = Vec::new();
    let mut c = 0u16;
    while c < cols {
        let Some(cell) = screen.cell(row, c) else {
            break;
        };
        if cell.is_wide_continuation() {
            c += 1;
            continue;
        }
        let width = if cell.is_wide() && c + 1 < cols { 2 } else { 1 };
        let byte_start = line.len();
        if cell.has_contents() {
            line.push_str(cell.contents());
        } else {
            line.push(' ');
        }
        byte_to_col.push((byte_start, c, c + width));
        c += width;
    }

    for (start_byte, end_byte, uri) in plain_urls_in_text(&line) {
        let start_idx = byte_to_col.partition_point(|&(b, _, _)| b < start_byte);
        let end_idx = byte_to_col.partition_point(|&(b, _, _)| b < end_byte);
        let Some(&(_, start_col, _)) = byte_to_col.get(start_idx) else {
            continue;
        };
        let end_col = end_idx
            .checked_sub(1)
            .and_then(|i| byte_to_col.get(i))
            .map_or(start_col, |&(_, _, ec)| ec);
        if col >= start_col && col < end_col {
            return Some(DetectedLink {
                start_col,
                end_col,
                uri: uri.clone(),
                visible_text: Some(uri),
                is_osc8: false,
                link_id: None,
            });
        }
    }
    None
}

pub fn link_at_cell(
    screen: &vt100::Screen,
    row: u16,
    col: u16,
    cols: u16,
) -> Option<DetectedLink> {
    let spans = screen.row_link_spans(row);
    let idx = spans.partition_point(|span| span.end_col <= col);
    if let Some(span) = spans
        .get(idx)
        .filter(|span| span.start_col <= col && col < span.end_col)
    {
        if let Some(uri) = screen.link_uri(span.link_id) {
            let mut visible = String::new();
            for c in span.start_col..span.end_col.min(cols) {
                if let Some(cell) = screen.cell(row, c) {
                    if !cell.is_wide_continuation() {
                        if cell.has_contents() {
                            visible.push_str(cell.contents());
                        } else {
                            visible.push(' ');
                        }
                    }
                }
            }
            return Some(DetectedLink {
                start_col: span.start_col,
                end_col: span.end_col.min(cols),
                uri: uri.to_owned(),
                visible_text: Some(visible.trim().to_owned()),
                is_osc8: true,
                link_id: Some(span.link_id),
            });
        }
    }
    detect_plain_url_in_row(screen, row, col, cols)
}


