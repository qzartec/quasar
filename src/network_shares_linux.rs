use super::*;
use std::{
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const MAX_PIPE_CAPTURE: usize = 64 * 1024;
const GIO_INFO_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, PartialEq, Eq)]
enum MountKind {
    Gio { uri: String },
    System { mountpoint: PathBuf },
}

#[derive(Clone)]
struct LeaseRecord {
    id: u64,
    kind: MountKind,
}

fn active_leases() -> &'static std::sync::Mutex<Vec<LeaseRecord>> {
    static REGISTRY: std::sync::OnceLock<std::sync::Mutex<Vec<LeaseRecord>>> =
        std::sync::OnceLock::new();
    REGISTRY.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

fn next_lease_id() -> u64 {
    static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

fn read_bounded(mut reader: impl Read, limit: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if out.len() < limit {
                    let take = n.min(limit - out.len());
                    out.extend_from_slice(&chunk[..take]);
                }
            }
            Err(_) => break,
        }
    }
    out
}

fn kill_and_bounded_reap(child: &mut std::process::Child) {
    match child.kill() {
        Ok(()) => {
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                if child.try_wait().ok().flatten().is_some() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
        }
        Err(_) => {}
    }
}

fn run_with_timeout_key(
    mut command: Command,
    budget: Duration,
    cancel: &AtomicBool,
    timeout_key: &'static str,
) -> Result<std::process::Output> {
    let mut child = command.spawn()?;
    let stdout_thread = child
        .stdout
        .take()
        .map(|pipe| std::thread::spawn(move || read_bounded(pipe, MAX_PIPE_CAPTURE)));
    let stderr_thread = child
        .stderr
        .take()
        .map(|pipe| std::thread::spawn(move || read_bounded(pipe, MAX_PIPE_CAPTURE)));

    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            let stdout = stdout_thread
                .and_then(|h| h.join().ok())
                .unwrap_or_default();
            let stderr = stderr_thread
                .and_then(|h| h.join().ok())
                .unwrap_or_default();
            return Ok(std::process::Output {
                status,
                stdout,
                stderr,
            });
        }
        if cancel.load(Ordering::Acquire) {
            kill_and_bounded_reap(&mut child);
            bail!(ShareText("msg.efdfb28539c04e04"));
        }
        if started.elapsed() >= budget {
            kill_and_bounded_reap(&mut child);
            bail!(ShareText(timeout_key));
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn run_with_timeout(
    command: Command,
    budget: Duration,
    cancel: &AtomicBool,
) -> Result<std::process::Output> {
    run_with_timeout_key(command, budget, cancel, "msg.ddc88f42005876ae")
}

fn is_mounted(mountpoint: &Path) -> bool {
    let Ok(mountinfo) = std::fs::read_to_string("/proc/self/mountinfo") else {
        return false;
    };
    let target = mountpoint.to_string_lossy();
    mountinfo.lines().any(|line| {
        line.split_whitespace()
            .nth(4)
            .is_some_and(|mp| mp == target)
    })
}

fn unmount_gio(uri: &str, budget: Duration) {
    let never_cancel = AtomicBool::new(false);
    let mut cmd = Command::new("gio");
    cmd.args(["mount", "-u", uri])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let _ = run_with_timeout_key(cmd, budget, &never_cancel, "msg.2666fcef2984ebf0");
}

fn cleanup_mountpoint_after_failure(mountpoint: PathBuf) {
    if is_mounted(&mountpoint) {
        let _ = std::thread::Builder::new()
            .name("network-share-cleanup".into())
            .spawn(move || {
                release_lease_record(
                    LeaseRecord {
                        id: 0,
                        kind: MountKind::System { mountpoint },
                    },
                    Duration::from_secs(10),
                    false,
                );
            });
    } else {
        let _ = std::fs::remove_dir(&mountpoint);
    }
}

fn release_lease_record(record: LeaseRecord, budget: Duration, allow_interactive_pkexec: bool) {
    let never_cancel = AtomicBool::new(false);
    match record.kind {
        MountKind::Gio { uri } => {
            unmount_gio(&uri, budget);
        }
        MountKind::System { mountpoint } => {
            if let Some((_, umount)) = nfs_tools() {
                if allow_interactive_pkexec && std::path::Path::new("/usr/bin/pkexec").is_file() {
                    let mut cmd = Command::new("/usr/bin/pkexec");
                    cmd.arg(&umount)
                        .arg(&mountpoint)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null());
                    let _ = run_with_timeout(cmd, budget, &never_cancel);
                } else {
                    let mut cmd = Command::new(&umount);
                    cmd.args(["-l"])
                        .arg(&mountpoint)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null());
                    let _ = run_with_timeout(cmd, budget, &never_cancel);
                }
            }
            if !is_mounted(&mountpoint) {
                let _ = std::fs::remove_dir(&mountpoint);
            }
        }
    }
}

pub(super) fn release_all_leases_with_timeout(timeout: Duration) {
    let records = {
        let mut guard = active_leases().lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *guard)
    };
    if records.is_empty() {
        return;
    }
    let deadline = Instant::now() + timeout;
    let (done_tx, done_rx) = mpsc::channel();
    let mut spawned = 0usize;
    for record in records {
        let tx = done_tx.clone();
        let budget = deadline.saturating_duration_since(Instant::now());
        if std::thread::Builder::new()
            .name("network-share-shutdown-release".into())
            .spawn(move || {
                release_lease_record(record, budget.max(Duration::from_millis(250)), false);
                let _ = tx.send(());
            })
            .is_ok()
        {
            spawned += 1;
        }
    }
    drop(done_tx);
    for _ in 0..spawned {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        if done_rx.recv_timeout(remaining).is_err() {
            break;
        }
    }
}

#[derive(Clone)]
pub(super) struct ReuseCandidate {
    pub(super) path: PathBuf,
    kind: Option<MountKind>,
}

pub(super) struct Lease {
    id: u64,
    kind: Option<MountKind>,
    owned: bool,
    interactive_release: bool,
}

impl Lease {
    fn register(kind: MountKind) -> Self {
        let id = next_lease_id();
        let mut guard = active_leases().lock().unwrap_or_else(|e| e.into_inner());
        guard.push(LeaseRecord {
            id,
            kind: kind.clone(),
        });
        Self {
            id,
            kind: Some(kind),
            owned: true,
            interactive_release: false,
        }
    }

    fn unowned_for(kind: MountKind) -> Self {
        Self {
            id: 0,
            kind: Some(kind),
            owned: false,
            interactive_release: false,
        }
    }

    

    pub(super) fn reuse_candidate(&self, path: &Path) -> ReuseCandidate {
        ReuseCandidate {
            path: path.to_path_buf(),
            kind: self.kind.clone(),
        }
    }

    pub(super) fn same_resource(&self, other: &Self) -> bool {
        self.kind.is_some() && self.kind == other.kind
    }

    pub(super) fn disarm(&mut self) {
        self.owned = false;
        let id = std::mem::take(&mut self.id);
        if id != 0 {
            let mut guard = active_leases().lock().unwrap_or_else(|e| e.into_inner());
            if let Some(pos) = guard.iter().position(|r| r.id == id) {
                guard.remove(pos);
            }
        }
    }

    pub(super) fn adopt_from(&mut self, old: &mut Self) {
        if !self.same_resource(old) {
            return;
        }
        if !self.owned && old.owned {
            self.owned = true;
            self.id = std::mem::take(&mut old.id);
            old.owned = false;
        } else if self.owned && old.owned {
            old.disarm();
        }
    }

    pub(super) fn set_interactive_release(&mut self, interactive: bool) {
        self.interactive_release = interactive;
    }

    

    
}

pub(super) fn cancel_stale_connection(_candidate: &ReuseCandidate) {}

pub(super) fn is_connection_alive(candidate: &ReuseCandidate, cancel: &AtomicBool) -> bool {
    if cancel.load(Ordering::Acquire) {
        return false;
    }
    match &candidate.kind {
        Some(MountKind::System { mountpoint }) => {
            is_mounted(mountpoint) && candidate.path.is_dir()
        }
        Some(MountKind::Gio { uri }) => {
            resolve_gvfs_path(uri, cancel).is_some() && candidate.path.is_dir()
        }
        None => candidate.path.is_dir(),
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if !self.owned {
            return;
        }
        let record = {
            let mut guard = active_leases().lock().unwrap_or_else(|e| e.into_inner());
            guard
                .iter()
                .position(|r| r.id == self.id)
                .map(|idx| guard.remove(idx))
        };
        let interactive = self.interactive_release;
        if let Some(record) = record {
            let _ = std::thread::Builder::new()
                .name("network-share-release".into())
                .spawn(move || {
                    release_lease_record(record, Duration::from_secs(5), interactive);
                });
        }
    }
}

fn format_host(host: &str) -> String {
    let trimmed = host.trim();
    if trimmed.parse::<std::net::Ipv6Addr>().is_ok() {
        format!("[{trimmed}]")
    } else {
        trimmed.to_owned()
    }
}

fn is_tmpfs(path: &Path) -> bool {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: zeroed libc::statfs is valid before passing to statfs(2).
    let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: c_path is NUL-terminated and stat is a valid mutable pointer.
    if unsafe { libc::statfs(c_path.as_ptr(), &mut stat) } != 0 {
        return false;
    }
    (stat.f_type as i64) == (libc::TMPFS_MAGIC as i64)
}

fn select_cred_base_dir() -> PathBuf {
    let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_dir());
    let shm_dir = PathBuf::from("/dev/shm");
    let temp_dir = std::env::temp_dir();
    if let Some(ref dir) = runtime_dir {
        if is_tmpfs(dir) {
            return dir.clone();
        }
    }
    if shm_dir.is_dir() && is_tmpfs(&shm_dir) {
        return shm_dir;
    }
    if temp_dir.is_dir() && is_tmpfs(&temp_dir) {
        return temp_dir;
    }
    runtime_dir.unwrap_or(temp_dir)
}

fn secure_wipe_and_remove(path: &Path) {
    if let Ok(mut file) = std::fs::OpenOptions::new().write(true).open(path) {
        if let Ok(meta) = file.metadata() {
            let len = meta.len() as usize;
            if len > 0 {
                let zeros = vec![0u8; len.min(64 * 1024)];
                let mut remaining = len;
                while remaining > 0 {
                    let chunk = remaining.min(zeros.len());
                    if file.write_all(&zeros[..chunk]).is_err() {
                        break;
                    }
                    remaining -= chunk;
                }
                let _ = file.sync_data();
            }
        }
    }
    let _ = std::fs::remove_file(path);
}

struct CredFileGuard(Option<PathBuf>);

impl Drop for CredFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            secure_wipe_and_remove(&path);
        }
    }
}

fn create_mountpoint(prefix: &str) -> Result<PathBuf> {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(std::env::temp_dir)
        .join("quasar-shares");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&base)?;
    let unique = format!(
        "{prefix}-{}-{}",
        std::process::id(),
        next_lease_id()
    );
    let path = base.join(unique);
    std::fs::DirBuilder::new().mode(0o700).create(&path)?;
    Ok(path)
}

fn parse_gvfs_local_path(stdout: &[u8]) -> Option<PathBuf> {
    let text = String::from_utf8_lossy(stdout);
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("local path:") {
            let candidate = PathBuf::from(rest.trim());
            if !candidate.as_os_str().is_empty() {
                return Some(candidate);
            }
        }
    }
    None
}

fn resolve_gvfs_path_with_command(
    mut cmd: Command,
    budget: Duration,
    cancel: &AtomicBool,
) -> Option<PathBuf> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let output = run_with_timeout_key(cmd, budget, cancel, "msg.2666fcef2984ebf0").ok()?;
    if !output.status.success() {
        return None;
    }
    let candidate = parse_gvfs_local_path(&output.stdout)?;
    candidate.is_dir().then_some(candidate)
}

fn resolve_gvfs_path(uri: &str, cancel: &AtomicBool) -> Option<PathBuf> {
    let mut cmd = Command::new("gio");
    cmd.env("LC_ALL", "C")
        .args(["info", "--attributes=standard::file", uri]);
    resolve_gvfs_path_with_command(cmd, GIO_INFO_TIMEOUT, cancel)
}

fn percent_encode_uri_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn build_smb_mount_target(profile: &Profile) -> (String, Option<PathBuf>) {
    let host = format_host(profile.canonical_host().unwrap_or(profile.host.trim()));
    let (root_share, subdir) = split_smb_share(&profile.share);
    let encoded_share = percent_encode_uri_component(&root_share);
    let user = profile.user.trim();
    let domain = profile.domain.trim();
    let uri = if !user.is_empty() && !profile.anonymous {
        if let Some((dom, usr)) = user.split_once('\\') {
            format!(
                "smb://{};{}@{host}/{encoded_share}",
                percent_encode_uri_component(dom),
                percent_encode_uri_component(usr),
            )
        } else if !domain.is_empty() && !user.contains('@') {
            format!(
                "smb://{};{}@{host}/{encoded_share}",
                percent_encode_uri_component(domain),
                percent_encode_uri_component(user),
            )
        } else {
            format!(
                "smb://{}@{host}/{encoded_share}",
                percent_encode_uri_component(user),
            )
        }
    } else {
        format!("smb://{host}/{encoded_share}")
    };
    (uri, subdir)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GioPromptAction {
    User,
    Domain,
    Password,
    StopStdin,
}

struct GioPromptParser {
    anonymous: bool,
    password_attempts: u8,
}

impl GioPromptParser {
    fn new(anonymous: bool) -> Self {
        Self {
            anonymous,
            password_attempts: 0,
        }
    }

    fn evaluate(&mut self, pending: &str) -> Option<GioPromptAction> {
        if self.anonymous {
            return None;
        }
        let line = pending
            .rsplit(['\n', '\r'])
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if !line.ends_with(':') {
            return None;
        }
        if line.starts_with("password") {
            if self.password_attempts >= 1 {
                Some(GioPromptAction::StopStdin)
            } else {
                self.password_attempts += 1;
                Some(GioPromptAction::Password)
            }
        } else if line.starts_with("user:")
            || line.starts_with("user ")
            || line.starts_with("user[")
            || line.starts_with("username")
        {
            Some(GioPromptAction::User)
        } else if line.starts_with("domain:")
            || line.starts_with("domain ")
            || line.starts_with("domain[")
            || line.starts_with("workgroup")
        {
            Some(GioPromptAction::Domain)
        } else {
            None
        }
    }
}

fn should_fallback_from_gio(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    if lower.is_empty() {
        return true;
    }
    if lower.contains("permission denied")
        || lower.contains("access denied")
        || lower.contains("logon failure")
        || lower.contains("no such file or directory")
        || lower.contains("invalid argument")
    {
        return false;
    }
    lower.contains("volume doesn't implement mount")
        || lower.contains("volume doesn\u{2019}t implement mount")
        || lower.contains("operation not supported")
        || lower.contains("location is not supported")
        || lower.contains("no such interface")
        || lower.contains("cannot autolaunch d-bus")
        || lower.contains("d-bus")
        || lower.contains("dbus")
        || lower.contains("gvfs")
}

fn try_gio_smb(
    profile: &Profile,
    password: &Zeroizing<String>,
    cancel: &AtomicBool,
) -> Result<Option<(PathBuf, Lease)>> {
    let mut version_cmd = Command::new("gio");
    version_cmd
        .arg("version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let gio_exists = run_with_timeout_key(
        version_cmd,
        GIO_INFO_TIMEOUT,
        cancel,
        "msg.2666fcef2984ebf0",
    )
    .is_ok_and(|out| out.status.success());
    if !gio_exists {
        return Ok(None);
    }
    let (uri, subdir) = build_smb_mount_target(profile);

    if let Some(existing_root) = resolve_gvfs_path(&uri, cancel) {
        let final_path = match &subdir {
            Some(sub) => existing_root.join(sub),
            None => existing_root,
        };
        if final_path.is_dir() {
            return Ok(Some((
                final_path,
                Lease::unowned_for(MountKind::Gio { uri }),
            )));
        }
        bail!(ShareText("msg.eb529f230243f7d1"));
    }

    let anonymous = profile.anonymous || (profile.user.trim().is_empty() && password.is_empty());
    let mut cmd = Command::new("gio");
    cmd.env("LC_ALL", "C").args(["mount"]);
    if anonymous {
        cmd.arg("--anonymous");
    }
    cmd.arg(&uri)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn()?;
    let stderr_thread = child
        .stderr
        .take()
        .map(|pipe| std::thread::spawn(move || read_bounded(pipe, MAX_PIPE_CAPTURE)));
    let stdout_pipe = child.stdout.take();
    let stdin_pipe = child.stdin.take();
    let prompt_user = profile.user.trim().to_owned();
    let prompt_domain = profile.domain.trim().to_owned();
    let prompt_password = password.clone();
    let prompt_thread = stdout_pipe.map(|mut stdout| {
        std::thread::spawn(move || {
            let mut stdin = stdin_pipe;
            let mut parser = GioPromptParser::new(anonymous);
            let mut pending = String::new();
            let mut buf = [0u8; 512];
            while let Ok(n) = stdout.read(&mut buf) {
                if n == 0 {
                    break;
                }
                pending.push_str(&String::from_utf8_lossy(&buf[..n]));
                if let Some(action) = parser.evaluate(&pending) {
                    match action {
                        GioPromptAction::User => {
                            if let Some(ref mut writer) = stdin {
                                let _ = writeln!(writer, "{prompt_user}");
                                let _ = writer.flush();
                            }
                            pending.clear();
                        }
                        GioPromptAction::Domain => {
                            if let Some(ref mut writer) = stdin {
                                let _ = writeln!(writer, "{prompt_domain}");
                                let _ = writer.flush();
                            }
                            pending.clear();
                        }
                        GioPromptAction::Password => {
                            if let Some(ref mut writer) = stdin {
                                let _ = writeln!(writer, "{}", prompt_password.as_str());
                                let _ = writer.flush();
                            }
                            pending.clear();
                        }
                        GioPromptAction::StopStdin => {
                            stdin = None;
                            pending.clear();
                            break;
                        }
                    }
                }
                if pending.len() > 4096 {
                    let tail = pending
                        .rsplit(['\n', '\r'])
                        .next()
                        .unwrap_or("")
                        .to_owned();
                    pending = tail;
                }
            }
            drop(stdin);
        })
    });

    let started = Instant::now();
    loop {
        if cancel.load(Ordering::Acquire) {
            kill_and_bounded_reap(&mut child);
            bail!(ShareText("msg.efdfb28539c04e04"));
        }
        if let Some(status) = child.try_wait()? {
            if let Some(h) = prompt_thread {
                let _ = h.join();
            }
            let stderr_bytes = stderr_thread
                .and_then(|h| h.join().ok())
                .unwrap_or_default();
            if status.success() {
                if let Some(local_root) = resolve_gvfs_path(&uri, cancel) {
                    let final_path = match &subdir {
                        Some(sub) => local_root.join(sub),
                        None => local_root,
                    };
                    if final_path.is_dir() {
                        return Ok(Some((
                            final_path,
                            Lease::register(MountKind::Gio { uri }),
                        )));
                    }
                    unmount_gio(&uri, Duration::from_secs(5));
                    bail!(ShareText("msg.eb529f230243f7d1"));
                }
                unmount_gio(&uri, Duration::from_secs(5));
                return Ok(None);
            }
            let stderr = String::from_utf8_lossy(&stderr_bytes).trim().to_owned();
            if should_fallback_from_gio(&stderr) {
                return Ok(None);
            }
            bail!("{stderr}");
        }
        if started.elapsed() >= Duration::from_secs(30) {
            kill_and_bounded_reap(&mut child);
            bail!(ShareText("msg.2666fcef2984ebf0"));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn build_cifs_mount_spec(profile: &Profile) -> (String, Option<String>, Option<PathBuf>) {
    let raw_host = profile
        .canonical_host()
        .unwrap_or(profile.host.trim())
        .trim_matches(['[', ']']);
    let (root_share, subdir) = split_smb_share(&profile.share);
    let ip_opt = raw_host
        .parse::<std::net::Ipv6Addr>()
        .ok()
        .map(|addr| addr.to_string());
    let host_part = ip_opt.as_deref().unwrap_or(raw_host);
    let source = format!("//{host_part}/{root_share}");
    (source, ip_opt, subdir)
}

fn mount_cifs(
    profile: &Profile,
    password: &Zeroizing<String>,
    cancel: &AtomicBool,
) -> Result<(PathBuf, Lease)> {
    let (mount, _) = nfs_tools().context(ShareText("msg.d97084bf3ba2cf66"))?;
    let mountpoint = create_mountpoint("smb")?;
    let (source, ip_opt, subdir) = build_cifs_mount_spec(profile);

    // SAFETY: getuid and getgid are thread-safe POSIX queries with no preconditions.
    let uid = unsafe { libc::getuid() };
    // SAFETY: getgid is a thread-safe POSIX query with no preconditions.
    let gid = unsafe { libc::getgid() };
    let mut opts = format!("uid={uid},gid={gid}");
    if let Some(ip) = ip_opt {
        opts.push_str(&format!(",ip={ip}"));
    }
    let mut cred_guard = CredFileGuard(None);

    let user = profile.user.trim();
    let domain = profile.domain.trim();
    if profile.anonymous || user.is_empty() {
        opts.push_str(",guest");
    } else {
        validate_smb_password(password.as_str())?;
        ensure!(
            !user.chars().chain(domain.chars()).any(char::is_control),
            ShareText("msg.3225b341eaa47ea9")
        );
        let cred_dir = select_cred_base_dir().join("quasar-shares");
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&cred_dir)?;
        let cred_path = cred_dir.join(format!("smb-{}-{}.cred", std::process::id(), next_lease_id()));
        let cred_display = cred_path.to_string_lossy().into_owned();
        ensure!(
            !cred_display.contains(',') && !cred_display.chars().any(char::is_control),
            ShareText("msg.d948ade4519f5c13")
        );
        let mut file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&cred_path)?;
        cred_guard.0 = Some(cred_path);
        writeln!(file, "username={user}")?;
        writeln!(file, "password={}", password.as_str())?;
        if !domain.is_empty() {
            writeln!(file, "domain={domain}")?;
        }
        file.sync_data()?;
        drop(file);
        opts.push_str(&format!(",credentials={cred_display}"));
    }

    let mut cmd = if Path::new("/usr/bin/pkexec").is_file() {
        let mut c = Command::new("/usr/bin/pkexec");
        c.arg(&mount);
        c
    } else {
        Command::new(&mount)
    };
    cmd.env("LC_ALL", "C")
        .args(build_linux_mount_args("cifs", &opts, &source, &mountpoint))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let result = if cancel.load(Ordering::Acquire) {
        Err(anyhow::anyhow!(ShareText("msg.efdfb28539c04e04")))
    } else {
        run_with_timeout_key(cmd, Duration::from_secs(45), cancel, "msg.2666fcef2984ebf0")
    };

    drop(cred_guard);

    let output = match result {
        Ok(out) => out,
        Err(err) => {
            cleanup_mountpoint_after_failure(mountpoint);
            return Err(err);
        }
    };
    if !output.status.success() {
        let _ = std::fs::remove_dir(&mountpoint);
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        if stderr.is_empty() {
            bail!(ShareText("msg.eb529f230243f7d1"));
        }
        bail!("{stderr}");
    }
    let final_path = match subdir {
        Some(sub) => mountpoint.join(sub),
        None => mountpoint.clone(),
    };
    if !final_path.is_dir() {
        cleanup_mountpoint_after_failure(mountpoint);
        bail!(ShareText("msg.eb529f230243f7d1"));
    }
    let lease = Lease::register(MountKind::System {
        mountpoint,
    });
    Ok((final_path, lease))
}

fn build_linux_mount_args(
    fs_type: &str,
    opts: &str,
    source: &str,
    mountpoint: &Path,
) -> Vec<std::ffi::OsString> {
    vec![
        std::ffi::OsString::from("-t"),
        std::ffi::OsString::from(fs_type),
        std::ffi::OsString::from("-o"),
        std::ffi::OsString::from(opts),
        std::ffi::OsString::from(source),
        mountpoint.as_os_str().to_os_string(),
    ]
}

fn mount_nfs(profile: &Profile, cancel: &AtomicBool) -> Result<(PathBuf, Lease)> {
    let (mount, _) = nfs_tools().context(ShareText("msg.d97084bf3ba2cf66"))?;
    let mountpoint = create_mountpoint("nfs")?;
    let host = format_host(profile.canonical_host().unwrap_or(profile.host.trim()));
    let export = format!("/{}", profile.share.trim().trim_matches(['/', '\\']).replace('\\', "/"));
    let source = format!("{host}:{export}");
    let mode = if profile.hard { "hard" } else { "soft" };
    let timeo = (profile.timeout.max(1) as u32) * 10;
    let opts = format!(
        "sec={},{mode},timeo={timeo},retrans={}",
        profile.security.value(),
        profile.retry.max(1)
    );

    let mut cmd = if Path::new("/usr/bin/pkexec").is_file() {
        let mut c = Command::new("/usr/bin/pkexec");
        c.arg(&mount);
        c
    } else {
        Command::new(&mount)
    };
    cmd.env("LC_ALL", "C")
        .args(build_linux_mount_args("nfs", &opts, &source, &mountpoint))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let output = if cancel.load(Ordering::Acquire) {
        let _ = std::fs::remove_dir(&mountpoint);
        bail!(ShareText("msg.efdfb28539c04e04"));
    } else {
        match run_with_timeout_key(cmd, Duration::from_secs(45), cancel, "msg.ddc88f42005876ae") {
            Ok(out) => out,
            Err(err) => {
                cleanup_mountpoint_after_failure(mountpoint);
                return Err(err);
            }
        }
    };
    if !output.status.success() {
        let _ = std::fs::remove_dir(&mountpoint);
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        if stderr.is_empty() {
            bail!(ShareText("msg.0152e254d5360ba9"));
        }
        bail!("{stderr}");
    }
    let lease = Lease::register(MountKind::System {
        mountpoint: mountpoint.clone(),
    });
    Ok((mountpoint, lease))
}

pub(super) fn connect(
    profile: Profile,
    password: Zeroizing<String>,
    cancel: &AtomicBool,
) -> Result<Connected> {
    let policy = crate::enterprise_policy::current();
    let allowed = match profile.protocol {
        Protocol::Smb => policy.allow_smb,
        Protocol::Nfs => policy.allow_nfs,
    };
    ensure!(allowed, ShareText("msg.596ebff47c93b467"));
    profile.validate_for_connect()?;
    validate_smb_password(password.as_str())?;
    ensure!(
        !cancel.load(Ordering::Acquire),
        ShareText("msg.efdfb28539c04e04")
    );
    let host = profile
        .canonical_host()
        .context(ShareText("msg.552a7333152a4482"))?;
    crate::network_proxy::require_direct_transport(host, profile.protocol.label())?;
    let (path, lease) = match profile.protocol {
        Protocol::Smb => {
            tcp_preflight(
                host,
                445,
                Duration::from_secs(6),
                cancel,
                "msg.2666fcef2984ebf0",
            )?;
            if let Some(res) = try_gio_smb(&profile, &password, cancel)? {
                res
            } else {
                mount_cifs(&profile, &password, cancel)?
            }
        }
        Protocol::Nfs => mount_nfs(&profile, cancel)?,
    };
    Ok(Connected {
        profile,
        path,
        _lease: lease,
    })
}


