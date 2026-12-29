use anyhow::{ensure, Context, Result};
use quasar_base::agent_protocol::{
    encode_frame, read_frame, AgentEnvelope, AgentErrorCode, AgentRequest, AgentResponse,
    AGENT_PROTOCOL_VERSION, MAX_AGENT_BIN_RESP_BYTES, MAX_AGENT_REQ_BYTES,
};
use quasar_base::ui_widgets::WakeSyncSender;
use rand_core::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Arc, Mutex, RwLock,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

pub const AGENT_ENDPOINT_FILE: &str = "agent-endpoint.json";
pub const AGENT_TOKEN_FILE: &str = "agent.token";
pub const AGENT_TOKEN_BYTES: usize = 32;
pub const AGENT_QUEUE_CAPACITY: usize = 64;
pub const AGENT_MAX_CONCURRENT_CONNECTIONS: usize = 16;
#[cfg_attr(not(test), allow(dead_code))]
pub const AGENT_CLOCK_SKEW_SECS: u64 = crate::runtime_ctl::MAX_CLOCK_SKEW_SECS;
#[cfg_attr(not(test), allow(dead_code))]
pub const AGENT_CLOCK_SKEW_MS: u64 = crate::runtime_ctl::MAX_CLOCK_SKEW_MS;
#[cfg_attr(not(test), allow(dead_code))]
pub const AGENT_IO_TIMEOUT: Duration = Duration::from_secs(5);
pub const AGENT_WRITE_TIMEOUT: Duration = Duration::from_secs(10);
pub const AGENT_DEFAULT_CLIENT_TIMEOUT: Duration = Duration::from_secs(15);
pub const AGENT_DEFAULT_CALL_TIMEOUT: Duration = Duration::from_secs(15);
pub const AGENT_MIN_DYNAMIC_TIMEOUT_MS: u64 = 15_000;
pub const AGENT_TIMEOUT_HEADROOM_MS: u64 = 5_000;
pub const AGENT_MAX_TOOL_TIMEOUT_MS: u64 = 60_000;

const MAX_DESCRIPTOR_BYTES: usize = 4 * 1024;
const MAX_TOKEN_FILE_BYTES: usize = 128;
const CALL_POLL_SLICE: Duration = Duration::from_millis(25);
const RECONNECT_BACKOFF_MS: [u64; 4] = [0, 100, 300, 1_000];
#[cfg(windows)]
const WINDOWS_PIPE_PREFIX: &str = r"\\.\pipe\quasar-agent-";
#[cfg(windows)]
const TRANSPORT_WINDOWS_PIPE: &str = "named_pipe";
#[cfg(unix)]
const TRANSPORT_UNIX_SOCKET: &str = "unix_socket";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentEndpointDescriptor {
    pub protocol_version: u32,
    pub pid: u32,
    pub transport: String,
    pub endpoint: String,
    pub token_file: String,
    pub created_unix_secs: u64,
}

pub struct IncomingAgentCall {
    pub id: String,
    pub request: AgentRequest,
    #[allow(dead_code)]
    pub received_at: Instant,
    response_tx: mpsc::SyncSender<AgentResponse>,
}

impl IncomingAgentCall {
    pub fn respond(self, mut response: AgentResponse) {
        if response.id.is_empty() {
            response.id = self.id;
        }
        let _ = self.response_tx.try_send(response);
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn respond_error(self, code: AgentErrorCode, message: impl Into<String>) {
        let id = self.id;
        let _ = self.response_tx.try_send(error_response(id, code, message));
    }
}

fn error_response(
    id: String,
    code: AgentErrorCode,
    message: impl Into<String>,
) -> AgentResponse {
    AgentResponse {
        id,
        ok: false,
        error_code: Some(code),
        message: Some(message.into()),
        data: None,
    }
}

fn unix_secs_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn generate_agent_token() -> Zeroizing<[u8; AGENT_TOKEN_BYTES]> {
    let mut token = Zeroizing::new([0u8; AGENT_TOKEN_BYTES]);
    rand_core::OsRng.fill_bytes(&mut token[..]);
    token
}

fn generate_nonce_hex() -> String {
    let mut nonce = [0u8; 8];
    rand_core::OsRng.fill_bytes(&mut nonce);
    crate::runtime_ctl::encode_hex(&nonce)
}

fn compute_dir_hash16(dir: &Path) -> String {
    let canonical = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let digest = Sha256::digest(canonical.as_os_str().as_encoded_bytes());
    let hex = crate::runtime_ctl::encode_hex(&digest[..8]);
    hex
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

fn write_secure_file(dir: &Path, file_name: &str, bytes: &[u8]) -> Result<PathBuf> {
    ensure!(
        bytes.len() <= MAX_DESCRIPTOR_BYTES,
        "Agent IPC file exceeds size limit."
    );
    crate::runtime_ctl::ensure_secure_ctl_dir(dir)?;
    let target = dir.join(file_name);
    if let Ok(meta) = fs::symlink_metadata(&target) {
        ensure!(
            meta.is_file() && !is_symlink_or_reparse(&meta),
            "Refusing to overwrite symlink or non-regular agent IPC file."
        );
    }
    let mut temp = tempfile::Builder::new()
        .prefix(".agent-tmp-")
        .tempfile_in(dir)?;
    temp.write_all(bytes)?;
    temp.flush()?;
    crate::runtime_ctl::apply_owner_only_acl(temp.path())?;
    if target.try_exists().unwrap_or(false) {
        let _ = fs::remove_file(&target);
    }
    temp.persist(&target).map_err(|err| err.error)?;
    crate::runtime_ctl::apply_owner_only_acl(&target)?;
    Ok(target)
}

fn read_bounded_regular_file(path: &Path, max_bytes: usize) -> Result<Vec<u8>> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_file() && !is_symlink_or_reparse(&meta) && meta.len() <= max_bytes as u64,
        "Agent IPC file is invalid or exceeds size limit."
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
        "Agent IPC file metadata changed unexpectedly."
    );
    let mut out = Vec::new();
    file.take((max_bytes + 1) as u64).read_to_end(&mut out)?;
    ensure!(out.len() <= max_bytes, "Agent IPC file exceeded byte cap.");
    Ok(out)
}

pub fn write_agent_token(dir: &Path, token: &[u8; AGENT_TOKEN_BYTES]) -> Result<PathBuf> {
    let encoded = Zeroizing::new(crate::runtime_ctl::encode_hex(token));
    write_secure_file(dir, AGENT_TOKEN_FILE, encoded.as_bytes())
}

pub fn read_agent_token(dir: &Path) -> Result<Zeroizing<[u8; AGENT_TOKEN_BYTES]>> {
    let path = dir.join(AGENT_TOKEN_FILE);
    let raw = Zeroizing::new(read_bounded_regular_file(&path, MAX_TOKEN_FILE_BYTES)?);
    let text = std::str::from_utf8(&raw).context("Agent token is not valid UTF-8.")?;
    let decoded = Zeroizing::new(
        crate::runtime_ctl::decode_hex(text).context("Agent token is not valid hex.")?,
    );
    ensure!(
        decoded.len() == AGENT_TOKEN_BYTES,
        "Agent token must be 32 bytes."
    );
    let mut token = Zeroizing::new([0u8; AGENT_TOKEN_BYTES]);
    token.copy_from_slice(&decoded);
    Ok(token)
}

pub fn read_endpoint_descriptor(dir: &Path) -> Result<AgentEndpointDescriptor> {
    let path = dir.join(AGENT_ENDPOINT_FILE);
    let raw = read_bounded_regular_file(&path, MAX_DESCRIPTOR_BYTES)?;
    let desc: AgentEndpointDescriptor =
        serde_json::from_slice(&raw).context("Failed to parse agent endpoint descriptor.")?;
    validate_descriptor(dir, &desc)?;
    Ok(desc)
}

fn validate_descriptor(ctl_dir: &Path, desc: &AgentEndpointDescriptor) -> Result<()> {
    ensure!(
        desc.protocol_version == AGENT_PROTOCOL_VERSION,
        "Unsupported agent IPC protocol version."
    );
    ensure!(desc.pid != 0, "Invalid agent endpoint pid.");
    ensure!(
        desc.token_file == AGENT_TOKEN_FILE,
        "Unexpected agent token file name."
    );
    #[cfg(windows)]
    {
        let _ = ctl_dir;
        ensure!(
            desc.transport == TRANSPORT_WINDOWS_PIPE,
            "Unexpected Windows agent transport."
        );
        ensure!(
            is_valid_windows_pipe_name(&desc.endpoint),
            "Invalid Windows agent named pipe path."
        );
    }
    #[cfg(unix)]
    {
        ensure!(
            desc.transport == TRANSPORT_UNIX_SOCKET,
            "Unexpected Unix agent transport."
        );
        let _ = unix_sock::validate_socket_path(ctl_dir, Path::new(&desc.endpoint))?;
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = ctl_dir;
        anyhow::bail!("Agent IPC transport is not supported on this platform.");
    }
    Ok(())
}

pub fn verify_agent_envelope(
    envelope: &AgentEnvelope,
    expected_token: &[u8; AGENT_TOKEN_BYTES],
    now: crate::runtime_ctl::DualClockStamp,
) -> std::result::Result<(), (AgentErrorCode, &'static str)> {
    if !crate::runtime_ctl::is_valid_request_id(&envelope.id) {
        return Err((
            AgentErrorCode::InvalidRequest,
            "Invalid agent request identifier.",
        ));
    }
    let Ok(provided_vec) = crate::runtime_ctl::decode_hex(&envelope.token) else {
        return Err((AgentErrorCode::Unauthorized, "Malformed agent token."));
    };
    let provided = Zeroizing::new(provided_vec);
    if provided.len() != expected_token.len()
        || !bool::from(provided.as_slice().ct_eq(expected_token.as_slice()))
    {
        return Err((AgentErrorCode::Unauthorized, "Agent token mismatch."));
    }
    if now.wall_unix_secs.abs_diff(envelope.wall_unix_secs) > AGENT_CLOCK_SKEW_SECS {
        return Err((
            AgentErrorCode::ClockSkew,
            "Agent request wall clock skew exceeds 5 seconds.",
        ));
    }
    if now.mono_ms.abs_diff(envelope.mono_ms) > AGENT_CLOCK_SKEW_MS {
        return Err((
            AgentErrorCode::ClockSkew,
            "Agent request monotonic clock skew exceeds 5 seconds.",
        ));
    }
    Ok(())
}

pub fn requested_tool_timeout_ms(request: &AgentRequest) -> Option<u64> {
    match request {
        AgentRequest::TerminalWaitPrompt { timeout_ms, .. }
        | AgentRequest::UiWaitIdle { timeout_ms } => {
            Some((*timeout_ms).min(AGENT_MAX_TOOL_TIMEOUT_MS))
        }
        _ => None,
    }
}

pub fn effective_ipc_timeout(base_timeout: Duration, request: &AgentRequest) -> Duration {
    let Some(tool_ms) = requested_tool_timeout_ms(request) else {
        return base_timeout;
    };
    let needed_ms = tool_ms
        .saturating_add(AGENT_TIMEOUT_HEADROOM_MS)
        .max(AGENT_MIN_DYNAMIC_TIMEOUT_MS);
    base_timeout.max(Duration::from_millis(needed_ms))
}

fn is_reconnectable_io_error(io_err: &io::Error) -> bool {
    if matches!(
        io_err.kind(),
        io::ErrorKind::BrokenPipe
            | io::ErrorKind::NotConnected
            | io::ErrorKind::NotFound
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::UnexpectedEof
    ) {
        return true;
    }
    #[cfg(windows)]
    {
        if matches!(io_err.raw_os_error(), Some(2 | 109 | 231 | 232 | 233)) {
            return true;
        }
    }
    #[cfg(unix)]
    {
        if matches!(
            io_err.raw_os_error(),
            Some(code)
                if code == libc::ENOENT
                    || code == libc::EPIPE
                    || code == libc::ENOTCONN
                    || code == libc::ECONNREFUSED
                    || code == libc::ECONNRESET
        ) {
            return true;
        }
    }
    false
}

fn is_reconnectable_transport_error(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| {
        cause
            .downcast_ref::<io::Error>()
            .is_some_and(is_reconnectable_io_error)
    })
}

fn is_benign_io_disconnect(err: &anyhow::Error) -> bool {
    let Some(io_err) = err.downcast_ref::<io::Error>() else {
        return false;
    };
    matches!(
        io_err.kind(),
        io::ErrorKind::UnexpectedEof
            | io::ErrorKind::BrokenPipe
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::Interrupted
            | io::ErrorKind::TimedOut
    )
}

fn write_response_frame<W: Write>(writer: &mut W, response: &AgentResponse) -> Result<()> {
    let payload = serde_json::to_vec(response)?;
    let frame = encode_frame(&payload, MAX_AGENT_BIN_RESP_BYTES)?;
    writer.write_all(&frame)?;
    writer.flush()?;
    Ok(())
}

fn handle_connection<S: Read + Write>(
    mut stream: S,
    token: &Arc<RwLock<Zeroizing<[u8; AGENT_TOKEN_BYTES]>>>,
    call_tx: &WakeSyncSender<IncomingAgentCall>,
    stop: &Arc<AtomicBool>,
    call_timeout: Duration,
) {
    let raw = match read_frame(&mut stream, MAX_AGENT_REQ_BYTES) {
        Ok(bytes) => bytes,
        Err(err) => {
            if !is_benign_io_disconnect(&err) {
                let resp = error_response(
                    String::new(),
                    AgentErrorCode::InvalidRequest,
                    "Invalid or oversized agent request frame.",
                );
                let _ = write_response_frame(&mut stream, &resp);
            }
            return;
        }
    };

    let envelope: AgentEnvelope = match serde_json::from_slice(&raw) {
        Ok(env) => env,
        Err(_) => {
            let resp = error_response(
                String::new(),
                AgentErrorCode::InvalidRequest,
                "Malformed agent request envelope.",
            );
            let _ = write_response_frame(&mut stream, &resp);
            return;
        }
    };

    let expected_snapshot = {
        let guard = token
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Zeroizing::new(**guard)
    };

    let now = crate::runtime_ctl::DualClockStamp::now();
    if let Err((code, msg)) = verify_agent_envelope(&envelope, &expected_snapshot, now) {
        let resp = error_response(envelope.id, code, msg);
        let _ = write_response_frame(&mut stream, &resp);
        return;
    }

    let effective_timeout = effective_ipc_timeout(call_timeout, &envelope.request);
    let request_id = envelope.id;
    let (resp_tx, resp_rx) = mpsc::sync_channel(1);
    let incoming = IncomingAgentCall {
        id: request_id.clone(),
        request: envelope.request,
        received_at: Instant::now(),
        response_tx: resp_tx,
    };

    match call_tx.try_send(incoming) {
        Ok(()) => {}
        Err(mpsc::TrySendError::Full(_)) => {
            let resp = error_response(
                request_id,
                AgentErrorCode::RateLimited,
                "Agent request queue is full.",
            );
            let _ = write_response_frame(&mut stream, &resp);
            return;
        }
        Err(mpsc::TrySendError::Disconnected(_)) => {
            let resp = error_response(
                request_id,
                AgentErrorCode::Internal,
                "Agent server is shutting down.",
            );
            let _ = write_response_frame(&mut stream, &resp);
            return;
        }
    }

    let deadline = Instant::now() + effective_timeout;
    let response = loop {
        if stop.load(Ordering::Acquire) {
            break error_response(
                request_id,
                AgentErrorCode::Internal,
                "Agent server is shutting down.",
            );
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break error_response(
                request_id,
                AgentErrorCode::Timeout,
                "Timed out waiting for application response.",
            );
        }
        match resp_rx.recv_timeout(remaining.min(CALL_POLL_SLICE)) {
            Ok(mut resp) => {
                if resp.id.is_empty() {
                    resp.id = request_id;
                }
                break resp;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                break error_response(
                    request_id,
                    AgentErrorCode::Internal,
                    "Agent request dropped before completion.",
                );
            }
        }
    };

    let _ = write_response_frame(&mut stream, &response);
}

#[cfg(windows)]
fn is_valid_windows_pipe_name(name: &str) -> bool {
    let Some(suffix) = name.strip_prefix(WINDOWS_PIPE_PREFIX) else {
        return false;
    };
    !suffix.is_empty()
        && suffix.len() <= 128
        && suffix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

#[cfg(windows)]
fn make_windows_pipe_name(ctl_dir: &Path) -> String {
    let hash16 = compute_dir_hash16(ctl_dir);
    let pid = std::process::id();
    let nonce = generate_nonce_hex();
    format!("{WINDOWS_PIPE_PREFIX}{hash16}-{pid}-{nonce}")
}

#[cfg(windows)]
mod win_pipe {
    use super::*;
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, LocalFree, BOOL, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{
        GetTokenInformation, TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY,
        TOKEN_USER,
    };
    use windows_sys::Win32::Storage::FileSystem::CreateFileW;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    const PIPE_ACCESS_DUPLEX: u32 = 0x0000_0003;
    const FILE_FLAG_FIRST_PIPE_INSTANCE: u32 = 0x0008_0000;
    const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
    const PIPE_TYPE_BYTE: u32 = 0x0000_0000;
    const PIPE_READMODE_BYTE: u32 = 0x0000_0000;
    const PIPE_WAIT: u32 = 0x0000_0000;
    const PIPE_REJECT_REMOTE_CLIENTS: u32 = 0x0000_0008;
    const MAX_PIPE_INSTANCES: u32 = 32;
    const PIPE_BUFFER_BYTES: u32 = 64 * 1024;
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const OPEN_EXISTING: u32 = 3;
    const SECURITY_SQOS_PRESENT: u32 = 0x0010_0000;
    const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;
    const ERROR_BROKEN_PIPE: u32 = 109;
    const ERROR_PIPE_BUSY: u32 = 231;
    const ERROR_NO_DATA: u32 = 232;
    const ERROR_PIPE_NOT_CONNECTED: u32 = 233;
    const ERROR_PIPE_CONNECTED: u32 = 535;
    const ERROR_IO_PENDING: u32 = 997;
    const WAIT_OBJECT_0: u32 = 0;
    const WAIT_TIMEOUT: u32 = 0x0000_0102;
    const WAIT_PIPE_SLICE_MS: u32 = 250;

    #[repr(C)]
    struct Overlapped {
        internal: usize,
        internal_high: usize,
        offset: u32,
        offset_high: u32,
        h_event: HANDLE,
    }

    impl Overlapped {
        fn with_event(h_event: HANDLE) -> Self {
            Self {
                internal: 0,
                internal_high: 0,
                offset: 0,
                offset_high: 0,
                h_event,
            }
        }
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateNamedPipeW(
            lp_name: *const u16,
            dw_open_mode: u32,
            dw_pipe_mode: u32,
            n_max_instances: u32,
            n_out_buffer_size: u32,
            n_in_buffer_size: u32,
            n_default_time_out: u32,
            lp_security_attributes: *mut c_void,
        ) -> HANDLE;
        fn ConnectNamedPipe(h_named_pipe: HANDLE, lp_overlapped: *mut Overlapped) -> BOOL;
        fn DisconnectNamedPipe(h_named_pipe: HANDLE) -> BOOL;
        fn WaitNamedPipeW(lp_named_pipe_name: *const u16, n_time_out: u32) -> BOOL;
        fn CreateEventW(
            lp_event_attributes: *mut c_void,
            b_manual_reset: BOOL,
            b_initial_state: BOOL,
            lp_name: *const u16,
        ) -> HANDLE;
        fn SetEvent(h_event: HANDLE) -> BOOL;
        fn ResetEvent(h_event: HANDLE) -> BOOL;
        fn WaitForMultipleObjects(
            n_count: u32,
            lp_handles: *const HANDLE,
            b_wait_all: BOOL,
            dw_milliseconds: u32,
        ) -> u32;
        fn ReadFile(
            h_file: HANDLE,
            lp_buffer: *mut u8,
            n_number_of_bytes_to_read: u32,
            lp_number_of_bytes_read: *mut u32,
            lp_overlapped: *mut Overlapped,
        ) -> BOOL;
        fn WriteFile(
            h_file: HANDLE,
            lp_buffer: *const u8,
            n_number_of_bytes_to_write: u32,
            lp_number_of_bytes_written: *mut u32,
            lp_overlapped: *mut Overlapped,
        ) -> BOOL;
        fn GetOverlappedResult(
            h_file: HANDLE,
            lp_overlapped: *const Overlapped,
            lp_number_of_bytes_transferred: *mut u32,
            b_wait: BOOL,
        ) -> BOOL;
        fn CancelIoEx(h_file: HANDLE, lp_overlapped: *const Overlapped) -> BOOL;
    }

    pub(super) struct EventHandle(HANDLE);

    // SAFETY: Win32 manual-reset event handles are thread-safe kernel objects.
    unsafe impl Send for EventHandle {}
    // SAFETY: SetEvent, ResetEvent, and WaitForMultipleObjects are thread-safe on a shared event handle.
    unsafe impl Sync for EventHandle {}

    impl EventHandle {
        pub(super) fn new_manual_reset() -> io::Result<Self> {
            // SAFETY: Null attributes and name create an unnamed manual-reset event initially unsignaled.
            let handle = unsafe { CreateEventW(std::ptr::null_mut(), 1, 0, std::ptr::null()) };
            if handle.is_null() || handle == INVALID_HANDLE_VALUE {
                Err(io::Error::last_os_error())
            } else {
                Ok(Self(handle))
            }
        }

        pub(super) fn raw(&self) -> HANDLE {
            self.0
        }

        pub(super) fn signal(&self) {
            // SAFETY: self.0 is a valid Win32 event handle owned by this EventHandle.
            unsafe {
                let _ = SetEvent(self.0);
            }
        }

        fn reset(&self) {
            // SAFETY: self.0 is a valid Win32 event handle owned by this EventHandle.
            unsafe {
                let _ = ResetEvent(self.0);
            }
        }
    }

    impl Drop for EventHandle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                // SAFETY: self.0 is uniquely owned and closed once on drop.
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    pub(super) struct PipeHandle(HANDLE);

    // SAFETY: Exclusively owned Win32 kernel pipe handles are safe to transfer across threads.
    unsafe impl Send for PipeHandle {}

    impl PipeHandle {
        pub(super) fn raw(&self) -> HANDLE {
            self.0
        }

        pub(super) fn disconnect(&self) {
            // SAFETY: self.0 is a valid server-side named pipe handle owned by this PipeHandle.
            unsafe {
                let _ = DisconnectNamedPipe(self.0);
            }
        }
    }

    impl Drop for PipeHandle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                // SAFETY: self.0 is uniquely owned and closed exactly once on drop.
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    struct LocalSd(PSECURITY_DESCRIPTOR);

    impl Drop for LocalSd {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: self.0 was allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW and freed via LocalFree.
                unsafe {
                    LocalFree(self.0 as *mut c_void);
                }
            }
        }
    }

    fn to_wide_nul(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn current_user_sid_string() -> Result<String> {
        let mut token: HANDLE = std::ptr::null_mut();
        // SAFETY: GetCurrentProcess returns a pseudo-handle and token receives the opened process token handle.
        let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
        ensure!(
            opened != 0 && !token.is_null(),
            "OpenProcessToken failed while resolving current user SID."
        );
        let token_guard = PipeHandle(token);

        let mut needed: u32 = 0;
        // SAFETY: Initial call queries required buffer size for TokenUser.
        let _ = unsafe {
            GetTokenInformation(
                token_guard.raw(),
                TokenUser,
                std::ptr::null_mut(),
                0,
                &mut needed,
            )
        };
        ensure!(
            needed as usize >= std::mem::size_of::<TOKEN_USER>(),
            "GetTokenInformation returned insufficient length."
        );
        let mut buffer = vec![0u8; needed as usize];
        let mut returned: u32 = 0;
        // SAFETY: buffer is allocated with needed bytes and receives TOKEN_USER.
        let ok = unsafe {
            GetTokenInformation(
                token_guard.raw(),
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
        // SAFETY: buffer holds at least size_of::<TOKEN_USER>() initialized bytes; read_unaligned handles arbitrary Vec alignment.
        let token_user = unsafe { std::ptr::read_unaligned(buffer.as_ptr() as *const TOKEN_USER) };
        let sid = token_user.User.Sid;
        ensure!(!sid.is_null(), "Process token user SID is null.");

        let mut wide_sid: *mut u16 = std::ptr::null_mut();
        // SAFETY: sid points inside buffer for the duration of this call; wide_sid is freed with LocalFree.
        let conv = unsafe { ConvertSidToStringSidW(sid, &mut wide_sid) };
        ensure!(
            conv != 0 && !wide_sid.is_null(),
            "ConvertSidToStringSidW failed."
        );
        let sid_str = {
            let mut len = 0usize;
            // SAFETY: wide_sid is a valid NUL-terminated UTF-16 string allocated by ConvertSidToStringSidW.
            unsafe {
                while *wide_sid.add(len) != 0 {
                    len += 1;
                }
                let slice = std::slice::from_raw_parts(wide_sid, len);
                String::from_utf16_lossy(slice)
            }
        };
        // SAFETY: wide_sid was allocated by ConvertSidToStringSidW and must be freed via LocalFree.
        unsafe {
            LocalFree(wide_sid as *mut c_void);
        }
        ensure!(sid_str.starts_with("S-1-"), "Unexpected Windows SID format.");
        Ok(sid_str)
    }

    fn create_owner_only_sd() -> Result<LocalSd> {
        let sid = current_user_sid_string()?;
        let sddl = format!("D:P(A;;GA;;;{sid})");
        let wide_sddl = to_wide_nul(&sddl);
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: wide_sddl is NUL-terminated UTF-16; sd is allocated by Advapi32 and owned by LocalSd.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide_sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                std::ptr::null_mut(),
            )
        };
        ensure!(
            ok != 0 && !sd.is_null(),
            "ConvertStringSecurityDescriptorToSecurityDescriptorW failed."
        );
        Ok(LocalSd(sd))
    }

    pub(super) fn create_pipe_instance(pipe_name: &str, is_first: bool) -> Result<PipeHandle> {
        ensure!(
            is_valid_windows_pipe_name(pipe_name),
            "Refusing to create named pipe with unexpected name."
        );
        let sd = create_owner_only_sd()?;
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0 as *mut c_void,
            bInheritHandle: 0,
        };
        let wide_name = to_wide_nul(pipe_name);
        let open_mode = if is_first {
            PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE
        } else {
            PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED
        };
        let pipe_mode = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
        // SAFETY: wide_name is NUL-terminated UTF-16 and sa references a live SECURITY_DESCRIPTOR for the call.
        let handle = unsafe {
            CreateNamedPipeW(
                wide_name.as_ptr(),
                open_mode,
                pipe_mode,
                MAX_PIPE_INSTANCES,
                PIPE_BUFFER_BYTES,
                PIPE_BUFFER_BYTES,
                0,
                &sa as *const SECURITY_ATTRIBUTES as *mut c_void,
            )
        };
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            // SAFETY: GetLastError has no preconditions and reads calling thread error state.
            let err = unsafe { GetLastError() };
            return Err(io::Error::from_raw_os_error(err as i32))
                .with_context(|| format!("CreateNamedPipeW failed with Win32 error {err}."));
        }
        Ok(PipeHandle(handle))
    }

    fn wait_overlapped(
        handle: HANDLE,
        io_event: &EventHandle,
        shutdown_event: Option<&EventHandle>,
        stop: Option<&AtomicBool>,
        ov: &Overlapped,
        timeout: Option<Duration>,
        timeout_msg: &'static str,
    ) -> io::Result<u32> {
        let mut handles = [io_event.raw(), std::ptr::null_mut()];
        let count = if let Some(ev) = shutdown_event {
            handles[1] = ev.raw();
            2u32
        } else {
            1u32
        };
        let wait_ms = match timeout {
            Some(dur) => dur.as_millis().min((u32::MAX - 1) as u128) as u32,
            None => 0xFFFF_FFFF,
        };
        // SAFETY: handles holds `count` (1 or 2) valid Win32 event handles alive for the duration of the call.
        let wait = unsafe { WaitForMultipleObjects(count, handles.as_ptr(), 0, wait_ms) };
        if wait == WAIT_OBJECT_0 {
            let mut transferred: u32 = 0;
            // SAFETY: handle is valid and ov completed because io_event is signaled.
            let ok = unsafe { GetOverlappedResult(handle, ov, &mut transferred, 0) };
            if ok != 0 {
                return Ok(transferred);
            }
            // SAFETY: GetLastError has no preconditions and reads calling thread error state.
            let err = unsafe { GetLastError() };
            return Err(io::Error::from_raw_os_error(err as i32));
        }

        // SAFETY: handle is valid and ov points to the pending OVERLAPPED operation on this stack frame.
        unsafe {
            let _ = CancelIoEx(handle, ov);
        }
        let mut transferred: u32 = 0;
        // SAFETY: handle is valid and ov remains alive on this stack frame until GetOverlappedResult returns.
        let ok = unsafe { GetOverlappedResult(handle, ov, &mut transferred, 1) };
        let stopping = wait == WAIT_OBJECT_0 + 1
            || stop.is_some_and(|s| s.load(Ordering::Acquire));
        if ok != 0 && !stopping {
            return Ok(transferred);
        }
        if stopping {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "Agent IPC server stopping.",
            ));
        }
        if wait == WAIT_TIMEOUT {
            return Err(io::Error::new(io::ErrorKind::TimedOut, timeout_msg));
        }
        // SAFETY: GetLastError has no preconditions and reads calling thread error state.
        let err = unsafe { GetLastError() };
        Err(io::Error::from_raw_os_error(err as i32))
    }

    pub(super) fn connect_named_pipe(
        pipe: &PipeHandle,
        stop: &AtomicBool,
        shutdown_event: &EventHandle,
    ) -> io::Result<bool> {
        if stop.load(Ordering::Acquire) {
            return Ok(false);
        }
        let io_event = EventHandle::new_manual_reset()?;
        let mut ov = Overlapped::with_event(io_event.raw());
        // SAFETY: pipe.raw() is a valid overlapped server-side pipe handle and ov stays live until completion or cancel.
        let ok = unsafe { ConnectNamedPipe(pipe.raw(), &mut ov) };
        if ok != 0 {
            return Ok(true);
        }
        // SAFETY: GetLastError has no preconditions and reads calling thread error state.
        let err = unsafe { GetLastError() };
        if err == ERROR_PIPE_CONNECTED {
            return Ok(true);
        }
        if err == ERROR_IO_PENDING {
            return match wait_overlapped(
                pipe.raw(),
                &io_event,
                Some(shutdown_event),
                Some(stop),
                &ov,
                None,
                "Named pipe connect timed out.",
            ) {
                Ok(_) => Ok(true),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::Interrupted | io::ErrorKind::ConnectionAborted
                    ) =>
                {
                    Ok(false)
                }
                Err(e) => Err(e),
            };
        }
        Err(io::Error::from_raw_os_error(err as i32))
    }

    pub(super) fn connect_client_pipe(pipe_name: &str, timeout: Duration) -> Result<PipeHandle> {
        ensure!(
            is_valid_windows_pipe_name(pipe_name),
            "Refusing to connect to invalid Windows named pipe path."
        );
        let wide_name = to_wide_nul(pipe_name);
        let deadline = Instant::now() + timeout;
        loop {
            // SAFETY: wide_name is NUL-terminated UTF-16; no security attributes or template handle are passed.
            let handle = unsafe {
                CreateFileW(
                    wide_name.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                    std::ptr::null_mut(),
                )
            };
            if handle != INVALID_HANDLE_VALUE && !handle.is_null() {
                return Ok(PipeHandle(handle));
            }
            // SAFETY: GetLastError has no preconditions and reads calling thread error state.
            let err = unsafe { GetLastError() };
            if err == ERROR_PIPE_BUSY {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(io::Error::from_raw_os_error(ERROR_PIPE_BUSY as i32))
                        .context("Timed out waiting for busy agent named pipe.");
                }
                let wait_ms = (remaining.as_millis() as u32).clamp(1, WAIT_PIPE_SLICE_MS);
                // SAFETY: wide_name is NUL-terminated UTF-16.
                let _ = unsafe { WaitNamedPipeW(wide_name.as_ptr(), wait_ms) };
                continue;
            }
            return Err(io::Error::from_raw_os_error(err as i32))
                .with_context(|| format!("Failed to connect to agent named pipe (Win32 error {err})."));
        }
    }

    pub(super) struct PipeStream {
        handle: PipeHandle,
        io_event: EventHandle,
        read_timeout: Option<Duration>,
        write_timeout: Duration,
        stop: Option<Arc<AtomicBool>>,
        shutdown_event: Option<Arc<EventHandle>>,
    }

    impl PipeStream {
        pub(super) fn server(
            handle: PipeHandle,
            read_timeout: Duration,
            write_timeout: Duration,
            stop: Arc<AtomicBool>,
            shutdown_event: Arc<EventHandle>,
        ) -> io::Result<Self> {
            Ok(Self {
                handle,
                io_event: EventHandle::new_manual_reset()?,
                read_timeout: Some(read_timeout),
                write_timeout,
                stop: Some(stop),
                shutdown_event: Some(shutdown_event),
            })
        }

        pub(super) fn client(handle: PipeHandle, timeout: Duration) -> io::Result<Self> {
            Ok(Self {
                handle,
                io_event: EventHandle::new_manual_reset()?,
                read_timeout: Some(timeout),
                write_timeout: timeout,
                stop: None,
                shutdown_event: None,
            })
        }
    }

    fn is_pipe_eof_code(code: u32) -> bool {
        code == ERROR_BROKEN_PIPE || code == ERROR_NO_DATA || code == ERROR_PIPE_NOT_CONNECTED
    }

    impl Read for PipeStream {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            if self
                .stop
                .as_ref()
                .is_some_and(|s| s.load(Ordering::Acquire))
            {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "Agent IPC server stopping.",
                ));
            }
            self.io_event.reset();
            let mut ov = Overlapped::with_event(self.io_event.raw());
            let to_read = buf.len().min(u32::MAX as usize) as u32;
            let mut read_bytes: u32 = 0;
            // SAFETY: handle is valid overlapped pipe, buf is valid for to_read writable bytes, and ov lives until completion or cancel.
            let ok = unsafe {
                ReadFile(
                    self.handle.raw(),
                    buf.as_mut_ptr(),
                    to_read,
                    &mut read_bytes,
                    &mut ov,
                )
            };
            if ok != 0 {
                let mut transferred: u32 = 0;
                // SAFETY: handle is valid and ReadFile completed synchronously.
                let got = unsafe { GetOverlappedResult(self.handle.raw(), &ov, &mut transferred, 0) };
                if got != 0 {
                    return Ok(transferred as usize);
                }
                return Ok(read_bytes as usize);
            }
            // SAFETY: GetLastError has no preconditions and reads calling thread error state.
            let err = unsafe { GetLastError() };
            if is_pipe_eof_code(err) {
                return Ok(0);
            }
            if err != ERROR_IO_PENDING {
                return Err(io::Error::from_raw_os_error(err as i32));
            }
            match wait_overlapped(
                self.handle.raw(),
                &self.io_event,
                self.shutdown_event.as_deref(),
                self.stop.as_deref(),
                &ov,
                self.read_timeout,
                "Named pipe read timed out.",
            ) {
                Ok(n) => Ok(n as usize),
                Err(e) if e.raw_os_error().is_some_and(|c| is_pipe_eof_code(c as u32)) => Ok(0),
                Err(e) => Err(e),
            }
        }
    }

    impl Write for PipeStream {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            if self
                .stop
                .as_ref()
                .is_some_and(|s| s.load(Ordering::Acquire))
            {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "Agent IPC server stopping.",
                ));
            }
            self.io_event.reset();
            let mut ov = Overlapped::with_event(self.io_event.raw());
            let chunk = buf.len().min(u32::MAX as usize) as u32;
            let mut written: u32 = 0;
            // SAFETY: handle is valid overlapped pipe, buf is valid for chunk readable bytes, and ov lives until completion or cancel.
            let ok = unsafe {
                WriteFile(
                    self.handle.raw(),
                    buf.as_ptr(),
                    chunk,
                    &mut written,
                    &mut ov,
                )
            };
            if ok != 0 {
                let mut transferred: u32 = 0;
                // SAFETY: handle is valid and WriteFile completed synchronously.
                let got = unsafe { GetOverlappedResult(self.handle.raw(), &ov, &mut transferred, 0) };
                if got != 0 {
                    return Ok(transferred as usize);
                }
                return Ok(written as usize);
            }
            // SAFETY: GetLastError has no preconditions and reads calling thread error state.
            let err = unsafe { GetLastError() };
            if is_pipe_eof_code(err) {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "Named pipe closed by peer.",
                ));
            }
            if err != ERROR_IO_PENDING {
                return Err(io::Error::from_raw_os_error(err as i32));
            }
            match wait_overlapped(
                self.handle.raw(),
                &self.io_event,
                self.shutdown_event.as_deref(),
                self.stop.as_deref(),
                &ov,
                Some(self.write_timeout),
                "Named pipe write timed out.",
            ) {
                Ok(n) => Ok(n as usize),
                Err(e) if e.raw_os_error().is_some_and(|c| is_pipe_eof_code(c as u32)) => Err(
                    io::Error::new(io::ErrorKind::BrokenPipe, "Named pipe closed by peer."),
                ),
                Err(e) => Err(e),
            }
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
}

#[cfg(unix)]
mod unix_sock {
    use super::*;
    use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
    use std::os::unix::io::AsRawFd;
    use std::os::unix::net::{UnixListener, UnixStream};

    const MAX_UNIX_SOCKET_PATH_BYTES: usize = 104;

    pub(super) fn make_socket_path(ctl_dir: &Path) -> Result<PathBuf> {
        let hash16 = compute_dir_hash16(ctl_dir);
        let pid = std::process::id();
        let nonce = generate_nonce_hex();
        let long_path = ctl_dir.join(format!("quasar-agent-{hash16}-{pid}-{nonce}.sock"));
        if long_path.as_os_str().as_encoded_bytes().len() <= MAX_UNIX_SOCKET_PATH_BYTES {
            return Ok(long_path);
        }
        let short_path = ctl_dir.join(format!("a-{nonce}.sock"));
        ensure!(
            short_path.as_os_str().as_encoded_bytes().len() <= MAX_UNIX_SOCKET_PATH_BYTES,
            "Agent socket directory path exceeds Unix socket length limit."
        );
        Ok(short_path)
    }

    pub(super) fn validate_socket_path(ctl_dir: &Path, socket_path: &Path) -> Result<PathBuf> {
        let canon_dir = fs::canonicalize(ctl_dir)?;
        let parent = socket_path
            .parent()
            .context("Agent socket path has no parent directory.")?;
        let canon_parent = fs::canonicalize(parent)?;
        ensure!(
            canon_parent == canon_dir,
            "Agent socket path escapes control directory."
        );
        let file_name = socket_path
            .file_name()
            .and_then(|n| n.to_str())
            .context("Agent socket path has invalid file name.")?;
        ensure!(
            !file_name.is_empty()
                && !file_name.contains('/')
                && !file_name.contains('\\')
                && file_name != "."
                && file_name != "..",
            "Agent socket file name is invalid."
        );
        let meta = fs::symlink_metadata(socket_path)?;
        ensure!(
            !is_symlink_or_reparse(&meta) && meta.file_type().is_socket(),
            "Agent socket path is not a regular Unix socket."
        );
        // SAFETY: geteuid has no preconditions and returns the effective UID of the calling process.
        let euid = unsafe { libc::geteuid() };
        ensure!(
            meta.uid() == euid && (meta.mode() & 0o077) == 0,
            "Agent socket permissions are not owner-only."
        );
        Ok(canon_dir.join(file_name))
    }

    pub(super) fn bind_listener(ctl_dir: &Path, socket_path: &Path) -> Result<UnixListener> {
        crate::runtime_ctl::ensure_secure_ctl_dir(ctl_dir)?;
        if let Ok(meta) = fs::symlink_metadata(socket_path) {
            ensure!(
                !is_symlink_or_reparse(&meta) && meta.file_type().is_socket(),
                "Refusing to replace non-socket path."
            );
            fs::remove_file(socket_path)?;
        }
        let listener = UnixListener::bind(socket_path)?;
        if let Err(err) = fs::set_permissions(socket_path, fs::Permissions::from_mode(0o600)) {
            drop(listener);
            let _ = fs::remove_file(socket_path);
            return Err(err.into());
        }
        if let Err(err) = validate_socket_path(ctl_dir, socket_path) {
            drop(listener);
            let _ = fs::remove_file(socket_path);
            return Err(err);
        }
        listener.set_nonblocking(true)?;
        Ok(listener)
    }

    #[cfg(target_os = "linux")]
    pub(super) fn verify_peer_uid(stream: &UnixStream) -> Result<()> {
        let fd = stream.as_raw_fd();
        // SAFETY: libc::ucred is a plain C struct of integer fields where all-zero is valid.
        let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: fd is a live UnixStream descriptor and cred/len point to writable memory of matching size.
        let rc = unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                &mut cred as *mut libc::ucred as *mut libc::c_void,
                &mut len,
            )
        };
        ensure!(
            rc == 0 && len as usize == std::mem::size_of::<libc::ucred>(),
            "SO_PEERCRED lookup failed."
        );
        // SAFETY: geteuid has no preconditions and returns the effective UID of the calling process.
        let euid = unsafe { libc::geteuid() };
        ensure!(
            cred.uid == euid,
            "Rejected Unix socket peer with mismatched UID."
        );
        Ok(())
    }

    #[cfg(not(target_os = "linux"))]
    pub(super) fn verify_peer_uid(stream: &UnixStream) -> Result<()> {
        let fd = stream.as_raw_fd();
        let mut peer_uid: libc::uid_t = 0;
        let mut peer_gid: libc::gid_t = 0;
        // SAFETY: fd is a live UnixStream descriptor and peer_uid/peer_gid are valid mutable out parameters.
        let rc = unsafe { libc::getpeereid(fd, &mut peer_uid, &mut peer_gid) };
        ensure!(rc == 0, "getpeereid lookup failed.");
        // SAFETY: geteuid has no preconditions and returns the effective UID of the calling process.
        let euid = unsafe { libc::geteuid() };
        ensure!(
            peer_uid == euid,
            "Rejected Unix socket peer with mismatched UID."
        );
        Ok(())
    }

    pub(super) fn connect_client(
        ctl_dir: &Path,
        socket_path: &Path,
        timeout: Duration,
    ) -> Result<UnixStream> {
        let validated = validate_socket_path(ctl_dir, socket_path)?;
        let stream = UnixStream::connect(&validated)?;
        verify_peer_uid(&stream)?;
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        Ok(stream)
    }
}

fn reap_finished_workers(workers: &Arc<Mutex<Vec<thread::JoinHandle<()>>>>) {
    let mut list = workers
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut idx = 0;
    while idx < list.len() {
        if list[idx].is_finished() {
            let handle = list.swap_remove(idx);
            let _ = handle.join();
        } else {
            idx += 1;
        }
    }
}

struct ActiveConnectionGuard {
    counter: Arc<AtomicUsize>,
}

impl ActiveConnectionGuard {
    fn try_acquire(counter: &Arc<AtomicUsize>, limit: usize) -> Option<Self> {
        let prev = counter.fetch_add(1, Ordering::AcqRel);
        if prev >= limit {
            counter.fetch_sub(1, Ordering::AcqRel);
            return None;
        }
        Some(Self {
            counter: Arc::clone(counter),
        })
    }
}

impl Drop for ActiveConnectionGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
    }
}

fn spawn_connection_worker<S>(
    stream: S,
    token: Arc<RwLock<Zeroizing<[u8; AGENT_TOKEN_BYTES]>>>,
    call_tx: WakeSyncSender<IncomingAgentCall>,
    stop: Arc<AtomicBool>,
    active_connections: Arc<AtomicUsize>,
    workers: Arc<Mutex<Vec<thread::JoinHandle<()>>>>,
    call_timeout: Duration,
) where
    S: Read + Write + Send + 'static,
{
    let Some(conn_guard) =
        ActiveConnectionGuard::try_acquire(&active_connections, AGENT_MAX_CONCURRENT_CONNECTIONS)
    else {
        let mut stream = stream;
        let resp = error_response(
            String::new(),
            AgentErrorCode::RateLimited,
            "Too many concurrent agent connections.",
        );
        let _ = write_response_frame(&mut stream, &resp);
        return;
    };

    reap_finished_workers(&workers);
    let spawned = thread::Builder::new()
        .name("quasar-agent-ipc-worker".into())
        .spawn(move || {
            let _guard = conn_guard;
            handle_connection(stream, &token, &call_tx, &stop, call_timeout);
        });
    if let Ok(handle) = spawned {
        workers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(handle);
    }
}

pub struct AgentIpcServer {
    ctl_dir: PathBuf,
    descriptor: AgentEndpointDescriptor,
    token: Arc<RwLock<Zeroizing<[u8; AGENT_TOKEN_BYTES]>>>,
    stop: Arc<AtomicBool>,
    accept_finished: Arc<AtomicBool>,
    active_connections: Arc<AtomicUsize>,
    accept_thread: Option<thread::JoinHandle<()>>,
    workers: Arc<Mutex<Vec<thread::JoinHandle<()>>>>,
    #[cfg(windows)]
    shutdown_event: Arc<win_pipe::EventHandle>,
    #[cfg(unix)]
    socket_path: PathBuf,
}

impl AgentIpcServer {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn start_in(ctl_dir: PathBuf) -> Result<(Self, mpsc::Receiver<IncomingAgentCall>)> {
        Self::start_in_with_timeout(ctl_dir, AGENT_DEFAULT_CALL_TIMEOUT)
    }

    pub fn start_in_with_timeout(
        ctl_dir: PathBuf,
        call_timeout: Duration,
    ) -> Result<(Self, mpsc::Receiver<IncomingAgentCall>)> {
        crate::runtime_ctl::ensure_secure_ctl_dir(&ctl_dir)?;
        let token = generate_agent_token();
        write_agent_token(&ctl_dir, &token)?;
        let token_arc = Arc::new(RwLock::new(token));
        let stop = Arc::new(AtomicBool::new(false));
        let accept_finished = Arc::new(AtomicBool::new(false));
        let active_connections = Arc::new(AtomicUsize::new(0));
        let workers = Arc::new(Mutex::new(Vec::new()));
        let (tx, rx) = mpsc::sync_channel(AGENT_QUEUE_CAPACITY);
        let wake_tx = WakeSyncSender::new(tx);

        #[cfg(windows)]
        {
            let endpoint = make_windows_pipe_name(&ctl_dir);
            let first_pipe = win_pipe::create_pipe_instance(&endpoint, true)?;
            let spare_pipe = win_pipe::create_pipe_instance(&endpoint, false).ok();
            let shutdown_event = Arc::new(win_pipe::EventHandle::new_manual_reset()?);
            let descriptor = AgentEndpointDescriptor {
                protocol_version: AGENT_PROTOCOL_VERSION,
                pid: std::process::id(),
                transport: TRANSPORT_WINDOWS_PIPE.to_owned(),
                endpoint: endpoint.clone(),
                token_file: AGENT_TOKEN_FILE.to_owned(),
                created_unix_secs: unix_secs_now(),
            };
            let desc_bytes = serde_json::to_vec(&descriptor)?;
            if let Err(err) = write_secure_file(&ctl_dir, AGENT_ENDPOINT_FILE, &desc_bytes) {
                let _ = fs::remove_file(ctl_dir.join(AGENT_TOKEN_FILE));
                return Err(err);
            }

            let t_stop = Arc::clone(&stop);
            let t_finished = Arc::clone(&accept_finished);
            let t_token = Arc::clone(&token_arc);
            let t_active = Arc::clone(&active_connections);
            let t_workers = Arc::clone(&workers);
            let t_shutdown_event = Arc::clone(&shutdown_event);
            let t_endpoint = endpoint;
            let accept_thread = thread::Builder::new()
                .name("quasar-agent-ipc-accept".into())
                .spawn(move || {
                    let mut current_pipe = Some(first_pipe);
                    let mut next_pipe = spare_pipe;
                    while !t_stop.load(Ordering::Acquire) {
                        let pipe = match current_pipe.take().or_else(|| next_pipe.take()) {
                            Some(p) => p,
                            None => match win_pipe::create_pipe_instance(&t_endpoint, false) {
                                Ok(p) => p,
                                Err(_) => {
                                    thread::sleep(Duration::from_millis(10));
                                    continue;
                                }
                            },
                        };
                        if next_pipe.is_none() {
                            next_pipe = win_pipe::create_pipe_instance(&t_endpoint, false).ok();
                        }
                        match win_pipe::connect_named_pipe(&pipe, &t_stop, &t_shutdown_event) {
                            Ok(true) => {}
                            Ok(false) => {
                                pipe.disconnect();
                                break;
                            }
                            Err(_) => {
                                pipe.disconnect();
                                continue;
                            }
                        }
                        if t_stop.load(Ordering::Acquire) {
                            pipe.disconnect();
                            break;
                        }
                        current_pipe = next_pipe
                            .take()
                            .or_else(|| win_pipe::create_pipe_instance(&t_endpoint, false).ok());
                        next_pipe = win_pipe::create_pipe_instance(&t_endpoint, false).ok();
                        let Ok(stream) = win_pipe::PipeStream::server(
                            pipe,
                            AGENT_IO_TIMEOUT,
                            AGENT_WRITE_TIMEOUT,
                            Arc::clone(&t_stop),
                            Arc::clone(&t_shutdown_event),
                        ) else {
                            continue;
                        };
                        spawn_connection_worker(
                            stream,
                            Arc::clone(&t_token),
                            wake_tx.clone(),
                            Arc::clone(&t_stop),
                            Arc::clone(&t_active),
                            Arc::clone(&t_workers),
                            call_timeout,
                        );
                    }
                    t_finished.store(true, Ordering::Release);
                })?;

            Ok((
                Self {
                    ctl_dir,
                    descriptor,
                    token: token_arc,
                    stop,
                    accept_finished,
                    active_connections,
                    accept_thread: Some(accept_thread),
                    workers,
                    shutdown_event,
                },
                rx,
            ))
        }

        #[cfg(unix)]
        {
            let socket_path = unix_sock::make_socket_path(&ctl_dir)?;
            let listener = unix_sock::bind_listener(&ctl_dir, &socket_path)?;
            let descriptor = AgentEndpointDescriptor {
                protocol_version: AGENT_PROTOCOL_VERSION,
                pid: std::process::id(),
                transport: TRANSPORT_UNIX_SOCKET.to_owned(),
                endpoint: socket_path.to_string_lossy().into_owned(),
                token_file: AGENT_TOKEN_FILE.to_owned(),
                created_unix_secs: unix_secs_now(),
            };
            let desc_bytes = serde_json::to_vec(&descriptor)?;
            if let Err(err) = write_secure_file(&ctl_dir, AGENT_ENDPOINT_FILE, &desc_bytes) {
                drop(listener);
                let _ = fs::remove_file(&socket_path);
                let _ = fs::remove_file(ctl_dir.join(AGENT_TOKEN_FILE));
                return Err(err);
            }

            let t_stop = Arc::clone(&stop);
            let t_finished = Arc::clone(&accept_finished);
            let t_token = Arc::clone(&token_arc);
            let t_active = Arc::clone(&active_connections);
            let t_workers = Arc::clone(&workers);
            let accept_thread = thread::Builder::new()
                .name("quasar-agent-ipc-accept".into())
                .spawn(move || {
                    while !t_stop.load(Ordering::Acquire) {
                        match listener.accept() {
                            Ok((stream, _)) => {
                                if t_stop.load(Ordering::Acquire) {
                                    break;
                                }
                                if unix_sock::verify_peer_uid(&stream).is_err() {
                                    continue;
                                }
                                let _ = stream.set_read_timeout(Some(AGENT_IO_TIMEOUT));
                                let _ = stream.set_write_timeout(Some(AGENT_WRITE_TIMEOUT));
                                spawn_connection_worker(
                                    stream,
                                    Arc::clone(&t_token),
                                    wake_tx.clone(),
                                    Arc::clone(&t_stop),
                                    Arc::clone(&t_active),
                                    Arc::clone(&t_workers),
                                    call_timeout,
                                );
                            }
                            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                                thread::sleep(Duration::from_millis(10));
                            }
                            Err(_) => {
                                thread::sleep(Duration::from_millis(10));
                            }
                        }
                    }
                    t_finished.store(true, Ordering::Release);
                })?;

            Ok((
                Self {
                    ctl_dir,
                    descriptor,
                    token: token_arc,
                    stop,
                    accept_finished,
                    active_connections,
                    accept_thread: Some(accept_thread),
                    workers,
                    socket_path,
                },
                rx,
            ))
        }

        #[cfg(not(any(windows, unix)))]
        {
            let _ = (
                call_timeout,
                wake_tx,
                active_connections,
                workers,
                accept_finished,
                stop,
                token_arc,
            );
            anyhow::bail!("Agent IPC server is not supported on this platform.");
        }
    }

    pub fn start() -> Result<(Self, mpsc::Receiver<IncomingAgentCall>)> {
        let dir = crate::instance::ensure_ctl_instance_directory()?;
        Self::start_in(dir)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    #[allow(dead_code)]
    pub fn ctl_dir(&self) -> &Path {
        &self.ctl_dir
    }

    #[allow(dead_code)]
    pub fn descriptor(&self) -> &AgentEndpointDescriptor {
        &self.descriptor
    }

    #[allow(dead_code)]
    pub fn endpoint_name(&self) -> &str {
        &self.descriptor.endpoint
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn token_hex(&self) -> Zeroizing<String> {
        let guard = self
            .token
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Zeroizing::new(crate::runtime_ctl::encode_hex(&guard[..]))
    }

    pub fn rotate_token(&self) -> Result<()> {
        let new_token = generate_agent_token();
        let encoded = Zeroizing::new(crate::runtime_ctl::encode_hex(&new_token[..]));
        let mut guard = self
            .token
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        write_secure_file(&self.ctl_dir, AGENT_TOKEN_FILE, encoded.as_bytes())?;
        *guard = new_token;
        Ok(())
    }

    pub fn is_running(&self) -> bool {
        !self.stop.load(Ordering::Acquire) && !self.accept_finished.load(Ordering::Acquire)
    }

    pub fn active_connections(&self) -> usize {
        self.active_connections.load(Ordering::Acquire)
    }

    pub fn shutdown(&mut self) {
        if self.stop.swap(true, Ordering::AcqRel) && self.accept_thread.is_none() {
            return;
        }
        #[cfg(windows)]
        {
            self.shutdown_event.signal();
        }
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
        let pending_workers = std::mem::take(
            &mut *self
                .workers
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        for worker in pending_workers {
            let _ = worker.join();
        }
        let _ = fs::remove_file(self.ctl_dir.join(AGENT_ENDPOINT_FILE));
        let _ = fs::remove_file(self.ctl_dir.join(AGENT_TOKEN_FILE));
        #[cfg(unix)]
        {
            let _ = fs::remove_file(&self.socket_path);
        }
    }
}

impl Drop for AgentIpcServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct LiveEndpoint {
    descriptor: AgentEndpointDescriptor,
    token: Zeroizing<[u8; AGENT_TOKEN_BYTES]>,
}

pub struct AgentIpcClient {
    ctl_dir: PathBuf,
    descriptor: AgentEndpointDescriptor,
    live: RwLock<LiveEndpoint>,
    timeout: Duration,
    auto_reload_on_unauthorized: bool,
}

impl AgentIpcClient {
    pub fn connect_in(ctl_dir: impl AsRef<Path>) -> Result<Self> {
        Self::connect_in_with_timeout(ctl_dir, AGENT_DEFAULT_CLIENT_TIMEOUT)
    }

    pub fn connect_in_with_timeout(ctl_dir: impl AsRef<Path>, timeout: Duration) -> Result<Self> {
        let dir = ctl_dir.as_ref().to_path_buf();
        let descriptor = read_endpoint_descriptor(&dir)?;
        let token = read_agent_token(&dir)?;
        let initial_descriptor = descriptor.clone();
        Ok(Self {
            ctl_dir: dir,
            descriptor: initial_descriptor,
            live: RwLock::new(LiveEndpoint { descriptor, token }),
            timeout,
            auto_reload_on_unauthorized: false,
        })
    }

    pub fn with_auto_reload_on_unauthorized(mut self, enabled: bool) -> Self {
        self.auto_reload_on_unauthorized = enabled;
        self
    }

    #[allow(dead_code)]
    pub fn connect_default() -> Result<Self> {
        let dir = crate::instance::ensure_ctl_instance_directory()?;
        Self::connect_in(dir)
    }

    #[allow(dead_code)]
    pub fn descriptor(&self) -> &AgentEndpointDescriptor {
        &self.descriptor
    }

    #[allow(dead_code)]
    pub fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }

    #[allow(dead_code)]
    pub fn reload_token(&mut self) -> Result<()> {
        let fresh = read_agent_token(&self.ctl_dir)?;
        let mut guard = self
            .live
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.token = fresh;
        Ok(())
    }

    pub fn reload_endpoint(&self) -> Result<()> {
        let descriptor = read_endpoint_descriptor(&self.ctl_dir)?;
        let token = read_agent_token(&self.ctl_dir)?;
        let mut guard = self
            .live
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.descriptor = descriptor;
        guard.token = token;
        Ok(())
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn send(&self, request: AgentRequest) -> Result<AgentResponse> {
        let id = crate::runtime_ctl::generate_request_uuid();
        self.send_with_id_inner(id, request, self.auto_reload_on_unauthorized)
    }

    pub fn send_resilient(&self, request: AgentRequest) -> Result<AgentResponse> {
        let id = crate::runtime_ctl::generate_request_uuid();
        self.send_with_id_inner(id, request, true)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn send_with_id(&self, id: String, request: AgentRequest) -> Result<AgentResponse> {
        self.send_with_id_inner(id, request, self.auto_reload_on_unauthorized)
    }

    fn send_with_id_inner(
        &self,
        id: String,
        request: AgentRequest,
        reload_on_unauthorized: bool,
    ) -> Result<AgentResponse> {
        let effective_timeout = effective_ipc_timeout(self.timeout, &request);
        match self.send_once(&id, &request, effective_timeout) {
            Ok(resp)
                if !(reload_on_unauthorized
                    && !resp.ok
                    && resp.error_code == Some(AgentErrorCode::Unauthorized)) =>
            {
                return Ok(resp);
            }
            Ok(resp) => {
                let mut last_resp = resp;
                for delay_ms in RECONNECT_BACKOFF_MS {
                    if delay_ms > 0 {
                        thread::sleep(Duration::from_millis(delay_ms));
                    }
                    if self.reload_endpoint().is_err() {
                        continue;
                    }
                    match self.send_once(&id, &request, effective_timeout) {
                        Ok(retry_resp)
                            if !(!retry_resp.ok
                                && retry_resp.error_code == Some(AgentErrorCode::Unauthorized)) =>
                        {
                            return Ok(retry_resp);
                        }
                        Ok(retry_resp) => {
                            last_resp = retry_resp;
                        }
                        Err(err) if is_reconnectable_transport_error(&err) => continue,
                        Err(err) => return Err(err),
                    }
                }
                Ok(last_resp)
            }
            Err(first_err) if is_reconnectable_transport_error(&first_err) => {
                let mut last_err = first_err;
                for delay_ms in RECONNECT_BACKOFF_MS {
                    if delay_ms > 0 {
                        thread::sleep(Duration::from_millis(delay_ms));
                    }
                    if let Err(reload_err) = self.reload_endpoint() {
                        last_err = reload_err;
                        continue;
                    }
                    match self.send_once(&id, &request, effective_timeout) {
                        Ok(retry_resp)
                            if reload_on_unauthorized
                                && !retry_resp.ok
                                && retry_resp.error_code == Some(AgentErrorCode::Unauthorized) =>
                        {
                            continue;
                        }
                        Ok(retry_resp) => return Ok(retry_resp),
                        Err(retry_err) if is_reconnectable_transport_error(&retry_err) => {
                            last_err = retry_err;
                            continue;
                        }
                        Err(retry_err) => return Err(retry_err),
                    }
                }
                Err(last_err)
            }
            Err(err) => Err(err),
        }
    }

    fn send_once(
        &self,
        id: &str,
        request: &AgentRequest,
        timeout: Duration,
    ) -> Result<AgentResponse> {
        let (descriptor, token_hex) = {
            let guard = self
                .live
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            (
                guard.descriptor.clone(),
                Zeroizing::new(crate::runtime_ctl::encode_hex(&guard.token[..])),
            )
        };
        let stamp = crate::runtime_ctl::DualClockStamp::now();
        let envelope = AgentEnvelope {
            id: id.to_owned(),
            token: token_hex.as_str().to_owned(),
            mono_ms: stamp.mono_ms,
            wall_unix_secs: stamp.wall_unix_secs,
            request: request.clone(),
        };
        self.send_envelope_to(&descriptor, &envelope, timeout)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn send_envelope(&self, envelope: &AgentEnvelope) -> Result<AgentResponse> {
        let descriptor = {
            let guard = self
                .live
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.descriptor.clone()
        };
        let effective_timeout = effective_ipc_timeout(self.timeout, &envelope.request);
        self.send_envelope_to(&descriptor, envelope, effective_timeout)
    }

    fn send_envelope_to(
        &self,
        descriptor: &AgentEndpointDescriptor,
        envelope: &AgentEnvelope,
        timeout: Duration,
    ) -> Result<AgentResponse> {
        let payload = serde_json::to_vec(envelope)?;
        let frame = encode_frame(&payload, MAX_AGENT_REQ_BYTES)?;
        let raw_resp = send_raw_frame(&self.ctl_dir, descriptor, &frame, timeout)?;
        let response: AgentResponse =
            serde_json::from_slice(&raw_resp).context("Failed to parse agent response.")?;
        if !envelope.id.is_empty() && !response.id.is_empty() {
            ensure!(
                response.id == envelope.id,
                "Agent response identifier mismatch."
            );
        }
        Ok(response)
    }
}

pub struct LazyAgentIpcClient {
    ctl_dir: PathBuf,
    timeout: Duration,
    client: Option<AgentIpcClient>,
}

impl LazyAgentIpcClient {
    pub fn new(ctl_dir: PathBuf) -> Self {
        Self::with_timeout(ctl_dir, AGENT_DEFAULT_CLIENT_TIMEOUT)
    }

    pub fn with_timeout(ctl_dir: PathBuf, timeout: Duration) -> Self {
        Self {
            ctl_dir,
            timeout,
            client: None,
        }
    }

    fn ensure_connected(&mut self) -> Result<&AgentIpcClient> {
        if self.client.is_none() {
            let mut last_err = None;
            for delay_ms in RECONNECT_BACKOFF_MS {
                if delay_ms > 0 {
                    thread::sleep(Duration::from_millis(delay_ms));
                }
                match AgentIpcClient::connect_in_with_timeout(&self.ctl_dir, self.timeout) {
                    Ok(connected) => {
                        self.client = Some(connected.with_auto_reload_on_unauthorized(true));
                        break;
                    }
                    Err(err) => {
                        last_err = Some(err);
                    }
                }
            }
            if self.client.is_none() {
                return Err(last_err.unwrap_or_else(|| {
                    anyhow::anyhow!("Unable to connect to running QUASAR agent IPC endpoint.")
                }));
            }
        }
        self.client.as_ref().ok_or_else(|| {
            anyhow::anyhow!("Unable to connect to running QUASAR agent IPC endpoint.")
        })
    }

    pub fn send(&mut self, request: AgentRequest) -> Result<AgentResponse> {
        let result = {
            let client = self.ensure_connected()?;
            client.send_resilient(request)
        };
        if result.is_err() {
            self.client = None;
        }
        result
    }
}

fn send_raw_frame(
    ctl_dir: &Path,
    descriptor: &AgentEndpointDescriptor,
    raw_frame: &[u8],
    timeout: Duration,
) -> Result<Vec<u8>> {
    validate_descriptor(ctl_dir, descriptor)?;
    #[cfg(windows)]
    {
        let handle = win_pipe::connect_client_pipe(&descriptor.endpoint, timeout)?;
        let mut stream = win_pipe::PipeStream::client(handle, timeout)?;
        stream.write_all(raw_frame)?;
        stream.flush()?;
        read_frame(&mut stream, MAX_AGENT_BIN_RESP_BYTES)
    }
    #[cfg(unix)]
    {
        let mut stream = unix_sock::connect_client(
            ctl_dir,
            Path::new(&descriptor.endpoint),
            timeout,
        )?;
        stream.write_all(raw_frame)?;
        stream.flush()?;
        read_frame(&mut stream, MAX_AGENT_BIN_RESP_BYTES)
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = (raw_frame, timeout);
        anyhow::bail!("Agent IPC client is not supported on this platform.");
    }
}






