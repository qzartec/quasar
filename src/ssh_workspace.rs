use super::*;
use crate::terminal_io::{self, Control, Event as TerminalEvent};
use std::{collections::VecDeque, io::ErrorKind, sync::mpsc::TrySendError};

#[path = "ssh_live_scan.rs"]
pub(crate) mod live_scan;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WorkspaceMode {
    Interactive,
    SftpOnly,
}

#[derive(Debug)]
pub(crate) struct ShellRequestDenied;

impl std::fmt::Display for ShellRequestDenied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("shell request denied by SSH server")
    }
}

impl std::error::Error for ShellRequestDenied {}

pub(crate) fn is_shell_request_denied(error: &anyhow::Error) -> bool {
    for cause in error.chain() {
        if cause.downcast_ref::<ShellRequestDenied>().is_some() {
            return true;
        }
        if let Some(ssh_err) = cause.downcast_ref::<ssh2::Error>() {
            if matches!(ssh_err.code(), ssh2::ErrorCode::Session(-22 | -21)) {
                return true;
            }
        }
        let lower = cause.to_string().to_ascii_lowercase();
        if lower.contains("channel request denied")
            || lower.contains("shell request denied")
            || lower.contains("shell request failed")
        {
            return true;
        }
    }
    false
}

pub(crate) fn default_lc_ctype(
    lc_all: Option<&str>,
    lc_ctype: Option<&str>,
    lang: Option<&str>,
) -> Option<&'static str> {
    let any_set = [lc_all, lc_ctype, lang]
        .into_iter()
        .flatten()
        .any(|value| !value.trim().is_empty());
    if any_set {
        None
    } else {
        Some("C.UTF-8")
    }
}

const KEEPALIVE_REPLY_TIMEOUT_MS: u32 = 15_000;
const KEEPALIVE_MAX_CONSECUTIVE_TIMEOUTS: u32 = 6;
const INTERACTIVE_GRACE: Duration = Duration::from_millis(1500);
static WORKSPACE_WINDOW_VISIBLE: AtomicBool = AtomicBool::new(true);
static WORKSPACE_MONITORING_ENABLED: AtomicBool = AtomicBool::new(true);

pub(crate) fn set_workspace_window_visible(visible: bool) {
    WORKSPACE_WINDOW_VISIBLE.store(visible, Ordering::Relaxed);
}

pub(crate) fn set_workspace_monitoring_enabled(enabled: bool) {
    WORKSPACE_MONITORING_ENABLED.store(enabled, Ordering::Relaxed);
}

pub(crate) fn is_workspace_monitoring_enabled() -> bool {
    WORKSPACE_MONITORING_ENABLED.load(Ordering::Relaxed)
}

struct TimeoutGuard<'a> {
    session: &'a ssh2::Session,
    previous_ms: u32,
}

impl<'a> TimeoutGuard<'a> {
    fn enter(session: &'a ssh2::Session, timeout_ms: u32) -> Self {
        let previous_ms = session.timeout();
        session.set_timeout(timeout_ms);
        Self {
            session,
            previous_ms,
        }
    }
}

impl Drop for TimeoutGuard<'_> {
    fn drop(&mut self) {
        self.session.set_timeout(self.previous_ms);
    }
}

pub(crate) struct KeepaliveRttMonitor {
    next_due: Instant,
    interval: Duration,
    window_visible: Arc<AtomicBool>,
    last_rtt_ms: Option<u32>,
    consecutive_timeouts: u32,
    last_inbound_rx_at: Option<Instant>,
    unanswered_probe_since: Option<Instant>,
}

impl KeepaliveRttMonitor {
    pub(crate) fn new(interval_secs: u16, window_visible: Arc<AtomicBool>) -> Self {
        let interval = Duration::from_secs(u64::from(interval_secs.max(2)));
        Self {
            next_due: Instant::now() + interval,
            interval,
            window_visible,
            last_rtt_ms: None,
            consecutive_timeouts: 0,
            last_inbound_rx_at: None,
            unanswered_probe_since: None,
        }
    }

    pub(crate) fn configure_session(session: &ssh2::Session, interval_secs: u16) {
        session.set_keepalive(true, u32::from(interval_secs.max(2)));
    }

    pub(crate) fn is_paused(&self) -> bool {
        !self.window_visible.load(Ordering::Relaxed)
            || !WORKSPACE_WINDOW_VISIBLE.load(Ordering::Relaxed)
    }

    pub(crate) fn dead_peer_timeout(&self) -> Duration {
        self.interval
            .saturating_mul(2)
            .max(Duration::from_secs(20))
    }

    pub(crate) fn record_inbound_rx(&mut self, now: Instant) {
        if self.last_inbound_rx_at.is_none_or(|prev| now > prev) {
            self.last_inbound_rx_at = Some(now);
        }
        if let Some(sent_at) = self.unanswered_probe_since {
            if now >= sent_at {
                let rtt_ms = now
                    .saturating_duration_since(sent_at)
                    .as_millis()
                    .min(u128::from(u32::MAX)) as u32;
                self.last_rtt_ms = Some(rtt_ms);
                self.unanswered_probe_since = None;
                self.consecutive_timeouts = 0;
            }
        }
    }

    #[allow(dead_code)]
    pub(crate) fn last_rtt_ms(&self) -> Option<u32> {
        self.last_rtt_ms
    }

    pub(crate) fn probe_if_due(
        &mut self,
        session: &ssh2::Session,
        now: Instant,
    ) -> Result<Option<u32>> {
        if let Some(sent_at) = self.unanswered_probe_since {
            if let Some(rx_at) = self.last_inbound_rx_at.filter(|&rx| rx >= sent_at) {
                let rtt_ms = rx_at
                    .saturating_duration_since(sent_at)
                    .as_millis()
                    .min(u128::from(u32::MAX)) as u32;
                self.last_rtt_ms = Some(rtt_ms);
                self.unanswered_probe_since = None;
                self.consecutive_timeouts = 0;
            } else if now.saturating_duration_since(sent_at) >= self.dead_peer_timeout() {
                bail!(crate::file_ops::LocalizedFileError("msg.5130cdd65c588e42"));
            }
        }
        if now < self.next_due {
            return Ok(None);
        }
        let _timeout = TimeoutGuard::enter(session, KEEPALIVE_REPLY_TIMEOUT_MS);
        match session.keepalive_send() {
            Ok(seconds) => {
                let sent_at = Instant::now();
                if self.unanswered_probe_since.is_none() {
                    self.unanswered_probe_since = Some(sent_at);
                }
                self.next_due = sent_at + Duration::from_secs(u64::from(seconds.max(1)));
                Ok(self.last_rtt_ms)
            }
            Err(error) if error.code() == ssh2::ErrorCode::Session(-37) => {
                self.next_due = Instant::now() + Duration::from_secs(1);
                Ok(None)
            }
            Err(error) if error.code() == ssh2::ErrorCode::Session(-9) => {
                self.consecutive_timeouts = self.consecutive_timeouts.saturating_add(1);
                if self.consecutive_timeouts >= KEEPALIVE_MAX_CONSECUTIVE_TIMEOUTS {
                    return Err(error)
                        .context(crate::file_ops::LocalizedFileError("msg.5130cdd65c588e42"));
                }
                self.next_due = Instant::now() + self.interval;
                Ok(None)
            }
            Err(error) => {
                Err(error).context(crate::file_ops::LocalizedFileError("msg.5130cdd65c588e42"))
            }
        }
    }
}

const INTAKE_DIR_MODE: i32 = 0o700;
const INTAKE_FILE_MODE: i32 = 0o600;
const INTAKE_RETENTION_SECS: u64 = 7 * 24 * 60 * 60;
const INTAKE_CHUNK_SIZE: usize = 32 * 1024;

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub(crate) struct IntakeUploadTask {
    pub file_name: String,
    pub payload: Vec<u8>,
    pub base_dir: Option<String>,
    pub reply: Option<Sender<std::result::Result<IntakeUploadResult, String>>>,
}

#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct IntakeUploadResult {
    pub remote_path: String,
    pub bytes_written: usize,
    pub cleaned_stale_files: usize,
}

pub(crate) fn sanitize_intake_filename(name: &str) -> Result<String> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('\0')
        || trimmed.chars().any(|c| c.is_control())
    {
        bail!("Invalid intake file name");
    }
    if trimmed.len() > 180 {
        bail!("Intake file name exceeds maximum length");
    }
    Ok(trimmed.to_owned())
}

pub(crate) fn is_stale_intake_entry(mtime: Option<u64>, now_unix: u64) -> bool {
    mtime.is_some_and(|modified| now_unix.saturating_sub(modified) > INTAKE_RETENTION_SECS)
}

pub(crate) fn validate_intake_dir_stat(stat: &FileStat, expected_uid: Option<u32>) -> Result<bool> {
    if stat.file_type().is_symlink() {
        bail!("Refusing symlink as remote intake directory");
    }
    if !stat.is_dir() {
        bail!("Remote intake path is not a directory");
    }
    if let Some(uid) = expected_uid {
        if stat.uid != Some(uid) {
            bail!("Remote intake directory owner mismatch");
        }
    }
    let needs_chmod = stat.perm.is_some_and(|perm| (perm & 0o077) != 0);
    Ok(needs_chmod)
}

fn ensure_secure_intake_dir(
    sftp: &ssh2::Sftp,
    base_dir: Option<&str>,
    expected_uid: Option<u32>,
) -> Result<String> {
    let dir = if let Some(custom) = base_dir {
        let trimmed = custom.trim().trim_end_matches('/');
        if trimmed.is_empty() || trimmed.contains('\0') || trimmed.contains("..") {
            bail!("Invalid remote intake base directory");
        }
        trimmed.to_owned()
    } else if let Some(uid) = expected_uid {
        format!("/tmp/quasar-intake-{uid}")
    } else {
        ".quasar-intake".to_owned()
    };

    match sftp.lstat(Path::new(&dir)) {
        Ok(stat) => {
            if validate_intake_dir_stat(&stat, expected_uid)? {
                let tighten = FileStat {
                    size: None,
                    uid: None,
                    gid: None,
                    perm: Some(INTAKE_DIR_MODE as u32),
                    atime: None,
                    mtime: None,
                };
                sftp.setstat(Path::new(&dir), tighten)?;
                let recheck = sftp.lstat(Path::new(&dir))?;
                if validate_intake_dir_stat(&recheck, expected_uid)? {
                    bail!("Unable to enforce 0700 permissions on remote intake directory");
                }
            }
        }
        Err(_) => {
            sftp.mkdir(Path::new(&dir), INTAKE_DIR_MODE)?;
            let created = sftp.lstat(Path::new(&dir))?;
            if validate_intake_dir_stat(&created, expected_uid)? {
                let tighten = FileStat {
                    size: None,
                    uid: None,
                    gid: None,
                    perm: Some(INTAKE_DIR_MODE as u32),
                    atime: None,
                    mtime: None,
                };
                sftp.setstat(Path::new(&dir), tighten)?;
                let recheck = sftp.lstat(Path::new(&dir))?;
                if validate_intake_dir_stat(&recheck, expected_uid)? {
                    bail!("Unable to enforce 0700 permissions on remote intake directory");
                }
            }
        }
    }
    Ok(dir)
}

fn cleanup_stale_intake_files(sftp: &ssh2::Sftp, dir: &str, now_unix: u64) -> usize {
    let Ok(entries) = sftp.readdir(Path::new(dir)) else {
        return 0;
    };
    let mut removed = 0usize;
    for (entry_path, stat) in entries {
        if !stat.is_file() || stat.file_type().is_symlink() {
            continue;
        }
        if is_stale_intake_entry(stat.mtime, now_unix) && sftp.unlink(&entry_path).is_ok() {
            removed += 1;
        }
    }
    removed
}

pub(crate) fn upload_intake_file(
    sftp: &ssh2::Sftp,
    task: &IntakeUploadTask,
    stop: &AtomicBool,
) -> Result<IntakeUploadResult> {
    let safe_name = sanitize_intake_filename(&task.file_name)?;
    let expected_uid = sftp.stat(Path::new(".")).ok().and_then(|stat| stat.uid);
    let dir = ensure_secure_intake_dir(sftp, task.base_dir.as_deref(), expected_uid)?;
    let now_unix = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let cleaned_stale_files = cleanup_stale_intake_files(sftp, &dir, now_unix);

    let mut opened: Option<(String, ssh2::File)> = None;
    for attempt in 0u32..8 {
        let candidate = if attempt == 0 {
            format!("{dir}/{now_unix}-{safe_name}")
        } else {
            format!("{dir}/{now_unix}-{attempt}-{safe_name}")
        };
        match sftp.open_mode(
            Path::new(&candidate),
            OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUSIVE,
            INTAKE_FILE_MODE,
            OpenType::File,
        ) {
            Ok(file) => {
                opened = Some((candidate, file));
                break;
            }
            Err(err) if matches!(err.code(), ssh2::ErrorCode::SFTP(4 | 11)) => continue,
            Err(err) => return Err(err.into()),
        }
    }
    let Some((remote_path, mut file)) = opened else {
        bail!("Unable to allocate unique remote intake file");
    };

    let write_outcome: Result<()> = (|| {
        for chunk in task.payload.chunks(INTAKE_CHUNK_SIZE) {
            if stop.load(Ordering::Relaxed) {
                bail!("Intake upload cancelled");
            }
            file.write_all(chunk)?;
            let _ = pump_active();
        }
        if let Err(err) = file.fsync() {
            if err.code() != ssh2::ErrorCode::SFTP(8) {
                return Err(err.into());
            }
        }
        file.close()?;
        Ok(())
    })();

    if let Err(err) = write_outcome {
        let _ = sftp.unlink(Path::new(&remote_path));
        return Err(err);
    }

    Ok(IntakeUploadResult {
        remote_path,
        bytes_written: task.payload.len(),
        cleaned_stale_files,
    })
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct RemoteMonitorSnapshot {
    pub env_info: Option<crate::remote_monitor::RemoteEnvInfo>,
    pub cpu_percent: Option<f64>,
    pub memory: Option<crate::remote_monitor::MemoryMetrics>,
    pub disks: Vec<crate::remote_monitor::DiskMetrics>,
    pub net_interfaces: Vec<crate::remote_monitor::NetInterfaceSample>,
    pub agent_stopped: bool,
}

#[derive(Clone, Debug)]
struct HostToolsExecRequest {
    request_id: u64,
    command: String,
}

#[derive(Default)]
struct ForwardSnapshot {
    active_rules: Vec<crate::ssh_port_forward::PortForwardRule>,
    detected_ports: Vec<crate::ssh_port_forward::DetectedRemotePort>,
    last_error: Option<String>,
    active_streams: usize,
    stats: HashMap<String, (usize, u64, u64)>,
}

struct ForwardBridge {
    cmd_tx: Sender<crate::ssh_port_forward::ForwardCommand>,
    snapshot: Arc<Mutex<ForwardSnapshot>>,
    intake_tx: Sender<IntakeUploadTask>,
    intake_results: Arc<Mutex<Vec<std::result::Result<String, String>>>>,
    host_tools_tx: Sender<HostToolsExecRequest>,
    host_tools_results: Arc<Mutex<Vec<(u64, std::result::Result<String, String>)>>>,
    remote_monitor: Arc<Mutex<Option<RemoteMonitorSnapshot>>>,
    waker: Option<Arc<dyn Fn() + Send + Sync>>,
}

struct WorkspaceWaiter {
    wake_rx: std::net::UdpSocket,
    wake_tx: Arc<std::net::UdpSocket>,
    woken: Arc<AtomicBool>,
}

impl WorkspaceWaiter {
    fn new() -> Option<Self> {
        let wake_rx = std::net::UdpSocket::bind("127.0.0.1:0").ok()?;
        let addr = wake_rx.local_addr().ok()?;
        wake_rx.set_nonblocking(true).ok()?;
        let wake_tx = std::net::UdpSocket::bind("127.0.0.1:0").ok()?;
        wake_tx.set_nonblocking(true).ok()?;
        wake_tx.connect(addr).ok()?;
        Some(Self {
            wake_rx,
            wake_tx: Arc::new(wake_tx),
            woken: Arc::new(AtomicBool::new(false)),
        })
    }

    fn waker(&self) -> Arc<dyn Fn() + Send + Sync> {
        let tx = self.wake_tx.clone();
        let woken = self.woken.clone();
        Arc::new(move || {
            if !woken.swap(true, Ordering::AcqRel) {
                let _ = tx.send(&[1u8]);
            }
        })
    }

    fn drain_wake(&self) -> bool {
        let mut buf = [0u8; 64];
        while self.wake_rx.recv(&mut buf).is_ok() {}
        self.woken.swap(false, Ordering::AcqRel)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    fn wait_io(
        &self,
        tcp: Option<&std::net::TcpStream>,
        want_write: bool,
        timeout: Duration,
    ) -> bool {
        self.wait_io_directions(tcp, true, want_write, timeout)
    }

    fn wait_io_directions(
        &self,
        tcp: Option<&std::net::TcpStream>,
        want_read: bool,
        want_write: bool,
        timeout: Duration,
    ) -> bool {
        self.wait_io_directions_detail(tcp, want_read, want_write, timeout).0
    }

    #[cfg(windows)]
    fn wait_io_directions_detail(
        &self,
        tcp: Option<&std::net::TcpStream>,
        want_read: bool,
        want_write: bool,
        timeout: Duration,
    ) -> (bool, bool) {
        use std::os::windows::io::AsRawSocket;
        use windows_sys::Win32::Networking::WinSock::{select, FD_SET, TIMEVAL};

        let mut read_set: FD_SET = unsafe { std::mem::zeroed() };
        read_set.fd_array[0] = self.wake_rx.as_raw_socket() as usize;
        read_set.fd_count = 1;
        let tcp_sock = if want_read {
            tcp.map(|stream| stream.as_raw_socket() as usize)
        } else {
            None
        };
        if let Some(sock) = tcp_sock {
            read_set.fd_array[1] = sock;
            read_set.fd_count = 2;
        }

        let mut write_set: FD_SET = unsafe { std::mem::zeroed() };
        let write_ptr = if want_write {
            if let Some(stream) = tcp {
                write_set.fd_array[0] = stream.as_raw_socket() as usize;
                write_set.fd_count = 1;
                &mut write_set as *mut FD_SET
            } else {
                std::ptr::null_mut()
            }
        } else {
            std::ptr::null_mut()
        };

        let tv = TIMEVAL {
            tv_sec: timeout.as_secs().min(i32::MAX as u64) as i32,
            tv_usec: timeout.subsec_micros() as i32,
        };
        // SAFETY: `read_set`, optional `write_set`, and `tv` are valid initialized WinSock structs.
        let ready = unsafe { select(0, &mut read_set, write_ptr, std::ptr::null_mut(), &tv) };
        let tcp_readable = ready > 0
            && tcp_sock.is_some_and(|sock| {
                let count = (read_set.fd_count as usize).min(read_set.fd_array.len());
                read_set.fd_array[..count].contains(&sock)
            });
        (self.drain_wake() || ready > 0, tcp_readable)
    }

    #[cfg(unix)]
    fn wait_io_directions_detail(
        &self,
        tcp: Option<&std::net::TcpStream>,
        want_read: bool,
        want_write: bool,
        timeout: Duration,
    ) -> (bool, bool) {
        use std::os::unix::io::AsRawFd;

        let mut fds = [
            libc::pollfd {
                fd: self.wake_rx.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: -1,
                events: 0,
                revents: 0,
            },
        ];
        let tcp_events = (if want_read { libc::POLLIN } else { 0 })
            | (if want_write { libc::POLLOUT } else { 0 });
        let count = if tcp_events != 0 {
            if let Some(stream) = tcp {
                fds[1] = libc::pollfd {
                    fd: stream.as_raw_fd(),
                    events: tcp_events,
                    revents: 0,
                };
                2
            } else {
                1
            }
        } else {
            1
        };
        let timeout_ms = timeout.as_millis().clamp(1, i32::MAX as u128) as i32;
        // SAFETY: `fds` points to `count` valid initialized `pollfd` structs.
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), count, timeout_ms) };
        let tcp_readable = ready > 0 && count > 1 && (fds[1].revents & libc::POLLIN) != 0;
        (self.drain_wake() || ready > 0, tcp_readable)
    }
}

static FORWARD_BRIDGES: std::sync::OnceLock<Mutex<HashMap<usize, ForwardBridge>>> =
    std::sync::OnceLock::new();

fn forward_bridges() -> &'static Mutex<HashMap<usize, ForwardBridge>> {
    FORWARD_BRIDGES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn stop_token_key(stop: &Arc<AtomicBool>) -> usize {
    Arc::as_ptr(stop) as usize
}

pub(crate) fn send_forward_command(
    stop_token: &Arc<AtomicBool>,
    cmd: crate::ssh_port_forward::ForwardCommand,
) -> bool {
    let key = stop_token_key(stop_token);
    let target = {
        let map = forward_bridges()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.get(&key)
            .map(|bridge| (bridge.cmd_tx.clone(), bridge.waker.clone()))
    };
    target.is_some_and(|(tx, waker)| {
        let ok = tx.send(cmd).is_ok();
        if ok {
            if let Some(wake) = waker {
                wake();
            }
        }
        ok
    })
}

pub(crate) fn active_port_forwards(
    stop_token: &Arc<AtomicBool>,
) -> Vec<crate::ssh_port_forward::PortForwardRule> {
    let key = stop_token_key(stop_token);
    let snapshot = {
        let map = forward_bridges()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.get(&key).map(|bridge| bridge.snapshot.clone())
    };
    snapshot
        .map(|snap| {
            snap.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .active_rules
                .clone()
        })
        .unwrap_or_default()
}

pub(crate) fn detected_remote_ports(
    stop_token: &Arc<AtomicBool>,
) -> Vec<crate::ssh_port_forward::DetectedRemotePort> {
    let key = stop_token_key(stop_token);
    let snapshot = {
        let map = forward_bridges()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.get(&key).map(|bridge| bridge.snapshot.clone())
    };
    snapshot
        .map(|snap| {
            snap.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .detected_ports
                .clone()
        })
        .unwrap_or_default()
}

pub(crate) fn forward_last_error(stop_token: &Arc<AtomicBool>) -> Option<String> {
    let key = stop_token_key(stop_token);
    let snapshot = {
        let map = forward_bridges()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.get(&key).map(|bridge| bridge.snapshot.clone())
    };
    snapshot.and_then(|snap| {
        snap.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .last_error
            .clone()
    })
}

pub(crate) fn forward_stats(
    stop_token: &Arc<AtomicBool>,
) -> HashMap<String, (usize, u64, u64)> {
    let key = stop_token_key(stop_token);
    let snapshot = {
        let map = forward_bridges()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.get(&key).map(|bridge| bridge.snapshot.clone())
    };
    snapshot
        .map(|snap| {
            snap.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .stats
                .clone()
        })
        .unwrap_or_default()
}

pub(crate) fn send_intake_upload(
    stop_token: &Arc<AtomicBool>,
    filename: String,
    bytes: Vec<u8>,
) -> bool {
    let key = stop_token_key(stop_token);
    let target = {
        let map = forward_bridges()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.get(&key)
            .map(|bridge| (bridge.intake_tx.clone(), bridge.waker.clone()))
    };
    target.is_some_and(|(tx, waker)| {
        let ok = tx
            .send(IntakeUploadTask {
                file_name: filename,
                payload: bytes,
                base_dir: None,
                reply: None,
            })
            .is_ok();
        if ok {
            if let Some(wake) = waker {
                wake();
            }
        }
        ok
    })
}

pub(crate) fn take_intake_upload_results(
    stop_token: &Arc<AtomicBool>,
) -> Vec<std::result::Result<String, String>> {
    let key = stop_token_key(stop_token);
    let results = {
        let map = forward_bridges()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.get(&key).map(|bridge| bridge.intake_results.clone())
    };
    results
        .map(|arc| {
            let mut guard = arc
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            std::mem::take(&mut *guard)
        })
        .unwrap_or_default()
}

pub(crate) fn send_host_tools_exec(
    stop_token: &Arc<AtomicBool>,
    request_id: u64,
    command: String,
) -> bool {
    let key = stop_token_key(stop_token);
    let target = {
        let map = forward_bridges()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.get(&key)
            .map(|bridge| (bridge.host_tools_tx.clone(), bridge.waker.clone()))
    };
    target.is_some_and(|(tx, waker)| {
        let ok = tx
            .send(HostToolsExecRequest {
                request_id,
                command,
            })
            .is_ok();
        if ok {
            if let Some(wake) = waker {
                wake();
            }
        }
        ok
    })
}

pub(crate) fn take_host_tools_results(
    stop_token: &Arc<AtomicBool>,
) -> Vec<(u64, std::result::Result<String, String>)> {
    let key = stop_token_key(stop_token);
    let results = {
        let map = forward_bridges()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.get(&key)
            .map(|bridge| bridge.host_tools_results.clone())
    };
    results
        .map(|arc| {
            let mut guard = arc
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            std::mem::take(&mut *guard)
        })
        .unwrap_or_default()
}

pub(crate) fn remote_monitor_metrics(
    stop_token: &Arc<AtomicBool>,
) -> Option<RemoteMonitorSnapshot> {
    let key = stop_token_key(stop_token);
    let slot = {
        let map = forward_bridges()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.get(&key).map(|bridge| bridge.remote_monitor.clone())
    };
    slot.and_then(|arc| {
        arc.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    })
}

fn drain_forward_events(
    rx: &Receiver<crate::ssh_port_forward::ForwardEvent>,
    snapshot: &Arc<Mutex<ForwardSnapshot>>,
) {
    let mut updated = false;
    while let Ok(event) = rx.try_recv() {
        updated = true;
        let mut snap = snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match event {
            crate::ssh_port_forward::ForwardEvent::Added { id, bound_port } => {
                snap.last_error = None;
                if let Some(rule) = snap.active_rules.iter_mut().find(|r| r.id == id) {
                    rule.local_port = bound_port;
                }
            }
            crate::ssh_port_forward::ForwardEvent::Removed { id } => {
                snap.active_rules.retain(|entry| entry.id != id);
                snap.stats.remove(&id);
            }
            crate::ssh_port_forward::ForwardEvent::Error { message } => {
                snap.last_error = Some(message);
            }
            crate::ssh_port_forward::ForwardEvent::DetectedPorts(ports) => {
                snap.last_error = None;
                snap.detected_ports = ports;
            }
        }
    }
    if updated {
        crate::ui_widgets::wake_ui();
    }
}

#[cfg_attr(not(test), allow(dead_code))]
fn run_oneshot_exec(
    session: &ssh2::Session,
    command: &str,
    timeout: Duration,
    max_bytes: usize,
    stop: &AtomicBool,
) -> Result<String> {
    run_oneshot_exec_with_forwards(session, command, timeout, max_bytes, stop, None)
}

fn run_oneshot_exec_with_forwards(
    session: &ssh2::Session,
    command: &str,
    timeout: Duration,
    max_bytes: usize,
    stop: &AtomicBool,
    mut forward_manager: Option<&mut crate::ssh_port_forward::ForwardManager>,
) -> Result<String> {
    let deadline = Instant::now() + timeout;
    let mut channel = {
        let _blocking = BlockingGuard::enter(session, true);
        let _timeout = TimeoutGuard::enter(session, timeout.as_millis().clamp(250, 15_000) as u32);
        let mut ch = session.channel_session()?;
        let _ = ch.handle_extended_data(ssh2::ExtendedData::Merge);
        ch.exec(command)?;
        ch
    };
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        if stop.load(Ordering::Relaxed) {
            let _ = channel.close();
            bail!("Command cancelled");
        }
        if Instant::now() >= deadline {
            let _ = channel.close();
            bail!("Command timed out");
        }
        let _ = pump_active();
        if let Some(fm) = forward_manager.as_deref_mut() {
            let _ = fm.pump(session);
        }
        let read_res = {
            let _blocking = BlockingGuard::enter(session, false);
            channel.read(&mut buf)
        };
        match read_res {
            Ok(0) => {
                if channel.eof() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(n) => {
                let remaining = max_bytes.saturating_sub(out.len());
                let take = n.min(remaining);
                out.extend_from_slice(&buf[..take]);
                if out.len() >= max_bytes {
                    break;
                }
            }
            Err(err) if err.kind() == ErrorKind::WouldBlock => {
                if channel.eof() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(err) => {
                let _ = channel.close();
                return Err(err.into());
            }
        }
    }
    let _blocking = BlockingGuard::enter(session, true);
    let _timeout = TimeoutGuard::enter(session, 500);
    let _ = channel.close();
    let _ = channel.wait_close();
    Ok(String::from_utf8_lossy(&out).into_owned())
}

fn parse_cross_os_phase2_output(
    env: &crate::remote_monitor::RemoteEnvInfo,
    output: &str,
    prev_cpu: &mut Option<crate::remote_monitor::CpuCoreSample>,
) -> RemoteMonitorSnapshot {
    let mut snapshot = RemoteMonitorSnapshot {
        env_info: Some(env.clone()),
        cpu_percent: None,
        memory: None,
        disks: Vec::new(),
        net_interfaces: Vec::new(),
        agent_stopped: false,
    };
    match env.os {
        crate::remote_monitor::RemoteOs::Linux => {
            let (cpu_sec, rest) = output.split_once("===MEM===").unwrap_or((output, ""));
            let (mem_sec, rest) = rest.split_once("===DF===").unwrap_or((rest, ""));
            let (df_sec, net_sec) = rest.split_once("===NET===").unwrap_or((rest, ""));
            let cores = crate::remote_monitor::parse_linux_proc_stat(cpu_sec);
            if let Some(current) = cores.into_iter().next() {
                if let Some(previous) = prev_cpu.as_ref() {
                    snapshot.cpu_percent = Some(current.usage_percent_since(previous));
                }
                *prev_cpu = Some(current);
            }
            let mem = crate::remote_monitor::parse_linux_proc_meminfo(mem_sec);
            if mem.total_kib > 0 {
                snapshot.memory = Some(mem);
            }
            snapshot.disks = crate::remote_monitor::parse_df_kp(df_sec);
            snapshot.net_interfaces = crate::remote_monitor::parse_linux_proc_net_dev(net_sec);
        }
        crate::remote_monitor::RemoteOs::FreeBsd => {
            let (cpu_sec, rest) = output.split_once("===MEM===").unwrap_or((output, ""));
            let (mem_sec, df_sec) = rest.split_once("===DF===").unwrap_or((rest, ""));
            if let Some(current) = crate::remote_monitor::parse_freebsd_cp_time(cpu_sec) {
                if let Some(previous) = prev_cpu.as_ref() {
                    snapshot.cpu_percent = Some(current.usage_percent_since(previous));
                }
                *prev_cpu = Some(current);
            }
            let mem = crate::remote_monitor::parse_freebsd_memory_and_zfs(mem_sec);
            if mem.total_kib > 0 {
                snapshot.memory = Some(mem);
            }
            snapshot.disks = crate::remote_monitor::parse_df_kp(df_sec);
        }
        crate::remote_monitor::RemoteOs::MacOs => {
            let (cpu_sec, df_sec) = output.split_once("===DF===").unwrap_or((output, ""));
            if let Some((user, sys, _idle)) = crate::remote_monitor::parse_macos_cpu_line(cpu_sec) {
                snapshot.cpu_percent = Some((user + sys).clamp(0.0, 100.0));
            }
            snapshot.disks = crate::remote_monitor::parse_df_kp(df_sec);
        }
        crate::remote_monitor::RemoteOs::Unknown => {
            snapshot.disks = crate::remote_monitor::parse_df_kp(output);
        }
    }
    snapshot
}

struct CrossOsMonitorPoller {
    state: crate::remote_monitor::MonitorPollerState,
    prev_cpu: Option<crate::remote_monitor::CpuCoreSample>,
    next_due: Instant,
    enabled: bool,
    consecutive_errors: u32,
}

impl CrossOsMonitorPoller {
    fn new(enabled: bool) -> Self {
        Self {
            state: crate::remote_monitor::MonitorPollerState::default(),
            prev_cpu: None,
            next_due: Instant::now() + Duration::from_secs(4),
            enabled,
            consecutive_errors: 0,
        }
    }

    fn error_backoff(consecutive_errors: u32) -> Duration {
        match consecutive_errors {
            0 | 1 => Duration::from_secs(30),
            2 => Duration::from_secs(60),
            _ => Duration::from_secs(120),
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    fn poll_if_due(
        &mut self,
        session: &ssh2::Session,
        stop: &AtomicBool,
        paused: bool,
    ) -> Option<RemoteMonitorSnapshot> {
        self.poll_if_due_with_forwards(session, stop, paused, None)
    }

    fn poll_if_due_with_forwards(
        &mut self,
        session: &ssh2::Session,
        stop: &AtomicBool,
        paused: bool,
        forward_manager: Option<&mut crate::ssh_port_forward::ForwardManager>,
    ) -> Option<RemoteMonitorSnapshot> {
        if !self.enabled
            || !is_workspace_monitoring_enabled()
            || paused
            || !self.state.should_poll()
            || stop.load(Ordering::Relaxed)
        {
            return None;
        }
        if Instant::now() < self.next_due {
            return None;
        }
        if self.state.env_info.is_none() {
            match run_oneshot_exec_with_forwards(
                session,
                crate::remote_monitor::PHASE1_ENV_PROBE_CMD,
                Duration::from_secs(4),
                16 * 1024,
                stop,
                forward_manager,
            ) {
                Ok(out) => {
                    let info = crate::remote_monitor::parse_remote_env_info(&out);
                    let _ = crate::remote_monitor::choose_monitor_exec_mode(&info.login_shell);
                    self.state.env_info = Some(info);
                    self.consecutive_errors = 0;
                    return None;
                }
                Err(_) => {
                    self.consecutive_errors = self.consecutive_errors.saturating_add(1);
                    self.next_due = Instant::now() + Self::error_backoff(self.consecutive_errors);
                    return None;
                }
            }
        }
        let env = self.state.env_info.clone()?;
        let cmd =
            crate::remote_monitor::phase2_metrics_command(&env, self.state.should_fetch_processes());
        let outcome = run_oneshot_exec_with_forwards(
            session,
            &cmd,
            Duration::from_secs(4),
            128 * 1024,
            stop,
            forward_manager,
        );
        match outcome {
            Ok(out) => {
                self.consecutive_errors = 0;
                self.next_due = Instant::now() + Duration::from_secs(10);
                Some(parse_cross_os_phase2_output(&env, &out, &mut self.prev_cpu))
            }
            Err(_) => {
                self.consecutive_errors = self.consecutive_errors.saturating_add(1);
                self.next_due = Instant::now() + Self::error_backoff(self.consecutive_errors);
                None
            }
        }
    }
}

fn session_pty_flags(
    profile: &Session,
    remote_command: Option<&str>,
    is_prod: bool,
) -> (bool, bool) {
    let tmux_active = profile.is_tmux_active_for_prod(is_prod);
    let interactive_shell = remote_command.is_none() || profile.keep_remote_shell || tmux_active;
    let resize_enabled = remote_command.is_none()
        || profile.remote_command_pty
        || profile.keep_remote_shell
        || tmux_active;
    (interactive_shell, resize_enabled)
}

pub(super) struct Port {
    input: terminal_io::Input,
    controls: terminal_io::Controls,
    output: terminal_io::Output,
    stop: Arc<AtomicBool>,
    pending: VecDeque<(Zeroizing<Vec<u8>>, usize)>,
    pending_output: VecDeque<TerminalEvent>,
    zmodem_filter: terminal_io::ZmodemStreamFilter,
    zmodem_reset: Arc<AtomicBool>,
    in_flight_resize: Option<(u16, u16)>,
    pending_resize: Option<(u16, u16)>,
    resize_enabled: bool,
    interactive_shell: bool,
    workspace_mode: WorkspaceMode,
    window_visible: Arc<AtomicBool>,
    intake_tx: Sender<IntakeUploadTask>,
    intake_rx: Option<Receiver<IntakeUploadTask>>,
    intake_results: Arc<Mutex<Vec<std::result::Result<String, String>>>>,
    forward_rx: Option<Receiver<crate::ssh_port_forward::ForwardCommand>>,
    forward_tx: Option<Sender<crate::ssh_port_forward::ForwardEvent>>,
    forward_event_rx: Option<Receiver<crate::ssh_port_forward::ForwardEvent>>,
    forward_snapshot: Arc<Mutex<ForwardSnapshot>>,
    host_tools_tx: Sender<HostToolsExecRequest>,
    host_tools_rx: Option<Receiver<HostToolsExecRequest>>,
    host_tools_results: Arc<Mutex<Vec<(u64, std::result::Result<String, String>)>>>,
    remote_monitor: Arc<Mutex<Option<RemoteMonitorSnapshot>>>,
    had_user_input: bool,
    last_interactive_at: Option<Instant>,
    last_inbound_rx_at: Option<Instant>,
    registered_in_bridges: bool,
    waiter: Option<WorkspaceWaiter>,
    exec_fallback_deadline: Option<Instant>,
    exec_fallback_cfg: Option<(String, (u32, u32), bool, bool)>,
    resume: Option<ShellResume>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ShellResume {
    Resize,
    Write,
}

enum ResizeStep {
    Sent,
    WouldBlock,
    Failed(anyhow::Error),
}

fn write_closed_the_channel(written: usize, remote_eof: bool) -> bool {
    written == 0 && remote_eof
}

enum WriteStep {
    None,
    Partial,
    Finished,
    Window,
    Blocked,
    Closed,
    Idle,
}

pub(super) enum ShellPump {
    Idle,
    MoreData,
    Busy,
    Ended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PumpState {
    Ended,
    Idle,
    MoreData,
}

const PUMP_READ_CHUNKS: usize = 8;

fn next_pump_state(eof: bool, chunks_read: usize, max_chunks: usize) -> PumpState {
    if eof {
        PumpState::Ended
    } else if chunks_read >= max_chunks {
        PumpState::MoreData
    } else {
        PumpState::Idle
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShellStartMode {
    ExecHooks,
    PlainShell,
    FallbackShell,
}

fn start_interactive_shell<T, E, S>(
    state: &mut T,
    plain_shell: bool,
    banner: Option<&str>,
    exec_hooks: E,
    open_plain_shell: S,
) -> Result<ShellStartMode>
where
    E: FnOnce(&mut T) -> Result<()>,
    S: FnOnce(&mut T, bool) -> Result<()>,
{
    if plain_shell || crate::terminal_directory::banner_prefers_plain_shell(banner) {
        open_plain_shell(state, false)?;
        return Ok(ShellStartMode::PlainShell);
    }
    if exec_hooks(state).is_ok() {
        return Ok(ShellStartMode::ExecHooks);
    }
    open_plain_shell(state, true)?;
    Ok(ShellStartMode::FallbackShell)
}

fn build_pty_modes(utf8: bool, backspace_ctrl_h: bool) -> ssh2::PtyModes {
    let mut modes = ssh2::PtyModes::new();
    if utf8 {
        modes.set_boolean(ssh2::ExtensiblePtyModeOpcode::Extended(42), true);
    }
    modes.set_character(
        ssh2::PtyModeOpcode::VERASE,
        Some(if backspace_ctrl_h { '\x08' } else { '\x7f' }),
    );
    for op in [
        ssh2::PtyModeOpcode::ICRNL,
        ssh2::PtyModeOpcode::ISIG,
        ssh2::PtyModeOpcode::ICANON,
        ssh2::PtyModeOpcode::ECHO,
        ssh2::PtyModeOpcode::ECHOE,
        ssh2::PtyModeOpcode::ECHOK,
        ssh2::PtyModeOpcode::IEXTEN,
        ssh2::PtyModeOpcode::OPOST,
        ssh2::PtyModeOpcode::ONLCR,
    ] {
        modes.set_boolean(op, true);
    }
    modes
}

fn open_configured_channel(
    session: &ssh2::Session,
    term: &str,
    resize_enabled: bool,
    pty_size: (u32, u32),
    utf8: bool,
    backspace_ctrl_h: bool,
) -> Result<ssh2::Channel> {
    let mut channel = session.channel_session()?;
    channel.handle_extended_data(ssh2::ExtendedData::Merge)?;
    if resize_enabled {
        let size = Some((pty_size.0.max(1), pty_size.1.max(1), 0, 0));
        let modes = build_pty_modes(utf8, backspace_ctrl_h);
        if channel.request_pty(term, Some(modes), size).is_err() {
            let mut opened = false;
            if utf8 {
                let fallback_modes = build_pty_modes(false, backspace_ctrl_h);
                opened = channel.request_pty(term, Some(fallback_modes), size).is_ok();
                if !opened {
                    {
                        let _timeout = TimeoutGuard::enter(session, 2_000);
                        let _ = channel.close();
                        let _ = channel.wait_close();
                    }
                    drop(channel);
                    channel = session.channel_session()?;
                    channel.handle_extended_data(ssh2::ExtendedData::Merge)?;
                    let fallback_modes = build_pty_modes(false, backspace_ctrl_h);
                    opened = channel.request_pty(term, Some(fallback_modes), size).is_ok();
                }
            }
            if !opened && channel.request_pty(term, None, size).is_err() {
                {
                    let _timeout = TimeoutGuard::enter(session, 2_000);
                    let _ = channel.close();
                    let _ = channel.wait_close();
                }
                drop(channel);
                channel = session.channel_session()?;
                channel.handle_extended_data(ssh2::ExtendedData::Merge)?;
                channel.request_pty(term, None, size)?;
            }
        }
    }
    let _ = channel.setenv("COLORTERM", "truecolor");
    if utf8 {
        let lc_all = std::env::var("LC_ALL").ok();
        let lc_ctype = std::env::var("LC_CTYPE").ok();
        let lang = std::env::var("LANG").ok();
        if let Some(value) =
            default_lc_ctype(lc_all.as_deref(), lc_ctype.as_deref(), lang.as_deref())
        {
            let _ = channel.setenv("LC_CTYPE", value);
        }
    }
    Ok(channel)
}

enum ProcRead {
    Ok(String),
    NotSupported,
    Transient,
}

fn meminfo_has_complete_fields(text: &str) -> bool {
    text.find("MemTotal:")
        .is_some_and(|index| text[index..].contains('\n'))
        && text
            .find("MemAvailable:")
            .is_some_and(|index| text[index..].contains('\n'))
}

fn read_proc_prefix(
    sftp: &ssh2::Sftp,
    path: &str,
    limit: usize,
    stop_at_newline: bool,
    stop_on_meminfo: bool,
) -> ProcRead {
    let mut file = match sftp.open(Path::new(path)) {
        Ok(file) => file,
        Err(error) => {
            return if matches!(error.code(), ssh2::ErrorCode::SFTP(2 | 3)) {
                ProcRead::NotSupported
            } else {
                ProcRead::Transient
            };
        }
    };
    let mut out = Vec::with_capacity(limit.min(512));
    let mut chunk = [0u8; 256];
    while out.len() < limit {
        let want = (limit - out.len()).min(chunk.len());
        match file.read(&mut chunk[..want]) {
            Ok(0) => break,
            Ok(n) => {
                out.extend_from_slice(&chunk[..n]);
                if stop_at_newline && chunk[..n].contains(&b'\n') {
                    break;
                }
                if stop_on_meminfo {
                    let text = String::from_utf8_lossy(&out);
                    if meminfo_has_complete_fields(&text) {
                        break;
                    }
                }
            }
            Err(_) => {
                if out.is_empty() {
                    return ProcRead::Transient;
                }
                break;
            }
        }
    }
    if out.is_empty() {
        return ProcRead::Transient;
    }
    ProcRead::Ok(String::from_utf8_lossy(&out).into_owned())
}

fn parse_proc_stat_cpu(content: &str) -> Option<(u64, u64)> {
    let line = content.lines().next()?;
    let mut fields = line.split_whitespace();
    if fields.next()? != "cpu" {
        return None;
    }
    let user = fields.next()?.parse::<u64>().ok()?;
    let nice = fields.next()?.parse::<u64>().ok()?;
    let system = fields.next()?.parse::<u64>().ok()?;
    let idle = fields.next()?.parse::<u64>().ok()?;
    let iowait = fields.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    let irq = fields.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    let softirq = fields.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    let steal = fields.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    let idle_total = idle.saturating_add(iowait);
    let total = user
        .saturating_add(nice)
        .saturating_add(system)
        .saturating_add(idle_total)
        .saturating_add(irq)
        .saturating_add(softirq)
        .saturating_add(steal);
    Some((total, idle_total))
}

fn parse_proc_loadavg(content: &str) -> Option<f32> {
    content
        .split_whitespace()
        .next()?
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)
}

fn parse_proc_uptime(content: &str) -> Option<u64> {
    let first = content.split_whitespace().next()?;
    first.split('.').next()?.parse::<u64>().ok()
}

fn parse_proc_meminfo(content: &str) -> Option<u8> {
    let mut total = None;
    let mut available = None;
    let mut free = None;
    for line in content.lines() {
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else {
            continue;
        };
        let Some(val) = parts.next().and_then(|v| v.parse::<u64>().ok()) else {
            continue;
        };
        match key {
            "MemTotal:" => total = Some(val),
            "MemAvailable:" => {
                available = Some(val);
                if total.is_some() {
                    break;
                }
            }
            "MemFree:" => free = Some(val),
            _ => {}
        }
    }
    let total = total.filter(|&v| v > 0)?;
    let avail = available.or(free)?;
    if avail > total {
        return None;
    }
    Some((((total - avail) as u128 * 100) / total as u128).min(100) as u8)
}

pub(super) struct ProcMetricsPoller {
    supported: bool,
    samples_taken: u32,
    parse_failures: u8,
    next_due: Instant,
}

impl ProcMetricsPoller {
    pub(super) fn new() -> Self {
        Self {
            supported: true,
            samples_taken: 0,
            parse_failures: 0,
            next_due: Instant::now() + Duration::from_secs(2),
        }
    }

    pub(super) fn reset(&mut self) {
        self.supported = true;
        self.parse_failures = 0;
        self.next_due = Instant::now() + Duration::from_secs(1);
    }

    pub(super) fn retry_soon(&mut self) {
        self.next_due = Instant::now() + Duration::from_secs(1);
    }

    fn due(&self) -> bool {
        is_workspace_monitoring_enabled() && self.supported && Instant::now() >= self.next_due
    }

    pub(super) fn poll_if_due(
        &mut self,
        sftp: &ssh2::Sftp,
        stop: &AtomicBool,
        pump: bool,
    ) -> Option<crate::terminal_io::HostMetrics> {
        if !self.due() || stop.load(Ordering::Relaxed) {
            return None;
        }
        let yield_step = |this: &mut Self| -> bool {
            if stop.load(Ordering::Relaxed) || !is_workspace_monitoring_enabled() {
                return false;
            }
            if pump {
                match pump_active() {
                    Ok(state) if shell_allows_metrics(&state) => {}
                    _ => {
                        this.next_due = Instant::now() + Duration::from_millis(500);
                        return false;
                    }
                }
            }
            true
        };
        let stat = match read_proc_prefix(sftp, "/proc/stat", 512, true, false) {
            ProcRead::Ok(text) => text,
            ProcRead::NotSupported => {
                self.supported = false;
                return None;
            }
            ProcRead::Transient => {
                self.next_due = Instant::now() + Duration::from_secs(5);
                return None;
            }
        };
        let Some(cpu_ticks) = parse_proc_stat_cpu(&stat) else {
            self.parse_failures = self.parse_failures.saturating_add(1);
            if self.parse_failures >= 3 {
                self.supported = false;
            } else {
                self.next_due = Instant::now() + Duration::from_secs(5);
            }
            return None;
        };
        self.parse_failures = 0;
        if !yield_step(self) {
            return None;
        }
        let load = match read_proc_prefix(sftp, "/proc/loadavg", 128, true, false) {
            ProcRead::Ok(text) => parse_proc_loadavg(&text),
            _ => None,
        };
        if !yield_step(self) {
            return None;
        }
        let uptime = match read_proc_prefix(sftp, "/proc/uptime", 128, true, false) {
            ProcRead::Ok(text) => parse_proc_uptime(&text),
            _ => None,
        };
        if !yield_step(self) {
            return None;
        }
        let memory = match read_proc_prefix(sftp, "/proc/meminfo", 512, false, true) {
            ProcRead::Ok(text) => parse_proc_meminfo(&text),
            _ => None,
        };
        let hostname = if self.samples_taken == 0 {
            if !yield_step(self) {
                return None;
            }
            match read_proc_prefix(sftp, "/proc/sys/kernel/hostname", 128, true, false) {
                ProcRead::Ok(s) => Some(
                    s.trim()
                        .split('.')
                        .next()
                        .unwrap_or("")
                        .to_owned(),
                ),
                _ => None,
            }
        } else {
            None
        };
        self.samples_taken = self.samples_taken.saturating_add(1);
        let delay = if self.samples_taken == 1 {
            Duration::from_secs(2)
        } else {
            Duration::from_secs(5)
        };
        self.next_due = Instant::now() + delay;
        Some(crate::terminal_io::HostMetrics {
            cpu_ticks: Some(cpu_ticks),
            load,
            memory,
            uptime,
            hostname,
        })
    }
}

impl Port {
    pub(super) fn new() -> (terminal_io::Connection, Self) {
        let waiter = WorkspaceWaiter::new();
        let waker = waiter.as_ref().map(WorkspaceWaiter::waker);
        let (connection, input, controls, output) =
            terminal_io::Connection::channels_with_waker(terminal_io::Kind::Pty, waker.clone());
        let stop = connection.stop_token();
        let zmodem_reset = connection.zmodem_reset_token();
        let (forward_cmd_tx, forward_cmd_rx) = mpsc::channel();
        let (forward_event_tx, forward_event_rx) = mpsc::channel();
        let (intake_tx, intake_rx) = mpsc::channel();
        let (host_tools_tx, host_tools_rx) = mpsc::channel();
        let forward_snapshot = Arc::new(Mutex::new(ForwardSnapshot::default()));
        let intake_results = Arc::new(Mutex::new(Vec::new()));
        let host_tools_results = Arc::new(Mutex::new(Vec::new()));
        let remote_monitor = Arc::new(Mutex::new(None));
        {
            let mut map = forward_bridges()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            map.insert(
                stop_token_key(&stop),
                ForwardBridge {
                    cmd_tx: forward_cmd_tx,
                    snapshot: forward_snapshot.clone(),
                    intake_tx: intake_tx.clone(),
                    intake_results: intake_results.clone(),
                    host_tools_tx: host_tools_tx.clone(),
                    host_tools_results: host_tools_results.clone(),
                    remote_monitor: remote_monitor.clone(),
                    waker,
                },
            );
        }
        (
            connection,
            Self {
                input,
                controls,
                output,
                stop,
                pending: VecDeque::new(),
                pending_output: VecDeque::new(),
                zmodem_filter: terminal_io::ZmodemStreamFilter::new(),
                zmodem_reset,
                in_flight_resize: None,
                pending_resize: None,
                resize_enabled: true,
                interactive_shell: false,
                workspace_mode: WorkspaceMode::Interactive,
                window_visible: Arc::new(AtomicBool::new(true)),
                intake_tx,
                intake_rx: Some(intake_rx),
                intake_results,
                forward_rx: Some(forward_cmd_rx),
                forward_tx: Some(forward_event_tx),
                forward_event_rx: Some(forward_event_rx),
                forward_snapshot,
                host_tools_tx,
                host_tools_rx: Some(host_tools_rx),
                host_tools_results,
                remote_monitor,
                had_user_input: false,
                last_interactive_at: None,
                last_inbound_rx_at: None,
                registered_in_bridges: true,
                waiter,
                exec_fallback_deadline: None,
                exec_fallback_cfg: None,
                resume: None,
            },
        )
    }

    fn placeholder() -> Self {
        let (_conn, input, controls, output) =
            terminal_io::Connection::channels_with_waker(terminal_io::Kind::Pty, None);
        let stop = Arc::new(AtomicBool::new(true));
        let zmodem_reset = Arc::new(AtomicBool::new(false));
        let (intake_tx, _intake_rx) = mpsc::channel();
        let (host_tools_tx, _host_tools_rx) = mpsc::channel();
        Self {
            input,
            controls,
            output,
            stop,
            pending: VecDeque::new(),
            pending_output: VecDeque::new(),
            zmodem_filter: terminal_io::ZmodemStreamFilter::new(),
            zmodem_reset,
            in_flight_resize: None,
            pending_resize: None,
            resize_enabled: false,
            interactive_shell: false,
            workspace_mode: WorkspaceMode::Interactive,
            window_visible: Arc::new(AtomicBool::new(false)),
            intake_tx,
            intake_rx: None,
            intake_results: Arc::new(Mutex::new(Vec::new())),
            forward_rx: None,
            forward_tx: None,
            forward_event_rx: None,
            forward_snapshot: Arc::new(Mutex::new(ForwardSnapshot::default())),
            host_tools_tx,
            host_tools_rx: None,
            host_tools_results: Arc::new(Mutex::new(Vec::new())),
            remote_monitor: Arc::new(Mutex::new(None)),
            had_user_input: false,
            last_interactive_at: None,
            last_inbound_rx_at: None,
            registered_in_bridges: false,
            waiter: None,
            exec_fallback_deadline: None,
            exec_fallback_cfg: None,
            resume: None,
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn forward_last_error(&self) -> Option<String> {
        self.forward_snapshot
            .lock()
            .ok()
            .and_then(|guard| guard.last_error.clone())
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn send_intake_upload(&self, filename: String, bytes: Vec<u8>) -> bool {
        self.intake_tx
            .send(IntakeUploadTask {
                file_name: filename,
                payload: bytes,
                base_dir: None,
                reply: None,
            })
            .is_ok()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn take_intake_upload_results(&mut self) -> Vec<std::result::Result<String, String>> {
        self.intake_results
            .lock()
            .ok()
            .map(|mut guard| std::mem::take(&mut *guard))
            .unwrap_or_default()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn send_host_tools_exec(&self, request_id: u64, command: String) -> bool {
        self.host_tools_tx
            .send(HostToolsExecRequest {
                request_id,
                command,
            })
            .is_ok()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn take_host_tools_results(&mut self) -> Vec<(u64, std::result::Result<String, String>)> {
        self.host_tools_results
            .lock()
            .ok()
            .map(|mut guard| std::mem::take(&mut *guard))
            .unwrap_or_default()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn remote_monitor_metrics(&self) -> Option<RemoteMonitorSnapshot> {
        self.remote_monitor
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
    }
    pub(super) fn log_sender(&self) -> terminal_io::Output {
        self.output.clone()
    }
    pub(super) fn connect_log(&self, line: impl Into<String>) {
        let _ = self.output.try_send(TerminalEvent::ConnectLog(line.into()));
    }
    pub(super) fn error(&self, message: String) {
        let _ = self.output.send(TerminalEvent::Error(message));
    }
    pub(super) fn request_openssh_fallback(&self, last_error: String) {
        let _ = self.output.send(TerminalEvent::OpenSshFallback(last_error));
    }
    fn drain_controls(&mut self) {
        for control in self.controls.try_iter() {
            if let Control::Resize(rows, cols) = control {
                self.pending_resize = Some((rows, cols));
            }
        }
        if !self.resize_enabled {
            self.pending_resize = None;
            if self.resume != Some(ShellResume::Resize) {
                self.in_flight_resize = None;
            }
        }
    }

    fn flush_resize(&mut self, mut request: impl FnMut(u32, u32) -> ResizeStep) -> Result<bool> {
        if self.resume == Some(ShellResume::Write) {
            return Ok(true);
        }
        if self.in_flight_resize.is_none() {
            self.in_flight_resize = self.pending_resize.take();
        }
        while let Some((rows, cols)) = self.in_flight_resize {
            match request(u32::from(cols), u32::from(rows)) {
                ResizeStep::Sent => {
                    if let Some(cfg) = &mut self.exec_fallback_cfg {
                        cfg.1 = (u32::from(cols.max(1)), u32::from(rows.max(1)));
                    }
                    self.in_flight_resize = self.pending_resize.take();
                    self.resume = None;
                }
                ResizeStep::WouldBlock => {
                    self.resume = Some(ShellResume::Resize);
                    return Ok(false);
                }
                ResizeStep::Failed(error) => return Err(error),
            }
        }
        Ok(true)
    }

    fn push_output_event(&mut self, event: TerminalEvent) -> bool {
        if !self.pending_output.is_empty() {
            self.pending_output.push_back(event);
            return true;
        }
        match self.output.try_send(event) {
            Ok(()) => true,
            Err(TrySendError::Full(event)) => {
                self.pending_output.push_back(event);
                true
            }
            Err(TrySendError::Disconnected(_)) => false,
        }
    }

    fn emit_read_bytes(&mut self, bytes: &[u8]) -> bool {
        if self.zmodem_reset.swap(false, Ordering::AcqRel) {
            self.zmodem_filter.finish();
        }
        let mut produced = Vec::new();
        self.zmodem_filter
            .emit_chunk(bytes, |event| produced.push(event));
        for event in produced {
            if !self.push_output_event(event) {
                return false;
            }
        }
        true
    }

    fn drain_input(&mut self) {
        while self.pending.len() < 64 {
            let Ok(bytes) = self.input.try_recv() else {
                break;
            };
            if !bytes.is_empty() {
                self.had_user_input = true;
                self.pending.push_back((bytes, 0));
            }
        }
        if !self.pending.is_empty() {
            self.last_interactive_at = Some(Instant::now());
        }
    }

    fn pump(&mut self, session: &ssh2::Session, channel: &mut ssh2::Channel) -> Result<PumpState> {
        if self.stop.load(Ordering::Relaxed) {
            return Ok(PumpState::Ended);
        }
        let _blocking = BlockingGuard::enter(session, false);
        self.pump_nonblocking(channel)
    }
    fn pump_nonblocking(&mut self, channel: &mut ssh2::Channel) -> Result<PumpState> {
        while let Some(event) = self.pending_output.pop_front() {
            match self.output.try_send(event) {
                Ok(()) => {}
                Err(TrySendError::Full(event)) => {
                    self.pending_output.push_front(event);
                    return Ok(PumpState::Idle);
                }
                Err(TrySendError::Disconnected(_)) => return Ok(PumpState::Ended),
            }
        }
        self.drain_controls();
        self.drain_input();
        if !self.flush_resize(|cols, rows| {
            match channel.request_pty_size(cols, rows, None, None) {
                Ok(()) => ResizeStep::Sent,
                Err(error) if error.code() == ssh2::ErrorCode::Session(-37) => {
                    ResizeStep::WouldBlock
                }
                Err(error) => ResizeStep::Failed(error.into()),
            }
        })? {
            return Ok(PumpState::Idle);
        }
        let mut write_window_stalled = false;
        if self.resume != Some(ShellResume::Resize) {
            for _ in 0..64 {
                let step = if let Some((bytes, offset)) = self.pending.front_mut() {
                    if *offset >= bytes.len() {
                        WriteStep::Finished
                    } else {
                        match channel.write(&bytes[*offset..]) {
                            Ok(written) if write_closed_the_channel(written, channel.eof()) => {
                                WriteStep::Closed
                            }
                            Ok(0) => WriteStep::Window,
                            Ok(written) => {
                                *offset += written;
                                if *offset == bytes.len() {
                                    WriteStep::Finished
                                } else {
                                    WriteStep::Partial
                                }
                            }
                            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                                WriteStep::Blocked
                            }
                            Err(error) => return Err(error.into()),
                        }
                    }
                } else if self.resume == Some(ShellResume::Write) {
                    WriteStep::Idle
                } else {
                    WriteStep::None
                };
                match step {
                    WriteStep::Finished => {
                        self.pending.pop_front();
                        self.resume = None;
                        if self.pending.is_empty() {
                            break;
                        }
                    }
                    WriteStep::Window => {
                        self.resume = None;
                        write_window_stalled = true;
                        break;
                    }
                    WriteStep::Partial => {
                        self.resume = None;
                        break;
                    }
                    WriteStep::Idle => {
                        self.resume = None;
                        break;
                    }
                    WriteStep::Blocked => {
                        self.resume = Some(ShellResume::Write);
                        return Ok(PumpState::Idle);
                    }
                    WriteStep::Closed => return Ok(PumpState::Ended),
                    WriteStep::None => break,
                }
            }
        }
        if self.resume.is_some() {
            return Ok(PumpState::Idle);
        }
        let mut buffer = [0; 16384];
        let mut chunks_read = 0usize;
        for _ in 0..PUMP_READ_CHUNKS {
            match channel.read(&mut buffer) {
                Ok(0) => {
                    if channel.eof() {
                        let tail = self.zmodem_filter.flush_pending();
                        if !tail.is_empty() && !self.push_output_event(TerminalEvent::Data(tail.to_vec())) {
                            return Ok(PumpState::Ended);
                        }
                        if !self.pending_output.is_empty() {
                            return Ok(PumpState::Idle);
                        }
                    }
                    return Ok(next_pump_state(channel.eof(), 0, PUMP_READ_CHUNKS));
                }
                Ok(count) => {
                    chunks_read += 1;
                    let now = Instant::now();
                    self.last_interactive_at = Some(now);
                    self.last_inbound_rx_at = Some(now);
                    if !self.emit_read_bytes(&buffer[..count]) {
                        return Ok(PumpState::Ended);
                    }
                    if !self.pending_output.is_empty() {
                        return Ok(PumpState::Idle);
                    }
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                Err(error) => return Err(error.into()),
            }
        }
        Ok(next_pump_state_with_pending(
            channel.eof(),
            chunks_read,
            PUMP_READ_CHUNKS,
            !self.pending.is_empty(),
            self.resume.is_some(),
            write_window_stalled,
        ))
    }
}

fn next_pump_state_with_pending(
    eof: bool,
    chunks_read: usize,
    max_chunks: usize,
    has_pending_write: bool,
    has_resume: bool,
    write_window_stalled: bool,
) -> PumpState {
    let state = next_pump_state(eof, chunks_read, max_chunks);
    if state == PumpState::Idle && has_pending_write && !has_resume && !write_window_stalled {
        PumpState::MoreData
    } else {
        state
    }
}

fn busy_wait_directions(directions: ssh2::BlockDirections) -> (bool, bool) {
    match directions {
        ssh2::BlockDirections::Inbound => (true, false),
        ssh2::BlockDirections::Outbound => (false, true),
        ssh2::BlockDirections::Both => (true, true),
        ssh2::BlockDirections::None => (false, false),
    }
}
impl Drop for Port {
    fn drop(&mut self) {
        if !self.registered_in_bridges {
            return;
        }
        {
            let mut map = forward_bridges()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            map.remove(&stop_token_key(&self.stop));
        }
        let tail = self.zmodem_filter.flush_pending();
        if !tail.is_empty() {
            let _ = self.output.try_send(TerminalEvent::Data(tail.to_vec()));
        }
        let _ = self.output.send(TerminalEvent::Closed);
    }
}

struct BlockingGuard<'a> {
    session: &'a ssh2::Session,
    was_blocking: bool,
}

impl<'a> BlockingGuard<'a> {
    fn enter(session: &'a ssh2::Session, blocking: bool) -> Self {
        let was_blocking = session.is_blocking();
        session.set_blocking(blocking);
        Self {
            session,
            was_blocking,
        }
    }
}

impl Drop for BlockingGuard<'_> {
    fn drop(&mut self) {
        self.session.set_blocking(self.was_blocking);
    }
}

thread_local! {
    static ACTIVE_PUMP: std::cell::RefCell<Option<(Port, Option<ssh2::Channel>, ssh2::Session)>> = const { std::cell::RefCell::new(None) };
}
fn active_interactive_recent(window: Duration) -> bool {
    ACTIVE_PUMP.with(|slot| {
        slot.try_borrow()
            .ok()
            .and_then(|guard| guard.as_ref().and_then(|(port, _, _)| port.last_interactive_at))
            .is_some_and(|at| at.elapsed() < window)
    })
}

fn active_last_inbound_rx_at() -> Option<Instant> {
    ACTIVE_PUMP.with(|slot| {
        slot.try_borrow()
            .ok()
            .and_then(|guard| guard.as_ref().and_then(|(port, _, _)| port.last_inbound_rx_at))
    })
}

fn active_can_poll_tcp() -> bool {
    ACTIVE_PUMP.with(|slot| {
        slot.try_borrow()
            .ok()
            .and_then(|guard| {
                guard.as_ref().map(|(port, channel_slot, _)| {
                    channel_slot.is_some() && port.pending_output.is_empty()
                })
            })
            .unwrap_or(false)
    })
}

fn shell_allows_metrics(state: &ShellPump) -> bool {
    matches!(state, ShellPump::Idle) && !active_interactive_recent(INTERACTIVE_GRACE)
}

fn arm_active_exec_fallback_deadline() {
    ACTIVE_PUMP.with(|slot| {
        if let Ok(mut guard) = slot.try_borrow_mut() {
            if let Some((port, _, _)) = guard.as_mut() {
                if port.exec_fallback_cfg.is_some() && port.exec_fallback_deadline.is_none() {
                    port.exec_fallback_deadline = Some(Instant::now() + Duration::from_millis(400));
                }
            }
        }
    });
}
pub(super) fn pump_active() -> Result<ShellPump> {
    ACTIVE_PUMP.with(|slot| {
        let mut slot = slot
            .try_borrow_mut()
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.92e17ddd662e9953")))?;
        let mut need_exec_fallback = false;
        if let Some((port, channel_slot, session)) = slot.as_mut() {
            let Some(channel) = channel_slot.as_mut() else {
                if port.workspace_mode == WorkspaceMode::SftpOnly {
                    return Ok(if port.stop.load(Ordering::Relaxed) {
                        ShellPump::Ended
                    } else {
                        ShellPump::Idle
                    });
                }
                return Ok(ShellPump::Ended);
            };
            match port.pump(session, channel)? {
                PumpState::Ended => {
                    if channel.eof()
                        && !port.had_user_input
                        && port.exec_fallback_cfg.is_some()
                        && port
                            .exec_fallback_deadline
                            .map_or(true, |deadline| Instant::now() < deadline)
                    {
                        let status = {
                            let _blocking = BlockingGuard::enter(session, true);
                            let _timeout = TimeoutGuard::enter(session, 2_000);
                            let _ = channel.wait_eof();
                            let _ = channel.close();
                            let _ = channel.wait_close();
                            channel.exit_status().unwrap_or(0)
                        };
                        if status != 0 {
                            need_exec_fallback = true;
                        }
                    }
                    if !need_exec_fallback {
                        if channel.eof() && std::mem::take(&mut port.interactive_shell) {
                            let _ = port.output.send(TerminalEvent::SshShellEnded);
                        }
                        return Ok(ShellPump::Ended);
                    }
                }
                PumpState::MoreData => {
                    return Ok(if port.resume.is_some() {
                        ShellPump::Busy
                    } else {
                        ShellPump::MoreData
                    });
                }
                PumpState::Idle => {
                    return Ok(if port.resume.is_some() {
                        ShellPump::Busy
                    } else {
                        ShellPump::Idle
                    });
                }
            }
        }
        if need_exec_fallback {
            if let Some((port, channel_slot, session)) = slot.as_mut() {
                port.exec_fallback_deadline = None;
                port.resume = None;
                port.in_flight_resize = None;
                let cfg = port.exec_fallback_cfg.take();
                let _blocking = BlockingGuard::enter(session, true);
                let _ = channel_slot.take();
                if let Some((term, pty_size, utf8, backspace_ctrl_h)) = cfg {
                    let pty_size = port
                        .pending_resize
                        .take()
                        .map_or(pty_size, |(rows, cols)| {
                            (u32::from(cols.max(1)), u32::from(rows.max(1)))
                        });
                    let mut new_channel = open_configured_channel(
                        session,
                        &term,
                        port.resize_enabled,
                        pty_size,
                        utf8,
                        backspace_ctrl_h,
                    )?;
                    new_channel.shell()?;
                    *channel_slot = Some(new_channel);
                    return Ok(ShellPump::MoreData);
                }
            }
            return Ok(ShellPump::Ended);
        }
        Ok(ShellPump::Idle)
    })
}
struct PumpGuard<'a>(&'a mut Port);
impl Drop for PumpGuard<'_> {
    fn drop(&mut self) {
        ACTIVE_PUMP.with(|slot| {
            if let Some((owned, _, _)) = slot.borrow_mut().take() {
                *self.0 = owned;
            }
        });
    }
}
impl Worker<'_> {
    pub(super) fn serve_workspace(
        &mut self,
        receive: &Receiver<Request>,
        terminal: &mut Port,
        scan: &mut live_scan::Pump,
    ) -> Result<()> {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.serve_workspace_inner(receive, terminal, scan)
        })) {
            Ok(result) => result,
            Err(payload) => {
                let reason = if let Some(text) = payload.downcast_ref::<&str>() {
                    (*text).to_owned()
                } else if let Some(text) = payload.downcast_ref::<String>() {
                    text.clone()
                } else {
                    "unexpected panic".to_owned()
                };
                bail!("SSH workspace worker panicked: {reason}");
            }
        }
    }

    fn serve_workspace_inner(
        &mut self,
        receive: &Receiver<Request>,
        terminal: &mut Port,
        scan: &mut live_scan::Pump,
    ) -> Result<()> {
        use crate::ssh_options::Browser;
        let mut transport = self.connect(false, false)?;
        KeepaliveRttMonitor::configure_session(
            &transport.session,
            self.profile.effective_keepalive_seconds(),
        );
        let env_registry = crate::env_labels::Registry::load();
        let is_prod = crate::env_labels::is_prod_environment(
            &self.profile.environment,
            Some(&env_registry),
        );
        let remote_command = self
            .profile
            .remote_exec_command_with_registry(Some(&env_registry))?;
        let (interactive_shell, resize_enabled) =
            session_pty_flags(self.profile, remote_command.as_deref(), is_prod);
        terminal.interactive_shell = interactive_shell;
        terminal.resize_enabled = resize_enabled;
        terminal.connect_log("Opening shell channel...");
        terminal.drain_controls();
        let initial_pty_size = terminal
            .pending_resize
            .take()
            .map_or((100u32, 30u32), |(rows, cols)| {
                (u32::from(cols.max(1)), u32::from(rows.max(1)))
            });
        let utf8 = self.profile.encoding == crate::text_codec::TextEncoding::Utf8;
        let backspace_ctrl_h = self.profile.options.backspace_ctrl_h;
        let mut workspace_mode = WorkspaceMode::Interactive;
        let mut started_mode = ShellStartMode::PlainShell;
        let mut channel: Option<ssh2::Channel> = if let Some(command) = remote_command {
            let mut ch = open_configured_channel(
                &transport.session,
                &self.profile.options.term,
                terminal.resize_enabled,
                initial_pty_size,
                utf8,
                backspace_ctrl_h,
            )?;
            terminal.connect_log(format!("Executing remote command: {command}"));
            ch.exec(&command)?;
            Some(ch)
        } else {
            let banner = transport.session.banner().map(str::to_owned);
            let term = self.profile.options.term.clone();
            let resize_enabled = terminal.resize_enabled;
            let nonce = crate::terminal_directory::generate_session_nonce();
            let _ = terminal
                .output
                .send(TerminalEvent::ShellNonce(nonce.clone()));
            let open_attempt: Result<(Option<ssh2::Channel>, ShellStartMode)> = (|| {
                let mut slot = Some(open_configured_channel(
                    &transport.session,
                    &term,
                    resize_enabled,
                    initial_pty_size,
                    utf8,
                    backspace_ctrl_h,
                )?);
                let mode = start_interactive_shell(
                    &mut slot,
                    self.profile.options.plain_shell,
                    banner.as_deref(),
                    |slot| {
                        let cmd = crate::terminal_directory::shell_command_with_nonce_and_monitoring(
                            &nonce,
                            is_workspace_monitoring_enabled(),
                        );
                        slot.as_mut()
                            .expect("shell channel")
                            .exec(&cmd)
                            .map_err(Into::into)
                    },
                    |slot, reopen| {
                        if reopen {
                            if let Some(mut old) = slot.take() {
                                let _timeout = TimeoutGuard::enter(&transport.session, 2_000);
                                let _ = old.close();
                                let _ = old.wait_close();
                                drop(old);
                            }
                            *slot = Some(open_configured_channel(
                                &transport.session,
                                &term,
                                resize_enabled,
                                initial_pty_size,
                                utf8,
                                backspace_ctrl_h,
                            )?);
                        }
                        slot.as_mut()
                            .expect("shell channel")
                            .shell()
                            .map_err(Into::into)
                    },
                )?;
                Ok((slot, mode))
            })();
            match open_attempt {
                Ok((slot, mode)) => {
                    started_mode = mode;
                    slot
                }
                Err(error) if is_shell_request_denied(&error) => {
                    workspace_mode = WorkspaceMode::SftpOnly;
                    terminal.workspace_mode = WorkspaceMode::SftpOnly;
                    terminal.interactive_shell = false;
                    terminal.resize_enabled = false;
                    terminal.connect_log(
                        "Shell request denied by server; continuing in SFTP-only mode",
                    );
                    None
                }
                Err(error) => return Err(error),
            }
        };
        if let Some(ch) = channel.as_mut() {
            if started_mode == ShellStartMode::ExecHooks {
                terminal.exec_fallback_deadline = None;
                terminal.exec_fallback_cfg = Some((
                    self.profile.options.term.clone(),
                    initial_pty_size,
                    utf8,
                    backspace_ctrl_h,
                ));
            }
            terminal.drain_controls();
            if let Some((rows, cols)) = terminal.pending_resize.take() {
                let pty_size = (u32::from(cols.max(1)), u32::from(rows.max(1)));
                if let Some(cfg) = &mut terminal.exec_fallback_cfg {
                    cfg.1 = pty_size;
                }
                let _ = ch.request_pty_size(pty_size.0, pty_size.1, None, None);
            }
        }
        let compression = [ssh2::MethodType::CompCs, ssh2::MethodType::CompSc]
            .map(|method| transport.session.methods(method).unwrap_or("none"))
            .join(" / ");
        if let Some(method) = transport.resolved_method {
            let _ = terminal
                .output
                .send(TerminalEvent::ConnectMethodResolved(method));
            let _ = self.send.send(Event::ConnectMethodResolved(method));
        }
        let shell_only =
            self.profile.options.shell_only && workspace_mode != WorkspaceMode::SftpOnly;
        let open_sftp = !shell_only
            && (self.profile.options.browser == Browser::Sftp
                || workspace_mode == WorkspaceMode::SftpOnly);
        if open_sftp {
            let sftp_res = {
                let _timeout = TimeoutGuard::enter(&transport.session, 4_000);
                transport.session.sftp()
            };
            match sftp_res {
                Ok(sftp) => transport.sftp = Some(sftp),
                Err(error) => {
                    let error = Arc::new(anyhow::Error::new(error));
                    let kind = NoticeKind::HomeOpen;
                    let original = kind.display(&error);
                    self.send.send(Event::NoticeDetail {
                        kind,
                        error,
                        original: original.clone(),
                    })?;
                    self.send.send(Event::Notice(original))?;
                }
            }
        }
        terminal.output.send(TerminalEvent::SshInfo(Box::new(
            crate::ssh_session_info::Info::new(
                self.profile,
                transport.authentication,
                compression,
                Some(transport.sftp.is_some()),
            ),
        )))?;
        let _ = terminal
            .output
            .try_send(TerminalEvent::StatusPhrase("msg.a6344c4aded04a89"));
        let (key, _) = transport
            .session
            .host_key()
            .context(crate::i18n::text("msg.850100fae990e2fc"))?;
        let identity = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(
                &self.profile.host,
                self.profile.port,
                &self.profile.user,
                key
            ))?)
        );
        if ACTIVE_PUMP.with(|slot| slot.borrow().is_some()) {
            bail!(crate::i18n::text("msg.cd40c019fad99c02"));
        }
        let metrics_output = terminal.log_sender();
        let window_visible = terminal.window_visible.clone();
        let intake_rx = terminal.intake_rx.take();
        let intake_results = terminal.intake_results.clone();
        let forward_rx = terminal.forward_rx.take();
        let forward_tx = terminal.forward_tx.take();
        let forward_event_rx = terminal.forward_event_rx.take();
        let forward_snapshot = terminal.forward_snapshot.clone();
        let host_tools_rx = terminal.host_tools_rx.take();
        let host_tools_results = terminal.host_tools_results.clone();
        let remote_monitor_slot = terminal.remote_monitor.clone();
        let waiter = terminal.waiter.take();
        let wake_tcp = self
            .socket
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .and_then(|s| s.try_clone().ok());
        let owned = std::mem::replace(terminal, Port::placeholder());
        ACTIVE_PUMP.with(|slot| {
            *slot.borrow_mut() = Some((owned, channel, transport.session.clone()))
        });
        let _pump_guard = PumpGuard(terminal);
        let _ = pump_active()?;
        let mut files_available = !shell_only && self.profile.options.browser == Browser::Scp;
        let initial_listing = if shell_only {
            Ok(())
        } else {
            match (&transport.sftp, self.profile.options.browser, workspace_mode) {
                (Some(sftp), Browser::Sftp, _) | (Some(sftp), _, WorkspaceMode::SftpOnly) => (|| {
                    let home = remote_string(sftp.realpath(Path::new("."))?)?;
                    let _ = pump_active()?;
                    files_available = true;
                    self.send.send(Event::Connected { home: home.clone() })?;
                    list(sftp, 0, &home, self.send)
                })(),
                (None, Browser::Scp, WorkspaceMode::Interactive) => {
                    self.send.send(Event::Connected { home: "/".into() })?;
                    scp::list(&transport.session, ".", 0, self.send, self.stop, self.stop)
                }
                _ => Ok(()),
            }
        };
        if let Err(error) = initial_listing {
            let error = Arc::new(error);
            let original = NoticeKind::HomeRead.display(&error);
            self.send.send(Event::NoticeDetail {
                kind: NoticeKind::HomeRead,
                error: error.clone(),
                original: original.clone(),
            })?;
            self.send.send(Event::Notice(original))?;
        }
        if workspace_mode == WorkspaceMode::SftpOnly && !files_available {
            bail!("SSH server denied interactive shell and SFTP subsystem is unavailable");
        }
        if !files_available {
            self.send.send(Event::TerminalOnly)?;
        }
        arm_active_exec_fallback_deadline();
        let mut proc_poller = ProcMetricsPoller::new();
        let mut cross_os_poller = CrossOsMonitorPoller::new(!shell_only);
        let mut keepalive_monitor =
            KeepaliveRttMonitor::new(self.profile.effective_keepalive_seconds(), window_visible);
        let mut forward_manager = crate::ssh_port_forward::ForwardManager::new();
        for rule in self
            .profile
            .port_forwards
            .iter()
            .filter(|rule| rule.auto_start)
        {
            let mut active_rule = rule.clone();
            let id = active_rule.id.clone();
            match forward_manager.add_rule(active_rule.clone(), Some(&transport.session)) {
                Ok(bound_port) => {
                    active_rule.local_port = bound_port;
                    if let Ok(mut snap) = forward_snapshot.lock() {
                        snap.active_rules.retain(|entry| entry.id != id);
                        snap.active_rules.push(active_rule);
                    }
                    if let Some(tx) = forward_tx.as_ref() {
                        let _ = tx.send(crate::ssh_port_forward::ForwardEvent::Added {
                            id,
                            bound_port,
                        });
                    }
                }
                Err(err) => {
                    if let Some(tx) = forward_tx.as_ref() {
                        let _ = tx.send(crate::ssh_port_forward::ForwardEvent::Error {
                            message: format!("{err:#}"),
                        });
                    }
                }
            }
        }
        if let Some(ev_rx) = forward_event_rx.as_ref() {
            drain_forward_events(ev_rx, &forward_snapshot);
        }
        let result = (|| -> Result<()> {
            while !self.stop.load(Ordering::Relaxed) {
                let had_more_data = match pump_active()? {
                    ShellPump::Ended => break,
                    ShellPump::Busy => {
                        if let Some(waiter) = waiter.as_ref() {
                            let (want_read, want_write) =
                                busy_wait_directions(transport.session.block_directions());
                            let poll_tcp = if want_read || want_write {
                                wake_tcp.as_ref()
                            } else {
                                None
                            };
                            waiter.wait_io_directions(
                                poll_tcp,
                                want_read,
                                want_write,
                                Duration::from_millis(4),
                            );
                        } else {
                            std::thread::sleep(Duration::from_millis(2));
                        }
                        continue;
                    }
                    ShellPump::MoreData => true,
                    ShellPump::Idle => false,
                };
                if let Some(rx) = forward_rx.as_ref() {
                    while let Ok(cmd) = rx.try_recv() {
                        match cmd {
                            crate::ssh_port_forward::ForwardCommand::Add(rule) => {
                                let mut active_rule = rule.clone();
                                let id = active_rule.id.clone();
                                match forward_manager.add_rule(rule, Some(&transport.session)) {
                                    Ok(bound_port) => {
                                        active_rule.local_port = bound_port;
                                        if let Ok(mut snap) = forward_snapshot.lock() {
                                            snap.active_rules.retain(|entry| entry.id != id);
                                            snap.active_rules.push(active_rule);
                                        }
                                        if let Some(tx) = forward_tx.as_ref() {
                                            let _ = tx.send(
                                                crate::ssh_port_forward::ForwardEvent::Added {
                                                    id,
                                                    bound_port,
                                                },
                                            );
                                        }
                                    }
                                    Err(err) => {
                                        if let Some(tx) = forward_tx.as_ref() {
                                            let _ = tx.send(
                                                crate::ssh_port_forward::ForwardEvent::Error {
                                                    message: format!("{err:#}"),
                                                },
                                            );
                                        }
                                    }
                                }
                            }
                            crate::ssh_port_forward::ForwardCommand::Remove(id) => {
                                if forward_manager.remove_rule(&id) {
                                    if let Ok(mut snap) = forward_snapshot.lock() {
                                        snap.active_rules.retain(|entry| entry.id != id);
                                    }
                                    if let Some(tx) = forward_tx.as_ref() {
                                        let _ = tx.send(
                                            crate::ssh_port_forward::ForwardEvent::Removed { id },
                                        );
                                    }
                                }
                            }
                            crate::ssh_port_forward::ForwardCommand::ScanRemotePorts => {
                                match crate::ssh_port_forward::ForwardManager::scan_remote_ports(
                                    &transport.session,
                                ) {
                                    Ok(ports) => {
                                        if let Ok(mut snap) = forward_snapshot.lock() {
                                            snap.detected_ports = ports.clone();
                                            snap.last_error = None;
                                        }
                                        if let Some(tx) = forward_tx.as_ref() {
                                            let _ = tx.send(
                                                crate::ssh_port_forward::ForwardEvent::DetectedPorts(
                                                    ports,
                                                ),
                                            );
                                        }
                                    }
                                    Err(err) => {
                                        if let Some(tx) = forward_tx.as_ref() {
                                            let _ = tx.send(
                                                crate::ssh_port_forward::ForwardEvent::Error {
                                                    message: format!("{err:#}"),
                                                },
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                let forward_active = forward_manager.pump(&transport.session);
                for err_msg in forward_manager.take_errors() {
                    if let Some(tx) = forward_tx.as_ref() {
                        let _ = tx.send(crate::ssh_port_forward::ForwardEvent::Error {
                            message: err_msg,
                        });
                    }
                }
                {
                    let mut snap = forward_snapshot
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    snap.active_streams = forward_manager.active_stream_count();
                    snap.stats = forward_manager.rule_stats();
                }
                if let Some(ev_rx) = forward_event_rx.as_ref() {
                    drain_forward_events(ev_rx, &forward_snapshot);
                }
                if let Some(rx_at) = active_last_inbound_rx_at() {
                    keepalive_monitor.record_inbound_rx(rx_at);
                }
                if forward_active {
                    keepalive_monitor.record_inbound_rx(Instant::now());
                }
                keepalive_monitor.probe_if_due(&transport.session, Instant::now())?;
                if let Some(rx) = intake_rx.as_ref() {
                    while let Ok(task) = rx.try_recv() {
                        if transport.sftp.is_none() && !shell_only {
                            let sftp_res = {
                                let _timeout = TimeoutGuard::enter(&transport.session, 4_000);
                                transport.session.sftp()
                            };
                            if let Ok(sftp) = sftp_res {
                                transport.sftp = Some(sftp);
                            }
                        }
                        let outcome = if let Some(sftp) = transport.sftp.as_ref() {
                            upload_intake_file(sftp, &task, self.stop)
                                .map_err(|err| format!("{err:#}"))
                        } else {
                            Err("SFTP channel is not available for intake upload".to_owned())
                        };
                        let result_entry = outcome
                            .as_ref()
                            .map(|res| res.remote_path.clone())
                            .map_err(Clone::clone);
                        if let Ok(mut results) = intake_results.lock() {
                            if results.len() >= 64 {
                                let _ = results.remove(0);
                            }
                            results.push(result_entry);
                        }
                        if let Some(reply) = task.reply {
                            let _ = reply.send(outcome);
                        }
                        crate::ui_widgets::wake_ui();
                    }
                }
                if let Some(rx) = host_tools_rx.as_ref() {
                    while let Ok(req) = rx.try_recv() {
                        let outcome = if shell_only {
                            Err("Host tools exec is disabled in shell-only mode".to_owned())
                        } else {
                            run_oneshot_exec_with_forwards(
                                &transport.session,
                                &req.command,
                                Duration::from_secs(5),
                                512 * 1024,
                                self.stop,
                                Some(&mut forward_manager),
                            )
                            .map_err(|err| format!("{err:#}"))
                        };
                        if let Ok(mut results) = host_tools_results.lock() {
                            if results.len() >= 64 {
                                let _ = results.remove(0);
                            }
                            results.push((req.request_id, outcome));
                        }
                        crate::ui_widgets::wake_ui();
                    }
                }
                let scan_progress = scan.tick(Some(&transport.session));
                let request = if had_more_data || forward_active || scan_progress {
                    match receive.try_recv() {
                        Ok(request) => request,
                        Err(mpsc::TryRecvError::Empty) => continue,
                        Err(mpsc::TryRecvError::Disconnected) => break,
                    }
                } else {
                    let idle_req = if let Some(waiter) = waiter.as_ref() {
                        match receive.try_recv() {
                            Ok(request) => Some(request),
                            Err(mpsc::TryRecvError::Disconnected) => break,
                            Err(mpsc::TryRecvError::Empty) => {
                                let poll_tcp = active_can_poll_tcp()
                                    .then_some(wake_tcp.as_ref())
                                    .flatten();
                                let timeout = if poll_tcp.is_some() {
                                    Duration::from_millis(8)
                                } else {
                                    Duration::from_millis(4)
                                };
                                let (woken, tcp_readable) = waiter.wait_io_directions_detail(
                                    poll_tcp, true, false, timeout,
                                );
                                if tcp_readable {
                                    keepalive_monitor.record_inbound_rx(Instant::now());
                                }
                                if woken {
                                    continue;
                                }
                                match receive.try_recv() {
                                    Ok(request) => Some(request),
                                    Err(mpsc::TryRecvError::Disconnected) => break,
                                    Err(mpsc::TryRecvError::Empty) => None,
                                }
                            }
                        }
                    } else {
                        match receive.recv_timeout(Duration::from_millis(8)) {
                            Ok(request) => Some(request),
                            Err(mpsc::RecvTimeoutError::Timeout) => None,
                            Err(_) => break,
                        }
                    };
                    match idle_req {
                        Some(request) => request,
                        None => {
                            if !shell_only
                                && is_workspace_monitoring_enabled()
                                && !active_interactive_recent(INTERACTIVE_GRACE)
                            {
                                if waiter.is_none() || wake_tcp.is_none() {
                                    match pump_active()? {
                                        ShellPump::Ended => break,
                                        state if !shell_allows_metrics(&state) => continue,
                                        _ => {}
                                    }
                                }
                                if let Some(sftp) =
                                    transport.sftp.as_ref().filter(|_| proc_poller.due())
                                {
                                    if let Some(metrics) =
                                        proc_poller.poll_if_due(sftp, self.stop, true)
                                    {
                                        if metrics_output
                                            .try_send(TerminalEvent::HostMetrics(metrics))
                                            .is_err()
                                        {
                                            proc_poller.retry_soon();
                                        }
                                    }
                                    continue;
                                }
                                if let Some(snapshot) = cross_os_poller.poll_if_due_with_forwards(
                                    &transport.session,
                                    self.stop,
                                    keepalive_monitor.is_paused(),
                                    Some(&mut forward_manager),
                                ) {
                                    let mem_pct = snapshot.memory.as_ref().and_then(|m| {
                                        (m.total_kib > 0).then(|| {
                                            ((m.used_kib as u128 * 100) / m.total_kib as u128)
                                                .min(100) as u8
                                        })
                                    });
                                    if let Ok(mut slot) = remote_monitor_slot.lock() {
                                        *slot = Some(snapshot);
                                    }
                                    if !proc_poller.supported {
                                        if let Some(memory) = mem_pct {
                                            let _ = metrics_output.try_send(
                                                TerminalEvent::HostMetrics(
                                                    crate::terminal_io::HostMetrics {
                                                        cpu_ticks: None,
                                                        load: None,
                                                        memory: Some(memory),
                                                        uptime: None,
                                                        hostname: None,
                                                    },
                                                ),
                                            );
                                        }
                                    }
                                    crate::ui_widgets::wake_ui();
                                }
                            }
                            continue;
                        }
                    }
                };
                self.send.send(Event::Started(request.id))?;
                let result = if files_available {
                    match execute(&mut transport, &identity, &request, self.send, self.stop) {
                        Ok(()) => Ok(()),
                        Err(error)
                            if transport.sftp.is_some()
                                && transient(&error)
                                && !self.stop.load(Ordering::Relaxed)
                                && !request.cancel.load(Ordering::Relaxed) =>
                        {
                            let reopened_res = {
                                let _timeout = TimeoutGuard::enter(&transport.session, 4_000);
                                transport.session.sftp()
                            };
                            if let Ok(reopened) = reopened_res {
                                transport.sftp = Some(reopened);
                                proc_poller.reset();
                                if request.operation.can_retry() {
                                    execute(&mut transport, &identity, &request, self.send, self.stop)
                                } else {
                                    Err(error)
                                }
                            } else {
                                Err(error)
                            }
                        }
                        Err(error) => Err(error),
                    }
                } else {
                    Err(anyhow::Error::new(crate::file_ops::LocalizedFileError(
                        "msg.407c000658e77010",
                    )))
                };
                let event = match result {
                    Ok(()) => Event::Finished { id: request.id },
                    Err(error) => {
                        let error = std::sync::Arc::new(error);
                        self.send.send(Event::FailureDetail {
                            id: request.id,
                            error: error.clone(),
                        })?;
                        Event::Failed {
                            id: request.id,
                            message: format!("{error:#}"),
                        }
                    }
                };
                self.send.send(event)?;
            }
            Ok(())
        })();
        forward_manager.graceful_drain(
            Some(&transport.session),
            crate::ssh_port_forward::GRACEFUL_DRAIN_TIMEOUT,
        );
        if let Ok(mut snap) = forward_snapshot.lock() {
            snap.active_rules.clear();
        }
        result
    }
}


