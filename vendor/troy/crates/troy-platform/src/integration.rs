use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
#[cfg(not(windows))]
use std::time::Duration;

use troy_model::MotionPreset;

use crate::safety::TargetOs;
use crate::storage_ops::is_cloud_placeholder_metadata;

pub const MAX_TEXT_PREVIEW_BYTES: usize = 16 * 1024;
#[cfg(not(windows))]
const CHILD_WAIT_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileManagerCommandSpec {
    pub program: String,
    pub args: Vec<String>,
}

fn is_windows_style_path_bytes(bytes: &[u8]) -> bool {
    (bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\')
        || (bytes.len() >= 2 && bytes[0] == b'\\' && bytes[1] == b'\\')
}

#[must_use]
pub fn percent_encode_file_uri(path: &Path) -> String {
    let raw_bytes: Vec<u8> = {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            path.as_os_str().as_bytes().to_vec()
        }
        #[cfg(not(unix))]
        {
            path.to_string_lossy().as_bytes().to_vec()
        }
    };

    let convert_backslash = is_windows_style_path_bytes(&raw_bytes);
    let mut out = String::from("file://");
    if !raw_bytes.starts_with(b"/") && !(convert_backslash && raw_bytes.starts_with(b"\\\\")) {
        out.push('/');
    }
    for &raw_byte in &raw_bytes {
        let byte = if convert_backslash && raw_byte == b'\\' {
            b'/'
        } else {
            raw_byte
        };
        let keep = byte.is_ascii_alphanumeric()
            || matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~' | b':');
        if keep {
            out.push(byte as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{byte:02X}");
        }
    }
    out
}

#[must_use]
pub fn build_reveal_command(path: &Path, os: TargetOs) -> FileManagerCommandSpec {
    match os {
        TargetOs::Windows => {
            let cleaned = troy_model::path_norm::strip_windows_verbatim_prefix(&path.to_string_lossy())
                .unwrap_or_else(|_| path.to_string_lossy().into_owned());
            FileManagerCommandSpec {
                program: "explorer.exe".to_string(),
                args: vec!["/select,".to_string(), cleaned],
            }
        }
        TargetOs::Linux => {
            let uri = percent_encode_file_uri(path);
            FileManagerCommandSpec {
                program: "dbus-send".to_string(),
                args: vec![
                    "--session".to_string(),
                    "--dest=org.freedesktop.FileManager1".to_string(),
                    "--type=method_call".to_string(),
                    "/org/freedesktop/FileManager1".to_string(),
                    "org.freedesktop.FileManager1.ShowItems".to_string(),
                    format!("array:string:{uri}"),
                    "string:".to_string(),
                ],
            }
        }
    }
}

pub trait FileManagerBridge: Send + Sync {
    fn reveal_in_file_manager(&self, path: &Path) -> Result<(), String>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct OsFileManagerBridge;

impl FileManagerBridge for OsFileManagerBridge {
    fn reveal_in_file_manager(&self, path: &Path) -> Result<(), String> {
        #[cfg(windows)]
        {
            if reveal_windows_shell_api(path).is_ok() {
                return Ok(());
            }
            let spec = build_reveal_command(path, TargetOs::Windows);
            Command::new(&spec.program)
                .args(&spec.args)
                .spawn()
                .map(|_| ())
                .map_err(|e| format!("failed to launch {}: {e}", spec.program))
        }
        #[cfg(not(windows))]
        {
            let spec = build_reveal_command(path, TargetOs::Linux);
            let mut child = Command::new(&spec.program)
                .args(&spec.args)
                .spawn()
                .map_err(|e| format!("failed to launch {}: {e}", spec.program))?;
            wait_child_with_timeout(&mut child, CHILD_WAIT_TIMEOUT)
                .map_err(|e| format!("{} failed: {e}", spec.program))
        }
    }
}

#[cfg(windows)]
fn reveal_windows_shell_api(path: &Path) -> Result<(), String> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    const COINIT_APARTMENTTHREADED: u32 = 0x2;
    const COINIT_DISABLE_OLE1DDE: u32 = 0x4;

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(pv_reserved: *mut c_void, dw_co_init: u32) -> i32;
        fn CoUninitialize();
    }

    #[link(name = "shell32")]
    extern "system" {
        fn ILCreateFromPathW(psz_path: *const u16) -> *mut c_void;
        fn ILFree(pidl: *mut c_void);
        fn SHOpenFolderAndSelectItems(
            pidl_folder: *const c_void,
            cidl: u32,
            apidl: *const *const c_void,
            dw_flags: u32,
        ) -> i32;
    }

    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    struct PidlGuard(*mut c_void);
    impl Drop for PidlGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { ILFree(self.0) };
            }
        }
    }

    let cleaned = troy_model::path_norm::strip_windows_verbatim_prefix(&path.to_string_lossy())
        .unwrap_or_else(|_| path.to_string_lossy().into_owned());
    let wide: Vec<u16> = Path::new(&cleaned)
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let hr_init = unsafe {
        CoInitializeEx(
            ptr::null_mut(),
            COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE,
        )
    };
    let _com = ComGuard(hr_init == 0 || hr_init == 1);

    let pidl = unsafe { ILCreateFromPathW(wide.as_ptr()) };
    if pidl.is_null() {
        return Err("ILCreateFromPathW returned null".to_string());
    }
    let _pidl_guard = PidlGuard(pidl);

    let hr = unsafe { SHOpenFolderAndSelectItems(pidl, 0, ptr::null(), 0) };
    if hr >= 0 {
        Ok(())
    } else {
        Err(format!("SHOpenFolderAndSelectItems failed: 0x{:08X}", hr as u32))
    }
}

#[cfg(not(windows))]
fn wait_child_with_timeout(
    child: &mut std::process::Child,
    timeout: Duration,
) -> Result<(), String> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    return Ok(());
                }
                return Err(format!("exited with status {status}"));
            }
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("timed out waiting for child process".to_string());
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

#[derive(Debug, Default)]
pub struct MockFileManagerBridge {
    revealed: Mutex<Vec<PathBuf>>,
    forced_error: Mutex<Option<String>>,
}

impl MockFileManagerBridge {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_error(&self, message: impl Into<String>) {
        if let Ok(mut err) = self.forced_error.lock() {
            *err = Some(message.into());
        }
    }

    #[must_use]
    pub fn revealed_paths(&self) -> Vec<PathBuf> {
        self.revealed.lock().map(|v| v.clone()).unwrap_or_default()
    }
}

impl FileManagerBridge for MockFileManagerBridge {
    fn reveal_in_file_manager(&self, path: &Path) -> Result<(), String> {
        if let Ok(err) = self.forced_error.lock() {
            if let Some(msg) = err.as_ref() {
                return Err(msg.clone());
            }
        }
        if let Ok(mut list) = self.revealed.lock() {
            list.push(path.to_path_buf());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewKind {
    TextSnippet(String),
    ImageInfo {
        width: u32,
        height: u32,
        format: String,
    },
    MetadataOnly,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewContent {
    pub path: PathBuf,
    pub title: String,
    pub size_bytes: u64,
    pub mime_hint: String,
    pub kind: PreviewKind,
}

pub trait PreviewProvider: Send + Sync {
    fn load_preview(&self, path: &Path) -> Result<PreviewContent, String>;
}

#[must_use]
pub fn parse_png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    const SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 24 || &bytes[..8] != SIG || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    Some((w, h))
}

#[must_use]
pub fn parse_gif_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 10 || (&bytes[..6] != b"GIF87a" && &bytes[..6] != b"GIF89a") {
        return None;
    }
    let w = u32::from(u16::from_le_bytes([bytes[6], bytes[7]]));
    let h = u32::from(u16::from_le_bytes([bytes[8], bytes[9]]));
    Some((w, h))
}

#[must_use]
pub fn parse_webp_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 16 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return None;
    }
    match &bytes[12..16] {
        b"VP8X" if bytes.len() >= 30 => {
            let w = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], 0]) + 1;
            let h = u32::from_le_bytes([bytes[27], bytes[28], bytes[29], 0]) + 1;
            Some((w, h))
        }
        b"VP8L" if bytes.len() >= 25 && bytes[20] == 0x2F => {
            let b0 = u32::from(bytes[21]);
            let b1 = u32::from(bytes[22]);
            let b2 = u32::from(bytes[23]);
            let b3 = u32::from(bytes[24]);
            let w = 1 + (((b1 & 0x3F) << 8) | b0);
            let h = 1 + (((b3 & 0x0F) << 10) | (b2 << 2) | ((b1 & 0xC0) >> 6));
            Some((w, h))
        }
        b"VP8 " if bytes.len() >= 30 && bytes[23..26] == [0x9D, 0x01, 0x2A] => {
            let w = u32::from(u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3FFF);
            let h = u32::from(u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3FFF);
            Some((w, h))
        }
        _ => None,
    }
}

#[must_use]
pub fn parse_jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }
    let mut i = 2;
    while i + 1 < bytes.len() {
        if bytes[i] != 0xFF {
            i += 1;
            continue;
        }
        let marker = bytes[i + 1];
        i += 2;
        if marker == 0xFF {
            i -= 1;
            continue;
        }
        if matches!(marker, 0xD8 | 0xD9 | 0x01 | 0xD0..=0xD7) {
            continue;
        }
        if i + 2 > bytes.len() {
            return None;
        }
        let seg_len = usize::from(u16::from_be_bytes([bytes[i], bytes[i + 1]]));
        if seg_len < 2 || i + seg_len > bytes.len() {
            return None;
        }
        if matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        ) && seg_len >= 7
        {
            let h = u32::from(u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]));
            let w = u32::from(u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]));
            return Some((w, h));
        }
        i += seg_len;
    }
    None
}

#[must_use]
pub fn detect_image_info(bytes: &[u8]) -> Option<(u32, u32, &'static str)> {
    if let Some((w, h)) = parse_png_dimensions(bytes) {
        return Some((w, h, "PNG"));
    }
    if let Some((w, h)) = parse_gif_dimensions(bytes) {
        return Some((w, h, "GIF"));
    }
    if let Some((w, h)) = parse_webp_dimensions(bytes) {
        return Some((w, h, "WEBP"));
    }
    if let Some((w, h)) = parse_jpeg_dimensions(bytes) {
        return Some((w, h, "JPEG"));
    }
    None
}

#[derive(Debug, Default, Clone, Copy)]
pub struct OsPreviewProvider;

fn cloud_placeholder_preview(path: &Path, title: String, size_bytes: u64) -> PreviewContent {
    PreviewContent {
        path: path.to_path_buf(),
        title,
        size_bytes,
        mime_hint: "application/x-cloud-placeholder".to_string(),
        kind: PreviewKind::MetadataOnly,
    }
}

impl PreviewProvider for OsPreviewProvider {
    fn load_preview(&self, path: &Path) -> Result<PreviewContent, String> {
        let sym_meta = std::fs::symlink_metadata(path)
            .map_err(|e| format!("cannot stat {}: {e}", path.display()))?;
        let title = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());

        if is_cloud_placeholder_metadata(&sym_meta) {
            return Ok(cloud_placeholder_preview(path, title, sym_meta.len()));
        }

        let meta = if sym_meta.file_type().is_symlink() {
            std::fs::metadata(path).map_err(|e| format!("cannot stat {}: {e}", path.display()))?
        } else {
            sym_meta
        };
        let size_bytes = meta.len();

        if meta.is_dir() {
            return Ok(PreviewContent {
                path: path.to_path_buf(),
                title,
                size_bytes: 0,
                mime_hint: "inode/directory".to_string(),
                kind: PreviewKind::MetadataOnly,
            });
        }

        if is_cloud_placeholder_metadata(&meta) {
            return Ok(cloud_placeholder_preview(path, title, size_bytes));
        }

        if !meta.file_type().is_file() {
            return Ok(PreviewContent {
                path: path.to_path_buf(),
                title,
                size_bytes: 0,
                mime_hint: "inode/special".to_string(),
                kind: PreviewKind::MetadataOnly,
            });
        }

        let mut file = std::fs::File::open(path)
            .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
        let mut buf = vec![0u8; MAX_TEXT_PREVIEW_BYTES];
        let mut filled = 0usize;
        while filled < buf.len() {
            match file.read(&mut buf[filled..]) {
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
            }
        }
        buf.truncate(filled);

        if let Some((width, height, format)) = detect_image_info(&buf) {
            return Ok(PreviewContent {
                path: path.to_path_buf(),
                title,
                size_bytes,
                mime_hint: format!("image/{}", format.to_ascii_lowercase()),
                kind: PreviewKind::ImageInfo {
                    width,
                    height,
                    format: format.to_string(),
                },
            });
        }

        if !buf.contains(&0) {
            let valid_utf8 = match std::str::from_utf8(&buf) {
                Ok(text) => Some(text),
                Err(err) if err.error_len().is_none() => {
                    std::str::from_utf8(&buf[..err.valid_up_to()]).ok()
                }
                Err(_) => None,
            };
            if let Some(text) = valid_utf8 {
                return Ok(PreviewContent {
                    path: path.to_path_buf(),
                    title,
                    size_bytes,
                    mime_hint: "text/plain".to_string(),
                    kind: PreviewKind::TextSnippet(text.to_string()),
                });
            }
        }

        Ok(PreviewContent {
            path: path.to_path_buf(),
            title,
            size_bytes,
            mime_hint: "application/octet-stream".to_string(),
            kind: PreviewKind::MetadataOnly,
        })
    }
}

#[derive(Debug, Clone)]
pub struct MockPreviewProvider {
    result: Result<PreviewContent, String>,
}

impl MockPreviewProvider {
    #[must_use]
    pub fn with_content(content: PreviewContent) -> Self {
        Self {
            result: Ok(content),
        }
    }

    #[must_use]
    pub fn failing(error: impl Into<String>) -> Self {
        Self {
            result: Err(error.into()),
        }
    }
}

impl PreviewProvider for MockPreviewProvider {
    fn load_preview(&self, _path: &Path) -> Result<PreviewContent, String> {
        self.result.clone()
    }
}

pub trait MotionPreferencesProvider: Send + Sync {
    fn prefers_reduced_motion(&self) -> bool;

    fn is_on_battery(&self) -> bool;

    fn detect_preset(&self) -> MotionPreset {
        if self.prefers_reduced_motion() {
            MotionPreset::Reduced
        } else if self.is_on_battery() {
            MotionPreset::Eco
        } else {
            MotionPreset::FullMotion
        }
    }
}

#[must_use]
pub fn parse_gnome_enable_animations(output: &str) -> Option<bool> {
    match output.trim() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

#[must_use]
pub fn parse_power_supply_online(contents: &str) -> Option<bool> {
    match contents.trim() {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct OsMotionPreferencesProvider;

impl MotionPreferencesProvider for OsMotionPreferencesProvider {
    fn prefers_reduced_motion(&self) -> bool {
        os_prefers_reduced_motion()
    }

    fn is_on_battery(&self) -> bool {
        os_is_on_battery()
    }
}

#[cfg(windows)]
fn os_prefers_reduced_motion() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION,
    };
    let mut enabled: i32 = 1;
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            (&mut enabled as *mut i32).cast(),
            0,
        )
    };
    ok != 0 && enabled == 0
}

#[cfg(windows)]
fn os_is_on_battery() -> bool {
    #[repr(C)]
    struct SystemPowerStatus {
        ac_line_status: u8,
        battery_flag: u8,
        battery_life_percent: u8,
        system_status_flag: u8,
        battery_life_time: u32,
        battery_full_life_time: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetSystemPowerStatus(lp_system_power_status: *mut SystemPowerStatus) -> i32;
    }

    let mut status = SystemPowerStatus {
        ac_line_status: 255,
        battery_flag: 0,
        battery_life_percent: 255,
        system_status_flag: 0,
        battery_life_time: u32::MAX,
        battery_full_life_time: u32::MAX,
    };
    let ok = unsafe { GetSystemPowerStatus(&mut status) };
    ok != 0 && status.ac_line_status == 0
}

#[cfg(not(windows))]
fn os_prefers_reduced_motion() -> bool {
    use std::process::Stdio;
    let Ok(mut child) = Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "enable-animations"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    if wait_child_with_timeout(&mut child, CHILD_WAIT_TIMEOUT).is_err() {
        return false;
    }
    let Some(mut stdout) = child.stdout.take() else {
        return false;
    };
    let mut text = String::new();
    let _ = stdout.read_to_string(&mut text);
    matches!(parse_gnome_enable_animations(&text), Some(false))
}

#[cfg(not(windows))]
fn os_is_on_battery() -> bool {
    let Ok(entries) = std::fs::read_dir("/sys/class/power_supply") else {
        return false;
    };
    let mut saw_ac = false;
    let mut any_online = false;
    for entry in entries.flatten() {
        let online_path = entry.path().join("online");
        if let Ok(contents) = std::fs::read_to_string(online_path) {
            saw_ac = true;
            if parse_power_supply_online(&contents) == Some(true) {
                any_online = true;
            }
        }
    }
    saw_ac && !any_online
}

#[derive(Debug, Clone, Copy, Default)]
pub struct MockMotionPreferencesProvider {
    pub reduced_motion: bool,
    pub on_battery: bool,
}

impl MockMotionPreferencesProvider {
    #[must_use]
    pub const fn new(reduced_motion: bool, on_battery: bool) -> Self {
        Self {
            reduced_motion,
            on_battery,
        }
    }
}

impl MotionPreferencesProvider for MockMotionPreferencesProvider {
    fn prefers_reduced_motion(&self) -> bool {
        self.reduced_motion
    }

    fn is_on_battery(&self) -> bool {
        self.on_battery
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn reveal_command_builders_and_uri_encoding_preserve_posix_backslash() {
        let win = build_reveal_command(Path::new(r"\\?\C:\My Docs\a,b.txt"), TargetOs::Windows);
        assert_eq!(win.program, "explorer.exe");
        assert_eq!(win.args, vec!["/select,", r"C:\My Docs\a,b.txt"]);

        let linux = build_reveal_command(Path::new("/home/alice/My File.iso"), TargetOs::Linux);
        assert_eq!(linux.program, "dbus-send");
        assert!(linux
            .args
            .iter()
            .any(|a| a == "array:string:file:///home/alice/My%20File.iso"));

        assert_eq!(
            percent_encode_file_uri(Path::new(r"C:\a b\c.txt")),
            "file:///C:/a%20b/c.txt"
        );
        assert_eq!(
            percent_encode_file_uri(Path::new(r"/home/alice/a\b.txt")),
            "file:///home/alice/a%5Cb.txt"
        );
    }

    #[test]
    fn mock_file_manager_bridge_records_and_errors() {
        let bridge = MockFileManagerBridge::new();
        let p = PathBuf::from("/tmp/hello.txt");
        bridge.reveal_in_file_manager(&p).unwrap();
        assert_eq!(bridge.revealed_paths(), vec![p.clone()]);

        bridge.set_error("no dbus");
        assert_eq!(
            bridge.reveal_in_file_manager(&p).unwrap_err(),
            "no dbus".to_string()
        );
    }

    #[test]
    fn image_header_parsers_cover_all_formats_and_extended_jpeg_sof() {
        let mut png = vec![0u8; 24];
        png[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        png[12..16].copy_from_slice(b"IHDR");
        png[16..20].copy_from_slice(&640u32.to_be_bytes());
        png[20..24].copy_from_slice(&480u32.to_be_bytes());
        assert_eq!(detect_image_info(&png), Some((640, 480, "PNG")));
        assert_eq!(parse_png_dimensions(&[0u8; 4]), None);

        let mut gif = vec![0u8; 10];
        gif[..6].copy_from_slice(b"GIF89a");
        gif[6..8].copy_from_slice(&320u16.to_le_bytes());
        gif[8..10].copy_from_slice(&200u16.to_le_bytes());
        assert_eq!(detect_image_info(&gif), Some((320, 200, "GIF")));
        assert_eq!(parse_gif_dimensions(b"GIF"), None);

        let mut vp8x = vec![0u8; 30];
        vp8x[..4].copy_from_slice(b"RIFF");
        vp8x[8..12].copy_from_slice(b"WEBP");
        vp8x[12..16].copy_from_slice(b"VP8X");
        vp8x[24..27].copy_from_slice(&(799u32.to_le_bytes())[..3]);
        vp8x[27..30].copy_from_slice(&(599u32.to_le_bytes())[..3]);
        assert_eq!(detect_image_info(&vp8x), Some((800, 600, "WEBP")));

        let mut vp8l = vec![0u8; 25];
        vp8l[..4].copy_from_slice(b"RIFF");
        vp8l[8..12].copy_from_slice(b"WEBP");
        vp8l[12..16].copy_from_slice(b"VP8L");
        vp8l[20] = 0x2F;
        let bits: u32 = (100 - 1) | ((50 - 1) << 14);
        vp8l[21..25].copy_from_slice(&bits.to_le_bytes());
        assert_eq!(parse_webp_dimensions(&vp8l), Some((100, 50)));

        let mut vp8 = vec![0u8; 30];
        vp8[..4].copy_from_slice(b"RIFF");
        vp8[8..12].copy_from_slice(b"WEBP");
        vp8[12..16].copy_from_slice(b"VP8 ");
        vp8[23..26].copy_from_slice(&[0x9D, 0x01, 0x2A]);
        vp8[26..28].copy_from_slice(&256u16.to_le_bytes());
        vp8[28..30].copy_from_slice(&128u16.to_le_bytes());
        assert_eq!(parse_webp_dimensions(&vp8), Some((256, 128)));
        assert_eq!(parse_webp_dimensions(b"RIFF0000WEBPXXXX0000"), None);

        for sof in [0xC0u8, 0xC2, 0xC5, 0xC9, 0xCF] {
            let jpeg = [
                0xFF, 0xD8,
                0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00,
                0xFF, sof, 0x00, 0x0B, 0x08,
                0x03, 0x00,
                0x04, 0x00,
                0x03, 0x01, 0x00, 0x00,
            ];
            assert_eq!(detect_image_info(&jpeg), Some((1024, 768, "JPEG")));
        }
        assert_eq!(parse_jpeg_dimensions(&[0xFF, 0xD8]), None);
        assert_eq!(parse_jpeg_dimensions(&[0xFF, 0xD8, 0x00, 0xFF, 0xFF, 0xD9]), None);
        assert_eq!(parse_jpeg_dimensions(&[0xFF, 0xD8, 0xFF, 0xE0, 0x00]), None);
        assert_eq!(parse_jpeg_dimensions(&[0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x01]), None);
        assert_eq!(detect_image_info(b"plain text"), None);
    }

    #[test]
    fn os_preview_provider_handles_text_image_binary_dir_and_missing() {
        let dir = TempDir::new().unwrap();
        let txt = dir.path().join("notes.txt");
        let png_path = dir.path().join("pic.png");
        let bin = dir.path().join("blob.bin");
        let sub = dir.path().join("folder");
        let missing = dir.path().join("nope.txt");

        std::fs::write(&txt, "hello troy").unwrap();
        let mut png = vec![0u8; 24];
        png[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        png[12..16].copy_from_slice(b"IHDR");
        png[16..20].copy_from_slice(&32u32.to_be_bytes());
        png[20..24].copy_from_slice(&16u32.to_be_bytes());
        std::fs::write(&png_path, png).unwrap();
        std::fs::write(&bin, [0u8, 1, 2, 0xFF]).unwrap();
        std::fs::create_dir(&sub).unwrap();

        let provider = OsPreviewProvider;
        let p_txt = provider.load_preview(&txt).unwrap();
        assert_eq!(p_txt.kind, PreviewKind::TextSnippet("hello troy".to_string()));
        assert_eq!(p_txt.mime_hint, "text/plain");

        let utf8_split = dir.path().join("cyrillic_large.txt");
        let mut big_text = String::from("a");
        big_text.push_str(&"Я".repeat(MAX_TEXT_PREVIEW_BYTES));
        std::fs::write(&utf8_split, big_text).unwrap();
        let p_utf8 = provider.load_preview(&utf8_split).unwrap();
        assert_eq!(p_utf8.mime_hint, "text/plain");
        assert!(matches!(p_utf8.kind, PreviewKind::TextSnippet(ref s) if s.starts_with("aЯЯ")));

        let p_img = provider.load_preview(&png_path).unwrap();
        assert_eq!(
            p_img.kind,
            PreviewKind::ImageInfo {
                width: 32,
                height: 16,
                format: "PNG".to_string()
            }
        );

        let p_bin = provider.load_preview(&bin).unwrap();
        assert_eq!(p_bin.kind, PreviewKind::MetadataOnly);
        assert_eq!(p_bin.mime_hint, "application/octet-stream");

        let p_dir = provider.load_preview(&sub).unwrap();
        assert_eq!(p_dir.kind, PreviewKind::MetadataOnly);
        assert_eq!(p_dir.mime_hint, "inode/directory");

        assert!(provider.load_preview(&missing).is_err());

        let mock_ok = MockPreviewProvider::with_content(p_txt.clone());
        assert_eq!(mock_ok.load_preview(&missing).unwrap(), p_txt);

        let mock_err = MockPreviewProvider::failing("boom");
        assert_eq!(mock_err.load_preview(&txt).unwrap_err(), "boom");
    }

    #[test]
    fn motion_preferences_parsers_mock_and_host() {
        assert_eq!(parse_gnome_enable_animations("true\n"), Some(true));
        assert_eq!(parse_gnome_enable_animations("false"), Some(false));
        assert_eq!(parse_gnome_enable_animations("unknown"), None);

        assert_eq!(parse_power_supply_online("1\n"), Some(true));
        assert_eq!(parse_power_supply_online("0"), Some(false));
        assert_eq!(parse_power_supply_online("?"), None);

        assert_eq!(
            MockMotionPreferencesProvider::new(true, true).detect_preset(),
            MotionPreset::Reduced
        );
        assert_eq!(
            MockMotionPreferencesProvider::new(false, true).detect_preset(),
            MotionPreset::Eco
        );
        assert_eq!(
            MockMotionPreferencesProvider::new(false, false).detect_preset(),
            MotionPreset::FullMotion
        );

        let _ = OsMotionPreferencesProvider.detect_preset();

        let bad_utf8 = dir_for_extra_preview_tests();
        let p_bad = OsPreviewProvider.load_preview(&bad_utf8.1).unwrap();
        assert_eq!(p_bad.kind, PreviewKind::MetadataOnly);
        assert_eq!(p_bad.mime_hint, "application/octet-stream");

        let large_txt = bad_utf8.0.path().join("big.txt");
        std::fs::write(&large_txt, "A".repeat(MAX_TEXT_PREVIEW_BYTES + 1024)).unwrap();
        let p_big = OsPreviewProvider.load_preview(&large_txt).unwrap();
        assert!(matches!(p_big.kind, PreviewKind::TextSnippet(ref s) if s.len() == MAX_TEXT_PREVIEW_BYTES));

        assert_eq!(
            percent_encode_file_uri(Path::new(r"\\server\share\a b.txt")),
            "file:////server/share/a%20b.txt"
        );
        assert_eq!(parse_webp_dimensions(b"RIFF1234"), None);
        assert_eq!(
            build_reveal_command(Path::new(r"\\?\"), TargetOs::Windows).args,
            vec!["/select,", r"\\?\"]
        );
        let rst_jpeg = [
            0xFF, 0xD8, 0xFF, 0xFF, 0xD0, 0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x00, 0x10, 0x00, 0x20,
            0x03, 0x01, 0x00, 0x00,
        ];
        assert_eq!(parse_jpeg_dimensions(&rst_jpeg), Some((32, 16)));
        assert_eq!(parse_jpeg_dimensions(&[0xFF, 0xD8, 0x01, 0xFF, 0xC0, 0x00, 0xFF]), None);
        assert_eq!(parse_png_dimensions(&[0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n', 0, 0, 0, 0, b'X', b'X', b'X', b'X', 0, 0, 0, 0, 0, 0, 0, 0]), None);
        let mut gif87 = vec![0u8; 10];
        gif87[..6].copy_from_slice(b"GIF87a");
        gif87[6..8].copy_from_slice(&10u16.to_le_bytes());
        gif87[8..10].copy_from_slice(&20u16.to_le_bytes());
        assert_eq!(parse_gif_dimensions(&gif87), Some((10, 20)));
        assert_eq!(MockMotionPreferencesProvider::default().detect_preset(), MotionPreset::FullMotion);
        let _ = OsMotionPreferencesProvider.detect_preset();
        assert!(MockFileManagerBridge::default().revealed_paths().is_empty());

        let empty_f = bad_utf8.0.path().join("empty.txt");
        std::fs::write(&empty_f, b"").unwrap();
        let p_empty = OsPreviewProvider.load_preview(&empty_f).unwrap();
        assert_eq!(p_empty.kind, PreviewKind::TextSnippet(String::new()));

        #[cfg(windows)]
        {
            assert!(reveal_windows_shell_api(Path::new(r"Z:\__troy_nonexistent_path_999__")).is_err());

            let stub = bad_utf8.0.path().join("onedrive_stub.bin");
            std::fs::write(&stub, b"stub").unwrap();
            {
                use std::os::windows::ffi::OsStrExt;
                use windows_sys::Win32::Storage::FileSystem::{
                    SetFileAttributesW, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_OFFLINE,
                };
                let wide: Vec<u16> = stub
                    .as_os_str()
                    .encode_wide()
                    .chain(std::iter::once(0))
                    .collect();
                let ok = unsafe { SetFileAttributesW(wide.as_ptr(), FILE_ATTRIBUTE_OFFLINE) };
                if ok != 0 {
                    let prev = OsPreviewProvider.load_preview(&stub).unwrap();
                    assert_eq!(prev.mime_hint, "application/x-cloud-placeholder");
                    assert_eq!(prev.kind, PreviewKind::MetadataOnly);
                    let _ = unsafe { SetFileAttributesW(wide.as_ptr(), FILE_ATTRIBUTE_NORMAL) };
                }
            }
        }
    }

    fn dir_for_extra_preview_tests() -> (TempDir, PathBuf) {
        let dir = TempDir::new().unwrap();
        let f = dir.path().join("invalid_utf8.dat");
        std::fs::write(&f, [0xFFu8, 0xFE, 0xFD, 0xFC]).unwrap();
        (dir, f)
    }
}
