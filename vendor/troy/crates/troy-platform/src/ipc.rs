use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crossbeam_channel::Sender;
use serde::de::DeserializeOwned;
use serde::Serialize;
use troy_model::{
    decode_frame_header, encode_frame_header, ErrorSubsystem, FailureSide, HelperRequest,
    OperationStage, RichError, RichErrorCode, ScanStreamEvent, IPC_FRAME_HEADER_LEN,
    IPC_MAX_FRAME_BYTES,
};
use troy_scanner::CancellationToken;

pub const MAX_IPC_FRAME_BYTES: usize = IPC_MAX_FRAME_BYTES;

pub const MAX_REQUEST_FRAME_BYTES: usize = 128 * 1024;

pub const MAX_STDERR_TAIL_BYTES: usize = 8 * 1024;

pub const GRACEFUL_EXIT_TIMEOUT: Duration = Duration::from_millis(500);

pub const RECONNECT_BACKOFF_DELAY: Duration = Duration::from_millis(25);

const READ_CHUNK_BYTES: usize = 16 * 1024;

pub const LINUX_HELPER_PATH: &str = "/usr/libexec/troy-disk-helper";

pub const WINDOWS_PIPE_SDDL: &str = "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;OW)";

static PIPE_SESSION_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IpcSessionError {
    SpawnFailed(String),
    Protocol(String),
    UnexpectedHelperDisconnect {
        request_id: u64,
        stderr_tail: String,
        exit_code: Option<i32>,
    },
    ChannelClosed,
    ElevationFailed(String),
}

impl std::fmt::Display for IpcSessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SpawnFailed(msg) => write!(f, "failed to spawn helper: {msg}"),
            Self::Protocol(msg) => write!(f, "IPC protocol error: {msg}"),
            Self::UnexpectedHelperDisconnect {
                request_id,
                stderr_tail,
                exit_code,
            } => {
                write!(
                    f,
                    "UnexpectedHelperDisconnect (request_id={request_id}, exit_code={exit_code:?})"
                )?;
                if !stderr_tail.is_empty() {
                    write!(f, ": {stderr_tail}")?;
                }
                Ok(())
            }
            Self::ChannelClosed => write!(f, "IPC event receiver channel closed"),
            Self::ElevationFailed(msg) => write!(f, "elevation failed: {msg}"),
        }
    }
}

impl std::error::Error for IpcSessionError {}

impl IpcSessionError {
    #[must_use]
    pub fn to_rich_error(&self) -> RichError {
        let (code, stage, summary_key, remediation_key) = match self {
            Self::SpawnFailed(_) => (
                RichErrorCode::ElevationRequiredOrCancelled,
                OperationStage::HelperSpawnElevate,
                "err.helper.spawn_failed",
                "rem.helper.check_install",
            ),
            Self::Protocol(_) => (
                RichErrorCode::IpcProtocolFrameViolation,
                OperationStage::HelperIpcFrameIo,
                "err.helper.protocol_error",
                "rem.helper.restart_scan",
            ),
            Self::UnexpectedHelperDisconnect { .. } => (
                RichErrorCode::HelperUnexpectedDisconnect,
                OperationStage::HelperIpcFrameIo,
                "err.helper.unexpected_disconnect",
                "rem.helper.retry_scan",
            ),
            Self::ChannelClosed => (
                RichErrorCode::CancelledByUser,
                OperationStage::HelperIpcFrameIo,
                "err.helper.channel_closed",
                "rem.helper.retry_scan",
            ),
            Self::ElevationFailed(_) => (
                RichErrorCode::ElevationRequiredOrCancelled,
                OperationStage::HelperSpawnElevate,
                "err.helper.elevation_failed",
                "rem.helper.accept_elevation",
            ),
        };
        RichError::new(
            code,
            ErrorSubsystem::HelperIpc,
            stage,
            FailureSide::HelperIpc,
            summary_key,
            remediation_key,
        )
        .with_technical_detail(self.to_string())
    }
}

fn write_all_retry<W: Write>(writer: &mut W, mut buf: &[u8]) -> std::io::Result<()> {
    while !buf.is_empty() {
        match writer.write(buf) {
            Ok(0) => {
                return Err(std::io::Error::new(
                    ErrorKind::WriteZero,
                    "failed to write whole buffer",
                ));
            }
            Ok(n) => buf = &buf[n..],
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn flush_retry<W: Write>(writer: &mut W) -> std::io::Result<()> {
    loop {
        match writer.flush() {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
}

pub fn write_frame<T: Serialize, W: Write>(writer: &mut W, msg: &T) -> Result<(), String> {
    let payload = postcard::to_allocvec(msg).map_err(|e| format!("IPC serialize error: {e}"))?;
    let len_bytes = encode_frame_header(payload.len()).map_err(|e| {
        format!(
            "IPC frame too large: {} bytes (max {MAX_IPC_FRAME_BYTES}): {e}",
            payload.len()
        )
    })?;
    write_all_retry(writer, &len_bytes).map_err(|e| format!("IPC write header error: {e}"))?;
    write_all_retry(writer, &payload).map_err(|e| format!("IPC write payload error: {e}"))?;
    flush_retry(writer).map_err(|e| format!("IPC flush error: {e}"))?;
    Ok(())
}

pub fn read_frame_limited<T: DeserializeOwned, R: Read>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<T>, String> {
    let mut header = [0u8; IPC_FRAME_HEADER_LEN];
    let mut read = 0usize;
    while read < header.len() {
        match reader.read(&mut header[read..]) {
            Ok(0) => {
                if read == 0 {
                    return Ok(None);
                }
                return Err("truncated IPC frame header: unexpected EOF".to_string());
            }
            Ok(n) => read += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("IPC read header error: {e}")),
        }
    }

    let len = decode_frame_header(header).map_err(|e| {
        format!("IPC frame exceeds limit (max {MAX_IPC_FRAME_BYTES}): {e}")
    })?;
    if len > max_bytes {
        return Err(format!(
            "IPC frame exceeds limit: {len} bytes (max {max_bytes})"
        ));
    }

    let mut payload = Vec::with_capacity(len.min(READ_CHUNK_BYTES));
    let mut limited = reader.take(len as u64);
    let mut chunk = [0u8; READ_CHUNK_BYTES];
    while payload.len() < len {
        let want = (len - payload.len()).min(chunk.len());
        match limited.read(&mut chunk[..want]) {
            Ok(0) => {
                return Err(format!(
                    "truncated IPC frame payload: expected {len} bytes, got {}",
                    payload.len()
                ));
            }
            Ok(n) => payload.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("truncated IPC frame payload: {e}")),
        }
    }

    let msg = postcard::from_bytes(&payload).map_err(|e| format!("IPC deserialize error: {e}"))?;
    Ok(Some(msg))
}

pub fn read_frame<T: DeserializeOwned, R: Read>(reader: &mut R) -> Result<Option<T>, String> {
    read_frame_limited(reader, MAX_IPC_FRAME_BYTES)
}

#[must_use]
pub fn build_windows_pipe_sddl(user_sid: Option<&str>) -> String {
    if let Some(sid) = user_sid {
        let trimmed = sid.trim();
        if trimmed.starts_with("S-") && trimmed.len() >= 5 {
            return format!("D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;{trimmed})");
        }
    }
    WINDOWS_PIPE_SDDL.to_string()
}

#[cfg(windows)]
mod win_platform {
    use std::ffi::c_void;
    use std::io::{self, Read, Write};
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;
    use std::process::Child;
    use std::sync::Arc;
    use std::time::Duration;

    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, LocalFree, ERROR_BROKEN_PIPE, ERROR_IO_PENDING,
        ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::Security::{
        GetSidIdentifierAuthority, GetSidSubAuthority, GetSidSubAuthorityCount,
        GetTokenInformation, TokenUser, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FlushFileBuffers, ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED,
        PIPE_ACCESS_DUPLEX,
    };
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
        PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
    };
    use windows_sys::Win32::System::Threading::{
        CreateEventW, GetCurrentProcess, OpenProcessToken, WaitForSingleObject,
    };
    use windows_sys::Win32::System::IO::{GetOverlappedResult, OVERLAPPED};
    use windows_sys::Win32::UI::Shell::SEE_MASK_NOCLOSEPROCESS;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

    const JOB_OBJECT_EXTENDED_LIMIT_INFO_CLASS: u32 = 9;
    const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;
    const SDDL_REVISION_1: u32 = 1;

    #[repr(C)]
    struct JobObjectBasicLimitInformation {
        per_process_user_time_limit: i64,
        per_job_user_time_limit: i64,
        limit_flags: u32,
        minimum_working_set_size: usize,
        maximum_working_set_size: usize,
        active_process_limit: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }

    #[repr(C)]
    struct IoCounters {
        read_operation_count: u64,
        write_operation_count: u64,
        other_operation_count: u64,
        read_transfer_count: u64,
        write_transfer_count: u64,
        other_transfer_count: u64,
    }

    #[repr(C)]
    struct JobObjectExtendedLimitInformation {
        basic_limit_information: JobObjectBasicLimitInformation,
        io_info: IoCounters,
        process_memory_limit: usize,
        job_memory_limit: usize,
        peak_process_memory_used: usize,
        peak_job_memory_used: usize,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateJobObjectW(
            lp_job_attributes: *const SECURITY_ATTRIBUTES,
            lp_name: *const u16,
        ) -> HANDLE;
        fn SetInformationJobObject(
            h_job: HANDLE,
            job_object_information_class: u32,
            lp_job_object_information: *const c_void,
            cb_job_object_information_length: u32,
        ) -> i32;
        fn AssignProcessToJobObject(h_job: HANDLE, h_process: HANDLE) -> i32;
    }

    #[repr(C)]
    struct ShellExecuteInfoW {
        cb_size: u32,
        f_mask: u32,
        hwnd: *mut c_void,
        lp_verb: *const u16,
        lp_file: *const u16,
        lp_parameters: *const u16,
        lp_directory: *const u16,
        n_show: i32,
        h_inst_app: *mut c_void,
        lp_id_list: *mut c_void,
        lp_class: *const u16,
        hkey_class: *mut c_void,
        dw_hot_key: u32,
        h_monitor_or_icon: *mut c_void,
        h_process: HANDLE,
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            string_security_descriptor: *const u16,
            string_sd_revision: u32,
            security_descriptor: *mut *mut c_void,
            security_descriptor_size: *mut u32,
        ) -> i32;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteExW(p_exec_info: *mut ShellExecuteInfoW) -> i32;
    }

    pub struct OwnedWinHandle(pub HANDLE);

    unsafe impl Send for OwnedWinHandle {}
    unsafe impl Sync for OwnedWinHandle {}

    impl Drop for OwnedWinHandle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    struct LocalAllocSd(*mut c_void);

    impl Drop for LocalAllocSd {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    LocalFree(self.0);
                }
            }
        }
    }

    pub struct OwnedJobObject(OwnedWinHandle);

    impl OwnedJobObject {
        pub fn create_kill_on_close() -> Option<Self> {
            let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if raw.is_null() {
                return None;
            }
            let guard = OwnedWinHandle(raw);
            let mut info: JobObjectExtendedLimitInformation = unsafe { std::mem::zeroed() };
            info.basic_limit_information.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let ok = unsafe {
                SetInformationJobObject(
                    guard.0,
                    JOB_OBJECT_EXTENDED_LIMIT_INFO_CLASS,
                    (&raw const info).cast::<c_void>(),
                    std::mem::size_of::<JobObjectExtendedLimitInformation>() as u32,
                )
            };
            if ok == 0 {
                return None;
            }
            Some(Self(guard))
        }

        pub fn assign_handle(&self, process_handle: HANDLE) -> bool {
            if process_handle.is_null() || process_handle == INVALID_HANDLE_VALUE {
                return false;
            }
            let ok = unsafe { AssignProcessToJobObject(self.0 .0, process_handle) };
            ok != 0
        }

        pub fn assign_child(&self, child: &Child) -> bool {
            let raw = child.as_raw_handle() as HANDLE;
            self.assign_handle(raw)
        }
    }

    fn to_wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn current_user_sid_string() -> Option<String> {
        let mut token: HANDLE = std::ptr::null_mut();
        let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
        if opened == 0 || token.is_null() {
            return None;
        }
        let _token_guard = OwnedWinHandle(token);

        let mut needed = 0u32;
        unsafe {
            GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut needed);
        }
        if needed == 0 {
            return None;
        }
        let mut buf = vec![0u8; needed as usize];
        let ok = unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                buf.as_mut_ptr().cast::<c_void>(),
                needed,
                &mut needed,
            )
        };
        if ok == 0 {
            return None;
        }
        let user = unsafe { &*(buf.as_ptr().cast::<TOKEN_USER>()) };
        let psid = user.User.Sid;
        if psid.is_null() {
            return None;
        }
        let auth = unsafe { GetSidIdentifierAuthority(psid) };
        let sub_count_ptr = unsafe { GetSidSubAuthorityCount(psid) };
        if auth.is_null() || sub_count_ptr.is_null() {
            return None;
        }
        let auth_val = unsafe { &(*auth).Value };
        let mut authority: u64 = 0;
        for &b in auth_val {
            authority = (authority << 8) | u64::from(b);
        }
        let sub_count = unsafe { *sub_count_ptr };
        let mut sid_str = format!("S-1-{authority}");
        for idx in 0..sub_count {
            let sub_ptr = unsafe { GetSidSubAuthority(psid, u32::from(idx)) };
            if sub_ptr.is_null() {
                return None;
            }
            let sub = unsafe { *sub_ptr };
            sid_str.push('-');
            sid_str.push_str(&sub.to_string());
        }
        Some(sid_str)
    }

    fn create_manual_reset_event() -> io::Result<OwnedWinHandle> {
        let ev = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        if ev.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(OwnedWinHandle(ev))
    }

    pub struct OverlappedPipeEnd {
        handle: Arc<OwnedWinHandle>,
    }

    #[cfg(test)]
    impl OverlappedPipeEnd {
        pub fn from_raw_for_test(raw: HANDLE) -> Self {
            Self {
                handle: Arc::new(OwnedWinHandle(raw)),
            }
        }
    }

    impl Read for OverlappedPipeEnd {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            let event = create_manual_reset_event()?;
            let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
            overlapped.hEvent = event.0;
            let to_read = buf.len().min(u32::MAX as usize) as u32;
            let mut transferred = 0u32;

            let ok = unsafe {
                ReadFile(
                    self.handle.0,
                    buf.as_mut_ptr(),
                    to_read,
                    &mut transferred,
                    &mut overlapped,
                )
            };
            if ok != 0 {
                return Ok(transferred as usize);
            }
            let err = unsafe { GetLastError() };
            if err == ERROR_BROKEN_PIPE {
                return Ok(0);
            }
            if err != ERROR_IO_PENDING {
                return Err(io::Error::from_raw_os_error(err as i32));
            }
            let wait_ok = unsafe {
                GetOverlappedResult(self.handle.0, &overlapped, &mut transferred, 1)
            };
            if wait_ok != 0 {
                return Ok(transferred as usize);
            }
            let wait_err = unsafe { GetLastError() };
            if wait_err == ERROR_BROKEN_PIPE {
                return Ok(0);
            }
            Err(io::Error::from_raw_os_error(wait_err as i32))
        }
    }

    impl Write for OverlappedPipeEnd {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            let event = create_manual_reset_event()?;
            let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
            overlapped.hEvent = event.0;
            let to_write = buf.len().min(u32::MAX as usize) as u32;
            let mut transferred = 0u32;

            let ok = unsafe {
                WriteFile(
                    self.handle.0,
                    buf.as_ptr(),
                    to_write,
                    &mut transferred,
                    &mut overlapped,
                )
            };
            if ok != 0 {
                return Ok(transferred as usize);
            }
            let err = unsafe { GetLastError() };
            if err != ERROR_IO_PENDING {
                return Err(io::Error::from_raw_os_error(err as i32));
            }
            let wait_ok = unsafe {
                GetOverlappedResult(self.handle.0, &overlapped, &mut transferred, 1)
            };
            if wait_ok != 0 {
                return Ok(transferred as usize);
            }
            Err(io::Error::last_os_error())
        }

        fn flush(&mut self) -> io::Result<()> {
            let ok = unsafe { FlushFileBuffers(self.handle.0) };
            if ok == 0 {
                let err = unsafe { GetLastError() };
                if err != ERROR_BROKEN_PIPE {
                    return Err(io::Error::from_raw_os_error(err as i32));
                }
            }
            Ok(())
        }
    }

    pub struct WindowsNamedPipeServer {
        handle: Arc<OwnedWinHandle>,
    }

    impl WindowsNamedPipeServer {
        pub fn create(pipe_name: &str, sddl: &str) -> Result<Self, String> {
            let wide_name = to_wide_null(pipe_name);
            let wide_sddl = to_wide_null(sddl);
            let mut raw_sd: *mut c_void = std::ptr::null_mut();
            let sd_ok = unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    wide_sddl.as_ptr(),
                    SDDL_REVISION_1,
                    &mut raw_sd,
                    std::ptr::null_mut(),
                )
            };
            if sd_ok == 0 || raw_sd.is_null() {
                return Err(format!(
                    "invalid SDDL '{sddl}': {}",
                    io::Error::last_os_error()
                ));
            }
            let _sd_guard = LocalAllocSd(raw_sd);

            let sa = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: raw_sd,
                bInheritHandle: 0,
            };

            let raw = unsafe {
                CreateNamedPipeW(
                    wide_name.as_ptr(),
                    PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    1,
                    65536,
                    65536,
                    0,
                    &sa,
                )
            };
            if raw == INVALID_HANDLE_VALUE {
                return Err(format!(
                    "CreateNamedPipeW failed for '{pipe_name}': {}",
                    io::Error::last_os_error()
                ));
            }
            Ok(Self {
                handle: Arc::new(OwnedWinHandle(raw)),
            })
        }

        pub fn accept(
            self,
            timeout: Duration,
        ) -> Result<(OverlappedPipeEnd, OverlappedPipeEnd), String> {
            let event = create_manual_reset_event()
                .map_err(|e| format!("failed to create connect event: {e}"))?;
            let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
            overlapped.hEvent = event.0;

            let ok = unsafe { ConnectNamedPipe(self.handle.0, &mut overlapped) };
            if ok == 0 {
                let err = unsafe { GetLastError() };
                if err != ERROR_PIPE_CONNECTED {
                    if err != ERROR_IO_PENDING {
                        return Err(format!(
                            "ConnectNamedPipe failed: {}",
                            io::Error::from_raw_os_error(err as i32)
                        ));
                    }
                    let timeout_ms = timeout.as_millis().min(u32::MAX as u128) as u32;
                    let wait = unsafe { WaitForSingleObject(event.0, timeout_ms) };
                    if wait == WAIT_OBJECT_0 {
                        let mut transferred = 0u32;
                        let res = unsafe {
                            GetOverlappedResult(self.handle.0, &overlapped, &mut transferred, 0)
                        };
                        if res == 0 {
                            return Err(format!(
                                "ConnectNamedPipe overlapped failed: {}",
                                io::Error::last_os_error()
                            ));
                        }
                    } else if wait == WAIT_TIMEOUT {
                        return Err(
                            "timed out waiting for helper to connect to named pipe".to_string()
                        );
                    } else {
                        return Err(format!(
                            "WaitForSingleObject failed on named pipe connect: {}",
                            io::Error::last_os_error()
                        ));
                    }
                }
            }
            Ok((
                OverlappedPipeEnd {
                    handle: Arc::clone(&self.handle),
                },
                OverlappedPipeEnd {
                    handle: self.handle,
                },
            ))
        }

        pub fn disconnect(&self) {
            unsafe {
                DisconnectNamedPipe(self.handle.0);
            }
        }

        #[cfg(test)]
        pub fn from_raw_for_test(raw: HANDLE) -> Self {
            Self {
                handle: Arc::new(OwnedWinHandle(raw)),
            }
        }
    }

    pub fn quote_windows_arg(arg: &str) -> String {
        if !arg.is_empty() && !arg.chars().any(|c| matches!(c, ' ' | '\t' | '"')) {
            return arg.to_string();
        }
        let mut out = String::from("\"");
        let mut backslashes = 0usize;
        for ch in arg.chars() {
            if ch == '\\' {
                backslashes += 1;
            } else if ch == '"' {
                for _ in 0..(backslashes * 2 + 1) {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            } else {
                for _ in 0..backslashes {
                    out.push('\\');
                }
                backslashes = 0;
                out.push(ch);
            }
        }
        for _ in 0..(backslashes * 2) {
            out.push('\\');
        }
        out.push('"');
        out
    }

    pub fn launch_elevated_runas(
        helper_exe: &Path,
        args: &[String],
    ) -> Result<OwnedWinHandle, String> {
        let verb = to_wide_null("runas");
        let file = to_wide_null(&helper_exe.to_string_lossy());
        let params_joined = args
            .iter()
            .map(|a| quote_windows_arg(a))
            .collect::<Vec<_>>()
            .join(" ");
        let params = to_wide_null(&params_joined);

        let mut sei: ShellExecuteInfoW = unsafe { std::mem::zeroed() };
        sei.cb_size = std::mem::size_of::<ShellExecuteInfoW>() as u32;
        sei.f_mask = SEE_MASK_NOCLOSEPROCESS;
        sei.lp_verb = verb.as_ptr();
        sei.lp_file = file.as_ptr();
        sei.lp_parameters = params.as_ptr();
        sei.n_show = SW_HIDE;

        let ok = unsafe { ShellExecuteExW(&mut sei) };
        if ok == 0 {
            return Err(format!(
                "ShellExecuteExW(runas) failed: {}",
                io::Error::last_os_error()
            ));
        }
        Ok(OwnedWinHandle(sei.h_process))
    }
}

#[cfg(windows)]
pub use win_platform::WindowsNamedPipeServer;

#[must_use]
pub fn current_user_sid_string() -> Option<String> {
    #[cfg(windows)]
    {
        win_platform::current_user_sid_string()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElevationCommandSpec {
    pub program: String,
    pub args: Vec<String>,
    pub ipc_endpoint: String,
    pub security_descriptor: Option<String>,
}

impl ElevationCommandSpec {
    #[must_use]
    pub fn windows_pipe_name(session_id: u64) -> String {
        format!(r"\\.\pipe\troy-disk-helper-{session_id}")
    }

    #[must_use]
    pub fn windows_random_pipe_name() -> String {
        let pid = std::process::id();
        let seq = PIPE_SESSION_SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        format!(r"\\.\pipe\troy-disk-helper-{pid}-{seq}-{nanos:032x}")
    }

    #[must_use]
    pub fn for_windows(helper_exe: &Path, pipe_name: &str) -> Self {
        Self {
            program: helper_exe.to_string_lossy().into_owned(),
            args: vec![
                "--pipe".to_string(),
                pipe_name.to_string(),
                "--sddl".to_string(),
                WINDOWS_PIPE_SDDL.to_string(),
            ],
            ipc_endpoint: pipe_name.to_string(),
            security_descriptor: Some(WINDOWS_PIPE_SDDL.to_string()),
        }
    }

    #[must_use]
    pub fn for_windows_elevated(
        helper_exe: &Path,
        pipe_name: &str,
        user_sid: Option<&str>,
        parent_pid: u32,
    ) -> Self {
        let sddl = build_windows_pipe_sddl(user_sid);
        Self {
            program: helper_exe.to_string_lossy().into_owned(),
            args: vec![
                "--pipe".to_string(),
                pipe_name.to_string(),
                "--sddl".to_string(),
                sddl.clone(),
                "--parent-pid".to_string(),
                parent_pid.to_string(),
            ],
            ipc_endpoint: pipe_name.to_string(),
            security_descriptor: Some(sddl),
        }
    }

    #[must_use]
    pub fn for_linux(helper_exe: &Path, socket_path: &str) -> Self {
        Self {
            program: "pkexec".to_string(),
            args: vec![
                helper_exe.to_string_lossy().into_owned(),
                "--socket".to_string(),
                socket_path.to_string(),
            ],
            ipc_endpoint: socket_path.to_string(),
            security_descriptor: None,
        }
    }

    #[must_use]
    pub fn for_linux_elevated(
        helper_exe: &Path,
        socket_path: &str,
        parent_pid: u32,
    ) -> Self {
        Self {
            program: "pkexec".to_string(),
            args: vec![
                helper_exe.to_string_lossy().into_owned(),
                "--socket".to_string(),
                socket_path.to_string(),
                "--parent-pid".to_string(),
                parent_pid.to_string(),
            ],
            ipc_endpoint: socket_path.to_string(),
            security_descriptor: None,
        }
    }
}

pub struct ManagedChildGuard {
    child: Option<Child>,
    stderr_tail: Arc<Mutex<Vec<u8>>>,
    stderr_thread: Option<JoinHandle<()>>,
    grace_timeout: Duration,
    #[cfg(windows)]
    _job: Option<win_platform::OwnedJobObject>,
}

impl ManagedChildGuard {
    pub fn spawn(cmd: &mut Command) -> Result<Self, String> {
        Self::spawn_with_grace(cmd, GRACEFUL_EXIT_TIMEOUT)
    }

    pub fn spawn_with_grace(cmd: &mut Command, grace_timeout: Duration) -> Result<Self, String> {
        cmd.stderr(Stdio::piped());
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn child process: {e}"))?;

        #[cfg(windows)]
        let job = win_platform::OwnedJobObject::create_kill_on_close().inspect(|j| {
            let _ = j.assign_child(&child);
        });

        let stderr_tail = Arc::new(Mutex::new(Vec::new()));
        let stderr_thread = child.stderr.take().map(|mut stderr| {
            let tail_ref = Arc::clone(&stderr_tail);
            std::thread::spawn(move || {
                let mut buf = [0u8; 1024];
                loop {
                    match stderr.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            if let Ok(mut guard) = tail_ref.lock() {
                                guard.extend_from_slice(&buf[..n]);
                                if guard.len() > MAX_STDERR_TAIL_BYTES {
                                    let drop_n = guard.len() - MAX_STDERR_TAIL_BYTES;
                                    guard.drain(..drop_n);
                                }
                            }
                        }
                        Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
            })
        });

        Ok(Self {
            child: Some(child),
            stderr_tail,
            stderr_thread,
            grace_timeout,
            #[cfg(windows)]
            _job: job,
        })
    }

    pub fn take_stdin(&mut self) -> Option<ChildStdin> {
        self.child.as_mut().and_then(|c| c.stdin.take())
    }

    pub fn take_stdout(&mut self) -> Option<ChildStdout> {
        self.child.as_mut().and_then(|c| c.stdout.take())
    }

    #[must_use]
    pub fn id(&self) -> Option<u32> {
        self.child.as_ref().map(Child::id)
    }

    pub fn shutdown_and_collect(&mut self) -> (Option<ExitStatus>, String) {
        let mut status = None;
        if let Some(mut child) = self.child.take() {
            let _ = child.stdin.take();
            let deadline = Instant::now() + self.grace_timeout;
            loop {
                match child.try_wait() {
                    Ok(Some(st)) => {
                        status = Some(st);
                        break;
                    }
                    Ok(None) => {
                        if Instant::now() >= deadline {
                            let _ = child.kill();
                            status = child.wait().ok();
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => {
                        let _ = child.kill();
                        status = child.wait().ok();
                        break;
                    }
                }
            }
        }
        if let Some(handle) = self.stderr_thread.take() {
            let _ = handle.join();
        }
        let tail = self
            .stderr_tail
            .lock()
            .map(|g| String::from_utf8_lossy(&g).trim().to_string())
            .unwrap_or_default();
        (status, tail)
    }
}

impl Drop for ManagedChildGuard {
    fn drop(&mut self) {
        let _ = self.shutdown_and_collect();
    }
}

pub trait PrivilegeHelper: Send + Sync {
    fn scan_privileged(
        &self,
        req: HelperRequest,
        tx: Sender<ScanStreamEvent>,
        cancel: CancellationToken,
    ) -> Result<(), String>;
}

#[derive(Debug, Clone)]
pub struct MockPrivilegeHelper {
    events: Vec<ScanStreamEvent>,
    error: Option<String>,
}

impl MockPrivilegeHelper {
    #[must_use]
    pub fn with_events(events: Vec<ScanStreamEvent>) -> Self {
        Self {
            events,
            error: None,
        }
    }

    #[must_use]
    pub fn failing(error: impl Into<String>) -> Self {
        Self {
            events: Vec::new(),
            error: Some(error.into()),
        }
    }
}

impl PrivilegeHelper for MockPrivilegeHelper {
    fn scan_privileged(
        &self,
        _req: HelperRequest,
        tx: Sender<ScanStreamEvent>,
        cancel: CancellationToken,
    ) -> Result<(), String> {
        if let Some(err) = &self.error {
            return Err(err.clone());
        }
        for ev in &self.events {
            if cancel.is_cancelled() {
                let _ = tx.send(ScanStreamEvent::Cancelled { request_id: 0 });
                return Ok(());
            }
            tx.send(ev.clone())
                .map_err(|e| format!("channel closed: {e}"))?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct SubprocessPrivilegeHelper {
    helper_exe: PathBuf,
    auto_reconnect: bool,
}

impl SubprocessPrivilegeHelper {
    #[must_use]
    pub fn new(helper_exe: impl Into<PathBuf>) -> Self {
        Self {
            helper_exe: helper_exe.into(),
            auto_reconnect: true,
        }
    }

    #[must_use]
    pub const fn with_auto_reconnect(mut self, enabled: bool) -> Self {
        self.auto_reconnect = enabled;
        self
    }

    #[must_use]
    pub fn helper_exe(&self) -> &Path {
        &self.helper_exe
    }

    pub fn scan_privileged_rich(
        &self,
        req: HelperRequest,
        tx: Sender<ScanStreamEvent>,
        cancel: CancellationToken,
    ) -> Result<(), Box<RichError>> {
        self.run_with_optional_reconnect(req, &tx, &cancel)
            .map_err(|e| Box::new(e.to_rich_error()))
    }

    fn run_single_attempt(
        &self,
        req: &HelperRequest,
        tx: &Sender<ScanStreamEvent>,
        cancel: &CancellationToken,
    ) -> Result<(), IpcSessionError> {
        let mut cmd = Command::new(&self.helper_exe);
        cmd.arg("--stdio-ipc")
            .arg("--parent-pid")
            .arg(std::process::id().to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());

        let mut guard = ManagedChildGuard::spawn(&mut cmd).map_err(|e| {
            IpcSessionError::SpawnFailed(format!("{}: {e}", self.helper_exe.display()))
        })?;

        let stdin = guard
            .take_stdin()
            .ok_or_else(|| IpcSessionError::SpawnFailed("helper stdin unavailable".to_string()))?;
        let mut stdout = guard
            .take_stdout()
            .ok_or_else(|| IpcSessionError::SpawnFailed("helper stdout unavailable".to_string()))?;

        let res = drive_ipc_session_duplex(req, &mut stdout, stdin, tx, cancel);
        let (exit_status, stderr_tail) = guard.shutdown_and_collect();
        let exit_code = exit_status.and_then(|s| s.code());

        match res {
            Ok(()) => Ok(()),
            Err(IpcSessionError::UnexpectedHelperDisconnect { request_id, .. }) => {
                Err(IpcSessionError::UnexpectedHelperDisconnect {
                    request_id,
                    stderr_tail,
                    exit_code,
                })
            }
            Err(other) => Err(other),
        }
    }

    fn run_with_optional_reconnect(
        &self,
        req: HelperRequest,
        tx: &Sender<ScanStreamEvent>,
        cancel: &CancellationToken,
    ) -> Result<(), IpcSessionError> {
        let can_retry_request = matches!(
            req,
            HelperRequest::GetVolumeStats { .. } | HelperRequest::ScanPath { .. }
        );
        match self.run_single_attempt(&req, tx, cancel) {
            Ok(()) => Ok(()),
            Err(IpcSessionError::UnexpectedHelperDisconnect { .. })
                if self.auto_reconnect && can_retry_request && !cancel.is_cancelled() =>
            {
                std::thread::sleep(RECONNECT_BACKOFF_DELAY);
                self.run_single_attempt(&req, tx, cancel)
            }
            Err(err) => Err(err),
        }
    }
}

fn request_id_of(req: &HelperRequest) -> u64 {
    match req {
        HelperRequest::ScanPath { request_id, .. }
        | HelperRequest::Cancel { request_id }
        | HelperRequest::GetVolumeStats { request_id, .. } => *request_id,
    }
}

fn is_terminal_event(ev: &ScanStreamEvent) -> bool {
    matches!(
        ev,
        ScanStreamEvent::Completed { .. }
            | ScanStreamEvent::Error { .. }
            | ScanStreamEvent::Cancelled { .. }
    )
}

pub fn drive_ipc_session_duplex<R: Read, W: Write + Send>(
    req: &HelperRequest,
    reader: &mut R,
    writer: W,
    tx: &Sender<ScanStreamEvent>,
    cancel: &CancellationToken,
) -> Result<(), IpcSessionError> {
    let req_id = request_id_of(req);
    let writer_mutex = Mutex::new(writer);
    let session_done = AtomicBool::new(false);
    let cancel_sent = AtomicBool::new(false);

    {
        let mut w = writer_mutex
            .lock()
            .map_err(|_| IpcSessionError::Protocol("writer mutex poisoned".to_string()))?;
        write_frame(&mut *w, req).map_err(IpcSessionError::Protocol)?;
    }

    std::thread::scope(|scope| {
        let writer_ref = &writer_mutex;
        let done_ref = &session_done;
        let sent_ref = &cancel_sent;

        let watcher = scope.spawn(move || {
            while !done_ref.load(Ordering::Acquire) {
                if cancel.is_cancelled() && !sent_ref.swap(true, Ordering::AcqRel) {
                    if let Ok(mut w) = writer_ref.lock() {
                        let _ = write_frame(&mut *w, &HelperRequest::Cancel { request_id: req_id });
                    }
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        });

        let mut session_err = None;

        loop {
            match read_frame::<ScanStreamEvent, _>(reader) {
                Ok(Some(ev)) => {
                    let terminal = is_terminal_event(&ev);
                    if tx.send(ev).is_err() {
                        if !sent_ref.swap(true, Ordering::AcqRel) {
                            if let Ok(mut w) = writer_ref.lock() {
                                let _ = write_frame(
                                    &mut *w,
                                    &HelperRequest::Cancel { request_id: req_id },
                                );
                            }
                        }
                        session_err = Some(IpcSessionError::ChannelClosed);
                        break;
                    }
                    if terminal {
                        break;
                    }
                }
                Ok(None) => {
                    session_err = Some(IpcSessionError::UnexpectedHelperDisconnect {
                        request_id: req_id,
                        stderr_tail: String::new(),
                        exit_code: None,
                    });
                    break;
                }
                Err(err) => {
                    session_err = Some(IpcSessionError::Protocol(err));
                    break;
                }
            }
        }

        done_ref.store(true, Ordering::Release);
        let _ = watcher.join();

        if let Some(err) = session_err {
            return Err(err);
        }
        Ok(())
    })
}

pub fn drive_ipc_session<R: Read, W: Write>(
    req: &HelperRequest,
    reader: &mut R,
    writer: &mut W,
    tx: &Sender<ScanStreamEvent>,
    cancel: &CancellationToken,
) -> Result<(), String> {
    let req_id = request_id_of(req);
    write_frame(writer, req)?;

    let mut sent_cancel = false;
    let mut saw_terminal = false;
    while let Some(ev) = read_frame::<ScanStreamEvent, _>(reader)? {
        let terminal = is_terminal_event(&ev);
        if tx.send(ev).is_err() {
            if !sent_cancel {
                let _ = write_frame(writer, &HelperRequest::Cancel { request_id: req_id });
            }
            return Err(IpcSessionError::ChannelClosed.to_string());
        }
        if terminal {
            saw_terminal = true;
            break;
        }
        if cancel.is_cancelled() && !sent_cancel {
            sent_cancel = true;
            let _ = write_frame(writer, &HelperRequest::Cancel { request_id: req_id });
        }
    }
    if !saw_terminal {
        return Err(IpcSessionError::UnexpectedHelperDisconnect {
            request_id: req_id,
            stderr_tail: String::new(),
            exit_code: None,
        }
        .to_string());
    }
    Ok(())
}

impl PrivilegeHelper for SubprocessPrivilegeHelper {
    fn scan_privileged(
        &self,
        req: HelperRequest,
        tx: Sender<ScanStreamEvent>,
        cancel: CancellationToken,
    ) -> Result<(), String> {
        self.run_with_optional_reconnect(req, &tx, &cancel)
            .map_err(|e| e.to_string())
    }
}

#[derive(Debug, Clone)]
pub struct ElevatedPrivilegeHelper {
    helper_exe: PathBuf,
    connect_timeout: Duration,
}

impl ElevatedPrivilegeHelper {
    #[must_use]
    pub fn new(helper_exe: impl Into<PathBuf>) -> Self {
        Self {
            helper_exe: helper_exe.into(),
            connect_timeout: Duration::from_secs(30),
        }
    }

    #[must_use]
    pub const fn with_connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = timeout;
        self
    }

    #[must_use]
    pub fn helper_exe(&self) -> &Path {
        &self.helper_exe
    }

    #[cfg(windows)]
    fn run_windows_elevated_with<F>(
        &self,
        req: &HelperRequest,
        tx: &Sender<ScanStreamEvent>,
        cancel: &CancellationToken,
        launcher: F,
    ) -> Result<(), String>
    where
        F: FnOnce(&Path, &[String]) -> Result<win_platform::OwnedWinHandle, String>,
    {
        let pipe_name = ElevationCommandSpec::windows_random_pipe_name();
        let user_sid = current_user_sid_string();
        let spec = ElevationCommandSpec::for_windows_elevated(
            &self.helper_exe,
            &pipe_name,
            user_sid.as_deref(),
            std::process::id(),
        );
        let sddl = spec
            .security_descriptor
            .as_deref()
            .unwrap_or(WINDOWS_PIPE_SDDL);
        let server = win_platform::WindowsNamedPipeServer::create(&pipe_name, sddl)?;
        let proc_handle = launcher(&self.helper_exe, &spec.args)?;
        let _job = win_platform::OwnedJobObject::create_kill_on_close().inspect(|j| {
            let _ = j.assign_handle(proc_handle.0);
        });
        let (mut reader, writer) = server.accept(self.connect_timeout)?;
        drive_ipc_session_duplex(req, &mut reader, writer, tx, cancel)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

#[cfg(unix)]
struct UnixSocketCleanupGuard(PathBuf);

#[cfg(unix)]
impl Drop for UnixSocketCleanupGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

impl PrivilegeHelper for ElevatedPrivilegeHelper {
    fn scan_privileged(
        &self,
        req: HelperRequest,
        tx: Sender<ScanStreamEvent>,
        cancel: CancellationToken,
    ) -> Result<(), String> {
        #[cfg(windows)]
        {
            self.run_windows_elevated_with(
                &req,
                &tx,
                &cancel,
                win_platform::launch_elevated_runas,
            )
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            use std::os::unix::net::UnixListener;

            let seq = PIPE_SESSION_SEQ.fetch_add(1, Ordering::Relaxed);
            let socket_path = std::env::temp_dir().join(format!(
                "troy-disk-helper-{}-{seq}.sock",
                std::process::id()
            ));
            let _ = std::fs::remove_file(&socket_path);
            let listener = UnixListener::bind(&socket_path)
                .map_err(|e| format!("failed to bind unix socket: {e}"))?;
            let _sock_guard = UnixSocketCleanupGuard(socket_path.clone());
            std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600))
                .map_err(|e| format!("failed to chmod 0600 unix socket: {e}"))?;
            listener
                .set_nonblocking(true)
                .map_err(|e| format!("failed to set unix socket nonblocking: {e}"))?;

            let spec = ElevationCommandSpec::for_linux_elevated(
                &self.helper_exe,
                &socket_path.to_string_lossy(),
                std::process::id(),
            );
            let mut cmd = Command::new(&spec.program);
            cmd.args(&spec.args);
            let mut child_guard = ManagedChildGuard::spawn(&mut cmd)?;

            let deadline = Instant::now() + self.connect_timeout;
            let stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(e) if e.kind() == ErrorKind::WouldBlock => {
                        if Instant::now() >= deadline {
                            let (_, stderr_tail) = child_guard.shutdown_and_collect();
                            return Err(format!(
                                "timed out waiting for pkexec helper connection: {stderr_tail}"
                            ));
                        }
                        std::thread::sleep(Duration::from_millis(15));
                    }
                    Err(e) => {
                        let (_, stderr_tail) = child_guard.shutdown_and_collect();
                        return Err(format!("unix socket accept failed: {e} ({stderr_tail})"));
                    }
                }
            };
            stream
                .set_nonblocking(false)
                .map_err(|e| format!("failed to set unix stream blocking: {e}"))?;
            let writer = stream
                .try_clone()
                .map_err(|e| format!("failed to clone unix stream: {e}"))?;
            let mut reader = stream;

            let res = drive_ipc_session_duplex(&req, &mut reader, writer, &tx, &cancel);
            let (exit_status, stderr_tail) = child_guard.shutdown_and_collect();
            let exit_code = exit_status.and_then(|s| s.code());
            match res {
                Ok(_) => Ok(()),
                Err(IpcSessionError::UnexpectedHelperDisconnect { request_id, .. }) => {
                    Err(IpcSessionError::UnexpectedHelperDisconnect {
                        request_id,
                        stderr_tail,
                        exit_code,
                    }
                    .to_string())
                }
                Err(err) => Err(err.to_string()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use troy_model::HiddenSpaceBreakdown;

    struct InterruptOnceReader {
        data: Vec<u8>,
        pos: usize,
        interrupted_header: bool,
        interrupted_payload: bool,
    }

    impl Read for InterruptOnceReader {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.pos < 4 && !self.interrupted_header {
                self.interrupted_header = true;
                return Err(std::io::Error::from(ErrorKind::Interrupted));
            }
            if self.pos >= 4 && !self.interrupted_payload {
                self.interrupted_payload = true;
                return Err(std::io::Error::from(ErrorKind::Interrupted));
            }
            let rem = self.data.len().saturating_sub(self.pos);
            let n = rem.min(buf.len()).min(2);
            buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
            self.pos += n;
            Ok(n)
        }
    }

    #[test]
    fn frame_roundtrip_eintr_and_clean_eof() {
        let mut buf = Vec::new();
        let req = HelperRequest::ScanPath {
            request_id: 7,
            path: PathBuf::from(r"C:\"),
            follow_volume_boundary: true,
        };
        write_frame(&mut buf, &req).expect("write");
        write_frame(&mut buf, &HelperRequest::Cancel { request_id: 7 }).expect("write 2");

        let mut reader = InterruptOnceReader {
            data: buf,
            pos: 0,
            interrupted_header: false,
            interrupted_payload: false,
        };
        let first: Option<HelperRequest> = read_frame(&mut reader).expect("read 1");
        let second: Option<HelperRequest> = read_frame(&mut reader).expect("read 2");
        let third: Option<HelperRequest> = read_frame(&mut reader).expect("eof");

        assert_eq!(first, Some(req));
        assert_eq!(second, Some(HelperRequest::Cancel { request_id: 7 }));
        assert_eq!(third, None);
    }

    #[test]
    fn frame_errors_on_truncation_forged_length_and_oversize() {
        let mut short_hdr = Cursor::new(vec![1u8, 2u8]);
        assert!(read_frame::<HelperRequest, _>(&mut short_hdr).is_err());

        let too_big = ((MAX_IPC_FRAME_BYTES as u32) + 1).to_le_bytes();
        let mut big_cursor = Cursor::new(too_big.to_vec());
        let err = read_frame::<HelperRequest, _>(&mut big_cursor).unwrap_err();
        assert!(err.contains("exceeds limit"));

        let mut forged = Vec::from((MAX_IPC_FRAME_BYTES as u32).to_le_bytes());
        forged.extend_from_slice(&[1, 2, 3]);
        let mut forged_cursor = Cursor::new(forged);
        let err = read_frame::<HelperRequest, _>(&mut forged_cursor).unwrap_err();
        assert!(err.contains("truncated"));

        let mut req_too_big = Cursor::new(((MAX_REQUEST_FRAME_BYTES as u32) + 1).to_le_bytes().to_vec());
        assert!(read_frame_limited::<HelperRequest, _>(&mut req_too_big, MAX_REQUEST_FRAME_BYTES)
            .unwrap_err()
            .contains("exceeds limit"));

        let mut short_payload = Vec::from(10u32.to_le_bytes());
        short_payload.extend_from_slice(&[1, 2, 3]);
        let mut sp_cursor = Cursor::new(short_payload);
        assert!(read_frame::<HelperRequest, _>(&mut sp_cursor).is_err());

        let mut bad = Vec::from(1u32.to_le_bytes());
        bad.push(0xFF);
        let mut bad_cursor = Cursor::new(bad);
        assert!(read_frame::<HelperRequest, _>(&mut bad_cursor).is_err());

        let huge = vec![0u8; MAX_IPC_FRAME_BYTES + 1];
        let mut out = Vec::new();
        let write_err = write_frame(&mut out, &huge).unwrap_err();
        assert!(write_err.contains("too large"));
        assert!(out.is_empty());
    }

    #[test]
    fn elevation_command_spec_and_sddl_builders() {
        let pipe = ElevationCommandSpec::windows_pipe_name(42);
        assert_eq!(pipe, r"\\.\pipe\troy-disk-helper-42");

        let rand1 = ElevationCommandSpec::windows_random_pipe_name();
        let rand2 = ElevationCommandSpec::windows_random_pipe_name();
        assert!(rand1.starts_with(r"\\.\pipe\troy-disk-helper-"));
        assert_ne!(rand1, rand2);

        let win = ElevationCommandSpec::for_windows(Path::new(r"C:\Troy\helper.exe"), &pipe);
        assert_eq!(win.program, r"C:\Troy\helper.exe");
        assert_eq!(win.ipc_endpoint, pipe);
        assert_eq!(win.security_descriptor.as_deref(), Some(WINDOWS_PIPE_SDDL));
        assert!(win.args.contains(&"--sddl".to_string()));

        let sddl = build_windows_pipe_sddl(Some("S-1-5-21-100-200-300-1001"));
        assert_eq!(
            sddl,
            "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;S-1-5-21-100-200-300-1001)"
        );
        assert_eq!(build_windows_pipe_sddl(None), WINDOWS_PIPE_SDDL);
        assert_eq!(build_windows_pipe_sddl(Some("bad")), WINDOWS_PIPE_SDDL);

        let win_elev = ElevationCommandSpec::for_windows_elevated(
            Path::new(r"C:\Troy\helper.exe"),
            &pipe,
            Some("S-1-5-21-100-200-300-1001"),
            777,
        );
        assert_eq!(win_elev.security_descriptor.as_deref(), Some(sddl.as_str()));
        assert!(win_elev.args.contains(&"--parent-pid".to_string()));
        assert!(win_elev.args.contains(&"777".to_string()));

        let linux = ElevationCommandSpec::for_linux(
            Path::new(LINUX_HELPER_PATH),
            "/run/user/1000/troy-helper.sock",
        );
        assert_eq!(linux.program, "pkexec");
        assert_eq!(linux.args[0], LINUX_HELPER_PATH);
        assert_eq!(linux.ipc_endpoint, "/run/user/1000/troy-helper.sock");
        assert!(linux.security_descriptor.is_none());

        let linux_elev = ElevationCommandSpec::for_linux_elevated(
            Path::new(LINUX_HELPER_PATH),
            "/run/user/1000/troy-helper.sock",
            888,
        );
        assert!(linux_elev.args.contains(&"--parent-pid".to_string()));
        assert!(linux_elev.args.contains(&"888".to_string()));

        #[cfg(windows)]
        {
            let sid = current_user_sid_string().expect("current user SID on windows");
            assert!(sid.starts_with("S-1-"));
            assert_eq!(win_platform::quote_windows_arg("simple"), "simple");
            assert_eq!(
                win_platform::quote_windows_arg(r#"C:\My Path\"quote""#),
                r#""C:\My Path\\\"quote\"""#
            );
        }
    }

    #[test]
    fn ipc_session_error_rich_error_mapping() {
        let cases = [
            (
                IpcSessionError::SpawnFailed("not found".to_string()),
                RichErrorCode::ElevationRequiredOrCancelled,
            ),
            (
                IpcSessionError::Protocol("bad frame".to_string()),
                RichErrorCode::IpcProtocolFrameViolation,
            ),
            (
                IpcSessionError::UnexpectedHelperDisconnect {
                    request_id: 5,
                    stderr_tail: "fatal panic".to_string(),
                    exit_code: Some(101),
                },
                RichErrorCode::HelperUnexpectedDisconnect,
            ),
            (IpcSessionError::ChannelClosed, RichErrorCode::CancelledByUser),
            (
                IpcSessionError::ElevationFailed("cancelled".to_string()),
                RichErrorCode::ElevationRequiredOrCancelled,
            ),
        ];
        for (err, expected_code) in cases {
            let rich = err.to_rich_error();
            assert_eq!(rich.code, expected_code);
            assert_eq!(rich.subsystem, ErrorSubsystem::HelperIpc);
            assert!(!err.to_string().is_empty());
        }
    }

    #[test]
    fn mock_privilege_helper_streams_fails_and_cancels() {
        let evs = vec![
            ScanStreamEvent::Started {
                request_id: 1,
                root_path: PathBuf::from(r"C:\"),
                is_admin: true,
            },
            ScanStreamEvent::Completed {
                request_id: 1,
                total_files: 1,
                total_dirs: 1,
                total_allocated_bytes: 100,
                volume_used_bytes: 100,
                volume_total_bytes: 1000,
                hidden_space: HiddenSpaceBreakdown::default(),
            },
        ];
        let (tx, rx) = crossbeam_channel::unbounded();
        let helper = MockPrivilegeHelper::with_events(evs.clone());
        helper
            .scan_privileged(
                HelperRequest::Cancel { request_id: 1 },
                tx,
                CancellationToken::new(),
            )
            .expect("ok");
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), evs);

        let (tx2, rx2) = crossbeam_channel::unbounded();
        let cancel = CancellationToken::new();
        cancel.cancel();
        helper
            .scan_privileged(HelperRequest::Cancel { request_id: 1 }, tx2, cancel)
            .expect("cancelled ok");
        assert!(matches!(
            rx2.try_iter().next(),
            Some(ScanStreamEvent::Cancelled { .. })
        ));

        let (tx3, _rx3) = crossbeam_channel::unbounded();
        let fail = MockPrivilegeHelper::failing("no permission");
        assert!(fail
            .scan_privileged(
                HelperRequest::Cancel { request_id: 1 },
                tx3,
                CancellationToken::new()
            )
            .is_err());
    }

    #[test]
    fn subprocess_and_elevated_helpers_report_missing_binary() {
        let helper = SubprocessPrivilegeHelper::new("nonexistent-troy-disk-helper-xyz")
            .with_auto_reconnect(false);
        assert_eq!(
            helper.helper_exe(),
            Path::new("nonexistent-troy-disk-helper-xyz")
        );
        let (tx, _rx) = crossbeam_channel::unbounded();
        let err = helper
            .scan_privileged(
                HelperRequest::Cancel { request_id: 1 },
                tx,
                CancellationToken::new(),
            )
            .unwrap_err();
        assert!(err.contains("failed to spawn helper"));

        let (tx2, _rx2) = crossbeam_channel::unbounded();
        let rich = helper
            .scan_privileged_rich(
                HelperRequest::Cancel { request_id: 1 },
                tx2,
                CancellationToken::new(),
            )
            .unwrap_err();
        assert_eq!(rich.code, RichErrorCode::ElevationRequiredOrCancelled);

        let elev = ElevatedPrivilegeHelper::new("nonexistent-troy-disk-helper-xyz")
            .with_connect_timeout(Duration::from_millis(100));
        assert_eq!(
            elev.helper_exe(),
            Path::new("nonexistent-troy-disk-helper-xyz")
        );
    }

    #[test]
    fn drive_ipc_session_streams_sends_cancel_and_rejects_premature_eof() {
        let mut incoming = Vec::new();
        write_frame(
            &mut incoming,
            &ScanStreamEvent::Started {
                request_id: 9,
                root_path: PathBuf::from(r"C:\"),
                is_admin: true,
            },
        )
        .expect("write started");
        write_frame(&mut incoming, &ScanStreamEvent::Cancelled { request_id: 9 })
            .expect("write cancelled");

        let mut outgoing = Vec::new();
        let cancel = CancellationToken::new();
        cancel.cancel();
        let (tx, rx) = crossbeam_channel::unbounded();
        let req = HelperRequest::ScanPath {
            request_id: 9,
            path: PathBuf::from(r"C:\"),
            follow_volume_boundary: false,
        };
        drive_ipc_session(&req, &mut Cursor::new(incoming), &mut outgoing, &tx, &cancel)
            .expect("session ok");

        let received: Vec<_> = rx.try_iter().collect();
        assert_eq!(received.len(), 2);
        assert!(matches!(received[0], ScanStreamEvent::Started { request_id: 9, .. }));
        assert!(matches!(received[1], ScanStreamEvent::Cancelled { request_id: 9 }));

        let mut out_cur = Cursor::new(outgoing);
        let sent_req: Option<HelperRequest> = read_frame(&mut out_cur).expect("req");
        let sent_cancel: Option<HelperRequest> = read_frame(&mut out_cur).expect("cancel");
        assert_eq!(sent_req, Some(req));
        assert_eq!(sent_cancel, Some(HelperRequest::Cancel { request_id: 9 }));

        let mut comp_in = Vec::new();
        write_frame(
            &mut comp_in,
            &ScanStreamEvent::Completed {
                request_id: 10,
                total_files: 0,
                total_dirs: 0,
                total_allocated_bytes: 0,
                volume_used_bytes: 0,
                volume_total_bytes: 0,
                hidden_space: HiddenSpaceBreakdown::default(),
            },
        )
        .expect("write completed");
        let mut comp_out = Vec::new();
        let (tx2, rx2) = crossbeam_channel::unbounded();
        let stats_req = HelperRequest::GetVolumeStats {
            request_id: 10,
            path: PathBuf::from(r"C:\"),
        };
        drive_ipc_session(
            &stats_req,
            &mut Cursor::new(comp_in),
            &mut comp_out,
            &tx2,
            &CancellationToken::new(),
        )
        .expect("completed ok");
        assert_eq!(rx2.try_iter().count(), 1);
    }

    #[test]
    fn drive_ipc_session_handles_error_and_reports_unexpected_disconnect_on_eof() {
        let mut err_in = Vec::new();
        write_frame(
            &mut err_in,
            &ScanStreamEvent::Error {
                request_id: 11,
                kind: troy_model::ScanErrorKind::Io,
                message: "disk read error".to_string(),
            },
        )
        .expect("write error");
        let mut err_out = Vec::new();
        let (tx, rx) = crossbeam_channel::unbounded();
        let req = HelperRequest::Cancel { request_id: 11 };
        drive_ipc_session(
            &req,
            &mut Cursor::new(err_in),
            &mut err_out,
            &tx,
            &CancellationToken::new(),
        )
        .expect("error event ok");
        assert!(matches!(
            rx.try_iter().next(),
            Some(ScanStreamEvent::Error { request_id: 11, .. })
        ));

        let mut eof_out = Vec::new();
        let (tx2, _rx2) = crossbeam_channel::unbounded();
        let err = drive_ipc_session(
            &req,
            &mut Cursor::new(Vec::<u8>::new()),
            &mut eof_out,
            &tx2,
            &CancellationToken::new(),
        )
        .unwrap_err();
        assert!(err.contains("UnexpectedHelperDisconnect"));

        let (tx3, _rx3) = crossbeam_channel::unbounded();
        let duplex_err = drive_ipc_session_duplex(
            &req,
            &mut Cursor::new(Vec::<u8>::new()),
            Vec::<u8>::new(),
            &tx3,
            &CancellationToken::new(),
        )
        .unwrap_err();
        assert!(matches!(
            duplex_err,
            IpcSessionError::UnexpectedHelperDisconnect { request_id: 11, .. }
        ));
    }

    #[test]
    fn managed_child_guard_captures_stderr_and_kills_on_drop() {
        #[cfg(windows)]
        let mut cmd = {
            let mut c = Command::new("cmd");
            c.args(["/C", "echo helper-stderr-marker 1>&2 && exit /B 7"]);
            c
        };
        #[cfg(unix)]
        let mut cmd = {
            let mut c = Command::new("sh");
            c.args(["-c", "echo helper-stderr-marker 1>&2; exit 7"]);
            c
        };

        let mut guard = ManagedChildGuard::spawn(&mut cmd).expect("spawn");
        assert!(guard.id().is_some());
        let (status, tail) = guard.shutdown_and_collect();
        assert_eq!(status.and_then(|s| s.code()), Some(7));
        assert!(tail.contains("helper-stderr-marker"));
    }

    struct InterruptAndChunkWriter {
        buf: Vec<u8>,
        interrupted_write: bool,
        interrupted_flush: bool,
    }

    impl Write for InterruptAndChunkWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if !self.interrupted_write {
                self.interrupted_write = true;
                return Err(std::io::Error::from(ErrorKind::Interrupted));
            }
            self.buf.push(buf[0]);
            Ok(1)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            if !self.interrupted_flush {
                self.interrupted_flush = true;
                return Err(std::io::Error::from(ErrorKind::Interrupted));
            }
            Ok(())
        }
    }

    struct WriteZeroWriter;

    impl Write for WriteZeroWriter {
        fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
            Ok(0)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    struct FailWriter {
        fail_on_write: bool,
        fail_on_flush: bool,
    }

    impl Write for FailWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if self.fail_on_write {
                return Err(std::io::Error::new(ErrorKind::BrokenPipe, "write broken"));
            }
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            if self.fail_on_flush {
                return Err(std::io::Error::new(ErrorKind::BrokenPipe, "flush broken"));
            }
            Ok(())
        }
    }

    struct FailHeaderReader;

    impl Read for FailHeaderReader {
        fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::new(ErrorKind::BrokenPipe, "hdr broken"))
        }
    }

    struct FailPayloadReader {
        header: [u8; 4],
        pos: usize,
    }

    impl Read for FailPayloadReader {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.pos < self.header.len() {
                let n = (self.header.len() - self.pos).min(buf.len());
                buf[..n].copy_from_slice(&self.header[self.pos..self.pos + n]);
                self.pos += n;
                return Ok(n);
            }
            Err(std::io::Error::new(ErrorKind::BrokenPipe, "payload broken"))
        }
    }

    struct SharedBufferWriter {
        inner: Arc<Mutex<Vec<u8>>>,
    }

    impl Write for SharedBufferWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            let mut guard = self.inner.lock().expect("lock shared writer");
            guard.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    struct ChannelReader {
        rx: crossbeam_channel::Receiver<Vec<u8>>,
        cur: Vec<u8>,
        pos: usize,
    }

    impl Read for ChannelReader {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            while self.pos >= self.cur.len() {
                match self.rx.recv() {
                    Ok(chunk) => {
                        self.cur = chunk;
                        self.pos = 0;
                    }
                    Err(_) => return Ok(0),
                }
            }
            let n = (self.cur.len() - self.pos).min(buf.len());
            buf[..n].copy_from_slice(&self.cur[self.pos..self.pos + n]);
            self.pos += n;
            Ok(n)
        }
    }

    #[test]
    fn write_and_read_frame_handle_eintr_write_zero_and_io_errors() {
        let req = HelperRequest::Cancel { request_id: 77 };

        let mut icw = InterruptAndChunkWriter {
            buf: Vec::new(),
            interrupted_write: false,
            interrupted_flush: false,
        };
        write_frame(&mut icw, &req).expect("write with eintr");
        assert!(icw.interrupted_write);
        assert!(icw.interrupted_flush);
        let decoded: Option<HelperRequest> = read_frame(&mut Cursor::new(icw.buf)).expect("read");
        assert_eq!(decoded, Some(req.clone()));

        let err_zero = write_frame(&mut WriteZeroWriter, &req).unwrap_err();
        assert!(err_zero.contains("IPC write header error"));

        let mut fw_write = FailWriter {
            fail_on_write: true,
            fail_on_flush: false,
        };
        let err_write = write_frame(&mut fw_write, &req).unwrap_err();
        assert!(err_write.contains("IPC write header error"));

        let mut fw_flush = FailWriter {
            fail_on_write: false,
            fail_on_flush: true,
        };
        let err_flush = write_frame(&mut fw_flush, &req).unwrap_err();
        assert!(err_flush.contains("IPC flush error"));

        let err_hdr = read_frame::<HelperRequest, _>(&mut FailHeaderReader).unwrap_err();
        assert!(err_hdr.contains("IPC read header error"));

        let mut fpr = FailPayloadReader {
            header: 12u32.to_le_bytes(),
            pos: 0,
        };
        let err_pay = read_frame::<HelperRequest, _>(&mut fpr).unwrap_err();
        assert!(err_pay.contains("truncated IPC frame payload"));
    }

    #[test]
    fn ipc_session_error_display_empty_stderr_and_mock_channel_closed() {
        let no_stderr = IpcSessionError::UnexpectedHelperDisconnect {
            request_id: 3,
            stderr_tail: String::new(),
            exit_code: None,
        };
        let text = no_stderr.to_string();
        assert!(text.contains("request_id=3"));
        assert!(!text.contains(": "));
        let _: &dyn std::error::Error = &no_stderr;

        let helper = MockPrivilegeHelper::with_events(vec![ScanStreamEvent::Cancelled {
            request_id: 1,
        }]);
        let (tx, rx) = crossbeam_channel::unbounded();
        drop(rx);
        let err = helper
            .scan_privileged(
                HelperRequest::Cancel { request_id: 1 },
                tx,
                CancellationToken::new(),
            )
            .unwrap_err();
        assert!(err.contains("channel closed"));
    }

    #[test]
    fn drive_ipc_session_and_duplex_cover_cancel_channel_closed_and_protocol_errors() {
        let req = HelperRequest::ScanPath {
            request_id: 21,
            path: PathBuf::from(r"C:\"),
            follow_volume_boundary: true,
        };

        let mut single_in = Vec::new();
        write_frame(
            &mut single_in,
            &ScanStreamEvent::Started {
                request_id: 21,
                root_path: PathBuf::from(r"C:\"),
                is_admin: false,
            },
        )
        .expect("started");
        let mut single_out = Vec::new();
        let (tx_closed, rx_closed) = crossbeam_channel::unbounded();
        drop(rx_closed);
        let err = drive_ipc_session(
            &req,
            &mut Cursor::new(single_in.clone()),
            &mut single_out,
            &tx_closed,
            &CancellationToken::new(),
        )
        .unwrap_err();
        assert!(err.contains("channel closed"));
        let mut single_out_cur = Cursor::new(single_out);
        let _: Option<HelperRequest> = read_frame(&mut single_out_cur).expect("req");
        let cancel_msg: Option<HelperRequest> = read_frame(&mut single_out_cur).expect("cancel");
        assert_eq!(cancel_msg, Some(HelperRequest::Cancel { request_id: 21 }));

        let (tx_d1, _rx_d1) = crossbeam_channel::unbounded();
        let write_fail = drive_ipc_session_duplex(
            &req,
            &mut Cursor::new(Vec::<u8>::new()),
            FailWriter {
                fail_on_write: true,
                fail_on_flush: false,
            },
            &tx_d1,
            &CancellationToken::new(),
        )
        .unwrap_err();
        assert!(matches!(write_fail, IpcSessionError::Protocol(_)));

        let (tx_d2, _rx_d2) = crossbeam_channel::unbounded();
        let bad_frame = vec![1u8, 0, 0, 0, 0xFF];
        let proto_err = drive_ipc_session_duplex(
            &req,
            &mut Cursor::new(bad_frame),
            Vec::<u8>::new(),
            &tx_d2,
            &CancellationToken::new(),
        )
        .unwrap_err();
        assert!(matches!(proto_err, IpcSessionError::Protocol(_)));

        let (tx_d3, rx_d3) = crossbeam_channel::unbounded();
        drop(rx_d3);
        let shared_buf = Arc::new(Mutex::new(Vec::new()));
        let closed_err = drive_ipc_session_duplex(
            &req,
            &mut Cursor::new(single_in),
            SharedBufferWriter {
                inner: Arc::clone(&shared_buf),
            },
            &tx_d3,
            &CancellationToken::new(),
        )
        .unwrap_err();
        assert_eq!(closed_err, IpcSessionError::ChannelClosed);
        let written = shared_buf.lock().expect("lock").clone();
        let mut wcur = Cursor::new(written);
        let _: Option<HelperRequest> = read_frame(&mut wcur).expect("req");
        let cmsg: Option<HelperRequest> = read_frame(&mut wcur).expect("cancel");
        assert_eq!(cmsg, Some(HelperRequest::Cancel { request_id: 21 }));

        let (frame_tx, frame_rx) = crossbeam_channel::unbounded::<Vec<u8>>();
        let mut reader = ChannelReader {
            rx: frame_rx,
            cur: Vec::new(),
            pos: 0,
        };
        let cancel_tok = CancellationToken::new();
        let cancel_bg = cancel_tok.clone();
        let producer = std::thread::spawn(move || {
            let mut b1 = Vec::new();
            write_frame(
                &mut b1,
                &ScanStreamEvent::Started {
                    request_id: 21,
                    root_path: PathBuf::from(r"C:\"),
                    is_admin: true,
                },
            )
            .expect("b1");
            let _ = frame_tx.send(b1);
            std::thread::sleep(Duration::from_millis(25));
            cancel_bg.cancel();
            std::thread::sleep(Duration::from_millis(35));
            let mut b2 = Vec::new();
            write_frame(&mut b2, &ScanStreamEvent::Cancelled { request_id: 21 }).expect("b2");
            let _ = frame_tx.send(b2);
        });
        let duplex_out = Arc::new(Mutex::new(Vec::new()));
        let (tx_d4, rx_d4) = crossbeam_channel::unbounded();
        drive_ipc_session_duplex(
            &req,
            &mut reader,
            SharedBufferWriter {
                inner: Arc::clone(&duplex_out),
            },
            &tx_d4,
            &cancel_tok,
        )
        .expect("duplex ok");
        producer.join().expect("producer join");
        assert_eq!(rx_d4.try_iter().count(), 2);
        let out_bytes = duplex_out.lock().expect("lock").clone();
        let mut ocur = Cursor::new(out_bytes);
        let _: Option<HelperRequest> = read_frame(&mut ocur).expect("req");
        let async_cancel: Option<HelperRequest> = read_frame(&mut ocur).expect("async cancel");
        assert_eq!(async_cancel, Some(HelperRequest::Cancel { request_id: 21 }));
    }

    #[test]
    fn managed_child_guard_pipes_stderr_truncation_and_grace_kill() {
        #[cfg(windows)]
        {
            let mut cmd_pipes = Command::new("cmd");
            cmd_pipes
                .args(["/C", "exit /B 0"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped());
            let mut guard = ManagedChildGuard::spawn(&mut cmd_pipes).expect("spawn pipes");
            assert!(guard.take_stdin().is_some());
            assert!(guard.take_stdout().is_some());
            drop(guard);

            let mut cmd_big_err = Command::new("cmd");
            cmd_big_err.args([
                "/C",
                "for /L %i in (1,1,180) do @echo 01234567890123456789012345678901234567890123456789 1>&2",
            ]);
            let mut big_guard = ManagedChildGuard::spawn(&mut cmd_big_err).expect("spawn big err");
            let (_, tail) = big_guard.shutdown_and_collect();
            assert!(!tail.is_empty());
            assert!(tail.len() <= MAX_STDERR_TAIL_BYTES);

            let mut cmd_slow = Command::new("ping");
            cmd_slow.args(["-n", "10", "127.0.0.1"]).stdout(Stdio::null());
            let mut slow_guard =
                ManagedChildGuard::spawn_with_grace(&mut cmd_slow, Duration::from_millis(30))
                    .expect("spawn slow");
            let start = Instant::now();
            let (status, _) = slow_guard.shutdown_and_collect();
            assert!(status.is_some());
            assert!(start.elapsed() < Duration::from_secs(3));
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_named_pipe_server_overlapped_io_and_helpers() {
        use std::fs::OpenOptions;
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;

        let job = win_platform::OwnedJobObject::create_kill_on_close().expect("job");
        assert!(!job.assign_handle(std::ptr::null_mut()));
        assert!(!job.assign_handle(INVALID_HANDLE_VALUE));
        drop(win_platform::OwnedWinHandle(std::ptr::null_mut()));
        drop(win_platform::OwnedWinHandle(INVALID_HANDLE_VALUE));

        assert_eq!(win_platform::quote_windows_arg(""), r#""""#);
        assert_eq!(
            win_platform::quote_windows_arg(r"C:\a b\"),
            r#""C:\a b\\""#
        );

        assert!(win_platform::WindowsNamedPipeServer::create(
            &ElevationCommandSpec::windows_random_pipe_name(),
            "INVALID-SDDL"
        )
        .is_err());

        assert!(
            win_platform::WindowsNamedPipeServer::create("", WINDOWS_PIPE_SDDL).is_err()
        );

        let sid = current_user_sid_string();
        let sddl = build_windows_pipe_sddl(sid.as_deref());

        let timeout_pipe = ElevationCommandSpec::windows_random_pipe_name();
        let srv_timeout =
            win_platform::WindowsNamedPipeServer::create(&timeout_pipe, &sddl).expect("srv");
        let timeout_err = srv_timeout
            .accept(Duration::from_millis(25))
            .err()
            .expect("timeout err");
        assert!(timeout_err.contains("timed out"));

        let disc_pipe = ElevationCommandSpec::windows_random_pipe_name();
        let srv_disc =
            win_platform::WindowsNamedPipeServer::create(&disc_pipe, &sddl).expect("srv disc");
        srv_disc.disconnect();
        drop(srv_disc);

        let pre_pipe = ElevationCommandSpec::windows_random_pipe_name();
        let srv_pre =
            win_platform::WindowsNamedPipeServer::create(&pre_pipe, &sddl).expect("srv pre");
        let client_pre = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&pre_pipe)
            .expect("client pre connect");
        let (mut r_pre, mut w_pre) = srv_pre.accept(Duration::from_secs(2)).expect("accept pre");
        assert_eq!(r_pre.read(&mut []).expect("empty read"), 0);
        assert_eq!(w_pre.write(&[]).expect("empty write"), 0);
        drop(client_pre);
        assert_eq!(r_pre.read(&mut [0u8; 8]).expect("broken pipe eof"), 0);
        assert!(w_pre.write(&[1u8; 4]).is_err());
        w_pre.flush().expect("flush on broken pipe ok");

        let async_pipe = ElevationCommandSpec::windows_random_pipe_name();
        let srv_async =
            win_platform::WindowsNamedPipeServer::create(&async_pipe, &sddl).expect("srv async");
        let async_pipe_client = async_pipe.clone();
        let client_thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            let mut client = OpenOptions::new()
                .read(true)
                .write(true)
                .open(&async_pipe_client)
                .expect("client async connect");
            let mut large_buf = vec![0u8; 96 * 1024];
            std::thread::sleep(Duration::from_millis(25));
            client.read_exact(&mut large_buf).expect("read large");
            assert!(large_buf.iter().all(|&b| b == 0xAB));
            std::thread::sleep(Duration::from_millis(25));
            client.write_all(b"pong").expect("write pong");
            client.flush().expect("client flush");
            std::thread::sleep(Duration::from_millis(25));
            drop(client);
        });
        let (mut r_async, mut w_async) = srv_async
            .accept(Duration::from_secs(5))
            .expect("accept async");
        let big_payload = vec![0xABu8; 96 * 1024];
        w_async.write_all(&big_payload).expect("write large");
        w_async.flush().expect("flush ok");
        let mut pong = [0u8; 4];
        r_async.read_exact(&mut pong).expect("read pong pending");
        assert_eq!(&pong, b"pong");
        let mut eof_buf = [0u8; 4];
        assert_eq!(r_async.read(&mut eof_buf).expect("pending broken pipe eof"), 0);
        client_thread.join().expect("client join");
    }

    #[cfg(windows)]
    #[test]
    fn elevated_privilege_helper_windows_launcher_error_timeout_and_success() {
        use std::fs::OpenOptions;

        let elev = ElevatedPrivilegeHelper::new("fake-helper.exe")
            .with_connect_timeout(Duration::from_millis(40));
        let req = HelperRequest::GetVolumeStats {
            request_id: 55,
            path: PathBuf::from(r"C:\"),
        };

        let (tx1, _rx1) = crossbeam_channel::unbounded();
        let err_launch = elev
            .run_windows_elevated_with(&req, &tx1, &CancellationToken::new(), |_, _| {
                Err("uac denied".to_string())
            })
            .unwrap_err();
        assert_eq!(err_launch, "uac denied");

        let (tx2, _rx2) = crossbeam_channel::unbounded();
        let err_timeout = elev
            .run_windows_elevated_with(&req, &tx2, &CancellationToken::new(), |_, _| {
                Ok(win_platform::OwnedWinHandle(std::ptr::null_mut()))
            })
            .unwrap_err();
        assert!(err_timeout.contains("timed out"));

        let elev_ok = ElevatedPrivilegeHelper::new("fake-helper.exe")
            .with_connect_timeout(Duration::from_secs(5));
        let (tx3, rx3) = crossbeam_channel::unbounded();
        let client_handle = Arc::new(Mutex::new(None));
        let client_handle_ref = Arc::clone(&client_handle);
        elev_ok
            .run_windows_elevated_with(&req, &tx3, &CancellationToken::new(), move |_, args| {
                let pipe_idx = args
                    .iter()
                    .position(|a| a == "--pipe")
                    .expect("pipe arg")
                    + 1;
                let pipe_name = args[pipe_idx].clone();
                let handle = std::thread::spawn(move || {
                    let mut stream = OpenOptions::new()
                        .read(true)
                        .write(true)
                        .open(&pipe_name)
                        .expect("open pipe");
                    let got: Option<HelperRequest> = read_frame(&mut stream).expect("read req");
                    assert!(got.is_some());
                    write_frame(
                        &mut stream,
                        &ScanStreamEvent::Completed {
                            request_id: 55,
                            total_files: 3,
                            total_dirs: 1,
                            total_allocated_bytes: 4096,
                            volume_used_bytes: 4096,
                            volume_total_bytes: 8192,
                            hidden_space: HiddenSpaceBreakdown::default(),
                        },
                    )
                    .expect("write completed");
                });
                *client_handle_ref.lock().expect("lock") = Some(handle);
                Ok(win_platform::OwnedWinHandle(std::ptr::null_mut()))
            })
            .expect("elevated ok");
        if let Some(h) = client_handle.lock().expect("lock").take() {
            h.join().expect("join client");
        }
        let evs: Vec<_> = rx3.try_iter().collect();
        assert_eq!(evs.len(), 1);
        assert!(matches!(evs[0], ScanStreamEvent::Completed { request_id: 55, .. }));
    }

    #[cfg(windows)]
    #[test]
    fn subprocess_privilege_helper_covers_ok_protocol_err_and_reconnect() {
        let dir = std::env::temp_dir().join(format!(
            "troy-ipc-subproc-test-{}-{}",
            std::process::id(),
            PIPE_SESSION_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).expect("mkdir");

        let mut ok_bytes = Vec::new();
        write_frame(
            &mut ok_bytes,
            &ScanStreamEvent::Completed {
                request_id: 88,
                total_files: 2,
                total_dirs: 1,
                total_allocated_bytes: 512,
                volume_used_bytes: 512,
                volume_total_bytes: 4096,
                hidden_space: HiddenSpaceBreakdown::default(),
            },
        )
        .expect("encode ok");
        std::fs::write(dir.join("ok.bin"), &ok_bytes).expect("write ok.bin");

        let ok_cmd = dir.join("ok_helper.cmd");
        std::fs::write(&ok_cmd, "@echo off\r\ntype \"%~dp0ok.bin\"\r\nexit /b 0\r\n")
            .expect("write ok_helper");

        let bad_cmd = dir.join("bad_helper.cmd");
        std::fs::write(&bad_cmd, "@echo off\r\necho invalid-frame-bytes\r\nexit /b 0\r\n")
            .expect("write bad_helper");

        let crash_cmd = dir.join("crash_helper.cmd");
        std::fs::write(
            &crash_cmd,
            "@echo off\r\necho helper-crash-detail 1>&2\r\nexit /b 9\r\n",
        )
        .expect("write crash_helper");

        let reconnect_cmd = dir.join("reconnect_helper.cmd");
        std::fs::write(
            &reconnect_cmd,
            "@echo off\r\nif exist \"%~dp0once.flag\" (\r\n  type \"%~dp0ok.bin\"\r\n  exit /b 0\r\n)\r\necho 1>\"%~dp0once.flag\"\r\necho transient-disconnect 1>&2\r\nexit /b 11\r\n",
        )
        .expect("write reconnect_helper");

        let req = HelperRequest::GetVolumeStats {
            request_id: 88,
            path: PathBuf::from(r"C:\"),
        };

        let (tx_ok, rx_ok) = crossbeam_channel::unbounded();
        SubprocessPrivilegeHelper::new(&ok_cmd)
            .with_auto_reconnect(false)
            .scan_privileged(req.clone(), tx_ok, CancellationToken::new())
            .expect("ok subprocess");
        assert_eq!(rx_ok.try_iter().count(), 1);

        let (tx_rich, _rx_rich) = crossbeam_channel::unbounded();
        SubprocessPrivilegeHelper::new(&ok_cmd)
            .scan_privileged_rich(req.clone(), tx_rich, CancellationToken::new())
            .expect("ok rich subprocess");

        let (tx_bad, _rx_bad) = crossbeam_channel::unbounded();
        let bad_err = SubprocessPrivilegeHelper::new(&bad_cmd)
            .with_auto_reconnect(false)
            .scan_privileged(req.clone(), tx_bad, CancellationToken::new())
            .unwrap_err();
        assert!(bad_err.contains("IPC protocol error"));

        let (tx_crash, _rx_crash) = crossbeam_channel::unbounded();
        let crash_err = SubprocessPrivilegeHelper::new(&crash_cmd)
            .with_auto_reconnect(false)
            .scan_privileged(req.clone(), tx_crash, CancellationToken::new())
            .unwrap_err();
        assert!(crash_err.contains("UnexpectedHelperDisconnect"));
        assert!(crash_err.contains("exit_code=Some(9)"));
        assert!(crash_err.contains("helper-crash-detail"));

        let (tx_reconn, rx_reconn) = crossbeam_channel::unbounded();
        SubprocessPrivilegeHelper::new(&reconnect_cmd)
            .with_auto_reconnect(true)
            .scan_privileged(req, tx_reconn, CancellationToken::new())
            .expect("reconnect succeeds on second attempt");
        assert_eq!(rx_reconn.try_iter().count(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn windows_pipe_invalid_handle_errors_and_elevated_disconnect() {
        use std::fs::OpenOptions;
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;

        let mut bad_end = win_platform::OverlappedPipeEnd::from_raw_for_test(INVALID_HANDLE_VALUE);
        assert!(bad_end.read(&mut [0u8; 4]).is_err());
        assert!(bad_end.write(&[1u8; 4]).is_err());
        assert!(bad_end.flush().is_err());

        let bad_srv =
            win_platform::WindowsNamedPipeServer::from_raw_for_test(INVALID_HANDLE_VALUE);
        let acc_err = bad_srv
            .accept(Duration::from_millis(10))
            .err()
            .expect("invalid handle accept err");
        assert!(acc_err.contains("ConnectNamedPipe failed"));

        let elev = ElevatedPrivilegeHelper::new("fake-helper.exe")
            .with_connect_timeout(Duration::from_secs(5));
        let req = HelperRequest::ScanPath {
            request_id: 99,
            path: PathBuf::from(r"C:\"),
            follow_volume_boundary: false,
        };
        let (tx, _rx) = crossbeam_channel::unbounded();
        let join_holder = Arc::new(Mutex::new(None));
        let join_ref = Arc::clone(&join_holder);
        let disc_err = elev
            .run_windows_elevated_with(&req, &tx, &CancellationToken::new(), move |_, args| {
                let pipe_idx = args
                    .iter()
                    .position(|a| a == "--pipe")
                    .expect("pipe arg")
                    + 1;
                let pipe_name = args[pipe_idx].clone();
                let h = std::thread::spawn(move || {
                    let mut stream = OpenOptions::new()
                        .read(true)
                        .write(true)
                        .open(&pipe_name)
                        .expect("open pipe");
                    let _: Option<HelperRequest> = read_frame(&mut stream).expect("read req");
                    drop(stream);
                });
                *join_ref.lock().expect("lock") = Some(h);
                Ok(win_platform::OwnedWinHandle(std::ptr::null_mut()))
            })
            .unwrap_err();
        if let Some(h) = join_holder.lock().expect("lock").take() {
            h.join().expect("join");
        }
        assert!(disc_err.contains("UnexpectedHelperDisconnect"));
    }

    #[test]
    fn frame_boundaries_multi_chunk_and_helper_specs_exhaustive() {
        WriteZeroWriter.flush().expect("flush ok");
        let mut ok_fw = FailWriter {
            fail_on_write: false,
            fail_on_flush: false,
        };
        assert_eq!(ok_fw.write(&[1, 2, 3]).expect("write ok"), 3);
        ok_fw.flush().expect("flush ok");

        let (empty_tx, empty_rx) = crossbeam_channel::unbounded::<Vec<u8>>();
        drop(empty_tx);
        let mut ch_reader = ChannelReader {
            rx: empty_rx,
            cur: Vec::new(),
            pos: 0,
        };
        assert_eq!(ch_reader.read(&mut [0u8; 4]).expect("eof"), 0);

        let large_msg = "x".repeat(READ_CHUNK_BYTES * 2 + 517);
        let mut wire = Vec::new();
        write_frame(&mut wire, &large_msg).expect("write large");
        let payload_len = u32::from_le_bytes([wire[0], wire[1], wire[2], wire[3]]) as usize;
        assert!(payload_len > READ_CHUNK_BYTES * 2);

        let decoded: Option<String> =
            read_frame_limited(&mut Cursor::new(wire.clone()), payload_len).expect("exact limit");
        assert_eq!(decoded.as_deref(), Some(large_msg.as_str()));

        let too_tight =
            read_frame_limited::<String, _>(&mut Cursor::new(wire), payload_len - 1).unwrap_err();
        assert!(too_tight.contains("exceeds limit"));

        assert_eq!(build_windows_pipe_sddl(Some("")), WINDOWS_PIPE_SDDL);
        assert_eq!(build_windows_pipe_sddl(Some("S-1-")), WINDOWS_PIPE_SDDL);
        assert_eq!(build_windows_pipe_sddl(Some("   ")), WINDOWS_PIPE_SDDL);
        assert_eq!(
            build_windows_pipe_sddl(Some("  S-1-5-18  ")),
            "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;S-1-5-18)"
        );

        assert_eq!(
            ElevationCommandSpec::windows_pipe_name(0),
            r"\\.\pipe\troy-disk-helper-0"
        );
        assert_eq!(
            ElevationCommandSpec::windows_pipe_name(u64::MAX),
            format!(r"\\.\pipe\troy-disk-helper-{}", u64::MAX)
        );
        let elev_fallback = ElevationCommandSpec::for_windows_elevated(
            Path::new(r"C:\bin\helper.exe"),
            r"\\.\pipe\p1",
            None,
            1234,
        );
        assert_eq!(
            elev_fallback.security_descriptor.as_deref(),
            Some(WINDOWS_PIPE_SDDL)
        );
        assert_eq!(elev_fallback.clone(), elev_fallback);
        assert!(!format!("{elev_fallback:?}").is_empty());

        let rich_cases = [
            (
                IpcSessionError::SpawnFailed("enoent".to_string()),
                RichErrorCode::ElevationRequiredOrCancelled,
                OperationStage::HelperSpawnElevate,
                "err.helper.spawn_failed",
                "rem.helper.check_install",
            ),
            (
                IpcSessionError::Protocol("corrupt".to_string()),
                RichErrorCode::IpcProtocolFrameViolation,
                OperationStage::HelperIpcFrameIo,
                "err.helper.protocol_error",
                "rem.helper.restart_scan",
            ),
            (
                IpcSessionError::UnexpectedHelperDisconnect {
                    request_id: 12,
                    stderr_tail: "segfault".to_string(),
                    exit_code: Some(-1),
                },
                RichErrorCode::HelperUnexpectedDisconnect,
                OperationStage::HelperIpcFrameIo,
                "err.helper.unexpected_disconnect",
                "rem.helper.retry_scan",
            ),
            (
                IpcSessionError::ChannelClosed,
                RichErrorCode::CancelledByUser,
                OperationStage::HelperIpcFrameIo,
                "err.helper.channel_closed",
                "rem.helper.retry_scan",
            ),
            (
                IpcSessionError::ElevationFailed("denied".to_string()),
                RichErrorCode::ElevationRequiredOrCancelled,
                OperationStage::HelperSpawnElevate,
                "err.helper.elevation_failed",
                "rem.helper.accept_elevation",
            ),
        ];
        for (err, code, stage, sum_key, rem_key) in rich_cases {
            let rich = err.to_rich_error();
            assert_eq!(rich.code, code);
            assert_eq!(rich.stage, stage);
            assert_eq!(rich.side, FailureSide::HelperIpc);
            assert_eq!(rich.summary_i18n_key, sum_key);
            assert_eq!(rich.remediation_i18n_key, rem_key);
            assert!(!rich.technical_detail.is_empty());
            assert_eq!(err.clone(), err);
        }
    }

    #[test]
    fn managed_child_guard_shutdown_idempotent_and_multi_event_ipc_sessions() {
        #[cfg(windows)]
        {
            let mut cmd = Command::new("cmd");
            cmd.args(["/C", "echo line1 1>&2 && exit /B 0"]);
            let mut guard = ManagedChildGuard::spawn(&mut cmd).expect("spawn");
            assert!(guard.id().is_some());
            let (st1, tail1) = guard.shutdown_and_collect();
            assert_eq!(st1.and_then(|s| s.code()), Some(0));
            assert!(tail1.contains("line1"));
            assert!(guard.id().is_none());
            let (st2, tail2) = guard.shutdown_and_collect();
            assert!(st2.is_none());
            assert_eq!(tail2, tail1);
        }

        let events = vec![
            ScanStreamEvent::Started {
                request_id: 41,
                root_path: PathBuf::from(r"C:\Test"),
                is_admin: true,
            },
            ScanStreamEvent::Progress {
                request_id: 41,
                progress: troy_model::ScanProgress::default(),
            },
            ScanStreamEvent::Completed {
                request_id: 41,
                total_files: 10,
                total_dirs: 2,
                total_allocated_bytes: 8192,
                volume_used_bytes: 16384,
                volume_total_bytes: 65536,
                hidden_space: HiddenSpaceBreakdown::default(),
            },
        ];
        let mut stream_bytes = Vec::new();
        for ev in &events {
            write_frame(&mut stream_bytes, ev).expect("write ev");
        }

        let req = HelperRequest::ScanPath {
            request_id: 41,
            path: PathBuf::from(r"C:\Test"),
            follow_volume_boundary: true,
        };
        let (tx1, rx1) = crossbeam_channel::unbounded();
        let mut out1 = Vec::new();
        drive_ipc_session(
            &req,
            &mut Cursor::new(stream_bytes.clone()),
            &mut out1,
            &tx1,
            &CancellationToken::new(),
        )
        .expect("single session");
        assert_eq!(rx1.try_iter().collect::<Vec<_>>(), events);

        let (tx2, rx2) = crossbeam_channel::unbounded();
        let out2 = Arc::new(Mutex::new(Vec::new()));
        drive_ipc_session_duplex(
            &req,
            &mut Cursor::new(stream_bytes),
            SharedBufferWriter {
                inner: Arc::clone(&out2),
            },
            &tx2,
            &CancellationToken::new(),
        )
        .expect("duplex session");
        assert_eq!(rx2.try_iter().collect::<Vec<_>>(), events);
        let sent_bytes = out2.lock().expect("lock").clone();
        let sent_req: Option<HelperRequest> =
            read_frame(&mut Cursor::new(sent_bytes)).expect("decode sent req");
        assert_eq!(sent_req, Some(req));
    }

    #[cfg(windows)]
    #[test]
    fn subprocess_reconnect_skips_when_cancelled_or_non_retryable_and_retries_scan_path() {
        let dir = std::env::temp_dir().join(format!(
            "troy-ipc-reconn-edge-{}-{}",
            std::process::id(),
            PIPE_SESSION_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).expect("mkdir");

        let mut ok_bytes = Vec::new();
        write_frame(
            &mut ok_bytes,
            &ScanStreamEvent::Completed {
                request_id: 105,
                total_files: 1,
                total_dirs: 1,
                total_allocated_bytes: 128,
                volume_used_bytes: 128,
                volume_total_bytes: 1024,
                hidden_space: HiddenSpaceBreakdown::default(),
            },
        )
        .expect("encode");
        std::fs::write(dir.join("ok.bin"), &ok_bytes).expect("write ok");

        let crash_cmd = dir.join("crash.cmd");
        std::fs::write(&crash_cmd, "@echo off\r\necho fail-fast 1>&2\r\nexit /b 3\r\n")
            .expect("write crash");

        let scan_retry_cmd = dir.join("scan_retry.cmd");
        std::fs::write(
            &scan_retry_cmd,
            "@echo off\r\nif exist \"%~dp0second.flag\" (\r\n  type \"%~dp0ok.bin\"\r\n  exit /b 0\r\n)\r\necho 1>\"%~dp0second.flag\"\r\necho retry-me 1>&2\r\nexit /b 4\r\n",
        )
        .expect("write scan_retry");

        let cancel_req = HelperRequest::Cancel { request_id: 105 };
        let (tx1, _rx1) = crossbeam_channel::unbounded();
        let err_non_retry = SubprocessPrivilegeHelper::new(&crash_cmd)
            .with_auto_reconnect(true)
            .scan_privileged(cancel_req, tx1, CancellationToken::new())
            .unwrap_err();
        assert!(err_non_retry.contains("UnexpectedHelperDisconnect"));

        let scan_req = HelperRequest::ScanPath {
            request_id: 105,
            path: PathBuf::from(r"C:\"),
            follow_volume_boundary: false,
        };
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        let (tx2, _rx2) = crossbeam_channel::unbounded();
        let err_cancelled = SubprocessPrivilegeHelper::new(&crash_cmd)
            .with_auto_reconnect(true)
            .scan_privileged(scan_req.clone(), tx2, cancelled)
            .unwrap_err();
        assert!(err_cancelled.contains("UnexpectedHelperDisconnect"));

        let (tx3, rx3) = crossbeam_channel::unbounded();
        SubprocessPrivilegeHelper::new(&scan_retry_cmd)
            .with_auto_reconnect(true)
            .scan_privileged(scan_req, tx3, CancellationToken::new())
            .expect("scan_path retries and succeeds");
        assert_eq!(rx3.try_iter().count(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn frame_codec_edge_cases_and_all_stream_event_variants() {
        let requests = [
            HelperRequest::ScanPath {
                request_id: 1,
                path: PathBuf::from(r"C:\Alpha\Beta"),
                follow_volume_boundary: true,
            },
            HelperRequest::ScanPath {
                request_id: 2,
                path: PathBuf::from(r"D:\"),
                follow_volume_boundary: false,
            },
            HelperRequest::GetVolumeStats {
                request_id: 3,
                path: PathBuf::from(r"E:\Mount"),
            },
            HelperRequest::Cancel { request_id: 4 },
        ];
        let mut req_wire = Vec::new();
        for r in &requests {
            write_frame(&mut req_wire, r).expect("write req");
        }
        let mut req_cur = Cursor::new(req_wire);
        for expected in &requests {
            let decoded: Option<HelperRequest> = read_frame(&mut req_cur).expect("read req");
            assert_eq!(decoded.as_ref(), Some(expected));
        }
        assert_eq!(read_frame::<HelperRequest, _>(&mut req_cur).expect("eof"), None);

        let empty_eof: Option<HelperRequest> =
            read_frame_limited(&mut Cursor::new(Vec::<u8>::new()), 0).expect("empty eof");
        assert_eq!(empty_eof, None);

        let mut single_wire = Vec::new();
        write_frame(&mut single_wire, &HelperRequest::Cancel { request_id: 9 }).expect("write");
        let zero_limit_err =
            read_frame_limited::<HelperRequest, _>(&mut Cursor::new(single_wire), 0).unwrap_err();
        assert!(zero_limit_err.contains("exceeds limit"));

        for size in [0usize, 1, READ_CHUNK_BYTES - 1, READ_CHUNK_BYTES, READ_CHUNK_BYTES + 1] {
            let payload: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
            let mut wire = Vec::new();
            write_frame(&mut wire, &payload).expect("write chunk edge");
            let decoded: Option<Vec<u8>> =
                read_frame(&mut Cursor::new(wire)).expect("read chunk edge");
            assert_eq!(decoded, Some(payload));
        }

        let events = vec![
            ScanStreamEvent::Started {
                request_id: 200,
                root_path: PathBuf::from(r"C:\Root"),
                is_admin: true,
            },
            ScanStreamEvent::Progress {
                request_id: 200,
                progress: troy_model::ScanProgress::default(),
            },
            ScanStreamEvent::AccessDenied {
                request_id: 200,
                path: PathBuf::from(r"C:\Root\System Volume Information"),
            },
            ScanStreamEvent::BatchNodes {
                request_id: 200,
                nodes: vec![troy_model::HelperNodeBatchItem {
                    parent_index: 0,
                    name: "sample.dat".to_string(),
                    flags: troy_model::NodeFlags::FILE,
                    allocated_bytes: 4096,
                    logical_bytes: 4096,
                }],
            },
            ScanStreamEvent::Completed {
                request_id: 200,
                total_files: 1,
                total_dirs: 1,
                total_allocated_bytes: 4096,
                volume_used_bytes: 100_000,
                volume_total_bytes: 500_000,
                hidden_space: HiddenSpaceBreakdown::default(),
            },
        ];

        let mut ev_wire = Vec::new();
        for ev in &events {
            write_frame(&mut ev_wire, ev).expect("write ev");
        }
        let req = HelperRequest::ScanPath {
            request_id: 200,
            path: PathBuf::from(r"C:\Root"),
            follow_volume_boundary: true,
        };
        let (tx1, rx1) = crossbeam_channel::unbounded();
        let mut out1 = Vec::new();
        drive_ipc_session(
            &req,
            &mut Cursor::new(ev_wire.clone()),
            &mut out1,
            &tx1,
            &CancellationToken::new(),
        )
        .expect("drive_ipc_session all variants");
        assert_eq!(rx1.try_iter().collect::<Vec<_>>(), events);

        let (tx2, rx2) = crossbeam_channel::unbounded();
        let out2 = Arc::new(Mutex::new(Vec::new()));
        drive_ipc_session_duplex(
            &req,
            &mut Cursor::new(ev_wire),
            SharedBufferWriter {
                inner: Arc::clone(&out2),
            },
            &tx2,
            &CancellationToken::new(),
        )
        .expect("drive_ipc_session_duplex all variants");
        assert_eq!(rx2.try_iter().collect::<Vec<_>>(), events);
    }

    #[cfg(windows)]
    #[test]
    fn windows_named_pipe_full_duplex_sessions_and_quoting_matrix() {
        use std::fs::OpenOptions;

        let quote_cases = [
            ("plain", "plain"),
            ("", r#""""#),
            ("with space", r#""with space""#),
            ("with\ttab", "\"with\ttab\""),
            (r#"say "hi""#, r#""say \"hi\"""#),
            (r"trailing\", r"trailing\"),
            (r"trailing space\", r#""trailing space\\""#),
            (r#"a\"b"#, r#""a\\\"b""#),
        ];
        for (input, expected) in quote_cases {
            assert_eq!(win_platform::quote_windows_arg(input), expected);
        }

        let sid = current_user_sid_string();
        let sddl = build_windows_pipe_sddl(sid.as_deref());

        let pipe1 = ElevationCommandSpec::windows_random_pipe_name();
        let srv1 = win_platform::WindowsNamedPipeServer::create(&pipe1, &sddl).expect("srv1");
        let pipe1_c = pipe1.clone();
        let c1 = std::thread::spawn(move || {
            let mut s = OpenOptions::new()
                .read(true)
                .write(true)
                .open(&pipe1_c)
                .expect("open pipe1");
            let req: Option<HelperRequest> = read_frame(&mut s).expect("read req1");
            assert!(matches!(req, Some(HelperRequest::ScanPath { request_id: 301, .. })));
            write_frame(
                &mut s,
                &ScanStreamEvent::Started {
                    request_id: 301,
                    root_path: PathBuf::from(r"C:\"),
                    is_admin: true,
                },
            )
            .expect("started");
            write_frame(
                &mut s,
                &ScanStreamEvent::AccessDenied {
                    request_id: 301,
                    path: PathBuf::from(r"C:\Protected"),
                },
            )
            .expect("denied");
            write_frame(
                &mut s,
                &ScanStreamEvent::Completed {
                    request_id: 301,
                    total_files: 5,
                    total_dirs: 2,
                    total_allocated_bytes: 2048,
                    volume_used_bytes: 2048,
                    volume_total_bytes: 8192,
                    hidden_space: HiddenSpaceBreakdown::default(),
                },
            )
            .expect("completed");
        });
        let (mut r1, w1) = srv1.accept(Duration::from_secs(5)).expect("accept1");
        let (tx1, rx1) = crossbeam_channel::unbounded();
        drive_ipc_session_duplex(
            &HelperRequest::ScanPath {
                request_id: 301,
                path: PathBuf::from(r"C:\"),
                follow_volume_boundary: true,
            },
            &mut r1,
            w1,
            &tx1,
            &CancellationToken::new(),
        )
        .expect("pipe duplex completed");
        c1.join().expect("join c1");
        let got1: Vec<_> = rx1.try_iter().collect();
        assert_eq!(got1.len(), 3);

        let pipe2 = ElevationCommandSpec::windows_random_pipe_name();
        let srv2 = win_platform::WindowsNamedPipeServer::create(&pipe2, &sddl).expect("srv2");
        let pipe2_c = pipe2.clone();
        let cancel2 = CancellationToken::new();
        let cancel2_bg = cancel2.clone();
        let c2 = std::thread::spawn(move || {
            let mut s = OpenOptions::new()
                .read(true)
                .write(true)
                .open(&pipe2_c)
                .expect("open pipe2");
            let req: Option<HelperRequest> = read_frame(&mut s).expect("read req2");
            assert!(matches!(req, Some(HelperRequest::ScanPath { request_id: 302, .. })));
            write_frame(
                &mut s,
                &ScanStreamEvent::Started {
                    request_id: 302,
                    root_path: PathBuf::from(r"C:\"),
                    is_admin: true,
                },
            )
            .expect("started2");
            cancel2_bg.cancel();
            let cancel_req: Option<HelperRequest> = read_frame(&mut s).expect("read cancel2");
            assert_eq!(cancel_req, Some(HelperRequest::Cancel { request_id: 302 }));
            write_frame(&mut s, &ScanStreamEvent::Cancelled { request_id: 302 })
                .expect("cancelled2");
        });
        let (mut r2, w2) = srv2.accept(Duration::from_secs(5)).expect("accept2");
        let (tx2, rx2) = crossbeam_channel::unbounded();
        drive_ipc_session_duplex(
            &HelperRequest::ScanPath {
                request_id: 302,
                path: PathBuf::from(r"C:\"),
                follow_volume_boundary: false,
            },
            &mut r2,
            w2,
            &tx2,
            &cancel2,
        )
        .expect("pipe duplex cancel ok");
        c2.join().expect("join c2");
        let got2: Vec<_> = rx2.try_iter().collect();
        assert_eq!(got2.len(), 2);
        assert!(matches!(got2[1], ScanStreamEvent::Cancelled { request_id: 302 }));

        let pipe3 = ElevationCommandSpec::windows_random_pipe_name();
        let srv3 = win_platform::WindowsNamedPipeServer::create(&pipe3, &sddl).expect("srv3");
        let pipe3_c = pipe3.clone();
        let c3 = std::thread::spawn(move || {
            let mut s = OpenOptions::new()
                .read(true)
                .write(true)
                .open(&pipe3_c)
                .expect("open pipe3");
            let _: Option<HelperRequest> = read_frame(&mut s).expect("read req3");
            write_frame(
                &mut s,
                &ScanStreamEvent::Error {
                    request_id: 303,
                    kind: troy_model::ScanErrorKind::PermissionRequired,
                    message: "access denied".to_string(),
                },
            )
            .expect("write err3");
        });
        let (mut r3, w3) = srv3.accept(Duration::from_secs(5)).expect("accept3");
        let (tx3, rx3) = crossbeam_channel::unbounded();
        drive_ipc_session_duplex(
            &HelperRequest::GetVolumeStats {
                request_id: 303,
                path: PathBuf::from(r"C:\"),
            },
            &mut r3,
            w3,
            &tx3,
            &CancellationToken::new(),
        )
        .expect("pipe duplex error event ok");
        c3.join().expect("join c3");
        assert!(matches!(
            rx3.try_iter().next(),
            Some(ScanStreamEvent::Error { request_id: 303, .. })
        ));
    }

    struct FragmentedEintrStream {
        buf: Vec<u8>,
        read_pos: usize,
        write_calls: usize,
        read_calls: usize,
        flush_calls: usize,
    }

    impl FragmentedEintrStream {
        fn new() -> Self {
            Self {
                buf: Vec::new(),
                read_pos: 0,
                write_calls: 0,
                read_calls: 0,
                flush_calls: 0,
            }
        }
    }

    impl Write for FragmentedEintrStream {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.write_calls += 1;
            if self.write_calls % 5 == 1 {
                return Err(std::io::Error::from(ErrorKind::Interrupted));
            }
            let take = data.len().min((self.write_calls % 7) + 1);
            self.buf.extend_from_slice(&data[..take]);
            Ok(take)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            self.flush_calls += 1;
            if self.flush_calls % 2 == 1 {
                return Err(std::io::Error::from(ErrorKind::Interrupted));
            }
            Ok(())
        }
    }

    impl Read for FragmentedEintrStream {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            self.read_calls += 1;
            if self.read_calls % 6 == 1 {
                return Err(std::io::Error::from(ErrorKind::Interrupted));
            }
            let rem = self.buf.len().saturating_sub(self.read_pos);
            let take = rem.min(out.len()).min((self.read_calls % 11) + 1);
            out[..take].copy_from_slice(&self.buf[self.read_pos..self.read_pos + take]);
            self.read_pos += take;
            Ok(take)
        }
    }

    #[test]
    fn ipc_framing_stress_fragmented_eintr_reads_and_writes() {
        let mut stream = FragmentedEintrStream::new();
        let batch_items: Vec<troy_model::HelperNodeBatchItem> = (0..400)
            .map(|i| troy_model::HelperNodeBatchItem {
                parent_index: 0,
                name: format!("file_entry_{i:04}_with_long_name_segment_for_chunking.bin"),
                flags: troy_model::NodeFlags::FILE,
                allocated_bytes: (i as u64 + 1) * 4096,
                logical_bytes: (i as u64 + 1) * 4096,
            })
            .collect();
        let events = vec![
            ScanStreamEvent::Started {
                request_id: 401,
                root_path: PathBuf::from(r"C:\StressRoot"),
                is_admin: true,
            },
            ScanStreamEvent::BatchNodes {
                request_id: 401,
                nodes: batch_items,
            },
            ScanStreamEvent::Progress {
                request_id: 401,
                progress: troy_model::ScanProgress::default(),
            },
            ScanStreamEvent::AccessDenied {
                request_id: 401,
                path: PathBuf::from(r"C:\StressRoot\Locked"),
            },
            ScanStreamEvent::Completed {
                request_id: 401,
                total_files: 160,
                total_dirs: 1,
                total_allocated_bytes: 52_756_480,
                volume_used_bytes: 52_756_480,
                volume_total_bytes: 100_000_000,
                hidden_space: HiddenSpaceBreakdown::default(),
            },
        ];

        for ev in &events {
            write_frame(&mut stream, ev).expect("write fragmented");
        }
        assert!(stream.buf.len() > READ_CHUNK_BYTES);
        assert!(stream.write_calls > 50);
        assert!(stream.flush_calls >= events.len() * 2);

        let mut decoded = Vec::new();
        while let Some(ev) = read_frame::<ScanStreamEvent, _>(&mut stream).expect("read fragmented")
        {
            decoded.push(ev);
        }
        assert_eq!(decoded, events);
        assert!(stream.read_calls > 50);
        assert_eq!(
            read_frame::<ScanStreamEvent, _>(&mut stream).expect("eof after drain"),
            None
        );
    }

    #[test]
    fn drive_ipc_session_cancel_dedup_error_variants_and_helper_traits() {
        let req = HelperRequest::ScanPath {
            request_id: 501,
            path: PathBuf::from(r"C:\Dedup"),
            follow_volume_boundary: true,
        };
        let mut wire = Vec::new();
        write_frame(
            &mut wire,
            &ScanStreamEvent::Started {
                request_id: 501,
                root_path: PathBuf::from(r"C:\Dedup"),
                is_admin: false,
            },
        )
        .expect("w1");
        write_frame(
            &mut wire,
            &ScanStreamEvent::Progress {
                request_id: 501,
                progress: troy_model::ScanProgress::default(),
            },
        )
        .expect("w2");
        write_frame(
            &mut wire,
            &ScanStreamEvent::AccessDenied {
                request_id: 501,
                path: PathBuf::from(r"C:\Dedup\NoAccess"),
            },
        )
        .expect("w3");
        write_frame(&mut wire, &ScanStreamEvent::Cancelled { request_id: 501 }).expect("w4");

        let cancel = CancellationToken::new();
        cancel.cancel();
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut out = Vec::new();
        drive_ipc_session(&req, &mut Cursor::new(wire.clone()), &mut out, &tx, &cancel)
            .expect("single cancel dedup");
        let received: Vec<_> = rx.try_iter().collect();
        assert_eq!(received.len(), 4);

        let mut out_cur = Cursor::new(out);
        let first_sent: Option<HelperRequest> = read_frame(&mut out_cur).expect("sent req");
        let second_sent: Option<HelperRequest> = read_frame(&mut out_cur).expect("sent cancel");
        let third_sent: Option<HelperRequest> = read_frame(&mut out_cur).expect("no dup cancel");
        assert_eq!(first_sent, Some(req.clone()));
        assert_eq!(second_sent, Some(HelperRequest::Cancel { request_id: 501 }));
        assert_eq!(third_sent, None);

        let (tx_d, rx_d) = crossbeam_channel::unbounded();
        let duplex_out = Arc::new(Mutex::new(Vec::new()));
        drive_ipc_session_duplex(
            &req,
            &mut Cursor::new(wire),
            SharedBufferWriter {
                inner: Arc::clone(&duplex_out),
            },
            &tx_d,
            &cancel,
        )
        .expect("duplex pre-cancelled");
        assert_eq!(rx_d.try_iter().count(), 4);

        let (tx_werr, _rx_werr) = crossbeam_channel::unbounded();
        let mut fw = FailWriter {
            fail_on_write: true,
            fail_on_flush: false,
        };
        let werr = drive_ipc_session(
            &req,
            &mut Cursor::new(Vec::<u8>::new()),
            &mut fw,
            &tx_werr,
            &CancellationToken::new(),
        )
        .unwrap_err();
        assert!(werr.contains("IPC write header error"));

        let (tx_perr, _rx_perr) = crossbeam_channel::unbounded();
        let mut pout = Vec::new();
        let perr = drive_ipc_session(
            &req,
            &mut Cursor::new(vec![2u8, 0, 0, 0, 0xFF, 0xFF]),
            &mut pout,
            &tx_perr,
            &CancellationToken::new(),
        )
        .unwrap_err();
        assert!(perr.contains("IPC deserialize error"));

        let sub = SubprocessPrivilegeHelper::new("helper-a.exe").with_auto_reconnect(true);
        let sub_clone = sub.clone();
        assert_eq!(sub.helper_exe(), sub_clone.helper_exe());
        assert!(!format!("{sub:?}").is_empty());

        let elev = ElevatedPrivilegeHelper::new("helper-b.exe")
            .with_connect_timeout(Duration::from_secs(2));
        let elev_clone = elev.clone();
        assert_eq!(elev.helper_exe(), elev_clone.helper_exe());
        assert!(!format!("{elev:?}").is_empty());

        let mock = MockPrivilegeHelper::with_events(vec![
            ScanStreamEvent::Started {
                request_id: 601,
                root_path: PathBuf::from(r"C:\M"),
                is_admin: false,
            },
            ScanStreamEvent::Completed {
                request_id: 601,
                total_files: 0,
                total_dirs: 0,
                total_allocated_bytes: 0,
                volume_used_bytes: 0,
                volume_total_bytes: 0,
                hidden_space: HiddenSpaceBreakdown::default(),
            },
        ]);
        let mock_clone = mock.clone();
        assert!(!format!("{mock_clone:?}").is_empty());
        let (mtx, mrx) = crossbeam_channel::unbounded();
        mock_clone
            .scan_privileged(
                HelperRequest::GetVolumeStats {
                    request_id: 601,
                    path: PathBuf::from(r"C:\M"),
                },
                mtx,
                CancellationToken::new(),
            )
            .expect("mock clone ok");
        assert_eq!(mrx.try_iter().count(), 2);
    }

    #[cfg(windows)]
    #[test]
    fn windows_named_pipe_concurrent_parallel_sessions() {
        use std::fs::OpenOptions;

        let sid = current_user_sid_string();
        let sddl = build_windows_pipe_sddl(sid.as_deref());

        let mut handles = Vec::new();
        for idx in 0..3u64 {
            let sddl_local = sddl.clone();
            handles.push(std::thread::spawn(move || {
                let req_id = 700 + idx;
                let pipe_name = ElevationCommandSpec::windows_random_pipe_name();
                let srv = win_platform::WindowsNamedPipeServer::create(&pipe_name, &sddl_local)
                    .expect("create parallel pipe");
                let pipe_client = pipe_name.clone();
                let client = std::thread::spawn(move || {
                    let mut s = OpenOptions::new()
                        .read(true)
                        .write(true)
                        .open(&pipe_client)
                        .expect("open parallel pipe");
                    let got: Option<HelperRequest> = read_frame(&mut s).expect("read req");
                    assert!(got.is_some());
                    write_frame(
                        &mut s,
                        &ScanStreamEvent::Started {
                            request_id: req_id,
                            root_path: PathBuf::from(r"C:\Parallel"),
                            is_admin: true,
                        },
                    )
                    .expect("write started");
                    write_frame(
                        &mut s,
                        &ScanStreamEvent::Progress {
                            request_id: req_id,
                            progress: troy_model::ScanProgress::default(),
                        },
                    )
                    .expect("write progress");
                    write_frame(
                        &mut s,
                        &ScanStreamEvent::Completed {
                            request_id: req_id,
                            total_files: idx + 1,
                            total_dirs: 1,
                            total_allocated_bytes: (idx + 1) * 1024,
                            volume_used_bytes: 4096,
                            volume_total_bytes: 8192,
                            hidden_space: HiddenSpaceBreakdown::default(),
                        },
                    )
                    .expect("write completed");
                });
                let (mut reader, writer) = srv.accept(Duration::from_secs(5)).expect("accept");
                let (tx, rx) = crossbeam_channel::unbounded();
                drive_ipc_session_duplex(
                    &HelperRequest::ScanPath {
                        request_id: req_id,
                        path: PathBuf::from(r"C:\Parallel"),
                        follow_volume_boundary: true,
                    },
                    &mut reader,
                    writer,
                    &tx,
                    &CancellationToken::new(),
                )
                .expect("parallel duplex ok");
                client.join().expect("client join");
                let collected: Vec<_> = rx.try_iter().collect();
                assert_eq!(collected.len(), 3);
                assert!(matches!(
                    collected[2],
                    ScanStreamEvent::Completed { request_id, .. } if request_id == req_id
                ));
            }));
        }
        for h in handles {
            h.join().expect("parallel session join");
        }
    }

    #[test]
    fn ipc_error_variants_truncated_headers_and_duplex_error_termination() {
        for partial_len in [1usize, 2, 3] {
            let mut cur = Cursor::new(vec![0xAAu8; partial_len]);
            let err = read_frame::<HelperRequest, _>(&mut cur).unwrap_err();
            assert!(err.contains("truncated IPC frame header"));
        }

        let mut payload_too_short = Vec::from(64u32.to_le_bytes());
        payload_too_short.extend_from_slice(&[0x55u8; 17]);
        let err_short =
            read_frame::<ScanStreamEvent, _>(&mut Cursor::new(payload_too_short)).unwrap_err();
        assert!(err_short.contains("expected 64 bytes, got 17"));

        let req_stats = HelperRequest::GetVolumeStats {
            request_id: 801,
            path: PathBuf::from(r"C:\Stats"),
        };
        let mut err_stream = Vec::new();
        write_frame(
            &mut err_stream,
            &ScanStreamEvent::Started {
                request_id: 801,
                root_path: PathBuf::from(r"C:\Stats"),
                is_admin: false,
            },
        )
        .expect("w1");
        write_frame(
            &mut err_stream,
            &ScanStreamEvent::AccessDenied {
                request_id: 801,
                path: PathBuf::from(r"C:\Stats\Private"),
            },
        )
        .expect("w2");
        write_frame(
            &mut err_stream,
            &ScanStreamEvent::Error {
                request_id: 801,
                kind: troy_model::ScanErrorKind::InvalidPath,
                message: "invalid root".to_string(),
            },
        )
        .expect("w3");

        let (tx, rx) = crossbeam_channel::unbounded();
        let out = Arc::new(Mutex::new(Vec::new()));
        drive_ipc_session_duplex(
            &req_stats,
            &mut Cursor::new(err_stream),
            SharedBufferWriter {
                inner: Arc::clone(&out),
            },
            &tx,
            &CancellationToken::new(),
        )
        .expect("duplex error termination ok");
        let got: Vec<_> = rx.try_iter().collect();
        assert_eq!(got.len(), 3);
        assert!(matches!(
            got[2],
            ScanStreamEvent::Error {
                request_id: 801,
                kind: troy_model::ScanErrorKind::InvalidPath,
                ..
            }
        ));

        let mut mid_eof = Vec::new();
        write_frame(
            &mut mid_eof,
            &ScanStreamEvent::Started {
                request_id: 802,
                root_path: PathBuf::from(r"C:\Half"),
                is_admin: true,
            },
        )
        .expect("w half");
        let (tx2, rx2) = crossbeam_channel::unbounded();
        let req_half = HelperRequest::ScanPath {
            request_id: 802,
            path: PathBuf::from(r"C:\Half"),
            follow_volume_boundary: false,
        };
        let err_half = drive_ipc_session_duplex(
            &req_half,
            &mut Cursor::new(mid_eof.clone()),
            Vec::<u8>::new(),
            &tx2,
            &CancellationToken::new(),
        )
        .unwrap_err();
        assert!(matches!(
            err_half,
            IpcSessionError::UnexpectedHelperDisconnect {
                request_id: 802,
                ..
            }
        ));
        assert_eq!(rx2.try_iter().count(), 1);

        let (tx3, rx3) = crossbeam_channel::unbounded();
        let mut out3 = Vec::new();
        let err_single_half = drive_ipc_session(
            &req_half,
            &mut Cursor::new(mid_eof),
            &mut out3,
            &tx3,
            &CancellationToken::new(),
        )
        .unwrap_err();
        assert!(err_single_half.contains("UnexpectedHelperDisconnect"));
        assert_eq!(rx3.try_iter().count(), 1);
    }
}
