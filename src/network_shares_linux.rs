use super::*;
use std::{
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const MAX_PIPE_CAPTURE: usize = 64 * 1024;

#[derive(Clone)]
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
            // setuid helper (e.g. pkexec) cannot be signalled by an unprivileged caller;
            // do not call blocking wait() which would deadlock forever.
        }
        Err(_) => {}
    }
}

fn run_with_timeout(
    mut command: Command,
    budget: Duration,
    cancel: &AtomicBool,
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
        if cancel.load(Ordering::Relaxed) {
            kill_and_bounded_reap(&mut child);
            bail!(ShareText("msg.e49ac61e5228c63d"));
        }
        if started.elapsed() >= budget {
            kill_and_bounded_reap(&mut child);
            bail!(ShareText("msg.ddc88f42005876ae"));
        }
        std::thread::sleep(Duration::from_millis(25));
    }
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
                );
            });
    } else {
        let _ = std::fs::remove_dir(&mountpoint);
    }
}

fn release_lease_record(record: LeaseRecord, budget: Duration) {
    let never_cancel = AtomicBool::new(false);
    match record.kind {
        MountKind::Gio { uri } => {
            let mut cmd = Command::new("gio");
            cmd.args(["mount", "-u", &uri])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let _ = run_with_timeout(cmd, budget, &never_cancel);
        }
        MountKind::System { mountpoint } => {
            if let Some((_, umount)) = nfs_tools() {
                let mut cmd = if std::path::Path::new("/usr/bin/pkexec").is_file() {
                    let mut c = Command::new("/usr/bin/pkexec");
                    c.arg(&umount);
                    c
                } else {
                    Command::new(&umount)
                };
                cmd.arg(&mountpoint)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                let _ = run_with_timeout(cmd, budget, &never_cancel);
            }
            let _ = std::fs::remove_dir(&mountpoint);
        }
    }
}

pub(super) fn release_all_leases_with_timeout(timeout: Duration) {
    let records = {
        let mut guard = active_leases().lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *guard)
    };
    let deadline = Instant::now() + timeout;
    for record in records {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        release_lease_record(record, remaining);
    }
}

pub(super) struct Lease {
    id: u64,
    owned: bool,
}

impl Lease {
    fn register(kind: MountKind) -> Self {
        let id = next_lease_id();
        let mut guard = active_leases().lock().unwrap_or_else(|e| e.into_inner());
        guard.push(LeaseRecord { id, kind });
        Self { id, owned: true }
    }

    fn unowned() -> Self {
        Self { id: 0, owned: false }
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
        if let Some(record) = record {
            let _ = std::thread::Builder::new()
                .name("network-share-release".into())
                .spawn(move || {
                    release_lease_record(record, Duration::from_secs(5));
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

fn resolve_gvfs_path(uri: &str) -> Option<PathBuf> {
    let output = Command::new("gio")
        .env("LC_ALL", "C")
        .args(["info", "--attributes=standard::file", uri])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    for line in stdout.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("local path:") {
            let candidate = PathBuf::from(rest.trim());
            if candidate.is_dir() {
                return Some(candidate);
            }
        }
    }
    None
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

fn build_smb_uri(profile: &Profile) -> String {
    let host = format_host(profile.canonical_host().unwrap_or(&profile.host));
    let share = profile
        .share
        .trim_matches(['/', '\\'])
        .replace('\\', "/")
        .split('/')
        .filter(|segment| !segment.is_empty())
        .map(percent_encode_uri_component)
        .collect::<Vec<_>>()
        .join("/");
    if !profile.user.is_empty() && !profile.anonymous {
        let encoded_user = percent_encode_uri_component(&profile.user);
        if !profile.domain.is_empty() && !profile.user.contains('@') {
            let encoded_domain = percent_encode_uri_component(&profile.domain);
            format!("smb://{encoded_domain};{encoded_user}@{host}/{share}")
        } else {
            format!("smb://{encoded_user}@{host}/{share}")
        }
    } else {
        format!("smb://{host}/{share}")
    }
}

fn try_gio_smb(
    profile: &Profile,
    password: &Zeroizing<String>,
    cancel: &AtomicBool,
) -> Result<Option<(PathBuf, Lease)>> {
    let gio_exists = Command::new("gio")
        .arg("version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !gio_exists {
        return Ok(None);
    }
    let uri = build_smb_uri(profile);

    if let Some(existing) = resolve_gvfs_path(&uri) {
        return Ok(Some((existing, Lease::unowned())));
    }

    let mut cmd = Command::new("gio");
    cmd.env("LC_ALL", "C").args(["mount"]);
    if profile.anonymous {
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
    let prompt_user = profile.user.clone();
    let prompt_domain = profile.domain.clone();
    let prompt_password = password.clone();
    let anonymous = profile.anonymous;
    let prompt_thread = stdout_pipe.map(|mut stdout| {
        std::thread::spawn(move || {
            let mut stdin = stdin_pipe;
            let mut pending = String::new();
            let mut buf = [0u8; 512];
            while let Ok(n) = stdout.read(&mut buf) {
                if n == 0 {
                    break;
                }
                pending.push_str(&String::from_utf8_lossy(&buf[..n]));
                if !anonymous {
                    if let Some(ref mut writer) = stdin {
                        let lower = pending.to_ascii_lowercase();
                        if lower.contains("user") && lower.contains(':') {
                            let _ = writeln!(writer, "{prompt_user}");
                            let _ = writer.flush();
                            pending.clear();
                        } else if lower.contains("domain") && lower.contains(':') {
                            let _ = writeln!(writer, "{prompt_domain}");
                            let _ = writer.flush();
                            pending.clear();
                        } else if lower.contains("password") && lower.contains(':') {
                            let _ = writeln!(writer, "{}", prompt_password.as_str());
                            let _ = writer.flush();
                            pending.clear();
                        }
                    }
                }
                if pending.len() > 4096 {
                    pending.clear();
                }
            }
            drop(stdin);
        })
    });

    let started = Instant::now();
    loop {
        if cancel.load(Ordering::Relaxed) {
            kill_and_bounded_reap(&mut child);
            bail!(ShareText("msg.e49ac61e5228c63d"));
        }
        if let Some(status) = child.try_wait()? {
            if let Some(h) = prompt_thread {
                let _ = h.join();
            }
            let stderr_bytes = stderr_thread
                .and_then(|h| h.join().ok())
                .unwrap_or_default();
            if status.success() {
                if let Some(local) = resolve_gvfs_path(&uri) {
                    return Ok(Some((local, Lease::register(MountKind::Gio { uri }))));
                }
            }
            let stderr = String::from_utf8_lossy(&stderr_bytes).trim().to_owned();
            if !stderr.is_empty() {
                bail!("{stderr}");
            }
            return Ok(None);
        }
        if started.elapsed() >= Duration::from_secs(30) {
            kill_and_bounded_reap(&mut child);
            bail!(ShareText("msg.ddc88f42005876ae"));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn mount_cifs(
    profile: &Profile,
    password: &Zeroizing<String>,
    cancel: &AtomicBool,
) -> Result<(PathBuf, Lease)> {
    let (mount, _) = nfs_tools().context("mount/umount tools not found")?;
    let mountpoint = create_mountpoint("smb")?;
    let host = profile.canonical_host().unwrap_or(&profile.host);
    let share = profile.share.trim_matches(['/', '\\']).replace('\\', "/");
    let source = format!("//{host}/{share}");

    let uid = unsafe { libc::getuid() };
    let gid = unsafe { libc::getgid() };
    let mut opts = format!("uid={uid},gid={gid}");
    let mut cred_file: Option<PathBuf> = None;

    if profile.anonymous || profile.user.is_empty() {
        opts.push_str(",guest");
    } else {
        validate_smb_password(password.as_str())?;
        let cred_path = mountpoint.with_extension("cred");
        let cred_display = cred_path.to_string_lossy();
        ensure!(
            !cred_display.contains(','),
            ShareText("msg.3225b341eaa47ea9")
        );
        let mut file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&cred_path)?;
        writeln!(file, "username={}", profile.user)?;
        writeln!(file, "password={}", password.as_str())?;
        if !profile.domain.is_empty() {
            writeln!(file, "domain={}", profile.domain)?;
        }
        drop(file);
        opts.push_str(&format!(",credentials={cred_display}"));
        cred_file = Some(cred_path);
    }

    let mut cmd = if Path::new("/usr/bin/pkexec").is_file() {
        let mut c = Command::new("/usr/bin/pkexec");
        c.arg(&mount);
        c
    } else {
        Command::new(&mount)
    };
    cmd.env("LC_ALL", "C")
        .args(["-t", "cifs", &source])
        .arg(&mountpoint)
        .args(["-o", &opts])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let result = if cancel.load(Ordering::Relaxed) {
        Err(anyhow::anyhow!(ShareText("msg.e49ac61e5228c63d")))
    } else {
        run_with_timeout(cmd, Duration::from_secs(45), cancel)
    };

    if let Some(path) = cred_file {
        let _ = std::fs::remove_file(path);
    }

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
        bail!(if stderr.is_empty() {
            "SMB mount failed".to_owned()
        } else {
            stderr
        });
    }
    let lease = Lease::register(MountKind::System {
        mountpoint: mountpoint.clone(),
    });
    Ok((mountpoint, lease))
}

fn mount_nfs(profile: &Profile, cancel: &AtomicBool) -> Result<(PathBuf, Lease)> {
    let (mount, _) = nfs_tools().context(ShareText("msg.26a3ff08e6e63d06"))?;
    let mountpoint = create_mountpoint("nfs")?;
    let host = format_host(profile.canonical_host().unwrap_or(&profile.host));
    let export = format!("/{}", profile.share.trim_matches(['/', '\\']).replace('\\', "/"));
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
        .args(["-t", "nfs", &source])
        .arg(&mountpoint)
        .args(["-o", &opts])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let output = if cancel.load(Ordering::Relaxed) {
        let _ = std::fs::remove_dir(&mountpoint);
        bail!(ShareText("msg.e49ac61e5228c63d"));
    } else {
        match run_with_timeout(cmd, Duration::from_secs(45), cancel) {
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
        bail!(if stderr.is_empty() {
            "NFS mount failed".to_owned()
        } else {
            stderr
        });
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
    profile.validate()?;
    validate_smb_password(password.as_str())?;
    let host = profile
        .canonical_host()
        .context(ShareText("msg.552a7333152a4482"))?;
    crate::network_proxy::require_direct_transport(host, profile.protocol.label())?;
    let (path, lease) = match profile.protocol {
        Protocol::Smb => {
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


