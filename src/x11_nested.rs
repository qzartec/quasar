use crate::x11::AccessMode;
use anyhow::{bail, ensure, Context, Result};
use rand_core::{OsRng, RngCore};
use std::{
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

pub const SERVER_NAME: &str = if cfg!(windows) { "VcXsrv" } else { "Xephyr" };

const MAX_AUTO_RESTARTS: u8 = 3;
const AUTO_RESTART_DELAYS_MS: [u64; 3] = [0, 1_000, 3_000];

#[derive(Clone)]
pub struct Query {
    pub host: String,
    pub port: u16,
}

impl Query {
    fn append_to(&self, command: &mut Command) {
        command
            .arg("-port")
            .arg(self.port.to_string())
            .arg("-query")
            .arg(&self.host)
            .arg("-once");
    }
}

#[derive(Clone)]
struct PinnedSession {
    display_number: u16,
    temporary: Arc<tempfile::TempDir>,
    authority: PathBuf,
    #[cfg(windows)]
    cookie: [u8; 16],
}

#[derive(Clone)]
struct LaunchSpec {
    offset: u16,
    dpi: Option<u16>,
    query: Option<Query>,
    access: AccessMode,
    pinned: Option<PinnedSession>,
}

#[derive(Default)]
pub struct Manager {
    pending: Option<Pending>,
    server: Option<Server>,
    launch_spec: Option<LaunchSpec>,
    restart_attempts: u8,
    restart_at: Option<Instant>,
    pub message: String,
    pub error: String,
}

struct Pending {
    result: Receiver<Result<Server>>,
    cancel: Arc<AtomicBool>,
    worker: thread::JoinHandle<()>,
}

impl Manager {
    pub fn start(&mut self, offset: u16, dpi: Option<u16>, access: AccessMode) {
        self.launch(offset, dpi, None, access);
    }

    pub fn start_xdmcp(&mut self, offset: u16, dpi: Option<u16>, query: Query) {
        if let Err(error) = crate::network_proxy::require_direct_transport(&query.host, "XDMCP") {
            self.message.clear();
            self.error = error.to_string();
            return;
        }
        self.launch(offset, dpi, Some(query), AccessMode::OnDemand);
    }

    fn launch(&mut self, offset: u16, dpi: Option<u16>, query: Option<Query>, access: AccessMode) {
        if self.busy() {
            return;
        }
        let spec = LaunchSpec {
            offset,
            dpi,
            query,
            access,
            pinned: None,
        };
        self.launch_spec = Some(spec.clone());
        self.restart_attempts = 0;
        self.restart_at = None;
        self.spawn_from_spec(spec);
    }

    fn spawn_from_spec(&mut self, spec: LaunchSpec) {
        self.error.clear();
        self.message.clear();
        let (send, receive) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::clone(&cancel);
        match thread::Builder::new()
            .name("codebase-x11-server".into())
            .spawn(move || {
                let _ = send.send(Server::start_with_pinned(
                    spec.offset,
                    spec.dpi,
                    spec.query.as_ref(),
                    spec.access,
                    spec.pinned,
                    &cancelled,
                ));
            }) {
            Ok(worker) => {
                self.pending = Some(Pending {
                    result: receive,
                    cancel,
                    worker,
                });
                self.message = crate::tr_format!("msg.5c9fd6697ddd8cf7", SERVER_NAME = SERVER_NAME);
            }
            Err(error) => self.error = error.to_string(),
        }
    }

    pub fn busy(&self) -> bool {
        self.pending.is_some() || self.server.is_some() || self.restart_at.is_some()
    }
    pub fn starting(&self) -> bool {
        self.pending.is_some() || self.restart_at.is_some()
    }

    pub fn stop(&mut self) {
        self.restart_at = None;
        self.restart_attempts = 0;
        self.launch_spec = None;
        if let Some(pending) = &self.pending {
            pending.cancel.store(true, Ordering::Relaxed);
            self.message = crate::i18n::text("msg.840c8388d7a206de").into();
        } else if let Some(server) = &mut self.server {
            server.request_stop();
            self.message = crate::tr_format!("msg.0821c7e27dcfcdf6", SERVER_NAME = SERVER_NAME);
        }
    }

    pub fn can_stop(&self) -> bool {
        self.restart_at.is_some()
            || self
                .pending
                .as_ref()
                .is_some_and(|pending| !pending.cancel.load(Ordering::Relaxed))
            || self
                .server
                .as_ref()
                .is_some_and(|server| server.stopping.is_none())
    }

    pub fn endpoint(&self) -> Result<Option<(&str, &Path)>> {
        if let Some(server) = &self.server {
            ensure!(
                server.stopping.is_none(),
                crate::i18n::text("msg.733d4ce350c1f537")
            );
            return Ok(Some((&server.display, &server.authority)));
        }
        ensure!(
            self.pending.is_none(),
            crate::i18n::text("msg.1173be34503d4eb6")
        );
        Ok(None)
    }

    pub fn poll(&mut self) {
        if let Some(at) = self.restart_at {
            if Instant::now() >= at {
                self.restart_at = None;
                if let Some(spec) = self.launch_spec.clone() {
                    self.spawn_from_spec(spec);
                }
            }
        }
        if let Some(pending) = &self.pending {
            let result = match pending.result.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err(anyhow::anyhow!(crate::tr_format!(
                    "msg.9243c95877e6dfb2",
                    SERVER_NAME = SERVER_NAME
                )))),
            };
            if let Some(result) = result {
                let Some(pending) = self.pending.take() else {
                    return;
                };
                let _ = pending.worker.join();
                match (pending.cancel.load(Ordering::Relaxed), result) {
                    (true, _) => self.message = crate::i18n::text("msg.06c4f13c434d92dd").into(),
                    (false, Ok(server)) => {
                        if let Some(spec) = &mut self.launch_spec {
                            if let Some(pinned) = &server.pinned {
                                spec.pinned = Some(pinned.clone());
                            }
                        }
                        self.message = crate::tr_format!(
                            "msg.f14c574b425b0f61",
                            server.display,
                            SERVER_NAME = SERVER_NAME
                        );
                        self.server = Some(server);
                    }
                    (false, Err(error)) => {
                        self.message.clear();
                        self.error = format!("{error:#}");
                        self.schedule_auto_restart();
                    }
                }
            }
        }
        let mut exited_unexpectedly = false;
        let mut clear_server = false;
        if let Some(server) = &mut self.server {
            if let Some(child) = &mut server.child {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        if server.stopping.is_none() && !status.success() {
                            self.error = crate::tr_format!(
                                "msg.e77063ed33582370",
                                SERVER_NAME = SERVER_NAME,
                                status = status
                            );
                            exited_unexpectedly = true;
                        }
                        self.message =
                            crate::tr_format!("msg.16421b5fd177a0e6", SERVER_NAME = SERVER_NAME);
                        clear_server = true;
                    }
                    Ok(None) => {
                        if server
                            .stopping
                            .is_some_and(|at| at.elapsed() > Duration::from_secs(2))
                        {
                            let _ = child.kill();
                        }
                    }
                    Err(error) => {
                        self.error = crate::tr_format!(
                            "msg.6dfdb04faa74a957",
                            SERVER_NAME = SERVER_NAME,
                            error = error
                        );
                        clear_server = true;
                    }
                }
            }
        }
        if clear_server {
            self.server = None;
            if exited_unexpectedly {
                self.schedule_auto_restart();
            }
        }
    }

    fn schedule_auto_restart(&mut self) {
        if self.launch_spec.is_none() {
            return;
        }
        if self.restart_attempts >= MAX_AUTO_RESTARTS {
            self.launch_spec = None;
            self.restart_at = None;
            return;
        }
        let delay_ms = AUTO_RESTART_DELAYS_MS
            [usize::from(self.restart_attempts).min(AUTO_RESTART_DELAYS_MS.len() - 1)];
        self.restart_attempts = self.restart_attempts.saturating_add(1);
        self.restart_at = Some(Instant::now() + Duration::from_millis(delay_ms));
    }
}

impl Drop for Manager {
    fn drop(&mut self) {
        self.restart_at = None;
        self.launch_spec = None;
        if let Some(pending) = self.pending.take() {
            pending.cancel.store(true, Ordering::Relaxed);
            let _ = thread::Builder::new()
                .name("codebase-x11-cleanup".into())
                .spawn(move || {
                    let _ = pending.worker.join();
                });
        }
    }
}

struct Server {
    child: Option<Child>,
    _tree: Option<crate::process_tree::ProcessTree>,
    #[cfg(target_os = "linux")]
    _supervisor: Option<mpsc::Sender<()>>,
    display: String,
    authority: PathBuf,
    stopping: Option<Instant>,
    pinned: Option<PinnedSession>,
}

impl Server {
    

    #[cfg(target_os = "linux")]
    fn start_with_pinned(
        offset: u16,
        dpi: Option<u16>,
        query: Option<&Query>,
        access: AccessMode,
        pinned: Option<PinnedSession>,
        cancelled: &AtomicBool,
    ) -> Result<Self> {
        check_start(cancelled)?;
        ensure!(
            std::env::var_os("DISPLAY").is_some_and(|value| !value.is_empty()),
            crate::i18n::text("msg.949000afd4e809c5")
        );
        let (number, temporary, authority) = if let Some(pinned) = pinned {
            (pinned.display_number, pinned.temporary, pinned.authority)
        } else {
            let number = (offset..=offset.saturating_add(127))
                .find(|number| {
                    !Path::new(&format!("/tmp/.X{number}-lock")).exists()
                        && !Path::new(&format!("/tmp/.X11-unix/X{number}")).exists()
                        && ((query.is_none() && access != AccessMode::Full)
                            || tcp_display_available(*number))
                })
                .context(crate::i18n::text("msg.053a85d9f1256513"))?;
            let temporary = Arc::new(tempfile::Builder::new().prefix("codebase-x11-").tempdir()?);
            let authority = temporary.path().join("Xauthority");
            let display_str = format!(":{number}");
            prepare_authority(&authority, &display_str, cancelled)?;
            (number, temporary, authority)
        };
        let display = format!(":{number}");
        let log = temporary.path().join("xephyr.log");
        let pinned_session = PinnedSession {
            display_number: number,
            temporary: Arc::clone(&temporary),
            authority: authority.clone(),
        };
        let mut command = Command::new("Xephyr");
        command
            .arg(&display)
            .args(["-screen", "1280x800", "-resizeable"]);
        set_dpi(&mut command, dpi);
        match (query.is_some(), access) {
            (true, _) => {
                command.args(["-listen", "tcp", "-auth"]).arg(&authority);
            }
            (false, AccessMode::Full) => {
                command.args(["-listen", "tcp", "-ac"]);
            }
            (false, AccessMode::OnDemand) => {
                command.args(["-nolisten", "tcp", "-auth"]).arg(&authority);
            }
            (false, AccessMode::Disabled) => {
                command.args(["-nolisten", "tcp", "-auth"]).arg(&authority);
            }
        }
        if let Some(query) = query {
            query.append_to(&mut command);
        }
        check_start(cancelled)?;
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(File::create(&log)?);
        let (child_tx, child_rx) = mpsc::channel();
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        thread::Builder::new()
            .name("codebase-x11-supervisor".into())
            .spawn(move || {
                {
                    use std::os::unix::process::CommandExt;
                    let parent_pid = unsafe { libc::getpid() };
                    unsafe {
                        command.pre_exec(move || {
                            let _ = libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                            if libc::getppid() != parent_pid {
                                libc::_exit(1);
                            }
                            Ok(())
                        });
                    }
                }
                let spawned = command
                    .spawn()
                    .context(crate::i18n::text("msg.e9e9598af2d4ff6d"));
                let ok = spawned.is_ok();
                let _ = child_tx.send(spawned);
                if ok {
                    let _ = stop_rx.recv();
                }
            })?;
        let child = child_rx
            .recv()
            .context(crate::i18n::text("msg.e9e9598af2d4ff6d"))??;
        let mut server = Self {
            child: Some(child),
            _tree: None,
            _supervisor: Some(stop_tx),
            display,
            authority,
            stopping: None,
            pinned: Some(pinned_session),
        };
        let deadline = Instant::now() + Duration::from_secs(6);
        while Instant::now() < deadline {
            check_start(cancelled)?;
            if let Some(child) = &mut server.child {
                if let Some(status) = child.try_wait()? {
                    let mut details = Vec::new();
                    let _ = File::open(&log).and_then(|file| file.take(4096).read_to_end(&mut details));
                    bail!(crate::tr_format!(
                        "msg.add61597935eb2dc",
                        String::from_utf8_lossy(&details).trim(),
                        status = status
                    ));
                }
                let pid = std::fs::read_to_string(format!("/tmp/.X{number}-lock"))
                    .ok()
                    .and_then(|value| value.trim().parse::<u32>().ok());
                if pid == Some(child.id())
                    && Path::new(&format!("/tmp/.X11-unix/X{number}")).exists()
                {
                    return Ok(server);
                }
            }
            thread::sleep(Duration::from_millis(40));
        }
        bail!(crate::i18n::text("msg.24070d9f1e853c71"));
    }

    #[cfg(windows)]
    fn start_with_pinned(
        offset: u16,
        dpi: Option<u16>,
        query: Option<&Query>,
        access: AccessMode,
        pinned: Option<PinnedSession>,
        cancelled: &AtomicBool,
    ) -> Result<Self> {
        check_start(cancelled)?;
        let (number, temporary, authority, cookie) = if let Some(pinned) = pinned {
            (
                pinned.display_number,
                pinned.temporary,
                pinned.authority,
                pinned.cookie,
            )
        } else {
            let number = (offset..=offset.saturating_add(127).min(u16::MAX - 6000))
                .find(|number| tcp_display_available(*number))
                .context(crate::i18n::text("msg.053a85d9f1256513"))?;
            let temporary = Arc::new(tempfile::Builder::new().prefix("codebase-x11-").tempdir()?);
            let authority = temporary.path().join("Xauthority");
            let mut cookie = [0; 16];
            OsRng
                .try_fill_bytes(&mut cookie)
                .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.9be11cf5cef58e9c")))?;
            write_windows_authority(&authority, number, &cookie)?;
            (number, temporary, authority, cookie)
        };
        let log = temporary.path().join("vcxsrv.log");
        let pinned_session = PinnedSession {
            display_number: number,
            temporary: Arc::clone(&temporary),
            authority: authority.clone(),
            cookie,
        };
        let program = find_vcxsrv_in(
            ["ProgramFiles", "ProgramFiles(x86)"]
                .into_iter()
                .filter_map(std::env::var_os)
                .map(PathBuf::from),
        )
        .context(crate::i18n::text("msg.35056042c3448c11"))?;
        let mut command = Command::new(program);
        command
            .arg(format!(":{number}"))
            .args(["-listen", "tcp", "-auth"])
            .arg(&authority);
        match access {
            AccessMode::OnDemand => {
                if query.is_none() {
                    command.arg("-localhost");
                }
            }
            AccessMode::Full => {
                command.arg("-ac");
            }
            AccessMode::Disabled => {
                command.arg("-localhost");
            }
        }
        set_dpi(&mut command, dpi);
        if let Some(query) = query {
            query.append_to(&mut command);
        } else {
            command.args(["-multiwindow", "-noreset"]);
        }
        check_start(cancelled)?;
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(File::create(&log)?)
            .spawn()
            .context(crate::i18n::text("msg.35056042c3448c11"))?;
        let tree = match crate::process_tree::ProcessTree::attach_pid(child.id()) {
            Ok(tree) => tree,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        };
        let display = format!("127.0.0.1:{number}.0");
        let mut server = Self {
            child: Some(child),
            _tree: Some(tree),
            display,
            authority,
            stopping: None,
            pinned: Some(pinned_session),
        };
        let deadline = Instant::now() + Duration::from_secs(6);
        while Instant::now() < deadline {
            check_start(cancelled)?;
            if let Some(child) = &mut server.child {
                if let Some(status) = child.try_wait()? {
                    let mut details = Vec::new();
                    let _ =
                        File::open(&log).and_then(|file| file.take(4096).read_to_end(&mut details));
                    bail!(crate::tr_format!(
                        "msg.64d62568ef204fef",
                        String::from_utf8_lossy(&details).trim(),
                        status = status
                    ));
                }
            }
            let ready = if query.is_some() {
                !tcp_display_available(number)
            } else {
                windows_display_ready(6000 + number, &cookie)
            };
            if ready {
                return Ok(server);
            }
            thread::sleep(Duration::from_millis(40));
        }
        bail!(crate::i18n::text("msg.98548a644a1803e6"));
    }

    fn request_stop(&mut self) {
        if self.stopping.is_none() {
            if let Some(child) = &mut self.child {
                if matches!(child.try_wait(), Ok(None)) {
                    #[cfg(target_os = "linux")]
                    {
                        // SAFETY: `child` was spawned with `process_group(0)` so `-(child.id() as pid_t)` targets its own process group.
                        unsafe {
                            libc::kill(-(child.id() as libc::pid_t), libc::SIGTERM);
                        }
                    }
                    #[cfg(windows)]
                    let _ = child.kill();
                    self.stopping = Some(Instant::now());
                }
            }
        }
    }
}

#[cfg(windows)]
fn find_vcxsrv_in(roots: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    roots
        .into_iter()
        .map(|folder| folder.join("VcXsrv").join("vcxsrv.exe"))
        .find(|path| path.is_file())
}

#[cfg(windows)]
pub fn find_xauth() -> Option<PathBuf> {
    if let Some(vcxsrv) = find_vcxsrv_in(
        ["ProgramFiles", "ProgramFiles(x86)"]
            .into_iter()
            .filter_map(std::env::var_os)
            .map(PathBuf::from),
    ) {
        if let Some(candidate) = vcxsrv.parent().map(|dir| dir.join("xauth.exe")) {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("xauth.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn tcp_display_available(number: u16) -> bool {
    use std::net::{Ipv4Addr, Ipv6Addr, TcpListener};
    let Some(port) = 6000_u16.checked_add(number) else {
        return false;
    };
    if TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).is_err() {
        return false;
    }
    match TcpListener::bind((Ipv6Addr::UNSPECIFIED, port)) {
        Ok(_) => true,
        Err(err) if err.kind() == std::io::ErrorKind::AddrInUse => false,
        Err(_) => true,
    }
}

fn set_dpi(command: &mut Command, dpi: Option<u16>) {
    if let Some(dpi) = dpi {
        command.arg("-dpi").arg(dpi.to_string());
    }
}

fn check_start(cancelled: &AtomicBool) -> Result<()> {
    ensure!(
        !cancelled.load(Ordering::Relaxed),
        crate::i18n::text("msg.4ac43d176a6cbe0f")
    );
    Ok(())
}

impl Drop for Server {
    fn drop(&mut self) {
        self.request_stop();
        let Some(mut child) = self.child.take() else {
            return;
        };
        let tree = self._tree.take();
        let pinned = self.pinned.take();
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        let _ = thread::Builder::new()
            .name("codebase-x11-stop".into())
            .spawn(move || {
                let deadline = Instant::now() + Duration::from_millis(300);
                while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(15));
                }
                if matches!(child.try_wait(), Ok(None)) {
                    #[cfg(target_os = "linux")]
                    {
                        // SAFETY: `child` is process group leader (`process_group(0)`).
                        unsafe {
                            libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
                        }
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                }
                drop(tree);
                drop(pinned);
            });
    }
}

#[cfg(target_os = "linux")]
fn prepare_authority(path: &Path, display: &str, cancelled: &AtomicBool) -> Result<()> {
    let mut cookie = [0; 16];
    OsRng
        .try_fill_bytes(&mut cookie)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.9be11cf5cef58e9c")))?;
    let cookie = format!("{:032x}", u128::from_be_bytes(cookie));
    let mut xauth = Command::new("xauth")
        .arg("-q")
        .arg("-f")
        .arg(path)
        .args(["source", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context(crate::i18n::text("msg.b23e92f9c5df730a"))?;
    let mut input = xauth
        .stdin
        .take()
        .context(crate::i18n::text("msg.165027f56ce81e97"))?;
    let written = writeln!(input, "add {display} MIT-MAGIC-COOKIE-1 {cookie}");
    drop(input);
    let deadline = Instant::now() + Duration::from_secs(3);
    let status = (|| -> Result<std::process::ExitStatus> {
        written?;
        loop {
            check_start(cancelled)?;
            if let Some(status) = xauth.try_wait()? {
                return Ok(status);
            }
            ensure!(
                Instant::now() < deadline,
                crate::i18n::text("msg.6d82d9757913c619")
            );
            thread::sleep(Duration::from_millis(20));
        }
    })();
    if status.is_err() {
        let _ = xauth.kill();
        let _ = xauth.wait();
    }
    let mut stderr_bytes = Vec::new();
    if let Some(stderr) = xauth.stderr.take() {
        let _ = stderr.take(4096).read_to_end(&mut stderr_bytes);
    }
    let status = status?;
    if !status.success() || !path.is_file() {
        let detail = String::from_utf8_lossy(&stderr_bytes);
        let detail = detail.trim();
        if detail.is_empty() {
            bail!(crate::i18n::text("msg.696d57b002135a75"));
        }
        bail!("{}: {detail}", crate::i18n::text("msg.696d57b002135a75"));
    }
    Ok(())
}

#[cfg(windows)]
const COOKIE_NAME: &[u8] = b"MIT-MAGIC-COOKIE-1";

#[cfg(windows)]
fn write_windows_authority(path: &Path, number: u16, cookie: &[u8; 16]) -> Result<()> {
    let mut file = File::create(path)?;
    file.write_all(&u16::MAX.to_be_bytes())?;
    let display = number.to_string();
    for field in [&[][..], display.as_bytes(), COOKIE_NAME, &cookie[..]] {
        file.write_all(&(field.len() as u16).to_be_bytes())?;
        file.write_all(field)?;
    }
    drop(file);
    crate::network_proxy::restrict_file_to_current_user(path)?;
    Ok(())
}

#[cfg(windows)]
fn windows_display_ready(port: u16, cookie: &[u8; 16]) -> bool {
    use std::net::{Ipv4Addr, SocketAddr, TcpStream};

    let timeout = Duration::from_millis(180);
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let Ok(mut stream) = TcpStream::connect_timeout(&address, timeout) else {
        return false;
    };
    if stream.set_read_timeout(Some(timeout)).is_err()
        || stream.set_write_timeout(Some(timeout)).is_err()
    {
        return false;
    }
    let mut setup = vec![
        b'l',
        0,
        11,
        0,
        0,
        0,
        COOKIE_NAME.len() as u8,
        0,
        16,
        0,
        0,
        0,
    ];
    setup.extend_from_slice(COOKIE_NAME);
    setup.resize(setup.len().next_multiple_of(4), 0);
    setup.extend_from_slice(cookie);
    let mut response = [0; 8];
    stream.write_all(&setup).is_ok() && stream.read_exact(&mut response).is_ok() && response[0] == 1
}


