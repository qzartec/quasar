use std::fs::OpenOptions;
#[cfg(any(windows, test))]
use std::io::Cursor;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, SystemTime};

use anyhow::{bail, ensure, Result};

pub const MAX_INTAKE_PNG_BYTES: usize = 32 * 1024 * 1024;
#[cfg(any(windows, test))]
const MAX_INTAKE_DIB_BYTES: usize = 64 * 1024 * 1024;
const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
pub const LOCAL_CLEANUP_AGE: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellPathStyle {
    Posix,
    Wsl,
    PowerShell,
    Cmd,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipboardIntake {
    PngImage(Vec<u8>),
    FilePaths(Vec<PathBuf>),
}

pub fn escape_path_for_shell(path: &str, style: ShellPathStyle) -> String {
    match style {
        ShellPathStyle::Posix => escape_posix_single_quoted(path),
        ShellPathStyle::Wsl => {
            let translated = translate_path_to_wsl(path);
            escape_posix_single_quoted(&translated)
        }
        ShellPathStyle::PowerShell => escape_powershell_single_quoted(path),
        ShellPathStyle::Cmd => escape_cmd_path(path),
    }
}

fn escape_posix_single_quoted(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for ch in value.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

fn escape_powershell_single_quoted(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for ch in value.chars() {
        if ch == '\'' {
            out.push_str("''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

fn escape_cmd_path(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '\0' | '\r' | '\n' => {}
            '"' => out.push_str("\"\""),
            '%' => out.push_str("\"^%\""),
            '!' => out.push_str("\"^!\""),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

pub fn translate_path_to_wsl(path: &str) -> String {
    let trimmed = path.strip_prefix(r"\\?\").unwrap_or(path);
    let lower = trimmed.to_ascii_lowercase();

    for prefix in [r"\\wsl.localhost\", r"\\wsl$\", "//wsl.localhost/", "//wsl$/"] {
        if lower.starts_with(prefix) {
            let rest = &trimmed[prefix.len()..];
            let after_distro = match rest.find(['\\', '/']) {
                Some(idx) => &rest[idx + 1..],
                None => "",
            };
            let normalized = after_distro.replace('\\', "/");
            let stripped = normalized.trim_start_matches('/');
            return if stripped.is_empty() {
                "/".to_string()
            } else {
                format!("/{stripped}")
            };
        }
    }

    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes.len() == 2 || bytes[2] == b'\\' || bytes[2] == b'/')
    {
        let drive = (bytes[0] as char).to_ascii_lowercase();
        let rest = if bytes.len() > 2 {
            trimmed[2..].replace('\\', "/")
        } else {
            String::new()
        };
        let rest_trimmed = rest.trim_start_matches('/');
        return if rest_trimmed.is_empty() {
            format!("/mnt/{drive}/")
        } else {
            format!("/mnt/{drive}/{rest_trimmed}")
        };
    }

    trimmed.to_string()
}

pub fn is_valid_png(bytes: &[u8]) -> bool {
    bytes.len() >= PNG_MAGIC.len()
        && bytes.len() <= MAX_INTAKE_PNG_BYTES
        && &bytes[..PNG_MAGIC.len()] == PNG_MAGIC
}

#[cfg(any(windows, test))]
pub fn dib_to_png(dib: &[u8]) -> Result<Vec<u8>> {
    ensure!(dib.len() >= 40, "DIB payload too small");
    ensure!(dib.len() <= MAX_INTAKE_DIB_BYTES, "DIB payload exceeds limit");

    let header_size = u32::from_le_bytes([dib[0], dib[1], dib[2], dib[3]]);
    ensure!(header_size >= 40, "unsupported DIB header size");
    ensure!(
        (header_size as usize) <= dib.len(),
        "DIB header larger than payload"
    );

    let bit_count = u16::from_le_bytes([dib[14], dib[15]]);
    let compression = u32::from_le_bytes([dib[16], dib[17], dib[18], dib[19]]);
    let clr_used = u32::from_le_bytes([dib[32], dib[33], dib[34], dib[35]]);

    let extra_bytes: u32 = if header_size == 40 && compression == 3 {
        12
    } else if header_size == 40 && compression == 6 {
        16
    } else if clr_used > 0 {
        clr_used.saturating_mul(4)
    } else if bit_count <= 8 {
        (1u32 << bit_count).saturating_mul(4)
    } else {
        0
    };

    let pixel_offset = 14u32
        .saturating_add(header_size)
        .saturating_add(extra_bytes);
    let file_size = u32::try_from(14usize.saturating_add(dib.len()))
        .map_err(|_| anyhow::anyhow!("BMP size overflow"))?;

    let mut bmp = Vec::with_capacity(14 + dib.len());
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&file_size.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&pixel_offset.to_le_bytes());
    bmp.extend_from_slice(dib);

    let decoded = image::load_from_memory_with_format(&bmp, image::ImageFormat::Bmp)?;
    let mut png = Vec::new();
    decoded.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)?;
    ensure!(
        is_valid_png(&png),
        "encoded PNG exceeds maximum allowed size"
    );
    Ok(png)
}

fn sanitize_stem(hint: &str) -> String {
    let cleaned: String = hint
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(64)
        .collect();
    if cleaned.is_empty() {
        "clipboard-image".to_string()
    } else {
        cleaned
    }
}

pub fn save_png_exclusive(dir: &Path, filename_hint: &str, png_bytes: &[u8]) -> Result<PathBuf> {
    ensure!(!png_bytes.is_empty(), "empty PNG payload");
    ensure!(
        png_bytes.len() <= MAX_INTAKE_PNG_BYTES,
        "PNG payload exceeds 32 MiB limit"
    );
    ensure!(
        png_bytes.starts_with(PNG_MAGIC),
        "invalid PNG signature"
    );

    std::fs::create_dir_all(dir)?;
    let stem = sanitize_stem(filename_hint);

    for attempt in 0u32..10_000 {
        let candidate = if attempt == 0 {
            dir.join(format!("{stem}.png"))
        } else {
            dir.join(format!("{stem}-{attempt}.png"))
        };
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(mut file) => {
                file.write_all(png_bytes)?;
                file.flush()?;
                return Ok(candidate);
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err.into()),
        }
    }
    bail!("could not allocate unique PNG filename")
}



pub fn cleanup_expired_intake_files(dir: &Path, max_age: Duration, now: SystemTime) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let is_png = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("png"));
        if !is_png {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let Ok(modified) = meta.modified() else {
            continue;
        };
        let Ok(age) = now.duration_since(modified) else {
            continue;
        };
        if age > max_age && std::fs::remove_file(&path).is_ok() {
            removed = removed.saturating_add(1);
        }
    }
    removed
}

pub fn cleanup_local_intake(dir: &Path) -> usize {
    cleanup_expired_intake_files(dir, LOCAL_CLEANUP_AGE, SystemTime::now())
}



#[cfg(not(windows))]
pub fn parse_uri_list(raw: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Ok(parsed) = url::Url::parse(trimmed) {
            if parsed.scheme() == "file" {
                if let Ok(path) = parsed.to_file_path() {
                    paths.push(path);
                }
            }
        }
    }
    paths
}

#[cfg(any(windows, test))]
pub fn parse_hdrop_bytes(bytes: &[u8]) -> Vec<PathBuf> {
    if bytes.len() < 20 {
        return Vec::new();
    }
    let offset = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    let is_wide = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]) != 0;
    if offset < 20 || offset >= bytes.len() {
        return Vec::new();
    }
    let tail = &bytes[offset..];
    let mut paths = Vec::new();
    if is_wide {
        let mut units = Vec::new();
        for chunk in tail.chunks_exact(2) {
            let unit = u16::from_le_bytes([chunk[0], chunk[1]]);
            if unit == 0 {
                if units.is_empty() {
                    break;
                }
                #[cfg(windows)]
                {
                    use std::os::windows::ffi::OsStringExt;
                    paths.push(PathBuf::from(std::ffi::OsString::from_wide(&units)));
                }
                #[cfg(not(windows))]
                {
                    paths.push(PathBuf::from(String::from_utf16_lossy(&units)));
                }
                units.clear();
            } else {
                units.push(unit);
            }
        }
    } else {
        for part in tail.split(|&b| b == 0) {
            if part.is_empty() {
                break;
            }
            paths.push(PathBuf::from(String::from_utf8_lossy(part).into_owned()));
        }
    }
    paths
}

pub struct PendingClipboardIntake {
    rx: mpsc::Receiver<Option<ClipboardIntake>>,
}

impl PendingClipboardIntake {
    pub fn try_take(&mut self) -> Option<Option<ClipboardIntake>> {
        match self.rx.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(None),
        }
    }
}

pub fn spawn_probe_clipboard_intake(ctx: Option<eframe::egui::Context>) -> PendingClipboardIntake {
    let (tx, rx) = mpsc::channel();
    let _ = std::thread::Builder::new()
        .name("clipboard-intake".into())
        .spawn(move || {
            let result = probe_clipboard_intake();
            let _ = tx.send(result);
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        });
    PendingClipboardIntake { rx }
}

pub fn spawn_save_png_exclusive(
    dir: PathBuf,
    filename_hint: String,
    png_bytes: Vec<u8>,
    ctx: Option<eframe::egui::Context>,
) -> mpsc::Receiver<Result<PathBuf>> {
    let (tx, rx) = mpsc::channel();
    let _ = std::thread::Builder::new()
        .name("intake-save-png".into())
        .spawn(move || {
            let result = save_png_exclusive(&dir, &filename_hint, &png_bytes);
            let _ = tx.send(result);
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        });
    rx
}

pub fn spawn_cleanup_local_intake(dir: PathBuf) {
    let _ = std::thread::Builder::new()
        .name("intake-cleanup".into())
        .spawn(move || {
            let _ = cleanup_local_intake(&dir);
        });
}

#[cfg(any(not(windows), test))]
pub fn should_fallback_to_x11(
    has_wayland_display: bool,
    has_x11_display: bool,
    wayland_tool_available: bool,
) -> bool {
    if !has_x11_display {
        return false;
    }
    if !has_wayland_display {
        return true;
    }
    !wayland_tool_available
}

pub fn probe_clipboard_intake() -> Option<ClipboardIntake> {
    #[cfg(windows)]
    {
        windows_clipboard::probe()
    }
    #[cfg(not(windows))]
    {
        linux_clipboard::probe()
    }
}

#[cfg(windows)]
mod windows_clipboard {
    use super::*;
    use std::ptr;
    use windows_sys::Win32::System::{
        DataExchange::{
            CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
            RegisterClipboardFormatW,
        },
        Memory::{GlobalLock, GlobalSize, GlobalUnlock},
    };

    const CF_DIB: u32 = 8;
    const CF_HDROP: u32 = 15;
    const CF_DIBV5: u32 = 17;

    struct ClipboardGuard;

    impl ClipboardGuard {
        fn open() -> Option<Self> {
            for attempt in 0..8 {
                // SAFETY: Passing null HWND opens the clipboard for reading by the current task.
                if unsafe { OpenClipboard(ptr::null_mut()) } != 0 {
                    return Some(Self);
                }
                if attempt + 1 < 8 {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            None
        }
    }

    impl Drop for ClipboardGuard {
        fn drop(&mut self) {
            // SAFETY: ClipboardGuard is only constructed after OpenClipboard succeeds.
            unsafe { CloseClipboard() };
        }
    }

    fn read_clipboard_bytes(format: u32, max_bytes: usize) -> Option<Vec<u8>> {
        // SAFETY: Called while ClipboardGuard holds the clipboard open.
        if unsafe { IsClipboardFormatAvailable(format) } == 0 {
            return None;
        }
        // SAFETY: Called while ClipboardGuard holds the clipboard open for an available format.
        let handle = unsafe { GetClipboardData(format) };
        if handle.is_null() {
            return None;
        }
        // SAFETY: handle is a valid global memory object returned by GetClipboardData.
        let size = unsafe { GlobalSize(handle) };
        if size == 0 || size > max_bytes {
            return None;
        }
        // SAFETY: handle is a valid global memory object returned by GetClipboardData.
        let ptr_data = unsafe { GlobalLock(handle) }.cast::<u8>();
        if ptr_data.is_null() {
            return None;
        }
        // SAFETY: GlobalLock succeeded and GlobalSize reported `size` readable bytes.
        let slice = unsafe { std::slice::from_raw_parts(ptr_data, size) };
        let copied = slice.to_vec();
        // SAFETY: Balances the successful GlobalLock call above.
        unsafe { GlobalUnlock(handle) };
        Some(copied)
    }

    fn register_png_format() -> Option<u32> {
        let wide: Vec<u16> = "PNG".encode_utf16().chain([0]).collect();
        // SAFETY: `wide` is NUL-terminated UTF-16.
        let fmt = unsafe { RegisterClipboardFormatW(wide.as_ptr()) };
        (fmt != 0).then_some(fmt)
    }

    pub(super) fn probe() -> Option<ClipboardIntake> {
        let _guard = ClipboardGuard::open()?;

        if let Some(png_fmt) = register_png_format() {
            if let Some(bytes) = read_clipboard_bytes(png_fmt, MAX_INTAKE_PNG_BYTES) {
                if is_valid_png(&bytes) {
                    return Some(ClipboardIntake::PngImage(bytes));
                }
            }
        }

        for dib_fmt in [CF_DIBV5, CF_DIB] {
            if let Some(dib_bytes) = read_clipboard_bytes(dib_fmt, MAX_INTAKE_DIB_BYTES) {
                if let Ok(png) = dib_to_png(&dib_bytes) {
                    return Some(ClipboardIntake::PngImage(png));
                }
            }
        }

        if let Some(hdrop_bytes) = read_clipboard_bytes(CF_HDROP, 4 * 1024 * 1024) {
            let paths = parse_hdrop_bytes(&hdrop_bytes);
            if !paths.is_empty() {
                return Some(ClipboardIntake::FilePaths(paths));
            }
        }

        None
    }
}

#[cfg(not(windows))]
mod linux_clipboard {
    use super::*;
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::Instant;

    const CLIPBOARD_CMD_TIMEOUT: Duration = Duration::from_millis(1500);

    enum CommandOutcome {
        Success(Vec<u8>),
        Failed,
        NotFound,
    }

    fn run_command_stdout_bounded(
        program: &str,
        args: &[&str],
        max_bytes: usize,
    ) -> CommandOutcome {
        let mut child = match Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => child,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return CommandOutcome::NotFound;
            }
            Err(_) => return CommandOutcome::Failed,
        };

        let stdout = child.stdout.take();
        let reader = std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(out) = stdout {
                let _ = out.take((max_bytes as u64).saturating_add(1)).read_to_end(&mut buf);
            }
            buf
        });

        let deadline = Instant::now() + CLIPBOARD_CMD_TIMEOUT;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        break None;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break None,
            }
        };

        let bytes = reader.join().unwrap_or_default();
        match status {
            Some(st) if st.success() && bytes.len() <= max_bytes => CommandOutcome::Success(bytes),
            _ => CommandOutcome::Failed,
        }
    }

    enum WaylandProbe {
        Found(ClipboardIntake),
        EmptyOrText,
        Unavailable,
    }

    fn probe_wayland() -> WaylandProbe {
        let types_raw = match run_command_stdout_bounded("wl-paste", &["--list-types"], 64 * 1024) {
            CommandOutcome::Success(bytes) => bytes,
            CommandOutcome::NotFound => return WaylandProbe::Unavailable,
            CommandOutcome::Failed => return WaylandProbe::EmptyOrText,
        };
        let types_text = String::from_utf8_lossy(&types_raw);
        let has_png = types_text.lines().any(|l| l.trim() == "image/png");
        if has_png {
            if let CommandOutcome::Success(bytes) =
                run_command_stdout_bounded("wl-paste", &["--type", "image/png"], MAX_INTAKE_PNG_BYTES)
            {
                if is_valid_png(&bytes) {
                    return WaylandProbe::Found(ClipboardIntake::PngImage(bytes));
                }
            }
        }
        let has_uri = types_text.lines().any(|l| l.trim() == "text/uri-list");
        if has_uri {
            if let CommandOutcome::Success(bytes) =
                run_command_stdout_bounded("wl-paste", &["--type", "text/uri-list"], 4 * 1024 * 1024)
            {
                let paths = parse_uri_list(&String::from_utf8_lossy(&bytes));
                if !paths.is_empty() {
                    return WaylandProbe::Found(ClipboardIntake::FilePaths(paths));
                }
            }
        }
        WaylandProbe::EmptyOrText
    }

    fn probe_x11() -> Option<ClipboardIntake> {
        let CommandOutcome::Success(targets_raw) = run_command_stdout_bounded(
            "xclip",
            &["-selection", "clipboard", "-t", "TARGETS", "-o"],
            64 * 1024,
        ) else {
            return None;
        };
        let targets_text = String::from_utf8_lossy(&targets_raw);
        if targets_text.lines().any(|l| l.trim() == "image/png") {
            if let CommandOutcome::Success(bytes) = run_command_stdout_bounded(
                "xclip",
                &["-selection", "clipboard", "-t", "image/png", "-o"],
                MAX_INTAKE_PNG_BYTES,
            ) {
                if is_valid_png(&bytes) {
                    return Some(ClipboardIntake::PngImage(bytes));
                }
            }
        }
        if targets_text.lines().any(|l| l.trim() == "text/uri-list") {
            if let CommandOutcome::Success(bytes) = run_command_stdout_bounded(
                "xclip",
                &["-selection", "clipboard", "-t", "text/uri-list", "-o"],
                4 * 1024 * 1024,
            ) {
                let paths = parse_uri_list(&String::from_utf8_lossy(&bytes));
                if !paths.is_empty() {
                    return Some(ClipboardIntake::FilePaths(paths));
                }
            }
        }
        None
    }

    pub(super) fn probe() -> Option<ClipboardIntake> {
        let has_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
        let has_x11 = std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty());
        let wayland_available = if has_wayland {
            match probe_wayland() {
                WaylandProbe::Found(found) => return Some(found),
                WaylandProbe::EmptyOrText => true,
                WaylandProbe::Unavailable => false,
            }
        } else {
            false
        };
        if should_fallback_to_x11(has_wayland, has_x11, wayland_available) {
            probe_x11()
        } else {
            None
        }
    }
}


