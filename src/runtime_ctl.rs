use anyhow::{bail, ensure, Context, Result};
use rand_core::RngCore;
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    fs::{self, DirBuilder, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

pub const CTL_TOKEN_BYTES: usize = 32;
pub const CTL_TOKEN_FILE: &str = "ctl.token";
pub const MAX_CTL_MESSAGE_BYTES: usize = 16 * 1024;
pub const MAX_CLOCK_SKEW_SECS: u64 = 5;
pub const MAX_CLOCK_SKEW_MS: u64 = 5_000;
pub const CTL_RESPONSE_TTL: Duration = Duration::from_secs(120);
pub const EXIT_CODE_POLICY_DISABLED: i32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PolicyDisabledError;

impl fmt::Display for PolicyDisabledError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Local CLI control is disabled by enterprise policy.")
    }
}

impl std::error::Error for PolicyDisabledError {}

pub fn is_policy_disabled_error(err: &anyhow::Error) -> bool {
    err.downcast_ref::<PolicyDisabledError>().is_some()
}

pub fn exit_code_for_error(err: &anyhow::Error) -> i32 {
    if is_policy_disabled_error(err) {
        EXIT_CODE_POLICY_DISABLED
    } else {
        1
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "kebab-case", deny_unknown_fields)]
pub enum CtlCommand {
    ListTabs {
        json: bool,
    },
    NewTab {
        cwd: Option<String>,
        ssh: Option<String>,
    },
    Split {
        direction: String,
        cwd: Option<String>,
        tab: Option<String>,
    },
    Focus {
        tab: String,
    },
    Notify {
        message: String,
        tab: Option<String>,
    },
    Paste {
        tab: String,
        text: String,
    },
    WorkspaceSnapshot,
    ReadScreen {
        tab: String,
        #[serde(default)]
        max_chars: Option<usize>,
    },
    ListBlocks {
        tab: String,
        #[serde(default)]
        limit: Option<usize>,
    },
    ListWindows,
    RunCommand {
        command_id: String,
    },
    UiTree {
        #[serde(default)]
        window: Option<String>,
    },
    ResetSplit,
    SetSplitLayout {
        layout: String,
        #[serde(default)]
        tabs: Vec<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DualClockStamp {
    pub mono_ms: u64,
    pub wall_unix_secs: u64,
}

impl DualClockStamp {
    pub fn now() -> Self {
        let wall_unix_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        Self {
            mono_ms: monotonic_millis(),
            wall_unix_secs,
        }
    }
}

#[cfg(windows)]
fn monotonic_millis() -> u64 {
    // SAFETY: GetTickCount64 has no preconditions and returns monotonic milliseconds since boot.
    unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() }
}

#[cfg(unix)]
fn monotonic_millis() -> u64 {
    // SAFETY: libc::timespec is a plain C struct of integer fields where all-zero is valid.
    let mut ts: libc::timespec = unsafe { std::mem::zeroed() };
    // SAFETY: ts is a valid mutable timespec passed to POSIX clock_gettime with CLOCK_MONOTONIC.
    let rc = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    if rc != 0 || ts.tv_sec < 0 || ts.tv_nsec < 0 {
        return 0;
    }
    (ts.tv_sec as u64)
        .saturating_mul(1_000)
        .saturating_add((ts.tv_nsec as u64) / 1_000_000)
}

#[cfg(not(any(windows, unix)))]
fn monotonic_millis() -> u64 {
    0
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CtlEnvelope {
    pub id: String,
    pub token: String,
    pub stamp: DualClockStamp,
    pub command: CtlCommand,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CtlTabInfo {
    pub id: String,
    pub title: String,
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CtlResponse {
    pub id: String,
    pub ok: bool,
    pub exit_code: i32,
    pub message: Option<String>,
    pub tabs: Option<Vec<CtlTabInfo>>,
    pub tab_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

impl CtlResponse {
    pub fn ok(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            ok: true,
            exit_code: 0,
            message: None,
            tabs: None,
            tab_id: None,
            data: None,
        }
    }

    pub fn err(id: impl Into<String>, exit_code: i32, message: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            ok: false,
            exit_code,
            message: Some(message.into()),
            tabs: None,
            tab_id: None,
            data: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CtlPasteGuardAction {
    pub tab: String,
    pub sanitized_text: String,
    #[cfg_attr(not(test), allow(dead_code))]
    pub requires_confirmation: bool,
    pub analysis: crate::paste_guard::PasteAnalysis,
}

pub fn prepare_ctl_paste(
    tab: &str,
    text: &str,
    policy: &crate::enterprise_policy::Policy,
) -> Result<CtlPasteGuardAction> {
    if !policy.local_cli_ctl {
        return Err(PolicyDisabledError.into());
    }
    ensure!(
        !policy.is_airgapped(),
        "Local CLI paste is blocked by airgapped enterprise policy."
    );
    ensure!(!tab.trim().is_empty(), "Target tab is required for paste.");
    ensure!(
        text.len() <= MAX_CTL_MESSAGE_BYTES,
        "Paste payload exceeds maximum CLI control size."
    );
    let analysis = crate::paste_guard::analyze(text);
    let sanitized_text = crate::paste_guard::strip_newlines_and_hidden(text);
    ensure!(
        !sanitized_text.contains('\n') && !sanitized_text.contains('\r'),
        "Sanitized paste payload must not contain line breaks."
    );
    Ok(CtlPasteGuardAction {
        tab: tab.to_owned(),
        sanitized_text,
        requires_confirmation: true,
        analysis,
    })
}

pub fn generate_ctl_token() -> Zeroizing<[u8; CTL_TOKEN_BYTES]> {
    let mut token = Zeroizing::new([0u8; CTL_TOKEN_BYTES]);
    rand_core::OsRng.fill_bytes(&mut token[..]);
    token
}

pub fn generate_request_uuid() -> String {
    let mut bytes = [0u8; 16];
    rand_core::OsRng.fill_bytes(&mut bytes);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15],
    )
}

pub fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub fn decode_hex(hex: &str) -> Result<Vec<u8>> {
    let trimmed = hex.trim();
    ensure!(
        trimmed.len() % 2 == 0,
        "Invalid hex encoding length."
    );
    let mut out = Vec::with_capacity(trimmed.len() / 2);
    let bytes = trimmed.as_bytes();
    for pair in bytes.chunks_exact(2) {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Result<u8> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => bail!("Invalid hex character."),
    }
}

pub fn is_valid_request_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

pub fn verify_ctl_request(
    req: &CtlEnvelope,
    expected_token: &[u8],
    now: DualClockStamp,
) -> Result<()> {
    let policy = crate::enterprise_policy::current();
    if !policy.local_cli_ctl {
        return Err(PolicyDisabledError.into());
    }
    ensure!(
        expected_token.len() == CTL_TOKEN_BYTES,
        "Expected control token must be 32 bytes."
    );
    ensure!(
        is_valid_request_id(&req.id),
        "Invalid control request identifier."
    );
    let provided = Zeroizing::new(decode_hex(&req.token).context("Malformed control token.")?);
    ensure!(
        provided.len() == expected_token.len() && bool::from(provided.as_slice().ct_eq(expected_token)),
        "Control token mismatch."
    );
    ensure!(
        now.wall_unix_secs.abs_diff(req.stamp.wall_unix_secs) <= MAX_CLOCK_SKEW_SECS,
        "Control request wall clock skew exceeds 5 seconds."
    );
    ensure!(
        now.mono_ms.abs_diff(req.stamp.mono_ms) <= MAX_CLOCK_SKEW_MS,
        "Control request monotonic clock skew exceeds 5 seconds."
    );
    match &req.command {
        CtlCommand::Paste { tab, text } => {
            let _ = prepare_ctl_paste(tab, text, &policy)?;
        }
        CtlCommand::ReadScreen { tab, max_chars } => {
            ensure!(
                !tab.trim().is_empty() && !tab.contains('\0'),
                "Target tab is required for read-screen."
            );
            if let Some(n) = max_chars {
                ensure!(*n > 0, "max_chars must be greater than zero.");
            }
        }
        CtlCommand::ListBlocks { tab, limit } => {
            ensure!(
                !tab.trim().is_empty() && !tab.contains('\0'),
                "Target tab is required for list-blocks."
            );
            if let Some(n) = limit {
                ensure!(*n > 0, "limit must be greater than zero.");
            }
        }
        CtlCommand::RunCommand { command_id } => {
            ensure!(
                !command_id.trim().is_empty()
                    && !command_id.chars().any(|c| c.is_whitespace() || c.is_control()),
                "Valid command_id is required for run-command."
            );
        }
        CtlCommand::UiTree { window } => {
            if let Some(w) = window {
                ensure!(
                    !w.trim().is_empty() && !w.contains('\0'),
                    "Window key must not be empty."
                );
            }
        }
        CtlCommand::SetSplitLayout { layout, tabs } => {
            ensure!(
                !layout.trim().is_empty() && !layout.contains('\0'),
                "Split layout is required for set-split."
            );
            for tab in tabs {
                ensure!(
                    !tab.trim().is_empty() && !tab.contains('\0'),
                    "Split layout tab id must not be empty."
                );
            }
        }
        CtlCommand::ListTabs { .. }
        | CtlCommand::NewTab { .. }
        | CtlCommand::Split { .. }
        | CtlCommand::Focus { .. }
        | CtlCommand::Notify { .. }
        | CtlCommand::WorkspaceSnapshot
        | CtlCommand::ListWindows
        | CtlCommand::ResetSplit => {}
    }
    Ok(())
}

fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(windows)]
fn current_user_sid_string() -> Result<String> {
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: GetCurrentProcess returns a pseudo-handle; token receives the opened process token handle.
    let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
    ensure!(
        opened != 0 && !token.is_null(),
        "OpenProcessToken failed while resolving current user SID."
    );

    let result = (|| -> Result<String> {
        let mut needed: u32 = 0;
        // SAFETY: First call queries the required buffer size for TokenUser.
        let _ = unsafe {
            GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut needed)
        };
        ensure!(
            needed as usize >= std::mem::size_of::<TOKEN_USER>(),
            "GetTokenInformation returned insufficient length."
        );
        let mut buffer = vec![0u8; needed as usize];
        let mut returned: u32 = 0;
        // SAFETY: buffer has size `needed` bytes and receives TOKEN_USER.
        let ok = unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                buffer.as_mut_ptr() as *mut c_void,
                needed,
                &mut returned,
            )
        };
        ensure!(
            ok != 0 && returned as usize >= std::mem::size_of::<TOKEN_USER>(),
            "GetTokenInformation(TokenUser) failed."
        );
        // SAFETY: buffer contains at least size_of::<TOKEN_USER>() initialized bytes from GetTokenInformation; read_unaligned avoids alignment requirements on Vec<u8>.
        let token_user = unsafe { std::ptr::read_unaligned(buffer.as_ptr() as *const TOKEN_USER) };
        let sid = token_user.User.Sid;
        ensure!(!sid.is_null(), "Process token user SID is null.");

        let mut wide_sid: *mut u16 = std::ptr::null_mut();
        // SAFETY: sid is valid for the lifetime of buffer; wide_sid is allocated by Advapi32 and freed via LocalFree.
        let conv = unsafe { ConvertSidToStringSidW(sid, &mut wide_sid) };
        ensure!(
            conv != 0 && !wide_sid.is_null(),
            "ConvertSidToStringSidW failed."
        );
        let sid_str = (|| {
            let mut len = 0usize;
            // SAFETY: wide_sid is a NUL-terminated UTF-16 string allocated by ConvertSidToStringSidW.
            unsafe {
                while *wide_sid.add(len) != 0 {
                    len += 1;
                }
                let slice = std::slice::from_raw_parts(wide_sid, len);
                String::from_utf16_lossy(slice)
            }
        })();
        // SAFETY: wide_sid was allocated by ConvertSidToStringSidW and must be freed with LocalFree.
        unsafe {
            LocalFree(wide_sid as *mut c_void);
        }
        ensure!(
            sid_str.starts_with("S-1-"),
            "Unexpected Windows SID format."
        );
        Ok(sid_str)
    })();

    // SAFETY: token is a valid handle returned by OpenProcessToken.
    unsafe {
        CloseHandle(token);
    }
    result
}

#[cfg(windows)]
pub fn apply_owner_only_acl(path: &Path) -> Result<()> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{LocalFree, BOOL, ERROR_SUCCESS};
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SetNamedSecurityInfoW,
        SDDL_REVISION_1, SE_FILE_OBJECT,
    };
    use windows_sys::Win32::Security::{
        GetSecurityDescriptorDacl, ACL, DACL_SECURITY_INFORMATION,
        PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
    };

    let meta = fs::symlink_metadata(path)?;
    ensure!(
        !is_symlink_or_reparse(&meta),
        "Refusing to apply ACL to symlink or reparse point."
    );
    let sid = current_user_sid_string()?;
    let sddl = format!("D:P(A;;GA;;;{sid})");
    let wide_sddl: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
    let wide_path: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: wide_sddl is NUL-terminated UTF-16; sd is allocated by Advapi32 and freed via LocalFree.
    let converted = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide_sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            std::ptr::null_mut(),
        )
    };
    ensure!(
        converted != 0 && !sd.is_null(),
        "ConvertStringSecurityDescriptorToSecurityDescriptorW failed."
    );

    let verdict = (|| -> Result<()> {
        let mut dacl_present: BOOL = 0;
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let mut dacl_defaulted: BOOL = 0;
        // SAFETY: sd is a valid self-relative security descriptor returned by ConvertStringSecurityDescriptorToSecurityDescriptorW.
        let got_dacl = unsafe {
            GetSecurityDescriptorDacl(sd, &mut dacl_present, &mut dacl, &mut dacl_defaulted)
        };
        ensure!(
            got_dacl != 0 && dacl_present != 0 && !dacl.is_null(),
            "GetSecurityDescriptorDacl failed."
        );
        // SAFETY: wide_path is NUL-terminated UTF-16 and dacl points into sd, which remains alive during this call.
        let status = unsafe {
            SetNamedSecurityInfoW(
                wide_path.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                dacl as *const ACL,
                std::ptr::null_mut(),
            )
        };
        ensure!(
            status == ERROR_SUCCESS,
            "SetNamedSecurityInfoW failed with Win32 error {status}."
        );
        Ok(())
    })();

    // SAFETY: sd was allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW and must be freed via LocalFree.
    unsafe {
        LocalFree(sd as *mut c_void);
    }
    verdict
}

#[cfg(unix)]
pub fn apply_owner_only_acl(path: &Path) -> Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        !is_symlink_or_reparse(&meta),
        "Refusing to modify permissions on symlink."
    );
    let mode = if meta.is_dir() { 0o700 } else { 0o600 };
    fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    let updated = fs::symlink_metadata(path)?;
    // SAFETY: geteuid has no preconditions and returns the effective UID of the calling process.
    let euid = unsafe { libc::geteuid() };
    ensure!(
        updated.uid() == euid && (updated.mode() & 0o077) == 0,
        "Control path permissions are not owner-only."
    );
    Ok(())
}

#[cfg(not(any(windows, unix)))]
pub fn apply_owner_only_acl(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        !is_symlink_or_reparse(&meta),
        "Refusing to use symlink for control path."
    );
    Ok(())
}

pub fn ensure_secure_ctl_dir(dir: &Path) -> Result<()> {
    let mut builder = DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)?;
    let meta = fs::symlink_metadata(dir)?;
    ensure!(
        meta.is_dir() && !is_symlink_or_reparse(&meta),
        "Control directory must be a real directory."
    );
    apply_owner_only_acl(dir)
}

fn write_secure_file(dir: &Path, file_name: &str, bytes: &[u8]) -> Result<PathBuf> {
    ensure!(
        bytes.len() <= MAX_CTL_MESSAGE_BYTES,
        "Control message exceeds 16 KiB limit."
    );
    let mut temp = tempfile::Builder::new()
        .prefix(".ctl-tmp-")
        .tempfile_in(dir)?;
    temp.write_all(bytes)?;
    temp.flush()?;
    apply_owner_only_acl(temp.path())?;
    let target = dir.join(file_name);
    let _ = fs::remove_file(&target);
    temp.persist(&target).map_err(|err| err.error)?;
    apply_owner_only_acl(&target)?;
    Ok(target)
}

fn read_bounded_regular_file(path: &Path, max_bytes: usize) -> Result<Vec<u8>> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_file() && !is_symlink_or_reparse(&meta) && meta.len() <= max_bytes as u64,
        "Control file is invalid or exceeds size limit."
    );
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    let file = opts.open(path)?;
    let fd_meta = file.metadata()?;
    ensure!(
        fd_meta.is_file() && !is_symlink_or_reparse(&fd_meta) && fd_meta.len() <= max_bytes as u64,
        "Control file metadata changed unexpectedly."
    );
    let mut out = Vec::new();
    file.take((max_bytes + 1) as u64).read_to_end(&mut out)?;
    ensure!(out.len() <= max_bytes, "Control file exceeded byte cap.");
    Ok(out)
}

pub fn write_ctl_token(dir: &Path, token: &[u8; CTL_TOKEN_BYTES]) -> Result<PathBuf> {
    ensure_secure_ctl_dir(dir)?;
    let encoded = Zeroizing::new(encode_hex(token));
    write_secure_file(dir, CTL_TOKEN_FILE, encoded.as_bytes())
}

pub fn read_ctl_token(dir: &Path) -> Result<Zeroizing<[u8; CTL_TOKEN_BYTES]>> {
    let path = dir.join(CTL_TOKEN_FILE);
    let raw = Zeroizing::new(read_bounded_regular_file(&path, 128)?);
    let text = std::str::from_utf8(&raw).context("Control token is not valid UTF-8.")?;
    let decoded = Zeroizing::new(decode_hex(text).context("Control token is not valid hex.")?);
    ensure!(
        decoded.len() == CTL_TOKEN_BYTES,
        "Control token must be 32 bytes."
    );
    let mut token = Zeroizing::new([0u8; CTL_TOKEN_BYTES]);
    token.copy_from_slice(&decoded);
    Ok(token)
}

pub fn request_file_name(id: &str) -> Result<String> {
    ensure!(is_valid_request_id(id), "Invalid request id.");
    Ok(format!("ctl-req-{id}.json"))
}

pub fn response_file_name(id: &str) -> Result<String> {
    ensure!(is_valid_request_id(id), "Invalid request id.");
    Ok(format!("ctl-resp-{id}.json"))
}

pub fn cleanup_orphaned_responses_in(dir: &Path, now: SystemTime, ttl: Duration) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let name = file_name.to_string_lossy();
        let Some(resp_id) = name
            .strip_prefix("ctl-resp-")
            .and_then(|rest| rest.strip_suffix(".json"))
        else {
            continue;
        };
        if !is_valid_request_id(resp_id) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_file() || is_symlink_or_reparse(&meta) {
            continue;
        }
        let Ok(modified) = meta.modified() else {
            continue;
        };
        if now.duration_since(modified).is_ok_and(|age| age >= ttl) && fs::remove_file(&path).is_ok()
        {
            removed += 1;
        }
    }
    removed
}

pub struct CtlServer {
    dir: PathBuf,
    token: Zeroizing<[u8; CTL_TOKEN_BYTES]>,
}

impl CtlServer {
    pub fn init_in(dir: PathBuf) -> Result<Self> {
        ensure_secure_ctl_dir(&dir)?;
        let _ = cleanup_orphaned_responses_in(&dir, SystemTime::now(), CTL_RESPONSE_TTL);
        let token = generate_ctl_token();
        write_ctl_token(&dir, &token)?;
        Ok(Self { dir, token })
    }

    pub fn init() -> Result<Self> {
        let dir = crate::instance::ensure_ctl_instance_directory()?;
        Self::init_in(dir)
    }

    #[allow(dead_code)]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn token_bytes(&self) -> &[u8; CTL_TOKEN_BYTES] {
        &self.token
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn poll_if_pending<F>(
        &self,
        pending: &AtomicBool,
        now: DualClockStamp,
        handler: F,
    ) -> usize
    where
        F: FnMut(CtlCommand) -> CtlResponse,
    {
        if !pending.swap(false, Ordering::AcqRel) {
            return 0;
        }
        let handled = self.poll_and_handle(now, handler);
        if handled >= 16 {
            pending.store(true, Ordering::Release);
        }
        handled
    }

    pub fn poll_and_handle<F>(&self, now: DualClockStamp, mut handler: F) -> usize
    where
        F: FnMut(CtlCommand) -> CtlResponse,
    {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return 0;
        };
        let sweep_now = SystemTime::now();
        let mut handled = 0usize;
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let name = file_name.to_string_lossy();
            if let Some(resp_id) = name
                .strip_prefix("ctl-resp-")
                .and_then(|rest| rest.strip_suffix(".json"))
            {
                if is_valid_request_id(resp_id) {
                    let path = entry.path();
                    if let Ok(meta) = fs::symlink_metadata(&path) {
                        if meta.is_file()
                            && !is_symlink_or_reparse(&meta)
                            && meta
                                .modified()
                                .ok()
                                .and_then(|m| sweep_now.duration_since(m).ok())
                                .is_some_and(|age| age >= CTL_RESPONSE_TTL)
                        {
                            let _ = fs::remove_file(&path);
                        }
                    }
                }
                continue;
            }
            let Some(req_id) = name
                .strip_prefix("ctl-req-")
                .and_then(|rest| rest.strip_suffix(".json"))
            else {
                continue;
            };
            if !is_valid_request_id(req_id) {
                continue;
            }
            let path = entry.path();
            let parsed = read_bounded_regular_file(&path, MAX_CTL_MESSAGE_BYTES)
                .and_then(|bytes| {
                    serde_json::from_slice::<CtlEnvelope>(&bytes)
                        .context("Failed to deserialize control request.")
                });
            let _ = fs::remove_file(&path);
            let response = match parsed {
                Ok(envelope) => {
                    if envelope.id != req_id {
                        CtlResponse::err(req_id, 1, "Control request identifier mismatch.")
                    } else {
                        match verify_ctl_request(&envelope, &self.token[..], now) {
                            Ok(()) => {
                                let mut resp = handler(envelope.command);
                                resp.id = envelope.id;
                                resp
                            }
                            Err(err) => CtlResponse::err(
                                envelope.id,
                                exit_code_for_error(&err),
                                err.to_string(),
                            ),
                        }
                    }
                }
                Err(err) => CtlResponse::err(req_id, 1, err.to_string()),
            };
            if let Ok(resp_name) = response_file_name(req_id) {
                if let Ok(bytes) = serde_json::to_vec(&response) {
                    let _ = write_secure_file(&self.dir, &resp_name, &bytes);
                }
            }
            handled += 1;
            if handled >= 16 {
                break;
            }
        }
        handled
    }
}

pub fn send_ctl_request_in(
    dir: &Path,
    command: CtlCommand,
    timeout: Duration,
) -> Result<CtlResponse> {
    let policy = crate::enterprise_policy::current();
    if !policy.local_cli_ctl {
        return Err(PolicyDisabledError.into());
    }
    if let CtlCommand::Paste { tab, text } = &command {
        let _ = prepare_ctl_paste(tab, text, &policy)?;
    }
    let token = read_ctl_token(dir)?;
    let id = generate_request_uuid();
    let envelope = CtlEnvelope {
        id: id.clone(),
        token: encode_hex(&token[..]),
        stamp: DualClockStamp::now(),
        command,
    };
    let req_bytes = serde_json::to_vec(&envelope)?;
    ensure!(
        req_bytes.len() <= MAX_CTL_MESSAGE_BYTES,
        "Control request exceeds 16 KiB limit."
    );
    let req_name = request_file_name(&id)?;
    let resp_name = response_file_name(&id)?;
    let req_path = write_secure_file(dir, &req_name, &req_bytes)?;
    let resp_path = dir.join(&resp_name);

    let deadline = Instant::now() + timeout;
    loop {
        if resp_path.try_exists().unwrap_or(false) {
            let resp_bytes = read_bounded_regular_file(&resp_path, MAX_CTL_MESSAGE_BYTES)?;
            let _ = fs::remove_file(&resp_path);
            let resp: CtlResponse = serde_json::from_slice(&resp_bytes)?;
            ensure!(resp.id == id, "Control response identifier mismatch.");
            return Ok(resp);
        }
        if Instant::now() >= deadline {
            let _ = fs::remove_file(&req_path);
            bail!("Timed out waiting for running QUASAR instance response.");
        }
        thread::sleep(Duration::from_millis(15));
    }
}

pub fn send_ctl_request(command: CtlCommand, timeout: Duration) -> Result<CtlResponse> {
    let dir = crate::instance::ensure_ctl_instance_directory()?;
    send_ctl_request_in(&dir, command, timeout)
}


