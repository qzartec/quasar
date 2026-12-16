use crate::startup::Action;
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Condvar, Mutex,
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

const MAX_COMMAND: usize = 64 * 1024;
const VALID_FOR: Duration = Duration::from_secs(10);
const PEER_POLL_INTERVAL: Duration = Duration::from_millis(1500);
const PEER_ACTIVITY_FILE: &str = "peer-activity.stamp";

pub enum Launch {
    Owner(Mailbox),
    Forwarded,
    Separate,
}

pub struct Mailbox {
    _owner: File,
    directory: PathBuf,
    ctl_directory: Option<PathBuf>,
    polled: Instant,
    ctl_pending: Arc<AtomicBool>,
    watcher_stop: Option<Arc<(Mutex<bool>, Condvar)>>,
    watcher_thread: Option<thread::JoinHandle<()>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PeerEvent {
    WelcomeLayout,
    Appearance,
    Language,
    SshProfiles,
    ConnectionOrder,
    FtpProfiles,
    RdpProfiles,
    VncProfiles,
    S3Profiles,
    ShareProfiles,
    PortProfiles,
    Macros,
    SshZoom,
    Vault,
    PanelLayout(String),
    WindowPlacement(String),
}

fn ensure_instance_directory() -> Result<PathBuf> {
    let directory = crate::storage::instance_directory()?;
    let mut create = DirBuilder::new();
    create.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        create.mode(0o700);
    }
    create.create(&directory)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let metadata = fs::symlink_metadata(&directory)?;
        ensure!(
            metadata.is_dir()
                && metadata.uid() == unsafe { libc::geteuid() }
                && metadata.mode() & 0o077 == 0,
            crate::i18n::text("msg.cf95226d7fb95fcb")
        );
    }
    Ok(directory)
}

pub fn exe_isolation_hash(exe_path: &Path) -> String {
    let canonical = fs::canonicalize(exe_path).unwrap_or_else(|_| exe_path.to_path_buf());
    let digest = Sha256::digest(canonical.as_os_str().as_encoded_bytes());
    format!("{digest:x}")
}

fn ctl_directory_path_for(base_dir: &Path, exe_path: &Path) -> PathBuf {
    let hash = exe_isolation_hash(exe_path);
    base_dir.join(format!("ctl-{}", &hash[..32]))
}

pub fn isolated_ctl_directory_for(base_dir: &Path, exe_path: &Path) -> Result<PathBuf> {
    let hash = exe_isolation_hash(exe_path);
    let ctl_dir = base_dir.join(format!("ctl-{}", &hash[..32]));
    crate::runtime_ctl::ensure_secure_ctl_dir(&ctl_dir)?;
    let marker_path = ctl_dir.join("exe-hash.marker");
    if !marker_path.exists() {
        let mut temp = tempfile::Builder::new()
            .prefix(".exe-marker-")
            .tempfile_in(&ctl_dir)?;
        temp.write_all(hash.as_bytes())?;
        temp.flush()?;
        crate::runtime_ctl::apply_owner_only_acl(temp.path())?;
        let _ = temp.persist_noclobber(&marker_path);
    }
    Ok(ctl_dir)
}

pub fn ensure_ctl_instance_directory() -> Result<PathBuf> {
    let base = ensure_instance_directory()?;
    let exe = std::env::current_exe()?;
    isolated_ctl_directory_for(&base, &exe)
}

pub fn connect(action: Option<&Action>, new_window: bool) -> Result<Launch> {
    let directory = ensure_instance_directory()?;
    connect_in(directory, action, new_window)
}

fn connect_in(directory: PathBuf, action: Option<&Action>, new_window: bool) -> Result<Launch> {
    let owner = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join("owner.lock"))?;
    match fs2::FileExt::try_lock_exclusive(&owner) {
        Ok(()) => {
            let ctl_directory = std::env::current_exe()
                .ok()
                .map(|exe| ctl_directory_path_for(&directory, &exe));
            return Ok(Launch::Owner(Mailbox {
                _owner: owner,
                directory,
                ctl_directory,
                polled: Instant::now(),
                ctl_pending: Arc::new(AtomicBool::new(false)),
                watcher_stop: None,
                watcher_thread: None,
            }));
        }
        Err(error) if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() => {}
        Err(error) => return Err(error.into()),
    }
    if new_window {
        return Ok(Launch::Separate);
    }
    let forwarded = action.cloned().unwrap_or(Action::Focus);
    let bytes = serde_json::to_vec(&forwarded)?;
    ensure!(
        bytes.len() <= MAX_COMMAND,
        crate::i18n::text("msg.4d96ec44cb02a8fb")
    );
    let mut command = tempfile::Builder::new()
        .prefix("request-")
        .tempfile_in(&directory)?;
    command.write_all(&bytes)?;
    let file_name = command
        .path()
        .file_name()
        .context(crate::i18n::text("msg.672e6e68838d50dc"))?;
    let destination = directory.join(file_name).with_extension("json");
    drop(
        command
            .persist_noclobber(&destination)
            .map_err(|error| error.error)?,
    );

    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(1500) {
        if !destination.try_exists()? {
            return Ok(Launch::Forwarded);
        }
        thread::sleep(Duration::from_millis(25));
    }
    match fs::remove_file(destination) {
        Ok(()) => Ok(Launch::Separate),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Launch::Forwarded),
        Err(error) => Err(error.into()),
    }
}

fn has_json_with_prefix(dir: &Path, prefix: &str) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        path.extension().and_then(|ext| ext.to_str()) == Some("json") && name.starts_with(prefix)
    })
}

impl Mailbox {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn set_ctl_directory(&mut self, dir: PathBuf) {
        self.ctl_directory = Some(dir);
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn ctl_pending_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.ctl_pending)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn take_ctl_pending(&self) -> bool {
        self.ctl_pending.swap(false, Ordering::AcqRel)
    }

    pub fn watch(&mut self, ctx: eframe::egui::Context) {
        if self.watcher_thread.is_some() {
            return;
        }
        let directory = self.directory.clone();
        let ctl_dir = self
            .ctl_directory
            .clone()
            .or_else(|| ensure_ctl_instance_directory().ok());
        let ctl_pending = Arc::clone(&self.ctl_pending);
        let stop = Arc::new((Mutex::new(false), Condvar::new()));
        let worker_stop = Arc::clone(&stop);
        if let Ok(handle) = thread::Builder::new()
            .name("quasar-instance-watch".into())
            .spawn(move || {
                let scan = || {
                    let has_instance_req = has_json_with_prefix(&directory, "request-");
                    let has_ctl_req = ctl_dir
                        .as_deref()
                        .is_some_and(|dir| has_json_with_prefix(dir, "ctl-req-"));
                    if has_ctl_req {
                        ctl_pending.store(true, Ordering::Release);
                    }
                    if has_instance_req || has_ctl_req {
                        ctx.request_repaint();
                    }
                };
                scan();
                let (lock, cvar) = &*worker_stop;
                let mut stopped = lock.lock().unwrap_or_else(|e| e.into_inner());
                while !*stopped {
                    let (guard, _) = cvar
                        .wait_timeout(stopped, Duration::from_millis(50))
                        .unwrap_or_else(|e| e.into_inner());
                    stopped = guard;
                    if *stopped {
                        break;
                    }
                    drop(stopped);
                    scan();
                    stopped = lock.lock().unwrap_or_else(|e| e.into_inner());
                }
            })
        {
            self.watcher_stop = Some(stop);
            self.watcher_thread = Some(handle);
        }
    }

    pub fn poll(&mut self) -> Vec<Action> {
        if self.polled.elapsed() < Duration::from_millis(120) {
            return Vec::new();
        }
        self.polled = Instant::now();
        let Ok(entries) = fs::read_dir(&self.directory) else {
            return Vec::new();
        };
        let mut actions = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("json")
                || !entry.file_name().to_string_lossy().starts_with("request-")
            {
                continue;
            }
            let action = (|| -> Result<Action> {
                let metadata = fs::symlink_metadata(&path)?;
                ensure!(
                    metadata.is_file() && metadata.len() <= MAX_COMMAND as u64,
                    crate::i18n::text("msg.681b2d9a09b615af")
                );
                ensure!(
                    metadata.modified()?.elapsed().unwrap_or_default() < VALID_FOR,
                    crate::i18n::text("msg.6194fe6ade4fd8b1")
                );
                let mut bytes = Vec::new();
                File::open(&path)?
                    .take((MAX_COMMAND + 1) as u64)
                    .read_to_end(&mut bytes)?;
                ensure!(
                    bytes.len() <= MAX_COMMAND,
                    crate::i18n::text("msg.4d96ec44cb02a8fb")
                );
                Ok(serde_json::from_slice(&bytes)?)
            })();
            if fs::remove_file(&path).is_ok() {
                if let Ok(action) = action {
                    actions.push(action);
                }
            }
            if actions.len() >= 8 {
                break;
            }
        }
        actions
    }
}

impl Drop for Mailbox {
    fn drop(&mut self) {
        if let Some(stop) = &self.watcher_stop {
            let (lock, cvar) = &**stop;
            if let Ok(mut stopped) = lock.lock() {
                *stopped = true;
                cvar.notify_all();
            }
        }
        if let Some(thread) = self.watcher_thread.take() {
            let _ = thread.join();
        }
    }
}

pub struct PeerSync {
    instance_dir: PathBuf,
    my_pid: u32,
    peer_lock_path: PathBuf,
    peer_lock: Option<File>,
    stop: Arc<(Mutex<bool>, Condvar)>,
    events: mpsc::Receiver<PeerEvent>,
    thread: Option<thread::JoinHandle<()>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct WatchedStamp {
    len: u64,
    modified: SystemTime,
    quick_hash: Option<u64>,
}

struct PeerSyncState {
    stamps: HashMap<String, WatchedStamp>,
    had_peer: bool,
}

impl PeerSyncState {
    fn new(profile_dir: &Path) -> Self {
        Self {
            stamps: scan_watched_stamps(profile_dir),
            had_peer: false,
        }
    }

    fn step(
        &mut self,
        profile_dir: &Path,
        has_peer: bool,
        peer_activity_changed: bool,
    ) -> Vec<PeerEvent> {
        if has_peer || self.had_peer || peer_activity_changed {
            let emitted = diff_watched_stamps(profile_dir, &mut self.stamps);
            self.had_peer = has_peer;
            emitted
        } else {
            self.stamps = scan_watched_stamps(profile_dir);
            Vec::new()
        }
    }
}

fn write_peer_activity(instance_dir: &Path, my_pid: u32) {
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let token = format!("{my_pid}:{nanos}");
    let path = instance_dir.join(PEER_ACTIVITY_FILE);
    let _ = crate::storage::write_atomic(&path, token.as_bytes(), false, || Ok(()));
}

fn check_peer_activity(
    instance_dir: &Path,
    my_pid: u32,
    last_seen: &mut Option<String>,
) -> bool {
    let Ok(token) = fs::read_to_string(instance_dir.join(PEER_ACTIVITY_FILE)) else {
        return false;
    };
    if last_seen.as_deref() == Some(token.as_str()) {
        return false;
    }
    let from_self = token
        .split_once(':')
        .and_then(|(pid, _)| pid.parse::<u32>().ok())
        == Some(my_pid);
    *last_seen = Some(token);
    !from_self
}

fn acquire_peer_lock(instance_dir: &Path, my_pid: u32) -> Result<(PathBuf, File)> {
    let peer_lock_path = instance_dir.join(format!("peer-{my_pid}.lock"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let temp_path = instance_dir.join(format!(".peer-{my_pid}.tmp"));
        let _ = fs::remove_file(&temp_path);
        let peer_lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        if let Err(error) = fs2::FileExt::try_lock_exclusive(&peer_lock) {
            drop(peer_lock);
            let _ = fs::remove_file(&temp_path);
            return Err(error.into());
        }
        if let Err(error) = fs::rename(&temp_path, &peer_lock_path) {
            let _ = fs2::FileExt::unlock(&peer_lock);
            drop(peer_lock);
            let _ = fs::remove_file(&temp_path);
            return Err(error.into());
        }
        let fd_meta = peer_lock.metadata()?;
        let path_meta = fs::symlink_metadata(&peer_lock_path)?;
        ensure!(
            fd_meta.dev() == path_meta.dev() && fd_meta.ino() == path_meta.ino(),
            "peer lock inode mismatch after publish"
        );
        Ok((peer_lock_path, peer_lock))
    }
    #[cfg(not(unix))]
    {
        let peer_lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&peer_lock_path)?;
        fs2::FileExt::try_lock_exclusive(&peer_lock)?;
        Ok((peer_lock_path, peer_lock))
    }
}

impl PeerSync {
    pub fn start(ctx: eframe::egui::Context) -> Result<Self> {
        let instance_dir = ensure_instance_directory()?;
        let raw_profile_dir = crate::storage::path("")?;
        let profile_dir = raw_profile_dir
            .canonicalize()
            .unwrap_or(raw_profile_dir);
        let my_pid = std::process::id();
        let (peer_lock_path, peer_lock) = acquire_peer_lock(&instance_dir, my_pid)?;
        write_peer_activity(&instance_dir, my_pid);
        let mut last_activity = fs::read_to_string(instance_dir.join(PEER_ACTIVITY_FILE)).ok();

        let stop = Arc::new((Mutex::new(false), Condvar::new()));
        let worker_stop = Arc::clone(&stop);
        let worker_instance_dir = instance_dir.clone();
        let (events_tx, events) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("quasar-peer-sync".into())
            .spawn(move || {
                let mut sync_state = PeerSyncState::new(&profile_dir);
                let (lock, cvar) = &*worker_stop;
                let mut stopped = lock.lock().unwrap_or_else(|e| e.into_inner());
                while !*stopped {
                    let (guard, _) = cvar
                        .wait_timeout(stopped, PEER_POLL_INTERVAL)
                        .unwrap_or_else(|e| e.into_inner());
                    stopped = guard;
                    if *stopped {
                        break;
                    }
                    drop(stopped);

                    let has_peer = has_peer_process_in_os()
                        && has_live_same_profile_peer(&worker_instance_dir, my_pid);
                    let peer_activity_changed = check_peer_activity(
                        &worker_instance_dir,
                        my_pid,
                        &mut last_activity,
                    );
                    let emitted =
                        sync_state.step(&profile_dir, has_peer, peer_activity_changed);
                    if !emitted.is_empty() {
                        for event in emitted {
                            let _ = events_tx.send(event);
                        }
                        ctx.request_repaint();
                    }

                    stopped = lock.lock().unwrap_or_else(|e| e.into_inner());
                }
            })?;

        Ok(Self {
            instance_dir,
            my_pid,
            peer_lock_path,
            peer_lock: Some(peer_lock),
            stop,
            events,
            thread: Some(thread),
        })
    }

    pub fn poll(&mut self) -> Vec<PeerEvent> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for event in self.events.try_iter() {
            if seen.insert(event.clone()) {
                out.push(event);
            }
        }
        out
    }
}

impl Drop for PeerSync {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.stop;
        if let Ok(mut stopped) = lock.lock() {
            *stopped = true;
            cvar.notify_all();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        if let Some(lock_file) = self.peer_lock.take() {
            let _ = fs2::FileExt::unlock(&lock_file);
            drop(lock_file);
        }
        let _ = fs::remove_file(&self.peer_lock_path);
        write_peer_activity(&self.instance_dir, self.my_pid);
    }
}

fn watched_event(name: &str) -> Option<PeerEvent> {
    match name {
        "welcome-server-layout.json" => Some(PeerEvent::WelcomeLayout),
        "appearance.json" | "welcome-motion-paused.json" => Some(PeerEvent::Appearance),
        "language.json" => Some(PeerEvent::Language),
        "sessions.json" => Some(PeerEvent::SshProfiles),
        "saved-connection-order.json" => Some(PeerEvent::ConnectionOrder),
        "ftp-profiles.json" => Some(PeerEvent::FtpProfiles),
        "rdp-profiles.json" => Some(PeerEvent::RdpProfiles),
        "vnc-profiles.json" => Some(PeerEvent::VncProfiles),
        "s3-profiles.json" => Some(PeerEvent::S3Profiles),
        "network-shares.json" => Some(PeerEvent::ShareProfiles),
        "terminal-profiles.json" => Some(PeerEvent::PortProfiles),
        "macros.json" => Some(PeerEvent::Macros),
        "ssh-view-zoom.json" => Some(PeerEvent::SshZoom),
        "credentials.vault.json" => Some(PeerEvent::Vault),
        _ => {
            if let Some(key) = name
                .strip_prefix("panel-layout-")
                .and_then(|s| s.strip_suffix(".json"))
                .filter(|key| !key.is_empty())
            {
                Some(PeerEvent::PanelLayout(key.to_owned()))
            } else if let Some(key) = name
                .strip_prefix("window-placement-")
                .and_then(|s| s.strip_suffix(".json"))
                .filter(|key| !key.is_empty())
            {
                Some(PeerEvent::WindowPlacement(key.to_owned()))
            } else {
                None
            }
        }
    }
}

fn is_lock_contended(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::WouldBlock
        || error.raw_os_error() == fs2::lock_contended_error().raw_os_error()
}

#[cfg(unix)]
fn pid_is_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
    rc == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

fn has_live_same_profile_peer(instance_dir: &Path, my_pid: u32) -> bool {
    let Ok(entries) = fs::read_dir(instance_dir) else {
        return false;
    };
    let own_name = format!("peer-{my_pid}.lock");
    let mut found_live = false;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with("peer-") || !name.ends_with(".lock") || name == own_name {
            continue;
        }
        let peer_pid = name
            .strip_prefix("peer-")
            .and_then(|s| s.strip_suffix(".lock"))
            .and_then(|s| s.parse::<u32>().ok());
        let path = entry.path();
        let Ok(file) = OpenOptions::new().read(true).write(true).open(&path) else {
            continue;
        };
        match fs2::FileExt::try_lock_exclusive(&file) {
            Ok(()) => {
                #[cfg(unix)]
                let should_remove = {
                    use std::os::unix::fs::MetadataExt;
                    let same_inode = file
                        .metadata()
                        .ok()
                        .zip(fs::symlink_metadata(&path).ok())
                        .is_some_and(|(a, b)| a.dev() == b.dev() && a.ino() == b.ino());
                    same_inode && !peer_pid.is_some_and(pid_is_alive)
                };
                #[cfg(not(unix))]
                let should_remove = {
                    let _ = peer_pid;
                    true
                };
                let _ = fs2::FileExt::unlock(&file);
                drop(file);
                if should_remove {
                    let _ = fs::remove_file(&path);
                }
            }
            Err(error) if is_lock_contended(&error) => {
                found_live = true;
                break;
            }
            Err(_) => {}
        }
    }
    found_live
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &byte in bytes {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn scan_watched_stamps(profile_dir: &Path) -> HashMap<String, WatchedStamp> {
    const SMALL_HASH_LIMIT: u64 = 4096;
    let mut stamps = HashMap::new();
    let Ok(entries) = fs::read_dir(profile_dir) else {
        return stamps;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if watched_event(&name).is_none() {
            continue;
        }
        if let Ok(meta) = entry.metadata() {
            if meta.is_file() {
                if let Ok(modified) = meta.modified() {
                    let len = meta.len();
                    let quick_hash = if len <= SMALL_HASH_LIMIT {
                        fs::read(entry.path()).ok().map(|bytes| fnv1a64(&bytes))
                    } else {
                        None
                    };
                    stamps.insert(
                        name.into_owned(),
                        WatchedStamp {
                            len,
                            modified,
                            quick_hash,
                        },
                    );
                }
            }
        }
    }
    stamps
}

fn diff_watched_stamps(
    profile_dir: &Path,
    stamps: &mut HashMap<String, WatchedStamp>,
) -> Vec<PeerEvent> {
    let current = scan_watched_stamps(profile_dir);
    let mut events = Vec::new();
    let mut seen = HashSet::new();

    for (name, stamp) in &current {
        if stamps.get(name) != Some(stamp) {
            if let Some(event) = watched_event(name) {
                if seen.insert(event.clone()) {
                    events.push(event);
                }
            }
        }
    }
    for name in stamps.keys() {
        if !current.contains_key(name) {
            if let Some(event) = watched_event(name) {
                if seen.insert(event.clone()) {
                    events.push(event);
                }
            }
        }
    }

    *stamps = current;
    events
}

#[cfg(windows)]
fn has_peer_process_in_os() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };

    let Some(exe_name) = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
    else {
        return false;
    };
    let my_pid = std::process::id();
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() {
        return false;
    }

    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    let mut found = false;
    if unsafe { Process32FirstW(snapshot, &mut entry) } != 0 {
        loop {
            if entry.th32ProcessID != my_pid {
                let len = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
                if name.eq_ignore_ascii_case(&exe_name) {
                    found = true;
                    break;
                }
            }
            if unsafe { Process32NextW(snapshot, &mut entry) } == 0 {
                break;
            }
        }
    }
    unsafe {
        CloseHandle(snapshot);
    }
    found
}

#[cfg(any(target_os = "linux", test))]
fn normalize_linux_exe_name(path: &Path) -> Option<String> {
    let raw = path.to_string_lossy();
    let clean = raw.strip_suffix(" (deleted)").unwrap_or(&raw);
    Path::new(clean)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
}

#[cfg(target_os = "linux")]
fn has_peer_process_in_os() -> bool {
    let Some(exe_name) = std::env::current_exe()
        .ok()
        .and_then(|p| normalize_linux_exe_name(&p))
    else {
        return false;
    };
    let my_pid = std::process::id();
    let Ok(entries) = fs::read_dir("/proc") else {
        return false;
    };
    for entry in entries.flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        if pid == my_pid {
            continue;
        }
        let proc_dir = entry.path();
        let name_matches = fs::read_link(proc_dir.join("exe"))
            .ok()
            .and_then(|target| normalize_linux_exe_name(&target))
            .map(|name| name == exe_name)
            .unwrap_or_else(|| {
                fs::read_to_string(proc_dir.join("comm"))
                    .ok()
                    .is_some_and(|comm| comm.trim() == exe_name)
            });
        if !name_matches {
            continue;
        }
        if let Ok(stat) = fs::read_to_string(proc_dir.join("stat")) {
            if let Some(after) = stat.rsplit_once(')').map(|(_, rest)| rest.trim_start()) {
                if after.starts_with('Z') {
                    continue;
                }
            }
        }
        if let Ok(cmdline) = fs::read(proc_dir.join("cmdline")) {
            let is_helper = cmdline.split(|&b| b == 0).any(|arg| {
                matches!(
                    arg,
                    b"--network-proxy-stdio"
                        | b"--ssh-proxy-stdio"
                        | b"--vault-clipboard-qa"
                        | b"--webview"
                        | b"--network-webview"
                        | b"--tray-helper"
                )
            });
            if is_helper {
                continue;
            }
        }
        return true;
    }
    false
}

#[cfg(not(any(windows, target_os = "linux")))]
fn has_peer_process_in_os() -> bool {
    false
}


