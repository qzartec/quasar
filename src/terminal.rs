use crate::terminal_io::{Connection, Control, Event, Kind};
use crate::terminal_queries::{ScreenEvents, TerminalParser};
use crate::text_codec::{Codec, TextEncoding};
use anyhow::Result;
use portable_pty::CommandBuilder;

const ZMODEM_PENDING_MAX_BYTES: usize = 2 * 1024 * 1024;
pub const DEC2026_MAX_PAUSE: std::time::Duration = std::time::Duration::from_millis(150);
const DEC2026_MAX_BUFFER_BYTES: usize = 2 * 1024 * 1024;
const KITTY_APC_MAX_BYTES: usize = 16 * 1024 * 1024;
const KITTY_APC_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
const PROTOCOL_REPLY_MAX_BYTES: usize = 256 * 1024;
#[allow(dead_code)]
const HIDDEN_COMPACT_IDLE: std::time::Duration = std::time::Duration::from_secs(180);
#[allow(dead_code)]
const HIDDEN_COMPACT_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(5);
const MAX_PENDING_TRIGGER_OUTCOMES: usize = 64;

static NEXT_TERMINAL_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
static SHELL_PROXY_EXPORT_ENABLED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(true);

#[cfg_attr(not(test), allow(dead_code))]
pub fn set_shell_proxy_export_enabled(enabled: bool) {
    SHELL_PROXY_EXPORT_ENABLED.store(enabled, std::sync::atomic::Ordering::Relaxed);
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn sync_shell_proxy_export(enabled: bool) {
    set_shell_proxy_export_enabled(enabled);
}

pub fn shell_proxy_export_enabled() -> bool {
    SHELL_PROXY_EXPORT_ENABLED.load(std::sync::atomic::Ordering::Relaxed)
}

#[cfg(windows)]
static FRESH_WINDOWS_PATH_CACHE: std::sync::OnceLock<std::sync::Mutex<Option<Option<String>>>> =
    std::sync::OnceLock::new();

#[cfg(windows)]
pub fn warm_fresh_windows_path_async() {
    let cell = FRESH_WINDOWS_PATH_CACHE.get_or_init(|| std::sync::Mutex::new(None));
    let needs_spawn = cell
        .lock()
        .map(|guard| guard.is_none())
        .unwrap_or(false);
    if !needs_spawn {
        return;
    }
    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if STARTED
        .compare_exchange(
            false,
            true,
            std::sync::atomic::Ordering::AcqRel,
            std::sync::atomic::Ordering::Acquire,
        )
        .is_ok()
    {
        let _ = std::thread::Builder::new()
            .name("fresh-windows-path".into())
            .spawn(|| {
                let value = fresh_windows_path();
                if let Ok(mut guard) = FRESH_WINDOWS_PATH_CACHE
                    .get_or_init(|| std::sync::Mutex::new(None))
                    .lock()
                {
                    *guard = Some(value);
                }
            });
    }
}

#[cfg(not(windows))]
#[allow(dead_code)]
pub fn warm_fresh_windows_path_async() {}

#[cfg(windows)]
fn cached_fresh_windows_path_nonblocking() -> Option<String> {
    warm_fresh_windows_path_async();
    FRESH_WINDOWS_PATH_CACHE
        .get()
        .and_then(|cache| cache.lock().ok())
        .and_then(|guard| guard.as_ref().and_then(|opt| opt.clone()))
}

fn next_terminal_id() -> u64 {
    NEXT_TERMINAL_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PollOutcome {
    pub drained_any: bool,
    pub budget_exhausted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub struct DrainBudget {
    pub max_bytes: usize,
    pub max_events: usize,
    pub max_ms: u64,
}

#[allow(dead_code)]
impl DrainBudget {
    pub const HARDWARE_GPU: Self = Self {
        max_bytes: 512 * 1024,
        max_events: 128,
        max_ms: 8,
    };

    pub const SOFTWARE_WARP: Self = Self {
        max_bytes: 128 * 1024,
        max_events: 64,
        max_ms: 4,
    };

    pub fn for_renderer(software_renderer: bool) -> Self {
        if software_renderer {
            Self::SOFTWARE_WARP
        } else {
            Self::HARDWARE_GPU
        }
    }
}

pub fn merge_and_deduplicate_path_lists(
    lists: &[&str],
    sep: char,
    case_insensitive: bool,
) -> String {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for list in lists {
        for raw in list.split(sep) {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let normalized_key = normalize_path_dedup_key(trimmed, case_insensitive);
            if seen.insert(normalized_key) {
                out.push(trimmed);
            }
        }
    }
    out.join(&sep.to_string())
}

fn normalize_path_dedup_key(entry: &str, case_insensitive: bool) -> String {
    let mut key = entry.trim();
    while key.len() > 1
        && key.ends_with(['\\', '/'])
        && !(key.len() == 3 && key.as_bytes()[1] == b':')
    {
        key = &key[..key.len() - 1];
    }
    if case_insensitive {
        key.to_ascii_lowercase()
    } else {
        key.to_owned()
    }
}

#[cfg(windows)]
pub fn fresh_windows_path() -> Option<String> {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
        KEY_READ, REG_EXPAND_SZ, REG_SZ,
    };

    #[link(name = "kernel32")]
    extern "system" {
        fn ExpandEnvironmentStringsW(lp_src: *const u16, lp_dst: *mut u16, n_size: u32) -> u32;
    }

    struct RegKeyGuard(HKEY);
    impl Drop for RegKeyGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` is a valid opened HKEY returned by `RegOpenKeyExW`.
                unsafe {
                    RegCloseKey(self.0);
                }
            }
        }
    }

    fn expand_env_w(raw: &str) -> String {
        if !raw.contains('%') {
            return raw.to_owned();
        }
        let src: Vec<u16> = raw.encode_utf16().chain([0]).collect();
        // SAFETY: `src` is NUL-terminated UTF-16; null dst with size 0 queries required length.
        let required = unsafe { ExpandEnvironmentStringsW(src.as_ptr(), std::ptr::null_mut(), 0) };
        if required == 0 || required > 65_536 {
            return raw.to_owned();
        }
        let mut dst = vec![0u16; required as usize];
        // SAFETY: `src` is NUL-terminated UTF-16 and `dst` holds `required` u16 elements.
        let written = unsafe { ExpandEnvironmentStringsW(src.as_ptr(), dst.as_mut_ptr(), required) };
        if written == 0 || written > required {
            return raw.to_owned();
        }
        let len = dst.iter().position(|&c| c == 0).unwrap_or(dst.len());
        String::from_utf16_lossy(&dst[..len])
    }

    fn read_reg_path(root: HKEY, subkey: &str) -> Option<String> {
        let wide_subkey: Vec<u16> = subkey.encode_utf16().chain([0]).collect();
        let wide_name: Vec<u16> = "Path".encode_utf16().chain([0]).collect();
        let mut hkey: HKEY = std::ptr::null_mut();
        // SAFETY: `wide_subkey` is NUL-terminated UTF-16 and `hkey` is a valid out-pointer.
        if unsafe { RegOpenKeyExW(root, wide_subkey.as_ptr(), 0, KEY_READ, &mut hkey) } != 0 {
            return None;
        }
        let _guard = RegKeyGuard(hkey);
        let mut reg_type = 0u32;
        let mut byte_len = 0u32;
        // SAFETY: Querying value byte size with a null data buffer is valid per Win32 API.
        let probe = unsafe {
            RegQueryValueExW(
                hkey,
                wide_name.as_ptr(),
                std::ptr::null(),
                &mut reg_type,
                std::ptr::null_mut(),
                &mut byte_len,
            )
        };
        if probe != 0
            || byte_len == 0
            || byte_len > 256 * 1024
            || (reg_type != REG_SZ && reg_type != REG_EXPAND_SZ)
        {
            return None;
        }
        let mut buf = vec![0u16; (byte_len as usize + 1) / 2];
        let mut actual = (buf.len() * 2) as u32;
        // SAFETY: `buf` is allocated with `actual` bytes for UTF-16 registry string output.
        let read = unsafe {
            RegQueryValueExW(
                hkey,
                wide_name.as_ptr(),
                std::ptr::null(),
                &mut reg_type,
                buf.as_mut_ptr().cast::<u8>(),
                &mut actual,
            )
        };
        if read != 0 {
            return None;
        }
        let units = (actual as usize / 2).min(buf.len());
        let len = buf[..units].iter().position(|&c| c == 0).unwrap_or(units);
        let raw = String::from_utf16_lossy(&buf[..len]);
        Some(if reg_type == REG_EXPAND_SZ {
            expand_env_w(&raw)
        } else {
            raw
        })
    }

    let hklm = read_reg_path(
        HKEY_LOCAL_MACHINE,
        "SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Environment",
    );
    let hkcu = read_reg_path(HKEY_CURRENT_USER, "Environment");
    let current = std::env::var("PATH").ok();
    let mut parts: Vec<&str> = Vec::with_capacity(3);
    if let Some(ref s) = hklm {
        parts.push(s.as_str());
    }
    if let Some(ref s) = hkcu {
        parts.push(s.as_str());
    }
    if let Some(ref s) = current {
        parts.push(s.as_str());
    }
    let merged = merge_and_deduplicate_path_lists(&parts, ';', true);
    (!merged.is_empty()).then_some(merged)
}

#[cfg(not(windows))]
#[allow(dead_code)]
pub fn fresh_windows_path() -> Option<String> {
    std::env::var("PATH").ok()
}

fn scan_osc133_activity(
    text: &str,
    activity: &mut crate::terminal_activity::TabActivityTracker,
    now: std::time::Instant,
) {
    if !text.contains("\x1b]133;") {
        return;
    }
    let mut rest = text;
    while let Some(pos) = rest.find("\x1b]133;") {
        let after = &rest[pos + 6..];
        let end = after
            .find('\x07')
            .into_iter()
            .chain(after.find("\x1b\\"))
            .min()
            .unwrap_or(after.len());
        let payload = &after[..end];
        if payload == "A"
            || payload.starts_with("A;")
            || payload == "B"
            || payload.starts_with("B;")
        {
            activity.on_prompt_ready();
        } else if payload == "C" || payload.starts_with("C;") {
            activity.on_command_started(now);
        } else if let Some(code_str) = payload.strip_prefix("D;") {
            let token = code_str.split(';').next().unwrap_or("").trim();
            if let Ok(code) = token.parse::<u8>() {
                activity.on_command_finished(code);
            }
        } else if payload == "D" {
            activity.on_command_finished(0);
        }
        rest = &after[end..];
    }
}

fn percent_decode_utf8(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = (bytes[i + 1] as char).to_digit(16)?;
            let lo = (bytes[i + 2] as char).to_digit(16)?;
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn parse_local_osc7_uri(
    uri: &str,
    shell_tag: &str,
    wsl_distro: Option<&str>,
) -> Option<std::path::PathBuf> {
    let trimmed = uri.trim();
    if trimmed.len() > 8192 {
        return None;
    }
    let after_scheme = trimmed.strip_prefix("file://")?;
    let slash = after_scheme.find('/')?;
    let raw_path = &after_scheme[slash..];
    let decoded = percent_decode_utf8(raw_path)?;
    if decoded.chars().any(char::is_control) {
        return None;
    }
    if shell_tag == "wsl" {
        if let Some(distro) = wsl_distro {
            if let Some(unc) =
                crate::terminal_directory::translate_wsl_cwd_to_unc(distro, &decoded)
            {
                return Some(std::path::PathBuf::from(unc));
            }
        }
    }
    let bytes = decoded.as_bytes();
    if bytes.len() >= 3
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
    {
        let drive_path = decoded[1..].replace('/', "\\");
        return Some(std::path::PathBuf::from(drive_path));
    }
    if decoded.starts_with('/') {
        return Some(std::path::PathBuf::from(decoded));
    }
    None
}

fn scan_local_osc7_cwd(
    text: &str,
    shell_tag: &str,
    wsl_distro: Option<&str>,
) -> Option<std::path::PathBuf> {
    if !text.contains("\x1b]7;") {
        return None;
    }
    let mut rest = text;
    let mut latest = None;
    while let Some(pos) = rest.find("\x1b]7;") {
        let after = &rest[pos + 4..];
        let end = after
            .find('\x07')
            .into_iter()
            .chain(after.find("\x1b\\"))
            .min()
            .unwrap_or(after.len());
        let uri = &after[..end];
        if let Some(path) = parse_local_osc7_uri(uri, shell_tag, wsl_distro) {
            latest = Some(path);
        }
        rest = &after[end..];
    }
    latest
}

fn find_dec2026_marker(haystack: &str, suffix: char) -> Option<(usize, usize)> {
    let esc_seq = if suffix == 'h' {
        "\x1b[?2026h"
    } else {
        "\x1b[?2026l"
    };
    let c1_seq = if suffix == 'h' {
        "\u{009b}?2026h"
    } else {
        "\u{009b}?2026l"
    };
    let a = haystack.find(esc_seq).map(|pos| (pos, esc_seq.len()));
    let b = haystack.find(c1_seq).map(|pos| (pos, c1_seq.len()));
    match (a, b) {
        (Some(x), Some(y)) => Some(if x.0 <= y.0 { x } else { y }),
        (Some(x), None) => Some(x),
        (None, Some(y)) => Some(y),
        (None, None) => None,
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn prepare_spawn_command(
    id: u64,
    command: &mut CommandBuilder,
) -> (&'static str, Option<String>, Option<String>) {
    let argv: Vec<String> = command
        .get_argv()
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let program = argv.first().cloned().unwrap_or_default();
    let args: Vec<String> = argv.iter().skip(1).cloned().collect();
    let shell_tag = crate::terminal_activity::detect_shell_tag(&program, &args);
    let wsl_distro = if shell_tag == "wsl"
        && args.len() >= 2
        && matches!(args[0].as_str(), "-d" | "--distribution")
    {
        Some(args[1].clone())
    } else {
        None
    };
    let bootstrap = match shell_tag {
        "pwsh"
            if args.is_empty()
                || (args.len() == 1 && args[0].eq_ignore_ascii_case("-NoLogo")) =>
        {
            Some(crate::terminal_directory::local_shell_osc_bootstrap(
                crate::terminal_directory::LocalShellKind::PowerShell,
                None,
            ))
        }
        "cmd" if args.is_empty() => Some(crate::terminal_directory::local_shell_osc_bootstrap(
            crate::terminal_directory::LocalShellKind::Cmd,
            None,
        )),
        "wsl"
            if args.is_empty()
                || (args.len() == 2 && matches!(args[0].as_str(), "-d" | "--distribution")) =>
        {
            Some(crate::terminal_directory::local_shell_osc_bootstrap(
                crate::terminal_directory::LocalShellKind::Wsl,
                None,
            ))
        }
        _ => None,
    };
    if let Some(boot) = bootstrap {
        for arg in boot.args {
            command.arg(arg);
        }
        for (key, value) in boot.env {
            command.env(key, value);
        }
    }
    let mut proxy_warning = None;
    if shell_tag != "ssh" {
        command.env("TERM_PROGRAM", "QUASAR");
        command.env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
        command.env("QUASAR_TAB_ID", id.to_string());
        match crate::network_proxy::shell_proxy_env(shell_proxy_export_enabled()) {
            Ok(proxy_vars) => {
                for (key, value) in proxy_vars {
                    command.env(key, value);
                }
            }
            Err(crate::network_proxy::ProxyEnvBlocked::HasCredentials) => {
                proxy_warning = Some(crate::i18n::text("msg.04b29c7e8a2c4487").to_owned());
            }
            Err(_) => {}
        }
        #[cfg(windows)]
        {
            let has_explicit_path = command
                .iter_extra_env_as_str()
                .any(|(key, _)| key.eq_ignore_ascii_case("path"));
            if !has_explicit_path {
                if let Some(fresh_path) = cached_fresh_windows_path_nonblocking() {
                    if !fresh_path.is_empty() {
                        command.env("PATH", fresh_path);
                    }
                }
            }
        }
    }
    (shell_tag, wsl_distro, proxy_warning)
}

fn strip_cancel_tail(bytes: &[u8]) -> &[u8] {
    let mut pos = 0usize;
    let mut extra_can = 0u8;
    while pos < bytes.len() && extra_can < 5 && bytes[pos] == crate::zmodem::ZDLE {
        pos += 1;
        extra_can += 1;
    }
    let mut skipped_bs = 0u8;
    while pos < bytes.len() && skipped_bs < 10 && bytes[pos] == crate::zmodem::BS {
        pos += 1;
        skipped_bs += 1;
    }
    &bytes[pos..]
}

fn new_parser(rows: u16, cols: u16, history: usize) -> TerminalParser {
    TerminalParser::new_with_callbacks(
        rows.try_into().expect("terminal rows are nonzero"),
        cols.try_into().expect("terminal columns are nonzero"),
        history,
        ScreenEvents::default(),
    )
}

fn is_exit_command(line: &[u8]) -> bool {
    let Ok(line) = std::str::from_utf8(line) else {
        return false;
    };
    let mut words = line.split_whitespace();
    match (words.next(), words.next(), words.next()) {
        (Some("exit" | "logout"), None, None) => true,
        (Some("exit"), Some(code), None) => {
            !code.is_empty() && code.len() <= 4 && code.bytes().all(|byte| byte.is_ascii_digit())
        }
        _ => false,
    }
}

fn is_env_assignment(token: &str) -> bool {
    let Some((name, _)) = token.split_once('=') else {
        return false;
    };
    !name.is_empty()
        && name
            .bytes()
            .enumerate()
            .all(|(i, b)| (i == 0 && (b.is_ascii_alphabetic() || b == b'_')) || (i > 0 && (b.is_ascii_alphanumeric() || b == b'_')))
}

fn segment_is_reboot_command(segment: &[String]) -> bool {
    let mut idx = 0usize;
    while idx < segment.len() {
        let tok = segment[idx].as_str();
        if is_env_assignment(tok) {
            idx += 1;
            continue;
        }
        let base = tok.rsplit('/').next().unwrap_or(tok);
        if base == "env" {
            idx += 1;
            while idx < segment.len()
                && (segment[idx].starts_with('-') || is_env_assignment(&segment[idx]))
            {
                idx += 1;
            }
            continue;
        }
        if base == "sudo" {
            idx += 1;
            while idx < segment.len() {
                let flag = segment[idx].as_str();
                if flag == "--" {
                    idx += 1;
                    break;
                }
                if matches!(flag, "-u" | "-g" | "-h" | "-p" | "-C" | "-T" | "-r" | "-t") {
                    idx = (idx + 2).min(segment.len());
                    continue;
                }
                if flag.starts_with('-') {
                    idx += 1;
                    continue;
                }
                break;
            }
            continue;
        }
        if base == "doas" {
            idx += 1;
            while idx < segment.len() {
                let flag = segment[idx].as_str();
                if flag == "--" {
                    idx += 1;
                    break;
                }
                if matches!(flag, "-u" | "-C") {
                    idx = (idx + 2).min(segment.len());
                    continue;
                }
                if flag.starts_with('-') {
                    idx += 1;
                    continue;
                }
                break;
            }
            continue;
        }
        break;
    }
    let Some(cmd_raw) = segment.get(idx) else {
        return false;
    };
    let cmd = cmd_raw.rsplit('/').next().unwrap_or(cmd_raw);
    let args = &segment[idx + 1..];
    match cmd {
        "reboot" => args.iter().all(|a| {
            matches!(
                a.as_str(),
                "-f" | "--force" | "-n" | "-p" | "-w" | "-d" | "--reboot" | "--no-wall"
            )
        }),
        "systemctl" => {
            let mut non_flag_args = args.iter().filter(|a| !a.starts_with('-'));
            matches!(non_flag_args.next().map(String::as_str), Some("reboot"))
        }
        "shutdown" => args.iter().any(|a| {
            a == "-r"
                || a == "--reboot"
                || (a.starts_with('-') && !a.starts_with("--") && a.bytes().skip(1).any(|b| b == b'r'))
        }),
        "init" | "telinit" => args.first().map(String::as_str) == Some("6") && args.len() == 1,
        _ => false,
    }
}

fn is_reboot_command(line: &[u8]) -> bool {
    let Ok(line) = std::str::from_utf8(line) else {
        return false;
    };
    let lexed = quasar_base::shell_lexer::lex_posix_command(line);
    lexed
        .segments
        .iter()
        .any(|seg| segment_is_reboot_command(seg))
}

fn output_indicates_reboot(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("system will reboot")
        || lower.contains("system is rebooting")
        || lower.contains("going down for reboot")
        || lower.contains("restarting system")
        || lower.contains("rebooting now")
        || (lower.contains("broadcast message") && lower.contains("reboot"))
}

struct HistoryPrompt {
    text: zeroize::Zeroizing<String>,
    row: usize,
    column: u16,
}

struct HistoryEcho {
    prompt: zeroize::Zeroizing<String>,
    expected: Option<zeroize::Zeroizing<String>>,
    snapshot: Option<zeroize::Zeroizing<String>>,
    row: usize,
    column: u16,
    submitted: std::time::Instant,
}

fn logical_line_from(screen: &vt100::Screen, abs_row: usize) -> Option<(String, usize, usize)> {
    let start_row = abs_row.checked_sub(screen.history_position())?;
    let (rows, columns) = screen.size();
    let rows = usize::from(rows.get());
    let columns = columns.get();
    if start_row >= rows {
        return None;
    }
    let mut text = String::new();
    let mut end_row = start_row;
    loop {
        for col in 0..columns {
            if let Some(cell) = screen.cell(end_row as u16, col) {
                if !cell.is_wide_continuation() {
                    if cell.has_contents() {
                        text.push_str(cell.contents());
                    } else {
                        text.push(' ');
                    }
                }
            }
        }
        if !screen.row_wrapped(end_row as u16) || end_row + 1 >= rows {
            break;
        }
        end_row += 1;
    }
    Some((text, start_row, end_row))
}

fn is_history_shell_prompt(text: &str) -> bool {
    if text.chars().any(char::is_control) {
        return false;
    }
    let line = text.trim();
    if line.is_empty() {
        return false;
    }
    if crate::ai_security::is_ready_shell_prompt(text) {
        return true;
    }
    let lower = line.to_ascii_lowercase();
    if (line.ends_with(':') || lower.contains("password") || lower.contains("passphrase") || lower.contains("парол"))
        && !line.ends_with(['$', '#', '%'])
    {
        return false;
    }
    let mut trimmed = line;
    while let Some(rest) = trimmed.strip_prefix('(') {
        let Some((env_name, after)) = rest.split_once(") ") else {
            break;
        };
        if env_name.is_empty()
            || env_name.len() > 48
            || env_name.chars().any(|c| c.is_whitespace() || matches!(c, '|' | ';' | '&' | '`'))
        {
            break;
        }
        trimmed = after.trim_start();
    }
    if matches!(trimmed, "#" | "$" | "%") {
        return true;
    }
    if !trimmed.ends_with(['$', '#', '%'])
        || trimmed.find(['$', '#', '%']) != Some(trimmed.len().saturating_sub(1))
    {
        return false;
    }
    let prefix = &trimmed[..trimmed.len() - 1];
    if prefix.chars().any(|c| matches!(c, '|' | ';' | '&' | '`' | '<' | '>')) {
        return false;
    }
    if let Some((host, path)) = prefix.split_once(':') {
        if !host.is_empty()
            && host.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            && (path.starts_with('/') || path.starts_with('~'))
            && path.len() <= 128
            && !path.chars().any(char::is_whitespace)
        {
            return true;
        }
    }
    let inner = prefix
        .strip_prefix('[')
        .and_then(|v| v.strip_suffix(']'))
        .unwrap_or(prefix);
    let Some((user, tail)) = inner.split_once('@') else {
        return false;
    };
    if user.is_empty() || !user.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) {
        return false;
    }
    let host = tail.split([' ', ':']).next().unwrap_or("");
    !host.is_empty()
        && host.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn extract_echoed_command(line: &str, prompt: &str) -> Option<String> {
    let rest = if let Some(rest) = line.strip_prefix(prompt) {
        rest
    } else {
        let trimmed_prompt = prompt.trim_end();
        if trimmed_prompt.is_empty() || trimmed_prompt.len() == prompt.len() {
            return None;
        }
        let after = line.strip_prefix(trimmed_prompt)?;
        if !after.chars().next().is_some_and(char::is_whitespace) {
            return None;
        }
        after.trim_start()
    };
    let command = rest.trim_end();
    if command.trim().is_empty() || command.len() > 2048 {
        return None;
    }
    Some(command.to_owned())
}

pub struct Terminal {
    pub id: u64,
    pub title: String,
    pub custom_title: Option<String>,
    pub pinned: bool,
    pub cold: bool,
    pub parser: TerminalParser,
    pub log: crate::terminal_log::Log,
    global_logging: crate::terminal_log::SessionLogConfig,
    pub zmodem_ui: crate::zmodem::ZmodemUiState,
    zmodem_receiver: Option<crate::zmodem::ZmodemReceiver>,
    zmodem_sender: Option<crate::zmodem::ZmodemSender>,
    zmodem_pending_bytes: Vec<u8>,
    zmodem_pending_can_run: u8,
    zmodem_binary_clean: bool,
    prompt_highlight: Option<(u16, std::time::Instant)>,
    queries: crate::terminal_queries::Queries,
    search: crate::terminal_search::Search,
    mouse: crate::terminal_mouse::Mouse,
    pub ime: crate::terminal_ime::Composition,
    pub compatibility: crate::terminal_compat::Compatibility,
    local_echo_len: usize,
    pub(crate) font_zoom: Option<f32>,
    revision: u64,
    has_visible_output: bool,
    has_preserved_scrollback: bool,
    preserved_abs_end: Option<usize>,
    unread_output: bool,
    input_revision: u64,
    input_pending: Option<[u8; 32]>,
    answerback: String,
    bell: Option<std::time::Instant>,
    io: Connection,
    codec: Codec,
    ssh_directory: Option<crate::terminal_directory::Directory>,
    ssh_authenticated: bool,
    ssh_ever_authenticated: bool,
    ssh_auth_cancelled: bool,
    paste: Option<PacedPaste>,
    port_profile: Option<crate::ports::Profile>,
    launcher_profile: Option<crate::launchers::Profile>,
    restorable_local: bool,
    reconnect_dismissed: bool,
    startup: Option<crate::macros::Startup>,
    pub status: String,
    status_phrase: Option<&'static str>,
    status_exit: Option<u32>,
    status_pipe: Option<String>,
    pub error: String,
    pub serial_lines: Option<(bool, bool)>,
    pub rts_managed: bool,
    pub ended: bool,
    io_finished: bool,
    exit_line: zeroize::Zeroizing<Vec<u8>>,
    exit_line_exact: bool,
    exit_after_cr: bool,
    history_prompt: Option<HistoryPrompt>,
    history_echo: Option<HistoryEcho>,
    secret_line_active: bool,
    exit_requested: bool,
    reboot_requested: Option<std::time::Instant>,
    pub reboot_reconnecting: bool,
    pub reboot_next_attempt: Option<std::time::Instant>,
    pub reboot_deadline: Option<std::time::Instant>,
    pub reboot_attempts: u32,
    pub awaiting_reboot_restore: bool,
    pub reconnected_attention: bool,
    ssh_shell_ended: bool,
    ssh_connect_log: Vec<String>,
    ssh_connect_failed: bool,
    ssh_connect_method_resolved: Option<crate::ssh_options::ConnectMethod>,
    ssh_openssh_fallback: Option<String>,
    pub(crate) ssh_last_raw_error: Option<String>,
    pub(crate) ssh_active_method: crate::ssh_options::ConnectMethod,
    pub(crate) ssh_fallback_tried_builtin: bool,
    pub(crate) ssh_fallback_tried_openssh: Vec<crate::ssh_options::ConnectMethod>,
    pub(crate) ssh_fallback_origin_profile: Option<crate::session::Session>,
    pub(crate) ssh_fallback_exhausted: bool,
    quiet_close: bool,
    pub selection: Option<crate::terminal_selection::HistorySelection>,
    size: (u16, u16),
    last_pty_size: Option<(u16, u16)>,
    resize_cache: Option<((u16, u16), u64)>,
    search_scroll_request: Option<crate::terminal_search::Selection>,
    highlight_config: crate::terminal_highlight::HighlightConfig,
    pub(crate) highlighter: crate::terminal_highlight::CompiledHighlighter,
    pub completion: crate::terminal_completion::CompletionEngine,
    completion_input: String,
    completion_explorer_cache: crate::terminal_completion::ExplorerDirCache,
    completion_wsl_distros: Vec<String>,
    completion_last_revision: u64,
    completion_pending_refresh: bool,
    local_cwd: Option<std::path::PathBuf>,
    wsl_distro: Option<String>,
    shell_proxy_warning: Option<String>,
    shell_tag: &'static str,
    is_prod_env: bool,
    inline_graphics_user_enabled: bool,
    minimalist_mode: bool,
    pub copy_mode: Option<crate::terminal_copy_mode::CopyModeState>,
    pub activity: crate::terminal_activity::TabActivityTracker,
    last_notified_activity: crate::terminal_activity::TabActivity,
    pub inline_images: crate::terminal_inline_images::InlineImageStore,
    kitty_scanner: crate::terminal_inline_images::KittyApcScanner,
    kitty_apc_active: bool,
    kitty_apc_saw_esc: bool,
    kitty_apc_bytes: usize,
    kitty_apc_started_at: Option<std::time::Instant>,
    pending_protocol_replies: std::collections::VecDeque<Vec<u8>>,
    pending_protocol_reply_bytes: usize,
    pub block_fold: crate::terminal_block_fold::CommandBlockFoldState,
    cached_command_blocks: Vec<crate::terminal_block_fold::CommandBlockSpan>,
    cached_command_blocks_revision: u64,
    cached_command_blocks_fold_gen: u64,
    block_fold_generation: u64,
    pub(crate) bidi_cache: Option<(u64, usize, u16, u16, Option<crate::terminal_bidi::Layout>)>,
    pub asciicast: Option<crate::asciicast::AsciicastRecorder>,
    asciicast_started_at: Option<std::time::Instant>,
    pub triggers: crate::output_triggers::OutputTriggerEngine,
    pending_trigger_outcomes: Vec<crate::output_triggers::TriggerOutcome>,
    pub reconnect_breaker: crate::ssh_reconnect::ReconnectBreaker,
    pub desired_port_forwards: Vec<crate::ssh_port_forward::PortForwardRule>,
    winrm_target: Option<crate::winrm::Target>,
    dec2026_started_at: Option<std::time::Instant>,
    dec2026_buffering: bool,
    dec2026_buffer: String,
    dec2026_log_text: bool,
    last_activity_at: std::time::Instant,
    #[allow(dead_code)]
    last_compaction_at: Option<std::time::Instant>,
    created_at: std::time::Instant,
}

struct PacedPaste {
    bytes: zeroize::Zeroizing<Vec<u8>>,
    offset: usize,
    interval: std::time::Duration,
    ready_at: std::time::Instant,
    bracketed: bool,
    interrupting: bool,
}

#[derive(Clone)]
pub(crate) enum Reconnect {
    Local(TextEncoding),
    Ssh(crate::session::Session),
    Port(crate::ports::Profile),
    Launcher(crate::launchers::Profile),
    WinRm(crate::winrm::Target),
}

impl Reconnect {
    pub(crate) fn ended_label(&self) -> &'static str {
        match self {
            Self::Local(_) => crate::i18n::text("msg.1802404c7e0209e3"),
            Self::Ssh(_) | Self::WinRm(_) => crate::i18n::text("msg.f526b80f507fe7c2"),
            Self::Port(profile) => profile.ended_label(),
            Self::Launcher(profile) => profile.ended_label(),
        }
    }
    pub(crate) fn action_label(&self) -> &'static str {
        match self {
            Self::Local(_) | Self::Launcher(_) => crate::i18n::text("msg.e402fc0643e2c005"),
            _ => crate::i18n::text("msg.67c06a6c012f69b0"),
        }
    }
}

#[cfg_attr(not(test), allow(dead_code))]
impl Terminal {
    

    pub fn spawn(title: String, mut command: CommandBuilder) -> Result<Self> {
        let id = next_terminal_id();
        let initial_cwd = command.get_cwd().map(std::path::PathBuf::from);
        let (shell_tag, wsl_distro, proxy_warning) = prepare_spawn_command(id, &mut command);
        let mut terminal = Self::from_io_with_id(id, title, Connection::pty(command)?, None);
        terminal.shell_tag = shell_tag;
        terminal.wsl_distro = wsl_distro;
        terminal.local_cwd = initial_cwd;
        terminal.shell_proxy_warning = proxy_warning;
        Ok(terminal)
    }

    pub fn from_io(title: String, io: Connection, serial_lines: Option<(bool, bool)>) -> Self {
        Self::from_io_with_id(next_terminal_id(), title, io, serial_lines)
    }

    fn from_io_with_id(
        id: u64,
        title: String,
        io: Connection,
        serial_lines: Option<(bool, bool)>,
    ) -> Self {
        let now = std::time::Instant::now();
        let zmodem_binary_clean = io.is_binary_clean();
        Self {
            id,
            title,
            custom_title: None,
            pinned: false,
            cold: false,
            parser: new_parser(30, 100, 10000),
            log: crate::terminal_log::Log::default(),
            global_logging: crate::terminal_log::SessionLogConfig::default(),
            zmodem_ui: crate::zmodem::ZmodemUiState::default(),
            zmodem_receiver: None,
            zmodem_sender: None,
            zmodem_pending_bytes: Vec::new(),
            zmodem_pending_can_run: 0,
            zmodem_binary_clean,
            prompt_highlight: None,
            queries: crate::terminal_queries::Queries::default(),
            search: crate::terminal_search::Search::default(),
            mouse: crate::terminal_mouse::Mouse::default(),
            revision: 0,
            has_visible_output: false,
            has_preserved_scrollback: false,
            preserved_abs_end: None,
            unread_output: false,
            input_revision: 0,
            input_pending: None,
            ime: crate::terminal_ime::Composition::default(),
            compatibility: crate::terminal_compat::Compatibility::default(),
            local_echo_len: 0,
            answerback: String::new(),
            bell: None,
            io,
            codec: Codec::new(TextEncoding::Utf8),
            ssh_directory: None,
            ssh_authenticated: false,
            ssh_ever_authenticated: false,
            ssh_auth_cancelled: false,
            paste: None,
            port_profile: None,
            launcher_profile: None,
            restorable_local: false,
            reconnect_dismissed: false,
            startup: None,
            status: crate::i18n::text("msg.7f0154fe5d66da77").into(),
            status_phrase: Some("msg.7f0154fe5d66da77"),
            status_exit: None,
            status_pipe: None,
            error: String::new(),
            serial_lines,
            rts_managed: false,
            ended: false,
            io_finished: false,
            exit_line: zeroize::Zeroizing::new(Vec::new()),
            exit_line_exact: true,
            exit_after_cr: false,
            exit_requested: false,
            font_zoom: None,
            reboot_requested: None,
            reboot_reconnecting: false,
            reboot_next_attempt: None,
            reboot_deadline: None,
            reboot_attempts: 0,
            awaiting_reboot_restore: false,
            reconnected_attention: false,
            ssh_shell_ended: false,
            ssh_connect_log: Vec::new(),
            ssh_connect_failed: false,
            ssh_connect_method_resolved: None,
            ssh_openssh_fallback: None,
            ssh_last_raw_error: None,
            ssh_active_method: crate::ssh_options::ConnectMethod::Auto,
            ssh_fallback_tried_builtin: false,
            ssh_fallback_tried_openssh: Vec::new(),
            ssh_fallback_origin_profile: None,
            ssh_fallback_exhausted: false,
            history_prompt: None,
            history_echo: None,
            secret_line_active: false,
            quiet_close: false,
            selection: None,
            size: (30, 100),
            last_pty_size: None,
            resize_cache: None,
            search_scroll_request: None,
            highlight_config: crate::terminal_highlight::HighlightConfig::default(),
            highlighter: crate::terminal_highlight::CompiledHighlighter::default(),
            completion: crate::terminal_completion::CompletionEngine::default(),
            completion_input: String::new(),
            completion_explorer_cache: crate::terminal_completion::ExplorerDirCache::default(),
            completion_wsl_distros: Vec::new(),
            completion_last_revision: 0,
            completion_pending_refresh: false,
            local_cwd: None,
            wsl_distro: None,
            shell_proxy_warning: None,
            shell_tag: "shell",
            is_prod_env: false,
            inline_graphics_user_enabled: true,
            minimalist_mode: false,
            copy_mode: None,
            activity: crate::terminal_activity::TabActivityTracker::new(),
            last_notified_activity: crate::terminal_activity::TabActivity::Idle,
            inline_images: crate::terminal_inline_images::InlineImageStore::new(),
            kitty_scanner: crate::terminal_inline_images::KittyApcScanner::new(),
            kitty_apc_active: false,
            kitty_apc_saw_esc: false,
            kitty_apc_bytes: 0,
            kitty_apc_started_at: None,
            pending_protocol_replies: std::collections::VecDeque::new(),
            pending_protocol_reply_bytes: 0,
            block_fold: crate::terminal_block_fold::CommandBlockFoldState::new(),
            cached_command_blocks: Vec::new(),
            cached_command_blocks_revision: u64::MAX,
            cached_command_blocks_fold_gen: u64::MAX,
            block_fold_generation: 0,
            bidi_cache: None,
            asciicast: None,
            asciicast_started_at: None,
            triggers: crate::output_triggers::OutputTriggerEngine::new(),
            pending_trigger_outcomes: Vec::new(),
            reconnect_breaker: crate::ssh_reconnect::ReconnectBreaker::new(),
            desired_port_forwards: Vec::new(),
            winrm_target: None,
            dec2026_started_at: None,
            dec2026_buffering: false,
            dec2026_buffer: String::new(),
            dec2026_log_text: true,
            last_activity_at: now,
            last_compaction_at: None,
            created_at: now,
        }
    }

    pub fn ended_ssh(title: String, profile: crate::session::Session, error: String) -> Self {
        let (io, _input, _controls, _output) = Connection::channels(Kind::Pty);
        let mut tab = Self::from_io(title, io, None);
        tab.track_ssh_directory(profile);
        tab.ended = true;
        tab.io_finished = true;
        tab.ssh_connect_failed = !error.is_empty();
        tab.error = error;
        tab.status = crate::i18n::text("msg.f2fde0e2e526d4a3").into();
        tab.status_phrase = Some("msg.f2fde0e2e526d4a3");
        tab
    }

    pub fn track_ssh_directory(&mut self, profile: crate::session::Session) {
        self.shell_tag = "ssh";
        self.startup = profile.startup_macro;
        self.is_prod_env = crate::env_labels::is_prod_environment(&profile.environment, None);
        self.compatibility.line_mode = profile.options.line_input;
        self.compatibility.echo = profile.options.local_echo;
        self.compatibility.newlines.cr_before_lf = profile.options.cr_before_lf;
        self.compatibility.newlines.lf_after_cr = profile.options.lf_after_cr;
        self.compatibility.block_alternate = profile.options.block_alternate;
        self.compatibility.allow_history_clear = profile.options.allow_history_clear;
        self.inline_images.set_user_enabled(
            self.inline_graphics_user_enabled,
            self.is_prod_env,
            self.minimalist_mode,
        );
        if self.ssh_connect_log.is_empty() {
            self.ssh_connect_log.push(format!(
                "Connecting to {}@{}...",
                profile.user,
                crate::terminal_directory::format_host_port(&profile.host, profile.port)
            ));
        }
        self.ssh_directory = Some(crate::terminal_directory::Directory::new(profile));
        self.apply_ssh_profile_highlight_override();
    }

    pub fn apply_ssh_profile_highlight_override(&mut self) {
        let Some(options) = self.ssh_options() else {
            return;
        };
        match options.highlight {
            crate::ssh_options::Highlight::Inherit => {}
            crate::ssh_options::Highlight::Plain => self.set_highlight_enabled(false),
            crate::ssh_options::Highlight::Standard | crate::ssh_options::Highlight::Custom => {
                self.set_highlight_enabled(true);
            }
        }
    }

    pub fn apply_ssh_profile_settings(
        &mut self,
        profile: &crate::session::Session,
        global_highlight_enabled: bool,
    ) {
        self.compatibility.line_mode = profile.options.line_input;
        self.compatibility.echo = profile.options.local_echo;
        self.compatibility.newlines.cr_before_lf = profile.options.cr_before_lf;
        self.compatibility.newlines.lf_after_cr = profile.options.lf_after_cr;
        self.compatibility.block_alternate = profile.options.block_alternate;
        self.compatibility.allow_history_clear = profile.options.allow_history_clear;
        if !self.requires_utf8() {
            let _ = self.set_encoding(profile.encoding);
        }
        let hl_enabled = match profile.options.highlight {
            crate::ssh_options::Highlight::Inherit => global_highlight_enabled,
            crate::ssh_options::Highlight::Plain => false,
            crate::ssh_options::Highlight::Standard | crate::ssh_options::Highlight::Custom => true,
        };
        self.set_highlight_enabled(hl_enabled);
        if let Some(directory) = &mut self.ssh_directory {
            directory.profile.encoding = profile.encoding;
            directory.profile.options.line_input = profile.options.line_input;
            directory.profile.options.local_echo = profile.options.local_echo;
            directory.profile.options.cr_before_lf = profile.options.cr_before_lf;
            directory.profile.options.lf_after_cr = profile.options.lf_after_cr;
            directory.profile.options.block_alternate = profile.options.block_alternate;
            directory.profile.options.allow_history_clear = profile.options.allow_history_clear;
            directory.profile.options.highlight = profile.options.highlight;
            directory.profile.options.keywords = profile.options.keywords.clone();
        }
        if let Some(origin) = &mut self.ssh_fallback_origin_profile {
            origin.encoding = profile.encoding;
            origin.options.line_input = profile.options.line_input;
            origin.options.local_echo = profile.options.local_echo;
            origin.options.cr_before_lf = profile.options.cr_before_lf;
            origin.options.lf_after_cr = profile.options.lf_after_cr;
            origin.options.block_alternate = profile.options.block_alternate;
            origin.options.allow_history_clear = profile.options.allow_history_clear;
            origin.options.highlight = profile.options.highlight;
            origin.options.keywords = profile.options.keywords.clone();
        }
    }

    pub fn sync_settings_to_ssh_profile(
        &mut self,
        highlight_changed: bool,
    ) -> Option<crate::session::Session> {
        let encoding = self.encoding();
        let line_input = self.compatibility.line_mode;
        let local_echo = self.compatibility.echo;
        let cr_before_lf = self.compatibility.newlines.cr_before_lf;
        let lf_after_cr = self.compatibility.newlines.lf_after_cr;
        let block_alternate = self.compatibility.block_alternate;
        let allow_history_clear = self.compatibility.allow_history_clear;
        let highlight_enabled = self.highlight_enabled();
        let apply = |profile: &mut crate::session::Session| {
            profile.encoding = encoding;
            profile.options.line_input = line_input;
            profile.options.local_echo = local_echo;
            profile.options.cr_before_lf = cr_before_lf;
            profile.options.lf_after_cr = lf_after_cr;
            profile.options.block_alternate = block_alternate;
            profile.options.allow_history_clear = allow_history_clear;
            if highlight_changed {
                if !highlight_enabled {
                    profile.options.highlight = crate::ssh_options::Highlight::Plain;
                } else if profile.options.highlight == crate::ssh_options::Highlight::Plain {
                    profile.options.highlight = crate::ssh_options::Highlight::Standard;
                }
            }
        };
        if let Some(origin) = &mut self.ssh_fallback_origin_profile {
            apply(origin);
        }
        let directory = self.ssh_directory.as_mut()?;
        apply(&mut directory.profile);
        Some(directory.profile.clone())
    }

    pub fn set_ssh_session_nonce(&mut self, nonce: String) {
        if let Some(directory) = &mut self.ssh_directory {
            directory.set_session_nonce(nonce);
        }
    }

    pub fn record_host_metrics(&mut self, metrics: crate::terminal_io::HostMetrics) {
        if let Some(directory) = &mut self.ssh_directory {
            directory.record_host_metrics(metrics);
        }
    }

    pub fn ssh_options(&self) -> Option<&crate::ssh_options::Options> {
        self.ssh_directory
            .as_ref()
            .map(|directory| &directory.profile.options)
    }

    pub fn has_ssh_explorer(&self) -> bool {
        self.ssh_options()
            .is_some_and(crate::ssh_options::Options::sftp_browser_enabled)
    }

    pub fn ssh_authenticated(&self) -> bool {
        self.ssh_authenticated && !self.ended
    }

    pub fn ssh_ever_authenticated(&self) -> bool {
        self.ssh_ever_authenticated
    }

    pub fn preserve_ssh_ever_authenticated(&mut self) {
        self.ssh_ever_authenticated = true;
    }

    pub fn mark_ssh_auth_cancelled(&mut self) {
        self.ssh_auth_cancelled = true;
    }

    pub fn ssh_auth_cancelled(&self) -> bool {
        self.ssh_auth_cancelled
    }

    pub fn set_highlight_config(&mut self, config: crate::terminal_highlight::HighlightConfig) {
        self.highlighter.sync_config(&config);
        self.highlight_config = config;
    }

    pub fn highlight_enabled(&self) -> bool {
        self.highlight_config.enabled
    }

    pub fn set_highlight_enabled(&mut self, enabled: bool) {
        if self.highlight_config.enabled != enabled {
            self.highlight_config.enabled = enabled;
            self.highlighter.sync_config(&self.highlight_config);
        }
    }

    

    pub fn shrink_idle_buffers(&mut self) {
        self.ssh_connect_log.shrink_to_fit();
        self.exit_line.shrink_to_fit();
        self.answerback.shrink_to_fit();
        if !self.zmodem_is_awaiting_start() {
            self.zmodem_pending_bytes.clear();
            self.zmodem_pending_bytes.shrink_to_fit();
        }
        self.highlighter.clear_cache();
    }

    



    pub fn has_visible_output(&self) -> bool {
        self.has_visible_output
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn has_preserved_scrollback(&self) -> bool {
        self.has_preserved_scrollback
    }

    fn screen_has_visible_char(&self) -> bool {
        let screen = self.parser.screen();
        let min_abs = if screen.alternate_screen() {
            0
        } else {
            self.preserved_abs_end.unwrap_or(0)
        };
        if min_abs == 0 && screen.scrollback_len() > 0 {
            return true;
        }
        let view_start_abs = screen.history_position().saturating_sub(screen.scrollback());
        let (rows, cols) = screen.size();
        for y in 0..rows.get() {
            if view_start_abs.saturating_add(usize::from(y)) < min_abs {
                continue;
            }
            for x in 0..cols.get() {
                if let Some(cell) = screen.cell(y, x) {
                    if !cell.is_wide_continuation()
                        && cell.has_contents()
                        && cell.contents().chars().any(|c| !c.is_whitespace())
                    {
                        return true;
                    }
                }
            }
        }
        false
    }

    pub fn ssh_startup_ready(&self) -> bool {
        self.ssh_authenticated()
            && self.paste.is_none()
            && (self.ssh_directory().is_some() || self.ai_empty_prompt())
    }

    pub(crate) fn track_port_profile(&mut self, profile: crate::ports::Profile) {
        self.is_prod_env = crate::env_labels::is_prod_environment(&profile.environment, None);
        self.inline_images.set_user_enabled(
            self.inline_graphics_user_enabled,
            self.is_prod_env,
            self.minimalist_mode,
        );
        self.port_profile = Some(profile);
    }
    #[allow(dead_code)]
    pub(crate) fn track_launcher_profile(&mut self, profile: crate::launchers::Profile) {
        self.launcher_profile = Some(profile);
    }

    pub fn startup_macro(&self) -> Option<crate::macros::Startup> {
        if self.ended {
            None
        } else {
            self.startup
        }
    }

    pub fn take_startup_macro(&mut self) -> Option<crate::macros::Startup> {
        self.startup.take()
    }

    pub fn mark_restorable_local(&mut self) {
        self.restorable_local = true;
    }

    pub fn configure_history(&mut self, lines: usize) {
        if self
            .parser
            .screen_mut()
            .set_scrollback_capacity(lines.min(50_000))
        {
            self.resize_cache = None;
            self.search_scroll_request = None;
            self.selection = None;
            self.revision = self.revision.wrapping_add(1);
            if self.input_pending.is_some() {
                self.input_pending = Some(self.ai_screen_fingerprint());
            }
        }
    }

    pub fn clear_history(&mut self) {
        self.parser.screen_mut().clear_scrollback();
        if !self.has_visible_output && self.preserved_abs_end.is_some() {
            let screen = self.parser.screen();
            self.preserved_abs_end =
                Some(screen.history_position().saturating_add(usize::from(screen.cursor_position().0)));
        }
        self.selection = None;
        self.search_scroll_request = None;
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn set_answerback(&mut self, answerback: &str) {
        if self.answerback != answerback {
            self.answerback.clear();
            self.answerback.push_str(answerback);
        }
    }

    pub fn bell_age(&self) -> Option<std::time::Duration> {
        self.bell
            .map(|when| when.elapsed())
            .filter(|age| *age < std::time::Duration::from_secs(1))
    }

    pub fn take_audible_bell(&mut self) -> bool {
        std::mem::take(&mut self.parser.callbacks_mut().audible)
    }

    pub fn shell_directory(&self) -> Option<&crate::terminal_directory::Directory> {
        self.ssh_directory.as_ref()
    }

    pub fn set_command_history_depth(&mut self, depth: usize) {
        if let Some(directory) = &mut self.ssh_directory {
            directory.set_history_limit(depth);
        }
    }

    

    pub fn prompt_revision(&self) -> u64 {
        self.shell_directory()
            .map_or(0, |shell| shell.prompt_revision())
    }

    pub fn unread_output(&self) -> bool {
        self.unread_output
    }

    pub fn mark_output_read(&mut self) {
        self.unread_output = false;
    }

    pub fn tab_title(&self) -> std::borrow::Cow<'_, str> {
        let Some(directory) = &self.ssh_directory else {
            return self.title.as_str().into();
        };
        let preferred = directory.profile.fixed_title.trim();
        let title = if preferred.is_empty() {
            self.parser.callbacks().title.trim()
        } else {
            preferred
        };
        if title.is_empty() {
            return self.title.as_str().into();
        }
        let title: String = title
            .chars()
            .filter(|ch| !ch.is_control())
            .take(96)
            .collect();
        if title.is_empty() {
            self.title.as_str().into()
        } else {
            title.into()
        }
    }

    pub(crate) fn reconnect_profile(&self) -> Option<Reconnect> {
        if !self.ended {
            return None;
        }
        if let Some(directory) = &self.ssh_directory {
            if !directory.profile.offer_reconnect {
                return None;
            }
            let mut profile = directory.profile.clone();
            profile.encoding = self.encoding();
            Some(Reconnect::Ssh(profile))
        } else if let Some(profile) = &self.port_profile {
            profile
                .reconnect_copy(self.encoding(), self.serial_lines)
                .map(Reconnect::Port)
        } else if let Some(profile) = &self.launcher_profile {
            profile
                .reconnect_copy(self.encoding())
                .map(Reconnect::Launcher)
        } else if let Some(target) = &self.winrm_target {
            Some(Reconnect::WinRm(target.clone()))
        } else {
            self.restorable_local
                .then(|| Reconnect::Local(self.encoding()))
        }
    }

    pub(crate) fn set_winrm_target(&mut self, target: crate::winrm::Target) {
        self.winrm_target = Some(target);
    }

    pub fn recent_scrollback_lines(&self, max_lines: usize) -> Vec<String> {
        if max_lines == 0 {
            return Vec::new();
        }
        let screen = self.parser.screen();
        let (rows, cols) = screen.size();
        let mut lines = Vec::new();
        for row in 0..rows.get() {
            let mut line = String::new();
            for col in 0..cols.get() {
                if let Some(cell) = screen.cell(row, col) {
                    if !cell.is_wide_continuation() {
                        line.push_str(cell.contents());
                    }
                }
            }
            let trimmed = line.trim_end();
            if !trimmed.is_empty() {
                lines.push(trimmed.to_owned());
            }
        }
        if lines.len() > max_lines {
            lines.drain(..lines.len() - max_lines);
        }
        lines
    }

    pub(crate) fn banner_reconnect_profile(&self) -> Option<Reconnect> {
        if self.reconnect_dismissed {
            return None;
        }
        self.reconnect_profile()
    }

    pub fn dismiss_reconnect(&mut self) {
        self.reconnect_dismissed = true;
    }

    pub fn workspace_tab(&self) -> Option<crate::workspace_tabs::Tab> {
        use crate::workspace_tabs::Tab;
        if let Some(directory) = &self.ssh_directory {
            let mut profile = directory.profile.clone();
            profile.encoding = self.encoding();
            Some(Tab::Ssh(profile))
        } else if let Some(profile) = &self.port_profile {
            Some(Tab::Port(
                profile.workspace_copy(self.encoding(), self.serial_lines),
            ))
        } else if let Some(profile) = &self.launcher_profile {
            Some(Tab::Launcher(profile.workspace_copy(self.encoding())))
        } else if self.restorable_local {
            Some(Tab::Local(self.encoding()))
        } else {
            None
        }
    }

    pub fn ssh_directory(&self) -> Option<(u64, &crate::session::Session, &str)> {
        if self.ended {
            return None;
        }
        let directory = self.ssh_directory.as_ref()?;
        Some((self.id, &directory.profile, directory.path()?))
    }

    pub(crate) fn ssh_profile_for_navigation(&self) -> Option<&crate::session::Session> {
        self.ssh_directory
            .as_ref()
            .map(|directory| &directory.profile)
    }

    pub(crate) fn ssh_host(&self) -> Option<&str> {
        self.ssh_directory
            .as_ref()
            .map(|directory| directory.profile.host.as_str())
    }

    fn track_exit_input(&mut self, bytes: &[u8]) {
        if self.ssh_directory.is_none() || self.ended {
            return;
        }
        let bytes = if let Some(text) = bytes
            .strip_prefix(b"\x1b[200~")
            .and_then(|text| text.strip_suffix(b"\x1b[201~"))
        {
            if text.contains(&b'\r') || text.contains(&b'\n') {
                self.clear_exit_line();
                self.exit_line_exact = false;
                return;
            }
            text
        } else {
            bytes
        };
        let mut history_allowed = self.ssh_authenticated() && self.history_echo.is_none();
        for &byte in bytes {
            let after_cr = self.exit_after_cr;
            self.exit_after_cr = byte == b'\r';
            if !matches!(byte, b'\r' | b'\n' | 0x03)
                && self.history_prompt.is_none()
                && history_allowed
                && !self.secret_line_active
            {
                self.history_prompt = self.ready_history_prompt();
            }
            match byte {
                b'\n' if after_cr => {}
                b'\r' | b'\n' => {
                    let line = self.exit_line.as_slice();
                    if !line.is_empty() || !self.exit_line_exact {
                        self.exit_requested = self.exit_line_exact && is_exit_command(line);
                        if self.exit_requested {
                            self.reboot_requested = None;
                        }
                    }
                    if self.exit_line_exact && is_reboot_command(line) {
                        self.reboot_requested = Some(std::time::Instant::now());
                    }
                    if let Some(prompt) = self.history_prompt.take() {
                        let expected = if self.exit_line_exact && !line.is_empty() {
                            std::str::from_utf8(line).ok().map(|command| {
                                let mut full = prompt.text.clone();
                                full.push_str(command);
                                full
                            })
                        } else {
                            None
                        };
                        let snapshot = logical_line_from(self.parser.screen(), prompt.row).and_then(
                            |(visible, start_row, end_row)| {
                                let (cursor_row, cursor_col) = self.parser.screen().cursor_position();
                                let moved = usize::from(cursor_row) != start_row
                                    || end_row > start_row
                                    || cursor_col > prompt.column;
                                moved
                                    .then(|| extract_echoed_command(&visible, &prompt.text))
                                    .flatten()
                                    .map(zeroize::Zeroizing::new)
                            },
                        );
                        if expected.is_some() || snapshot.is_some() || !self.exit_line_exact {
                            self.history_echo = Some(HistoryEcho {
                                prompt: prompt.text,
                                expected,
                                snapshot,
                                row: prompt.row,
                                column: prompt.column,
                                submitted: std::time::Instant::now(),
                            });
                            self.confirm_history_echo();
                        }
                    }
                    self.clear_exit_line();
                    history_allowed = false;
                }
                0x7f | 0x08 => {
                    if self.exit_line_exact {
                        if self.exit_line.last().is_some_and(|byte| !byte.is_ascii()) {
                            self.clear_exit_line_only();
                            self.exit_line_exact = false;
                        } else {
                            self.exit_line.pop();
                        }
                    }
                }
                0x03 => {
                    self.clear_exit_line();
                    self.exit_requested = false;
                    self.reboot_requested = None;
                }
                0x20..=0x7e | 0x80..=0xff => {
                    if self.exit_line_exact {
                        if self.exit_line.len() < 2048 {
                            self.exit_line.push(byte);
                        } else {
                            self.clear_exit_line_only();
                            self.exit_line_exact = false;
                        }
                    }
                }
                _ => {
                    self.clear_exit_line_only();
                    self.exit_line_exact = false;
                }
            }
        }
    }

    fn clear_exit_line_only(&mut self) {
        self.exit_line.iter_mut().for_each(|byte| *byte = 0);
        self.exit_line.clear();
    }

    fn clear_exit_line(&mut self) {
        self.clear_exit_line_only();
        self.exit_line_exact = true;
        self.history_prompt = None;
        self.secret_line_active = false;
    }

    pub(crate) fn exit_pending(&self) -> bool {
        self.exit_requested
            || self.reboot_requested.is_some_and(|started| started.elapsed().as_secs() < 180)
            || self.reboot_reconnecting
            || self.awaiting_reboot_restore
    }

    pub fn cancel_reboot_reconnect(&mut self) {
        self.reboot_reconnecting = false;
        self.reboot_next_attempt = None;
        self.reboot_deadline = None;
        self.reboot_attempts = 0;
        self.awaiting_reboot_restore = false;
        self.reboot_requested = None;
    }

    pub fn schedule_next_reboot_attempt(&mut self) -> bool {
        let now = std::time::Instant::now();
        let deadline = *self
            .reboot_deadline
            .get_or_insert_with(|| now + std::time::Duration::from_secs(240));
        if now >= deadline {
            self.cancel_reboot_reconnect();
            return false;
        }
        self.reboot_attempts = self.reboot_attempts.saturating_add(1);
        let delay_secs = match self.reboot_attempts {
            0 | 1 => 5,
            2 => 10,
            _ => 15,
        };
        self.reboot_reconnecting = true;
        self.reboot_next_attempt = Some(now + std::time::Duration::from_secs(delay_secs));
        true
    }

    fn update_quiet_close(&mut self) {
        if !self.ended {
            return;
        }
        if self.reboot_reconnecting {
            if self
                .reboot_deadline
                .is_some_and(|deadline| std::time::Instant::now() >= deadline)
            {
                self.cancel_reboot_reconnect();
            } else {
                self.quiet_close = false;
                return;
            }
        }
        let reboot_active = self
            .reboot_requested
            .is_some_and(|started| started.elapsed().as_secs() < 180)
            || self.awaiting_reboot_restore;
        if reboot_active && self.ssh_directory.is_some() {
            let now = std::time::Instant::now();
            if self.reboot_deadline.is_some_and(|deadline| now >= deadline) {
                self.cancel_reboot_reconnect();
            } else {
                self.quiet_close = false;
                self.exit_requested = false;
                self.reboot_requested = None;
                self.ssh_shell_ended = false;
                self.awaiting_reboot_restore = false;
                self.reboot_reconnecting = true;
                self.reboot_deadline
                    .get_or_insert_with(|| now + std::time::Duration::from_secs(240));
                let delay_secs = match self.reboot_attempts {
                    0 => 5,
                    1 => 10,
                    _ => 15,
                };
                self.reboot_next_attempt = Some(now + std::time::Duration::from_secs(delay_secs));
                return;
            }
        }
        if self.exit_pending() || self.ssh_shell_ended {
            self.quiet_close = true;
            self.exit_requested = false;
            self.reboot_requested = None;
            self.ssh_shell_ended = false;
        }
    }

    pub fn take_quiet_close(&mut self) -> bool {
        if self.pinned {
            self.quiet_close = false;
            return false;
        }
        std::mem::take(&mut self.quiet_close)
    }

    pub fn disconnect(&mut self) {
        let (disconnected, _, _, _) = crate::terminal_io::Connection::channels(self.io.kind);
        self.io = disconnected;
        self.ended = true;
        self.ssh_authenticated = false;
        self.reconnect_dismissed = false;
        self.quiet_close = false;
    }

    pub fn ssh_connect_log(&self) -> &[String] {
        &self.ssh_connect_log
    }

    pub fn ssh_connect_failed(&self) -> bool {
        self.ssh_connect_failed
    }

    pub fn take_resolved_connect_method(&mut self) -> Option<crate::ssh_options::ConnectMethod> {
        self.ssh_connect_method_resolved.take()
    }

    pub fn take_openssh_fallback(&mut self) -> Option<String> {
        self.ssh_openssh_fallback.take()
    }

    pub fn push_ssh_connect_log(&mut self, line: impl Into<String>) {
        let line = line.into();
        for part in line.lines() {
            let trimmed = part.trim_end();
            if !trimmed.is_empty() && self.ssh_connect_log.last().map(String::as_str) != Some(trimmed) {
                self.ssh_connect_log.push(trimmed.to_owned());
                if self.ssh_connect_log.len() > 200 {
                    self.ssh_connect_log.remove(0);
                }
            }
        }
    }

    pub fn carry_ssh_connect_log(&mut self, previous: &[String]) {
        let current = std::mem::take(&mut self.ssh_connect_log);
        for line in previous {
            self.push_ssh_connect_log(line.clone());
        }
        for line in current {
            self.push_ssh_connect_log(line);
        }
    }

    pub fn mark_ssh_connect_failed(&mut self, raw_error: String) {
        self.ssh_connect_failed = true;
        self.ssh_last_raw_error = Some(raw_error.clone());
        for part in raw_error.lines() {
            let trimmed = part.trim_end();
            if !trimmed.is_empty() {
                self.push_ssh_connect_log(format!("ERROR: {trimmed}"));
            }
        }
        self.error = crate::connection_errors::describe("SSH / SFTP", &raw_error);
    }

    pub fn update_ssh_profile_connect_method(&mut self, method: crate::ssh_options::ConnectMethod) {
        self.ssh_active_method = method;
        if let Some(directory) = &mut self.ssh_directory {
            directory.profile.options.connect_method = method;
        }
    }

    pub fn ssh_exit_code(&self) -> Option<u32> {
        self.status_exit
    }

    pub fn cold_ssh(profile: crate::session::Session) -> Self {
        let title = if profile.name.trim().is_empty() {
            format!("{}@{}", profile.user, profile.host)
        } else {
            profile.name.clone()
        };
        let (io, _input, _controls, _output) = Connection::channels(Kind::Pty);
        let mut tab = Self::from_io(title, io, None);
        tab.track_ssh_directory(profile);
        tab.cold = true;
        tab.ended = true;
        tab.status = crate::i18n::text("msg.d7f93eb93be38d49").into();
        tab.status_phrase = Some("msg.d7f93eb93be38d49");
        tab
    }

    pub fn cold_port(profile: crate::ports::Profile) -> Self {
        let title = if profile.name.trim().is_empty() {
            "Port".to_owned()
        } else {
            profile.name.clone()
        };
        let (io, _input, _controls, _output) = Connection::channels(Kind::Telnet);
        let mut tab = Self::from_io(title, io, None);
        tab.port_profile = Some(profile);
        tab.cold = true;
        tab.ended = true;
        tab.status = crate::i18n::text("msg.d7f93eb93be38d49").into();
        tab.status_phrase = Some("msg.d7f93eb93be38d49");
        tab
    }

    pub fn is_cold(&self) -> bool {
        self.cold
    }

    pub fn environment(&self) -> &str {
        if let Some(directory) = &self.ssh_directory {
            return directory.profile.environment.as_str();
        }
        if let Some(port) = &self.port_profile {
            return port.environment.as_str();
        }
        ""
    }

    pub fn is_local_session(&self) -> bool {
        self.ssh_directory.is_none() && matches!(self.io.kind, Kind::Pty)
    }

    pub fn zmodem_policy_allowed(&self) -> bool {
        crate::zmodem::is_allowed_by_policy(self.io.kind)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn set_zmodem_binary_clean(&mut self, clean: bool) {
        self.zmodem_binary_clean = clean;
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn zmodem_binary_clean(&self) -> bool {
        self.zmodem_binary_clean
    }

    fn zmodem_conpty_notice() -> String {
        crate::i18n::text(
            "msg.c88addf807188ad0",
        )
        .to_owned()
    }

    fn zmodem_escape_options(&self) -> crate::zmodem::EscapeOptions {
        crate::zmodem::EscapeOptions {
            escape_ctrl: false,
            escape_openssh_tilde: self.ssh_directory.is_some(),
            escape_telnet: matches!(self.io.kind, Kind::Telnet),
        }
    }

    pub fn configure_global_logging(&mut self, config: crate::terminal_log::SessionLogConfig) {
        self.global_logging = config;
    }

    pub fn mark_zmodem_selecting_path(&mut self) -> bool {
        self.zmodem_ui.transition_to_selecting_path()
    }

    fn zmodem_is_awaiting_start(&self) -> bool {
        matches!(
            self.zmodem_ui,
            crate::zmodem::ZmodemUiState::PendingOffer { .. }
                | crate::zmodem::ZmodemUiState::SelectingPath { .. }
        )
    }

    fn enqueue_protocol_reply(&mut self, bytes: Vec<u8>) -> Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        self.drain_protocol_replies()?;
        if self.pending_protocol_replies.is_empty() && self.io.try_write(&bytes)? {
            return Ok(());
        }
        while self
            .pending_protocol_reply_bytes
            .saturating_add(bytes.len())
            > PROTOCOL_REPLY_MAX_BYTES
        {
            let Some(dropped) = self.pending_protocol_replies.pop_front() else {
                break;
            };
            self.pending_protocol_reply_bytes = self
                .pending_protocol_reply_bytes
                .saturating_sub(dropped.len());
        }
        if bytes.len() <= PROTOCOL_REPLY_MAX_BYTES {
            self.pending_protocol_reply_bytes = self
                .pending_protocol_reply_bytes
                .saturating_add(bytes.len());
            self.pending_protocol_replies.push_back(bytes);
        }
        Ok(())
    }

    fn drain_protocol_replies(&mut self) -> Result<()> {
        if self.ended {
            self.pending_protocol_replies.clear();
            self.pending_protocol_reply_bytes = 0;
            return Ok(());
        }
        while let Some(front) = self.pending_protocol_replies.front() {
            match self.io.try_write(front) {
                Ok(true) => {
                    if let Some(sent) = self.pending_protocol_replies.pop_front() {
                        self.pending_protocol_reply_bytes = self
                            .pending_protocol_reply_bytes
                            .saturating_sub(sent.len());
                    }
                }
                Ok(false) => break,
                Err(err) => {
                    self.pending_protocol_replies.clear();
                    self.pending_protocol_reply_bytes = 0;
                    return Err(err);
                }
            }
        }
        Ok(())
    }

    fn reset_kitty_apc(&mut self) {
        self.kitty_apc_active = false;
        self.kitty_apc_saw_esc = false;
        self.kitty_apc_bytes = 0;
        self.kitty_apc_started_at = None;
    }

    fn drive_zmodem_receiver(&mut self, bytes: &[u8], initial_fallback: Vec<u8>) {
        let Some(mut receiver) = self.zmodem_receiver.take() else {
            return;
        };
        let remainder = if bytes.is_empty() {
            receiver.poll_io();
            &[][..]
        } else {
            receiver.feed_returning_remainder(bytes)
        };
        let mut outgoing = receiver.take_outgoing();
        if outgoing.is_empty()
            && matches!(receiver.state(), crate::zmodem::TransferState::Active)
            && !initial_fallback.is_empty()
        {
            outgoing = initial_fallback;
        }
        if !outgoing.is_empty() {
            if let Err(err) = self.enqueue_protocol_reply(outgoing) {
                receiver.disconnect_preserving_part();
                self.zmodem_ui.mark_failed(err.to_string());
                self.io.reset_zmodem_filter();
                return;
            }
        }
        match receiver.state().clone() {
            crate::zmodem::TransferState::Active => {
                self.zmodem_ui.update_progress(receiver.progress().clone());
                self.zmodem_receiver = Some(receiver);
            }
            crate::zmodem::TransferState::Completed => {
                let completed = receiver.completed_files().to_vec();
                let rejected = receiver.rejected_files().to_vec();
                self.zmodem_ui.mark_completed(completed, rejected);
                self.io.reset_zmodem_filter();
                if !remainder.is_empty() {
                    self.ingest_terminal_bytes(remainder);
                }
            }
            crate::zmodem::TransferState::Cancelled => {
                self.zmodem_ui.mark_cancelled();
                self.io.reset_zmodem_filter();
                let trailing = strip_cancel_tail(remainder);
                if !trailing.is_empty() {
                    self.ingest_terminal_bytes(trailing);
                }
            }
            crate::zmodem::TransferState::Failed(reason) => {
                self.zmodem_ui.mark_failed(reason);
                self.io.reset_zmodem_filter();
                if !remainder.is_empty() {
                    self.ingest_terminal_bytes(remainder);
                }
            }
        }
    }

    fn drive_zmodem_sender(&mut self, bytes: &[u8], initial_fallback: Vec<u8>) {
        let Some(mut sender) = self.zmodem_sender.take() else {
            return;
        };
        let remainder = if bytes.is_empty() {
            &[][..]
        } else {
            sender.feed_returning_remainder(bytes)
        };
        sender.pump_outgoing(4);
        let mut outgoing = sender.take_outgoing();
        if outgoing.is_empty()
            && matches!(sender.state(), crate::zmodem::TransferState::Active)
            && !initial_fallback.is_empty()
        {
            outgoing = initial_fallback;
        }
        if !outgoing.is_empty() {
            if let Err(err) = self.enqueue_protocol_reply(outgoing) {
                self.zmodem_ui.mark_failed(err.to_string());
                self.io.reset_zmodem_filter();
                return;
            }
        }
        match sender.state().clone() {
            crate::zmodem::TransferState::Active => {
                self.zmodem_ui.update_progress(sender.progress().clone());
                self.zmodem_sender = Some(sender);
            }
            crate::zmodem::TransferState::Completed => {
                let completed = sender.completed_files().to_vec();
                self.zmodem_ui.mark_completed(completed, Vec::new());
                self.io.reset_zmodem_filter();
                if !remainder.is_empty() {
                    self.ingest_terminal_bytes(remainder);
                }
            }
            crate::zmodem::TransferState::Cancelled => {
                self.zmodem_ui.mark_cancelled();
                self.io.reset_zmodem_filter();
                let trailing = strip_cancel_tail(remainder);
                if !trailing.is_empty() {
                    self.ingest_terminal_bytes(trailing);
                }
            }
            crate::zmodem::TransferState::Failed(reason) => {
                self.zmodem_ui.mark_failed(reason);
                self.io.reset_zmodem_filter();
                if !remainder.is_empty() {
                    self.ingest_terminal_bytes(remainder);
                }
            }
        }
    }

    fn fail_active_zmodem_on_close(&mut self) {
        let mut had_active = false;
        if let Some(mut rx) = self.zmodem_receiver.take() {
            rx.disconnect_preserving_part();
            had_active = true;
        }
        if self.zmodem_sender.take().is_some() {
            had_active = true;
        }
        if self.zmodem_is_awaiting_start() {
            had_active = true;
        }
        self.zmodem_pending_bytes.clear();
        self.zmodem_pending_can_run = 0;
        self.io.reset_zmodem_filter();
        if had_active {
            self.zmodem_ui
                .mark_failed(crate::i18n::text("msg.f2fde0e2e526d4a3").to_owned());
        }
    }

    pub fn start_zmodem_receive(&mut self, dir: std::path::PathBuf) {
        let buffered = std::mem::take(&mut self.zmodem_pending_bytes);
        self.zmodem_pending_can_run = 0;
        if !self.zmodem_binary_clean {
            let _ = self.io.cancel_zmodem();
            self.io.reset_zmodem_filter();
            self.zmodem_ui.mark_failed(Self::zmodem_conpty_notice());
            return;
        }
        if !self.zmodem_policy_allowed() {
            self.zmodem_ui
                .mark_failed(crate::i18n::text("msg.63777faa7831fa51").to_owned());
            self.io.reset_zmodem_filter();
            return;
        }
        match crate::zmodem::ZmodemReceiver::new(dir, self.zmodem_escape_options()) {
            Ok(mut receiver) => {
                self.io.set_zmodem_raw(true);
                let initial = receiver.take_outgoing();
                self.zmodem_receiver = Some(receiver);
                self.zmodem_sender = None;
                self.drive_zmodem_receiver(&buffered, initial);
            }
            Err(err) => {
                self.zmodem_ui.mark_failed(err.to_string());
                self.io.reset_zmodem_filter();
            }
        }
    }

    pub fn start_zmodem_send(&mut self, files: Vec<std::path::PathBuf>) {
        let buffered = std::mem::take(&mut self.zmodem_pending_bytes);
        self.zmodem_pending_can_run = 0;
        if !self.zmodem_binary_clean {
            let _ = self.io.cancel_zmodem();
            self.io.reset_zmodem_filter();
            self.zmodem_ui.mark_failed(Self::zmodem_conpty_notice());
            return;
        }
        if !self.zmodem_policy_allowed() {
            self.zmodem_ui
                .mark_failed(crate::i18n::text("msg.63777faa7831fa51").to_owned());
            self.io.reset_zmodem_filter();
            return;
        }
        match crate::zmodem::ZmodemSender::new(files, self.zmodem_escape_options()) {
            Ok(mut sender) => {
                self.io.set_zmodem_raw(true);
                let initial = sender.take_outgoing();
                self.zmodem_sender = Some(sender);
                self.zmodem_receiver = None;
                self.drive_zmodem_sender(&buffered, initial);
            }
            Err(err) => {
                self.zmodem_ui.mark_failed(err.to_string());
                self.io.reset_zmodem_filter();
            }
        }
    }

    pub fn cancel_zmodem(&mut self) {
        let mut sent_cancel = false;
        if let Some(mut receiver) = self.zmodem_receiver.take() {
            receiver.cancel();
            let outgoing = receiver.take_outgoing();
            if !outgoing.is_empty() {
                let _ = self.io.write(&outgoing);
                sent_cancel = true;
            }
        }
        if let Some(mut sender) = self.zmodem_sender.take() {
            sender.cancel();
            let outgoing = sender.take_outgoing();
            if !outgoing.is_empty() {
                let _ = self.io.write(&outgoing);
                sent_cancel = true;
            }
        }
        self.zmodem_pending_bytes.clear();
        self.zmodem_pending_can_run = 0;
        self.io.reset_zmodem_filter();
        if !sent_cancel {
            let _ = self.io.cancel_zmodem();
        }
        self.zmodem_ui.mark_cancelled();
    }

    pub fn jump_prev_prompt(&mut self) -> bool {
        if let Some(row) = self.parser.screen_mut().jump_prev_prompt() {
            self.prompt_highlight = Some((row, std::time::Instant::now()));
            true
        } else {
            false
        }
    }

    pub fn jump_next_prompt(&mut self) -> bool {
        if let Some(row) = self.parser.screen_mut().jump_next_prompt() {
            self.prompt_highlight = Some((row, std::time::Instant::now()));
            true
        } else {
            false
        }
    }

    pub fn active_prompt_highlight(&self) -> Option<(u16, std::time::Duration)> {
        let (row, at) = self.prompt_highlight?;
        let ttl = std::time::Duration::from_millis(1200);
        let elapsed = at.elapsed();
        (elapsed < ttl).then(|| (row, ttl - elapsed))
    }

    #[allow(dead_code)]
    pub fn active_prompt_highlight_row(&self) -> Option<u16> {
        self.active_prompt_highlight().map(|(row, _)| row)
    }

    pub fn last_command_output(&self) -> Option<String> {
        self.parser.screen().last_command_output()
    }

    pub fn preserve_scrollback_from(&mut self, previous: &Terminal) {
        let (prev_rows, prev_cols) = previous.parser.screen().size();
        let prev_capacity = previous.parser.screen().scrollback_capacity();
        self.parser
            .screen_mut()
            .set_scrollback_capacity(prev_capacity);
        self.parser.set_size(prev_rows, prev_cols);
        self.size = (prev_rows.get(), prev_cols.get());
        self.resize_cache = None;
        let mut screen = previous.parser.screen().clone();
        let raw_txt = crate::terminal_export::render_txt(&mut screen).unwrap_or_default();
        let trimmed = raw_txt.trim_end_matches(['\r', '\n']);
        let hhmm = chrono::Local::now().format("%H:%M").to_string();
        let sep = crate::tr_format!("msg.8d1264b0d5152380", time = hhmm);
        let mut combined = String::new();
        if !trimmed.is_empty() {
            let lines: Vec<&str> = trimmed.lines().collect();
            let keep = prev_capacity.max(usize::from(prev_rows.get()));
            let start = lines.len().saturating_sub(keep);
            for line in &lines[start..] {
                combined.push_str(line);
                combined.push_str("\r\n");
            }
        }
        combined.push_str(&format!("\x1b[2m--- {sep} ---\x1b[0m\r\n"));
        self.parser.process(combined.as_bytes());
        self.revision = self.revision.wrapping_add(1);
        self.has_preserved_scrollback = true;
        let cur_screen = self.parser.screen();
        self.preserved_abs_end = Some(
            cur_screen
                .history_position()
                .saturating_add(usize::from(cur_screen.cursor_position().0)),
        );
        self.has_visible_output = false;
    }

    pub fn show_ssh_connect_screen(&self) -> bool {
        !self.cold
            && self.ssh_host().is_some()
            && !self.has_visible_output()
            && (!self.ended || self.ssh_connect_failed)
    }

    pub fn poll(&mut self) {
        let _ = self.poll_with_budget(DrainBudget::HARDWARE_GPU);
    }

    pub fn poll_with_budget(&mut self, budget: DrainBudget) -> bool {
        self.poll_with_budget_outcome(budget).drained_any
    }

    pub fn poll_with_budget_outcome(&mut self, budget: DrainBudget) -> PollOutcome {
        self.log.poll();
        let _ = self.drain_protocol_replies();
        if self.kitty_apc_active
            && self
                .kitty_apc_started_at
                .is_some_and(|started| started.elapsed() >= KITTY_APC_TIMEOUT)
        {
            self.reset_kitty_apc();
        }
        let started = std::time::Instant::now();
        let max_duration = std::time::Duration::from_millis(budget.max_ms.max(1));
        let mut drained_events = 0usize;
        let mut drained_bytes = 0usize;
        let mut channel_drained = false;
        while drained_events < budget.max_events {
            if drained_events > 0
                && (drained_bytes >= budget.max_bytes || started.elapsed() >= max_duration)
            {
                break;
            }
            match self.io.events.try_recv() {
                Ok(Event::ConnectLog(line)) => {
                    drained_events += 1;
                    self.push_ssh_connect_log(line);
                }
                Ok(Event::ConnectMethodResolved(method)) => {
                    drained_events += 1;
                    self.ssh_connect_method_resolved = Some(method);
                    self.update_ssh_profile_connect_method(method);
                    self.push_ssh_connect_log(format!("Connected via: {}", method.log_name()));
                }
                Ok(Event::OpenSshFallback(last_error)) => {
                    drained_events += 1;
                    self.ssh_openssh_fallback = Some(last_error);
                    self.push_ssh_connect_log("Built-in SSH routes failed; trying system OpenSSH...");
                }
                Ok(Event::SshInfo(info)) => {
                    drained_events += 1;
                    self.reconnect_breaker
                        .record_connected(std::time::Instant::now());
                    if !self.has_visible_output() {
                        self.process_text(&info.render());
                    }
                    if !self.ssh_authenticated {
                        self.ssh_authenticated = true;
                        self.ssh_ever_authenticated = true;
                        self.ssh_auth_cancelled = false;
                        if let Some(directory) = &self.ssh_directory {
                            let options = &directory.profile.options;
                            self.compatibility.line_mode = options.line_input;
                            self.compatibility.echo = options.local_echo;
                            self.compatibility.newlines.cr_before_lf = options.cr_before_lf;
                            self.compatibility.newlines.lf_after_cr = options.lf_after_cr;
                            self.compatibility.block_alternate = options.block_alternate;
                            self.compatibility.allow_history_clear = options.allow_history_clear;
                            if !options.log_path.is_empty() {
                                self.log
                                    .start_profile_log(std::path::PathBuf::from(&options.log_path));
                            } else if let Some(effective) = directory
                                .profile
                                .logging
                                .resolve_effective(&self.global_logging)
                            {
                                if let Ok(root) = crate::storage::path("logs") {
                                    let ctx = crate::terminal_log::LogTemplateContext {
                                        group: directory.profile.group.clone(),
                                        host: directory.profile.host.clone(),
                                        user: directory.profile.user.clone(),
                                        port: directory.profile.port,
                                        session: directory.profile.name.clone(),
                                    };
                                    let _ = self.log.start_session_log(root, effective, ctx);
                                }
                            }
                        }
                    }
                }
                Ok(Event::HostMetrics(metrics)) => {
                    drained_events += 1;
                    self.record_host_metrics(metrics);
                }
                Ok(Event::ShellNonce(nonce)) => {
                    drained_events += 1;
                    self.set_ssh_session_nonce(nonce);
                }
                Ok(Event::ZmodemOffer(offer)) => {
                    drained_events += 1;
                    if !self.zmodem_binary_clean {
                        self.zmodem_pending_bytes.clear();
                        self.zmodem_pending_can_run = 0;
                        self.io.reset_zmodem_filter();
                        let _ = self.io.cancel_zmodem();
                        self.zmodem_ui.mark_failed(Self::zmodem_conpty_notice());
                    } else if self.zmodem_receiver.is_none()
                        && self.zmodem_sender.is_none()
                        && !self.zmodem_is_awaiting_start()
                    {
                        self.io.set_zmodem_raw(true);
                        self.zmodem_pending_bytes.clear();
                        self.zmodem_pending_can_run = 0;
                        let take = offer.initial_bytes.len().min(ZMODEM_PENDING_MAX_BYTES);
                        self.zmodem_pending_bytes
                            .extend_from_slice(&offer.initial_bytes[..take]);
                        self.zmodem_ui.set_offer(offer);
                    }
                }
                Ok(Event::Data(bytes)) => {
                    drained_events += 1;
                    drained_bytes = drained_bytes.saturating_add(bytes.len());
                    if self.zmodem_receiver.is_some() {
                        self.drive_zmodem_receiver(&bytes, Vec::new());
                        continue;
                    }
                    if self.zmodem_sender.is_some() {
                        self.drive_zmodem_sender(&bytes, Vec::new());
                        continue;
                    }
                    if self.zmodem_is_awaiting_start() {
                        let mut cancelled_at = None;
                        for (index, &byte) in bytes.iter().enumerate() {
                            if byte == crate::zmodem::ZDLE {
                                self.zmodem_pending_can_run =
                                    self.zmodem_pending_can_run.saturating_add(1);
                                if self.zmodem_pending_can_run >= 5 {
                                    cancelled_at = Some(index);
                                    break;
                                }
                            } else {
                                self.zmodem_pending_can_run = 0;
                            }
                        }
                        if let Some(index) = cancelled_at {
                            self.zmodem_pending_bytes.clear();
                            self.zmodem_pending_can_run = 0;
                            self.zmodem_ui.mark_cancelled();
                            self.io.reset_zmodem_filter();
                            let trailing = strip_cancel_tail(&bytes[index + 1..]);
                            if !trailing.is_empty() {
                                self.ingest_terminal_bytes(trailing);
                            }
                        } else {
                            let room = ZMODEM_PENDING_MAX_BYTES
                                .saturating_sub(self.zmodem_pending_bytes.len());
                            if room > 0 {
                                let take = bytes.len().min(room);
                                self.zmodem_pending_bytes.extend_from_slice(&bytes[..take]);
                            }
                        }
                        continue;
                    }
                    self.ingest_terminal_bytes(&bytes);
                }
                Ok(Event::Status(status)) => {
                    drained_events += 1;
                    self.status = status;
                    self.status_phrase = None;
                    self.status_exit = None;
                    self.status_pipe = None;
                }
                Ok(Event::StatusPhrase(key)) => {
                    drained_events += 1;
                    self.status = crate::i18n::text(key).to_owned();
                    self.status_phrase = Some(key);
                    self.status_exit = None;
                    self.status_pipe = None;
                }
                Ok(Event::StatusExit(code)) => {
                    drained_events += 1;
                    self.status = crate::tr_format!("msg.c859c71f774af9a0", code);
                    self.status_phrase = None;
                    self.status_exit = Some(code);
                    self.status_pipe = None;
                    if code == 0 && self.ssh_directory.as_ref().is_some_and(|directory|
                        directory.profile.remote_command.trim().is_empty() || directory.profile.keep_remote_shell
                    ) && self.ssh_authenticated {
                        self.ssh_shell_ended = true;
                        self.update_quiet_close();
                    }
                }
                Ok(Event::StatusNamedPipe(path)) => {
                    drained_events += 1;
                    self.status = crate::tr_format!("msg.a73ccce25751480a", path);
                    self.status_phrase = None;
                    self.status_exit = None;
                    self.status_pipe = Some(path);
                }
                Ok(Event::Error(error)) => {
                    drained_events += 1;
                    let protocol = if self.ssh_directory.is_some() {
                        if !self.ssh_authenticated {
                            self.ssh_last_raw_error = Some(error.clone());
                            self.ssh_connect_failed = true;
                            for part in error.lines() {
                                let trimmed = part.trim_end();
                                if !trimmed.is_empty() {
                                    self.push_ssh_connect_log(format!("ERROR: {trimmed}"));
                                }
                            }
                        }
                        "SSH / SFTP"
                    } else {
                        match self.io.kind {
                            Kind::Pty => "PTY",
                            Kind::Telnet => "Telnet",
                            Kind::Tcp => "TCP",
                            Kind::Serial => "Serial",
                            Kind::NamedPipe => "Named pipe",
                        }
                    };
                    self.error = crate::connection_errors::describe(protocol, &error);
                }
                Ok(Event::SshShellEnded) => {
                    drained_events += 1;
                    self.ssh_shell_ended = true;
                    self.update_quiet_close();
                }
                Ok(Event::Closed) => {
                    drained_events += 1;
                    self.ended = true;
                    self.paste = None;
                    self.fail_active_zmodem_on_close();
                    self.update_quiet_close();
                    self.status = crate::i18n::text("msg.f2fde0e2e526d4a3").into();
                    self.status_phrase = Some("msg.f2fde0e2e526d4a3");
                    self.status_pipe = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    channel_drained = true;
                    break;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    if !self.io_finished {
                        self.io_finished = true;
                        self.finish_output();
                    }
                    channel_drained = true;
                    break;
                }
            }
        }
        if self.zmodem_receiver.is_some() {
            self.drive_zmodem_receiver(&[], Vec::new());
        }
        if self.zmodem_sender.is_some() {
            self.drive_zmodem_sender(&[], Vec::new());
        }
        if self.dec2026_buffering
            && self
                .dec2026_started_at
                .is_some_and(|started| started.elapsed() >= DEC2026_MAX_PAUSE)
        {
            self.flush_dec2026_buffer();
        }
        PollOutcome {
            drained_any: drained_events > 0,
            budget_exhausted: !channel_drained && drained_events > 0,
        }
    }

    fn decode_and_process_chunk(&mut self, bytes: &[u8], log_raw: bool) {
        if bytes.is_empty() {
            return;
        }
        match self.codec.decode(bytes, false) {
            Ok(text) => {
                if self.ssh_directory.is_some() && output_indicates_reboot(&text) {
                    self.reboot_requested = Some(std::time::Instant::now());
                }
                self.process_text_inner(&text, !log_raw);
            }
            Err(error) => self.error = error.to_string(),
        }
    }

    fn scan_kitty_apc_slice(&mut self, bytes: &[u8]) {
        if !self.inline_images.is_enabled() || bytes.is_empty() {
            return;
        }
        let screen = self.parser.screen();
        let (_, cursor_col) = screen.cursor_position();
        let cursor_abs = screen.cursor_abs_row();
        let alt = screen.alternate_screen();
        let mut replies: Vec<Vec<u8>> = Vec::new();
        let store = &mut self.inline_images;
        self.kitty_scanner.scan(bytes, |payload| {
            if let Some(reply) = store.process_kitty_apc(payload, cursor_abs, cursor_col, alt) {
                replies.push(reply);
            }
        });
        if !self.ended {
            for reply in replies {
                let _ = self.enqueue_protocol_reply(reply);
            }
        }
    }

    fn ingest_terminal_bytes(&mut self, bytes: &[u8]) {
        self.unread_output |= !bytes.is_empty();
        if !bytes.is_empty() {
            self.last_activity_at = std::time::Instant::now();
        }
        if let Some(recorder) = &mut self.asciicast {
            let elapsed = self
                .asciicast_started_at
                .map_or(0.0, |start| start.elapsed().as_secs_f64());
            recorder.record_output_bytes(bytes, elapsed);
        }
        let log_raw = self.log.is_raw();
        if log_raw {
            self.log.feed_bytes(bytes);
        }
        if let Some(directory) = &mut self.ssh_directory {
            let prev_prompt = directory.prompt_revision();
            directory.feed(bytes);
            if directory.prompt_revision() != prev_prompt
                && !self.parser.screen().alternate_screen()
            {
                self.parser.screen_mut().clear_application_cursor();
            }
        }
        if self.kitty_apc_active
            && self
                .kitty_apc_started_at
                .is_some_and(|started| started.elapsed() >= KITTY_APC_TIMEOUT)
        {
            self.reset_kitty_apc();
        }
        if !self.inline_images.is_enabled()
            || (!self.kitty_apc_active && find_subslice(bytes, b"\x1b_G").is_none())
        {
            self.decode_and_process_chunk(bytes, log_raw);
            return;
        }
        let mut slice = bytes;
        while !slice.is_empty() {
            if !self.kitty_apc_active {
                if let Some(pos) = find_subslice(slice, b"\x1b_G") {
                    if pos > 0 {
                        self.decode_and_process_chunk(&slice[..pos], log_raw);
                    }
                    self.kitty_apc_active = true;
                    self.kitty_apc_saw_esc = false;
                    self.kitty_apc_bytes = 0;
                    self.kitty_apc_started_at = Some(std::time::Instant::now());
                    slice = &slice[pos..];
                } else {
                    self.decode_and_process_chunk(slice, log_raw);
                    break;
                }
            } else {
                let search_from = if slice.starts_with(b"\x1b_G") { 3 } else { 0 };
                let abort_pos = slice[search_from..]
                    .iter()
                    .position(|&b| b == 0x18 || b == 0x1A)
                    .map(|rel| search_from + rel);
                let end_pos = if self.kitty_apc_saw_esc && slice.first() == Some(&b'\\') {
                    Some(1)
                } else {
                    find_subslice(&slice[search_from..], b"\x1b\\")
                        .map(|rel| search_from + rel + 2)
                };
                if let Some(abort) = abort_pos {
                    if end_pos.is_none_or(|end| abort < end) {
                        self.reset_kitty_apc();
                        slice = &slice[abort + 1..];
                        continue;
                    }
                }
                match end_pos {
                    Some(end) => {
                        self.scan_kitty_apc_slice(&slice[..end]);
                        self.reset_kitty_apc();
                        slice = &slice[end..];
                    }
                    None => {
                        self.kitty_apc_bytes = self.kitty_apc_bytes.saturating_add(slice.len());
                        if self.kitty_apc_bytes > KITTY_APC_MAX_BYTES {
                            self.reset_kitty_apc();
                            break;
                        }
                        self.scan_kitty_apc_slice(slice);
                        self.kitty_apc_saw_esc = slice.last() == Some(&0x1b);
                        break;
                    }
                }
            }
        }
    }

    fn ready_history_prompt(&self) -> Option<HistoryPrompt> {
        let screen = self.parser.screen();
        if self.ended
            || screen.alternate_screen()
            || screen.hide_cursor()
            || screen.scrollback() != 0
            || self.mouse_reporting()
        {
            return None;
        }
        let (cursor_row, cursor_col) = screen.cursor_position();
        let (rows, columns) = screen.size();
        if cursor_row >= rows.get() || cursor_col >= columns.get() {
            return None;
        }
        let mut start_row = usize::from(cursor_row);
        while start_row > 0 && screen.row_wrapped((start_row - 1) as u16) {
            start_row -= 1;
        }
        let mut end_row = usize::from(cursor_row);
        while screen.row_wrapped(end_row as u16) && end_row + 1 < usize::from(rows.get()) {
            end_row += 1;
        }
        for row in usize::from(cursor_row)..=end_row {
            let from_col = if row == usize::from(cursor_row) {
                cursor_col
            } else {
                0
            };
            for col in from_col..columns.get() {
                if let Some(cell) = screen.cell(row as u16, col) {
                    if !cell.is_wide_continuation() && !cell.contents().trim().is_empty() {
                        return None;
                    }
                }
            }
        }
        let mut before = zeroize::Zeroizing::new(String::new());
        for row in start_row..=usize::from(cursor_row) {
            let limit = if row == usize::from(cursor_row) {
                cursor_col
            } else {
                columns.get()
            };
            for col in 0..limit {
                let Some(cell) = screen.cell(row as u16, col) else {
                    return None;
                };
                if !cell.is_wide_continuation() {
                    if cell.has_contents() {
                        before.push_str(cell.contents());
                    } else {
                        before.push(' ');
                    }
                }
            }
        }
        is_history_shell_prompt(&before).then_some(HistoryPrompt {
            text: before,
            row: screen.history_position() + start_row,
            column: cursor_col,
        })
    }

    fn confirm_history_echo(&mut self) {
        let Some(echo) = &self.history_echo else {
            return;
        };
        let screen = self.parser.screen();
        if echo.submitted.elapsed().as_secs() >= 3 {
            self.history_echo = None;
            return;
        }
        if screen.scrollback() != 0 {
            return;
        }
        if screen.alternate_screen() || screen.history_position() > echo.row {
            if let Some(command) = echo.snapshot.as_ref() {
                let command = command.clone();
                if let Some(directory) = &mut self.ssh_directory {
                    directory.record_local_history(&command);
                }
                self.completion.history.record(&command);
            }
            self.history_echo = None;
            return;
        }
        let Some((line, start_row, end_row)) = logical_line_from(screen, echo.row) else {
            self.history_echo = None;
            return;
        };
        let (cursor_row, cursor_col) = screen.cursor_position();
        let cursor_left_line =
            usize::from(cursor_row) < start_row || usize::from(cursor_row) > end_row;
        if let Some(expected) = &echo.expected {
            if line.trim_end() == expected.trim_end()
                && (cursor_left_line || end_row > start_row || cursor_col > echo.column)
            {
                let command = expected[echo.prompt.len()..].to_owned();
                self.history_echo = None;
                if let Some(directory) = &mut self.ssh_directory {
                    directory.record_local_history(&command);
                }
                self.completion.history.record(&command);
                return;
            }
        }
        if cursor_left_line {
            let extracted = extract_echoed_command(&line, &echo.prompt);
            let snapshot = if extracted.is_none() && line.trim().is_empty() {
                echo.snapshot.as_ref().map(|cmd| cmd.to_string())
            } else {
                None
            };
            self.history_echo = None;
            if let Some(command) = extracted.or(snapshot) {
                if let Some(directory) = &mut self.ssh_directory {
                    directory.record_local_history(&command);
                }
                self.completion.history.record(&command);
            }
        }
    }

    pub(crate) fn process_text(&mut self, text: &str) {
        self.process_text_inner(text, true);
    }

    fn flush_dec2026_buffer(&mut self) {
        if !self.dec2026_buffering && self.dec2026_buffer.is_empty() {
            if self.parser.screen().synchronized_output() {
                self.parser.process(b"\x1b[?2026l");
            }
            return;
        }
        self.dec2026_buffering = false;
        self.dec2026_started_at = None;
        let buffered = std::mem::take(&mut self.dec2026_buffer);
        let log_text = self.dec2026_log_text;
        if !buffered.is_empty() {
            self.process_text_direct(&buffered, log_text);
        }
        if self.parser.screen().synchronized_output() {
            self.parser.process(b"\x1b[?2026l");
        }
    }

    fn process_text_inner(&mut self, text: &str, log_text: bool) {
        if !self.dec2026_buffering && find_dec2026_marker(text, 'h').is_none() {
            self.process_text_direct(text, log_text);
            return;
        }
        let now = std::time::Instant::now();
        let mut remaining = text;
        while !remaining.is_empty() {
            if !self.dec2026_buffering {
                if let Some((pos, _)) = find_dec2026_marker(remaining, 'h') {
                    if pos > 0 {
                        self.process_text_direct(&remaining[..pos], log_text);
                    }
                    self.dec2026_buffering = true;
                    self.dec2026_started_at = Some(now);
                    self.dec2026_log_text = log_text;
                    remaining = &remaining[pos..];
                } else {
                    self.process_text_direct(remaining, log_text);
                    break;
                }
            } else {
                self.dec2026_log_text |= log_text;
                self.dec2026_buffer.push_str(remaining);
                if let Some((esu_pos, esu_len)) = find_dec2026_marker(&self.dec2026_buffer, 'l') {
                    let esu_end = esu_pos + esu_len;
                    let full = std::mem::take(&mut self.dec2026_buffer);
                    let frame = &full[..esu_end];
                    let tail = &full[esu_end..];
                    self.dec2026_buffering = false;
                    self.dec2026_started_at = None;
                    let should_log = self.dec2026_log_text;
                    self.process_text_direct(frame, should_log);
                    if !tail.is_empty() {
                        self.process_text_inner(tail, log_text);
                    }
                    break;
                }
                let expired = self
                    .dec2026_started_at
                    .is_some_and(|started| now.saturating_duration_since(started) >= DEC2026_MAX_PAUSE);
                if self.dec2026_buffer.len() >= DEC2026_MAX_BUFFER_BYTES || expired {
                    self.flush_dec2026_buffer();
                }
                break;
            }
        }
    }

    fn process_text_direct(&mut self, text: &str, log_text: bool) {
        let now = std::time::Instant::now();
        if !text.is_empty() {
            self.local_echo_len = 0;
            self.revision = self.revision.wrapping_add(1);
            self.last_activity_at = now;
            self.activity.on_output(now);
            scan_osc133_activity(text, &mut self.activity, now);
            if self.ssh_directory.is_none() {
                let fallback_distro = self
                    .wsl_distro
                    .as_deref()
                    .or_else(|| self.completion_wsl_distros.first().map(String::as_str));
                if let Some(new_cwd) = scan_local_osc7_cwd(text, self.shell_tag, fallback_distro) {
                    if self.local_cwd.as_ref() != Some(&new_cwd) {
                        self.local_cwd = Some(new_cwd);
                        self.completion.invalidate_local_cache();
                    }
                }
            }
            if self.triggers.rules_len() > 0 {
                let is_prod = self.is_prod_env;
                let now_ms = now
                    .saturating_duration_since(self.created_at)
                    .as_millis()
                    .min(u128::from(u64::MAX)) as u64;
                let outcomes = self.triggers.feed_chunk(text, now_ms, is_prod);
                for outcome in outcomes {
                    if self.pending_trigger_outcomes.len() < MAX_PENDING_TRIGGER_OUTCOMES {
                        self.pending_trigger_outcomes.push(outcome);
                    }
                }
            }
        }
        if log_text {
            self.log.feed(text);
        }
        let alternate = self.parser.screen().alternate_screen();
        let old_history = self.parser.screen().history_position();
        let (reply, history_cleared) = self.queries.feed(
            &mut self.parser,
            text.as_bytes(),
            self.size,
            self.answerback.as_bytes(),
            &self.compatibility,
        );
        let osc1337_events = self.parser.callbacks_mut().take_osc1337_events();
        let sixel_events = self.parser.callbacks_mut().take_sixel_events();
        let alt_exited = self.parser.callbacks_mut().take_alt_screen_exited();
        if self.copy_mode.is_some() {
            crate::terminal_copy_mode::CopyModeState::freeze_scrollback_on_output(
                self.parser.screen_mut(),
                old_history,
            );
        }
        if self.inline_images.is_enabled() {
            for event in osc1337_events {
                self.inline_images.process_osc1337_raw(
                    &event.payload,
                    event.cursor_abs_row,
                    event.col,
                    event.alt,
                );
            }
            for event in sixel_events {
                self.inline_images.process_sixel_dcs(
                    &event.params,
                    &event.data,
                    event.cursor_abs_row,
                    event.col,
                    event.alt,
                );
            }
        }
        if alt_exited || (alternate && !self.parser.screen().alternate_screen()) {
            self.inline_images.clear_alt_layer();
        }
        if !self.parser.screen().synchronized_output() && !self.dec2026_buffering {
            self.dec2026_started_at = None;
        } else if self.dec2026_started_at.is_none() {
            self.dec2026_started_at = Some(now);
        }
        if !text.is_empty() {
            if !self.has_visible_output {
                let saved_sb = self.parser.screen().scrollback();
                if saved_sb > 0 {
                    self.parser.screen_mut().set_scrollback(0);
                }
                let visible = self.screen_has_visible_char();
                if saved_sb > 0 {
                    self.parser.screen_mut().set_scrollback(saved_sb);
                }
                if visible {
                    self.has_visible_output = true;
                }
            }
            self.confirm_history_echo();
            if self.ai_empty_prompt() {
                self.activity.on_prompt_ready();
            }
        }
        if history_cleared
            || alternate != self.parser.screen().alternate_screen()
            || self.parser.screen().history_position() < old_history
        {
            self.selection = None;
        }
        if std::mem::take(&mut self.parser.callbacks_mut().bell) {
            self.bell = Some(std::time::Instant::now());
        }
        if !text.is_empty()
            && self.input_pending.is_some()
            && self.ai_empty_prompt()
            && self
                .input_pending
                .is_some_and(|before| before != self.ai_screen_fingerprint())
        {
            self.input_pending = None;
        }
        if !self.ended && !reply.is_empty() {
            if let Err(error) = self.enqueue_protocol_reply(reply) {
                self.error = crate::tr_format!("msg.33fcd9f00622b172", error = error);
            }
        }
    }

    fn finish_output(&mut self) {
        self.ended = true;
        self.paste = None;
        self.fail_active_zmodem_on_close();
        self.update_quiet_close();
        self.flush_dec2026_buffer();
        let log_text = !self.log.is_raw();
        match self.codec.decode(&[], true) {
            Ok(text) => self.process_text_inner(&text, log_text),
            Err(error) => self.error = error.to_string(),
        }
        self.flush_dec2026_buffer();
        self.log.stop();
    }

    pub fn write(&mut self, bytes: &[u8]) -> Result<()> {
        if self.copy_mode.is_some() {
            return Ok(());
        }
        if self.log.should_lock_input() {
            anyhow::bail!(crate::i18n::text("msg.9d86f4a67e4012d0"));
        }
        let now = std::time::Instant::now();
        self.last_activity_at = now;
        if let Some(paste) = &mut self.paste {
            if bytes == b"\x03" {
                let _ = self.io.control(Control::DropFloodUntilQuiescent);
                if paste.interrupting {
                    return Ok(());
                }
                let interrupt = if paste.bracketed && paste.offset != 0 {
                    b"\x1b[201~\x03".as_slice()
                } else {
                    b"\x03"
                };
                paste.bytes = self.codec.encode(interrupt)?;
                paste.offset = 0;
                paste.bracketed = false;
                paste.interrupting = true;
                paste.ready_at = now;
                self.input_revision = self.input_revision.wrapping_add(1);
                return Ok(());
            }
            anyhow::bail!(crate::i18n::text("msg.37f955cdda74bc71"));
        }
        if bytes == b"\x03" {
            let _ = self.io.control(Control::DropFloodUntilQuiescent);
        }
        if bytes.contains(&b'\r') || bytes.contains(&b'\n') {
            if !self.secret_line_active && !self.parser.screen().alternate_screen() {
                let submitted = self.extract_current_input_line();
                if !submitted.trim().is_empty() {
                    self.completion.history.record(&submitted);
                }
            }
            self.activity.on_input_submitted(now);
            self.last_notified_activity = self.activity.activity();
            self.completion.clear();
            self.completion_input.clear();
        } else {
            self.completion_pending_refresh = true;
        }
        self.input_revision = self.input_revision.wrapping_add(1);
        let _ = self.drain_protocol_replies();
        let encoded = self.codec.encode(bytes)?;
        self.io.write(&encoded)?;
        self.track_exit_input(bytes);
        self.parser.screen_mut().set_scrollback(0);
        self.selection = None;
        self.input_pending = Some(self.ai_screen_fingerprint());
        if self.compatibility.echo {
            let echo = crate::terminal_compat::echo_bytes_bounded(bytes, &mut self.local_echo_len);
            if !echo.is_empty() {
                self.parser.process(&echo);
                self.revision = self.revision.wrapping_add(1);
            }
        }
        Ok(())
    }

    pub fn write_secret(&mut self, secret: &str) -> Result<()> {
        if self.log.should_lock_input() {
            anyhow::bail!(crate::i18n::text("msg.9d86f4a67e4012d0"));
        }
        if self.paste.is_some() {
            anyhow::bail!(crate::i18n::text("msg.37f955cdda74bc71"));
        }
        self.input_revision = self.input_revision.wrapping_add(1);
        let encoded = self.codec.encode(secret.as_bytes())?;
        self.io.write(&encoded)?;
        self.clear_exit_line_only();
        self.exit_line_exact = false;
        self.history_prompt = None;
        self.history_echo = None;
        self.secret_line_active = true;
        self.parser.screen_mut().set_scrollback(0);
        self.selection = None;
        self.input_pending = Some(self.ai_screen_fingerprint());
        Ok(())
    }

    pub fn encode_key(
        &self,
        key: eframe::egui::Key,
        modifiers: eframe::egui::Modifiers,
    ) -> Vec<u8> {
        if key == eframe::egui::Key::Backspace
            && !modifiers.alt
            && !modifiers.ctrl
            && !modifiers.mac_cmd
            && self
                .ssh_options()
                .is_some_and(|options| options.backspace_ctrl_h)
        {
            return vec![0x08];
        }
        crate::terminal_input::encode_key(key, modifiers, self.parser.screen().application_cursor())
            .unwrap_or_default()
    }

    pub fn paste(&mut self, text: &str) -> Result<Vec<u8>> {
        if self.log.should_lock_input() {
            anyhow::bail!(crate::i18n::text("msg.9d86f4a67e4012d0"));
        }
        if self.paste.is_some() {
            anyhow::bail!(crate::i18n::text("msg.37f955cdda74bc71"));
        }
        let bracketed = self.parser.screen().bracketed_paste();
        let bytes = if bracketed {
            let sanitized = sanitize_bracketed_paste(text);
            format!("\x1b[200~{sanitized}\x1b[201~").into_bytes()
        } else {
            text.as_bytes().to_vec()
        };
        let delay = self
            .ssh_options()
            .map_or(0, |options| options.paste_delay_ms.min(1000));
        if delay == 0 || bytes.is_empty() {
            self.write(&bytes)?;
        } else {
            let encoded = self.codec.encode(&bytes)?;
            anyhow::ensure!(
                encoded.len() <= 1024 * 1024,
                crate::i18n::text("msg.7f96a8ced59eb3f6")
            );
            self.input_revision = self.input_revision.wrapping_add(1);
            self.parser.screen_mut().set_scrollback(0);
            self.selection = None;
            self.input_pending = Some(self.ai_screen_fingerprint());
            self.paste = Some(PacedPaste {
                bytes: encoded,
                offset: 0,
                interval: std::time::Duration::from_millis(u64::from(delay)),
                ready_at: std::time::Instant::now(),
                bracketed,
                interrupting: false,
            });
        }
        Ok(bytes)
    }

    pub fn poll_paste(&mut self, ctx: &eframe::egui::Context) {
        if self.log.should_lock_input() {
            if self.paste.is_some() {
                self.paste = None;
                self.error = crate::i18n::text("msg.9d86f4a67e4012d0").to_owned();
            }
            return;
        }
        let Some(mut paste) = self.paste.take() else { return };
        let now = std::time::Instant::now();
        if paste.ready_at <= now {
            let mut end = (paste.offset + 256).min(paste.bytes.len());
            if paste.bracketed && paste.bytes.len() - end < b"\x1b[201~".len() {
                end = paste.bytes.len();
            }
            match self.io.try_write(&paste.bytes[paste.offset..end]) {
                Ok(true) => {
                    if !paste.bracketed {
                        self.track_exit_input(&paste.bytes[paste.offset..end]);
                    } else if !paste.bytes.contains(&b'\r') && !paste.bytes.contains(&b'\n') {
                        if self.history_prompt.is_none()
                            && self.ssh_authenticated()
                            && self.history_echo.is_none()
                        {
                            self.history_prompt = self.ready_history_prompt();
                        }
                        self.clear_exit_line_only();
                        self.exit_line_exact = false;
                    }
                    paste.offset = end;
                    if end == paste.bytes.len() {
                        return;
                    }
                    paste.ready_at = now + paste.interval;
                }
                Ok(false) => paste.ready_at = now + std::time::Duration::from_millis(20),
                Err(error) => {
                    self.error = error.to_string();
                    return;
                }
            }
        }
        ctx.request_repaint_after(paste.ready_at.saturating_duration_since(now));
        self.paste = Some(paste);
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    pub fn write_macro_step(&mut self, bytes: &[u8], has_next: bool) -> Result<Option<u64>> {
        let revision = self.prompt_revision();
        let expect_prompt = has_next
            && bytes
                .last()
                .is_some_and(|byte| matches!(byte, b'\r' | b'\n'))
            && (revision > 0 || (self.ssh_host().is_some() && self.ai_shell_ready()));
        self.write(bytes)?;
        Ok(expect_prompt.then_some(revision))
    }

    pub fn macro_prompt_ready(&self, revision: u64) -> bool {
        if revision == 0 {
            self.ai_shell_ready()
        } else {
            self.prompt_revision() != revision && !self.parser.screen().alternate_screen()
        }
    }

    pub(crate) fn input_revision(&self) -> u64 {
        self.input_revision
    }

    pub(crate) fn ai_shell_ready(&self) -> bool {
        self.paste.is_none() && self.input_pending.is_none() && self.ai_empty_prompt()
    }

    fn ai_screen_fingerprint(&self) -> [u8; 32] {
        use sha2::{Digest, Sha256};
        let screen = self.parser.screen();
        let (row, column) = screen.cursor_position();
        let (rows, columns) = screen.size();
        let mut hash = Sha256::new();
        hash.update(row.to_le_bytes());
        hash.update(column.to_le_bytes());
        hash.update(rows.get().to_le_bytes());
        hash.update(columns.get().to_le_bytes());
        for y in 0..rows.get() {
            for x in 0..columns.get() {
                if let Some(cell) = screen.cell(y, x) {
                    hash.update(cell.contents().len().to_le_bytes());
                    hash.update(cell.contents().as_bytes());
                }
            }
        }
        hash.finalize().into()
    }

    fn ai_empty_prompt(&self) -> bool {
        self.ready_prompt().is_some()
    }

    fn ready_prompt(&self) -> Option<zeroize::Zeroizing<String>> {
        let screen = self.parser.screen();
        if self.ended
            || screen.alternate_screen()
            || screen.hide_cursor()
            || screen.scrollback() != 0
            || self.mouse_reporting()
        {
            return None;
        }
        let (row, column) = screen.cursor_position();
        let (rows, columns) = screen.size();
        if row >= rows.get()
            || column >= columns.get()
            || screen.row_wrapped(row)
            || row > 0 && screen.row_wrapped(row - 1)
        {
            return None;
        }
        let mut before = zeroize::Zeroizing::new(String::new());
        for index in 0..columns.get() {
            let Some(cell) = screen.cell(row, index) else {
                return None;
            };
            if index >= column {
                if cell.is_wide_continuation() || !cell.contents().trim().is_empty() {
                    return None;
                }
            } else if !cell.is_wide_continuation() {
                if cell.has_contents() {
                    before.push_str(cell.contents());
                } else {
                    before.push(' ');
                }
            }
        }
        crate::ai_security::is_ready_shell_prompt(&before).then_some(before)
    }

    pub fn resize(&mut self, rows: u16, cols: u16) -> Result<()> {
        if self.resize_cache == Some(((rows, cols), self.revision))
            && self.actual_size() == self.size
        {
            return Ok(());
        }
        let screen_rows = std::num::NonZeroU16::try_from(rows)?;
        let screen_cols = std::num::NonZeroU16::try_from(cols)?;
        if self.actual_size() == (rows, cols) && self.size == (rows, cols) {
            self.parser.set_size(screen_rows, screen_cols);
            self.resize_cache = Some(((rows, cols), self.revision));
            return Ok(());
        }
        let old_size = self.size;
        self.parser.set_size(screen_rows, screen_cols);
        let actual = self.actual_size();
        if actual != old_size || self.last_pty_size != Some(actual) {
            if !self.ended && self.last_pty_size != Some(actual) {
                if let Err(error) = self.io.control(Control::Resize(actual.0, actual.1)) {
                    if let (Ok(old_rows), Ok(old_cols)) = (
                        std::num::NonZeroU16::try_from(old_size.0),
                        std::num::NonZeroU16::try_from(old_size.1),
                    ) {
                        self.parser.set_size(old_rows, old_cols);
                    }
                    self.resize_cache = None;
                    return Err(error);
                }
                self.last_pty_size = Some(actual);
            }
            if actual != old_size {
                self.size = actual;
                if !self.has_visible_output && self.preserved_abs_end.is_some() {
                    let cur_screen = self.parser.screen();
                    self.preserved_abs_end = Some(
                        cur_screen
                            .history_position()
                            .saturating_add(usize::from(cur_screen.cursor_position().0)),
                    );
                }
                if self.input_pending.is_some() {
                    self.input_pending = Some(self.ai_screen_fingerprint());
                }
                self.revision = self.revision.wrapping_add(1);
                self.selection = None;
                self.search_scroll_request = None;
            }
        }
        self.resize_cache = Some(((rows, cols), self.revision));
        Ok(())
    }
    pub fn actual_size(&self) -> (u16, u16) {
        let (rows, cols) = self.parser.screen().size();
        (rows.get(), cols.get())
    }
    
    pub fn take_search_scroll_request(&mut self) -> Option<crate::terminal_search::Selection> {
        self.search_scroll_request.take()
    }

    pub fn open_search(&mut self) {
        self.search.open();
    }

    pub fn toggle_search(&mut self) {
        self.search.toggle();
    }

    pub fn is_search_open(&self) -> bool {
        self.search.is_open()
    }

    pub fn take_search_refocus_terminal(&mut self) -> bool {
        self.search.take_refocus_terminal()
    }

    pub fn select_all(&mut self) {
        let screen = self.parser.screen();
        let (rows, cols) = screen.size();
        let rows = usize::from(rows.get());
        let cols = cols.get();
        if rows == 0 || cols == 0 {
            return;
        }
        let live = screen.history_position();
        let oldest = live.saturating_sub(screen.scrollback_len());
        let last = live.saturating_add(rows.saturating_sub(1));
        let mut selection = crate::terminal_selection::HistorySelection::new(
            screen,
            (0, 0),
            (0, 0),
            false,
        );
        selection.anchor = (oldest, 0);
        selection.end = (last, cols.saturating_sub(1));
        self.selection = Some(selection);
    }

    pub fn show_search(&mut self, ui: &mut eframe::egui::Ui, focus: bool) {
        if focus {
            self.search.toggle();
        }
        let actual = self.actual_size();
        let outcome = self
            .search
            .show_with_outcome(ui, &mut self.parser, actual, self.revision);
        if outcome.refocus_terminal {
            ui.ctx().data_mut(|data| {
                data.insert_temp(
                    eframe::egui::Id::unique("terminal-search-closed-refocus"),
                    true,
                );
            });
        }
        if let Some((first, last)) = outcome.range {
            let mut selection = crate::terminal_selection::HistorySelection::new(
                self.parser.screen(),
                (0, 0),
                (0, 0),
                false,
            );
            selection.anchor = first;
            selection.end = last;
            self.selection = Some(selection);
            self.search_scroll_request = selection
                .visible(self.parser.screen())
                .map(|visible| (visible.anchor, visible.end));
        }
    }

    pub fn mouse_reporting(&self) -> bool {
        !self.ended
            && self.parser.screen().scrollback() == 0
            && self.parser.screen().mouse_protocol_mode() != vt100::MouseProtocolMode::None
    }

    pub fn report_mouse(
        &mut self,
        ctx: &eframe::egui::Context,
        view: crate::terminal_mouse::View,
    ) -> Result<()> {
        if self.log.should_lock_input() {
            return Ok(());
        }
        if !self.mouse_reporting() {
            return self.release_mouse();
        }
        let screen = self.parser.screen();
        let bytes = self.mouse.collect(
            ctx,
            view,
            screen.mouse_protocol_mode(),
            screen.mouse_protocol_encoding(),
        );
        if !bytes.is_empty() {
            self.io.write(&bytes)?;
        }
        Ok(())
    }

    pub fn release_mouse(&mut self) -> Result<()> {
        let screen = self.parser.screen();
        let mut bytes = Vec::new();
        self.mouse.release_all(
            &mut bytes,
            screen.mouse_protocol_mode(),
            screen.mouse_protocol_encoding(),
        );
        if !self.ended && !self.log.should_lock_input() && !bytes.is_empty() {
            self.io.write(&bytes)?;
        }
        Ok(())
    }

    pub fn selected_text(&mut self, bidi_enabled: bool) -> Option<String> {
        self.selection?.text(self.parser.screen_mut(), bidi_enabled)
    }

    pub fn scroll(&mut self, delta: i32) {
        let offset = self.parser.screen().scrollback();
        let next = if delta >= 0 {
            offset.saturating_add(delta as usize)
        } else {
            offset.saturating_sub(delta.unsigned_abs() as usize)
        };
        self.parser.screen_mut().set_scrollback(next);
    }

    pub fn history_scroll_key(
        &self,
        key: eframe::egui::Key,
        modifiers: eframe::egui::Modifiers,
    ) -> Option<i32> {
        use eframe::egui::Key;
        if !modifiers.shift
            || modifiers.ctrl
            || modifiers.alt
            || modifiers.mac_cmd
            || self.parser.screen().alternate_screen()
        {
            return None;
        }
        let page = i32::from(self.size.0.saturating_sub(1).max(1));
        match key {
            Key::ArrowUp => Some(1),
            Key::ArrowDown => Some(-1),
            Key::PageUp => Some(page),
            Key::PageDown => Some(-page),
            Key::Home => Some(i32::MAX),
            Key::End => Some(i32::MIN),
            _ => None,
        }
    }

    pub fn can_break(&self) -> bool {
        matches!(self.io.kind, Kind::Telnet | Kind::Serial)
    }
    pub fn encoding(&self) -> TextEncoding {
        self.codec.source
    }
    pub fn requires_utf8(&self) -> bool {
        self.launcher_profile
            .as_ref()
            .is_some_and(crate::launchers::Profile::requires_utf8)
    }
    pub fn set_encoding(&mut self, encoding: TextEncoding) -> Result<()> {
        if self.requires_utf8() && encoding != TextEncoding::Utf8 {
            anyhow::bail!(crate::i18n::text("msg.58dea28270115d1d"));
        }
        if encoding == self.codec.source {
            return Ok(());
        }
        let tail = self.codec.decode(&[], true)?;
        self.flush_dec2026_buffer();
        let log_text = !self.log.is_raw();
        self.process_text_inner(&tail, log_text);
        self.flush_dec2026_buffer();
        self.codec = Codec::new(encoding);
        Ok(())
    }
    pub fn send_break(&self) -> Result<()> {
        if self.log.should_lock_input() {
            anyhow::bail!(crate::i18n::text("msg.9d86f4a67e4012d0"));
        }
        self.io.control(Control::Break)
    }
    pub fn set_lines(&mut self, dtr: bool, rts: bool) -> Result<()> {
        self.io.control(Control::Lines { dtr, rts })?;
        self.serial_lines = Some((dtr, rts));
        Ok(())
    }
}

#[allow(dead_code)]
impl Terminal {
    pub fn drop_flood_until_quiescent(&self) {
        let _ = self.io.control(Control::DropFloodUntilQuiescent);
    }

    pub fn sync_output_repaint_paused_at(&mut self, now: std::time::Instant) -> bool {
        if self.dec2026_buffering || self.parser.screen().synchronized_output() {
            let started = *self.dec2026_started_at.get_or_insert(now);
            if now.saturating_duration_since(started) < DEC2026_MAX_PAUSE {
                true
            } else {
                self.flush_dec2026_buffer();
                self.dec2026_started_at = None;
                false
            }
        } else {
            self.dec2026_started_at = None;
            false
        }
    }

    pub fn sync_output_repaint_paused(&mut self) -> bool {
        self.sync_output_repaint_paused_at(std::time::Instant::now())
    }

    pub fn sync_output_remaining_deadline(
        &self,
        now: std::time::Instant,
    ) -> Option<std::time::Duration> {
        if !self.dec2026_buffering && !self.parser.screen().synchronized_output() {
            return None;
        }
        let started = self.dec2026_started_at?;
        DEC2026_MAX_PAUSE.checked_sub(now.saturating_duration_since(started))
    }

    pub fn is_copy_mode(&self) -> bool {
        self.copy_mode.is_some()
    }

    pub fn toggle_copy_mode(&mut self) {
        if self.copy_mode.is_some() {
            self.copy_mode = None;
        } else {
            self.copy_mode = Some(crate::terminal_copy_mode::CopyModeState::enter(
                self.parser.screen(),
            ));
        }
    }

    pub fn handle_copy_mode_key(
        &mut self,
        key: eframe::egui::Key,
        text: Option<&str>,
        mods: eframe::egui::Modifiers,
    ) -> Option<crate::terminal_copy_mode::CopyModeAction> {
        use crate::terminal_copy_mode::{CopyModeAction, CopyModeState};
        if CopyModeState::is_toggle_shortcut(key, mods) {
            if self.copy_mode.is_some() {
                self.copy_mode = None;
                return Some(CopyModeAction::Exit);
            }
            self.copy_mode = Some(CopyModeState::enter(self.parser.screen()));
            return Some(CopyModeAction::Consumed);
        }
        let mut state = self.copy_mode.take()?;
        let action = state.handle_key(self.parser.screen(), key, text, mods);
        let desired = state.desired_scrollback(self.parser.screen());
        if desired != self.parser.screen().scrollback() {
            self.parser.screen_mut().set_scrollback(desired);
        }
        if matches!(action, CopyModeAction::Consumed) {
            self.copy_mode = Some(state);
        }
        Some(action)
    }

    pub fn activity(&self) -> crate::terminal_activity::TabActivity {
        self.activity.activity()
    }

    pub fn detected_agent(&self) -> Option<crate::terminal_activity::DetectedCliAgent> {
        self.activity.detected_agent()
    }

    fn last_visible_activity_line(&self) -> String {
        let screen = self.parser.screen();
        let (rows, cols) = screen.size();
        let (cursor_row, _) = screen.cursor_position();
        let max_row = cursor_row.min(rows.get().saturating_sub(1));
        for row in (0..=max_row).rev() {
            let mut line = String::new();
            for col in 0..cols.get() {
                if let Some(cell) = screen.cell(row, col) {
                    if !cell.is_wide_continuation() {
                        if cell.has_contents() {
                            line.push_str(cell.contents());
                        } else {
                            line.push(' ');
                        }
                    }
                }
            }
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                return trimmed.to_owned();
            }
            if max_row.saturating_sub(row) >= 2 {
                break;
            }
        }
        String::new()
    }

    pub fn poll_activity(
        &mut self,
        now: std::time::Instant,
    ) -> Option<crate::terminal_activity::TabActivity> {
        self.poll_activity_with_process(now, None)
    }

    pub fn poll_activity_with_process(
        &mut self,
        now: std::time::Instant,
        fg_proc: Option<&str>,
    ) -> Option<crate::terminal_activity::TabActivity> {
        let last_line = self.last_visible_activity_line();
        let _ = self.activity.poll_needs_input(now, &last_line);
        let title_raw = self.parser.callbacks().title.trim();
        let osc_title = (!title_raw.is_empty()).then_some(title_raw);
        let _ = self.activity.poll_cli_agent(now, osc_title, fg_proc);
        let current = self.activity.activity();
        if current != self.last_notified_activity {
            self.last_notified_activity = current;
            if matches!(
                current,
                crate::terminal_activity::TabActivity::NeedsInput
                    | crate::terminal_activity::TabActivity::CompletedOk
                    | crate::terminal_activity::TabActivity::CompletedFailed(_)
            ) {
                return Some(current);
            }
        }
        None
    }

    pub fn mark_activity_seen(&mut self) {
        self.activity.mark_seen();
        self.last_notified_activity = self.activity.activity();
    }

    pub fn time_until_needs_input_check(
        &self,
        now: std::time::Instant,
    ) -> Option<std::time::Duration> {
        self.activity.time_until_needs_input_check(now)
    }

    pub fn idle_duration(&self) -> std::time::Duration {
        self.last_activity_at.elapsed()
    }

    pub fn set_prod_environment(&mut self, is_prod: bool) {
        self.is_prod_env = is_prod;
        self.inline_images.set_user_enabled(
            self.inline_graphics_user_enabled,
            self.is_prod_env,
            self.minimalist_mode,
        );
    }

    pub fn is_prod_environment(&self) -> bool {
        self.is_prod_env
    }

    pub fn set_inline_graphics_enabled(&mut self, enabled: bool) {
        self.inline_graphics_user_enabled = enabled;
        self.inline_images.set_user_enabled(
            self.inline_graphics_user_enabled,
            self.is_prod_env,
            self.minimalist_mode,
        );
    }

    pub fn sync_inline_image_policy(&mut self, minimalist_mode: bool) {
        self.minimalist_mode = minimalist_mode;
        self.inline_images.set_user_enabled(
            self.inline_graphics_user_enabled,
            self.is_prod_env,
            self.minimalist_mode,
        );
    }

    pub fn take_evicted_inline_image_ids(&mut self) -> Vec<u64> {
        self.inline_images.take_evicted_ids()
    }

    pub fn drain_all_inline_image_ids(&mut self) -> Vec<u64> {
        self.inline_images.drain_all_image_ids()
    }

    pub fn sync_output_triggers(&mut self, store: &crate::output_triggers::OutputTriggerStore) {
        self.triggers.replace_rules_from_store(store);
    }

    pub fn take_shell_proxy_warning(&mut self) -> Option<String> {
        self.shell_proxy_warning.take()
    }

    pub fn shell_proxy_warning(&self) -> Option<&str> {
        self.shell_proxy_warning.as_deref()
    }

    fn ensure_command_blocks_cached(&mut self) {
        if self.cached_command_blocks_revision == self.revision
            && self.cached_command_blocks_fold_gen == self.block_fold_generation
        {
            return;
        }
        let screen = self.parser.screen();
        self.block_fold.prune_before(screen.oldest_abs_row());
        self.cached_command_blocks =
            crate::terminal_block_fold::extract_command_blocks_full(screen, &self.block_fold);
        self.cached_command_blocks_revision = self.revision;
        self.cached_command_blocks_fold_gen = self.block_fold_generation;
    }

    pub fn block_fold_state(&self) -> &crate::terminal_block_fold::CommandBlockFoldState {
        &self.block_fold
    }

    pub fn toggle_fold_at_abs_row(&mut self, abs_row: usize) -> bool {
        if self.parser.screen().alternate_screen() {
            return false;
        }
        self.ensure_command_blocks_cached();
        let target_start = crate::terminal_block_fold::block_at_start_row(
            &self.cached_command_blocks,
            abs_row,
        )
        .or_else(|| {
            crate::terminal_block_fold::block_containing_row(&self.cached_command_blocks, abs_row)
        })
        .filter(|block| block.hidden_line_count() > 0)
        .map(|block| block.start_abs_row);
        let Some(start_row) = target_start else {
            return false;
        };
        self.block_fold.toggle(start_row);
        self.block_fold_generation = self.block_fold_generation.wrapping_add(1);
        self.ensure_command_blocks_cached();
        true
    }

    pub fn set_fold_at_abs_row(&mut self, abs_row: usize, folded: bool) -> bool {
        if self.parser.screen().alternate_screen() {
            return false;
        }
        self.ensure_command_blocks_cached();
        let target_start = crate::terminal_block_fold::block_at_start_row(
            &self.cached_command_blocks,
            abs_row,
        )
        .or_else(|| {
            crate::terminal_block_fold::block_containing_row(&self.cached_command_blocks, abs_row)
        })
        .filter(|block| block.hidden_line_count() > 0)
        .map(|block| block.start_abs_row);
        let Some(start_row) = target_start else {
            return false;
        };
        self.block_fold.set_folded(start_row, folded);
        self.block_fold_generation = self.block_fold_generation.wrapping_add(1);
        self.ensure_command_blocks_cached();
        true
    }

    pub fn ensure_bidi_cached(&mut self, rows: u16, cols: u16) {
        let screen = self.parser.screen();
        let key = (self.revision, screen.scrollback(), rows, cols);
        let matches = self
            .bidi_cache
            .as_ref()
            .is_some_and(|(rev, sb, r, c, _)| (*rev, *sb, *r, *c) == key);
        if !matches {
            let layout = crate::terminal_bidi::Layout::new_if_needed(screen, rows, cols);
            self.bidi_cache = Some((key.0, key.1, key.2, key.3, layout));
        }
    }

    pub fn visible_abs_rows_for_viewport(&mut self) -> Option<Vec<usize>> {
        if self.parser.screen().alternate_screen() || !self.block_fold.has_any_folded() {
            return None;
        }
        self.ensure_command_blocks_cached();
        let screen = self.parser.screen();
        let (rows, _) = screen.size();
        let view_top = screen.history_position().saturating_sub(screen.scrollback());
        let oldest = screen.oldest_abs_row();
        let total = screen.all_rows_len();
        let max_abs = oldest.saturating_add(total.saturating_sub(1));
        Some(self.block_fold.visible_abs_rows_for_viewport(
            view_top,
            usize::from(rows.get()),
            max_abs,
            &self.cached_command_blocks,
        ))
    }

    pub fn visible_block_headers_cached(&mut self) -> Vec<(usize, String)> {
        if self.parser.screen().alternate_screen() {
            return Vec::new();
        }
        self.ensure_command_blocks_cached();
        if self.cached_command_blocks.is_empty() {
            return Vec::new();
        }
        let projected = self.visible_abs_rows_for_viewport();
        let screen = self.parser.screen();
        let (rows, _) = screen.size();
        let view_top = screen.history_position().saturating_sub(screen.scrollback());
        let view_bottom = view_top.saturating_add(usize::from(rows.get().saturating_sub(1)));
        self.cached_command_blocks
            .iter()
            .filter(|block| {
                block.hidden_line_count() > 0
                    && match &projected {
                        Some(vis) => vis.contains(&block.start_abs_row),
                        None => {
                            block.start_abs_row >= view_top && block.start_abs_row <= view_bottom
                        }
                    }
            })
            .map(|block| (block.start_abs_row, block.format_compact_header()))
            .collect()
    }

    pub fn visible_folded_headers(&self) -> Vec<(usize, String)> {
        let screen = self.parser.screen();
        if screen.alternate_screen() {
            return Vec::new();
        }
        let blocks =
            crate::terminal_block_fold::extract_command_blocks_full(screen, &self.block_fold);
        if blocks.is_empty() {
            return Vec::new();
        }
        let (rows, _) = screen.size();
        let view_top = screen.history_position().saturating_sub(screen.scrollback());
        let oldest = screen.oldest_abs_row();
        let max_abs = oldest.saturating_add(screen.all_rows_len().saturating_sub(1));
        let projected = self.block_fold.has_any_folded().then(|| {
            self.block_fold.visible_abs_rows_for_viewport(
                view_top,
                usize::from(rows.get()),
                max_abs,
                &blocks,
            )
        });
        let view_bottom = view_top.saturating_add(usize::from(rows.get().saturating_sub(1)));
        blocks
            .into_iter()
            .filter(|block| {
                block.hidden_line_count() > 0
                    && match &projected {
                        Some(vis) => vis.contains(&block.start_abs_row),
                        None => {
                            block.start_abs_row >= view_top && block.start_abs_row <= view_bottom
                        }
                    }
            })
            .map(|block| (block.start_abs_row, block.format_compact_header()))
            .collect()
    }

    pub fn visible_search_highlights(&self) -> Vec<crate::terminal_search::SearchHighlight> {
        let screen = self.parser.screen();
        let (rows, _) = screen.size();
        let view_top = screen.history_position().saturating_sub(screen.scrollback());
        let view_bottom = view_top.saturating_add(usize::from(rows.get().saturating_sub(1)));
        self.search.visible_highlights(view_top, view_bottom)
    }

    pub fn is_asciicast_recording(&self) -> bool {
        self.asciicast.is_some()
    }

    pub fn start_asciicast(&mut self, title: Option<String>) {
        let (rows, cols) = self.actual_size();
        self.asciicast = Some(crate::asciicast::AsciicastRecorder::new(
            cols,
            rows,
            Some(2.0),
            title,
        ));
        self.asciicast_started_at = Some(std::time::Instant::now());
    }

    pub fn stop_asciicast(&mut self) -> Option<crate::asciicast::AsciicastRecorder> {
        let mut recorder = self.asciicast.take()?;
        let elapsed = self
            .asciicast_started_at
            .take()
            .map_or(0.0, |start| start.elapsed().as_secs_f64());
        recorder.flush(elapsed);
        Some(recorder)
    }

    pub fn take_trigger_outcomes(&mut self) -> Vec<crate::output_triggers::TriggerOutcome> {
        std::mem::take(&mut self.pending_trigger_outcomes)
    }

    pub fn maybe_compact_hidden_scrollback(
        &mut self,
        is_hidden: bool,
        now: std::time::Instant,
    ) -> usize {
        if !is_hidden {
            return 0;
        }
        if now.saturating_duration_since(self.last_activity_at) < HIDDEN_COMPACT_IDLE {
            return 0;
        }
        if self
            .last_compaction_at
            .is_some_and(|last| now.saturating_duration_since(last) < HIDDEN_COMPACT_COOLDOWN)
        {
            return 0;
        }
        self.last_compaction_at = Some(now);
        self.parser.screen_mut().compact_scrollback(1000, 2500)
    }

    pub fn progress(&self) -> vt100::ProgressState {
        self.parser.screen().progress()
    }

    pub fn progress_state(&self) -> vt100::ProgressState {
        self.progress()
    }

    pub fn shell_tag(&self) -> &'static str {
        self.shell_tag
    }

    pub fn copy_mode_cursor(&self) -> Option<(usize, u16)> {
        self.copy_mode
            .as_ref()
            .map(|state| (state.abs_row, state.col))
    }

    fn completion_gate(&self) -> crate::terminal_completion::CompletionGate {
        crate::terminal_completion::CompletionGate {
            alternate_screen: self.parser.screen().alternate_screen(),
            password_prompt_active: self.secret_line_active,
            ime_composing: self.ime.is_composing(),
            zmodem_active: self.zmodem_receiver.is_some() || self.zmodem_sender.is_some(),
            copy_mode_active: self.copy_mode.is_some(),
            command_running: matches!(
                self.activity.activity(),
                crate::terminal_activity::TabActivity::Running
            ),
        }
    }

    pub fn local_cwd(&self) -> Option<&std::path::Path> {
        self.local_cwd.as_deref()
    }

    pub fn set_local_cwd(&mut self, cwd: Option<std::path::PathBuf>) {
        if self.local_cwd != cwd {
            self.local_cwd = cwd;
            self.completion.invalidate_local_cache();
        }
    }

    pub fn set_completion_mode(&mut self, mode: crate::terminal_completion::CompletionMode) {
        self.completion.mode = mode;
        if mode == crate::terminal_completion::CompletionMode::Off {
            self.completion.clear();
        }
    }

    pub fn completion_mode(&self) -> crate::terminal_completion::CompletionMode {
        self.completion.mode
    }

    pub fn set_explorer_dir_cache(
        &mut self,
        cache: crate::terminal_completion::ExplorerDirCache,
    ) {
        self.completion_explorer_cache = cache;
    }

    pub fn update_explorer_dir_entries(
        &mut self,
        remote_dir: &str,
        entries: Vec<crate::terminal_completion::CachedPathEntry>,
    ) {
        self.completion_explorer_cache
            .insert_dir(remote_dir, entries);
    }

    pub fn set_wsl_distros(&mut self, distros: Vec<String>) {
        self.completion_wsl_distros = distros;
    }

    pub fn set_command_history(&mut self, history: crate::terminal_completion::CommandHistory) {
        self.completion.history = history;
    }

    pub fn command_history(&self) -> &crate::terminal_completion::CommandHistory {
        &self.completion.history
    }

    pub fn record_completion_command(&mut self, command: &str) -> bool {
        self.completion.history.record(command)
    }

    pub fn extract_current_input_line(&self) -> String {
        let screen = self.parser.screen();
        let (cursor_row, cursor_col) = screen.cursor_position();
        let mut line = String::new();
        for col in 0..cursor_col {
            if let Some(cell) = screen.cell(cursor_row, col) {
                if !cell.is_wide_continuation() {
                    let text = cell.contents();
                    if text.is_empty() {
                        line.push(' ');
                    } else {
                        line.push_str(text);
                    }
                }
            }
        }
        let trimmed = line.trim_end();
        if let Some(idx) = trimmed
            .rfind("$ ")
            .or_else(|| trimmed.rfind("# "))
            .or_else(|| trimmed.rfind("> "))
            .or_else(|| trimmed.rfind("% "))
        {
            trimmed[idx + 2..].to_owned()
        } else {
            trimmed.to_owned()
        }
    }

    fn completion_context(
        &self,
        saved_hosts: &[String],
    ) -> crate::terminal_completion::CompletionContext {
        let is_remote = self.ssh_directory.is_some();
        let remote_cwd = self
            .ssh_directory
            .as_ref()
            .and_then(|dir| dir.path().map(str::to_owned));
        let local_cwd = if !is_remote {
            self.local_cwd.clone()
        } else {
            None
        };
        crate::terminal_completion::CompletionContext {
            is_remote,
            local_cwd,
            remote_cwd,
            ssh_explorer_cache: self.completion_explorer_cache.clone(),
            saved_hosts: saved_hosts.to_vec(),
            wsl_distros: self.completion_wsl_distros.clone(),
        }
    }

    pub fn ghost_suffix(&self) -> Option<&str> {
        self.completion.ghost_suffix.as_deref()
    }

    pub fn completion_candidates(&self) -> &[crate::terminal_completion::CompletionCandidate] {
        &self.completion.candidates
    }

    pub fn completion_display_items(&self) -> Vec<(String, bool)> {
        self.completion
            .candidates
            .iter()
            .enumerate()
            .map(|(idx, candidate)| (candidate.display.clone(), idx == self.completion.selected))
            .collect()
    }

    pub fn completion_selected(&self) -> usize {
        self.completion.selected
    }

    pub fn completion_popup_open(&self) -> bool {
        self.completion.popup_open
    }

    pub fn refresh_completion_for_line(&mut self, line: &str, saved_hosts: &[String]) {
        self.completion_input.clear();
        self.completion_input.push_str(line);
        let ctx = self.completion_context(saved_hosts);
        let gate = self.completion_gate();
        self.completion.update(line, &ctx, &gate);
    }

    pub fn refresh_completion_from_screen(
        &mut self,
        ctx: &eframe::egui::Context,
        saved_hosts: &[String],
    ) {
        let cache_updated = self.completion.poll_local_cache();
        if self.ssh_directory.is_none() && self.local_cwd.is_some() {
            self.completion
                .refresh_local_cwd_async_with_ctx(self.local_cwd.clone(), Some(ctx.clone()));
        }
        if !cache_updated
            && !self.completion_pending_refresh
            && self.completion_last_revision == self.revision
        {
            return;
        }
        self.completion_last_revision = self.revision;
        self.completion_pending_refresh = false;
        let line = self.extract_current_input_line();
        self.refresh_completion_for_line(&line, saved_hosts);
    }

    pub fn completion_handle_key(
        &mut self,
        key: eframe::egui::Key,
        modifiers: eframe::egui::Modifiers,
        saved_hosts: &[String],
    ) -> crate::terminal_completion::CompletionKeyAction {
        use crate::terminal_completion::CompletionKeyAction;
        let gate = self.completion_gate();
        if key == eframe::egui::Key::Space
            && modifiers.ctrl
            && !modifiers.alt
            && !modifiers.shift
            && self.completion.candidates.is_empty()
        {
            let line = if self.completion_input.is_empty() {
                self.extract_current_input_line()
            } else {
                self.completion_input.clone()
            };
            if !line.is_empty() {
                self.refresh_completion_for_line(&line, saved_hosts);
            }
        }
        let action = self.completion.handle_key(key, modifiers, &gate);
        match action {
            CompletionKeyAction::AcceptWord(word) => {
                if let Some(remaining) = self
                    .completion
                    .ghost_suffix
                    .as_deref()
                    .and_then(|s| s.strip_prefix(&word))
                {
                    let next = (!remaining.is_empty()).then(|| remaining.to_owned());
                    self.completion.ghost_suffix = next;
                } else {
                    self.completion.ghost_suffix = None;
                }
                self.completion_input.push_str(&word);
                CompletionKeyAction::AcceptWord(word)
            }
            CompletionKeyAction::AcceptFull(full) => {
                self.completion_input.push_str(&full);
                self.completion.popup_open = false;
                CompletionKeyAction::AcceptFull(full)
            }
            CompletionKeyAction::AcceptCandidate(full) => {
                self.completion.ghost_suffix = None;
                let to_insert = full
                    .strip_prefix(&self.completion_input)
                    .map(str::to_owned)
                    .unwrap_or_else(|| full.clone());
                self.completion_input = full;
                if to_insert.is_empty() {
                    CompletionKeyAction::Consumed
                } else {
                    CompletionKeyAction::AcceptCandidate(to_insert)
                }
            }
            other => other,
        }
    }

    pub fn accept_completion_ghost(&mut self) -> Option<String> {
        let suffix = self.completion.ghost_suffix.take()?;
        if suffix.is_empty() {
            return None;
        }
        self.completion_input.push_str(&suffix);
        self.completion.popup_open = false;
        Some(suffix)
    }

    pub fn toggle_completion_popup(&mut self, saved_hosts: &[String]) {
        let gate = self.completion_gate();
        if !gate.allows()
            || matches!(
                self.completion.mode,
                crate::terminal_completion::CompletionMode::Off
                    | crate::terminal_completion::CompletionMode::Inline
            )
        {
            self.completion.popup_open = false;
            return;
        }
        if self.completion.popup_open {
            self.completion.popup_open = false;
            return;
        }
        if self.completion.candidates.is_empty() && !self.completion_input.is_empty() {
            let line = self.completion_input.clone();
            let ctx = self.completion_context(saved_hosts);
            self.completion.update(&line, &ctx, &gate);
        }
        if !self.completion.candidates.is_empty() {
            self.completion.popup_open = true;
            self.completion.selected = 0;
        }
    }

    pub fn move_completion_selection(&mut self, delta: isize) {
        let len = self.completion.candidates.len();
        if len == 0 {
            self.completion.selected = 0;
            return;
        }
        let current = self.completion.selected.min(len - 1) as isize;
        let next = (current + delta).rem_euclid(len as isize) as usize;
        self.completion.selected = next;
    }

    pub fn accept_completion_selected(&mut self) -> Option<String> {
        let candidate = self
            .completion
            .candidates
            .get(self.completion.selected)
            .cloned()?;
        self.completion.popup_open = false;
        self.completion.ghost_suffix = None;
        let to_insert = candidate
            .text
            .strip_prefix(&self.completion_input)
            .map(str::to_owned)
            .unwrap_or_else(|| candidate.text.clone());
        self.completion_input = candidate.text;
        if to_insert.is_empty() {
            None
        } else {
            Some(to_insert)
        }
    }

    pub fn close_completion_popup(&mut self) {
        self.completion.popup_open = false;
    }

    pub fn send_forward_command(&mut self, cmd: crate::ssh_port_forward::ForwardCommand) -> bool {
        match &cmd {
            crate::ssh_port_forward::ForwardCommand::Add(rule) => {
                self.desired_port_forwards.retain(|r| r.id != rule.id);
                self.desired_port_forwards.push(rule.clone());
            }
            crate::ssh_port_forward::ForwardCommand::Remove(id) => {
                self.desired_port_forwards.retain(|r| &r.id != id);
            }
            _ => {}
        }
        crate::sftp::workspace_send_forward_command(&self.io.stop_token(), cmd)
    }

    pub fn active_port_forwards(&self) -> Vec<crate::ssh_port_forward::PortForwardRule> {
        let live = crate::sftp::workspace_active_port_forwards(&self.io.stop_token());
        if !live.is_empty() {
            live
        } else {
            self.desired_port_forwards.clone()
        }
    }

    pub fn detected_remote_ports(&self) -> Vec<crate::ssh_port_forward::DetectedRemotePort> {
        crate::sftp::workspace_detected_remote_ports(&self.io.stop_token())
    }

    pub fn forward_last_error(&self) -> Option<String> {
        crate::sftp::workspace_forward_last_error(&self.io.stop_token())
    }

    pub fn send_intake_upload(&self, filename: String, bytes: Vec<u8>) -> bool {
        crate::sftp::workspace_send_intake_upload(&self.io.stop_token(), filename, bytes)
    }

    pub fn take_intake_upload_results(&mut self) -> Vec<std::result::Result<String, String>> {
        crate::sftp::workspace_take_intake_upload_results(&self.io.stop_token())
    }

    pub fn send_host_tools_exec(&self, request_id: u64, command: String) -> bool {
        crate::sftp::workspace_send_host_tools_exec(&self.io.stop_token(), request_id, command)
    }

    pub fn take_host_tools_results(&mut self) -> Vec<(u64, std::result::Result<String, String>)> {
        crate::sftp::workspace_take_host_tools_results(&self.io.stop_token())
    }
}

pub fn local_command() -> CommandBuilder {
    #[cfg(windows)]
    let shell = "powershell.exe".to_owned();
    #[cfg(not(windows))]
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".into());
    let mut command = CommandBuilder::new(shell);
    command.env("TERM", "xterm-256color");
    command
}

pub fn apply_local_home(command: &mut CommandBuilder, explicit_directory: bool) -> Result<()> {
    if let Some(home) = crate::storage::ShellHome::load()?.directory()? {
        command.env("HOME", &home);
        #[cfg(windows)]
        command.env("USERPROFILE", &home);
        if !explicit_directory {
            command.cwd(&home);
        }
    }
    Ok(())
}

pub(crate) fn sanitize_bracketed_paste(text: &str) -> String {
    let stripped = text
        .replace("\x1b[201~", "")
        .replace("\u{009b}201~", "");
    stripped
        .chars()
        .filter(|&ch| ch != '\x1b' && !matches!(ch, '\u{0080}'..='\u{009F}'))
        .collect()
}

impl quasar_base::AiTerminal for Terminal {
    fn tab_id(&self) -> u64 {
        self.id
    }

    fn is_ended(&self) -> bool {
        self.ended
    }

    fn ssh_permission_identity(&self) -> Option<String> {
        if self.ended {
            return None;
        }
        match self.workspace_tab()? {
            crate::workspace_tabs::Tab::Ssh(profile) => quasar_base::ssh_permission_identity_parts(
                &profile.user,
                &profile.host,
                profile.port,
                &profile,
            ),
            _ => None,
        }
    }

    fn input_revision(&self) -> u64 {
        self.input_revision()
    }

    fn ai_shell_ready(&self) -> bool {
        self.ai_shell_ready()
    }

    fn screen_revision(&self) -> u64 {
        self.revision()
    }

    fn screen_contents(&self) -> String {
        self.parser.screen().contents()
    }

    fn write_bytes(&mut self, bytes: &[u8]) -> Result<()> {
        self.write(bytes)
    }

    fn is_scrolled_up(&self) -> bool {
        self.parser.screen().scrollback() != 0
    }

    fn scroll_to_bottom(&mut self) {
        if self.parser.screen().scrollback() != 0 {
            self.parser.screen_mut().set_scrollback(0);
            self.revision = self.revision.wrapping_add(1);
        }
    }

    fn is_alternate_screen(&self) -> bool {
        self.parser.screen().alternate_screen()
    }

    fn is_cursor_hidden(&self) -> bool {
        self.parser.screen().hide_cursor()
    }
}


