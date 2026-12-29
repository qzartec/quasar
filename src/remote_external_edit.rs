use crate::open_policy::{self, OpenDecision};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub const DEFAULT_SETTLE_MS: u64 = 500;
pub const BACKGROUND_POLL_INTERVAL_MS: u64 = 250;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileStamp {
    pub size: u64,
    pub mtime: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncConflict {
    None,
    RemoteChanged {
        expected_size: u64,
        expected_mtime: Option<u32>,
        actual_size: u64,
        actual_mtime: Option<u32>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteCheckState {
    Matches(FileStamp),
    Modified(FileStamp),
    Missing,
    CheckFailed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LaunchOutcome {
    OpenedWithSystemApp,
    OpenedWithSafeTextEditor(PathBuf),
    Blocked(&'static str),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UploadCandidate {
    pub remote_path: String,
    pub local_path: PathBuf,
    pub sha256: [u8; 32],
    pub local_size: u64,
}

#[derive(Clone, Debug)]
pub struct ExternalEditTracker {
    remote_path: String,
    local_path: PathBuf,
    settle_ms: u64,
    last_sha256: [u8; 32],
    pending_sha256: Option<[u8; 32]>,
    pending_since: Option<Instant>,
    remote_stamp: FileStamp,
}

pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(data);
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

pub fn sha256_file_with_size(path: &Path) -> io::Result<([u8; 32], u64)> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 16 * 1024];
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    Ok((out, total))
}

pub fn sha256_file(path: &Path) -> io::Result<[u8; 32]> {
    sha256_file_with_size(path).map(|(hash, _)| hash)
}

pub(crate) fn sanitize_temp_filename(name: &str) -> String {
    let base = name
        .rsplit(|c| c == '/' || c == '\\')
        .next()
        .unwrap_or(name);
    let cleaned: String = base
        .chars()
        .filter(|&c| {
            !matches!(c, '\0' | '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
                && !c.is_control()
        })
        .collect();
    let trimmed = cleaned.trim_matches(|c: char| c == '.' || c.is_ascii_whitespace());
    if trimmed.is_empty() || matches!(trimmed, "." | "..") {
        "remote_file".to_owned()
    } else {
        trimmed.to_owned()
    }
}

pub fn write_private_temp_file(
    dir: &Path,
    remote_filename: &str,
    contents: &[u8],
) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    let safe_name = sanitize_temp_filename(remote_filename);
    let target = dir.join(safe_name);
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&target)?;
    file.write_all(contents)?;
    file.sync_all()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&target, fs::Permissions::from_mode(0o600))?;
    }
    Ok(target)
}

pub fn launch_remote_temp_file(
    remote_filename: &str,
    local_temp_path: &Path,
) -> Result<LaunchOutcome, String> {
    match open_policy::decide_remote_open(remote_filename, local_temp_path) {
        OpenDecision::Block(reason) => Ok(LaunchOutcome::Blocked(reason)),
        OpenDecision::RedirectToSafeTextEditor(editor_path) => {
            if editor_path.to_string_lossy().starts_with("builtin://") {
                return Ok(LaunchOutcome::OpenedWithSafeTextEditor(editor_path));
            }
            Command::new(&editor_path)
                .arg(local_temp_path)
                .spawn()
                .map_err(|e| e.to_string())?;
            Ok(LaunchOutcome::OpenedWithSafeTextEditor(editor_path))
        }
        OpenDecision::AllowSystemApp => {
            open::that_detached(local_temp_path).map_err(|e| e.to_string())?;
            Ok(LaunchOutcome::OpenedWithSystemApp)
        }
    }
}

pub fn check_remote_conflict(expected: FileStamp, actual: FileStamp) -> SyncConflict {
    if expected.size != actual.size || expected.mtime != actual.mtime {
        SyncConflict::RemoteChanged {
            expected_size: expected.size,
            expected_mtime: expected.mtime,
            actual_size: actual.size,
            actual_mtime: actual.mtime,
        }
    } else {
        SyncConflict::None
    }
}

fn normalize_remote_path(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() && path.starts_with('/') {
        "/"
    } else {
        trimmed
    }
}

pub fn classify_remote_listing(
    expected: FileStamp,
    remote_path: &str,
    entries: &[crate::sftp::Entry],
) -> RemoteCheckState {
    let target = normalize_remote_path(remote_path);
    let Some(entry) = entries
        .iter()
        .find(|entry| normalize_remote_path(&entry.path) == target)
    else {
        return RemoteCheckState::Missing;
    };
    if !entry.regular {
        return RemoteCheckState::CheckFailed;
    }
    let Some(size) = entry.size else {
        return RemoteCheckState::CheckFailed;
    };
    let actual = FileStamp {
        size,
        mtime: entry.modified.and_then(|m| u32::try_from(m).ok()),
    };
    if check_remote_conflict(expected, actual) == SyncConflict::None {
        RemoteCheckState::Matches(actual)
    } else {
        RemoteCheckState::Modified(actual)
    }
}

impl ExternalEditTracker {
    pub fn new(
        remote_path: impl Into<String>,
        local_path: PathBuf,
        initial_sha256: [u8; 32],
        remote_stamp: FileStamp,
    ) -> Self {
        Self {
            remote_path: remote_path.into(),
            local_path,
            settle_ms: DEFAULT_SETTLE_MS,
            last_sha256: initial_sha256,
            pending_sha256: None,
            pending_since: None,
            remote_stamp,
        }
    }

    

    

    pub fn remote_path(&self) -> &str {
        &self.remote_path
    }

    #[allow(dead_code)]
    pub fn remote_stamp(&self) -> FileStamp {
        self.remote_stamp
    }

    #[allow(dead_code)]
    pub fn check_conflict(&self, actual_remote: FileStamp) -> SyncConflict {
        check_remote_conflict(self.remote_stamp, actual_remote)
    }

    pub fn poll_at(&mut self, now: Instant) -> io::Result<Option<UploadCandidate>> {
        let (current_hash, current_size) = match sha256_file_with_size(&self.local_path) {
            Ok(h) => h,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Ok(None);
            }
            Err(err) => return Err(err),
        };
        if current_hash == self.last_sha256 {
            self.pending_sha256 = None;
            self.pending_since = None;
            return Ok(None);
        }
        if self.pending_sha256 == Some(current_hash) {
            if let Some(since) = self.pending_since {
                if now.saturating_duration_since(since) >= Duration::from_millis(self.settle_ms) {
                    return Ok(Some(UploadCandidate {
                        remote_path: self.remote_path.clone(),
                        local_path: self.local_path.clone(),
                        sha256: current_hash,
                        local_size: current_size,
                    }));
                }
            }
            return Ok(None);
        }
        self.pending_sha256 = Some(current_hash);
        self.pending_since = Some(now);
        Ok(None)
    }

    pub fn mark_uploaded(&mut self, uploaded_sha256: [u8; 32], new_remote_stamp: FileStamp) {
        self.last_sha256 = uploaded_sha256;
        self.remote_stamp = new_remote_stamp;
        self.pending_sha256 = None;
        self.pending_since = None;
    }

    
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExternalEditWorkerEvent {
    ReadyToUpload {
        id: u64,
        candidate: UploadCandidate,
    },
    Error {
        error: String,
    },
}

enum WatcherCmd {
    Add {
        id: u64,
        tracker: ExternalEditTracker,
    },
    Remove(u64),
    MarkUploaded {
        id: u64,
        sha256: [u8; 32],
        new_stamp: FileStamp,
    },
    ResetEmitted(u64),
    Shutdown,
}

pub struct BackgroundEditWatcher {
    cmd_tx: Sender<WatcherCmd>,
    event_rx: Receiver<ExternalEditWorkerEvent>,
    worker: Option<JoinHandle<()>>,
}

impl Default for BackgroundEditWatcher {
    fn default() -> Self {
        Self::new()
    }
}

impl BackgroundEditWatcher {
    pub fn new() -> Self {
        Self::with_poll_interval(Duration::from_millis(BACKGROUND_POLL_INTERVAL_MS))
    }

    pub fn with_poll_interval(poll_interval: Duration) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<WatcherCmd>();
        let (event_tx, event_rx) = mpsc::channel::<ExternalEditWorkerEvent>();
        let worker = thread::Builder::new()
            .name("quasar-external-edit-watch".to_owned())
            .spawn(move || {
                let mut trackers: HashMap<u64, ExternalEditTracker> = HashMap::new();
                let mut emitted: HashMap<u64, [u8; 32]> = HashMap::new();
                loop {
                    let cmd = if trackers.is_empty() {
                        match cmd_rx.recv() {
                            Ok(c) => Some(c),
                            Err(_) => break,
                        }
                    } else {
                        match cmd_rx.recv_timeout(poll_interval) {
                            Ok(c) => Some(c),
                            Err(RecvTimeoutError::Timeout) => None,
                            Err(RecvTimeoutError::Disconnected) => break,
                        }
                    };
                    if let Some(first_cmd) = cmd {
                        let mut shutdown = false;
                        let mut pending_cmds = vec![first_cmd];
                        while let Ok(more) = cmd_rx.try_recv() {
                            pending_cmds.push(more);
                        }
                        for c in pending_cmds {
                            match c {
                                WatcherCmd::Add { id, tracker } => {
                                    emitted.remove(&id);
                                    trackers.insert(id, tracker);
                                }
                                WatcherCmd::Remove(id) => {
                                    trackers.remove(&id);
                                    emitted.remove(&id);
                                }
                                WatcherCmd::MarkUploaded {
                                    id,
                                    sha256,
                                    new_stamp,
                                } => {
                                    if let Some(tracker) = trackers.get_mut(&id) {
                                        tracker.mark_uploaded(sha256, new_stamp);
                                    }
                                    emitted.remove(&id);
                                }
                                WatcherCmd::ResetEmitted(id) => {
                                    emitted.remove(&id);
                                }
                                WatcherCmd::Shutdown => {
                                    shutdown = true;
                                }
                            }
                        }
                        if shutdown {
                            break;
                        }
                    }
                    let now = Instant::now();
                    for (&id, tracker) in trackers.iter_mut() {
                        match tracker.poll_at(now) {
                            Ok(Some(candidate)) => {
                                if emitted.get(&id).copied() != Some(candidate.sha256) {
                                    emitted.insert(id, candidate.sha256);
                                    if event_tx
                                        .send(ExternalEditWorkerEvent::ReadyToUpload {
                                            id,
                                            candidate,
                                        })
                                        .is_ok()
                                    {
                                        crate::ui_widgets::wake_ui();
                                    }
                                }
                            }
                            Ok(None) => {}
                            Err(err) => {
                                let _ = event_tx.send(ExternalEditWorkerEvent::Error {
                                    error: format!("{}: {err}", tracker.remote_path()),
                                });
                                crate::ui_widgets::wake_ui();
                            }
                        }
                    }
                }
            })
            .ok();
        Self {
            cmd_tx,
            event_rx,
            worker,
        }
    }

    pub fn add_tracker(&self, id: u64, tracker: ExternalEditTracker) {
        let _ = self.cmd_tx.send(WatcherCmd::Add { id, tracker });
    }

    pub fn remove_tracker(&self, id: u64) {
        let _ = self.cmd_tx.send(WatcherCmd::Remove(id));
    }

    pub fn mark_uploaded(&self, id: u64, sha256: [u8; 32], new_stamp: FileStamp) {
        let _ = self.cmd_tx.send(WatcherCmd::MarkUploaded {
            id,
            sha256,
            new_stamp,
        });
    }

    pub fn reset_emitted(&self, id: u64) {
        let _ = self.cmd_tx.send(WatcherCmd::ResetEmitted(id));
    }

    pub fn poll_events(&self) -> Vec<ExternalEditWorkerEvent> {
        let mut out = Vec::new();
        loop {
            match self.event_rx.try_recv() {
                Ok(ev) => out.push(ev),
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            }
        }
        out
    }
}

impl Drop for BackgroundEditWatcher {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(WatcherCmd::Shutdown);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

pub fn spawn_launch_temp_file(
    remote_filename: String,
    local_temp_path: PathBuf,
) -> Receiver<Result<LaunchOutcome, String>> {
    let (tx, rx) = mpsc::channel();
    let _ = thread::Builder::new()
        .name("quasar-external-edit-launch".to_owned())
        .spawn(move || {
            let res = launch_remote_temp_file(&remote_filename, &local_temp_path);
            let _ = tx.send(res);
            crate::ui_widgets::wake_ui();
        });
    rx
}


