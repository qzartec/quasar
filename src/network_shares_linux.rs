use super::*;
use std::{
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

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

fn run_with_timeout(mut command: Command, budget: Duration) -> Result<std::process::Output> {
    let mut child = command.spawn()?;
    let started = Instant::now();
    loop {
        if child.try_wait()?.is_some() {
            return Ok(child.wait_with_output()?);
        }
        if started.elapsed() >= budget {
            let _ = child.kill();
            let _ = child.wait();
            bail!("mount command timed out");
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn release_lease_record(record: LeaseRecord, budget: Duration) {
    match record.kind {
        MountKind::Gio { uri } => {
            let mut cmd = Command::new("gio");
            cmd.args(["mount", "-u", &uri])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let _ = run_with_timeout(cmd, budget);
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
                let _ = run_with_timeout(cmd, budget);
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
}

impl Lease {
    fn register(kind: MountKind) -> Self {
        let id = next_lease_id();
        let mut guard = active_leases().lock().unwrap_or_else(|e| e.into_inner());
        guard.push(LeaseRecord { id, kind });
        Self { id }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let record = {
            let mut guard = active_leases().lock().unwrap_or_else(|e| e.into_inner());
            guard
                .iter()
                .position(|r| r.id == self.id)
                .map(|idx| guard.remove(idx))
        };
        if let Some(record) = record {
            release_lease_record(record, Duration::from_secs(5));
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
    let host = format_host(profile.canonical_host().unwrap_or(&profile.host));
    let share = profile.share.trim_matches(['/', '\\']).replace('\\', "/");
    let uri = if !profile.user.is_empty() && !profile.anonymous {
        format!("smb://{}@{host}/{share}", profile.user)
    } else {
        format!("smb://{host}/{share}")
    };

    if let Some(existing) = resolve_gvfs_path(&uri) {
        return Ok(Some((existing, Lease::register(MountKind::Gio { uri }))));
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
    if let Some(mut stdin) = child.stdin.take() {
        if !profile.anonymous {
            if !profile.user.is_empty() {
                let _ = writeln!(stdin, "{}", profile.user);
            }
            if !profile.domain.is_empty() {
                let _ = writeln!(stdin, "{}", profile.domain);
            }
            if !password.is_empty() {
                let _ = writeln!(stdin, "{}", password.as_str());
            }
        }
    }

    let started = Instant::now();
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            bail!(ShareText("msg.e49ac61e5228c63d"));
        }
        if child.try_wait()?.is_some() {
            let output = child.wait_with_output()?;
            if output.status.success() {
                if let Some(local) = resolve_gvfs_path(&uri) {
                    return Ok(Some((local, Lease::register(MountKind::Gio { uri }))));
                }
            }
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            if !stderr.is_empty() {
                bail!("{stderr}");
            }
            return Ok(None);
        }
        if started.elapsed() >= Duration::from_secs(30) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("SMB mount timed out");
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
        let cred_path = mountpoint.with_extension("cred");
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
        opts.push_str(&format!(",credentials={}", cred_path.display()));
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
        run_with_timeout(cmd, Duration::from_secs(45))
    };

    if let Some(path) = cred_file {
        let _ = std::fs::remove_file(path);
    }

    let output = match result {
        Ok(out) => out,
        Err(err) => {
            let _ = std::fs::remove_dir(&mountpoint);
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
        match run_with_timeout(cmd, Duration::from_secs(45)) {
            Ok(out) => out,
            Err(err) => {
                let _ = std::fs::remove_dir(&mountpoint);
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
