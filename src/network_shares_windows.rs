use super::*;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::{
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use windows_sys::Win32::NetworkManagement::WNet::*;

const MAX_MOUNT_OUTPUT: usize = 16 * 1024;

fn read_bounded(mut reader: impl Read, limit: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if out.len() < limit {
                    let take = n.min(limit - out.len());
                    out.extend_from_slice(&buf[..take]);
                }
            }
            Err(_) => break,
        }
    }
    out
}

fn format_wnet_error(code: u32) -> String {
    let base = crate::tr_format!("msg.852c7d00d852727c", code = code);
    let os_msg = std::io::Error::from_raw_os_error(code as i32).to_string();
    let mut details = Vec::new();
    if !os_msg.is_empty() {
        details.push(os_msg);
    }
    if code == 1208 {
        let mut ext_code: u32 = 0;
        let mut err_buf = vec![0u16; 512];
        let mut prov_buf = vec![0u16; 256];
        let rc = unsafe {
            WNetGetLastErrorW(
                &mut ext_code,
                err_buf.as_mut_ptr(),
                err_buf.len() as u32,
                prov_buf.as_mut_ptr(),
                prov_buf.len() as u32,
            )
        };
        if rc == 0 {
            let err_end = err_buf.iter().position(|&c| c == 0).unwrap_or(err_buf.len());
            let prov_end = prov_buf
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(prov_buf.len());
            let err_text = String::from_utf16_lossy(&err_buf[..err_end]);
            let prov_text = String::from_utf16_lossy(&prov_buf[..prov_end]);
            let ext = format!("{} ({ext_code}): {}", prov_text.trim(), err_text.trim());
            if !err_text.trim().is_empty() {
                details.push(ext);
            }
        }
    }
    if details.is_empty() {
        base
    } else {
        format!("{base} — {}", details.join(" | "))
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}
fn current_remote(drive: &str) -> Option<String> {
    let drive = wide(drive);
    let mut size = 32768;
    let mut buffer = vec![0u16; size as usize];
    let code = unsafe { WNetGetConnectionW(drive.as_ptr(), buffer.as_mut_ptr(), &mut size) };
    if code != 0 {
        return None;
    }
    let end = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..end]))
}
fn normalize_host(host: &str) -> String {
    let lowered = host.to_ascii_lowercase();
    let candidate = lowered
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(&lowered);
    if let Ok(ip) = candidate.parse::<std::net::Ipv6Addr>() {
        return ip.to_string();
    }
    if let Some(literal) = candidate.strip_suffix(".ipv6-literal.net") {
        let addr_part = literal.split('s').next().unwrap_or(literal);
        if let Ok(ip) = addr_part.replace('-', ":").parse::<std::net::Ipv6Addr>() {
            return ip.to_string();
        }
    }
    lowered
}
fn normalized_target(value: &str) -> (String, String) {
    let value = value.replace('/', "\\");
    if let Some((host, path)) = value.split_once(":\\") {
        return (normalize_host(host), path.trim_matches('\\').into());
    }
    let mut parts = value.trim_matches('\\').splitn(2, '\\');
    (
        normalize_host(parts.next().unwrap_or("")),
        parts.next().unwrap_or("").trim_end_matches('\\').into(),
    )
}
fn smb_owned(probe: u32) -> bool {
    matches!(probe, 2250 | 67)
}
#[derive(Clone)]
struct LeaseRecord {
    id: u64,
    target: String,
    expected: String,
    nfs: bool,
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

fn release_lease_record(record: LeaseRecord, budget: Duration) {
    if record.nfs {
        if current_remote(&record.target).is_none_or(|remote| {
            normalized_target(&remote) != normalized_target(&record.expected)
        }) {
            return;
        }
        if let Some((_, umount)) = nfs_tools() {
            let _ = run(
                &umount,
                &[record.target],
                &AtomicBool::new(false),
                budget,
            );
        }
    } else {
        let target = wide(&record.target);
        unsafe {
            WNetCancelConnection2W(target.as_ptr(), 0, 0);
        }
    }
}

pub(super) fn release_all_leases_with_timeout(timeout: Duration) {
    let records = {
        let mut guard = active_leases()
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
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
                release_lease_record(record, budget.max(Duration::from_millis(250)));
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

pub(super) struct Lease {
    id: Option<u64>,
    target: String,
    expected: String,
    nfs: bool,
    owned: bool,
}
impl Lease {
    fn new(target: String, expected: String, nfs: bool, owned: bool) -> Self {
        let id = if owned {
            let id = next_lease_id();
            let mut guard = active_leases()
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            guard.push(LeaseRecord {
                id,
                target: target.clone(),
                expected: expected.clone(),
                nfs,
            });
            Some(id)
        } else {
            None
        };
        Self {
            id,
            target,
            expected,
            nfs,
            owned,
        }
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        if !self.owned {
            return;
        }
        let still_registered = if let Some(id) = self.id.take() {
            let mut guard = active_leases()
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            if let Some(pos) = guard.iter().position(|r| r.id == id) {
                guard.swap_remove(pos);
                true
            } else {
                false
            }
        } else {
            true
        };
        if !still_registered {
            return;
        }
        let record = LeaseRecord {
            id: 0,
            target: self.target.clone(),
            expected: self.expected.clone(),
            nfs: self.nfs,
        };
        let _ = std::thread::Builder::new()
            .name("network-share-release".into())
            .spawn(move || {
                release_lease_record(record, Duration::from_secs(15));
            });
    }
}
fn run(program: &Path, args: &[String], cancel: &AtomicBool, budget: Duration) -> Result<()> {
    let mut child = Command::new(program)
        .args(args)
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context(crate::i18n::text("msg.4fc0802cee7a8c70"))?;
    let stdout_thread = child
        .stdout
        .take()
        .map(|pipe| std::thread::spawn(move || read_bounded(pipe, MAX_MOUNT_OUTPUT)));
    let stderr_thread = child
        .stderr
        .take()
        .map(|pipe| std::thread::spawn(move || read_bounded(pipe, MAX_MOUNT_OUTPUT)));
    let tree = match crate::process_tree::ProcessTree::attach_pid(child.id()) {
        Ok(tree) => tree,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
    };
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            drop(tree);
            let stdout_bytes = stdout_thread
                .and_then(|h| h.join().ok())
                .unwrap_or_default();
            let stderr_bytes = stderr_thread
                .and_then(|h| h.join().ok())
                .unwrap_or_default();
            if !status.success() {
                let stderr_text = String::from_utf8_lossy(&stderr_bytes).trim().to_owned();
                let stdout_text = String::from_utf8_lossy(&stdout_bytes).trim().to_owned();
                let detail = if !stderr_text.is_empty() {
                    stderr_text
                } else {
                    stdout_text
                };
                let base = crate::tr_format!("msg.2648b2b5b04b85dd", status.code().unwrap_or(-1));
                if detail.is_empty() {
                    bail!("{base}");
                } else {
                    bail!("{base}: {detail}");
                }
            }
            return Ok(());
        }
        if cancel.load(Ordering::Relaxed) || started.elapsed() >= budget {
            drop(tree);
            let _ = child.kill();
            let _ = child.wait();
            bail!(crate::i18n::text("msg.ddc88f42005876ae"));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}
pub(super) fn connect(
    profile: Profile,
    password: Zeroizing<String>,
    cancel: &AtomicBool,
) -> Result<Connected> {
    profile.validate()?;
    validate_smb_password(password.as_str())?;
    ensure!(
        !cancel.load(Ordering::Relaxed),
        crate::i18n::text("msg.efdfb28539c04e04")
    );
    let direct_host = profile.canonical_host().unwrap_or(&profile.host);
    crate::network_proxy::require_direct_transport(direct_host, profile.protocol.label())?;
    if profile.protocol == Protocol::Smb {
        let root = profile.smb_root();
        let mut remote = wide(&root);
        let mut size = 1;
        let mut user_probe = [0u16; 1];
        let probe = unsafe { WNetGetUserW(remote.as_ptr(), user_probe.as_mut_ptr(), &mut size) };
        let existed = !smb_owned(probe);
        let account = Zeroizing::new(wide(&profile.account()));
        let secret = Zeroizing::new(wide(&password));
        let resource = NETRESOURCEW {
            dwType: RESOURCETYPE_DISK,
            lpRemoteName: remote.as_mut_ptr(),
            dwScope: 0,
            dwDisplayType: 0,
            dwUsage: 0,
            lpLocalName: std::ptr::null_mut(),
            lpComment: std::ptr::null_mut(),
            lpProvider: std::ptr::null_mut(),
        };
        let code = unsafe {
            WNetAddConnection2W(
                &resource,
                if password.is_empty() {
                    std::ptr::null()
                } else {
                    secret.as_ptr()
                },
                if profile.user.is_empty() {
                    std::ptr::null()
                } else {
                    account.as_ptr()
                },
                CONNECT_TEMPORARY,
            )
        };
        ensure!(code == 0, "{}", format_wnet_error(code));
        let lease = Lease::new(root.clone(), root, false, !existed);
        ensure!(
            !cancel.load(Ordering::Relaxed),
            crate::i18n::text("msg.efdfb28539c04e04")
        );
        Ok(Connected {
            path: PathBuf::from(profile.unc()),
            profile,
            _lease: lease,
        })
    } else {
        ensure!(
            password.is_empty(),
            crate::i18n::text("msg.9785376475a3a3fd")
        );
        let (mount, _) = nfs_tools().context(crate::i18n::text("msg.3fb683f36513dd99"))?;
        let used = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
        ensure!(used != 0, crate::i18n::text("msg.11c7771823fa100d"));
        let drive = choose_drive(&profile.drive, used)?;
        let lease = Lease::new(format!("{drive}:"), profile.nfs_target(), true, true);
        run(
            &mount,
            &profile.mount_args(drive)?,
            cancel,
            Duration::from_secs(90),
        )?;
        ensure!(
            !cancel.load(Ordering::Relaxed),
            crate::i18n::text("msg.efdfb28539c04e04")
        );
        let after = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
        ensure!(
            after & (1 << (drive as u8 - b'A')) != 0,
            crate::i18n::text("msg.7d688dc6e9a8c0c7")
        );
        Ok(Connected {
            path: PathBuf::from(format!("{drive}:\\")),
            profile,
            _lease: lease,
        })
    }
}


