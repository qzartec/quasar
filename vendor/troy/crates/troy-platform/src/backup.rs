//! Bulletproof asynchronous Backup (Copy & ZIP) and multi-task queue engine
//! with checkpoint persistence, mid-job error recovery (Retry / Skip / Pause / Resume),
//! free-space verification, and live per-file + aggregate ETA tracking.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use troy_model::{CollectorEntry, DriveMediaType};
use troy_scanner::{DeviceProbe, OsDeviceProbe, ScanScheduler};

use crate::deletion::{DeleteBatchReport, DeleteMode, TrashProvider};
use crate::safety::SystemPathsPolicy;
use crate::storage_ops::{ServerSideTransferOutcome, StorageOpsBackend};
use crate::zip_writer::{StreamingZipWriter, ZipCompressionLevel, ZipStreamWriter};

/// Backup mode chosen in the Backup dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum BackupMode {
    /// Copy files and folders into a named subdirectory.
    #[default]
    Copy,
    /// Archive files and folders into a `.zip` file with selectable compression.
    Zip(ZipCompressionLevel),
}

/// Request parameters for starting a new backup job.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupRequest {
    pub destination_dir: PathBuf,
    pub target_name: String,
    pub mode: BackupMode,
    pub sources: Vec<BackupSourceItem>,
    /// When `true`, permanently deletes the original source items ONLY after
    /// the entire backup (copy or ZIP archive) completes with zero skipped/failed files.
    #[serde(default)]
    pub delete_originals_after: bool,
}

/// Single top-level source item captured from the Collector when scheduling a backup.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupSourceItem {
    pub path: PathBuf,
    pub name: String,
    pub allocated_bytes: u64,
    pub is_dir: bool,
}

impl From<&CollectorEntry> for BackupSourceItem {
    fn from(entry: &CollectorEntry) -> Self {
        Self {
            path: entry.path.clone(),
            name: entry.name.clone(),
            allocated_bytes: entry.allocated_bytes,
            is_dir: entry.is_dir,
        }
    }
}

/// Result of validating a [`BackupRequest`] (free space, path legality, recursion check).
#[derive(Debug, Clone)]
pub struct BackupValidation {
    pub resolved_target_path: PathBuf,
    pub required_bytes: u64,
    pub available_bytes: Option<u64>,
    pub has_enough_space: bool,
    pub deficit_bytes: u64,
    pub error: Option<String>,
    pub warning: Option<String>,
}

/// Rich, actionable error report surfaced when a file fails during backup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupErrorDetail {
    pub path: PathBuf,
    pub os_code: Option<i32>,
    pub summary: String,
    pub remediation: String,
}

/// Lifecycle state of a single queued or running task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskStatus {
    Queued,
    Preparing,
    Running,
    Paused,
    PausedWithError(BackupErrorDetail),
    Completed,
    CompletedWithSkipped { skipped: usize },
    Cancelled,
}

impl TaskStatus {
    #[must_use]
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            Self::Completed | Self::CompletedWithSkipped { .. } | Self::Cancelled
        )
    }

    #[must_use]
    pub fn is_active_or_queued(&self) -> bool {
        !self.is_terminal()
    }
}

/// High-level category of a background task in the queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskKindSummary {
    BackupCopy { target_path: PathBuf },
    BackupZip {
        target_path: PathBuf,
        compression: ZipCompressionLevel,
    },
    Delete { item_count: usize },
}

/// Live UI-facing progress snapshot for a single task.
#[derive(Debug, Clone)]
pub struct TaskProgressSnapshot {
    pub id: u64,
    pub title: String,
    /// Optional source/protocol scope label (e.g. `"SSH prod-01"`, `"S3 backups"`) displayed for remote tasks.
    pub source_scope: Option<String>,
    pub kind: TaskKindSummary,
    pub status: TaskStatus,
    pub total_bytes: u64,
    pub completed_bytes: u64,
    /// Total bytes buffered/read into RAM ahead of disk writes in RAM-batch mode.
    pub buffered_bytes: u64,
    /// `true` while adaptive RAM-batched read-then-write mode is active (wide bar = read, blue bar = write).
    pub ram_batch_active: bool,
    pub total_files: usize,
    pub completed_files: usize,
    pub skipped_files: usize,
    pub current_file_name: String,
    pub current_file_bytes: u64,
    pub current_file_total: u64,
    pub speed_bytes_per_sec: f64,
    pub eta_secs: Option<f64>,
}

impl TaskProgressSnapshot {
    /// Overall committed/written task progress in `[0.0, 1.0]`.
    #[must_use]
    pub fn overall_fraction(&self) -> f32 {
        if self.status == TaskStatus::Completed
            || matches!(self.status, TaskStatus::CompletedWithSkipped { .. })
        {
            return 1.0;
        }
        if self.total_bytes > 0 {
            (self.completed_bytes as f64 / self.total_bytes as f64).clamp(0.0, 1.0) as f32
        } else if self.total_files > 0 {
            (self.completed_files as f64 / self.total_files as f64).clamp(0.0, 1.0) as f32
        } else {
            0.0
        }
    }

    /// Buffered/read-ahead progress in `[0.0, 1.0]` for RAM-batch mode (always `>= overall_fraction()`).
    #[must_use]
    pub fn buffered_fraction(&self) -> f32 {
        if self.status == TaskStatus::Completed
            || matches!(self.status, TaskStatus::CompletedWithSkipped { .. })
        {
            return 1.0;
        }
        if self.total_bytes > 0 {
            let eff = self.buffered_bytes.max(self.completed_bytes);
            (eff as f64 / self.total_bytes as f64).clamp(0.0, 1.0) as f32
        } else {
            self.overall_fraction()
        }
    }

    /// Current file progress in `[0.0, 1.0]`.
    #[must_use]
    pub fn current_file_fraction(&self) -> f32 {
        if self.current_file_total > 0 {
            (self.current_file_bytes as f64 / self.current_file_total as f64).clamp(0.0, 1.0) as f32
        } else {
            0.0
        }
    }
}

/// Aggregate progress across all active and queued tasks.
#[derive(Debug, Clone, Default)]
pub struct AggregateTaskProgress {
    pub active_count: usize,
    pub queued_count: usize,
    pub errored_count: usize,
    pub total_bytes: u64,
    pub completed_bytes: u64,
    pub remaining_bytes: u64,
    pub speed_bytes_per_sec: f64,
    pub eta_secs: Option<f64>,
}

impl AggregateTaskProgress {
    #[must_use]
    pub fn overall_fraction(&self) -> f32 {
        if self.total_bytes > 0 {
            (self.completed_bytes as f64 / self.total_bytes as f64).clamp(0.0, 1.0) as f32
        } else {
            0.0
        }
    }
}

/// Combined snapshot of the entire task queue for UI rendering.
#[derive(Debug, Clone, Default)]
pub struct TaskQueueSnapshot {
    pub tasks: Vec<TaskProgressSnapshot>,
    pub aggregate: AggregateTaskProgress,
}

impl TaskQueueSnapshot {
    #[must_use]
    pub fn has_any(&self) -> bool {
        !self.tasks.is_empty()
    }

    #[must_use]
    pub fn has_running(&self) -> bool {
        self.tasks.iter().any(|t| {
            matches!(
                t.status,
                TaskStatus::Queued | TaskStatus::Preparing | TaskStatus::Running
            )
        })
    }
}

/// Per-file checkpoint status stored on disk for crash/error resumption.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileCheckpointState {
    Pending,
    Completed,
    Skipped,
}

/// Single file entry in a persisted backup manifest.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupManifestFile {
    pub source_path: PathBuf,
    pub relative_path: PathBuf,
    pub expected_bytes: u64,
    pub state: FileCheckpointState,
}

/// Persistent checkpoint journal enabling safe resume after interruption or error.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupCheckpoint {
    pub job_id: u64,
    pub mode: BackupMode,
    pub destination_path: PathBuf,
    pub total_bytes: u64,
    pub files: Vec<BackupManifestFile>,
}

impl BackupCheckpoint {
    /// Atomically writes this checkpoint JSON to `path`.
    pub fn save_atomic(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        let data = serde_json::to_vec(self)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let mut f = File::create(&tmp)?;
        f.write_all(&data)?;
        drop(f);
        if path.exists() {
            let _ = fs::remove_file(path);
        }
        fs::rename(&tmp, path)
    }

    /// Loads a checkpoint from `path`.
    pub fn load(path: &Path) -> io::Result<Self> {
        let data = fs::read(path)?;
        serde_json::from_slice(&data).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }
}

/// Queries available free bytes on the volume containing `path` (or its nearest existing ancestor).
pub fn query_available_space(path: &Path) -> Result<u64, String> {
    let mut probe = path.to_path_buf();
    while !probe.exists() {
        if !probe.pop() {
            break;
        }
    }
    if !probe.exists() {
        return Err(format!(
            "Destination path does not exist: {}",
            path.display()
        ));
    }

    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

        let wide: Vec<u16> = probe
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut free_avail = 0u64;
        let mut total = 0u64;
        let mut total_free = 0u64;
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut free_avail,
                &mut total,
                &mut total_free,
            )
        };
        if ok == 0 {
            let err = io::Error::last_os_error();
            return Err(format!(
                "Unable to check free space on {}: {err}",
                probe.display()
            ));
        }
        Ok(free_avail)
    }

    #[cfg(unix)]
    {
        let stat = rustix::fs::statvfs(&probe)
            .map_err(|e| format!("Unable to check free space on {}: {e}", probe.display()))?;
        Ok(stat.f_bavail.saturating_mul(stat.f_frsize))
    }

    #[cfg(not(any(windows, unix)))]
    {
        Err("Free space check is not supported on this platform".to_string())
    }
}

/// Resolves the final target path for `req` purely in memory without touching the filesystem,
/// preserving POSIX `/` separators for POSIX/URI remote destinations even on Windows.
#[must_use]
pub fn resolve_backup_target_path(req: &BackupRequest) -> PathBuf {
    resolve_backup_target_path_for_kind(req, troy_model::SourceKind::Folder)
}

/// Resolves the final target path for `req` using `source_kind` to preserve POSIX `/`
/// separators for remote destinations (including bare S3 prefixes) while keeping native
/// separators for Windows local/UNC paths.
#[must_use]
pub fn resolve_backup_target_path_for_kind(
    req: &BackupRequest,
    source_kind: troy_model::SourceKind,
) -> PathBuf {
    let clean_name = req.target_name.trim();
    let final_name = match req.mode {
        BackupMode::Copy => clean_name.to_string(),
        BackupMode::Zip(_) => {
            if clean_name.to_ascii_lowercase().ends_with(".zip") {
                clean_name.to_string()
            } else if clean_name.is_empty() {
                String::new()
            } else {
                format!("{clean_name}.zip")
            }
        }
    };
    troy_model::join_path_preserving_style(&req.destination_dir, &final_name, source_kind)
}

/// Validates a [`BackupRequest`] purely in memory using pre-probed disk information
/// (`dest_is_dir`, `available_bytes`, `target_exists`), assuming source and destination
/// reside on the same filesystem/endpoint.
///
/// For cross-endpoint backups (e.g. remote SSH/SFTP/FTP/S3 source -> local destination),
/// use [`validate_backup_request_with_endpoint_info`] with `same_endpoint = false`.
#[must_use]
pub fn validate_backup_request_with_disk_info(
    req: &BackupRequest,
    dest_is_dir: Option<bool>,
    available_bytes: Option<u64>,
    target_exists: bool,
) -> BackupValidation {
    validate_backup_request_with_endpoint_info(
        req,
        dest_is_dir,
        available_bytes,
        target_exists,
        true,
    )
}

/// Validates a [`BackupRequest`] purely in memory using pre-probed disk information
/// (`dest_is_dir`, `available_bytes`, `target_exists`), avoiding blocking filesystem
/// syscalls on the UI thread.
///
/// When `same_endpoint` is `true`, rejects destinations inside any source directory
/// to prevent infinite recursion. Set `same_endpoint = false` when source and
/// destination live on different hosts/endpoints (e.g. remote SSH `/` or `/home/...`
/// backed up to local Linux `/home/user/Backups`) so unrelated paths with matching
/// POSIX prefixes are never falsely flagged as recursive.
///
/// When `dest_is_dir` is `None`, the disk probe is still pending in the background.
#[must_use]
pub fn validate_backup_request_with_endpoint_info(
    req: &BackupRequest,
    dest_is_dir: Option<bool>,
    available_bytes: Option<u64>,
    target_exists: bool,
    same_endpoint: bool,
) -> BackupValidation {
    let required_bytes: u64 = req
        .sources
        .iter()
        .map(|s| s.allocated_bytes)
        .fold(0u64, u64::saturating_add);

    let clean_name = req.target_name.trim();
    let final_name = match req.mode {
        BackupMode::Copy => clean_name.to_string(),
        BackupMode::Zip(_) => {
            if clean_name.to_ascii_lowercase().ends_with(".zip") {
                clean_name.to_string()
            } else if clean_name.is_empty() {
                String::new()
            } else {
                format!("{clean_name}.zip")
            }
        }
    };
    let resolved_target_path = resolve_backup_target_path(req);

    let mut error = None;
    let mut warning = None;

    if req.sources.is_empty() {
        error = Some("No items staged for backup.".to_string());
    } else if req.destination_dir.as_os_str().is_empty() {
        error = Some("Please select a destination directory.".to_string());
    } else if dest_is_dir == Some(false) {
        error = Some(format!(
            "Destination directory does not exist: {}",
            req.destination_dir.display()
        ));
    } else if final_name.is_empty() {
        error = Some(match req.mode {
            BackupMode::Copy => "Please enter a destination folder name.".to_string(),
            BackupMode::Zip(_) => "Please enter an archive filename.".to_string(),
        });
    } else if has_invalid_filename_chars(&final_name) {
        error = Some(
            "Target name contains invalid characters (< > : \" / \\ | ? *).".to_string(),
        );
    } else if same_endpoint && is_target_inside_any_source(&resolved_target_path, &req.sources) {
        error = Some(
            "Destination cannot be inside one of the folders being backed up (would cause infinite recursion)."
                .to_string(),
        );
    }

    let (has_enough_space, deficit_bytes) = match available_bytes {
        Some(avail) => {
            if avail >= required_bytes {
                (true, 0)
            } else {
                (false, required_bytes.saturating_sub(avail))
            }
        }
        None => (false, 0),
    };

    if error.is_none() && dest_is_dir == Some(true) {
        match available_bytes {
            None if crate::network::extract_unc_share_root(&req.destination_dir).is_some() => {
                warning = Some(
                    "Free space could not be queried from this network share — backup will pause safely if disk space runs out."
                        .to_string(),
                );
            }
            None => {
                error = Some("Could not determine free space on the destination drive.".to_string());
            }
            Some(_) if !has_enough_space => match req.mode {
                BackupMode::Copy => {
                    error = Some(format!(
                        "Not enough free space on destination drive (short by {}). Free up space or choose another drive.",
                        troy_model::format_size(deficit_bytes, troy_model::SizeUnit::Si)
                    ));
                }
                BackupMode::Zip(ZipCompressionLevel::None) => {
                    error = Some(format!(
                        "Not enough free space for uncompressed ZIP (short by {}).",
                        troy_model::format_size(deficit_bytes, troy_model::SizeUnit::Si)
                    ));
                }
                BackupMode::Zip(_) => {
                    warning = Some(format!(
                        "Destination has less free space than the uncompressed source size (short by {}). Compressed ZIP may fit, or may pause if disk fills up.",
                        troy_model::format_size(deficit_bytes, troy_model::SizeUnit::Si)
                    ));
                }
            },
            _ => {}
        }
    }

    if error.is_none() && dest_is_dir == Some(true) && target_exists {
        let note = match req.mode {
            BackupMode::Copy => "Target folder already exists — existing matching files will be verified/resumed, others copied.",
            BackupMode::Zip(_) => "Target archive already exists — it will be replaced only after the new archive finishes safely.",
        };
        if warning.is_none() {
            warning = Some(note.to_string());
        }
    }

    BackupValidation {
        resolved_target_path,
        required_bytes,
        available_bytes,
        has_enough_space,
        deficit_bytes,
        error,
        warning,
    }
}

/// Validates a [`BackupRequest`] before confirmation: checks name legality,
/// self-recursion, destination existence, and available disk space.
#[must_use]
pub fn validate_backup_request(req: &BackupRequest) -> BackupValidation {
    let resolved = resolve_backup_target_path(req);
    let dest_is_dir = if req.destination_dir.as_os_str().is_empty() {
        false
    } else {
        req.destination_dir.exists() && req.destination_dir.is_dir()
    };
    let available_bytes = if dest_is_dir {
        query_available_space(&req.destination_dir).ok()
    } else {
        None
    };
    let target_exists = dest_is_dir && resolved.exists();
    validate_backup_request_with_disk_info(req, Some(dest_is_dir), available_bytes, target_exists)
}

fn has_invalid_filename_chars(name: &str) -> bool {
    name == "."
        || name == ".."
        || name
            .chars()
            .any(|c| matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control())
}

fn is_target_inside_any_source(target: &Path, sources: &[BackupSourceItem]) -> bool {
    for src in sources {
        if src.is_dir && is_same_or_descendant(target, &src.path) {
            return true;
        }
    }
    false
}

fn is_same_or_descendant(candidate: &Path, ancestor: &Path) -> bool {
    let mut anc = ancestor.components();
    let mut cand = candidate.components();
    loop {
        match (anc.next(), cand.next()) {
            (None, _) => return true,
            (Some(a), Some(c)) if components_eq(a, c) => continue,
            _ => return false,
        }
    }
}

fn components_eq(a: Component<'_>, b: Component<'_>) -> bool {
    #[cfg(windows)]
    {
        a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

/// Returns `true` when `err` looks like a transient network/SMB hiccup worth retrying automatically.
#[must_use]
pub fn is_transient_network_io_error(err: &io::Error) -> bool {
    if matches!(
        err.raw_os_error(),
        Some(54 | 56 | 59 | 64 | 71 | 121 | 170 | 1237)
    ) {
        return true;
    }
    matches!(
        err.kind(),
        io::ErrorKind::TimedOut
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
    )
}

/// Classifies an `io::Error` into an extended user-friendly [`BackupErrorDetail`]
/// with specific OS code diagnosis and step-by-step remediation instructions.
#[must_use]
pub fn classify_io_error(path: &Path, err: &io::Error) -> BackupErrorDetail {
    let os_code = err.raw_os_error();
    let (summary, remediation) = match os_code {
        Some(32) | Some(33) => (
            format!("File is locked by another process (OS error {}): {err}", os_code.unwrap()),
            "Close the application that currently has this file open, then click Retry — or click Skip to continue with the remaining files.".to_string(),
        ),
        Some(5) => (
            format!("Access denied (OS error 5): {err}"),
            "Check file/folder permissions or run Troy Disk Auditor as Administrator, then click Retry — or click Skip to bypass this file.".to_string(),
        ),
        Some(53 | 54 | 56 | 59 | 64 | 67 | 71 | 121 | 1231) => (
            format!("Network share error (OS error {}): {err}", os_code.unwrap()),
            "Check your network/VPN connection and confirm the remote share is reachable, then click Retry to resume safely — or click Skip.".to_string(),
        ),
        Some(112) | Some(39) => (
            format!("Destination drive is full (OS error {}): {err}", os_code.unwrap()),
            "Free up space on the destination drive (already completed files are preserved), then click Retry to continue from where it stopped.".to_string(),
        ),
        Some(2) | Some(3) => (
            format!("File or folder not found (OS error {}): {err}", os_code.unwrap()),
            "Make sure the file was not moved or the drive was not disconnected, then click Retry — or click Skip to continue.".to_string(),
        ),
        Some(206) => (
            format!("Path length limit exceeded (OS error 206): {err}"),
            "Choose a shorter destination folder path or enable Windows Long Paths, then Retry.".to_string(),
        ),
        Some(123) => (
            format!("Invalid filename or path syntax (OS error 123): {err}"),
            "Verify the destination path and filename contain no illegal characters, then Retry.".to_string(),
        ),
        _ => match err.kind() {
            io::ErrorKind::PermissionDenied => (
                format!("Permission denied: {err}"),
                "Check read/write permissions or elevate privileges, then click Retry — or click Skip.".to_string(),
            ),
            io::ErrorKind::NotFound => (
                format!("Path not found: {err}"),
                "Verify source and destination drives are connected and accessible, then click Retry or Skip.".to_string(),
            ),
            io::ErrorKind::WriteZero | io::ErrorKind::Interrupted => (
                format!("Transfer interrupted: {err}"),
                "Click Retry to resume the transfer safely from the last checkpoint.".to_string(),
            ),
            _ => (
                format!("I/O error{}: {err}", os_code.map_or(String::new(), |c| format!(" (OS {c})"))),
                "Check disk health, connection, and available space, then click Retry — or click Skip to bypass this file.".to_string(),
            ),
        },
    };

    BackupErrorDetail {
        path: path.to_path_buf(),
        os_code,
        summary,
        remediation,
    }
}

/// Maximum character length (strictly `< 100`) allowed for item-named default backups
/// before falling back to `TroyBackup_{DD.MM.YYYY_HH-MM-SS}[.zip]`.
pub const MAX_NAMED_BACKUP_LEN_CHARS: usize = 100;

/// Sanitizes a single source item base name for safe cross-platform (Windows + Linux)
/// backup folder/archive naming.
fn sanitize_backup_item_name(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut pending_sep = false;
    for ch in raw.trim().chars() {
        let invalid = matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
            || ch.is_control();
        if invalid {
            if !out.is_empty() {
                pending_sep = true;
            }
        } else {
            if pending_sep {
                if !out.ends_with('_') && ch != '_' {
                    out.push('_');
                }
                pending_sep = false;
            }
            out.push(ch);
        }
    }
    let trimmed = out.trim_matches(|c: char| c.is_whitespace() || c == '.');
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        String::new()
    } else {
        trimmed.to_string()
    }
}

fn source_base_name_for_backup(item: &BackupSourceItem) -> String {
    let primary = sanitize_backup_item_name(&item.name);
    if !primary.is_empty() {
        return primary;
    }
    let raw_path = item.path.to_string_lossy();
    let trimmed = raw_path.trim_end_matches(['/', '\\']);
    let leaf = trimmed
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("");
    sanitize_backup_item_name(leaf)
}

fn format_backup_name_for_sources(
    mode: BackupMode,
    sources: &[BackupSourceItem],
    unix_secs: i64,
) -> String {
    let ts = troy_model::format_unix_timestamp(Some(unix_secs))
        .replace(' ', "_")
        .replace(':', "-");
    let suffix = match mode {
        BackupMode::Copy => "",
        BackupMode::Zip(_) => ".zip",
    };
    let fallback = format!("TroyBackup_{ts}{suffix}");
    if sources.is_empty() {
        return fallback;
    }
    let mut parts = Vec::with_capacity(sources.len());
    for src in sources {
        let clean = source_base_name_for_backup(src);
        if clean.is_empty() {
            return fallback;
        }
        parts.push(clean);
    }
    let prefix = parts.join(", ");
    let candidate = format!("{prefix}_TroyBackup_{ts}{suffix}");
    if candidate.chars().count() < MAX_NAMED_BACKUP_LEN_CHARS
        && !has_invalid_filename_chars(&candidate)
    {
        candidate
    } else {
        fallback
    }
}

/// Generates a default timestamped backup name (e.g. `TroyBackup_23.12.2026_13-07-06.zip`).
#[must_use]
pub fn default_backup_name(mode: BackupMode) -> String {
    default_backup_name_for_sources(mode, &[])
}

/// Generates a descriptive timestamped backup name based on staged `sources`:
/// - 1 item: `{Name}_TroyBackup_{DD.MM.YYYY_HH-MM-SS}[.zip]`
/// - 2+ items: `{Name1, Name2}_TroyBackup_{DD.MM.YYYY_HH-MM-SS}[.zip]`
/// - Falls back to `TroyBackup_{DD.MM.YYYY_HH-MM-SS}[.zip]` if any item has an empty
///   sanitized base name or the total length is `>= 100` characters.
#[must_use]
pub fn default_backup_name_for_sources(
    mode: BackupMode,
    sources: &[BackupSourceItem],
) -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    format_backup_name_for_sources(mode, sources, secs)
}

/// Default directory for persisted backup job checkpoints.
#[must_use]
pub fn default_checkpoint_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            return PathBuf::from(local)
                .join("TroyDiskAuditor")
                .join("backup-jobs");
        }
    }
    #[cfg(not(windows))]
    {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("troy-disk-auditor")
                .join("backup-jobs");
        }
    }
    std::env::temp_dir()
        .join("TroyDiskAuditor")
        .join("backup-jobs")
}

const CTRL_RUN: u8 = 0;
const CTRL_PAUSE: u8 = 1;
const CTRL_RETRY: u8 = 2;
const CTRL_SKIP: u8 = 3;
const CTRL_CANCEL: u8 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TaskControl {
    Run,
    Pause,
    Retry,
    Skip,
    Cancel,
}

impl TaskControl {
    const fn to_u8(self) -> u8 {
        match self {
            Self::Run => CTRL_RUN,
            Self::Pause => CTRL_PAUSE,
            Self::Retry => CTRL_RETRY,
            Self::Skip => CTRL_SKIP,
            Self::Cancel => CTRL_CANCEL,
        }
    }
}

enum QueuedJobPayload {
    Backup(BackupRequest),
    BackendBackup {
        req: BackupRequest,
        source_backend: Arc<dyn StorageOpsBackend>,
        dest_backend: Arc<dyn StorageOpsBackend>,
    },
    Delete {
        items: Vec<(PathBuf, u64)>,
        mode: DeleteMode,
        policy: Arc<dyn SystemPathsPolicy>,
        trash: Arc<dyn TrashProvider>,
    },
    BackendDelete {
        items: Vec<(PathBuf, u64)>,
        mode: DeleteMode,
        backend: Arc<dyn StorageOpsBackend>,
    },
}

struct TaskRecord {
    snapshot: TaskProgressSnapshot,
    control: TaskControl,
    control_flag: Arc<AtomicU8>,
    payload: Option<QueuedJobPayload>,
    checkpoint_path: Option<PathBuf>,
    hdd_disks: Option<Vec<String>>,
}

struct QueueInner {
    next_id: u64,
    tasks: Vec<TaskRecord>,
    pending_order: VecDeque<u64>,
    completed_deletes: Vec<DeleteBatchReport>,
    busy_hdd_disks: HashSet<String>,
    repaint_cb: Option<Arc<dyn Fn() + Send + Sync>>,
    shutdown: bool,
}

fn fire_repaint(cb: Option<Arc<dyn Fn() + Send + Sync>>) {
    if let Some(f) = cb {
        f();
    }
}

/// Thread-safe asynchronous multi-task queue managing Backup (Copy / ZIP) and Delete jobs.
pub struct TaskQueueManager {
    shared: Arc<(Mutex<QueueInner>, Condvar)>,
    shutdown_flag: Arc<AtomicBool>,
    has_completed_deletes: Arc<AtomicBool>,
    active_jobs: Arc<(Mutex<usize>, Condvar)>,
    checkpoint_dir: PathBuf,
    _worker: Option<thread::JoinHandle<()>>,
}

impl Default for TaskQueueManager {
    fn default() -> Self {
        Self::new()
    }
}

impl TaskQueueManager {
    /// Creates a new `TaskQueueManager` using the default OS checkpoint directory.
    #[must_use]
    pub fn new() -> Self {
        Self::with_checkpoint_dir(default_checkpoint_dir())
    }

    /// Creates a new `TaskQueueManager` storing checkpoints in `checkpoint_dir` (ideal for tests).
    #[must_use]
    pub fn with_checkpoint_dir(checkpoint_dir: PathBuf) -> Self {
        let shared = Arc::new((
            Mutex::new(QueueInner {
                next_id: 1,
                tasks: Vec::new(),
                pending_order: VecDeque::new(),
                completed_deletes: Vec::new(),
                busy_hdd_disks: HashSet::new(),
                repaint_cb: None,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let shutdown_flag = Arc::new(AtomicBool::new(false));
        let has_completed_deletes = Arc::new(AtomicBool::new(false));
        let active_jobs = Arc::new((Mutex::new(0usize), Condvar::new()));

        let worker_shared = Arc::clone(&shared);
        let worker_shutdown = Arc::clone(&shutdown_flag);
        let worker_has_deletes = Arc::clone(&has_completed_deletes);
        let worker_active_jobs = Arc::clone(&active_jobs);
        let worker_cp_dir = checkpoint_dir.clone();
        let handle = thread::Builder::new()
            .name("troy-task-worker".to_string())
            .spawn(move || {
                worker_loop(
                    worker_shared,
                    worker_shutdown,
                    worker_has_deletes,
                    worker_active_jobs,
                    worker_cp_dir,
                )
            })
            .ok();

        Self {
            shared,
            shutdown_flag,
            has_completed_deletes,
            active_jobs,
            checkpoint_dir,
            _worker: handle,
        }
    }

    /// Returns the checkpoint directory used by this manager.
    #[must_use]
    pub fn checkpoint_dir(&self) -> &Path {
        &self.checkpoint_dir
    }

    /// Registers a thread-safe UI wakeup callback invoked whenever task progress or status changes.
    pub fn set_repaint_callback(&self, cb: Arc<dyn Fn() + Send + Sync>) {
        let (lock, _) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        inner.repaint_cb = Some(cb);
    }

    /// Enqueues an asynchronous Backup task (Copy or ZIP) and returns its task ID.
    ///
    /// Performs zero blocking filesystem syscalls on the calling (UI) thread.
    pub fn enqueue_backup(&self, req: BackupRequest) -> u64 {
        let target_path = resolve_backup_target_path(&req);
        let total_bytes: u64 = req
            .sources
            .iter()
            .map(|s| s.allocated_bytes)
            .fold(0u64, u64::saturating_add);
        let (title, kind) = match req.mode {
            BackupMode::Copy => (
                format!("Copy -> {}", target_path.display()),
                TaskKindSummary::BackupCopy {
                    target_path: target_path.clone(),
                },
            ),
            BackupMode::Zip(level) => (
                format!("ZIP ({}) -> {}", level.label(), target_path.display()),
                TaskKindSummary::BackupZip {
                    target_path: target_path.clone(),
                    compression: level,
                },
            ),
        };

        let (lock, cv) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        let id = inner.next_id;
        inner.next_id += 1;
        let cp_path = self.checkpoint_dir.join(format!("backup-job-{id}.json"));

        inner.tasks.push(TaskRecord {
            snapshot: TaskProgressSnapshot {
                id,
                title,
                source_scope: None,
                kind,
                status: TaskStatus::Queued,
                total_bytes,
                completed_bytes: 0,
                buffered_bytes: 0,
                ram_batch_active: false,
                total_files: req.sources.len(),
                completed_files: 0,
                skipped_files: 0,
                current_file_name: "Preparing…".to_string(),
                current_file_bytes: 0,
                current_file_total: 0,
                speed_bytes_per_sec: 0.0,
                eta_secs: None,
            },
            control: TaskControl::Run,
            control_flag: Arc::new(AtomicU8::new(CTRL_RUN)),
            payload: Some(QueuedJobPayload::Backup(req)),
            checkpoint_path: Some(cp_path),
            hdd_disks: None,
        });
        inner.pending_order.push_back(id);
        let repaint = inner.repaint_cb.clone();
        cv.notify_all();
        drop(inner);
        fire_repaint(repaint);
        id
    }

    /// Enqueues an asynchronous Delete task so deletions can run in the background queue
    /// alongside backups without freezing the UI.
    pub fn enqueue_delete(
        &self,
        items: Vec<(PathBuf, u64)>,
        mode: DeleteMode,
        policy: Arc<dyn SystemPathsPolicy>,
        trash: Arc<dyn TrashProvider>,
    ) -> u64 {
        let total_bytes: u64 = items.iter().map(|(_, s)| *s).fold(0u64, u64::saturating_add);
        let item_count = items.len();
        let (lock, cv) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        let id = inner.next_id;
        inner.next_id += 1;

        inner.tasks.push(TaskRecord {
            snapshot: TaskProgressSnapshot {
                id,
                title: format!("Delete ({item_count} item(s))"),
                source_scope: None,
                kind: TaskKindSummary::Delete { item_count },
                status: TaskStatus::Queued,
                total_bytes,
                completed_bytes: 0,
                buffered_bytes: 0,
                ram_batch_active: false,
                total_files: item_count,
                completed_files: 0,
                skipped_files: 0,
                current_file_name: "Preparing…".to_string(),
                current_file_bytes: 0,
                current_file_total: 0,
                speed_bytes_per_sec: 0.0,
                eta_secs: None,
            },
            control: TaskControl::Run,
            control_flag: Arc::new(AtomicU8::new(CTRL_RUN)),
            payload: Some(QueuedJobPayload::Delete {
                items,
                mode,
                policy,
                trash,
            }),
            checkpoint_path: None,
            hdd_disks: None,
        });
        inner.pending_order.push_back(id);
        let repaint = inner.repaint_cb.clone();
        cv.notify_all();
        drop(inner);
        fire_repaint(repaint);
        id
    }

    /// Enqueues an asynchronous Backup task (Copy or Streaming ZIP64) executing against a single
    /// pluggable [`StorageOpsBackend`] (for same-endpoint remote/custom operations).
    pub fn enqueue_backup_with_backend(
        &self,
        req: BackupRequest,
        source_scope: Option<String>,
        backend: Arc<dyn StorageOpsBackend>,
    ) -> u64 {
        self.enqueue_backup_with_backends(req, source_scope, Arc::clone(&backend), backend)
    }

    /// Enqueues an asynchronous Backup task (Copy or Streaming ZIP64) bridging `source_backend`
    /// to `dest_backend` with source-scoped titles and zero local temporary files.
    pub fn enqueue_backup_with_backends(
        &self,
        req: BackupRequest,
        source_scope: Option<String>,
        source_backend: Arc<dyn StorageOpsBackend>,
        dest_backend: Arc<dyn StorageOpsBackend>,
    ) -> u64 {
        let target_path = resolve_backup_target_path(&req);
        let total_bytes: u64 = req
            .sources
            .iter()
            .map(|s| s.allocated_bytes)
            .fold(0u64, u64::saturating_add);
        let scope = source_scope
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                let lbl = source_backend.backend_label().trim();
                (!lbl.is_empty()).then(|| lbl.to_string())
            });
        let (base_title, kind) = match req.mode {
            BackupMode::Copy => (
                format!("Copy -> {}", target_path.display()),
                TaskKindSummary::BackupCopy {
                    target_path: target_path.clone(),
                },
            ),
            BackupMode::Zip(level) => (
                format!("ZIP ({}) -> {}", level.label(), target_path.display()),
                TaskKindSummary::BackupZip {
                    target_path: target_path.clone(),
                    compression: level,
                },
            ),
        };
        let title = match &scope {
            Some(sc) => format!("[{sc}] {base_title}"),
            None => base_title,
        };

        let (lock, cv) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        let id = inner.next_id;
        inner.next_id += 1;

        inner.tasks.push(TaskRecord {
            snapshot: TaskProgressSnapshot {
                id,
                title,
                source_scope: scope,
                kind,
                status: TaskStatus::Queued,
                total_bytes,
                completed_bytes: 0,
                buffered_bytes: 0,
                ram_batch_active: false,
                total_files: req.sources.len(),
                completed_files: 0,
                skipped_files: 0,
                current_file_name: "Preparing…".to_string(),
                current_file_bytes: 0,
                current_file_total: 0,
                speed_bytes_per_sec: 0.0,
                eta_secs: None,
            },
            control: TaskControl::Run,
            control_flag: Arc::new(AtomicU8::new(CTRL_RUN)),
            payload: Some(QueuedJobPayload::BackendBackup {
                req,
                source_backend,
                dest_backend,
            }),
            checkpoint_path: None,
            hdd_disks: Some(Vec::new()),
        });
        inner.pending_order.push_back(id);
        let repaint = inner.repaint_cb.clone();
        cv.notify_all();
        drop(inner);
        fire_repaint(repaint);
        id
    }

    /// Enqueues an asynchronous Delete task executing against a pluggable [`StorageOpsBackend`].
    pub fn enqueue_delete_with_backend(
        &self,
        items: Vec<(PathBuf, u64)>,
        mode: DeleteMode,
        source_scope: Option<String>,
        backend: Arc<dyn StorageOpsBackend>,
    ) -> u64 {
        let total_bytes: u64 = items.iter().map(|(_, s)| *s).fold(0u64, u64::saturating_add);
        let item_count = items.len();
        let scope = source_scope
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                let lbl = backend.backend_label().trim();
                (!lbl.is_empty()).then(|| lbl.to_string())
            });
        let base_title = format!("Delete ({item_count} item(s))");
        let title = match &scope {
            Some(sc) => format!("[{sc}] {base_title}"),
            None => base_title,
        };

        let (lock, cv) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        let id = inner.next_id;
        inner.next_id += 1;

        inner.tasks.push(TaskRecord {
            snapshot: TaskProgressSnapshot {
                id,
                title,
                source_scope: scope,
                kind: TaskKindSummary::Delete { item_count },
                status: TaskStatus::Queued,
                total_bytes,
                completed_bytes: 0,
                buffered_bytes: 0,
                ram_batch_active: false,
                total_files: item_count,
                completed_files: 0,
                skipped_files: 0,
                current_file_name: "Preparing…".to_string(),
                current_file_bytes: 0,
                current_file_total: 0,
                speed_bytes_per_sec: 0.0,
                eta_secs: None,
            },
            control: TaskControl::Run,
            control_flag: Arc::new(AtomicU8::new(CTRL_RUN)),
            payload: Some(QueuedJobPayload::BackendDelete {
                items,
                mode,
                backend,
            }),
            checkpoint_path: None,
            hdd_disks: Some(Vec::new()),
        });
        inner.pending_order.push_back(id);
        let repaint = inner.repaint_cb.clone();
        cv.notify_all();
        drop(inner);
        fire_repaint(repaint);
        id
    }

    /// Pauses a running or queued task.
    pub fn pause_task(&self, id: u64) {
        self.set_control(id, TaskControl::Pause);
    }

    /// Resumes a paused task.
    pub fn resume_task(&self, id: u64) {
        self.set_control(id, TaskControl::Run);
    }

    /// Retries a task paused on an error.
    pub fn retry_task(&self, id: u64) {
        self.set_control(id, TaskControl::Retry);
    }

    /// Skips the currently failing file and continues the task.
    pub fn skip_failed_file(&self, id: u64) {
        self.set_control(id, TaskControl::Skip);
    }

    /// Cancels a queued, running, or paused task cleanly.
    pub fn cancel_task(&self, id: u64) {
        let (lock, cv) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut cp_to_clean = None;
        if let Some(rec) = inner.tasks.iter_mut().find(|t| t.snapshot.id == id) {
            rec.control = TaskControl::Cancel;
            rec.control_flag.store(CTRL_CANCEL, Ordering::Release);
            if rec.snapshot.status == TaskStatus::Queued {
                rec.snapshot.status = TaskStatus::Cancelled;
                rec.snapshot.current_file_name = "Removed from queue".to_string();
                rec.payload = None;
                cp_to_clean = rec.checkpoint_path.clone();
            } else if !rec.snapshot.status.is_terminal() {
                rec.snapshot.current_file_name =
                    "Cancelling & cleaning up destination…".to_string();
                rec.snapshot.speed_bytes_per_sec = 0.0;
                rec.snapshot.eta_secs = None;
            }
        }
        inner.pending_order.retain(|&pid| pid != id);
        let repaint = inner.repaint_cb.clone();
        cv.notify_all();
        drop(inner);
        cleanup_checkpoint_files(cp_to_clean.as_deref());
        fire_repaint(repaint);
    }

    /// Pauses all active/queued tasks that are not already paused and returns their IDs
    /// so they can be resumed if the user declines a "Cancel All" confirmation.
    #[must_use]
    pub fn pause_all_active(&self) -> Vec<u64> {
        let (lock, cv) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut paused_ids = Vec::new();
        for rec in &mut inner.tasks {
            if rec.snapshot.status.is_active_or_queued()
                && rec.control != TaskControl::Pause
                && rec.control != TaskControl::Cancel
                && !matches!(rec.snapshot.status, TaskStatus::PausedWithError(_))
            {
                rec.control = TaskControl::Pause;
                rec.control_flag.store(CTRL_PAUSE, Ordering::Release);
                paused_ids.push(rec.snapshot.id);
            }
        }
        let repaint = inner.repaint_cb.clone();
        cv.notify_all();
        drop(inner);
        fire_repaint(repaint);
        paused_ids
    }

    /// Resumes tasks previously paused by [`TaskQueueManager::pause_all_active`].
    pub fn resume_tasks(&self, ids: &[u64]) {
        if ids.is_empty() {
            return;
        }
        let (lock, cv) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        for rec in &mut inner.tasks {
            if ids.contains(&rec.snapshot.id)
                && rec.control == TaskControl::Pause
                && !matches!(rec.snapshot.status, TaskStatus::PausedWithError(_))
            {
                rec.control = TaskControl::Run;
                rec.control_flag.store(CTRL_RUN, Ordering::Release);
            }
        }
        let repaint = inner.repaint_cb.clone();
        cv.notify_all();
        drop(inner);
        fire_repaint(repaint);
    }

    /// Cancels all active, queued, and paused tasks cleanly.
    pub fn cancel_all_active(&self) {
        let (lock, cv) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut cps_to_clean = Vec::new();
        for rec in &mut inner.tasks {
            if rec.snapshot.status.is_active_or_queued() {
                rec.control = TaskControl::Cancel;
                rec.control_flag.store(CTRL_CANCEL, Ordering::Release);
                if rec.snapshot.status == TaskStatus::Queued {
                    rec.snapshot.status = TaskStatus::Cancelled;
                    rec.snapshot.current_file_name = "Removed from queue".to_string();
                    rec.payload = None;
                    if let Some(ref cp) = rec.checkpoint_path {
                        cps_to_clean.push(cp.clone());
                    }
                } else {
                    rec.snapshot.current_file_name =
                        "Cancelling & cleaning up destination…".to_string();
                    rec.snapshot.speed_bytes_per_sec = 0.0;
                    rec.snapshot.eta_secs = None;
                }
            }
        }
        inner.pending_order.clear();
        let repaint = inner.repaint_cb.clone();
        cv.notify_all();
        drop(inner);
        for cp in &cps_to_clean {
            cleanup_checkpoint_files(Some(cp));
        }
        fire_repaint(repaint);
    }

    /// Removes a completed/cancelled task card from the visible list.
    pub fn dismiss_task(&self, id: u64) {
        let (lock, _) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .tasks
            .retain(|t| !(t.snapshot.id == id && t.snapshot.status.is_terminal()));
        let repaint = inner.repaint_cb.clone();
        drop(inner);
        fire_repaint(repaint);
    }

    /// Dismisses all finished/cancelled tasks.
    pub fn dismiss_completed(&self) {
        let (lock, _) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        inner.tasks.retain(|t| !t.snapshot.status.is_terminal());
        let repaint = inner.repaint_cb.clone();
        drop(inner);
        fire_repaint(repaint);
    }

    fn set_control(&self, id: u64, control: TaskControl) {
        let (lock, cv) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(rec) = inner.tasks.iter_mut().find(|t| t.snapshot.id == id) {
            rec.control = control;
            rec.control_flag.store(control.to_u8(), Ordering::Release);
        }
        let repaint = inner.repaint_cb.clone();
        cv.notify_all();
        drop(inner);
        fire_repaint(repaint);
    }

    /// Drains any completed async delete reports so the UI can update `ScanTree`.
    #[must_use]
    pub fn poll_completed_deletes(&self) -> Vec<DeleteBatchReport> {
        if !self.has_completed_deletes.load(Ordering::Acquire) {
            return Vec::new();
        }
        let (lock, _) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        self.has_completed_deletes.store(false, Ordering::Release);
        std::mem::take(&mut inner.completed_deletes)
    }

    /// Returns `true` if any active or queued task has not already been asked to cancel.
    ///
    /// Close guards should prefer this over checking `TaskStatus::is_active_or_queued` alone
    /// so an already-cancelled task waiting on slow/hung network cleanup never blocks closing.
    #[must_use]
    pub fn has_uncancelled_active_tasks(&self) -> bool {
        let (lock, _) = &*self.shared;
        let inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .tasks
            .iter()
            .any(|t| t.snapshot.status.is_active_or_queued() && t.control != TaskControl::Cancel)
    }

    /// Captures a point-in-time snapshot of all tasks and aggregate progress/ETA.
    #[must_use]
    pub fn snapshot(&self) -> TaskQueueSnapshot {
        let (lock, _) = &*self.shared;
        let inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        let tasks: Vec<TaskProgressSnapshot> =
            inner.tasks.iter().map(|t| t.snapshot.clone()).collect();

        let mut agg = AggregateTaskProgress::default();
        for t in &tasks {
            if t.status.is_active_or_queued() {
                agg.total_bytes = agg.total_bytes.saturating_add(t.total_bytes);
                agg.completed_bytes = agg.completed_bytes.saturating_add(t.completed_bytes);
                match &t.status {
                    TaskStatus::Queued => agg.queued_count += 1,
                    TaskStatus::PausedWithError(_) => agg.errored_count += 1,
                    TaskStatus::Preparing | TaskStatus::Running | TaskStatus::Paused => {
                        agg.active_count += 1;
                        agg.speed_bytes_per_sec += t.speed_bytes_per_sec;
                    }
                    _ => {}
                }
            }
        }
        agg.remaining_bytes = agg.total_bytes.saturating_sub(agg.completed_bytes);
        if agg.speed_bytes_per_sec > 1.0 && agg.remaining_bytes > 0 {
            agg.eta_secs = Some(agg.remaining_bytes as f64 / agg.speed_bytes_per_sec);
        }

        TaskQueueSnapshot {
            tasks,
            aggregate: agg,
        }
    }
}

impl Drop for TaskQueueManager {
    fn drop(&mut self) {
        self.shutdown_flag.store(true, Ordering::Release);
        let (lock, cv) = &*self.shared;
        if let Ok(mut inner) = lock.lock() {
            inner.shutdown = true;
            for t in &mut inner.tasks {
                t.control = TaskControl::Cancel;
                t.control_flag.store(CTRL_CANCEL, Ordering::Release);
            }
            cv.notify_all();
        }
        // Wait briefly for any fast local job to finish wiping partial files, but never stall
        // the UI thread for multi-second network hangs when closing/exiting.
        let deadline = Instant::now() + Duration::from_millis(200);
        let (aj_lock, aj_cv) = &*self.active_jobs;
        let mut count = aj_lock.lock().unwrap_or_else(|e| e.into_inner());
        while *count > 0 {
            let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            if rem.is_zero() {
                break;
            }
            let (next, res) = aj_cv
                .wait_timeout(count, rem)
                .unwrap_or_else(|e| e.into_inner());
            count = next;
            if res.timed_out() {
                break;
            }
        }
    }
}

/// Collects the unique physical disk IDs of any confirmed rotational HDDs touched by `paths`.
///
/// SSD/NVMe, Network, Cloud, and Unknown media types all return an empty list so tasks
/// targeting them run immediately in parallel without waiting on any HDD lock.
fn collect_hdd_disks_with_probe(paths: &[PathBuf], probe: &dyn DeviceProbe) -> Vec<String> {
    let mut disks: Vec<String> = Vec::new();
    let mut seen_ancestors: HashSet<PathBuf> = HashSet::new();
    for p in paths {
        let anc = nearest_existing_ancestor(p);
        if !seen_ancestors.insert(anc.clone()) {
            continue;
        }
        let media = probe.probe_media_type(&anc);
        if ScanScheduler::is_sequential_media(media) {
            let disk_id = probe.physical_disk_id(&anc);
            if !disks.contains(&disk_id) {
                disks.push(disk_id);
            }
        }
    }
    disks.sort();
    disks
}

fn payload_probe_paths(payload: &QueuedJobPayload) -> Vec<PathBuf> {
    match payload {
        QueuedJobPayload::Backup(req) => {
            let mut out = Vec::with_capacity(1 + req.sources.len().min(16));
            out.push(req.destination_dir.clone());
            for src in req.sources.iter().take(16) {
                out.push(src.path.clone());
            }
            out
        }
        QueuedJobPayload::Delete { items, .. } => items
            .iter()
            .take(16)
            .map(|(p, _)| p.parent().unwrap_or(p).to_path_buf())
            .collect(),
        QueuedJobPayload::BackendBackup { .. } | QueuedJobPayload::BackendDelete { .. } => {
            Vec::new()
        }
    }
}

/// Finds the first pending task whose required HDD disk IDs are all currently idle,
/// allowing SSD, network, unknown-media, and different-HDD tasks to run in parallel
/// without head-of-line blocking behind a queued HDD task.
fn find_next_runnable_pending(
    pending_order: &VecDeque<u64>,
    tasks: &[TaskRecord],
    busy_hdd_disks: &HashSet<String>,
) -> Option<usize> {
    for (idx, &task_id) in pending_order.iter().enumerate() {
        let Some(rec) = tasks.iter().find(|t| t.snapshot.id == task_id) else {
            return Some(idx);
        };
        if rec.control == TaskControl::Cancel {
            return Some(idx);
        }
        let Some(ref disks) = rec.hdd_disks else {
            continue;
        };
        if disks.iter().all(|d| !busy_hdd_disks.contains(d)) {
            return Some(idx);
        }
    }
    None
}

/// RAII per-physical-HDD lock token allowing tasks on SSD, network, unknown media,
/// or distinct HDDs to run concurrently while serializing tasks sharing the same physical HDD.
/// Temporarily releases its HDD locks whenever a task parks in `Paused` or `PausedWithError`.
struct RunningSlotGuard {
    shared: Arc<(Mutex<QueueInner>, Condvar)>,
    hdd_disks: Vec<String>,
    holds_slot: AtomicBool,
}

impl RunningSlotGuard {
    fn new(shared: Arc<(Mutex<QueueInner>, Condvar)>, hdd_disks: Vec<String>) -> Self {
        let holds = !hdd_disks.is_empty();
        Self {
            shared,
            hdd_disks,
            holds_slot: AtomicBool::new(holds),
        }
    }

    fn release_locked(&self, inner: &mut QueueInner) {
        if self.hdd_disks.is_empty() {
            return;
        }
        if self.holds_slot.swap(false, Ordering::AcqRel) {
            for d in &self.hdd_disks {
                inner.busy_hdd_disks.remove(d);
            }
            self.shared.1.notify_all();
        }
    }

    fn acquire_locked<'a>(
        &self,
        mut inner: std::sync::MutexGuard<'a, QueueInner>,
    ) -> std::sync::MutexGuard<'a, QueueInner> {
        if self.hdd_disks.is_empty() || self.holds_slot.load(Ordering::Acquire) {
            return inner;
        }
        while self
            .hdd_disks
            .iter()
            .any(|d| inner.busy_hdd_disks.contains(d))
            && !inner.shutdown
        {
            inner = self.shared.1.wait(inner).unwrap_or_else(|e| e.into_inner());
        }
        if !inner.shutdown && !self.holds_slot.swap(true, Ordering::AcqRel) {
            for d in &self.hdd_disks {
                inner.busy_hdd_disks.insert(d.clone());
            }
        }
        inner
    }
}

impl Drop for RunningSlotGuard {
    fn drop(&mut self) {
        if !self.hdd_disks.is_empty() && self.holds_slot.swap(false, Ordering::AcqRel) {
            let mut inner = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
            for d in &self.hdd_disks {
                inner.busy_hdd_disks.remove(d);
            }
            self.shared.1.notify_all();
        }
    }
}

struct TaskCtx<'a> {
    shared: &'a (Mutex<QueueInner>, Condvar),
    shutdown: &'a AtomicBool,
    has_completed_deletes: &'a AtomicBool,
    task_id: u64,
    control: &'a AtomicU8,
    slot: &'a RunningSlotGuard,
}

impl TaskCtx<'_> {
    fn update(&self, f: impl FnOnce(&mut TaskProgressSnapshot)) {
        update_task(self.shared, self.task_id, f);
    }

    /// Fast-path lock-free check for Pause/Cancel/Shutdown; acquires the queue mutex
    /// ONLY when the user actually paused/cancelled the task or the app is shutting down.
    fn check_control(&self) -> Result<(), ()> {
        if !self.shutdown.load(Ordering::Relaxed)
            && self.control.load(Ordering::Acquire) == CTRL_RUN
        {
            return Ok(());
        }
        wait_if_paused_or_cancelled(self.shared, self.task_id, self.slot)
    }

    fn wait_error(&self, detail: BackupErrorDetail) -> ErrorDecision {
        wait_on_error(self.shared, self.task_id, detail, self.slot)
    }

    fn push_completed_delete(&self, report: DeleteBatchReport) {
        let repaint = {
            let mut inner = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
            inner.completed_deletes.push(report);
            self.has_completed_deletes.store(true, Ordering::Release);
            inner.repaint_cb.clone()
        };
        fire_repaint(repaint);
    }
}

struct ActiveJobGuard {
    counter: Arc<(Mutex<usize>, Condvar)>,
}

impl ActiveJobGuard {
    fn enter(counter: Arc<(Mutex<usize>, Condvar)>) -> Self {
        {
            let mut c = counter.0.lock().unwrap_or_else(|e| e.into_inner());
            *c += 1;
        }
        Self { counter }
    }
}

impl Drop for ActiveJobGuard {
    fn drop(&mut self) {
        let mut c = self.counter.0.lock().unwrap_or_else(|e| e.into_inner());
        *c = c.saturating_sub(1);
        if *c == 0 {
            self.counter.1.notify_all();
        }
    }
}

fn worker_loop(
    shared: Arc<(Mutex<QueueInner>, Condvar)>,
    shutdown_flag: Arc<AtomicBool>,
    has_completed_deletes: Arc<AtomicBool>,
    active_jobs: Arc<(Mutex<usize>, Condvar)>,
    _checkpoint_dir: PathBuf,
) {
    let (lock, cv) = &*shared;
    loop {
        // Lazily probe physical HDD affinity for newly queued tasks outside the queue mutex.
        let unprobed: Vec<(u64, Vec<PathBuf>)> = {
            let inner = lock.lock().unwrap_or_else(|e| e.into_inner());
            if inner.shutdown {
                return;
            }
            inner
                .pending_order
                .iter()
                .filter_map(|&tid| {
                    let rec = inner.tasks.iter().find(|t| t.snapshot.id == tid)?;
                    if rec.hdd_disks.is_none() {
                        rec.payload.as_ref().map(|p| (tid, payload_probe_paths(p)))
                    } else {
                        None
                    }
                })
                .collect()
        };
        if !unprobed.is_empty() {
            let probe = OsDeviceProbe;
            let resolved: Vec<(u64, Vec<String>)> = unprobed
                .into_iter()
                .map(|(tid, paths)| (tid, collect_hdd_disks_with_probe(&paths, &probe)))
                .collect();
            let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
            for (tid, disks) in resolved {
                if let Some(rec) = inner.tasks.iter_mut().find(|t| t.snapshot.id == tid) {
                    rec.hdd_disks = Some(disks);
                }
            }
        }

        let (next_job, repaint) = {
            let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if inner.shutdown {
                    return;
                }
                let has_unprobed = inner.pending_order.iter().any(|&tid| {
                    inner
                        .tasks
                        .iter()
                        .find(|t| t.snapshot.id == tid)
                        .is_some_and(|r| r.hdd_disks.is_none() && r.payload.is_some())
                });
                if has_unprobed {
                    break (None, None);
                }

                if let Some(runnable_idx) = find_next_runnable_pending(
                    &inner.pending_order,
                    &inner.tasks,
                    &inner.busy_hdd_disks,
                ) {
                    let Some(task_id) = inner.pending_order.remove(runnable_idx) else {
                        continue;
                    };
                    let Some(rec) = inner.tasks.iter_mut().find(|t| t.snapshot.id == task_id) else {
                        continue;
                    };
                    if rec.control == TaskControl::Cancel {
                        rec.snapshot.status = TaskStatus::Cancelled;
                        rec.payload = None;
                        let cb = inner.repaint_cb.clone();
                        break (None, cb);
                    }
                    rec.snapshot.status = TaskStatus::Preparing;
                    let payload = rec.payload.take();
                    let cp_path = rec.checkpoint_path.clone();
                    let control_flag = Arc::clone(&rec.control_flag);
                    let hdd_disks = rec.hdd_disks.clone().unwrap_or_default();
                    let job = payload.map(|p| {
                        for d in &hdd_disks {
                            inner.busy_hdd_disks.insert(d.clone());
                        }
                        (task_id, control_flag, p, cp_path, hdd_disks)
                    });
                    let cb = inner.repaint_cb.clone();
                    break (job, cb);
                }

                // Mark pending tasks waiting on a busy physical HDD so the UI explains why.
                let mut updated_wait_msg = false;
                let pending_ids: Vec<u64> = inner.pending_order.iter().copied().collect();
                for tid in pending_ids {
                    if let Some(rec) = inner.tasks.iter_mut().find(|t| t.snapshot.id == tid) {
                        if rec.snapshot.status == TaskStatus::Queued
                            && rec.snapshot.current_file_name == "Preparing…"
                        {
                            rec.snapshot.current_file_name =
                                "Queued (waiting for same HDD)…".to_string();
                            updated_wait_msg = true;
                        }
                    }
                }
                if updated_wait_msg {
                    let cb = inner.repaint_cb.clone();
                    drop(inner);
                    fire_repaint(cb);
                    inner = lock.lock().unwrap_or_else(|e| e.into_inner());
                    continue;
                }

                inner = cv.wait(inner).unwrap_or_else(|e| e.into_inner());
            }
        };
        fire_repaint(repaint);

        let Some((task_id, control_flag, payload, cp_path, hdd_disks)) = next_job else {
            continue;
        };

        let slot = RunningSlotGuard::new(Arc::clone(&shared), hdd_disks);
        let active_guard = ActiveJobGuard::enter(Arc::clone(&active_jobs));
        let job_shared = Arc::clone(&shared);
        let job_shutdown = Arc::clone(&shutdown_flag);
        let job_has_deletes = Arc::clone(&has_completed_deletes);
        let spawn_res = thread::Builder::new()
            .name(format!("troy-task-{task_id}"))
            .spawn(move || {
                let _active_guard = active_guard;
                let _slot_guard = slot;
                let ctx = TaskCtx {
                    shared: &job_shared,
                    shutdown: &job_shutdown,
                    has_completed_deletes: &job_has_deletes,
                    task_id,
                    control: &control_flag,
                    slot: &_slot_guard,
                };
                match payload {
                    QueuedJobPayload::Backup(req) => {
                        run_backup_job(&ctx, req, cp_path.as_deref());
                    }
                    QueuedJobPayload::BackendBackup {
                        req,
                        source_backend,
                        dest_backend,
                    } => {
                        run_backend_backup_job(&ctx, req, source_backend, dest_backend);
                    }
                    QueuedJobPayload::Delete {
                        items,
                        mode,
                        policy,
                        trash,
                    } => {
                        run_delete_job(&ctx, items, mode, policy.as_ref(), trash.as_ref());
                    }
                    QueuedJobPayload::BackendDelete {
                        items,
                        mode,
                        backend,
                    } => {
                        run_backend_delete_job(&ctx, items, mode, backend.as_ref());
                    }
                }
            });
        if spawn_res.is_err() {
            // `slot` was already dropped inside the `Err` payload, releasing any HDD locks.
            update_task(&shared, task_id, |s| {
                s.status = TaskStatus::Cancelled;
            });
        }
    }
}

fn update_task(
    shared: &(Mutex<QueueInner>, Condvar),
    task_id: u64,
    f: impl FnOnce(&mut TaskProgressSnapshot),
) {
    let repaint = {
        let mut inner = shared.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(rec) = inner.tasks.iter_mut().find(|t| t.snapshot.id == task_id) {
            f(&mut rec.snapshot);
        }
        inner.repaint_cb.clone()
    };
    fire_repaint(repaint);
}

fn wait_if_paused_or_cancelled(
    shared: &(Mutex<QueueInner>, Condvar),
    task_id: u64,
    slot: &RunningSlotGuard,
) -> Result<(), ()> {
    let mut inner = shared.0.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        if inner.shutdown {
            return Err(());
        }
        let Some(rec_idx) = inner.tasks.iter().position(|t| t.snapshot.id == task_id) else {
            return Err(());
        };
        match inner.tasks[rec_idx].control {
            TaskControl::Cancel => {
                // Do NOT block on HDD locks or mark `Cancelled` yet — let cleanup wipe all
                // partial destination files immediately before transitioning to `Cancelled`.
                let rec = &mut inner.tasks[rec_idx];
                if matches!(rec.snapshot.status, TaskStatus::Paused) {
                    rec.snapshot.status = TaskStatus::Running;
                }
                rec.snapshot.current_file_name =
                    "Cancelling & cleaning up destination…".to_string();
                rec.snapshot.speed_bytes_per_sec = 0.0;
                rec.snapshot.eta_secs = None;
                let repaint = inner.repaint_cb.clone();
                drop(inner);
                fire_repaint(repaint);
                return Err(());
            }
            TaskControl::Pause => {
                inner.tasks[rec_idx].snapshot.status = TaskStatus::Paused;
                inner.tasks[rec_idx].snapshot.speed_bytes_per_sec = 0.0;
                inner.tasks[rec_idx].snapshot.eta_secs = None;
                slot.release_locked(&mut inner);
                let repaint = inner.repaint_cb.clone();
                drop(inner);
                fire_repaint(repaint);
                inner = shared.0.lock().unwrap_or_else(|e| e.into_inner());
                if !inner.shutdown
                    && inner
                        .tasks
                        .iter()
                        .any(|t| t.snapshot.id == task_id && t.control == TaskControl::Pause)
                {
                    inner = shared.1.wait(inner).unwrap_or_else(|e| e.into_inner());
                }
            }
            TaskControl::Run | TaskControl::Retry | TaskControl::Skip => {
                inner = slot.acquire_locked(inner);
                if inner.shutdown {
                    return Err(());
                }
                let Some(rec) = inner.tasks.iter_mut().find(|t| t.snapshot.id == task_id) else {
                    return Err(());
                };
                if rec.control == TaskControl::Cancel {
                    continue;
                }
                if rec.control == TaskControl::Pause {
                    continue;
                }
                rec.control = TaskControl::Run;
                rec.control_flag.store(CTRL_RUN, Ordering::Release);
                if rec.snapshot.status == TaskStatus::Paused {
                    rec.snapshot.status = TaskStatus::Running;
                }
                let repaint = inner.repaint_cb.clone();
                drop(inner);
                fire_repaint(repaint);
                return Ok(());
            }
        }
    }
}

enum ErrorDecision {
    Retry,
    Skip,
    Cancel,
}

fn wait_on_error(
    shared: &(Mutex<QueueInner>, Condvar),
    task_id: u64,
    detail: BackupErrorDetail,
    slot: &RunningSlotGuard,
) -> ErrorDecision {
    {
        let mut inner = shared.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(rec) = inner.tasks.iter_mut().find(|t| t.snapshot.id == task_id) {
            rec.snapshot.status = TaskStatus::PausedWithError(detail);
            rec.snapshot.speed_bytes_per_sec = 0.0;
            rec.snapshot.eta_secs = None;
            rec.control = TaskControl::Pause;
            rec.control_flag.store(CTRL_PAUSE, Ordering::Release);
        }
        slot.release_locked(&mut inner);
        let repaint = inner.repaint_cb.clone();
        drop(inner);
        fire_repaint(repaint);
    }
    let mut inner = shared.0.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        if inner.shutdown {
            return ErrorDecision::Cancel;
        }
        let Some(ctrl) = inner
            .tasks
            .iter()
            .find(|t| t.snapshot.id == task_id)
            .map(|t| t.control)
        else {
            return ErrorDecision::Cancel;
        };
        match ctrl {
            TaskControl::Retry | TaskControl::Run | TaskControl::Skip => {
                let want_skip = ctrl == TaskControl::Skip;
                inner = slot.acquire_locked(inner);
                if inner.shutdown {
                    return ErrorDecision::Cancel;
                }
                let Some(rec) = inner.tasks.iter_mut().find(|t| t.snapshot.id == task_id) else {
                    return ErrorDecision::Cancel;
                };
                if rec.control == TaskControl::Cancel {
                    continue;
                }
                if rec.control == TaskControl::Pause {
                    continue;
                }
                rec.control = TaskControl::Run;
                rec.control_flag.store(CTRL_RUN, Ordering::Release);
                rec.snapshot.status = TaskStatus::Running;
                let repaint = inner.repaint_cb.clone();
                drop(inner);
                fire_repaint(repaint);
                return if want_skip {
                    ErrorDecision::Skip
                } else {
                    ErrorDecision::Retry
                };
            }
            TaskControl::Cancel => {
                // Transition out of PausedWithError immediately and run destination cleanup
                // before marking `TaskStatus::Cancelled`.
                if let Some(rec) = inner.tasks.iter_mut().find(|t| t.snapshot.id == task_id) {
                    rec.snapshot.status = TaskStatus::Running;
                    rec.snapshot.current_file_name =
                        "Cancelling & cleaning up destination…".to_string();
                    rec.snapshot.speed_bytes_per_sec = 0.0;
                    rec.snapshot.eta_secs = None;
                }
                let repaint = inner.repaint_cb.clone();
                drop(inner);
                fire_repaint(repaint);
                return ErrorDecision::Cancel;
            }
            TaskControl::Pause => {
                inner = shared.1.wait(inner).unwrap_or_else(|e| e.into_inner());
            }
        }
    }
}

fn nearest_existing_ancestor(path: &Path) -> PathBuf {
    let mut probe = path.to_path_buf();
    while !probe.exists() {
        if !probe.pop() {
            break;
        }
    }
    probe
}

fn is_sequential_media_path(path: &Path) -> bool {
    let probe_path = nearest_existing_ancestor(path);
    let media = OsDeviceProbe.probe_media_type(&probe_path);
    ScanScheduler::is_sequential_media(media)
}

/// Returns the byte interval between periodic `sync_data` flushes on large output files so
/// OS dirty-page caches never accumulate multi-gigabyte backlogs that freeze progress bars.
fn dest_sync_interval_bytes(path: &Path) -> u64 {
    let probe_path = nearest_existing_ancestor(path);
    let media = OsDeviceProbe.probe_media_type(&probe_path);
    if media == DriveMediaType::Ssd {
        32 * 1024 * 1024
    } else {
        8 * 1024 * 1024
    }
}

/// Snapshot of system physical/virtual memory used to size RAM-first batch transfers safely.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SystemMemoryInfo {
    avail_phys_bytes: u64,
    total_phys_bytes: u64,
    avail_virtual_bytes: u64,
    memory_load_pct: u32,
}

/// Global byte counter tracking RAM currently leased across all concurrent RAM-batched tasks.
static GLOBAL_RAM_BATCH_IN_USE: AtomicU64 = AtomicU64::new(0);

const MIN_RAM_BATCH_BYTES: u64 = 32 * 1024 * 1024;
const MIN_OS_RESERVE_BYTES: u64 = 1536 * 1024 * 1024;
const MAX_GLOBAL_RAM_BATCH_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_WAVE_FILES: usize = 16_384;
const ZIP_RAM_MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
const ZIP_RAM_MAX_WAVE_FILES: usize = 4_096;
const MIN_BATCH_FILE_COUNT: usize = 8;

#[cfg(windows)]
fn query_system_memory() -> Option<SystemMemoryInfo> {
    #[repr(C)]
    struct MemoryStatusEx {
        dw_length: u32,
        dw_memory_load: u32,
        ull_total_phys: u64,
        ull_avail_phys: u64,
        ull_total_page_file: u64,
        ull_avail_page_file: u64,
        ull_total_virtual: u64,
        ull_avail_virtual: u64,
        ull_avail_extended_virtual: u64,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalMemoryStatusEx(lp_buffer: *mut MemoryStatusEx) -> i32;
    }

    let mut st = MemoryStatusEx {
        dw_length: std::mem::size_of::<MemoryStatusEx>() as u32,
        dw_memory_load: 0,
        ull_total_phys: 0,
        ull_avail_phys: 0,
        ull_total_page_file: 0,
        ull_avail_page_file: 0,
        ull_total_virtual: 0,
        ull_avail_virtual: 0,
        ull_avail_extended_virtual: 0,
    };
    let ok = unsafe { GlobalMemoryStatusEx(&mut st) };
    if ok != 0 && st.ull_total_phys > 0 {
        Some(SystemMemoryInfo {
            avail_phys_bytes: st.ull_avail_phys,
            total_phys_bytes: st.ull_total_phys,
            avail_virtual_bytes: st.ull_avail_virtual,
            memory_load_pct: st.dw_memory_load,
        })
    } else {
        None
    }
}

#[cfg(target_os = "linux")]
fn query_system_memory() -> Option<SystemMemoryInfo> {
    let text = fs::read_to_string("/proc/meminfo").ok()?;
    let mut total_kb = 0u64;
    let mut avail_kb = 0u64;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total_kb = rest.split_whitespace().next()?.parse().ok()?;
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            avail_kb = rest.split_whitespace().next()?.parse().ok()?;
        }
    }
    if total_kb == 0 {
        return None;
    }
    let used_kb = total_kb.saturating_sub(avail_kb);
    let load = ((used_kb.saturating_mul(100)) / total_kb).min(100) as u32;
    Some(SystemMemoryInfo {
        avail_phys_bytes: avail_kb.saturating_mul(1024),
        total_phys_bytes: total_kb.saturating_mul(1024),
        avail_virtual_bytes: u64::MAX,
        memory_load_pct: load,
    })
}

#[cfg(not(any(windows, target_os = "linux")))]
fn query_system_memory() -> Option<SystemMemoryInfo> {
    None
}

/// Computes a safe per-wave RAM buffer budget in bytes, honoring OS reserve headroom,
/// global memory load, concurrent task usage, virtual address space, and 64-bit safety.
///
/// Returns `0` when memory pressure is high or headroom is insufficient (graceful streaming fallback).
#[must_use]
fn compute_ram_batch_budget(
    mem: SystemMemoryInfo,
    in_use_global: u64,
    same_hdd: bool,
    is_64bit: bool,
) -> u64 {
    if !is_64bit || mem.total_phys_bytes == 0 || mem.memory_load_pct >= 85 {
        return 0;
    }
    let reserve = MIN_OS_RESERVE_BYTES.max(mem.total_phys_bytes / 4);
    let headroom = mem.avail_phys_bytes.saturating_sub(reserve);
    if headroom < MIN_RAM_BATCH_BYTES.saturating_mul(4) {
        return 0;
    }
    let global_cap = (headroom / 2)
        .min(MAX_GLOBAL_RAM_BATCH_BYTES)
        .min(mem.avail_virtual_bytes / 4);
    let avail_global = global_cap.saturating_sub(in_use_global);
    let max_per_job = if same_hdd {
        1024 * 1024 * 1024
    } else {
        512 * 1024 * 1024
    };
    let tier_cap = (mem.total_phys_bytes / 32).clamp(64 * 1024 * 1024, max_per_job);
    let budget = (headroom / 4).min(tier_cap).min(avail_global);
    if budget < MIN_RAM_BATCH_BYTES {
        0
    } else {
        budget
    }
}

fn current_ram_batch_budget(same_hdd: bool) -> (u64, u64) {
    let Some(mem) = query_system_memory() else {
        return (0, 0);
    };
    let in_use = GLOBAL_RAM_BATCH_IN_USE.load(Ordering::Acquire);
    let budget = compute_ram_batch_budget(mem, in_use, same_hdd, usize::BITS >= 64);
    if budget == 0 {
        return (0, 0);
    }
    let reserve = MIN_OS_RESERVE_BYTES.max(mem.total_phys_bytes / 4);
    let headroom = mem.avail_phys_bytes.saturating_sub(reserve);
    let global_cap = (headroom / 2)
        .min(MAX_GLOBAL_RAM_BATCH_BYTES)
        .min(mem.avail_virtual_bytes / 4);
    (budget, global_cap)
}

/// RAII lease against `GLOBAL_RAM_BATCH_IN_USE` guaranteeing zero leaked budget on drop/cancel/panic.
struct RamBudgetLease {
    held: AtomicU64,
}

impl RamBudgetLease {
    fn new() -> Self {
        Self {
            held: AtomicU64::new(0),
        }
    }

    fn try_reserve(&self, bytes: u64, global_cap: u64) -> bool {
        if bytes == 0 {
            return true;
        }
        let mut cur = GLOBAL_RAM_BATCH_IN_USE.load(Ordering::Acquire);
        loop {
            let next = cur.saturating_add(bytes);
            if next > global_cap {
                return false;
            }
            match GLOBAL_RAM_BATCH_IN_USE.compare_exchange_weak(
                cur,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    self.held.fetch_add(bytes, Ordering::AcqRel);
                    return true;
                }
                Err(actual) => cur = actual,
            }
        }
    }

    fn release_bytes(&self, bytes: u64) {
        if bytes == 0 {
            return;
        }
        let mut cur = self.held.load(Ordering::Acquire);
        loop {
            let take = cur.min(bytes);
            if take == 0 {
                return;
            }
            match self.held.compare_exchange_weak(
                cur,
                cur - take,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    GLOBAL_RAM_BATCH_IN_USE.fetch_sub(take, Ordering::AcqRel);
                    return;
                }
                Err(actual) => cur = actual,
            }
        }
    }
}

impl Drop for RamBudgetLease {
    fn drop(&mut self) {
        let rem = self.held.swap(0, Ordering::AcqRel);
        if rem > 0 {
            GLOBAL_RAM_BATCH_IN_USE.fetch_sub(rem, Ordering::AcqRel);
        }
    }
}

/// Byte-level backpressure gate for overlapped producer-consumer RAM pipelines.
///
/// Readers acquire bytes before reading a file into RAM and writers release those exact bytes
/// the instant the file finishes writing, preventing OOM even when a fast NVMe SSD feeds a
/// slow HDD or network share, while guaranteeing zero budget leaks via `Drop`.
struct RamBudgetGate {
    held: Mutex<u64>,
    cv: Condvar,
    pipeline_limit: u64,
    global_cap: u64,
}

impl RamBudgetGate {
    fn new(pipeline_limit: u64, global_cap: u64) -> Self {
        Self {
            held: Mutex::new(0),
            cv: Condvar::new(),
            pipeline_limit,
            global_cap,
        }
    }

    /// Reserves `bytes` against both this pipeline's limit and `GLOBAL_RAM_BATCH_IN_USE`.
    /// Returns `Ok(true)` when reserved, `Ok(false)` if `bytes` exceeds the cap (caller should
    /// stream directly), or `Err(())` when cancelled/aborted.
    fn acquire(
        &self,
        bytes: u64,
        ctx: &TaskCtx<'_>,
        aborted: &AtomicBool,
    ) -> Result<bool, ()> {
        let req = bytes.max(1);
        if req > self.pipeline_limit || req > self.global_cap {
            return Ok(false);
        }
        let mut guard = self.held.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if aborted.load(Ordering::Relaxed) || ctx.check_control().is_err() {
                return Err(());
            }
            if *guard == 0 || guard.saturating_add(req) <= self.pipeline_limit {
                // Attempt global reservation via lock-free CAS.
                let mut cur = GLOBAL_RAM_BATCH_IN_USE.load(Ordering::Acquire);
                let mut reserved_global = false;
                loop {
                    let next = cur.saturating_add(req);
                    if next > self.global_cap {
                        break;
                    }
                    match GLOBAL_RAM_BATCH_IN_USE.compare_exchange_weak(
                        cur,
                        next,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    ) {
                        Ok(_) => {
                            reserved_global = true;
                            break;
                        }
                        Err(actual) => cur = actual,
                    }
                }
                if reserved_global {
                    *guard = guard.saturating_add(req);
                    return Ok(true);
                }
            }
            let (next_guard, _) = self
                .cv
                .wait_timeout(guard, Duration::from_millis(25))
                .unwrap_or_else(|e| e.into_inner());
            guard = next_guard;
        }
    }

    fn release(&self, bytes: u64) {
        let req = bytes.max(1);
        let mut guard = self.held.lock().unwrap_or_else(|e| e.into_inner());
        let take = (*guard).min(req);
        if take > 0 {
            *guard -= take;
            GLOBAL_RAM_BATCH_IN_USE.fetch_sub(take, Ordering::AcqRel);
            self.cv.notify_all();
        }
    }

    fn notify_all(&self) {
        self.cv.notify_all();
    }
}

impl Drop for RamBudgetGate {
    fn drop(&mut self) {
        let mut guard = self.held.lock().unwrap_or_else(|e| e.into_inner());
        let rem = *guard;
        *guard = 0;
        if rem > 0 {
            GLOBAL_RAM_BATCH_IN_USE.fetch_sub(rem, Ordering::AcqRel);
        }
    }
}

/// Optimal transfer execution strategy chosen from physical storage topology and live RAM headroom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TransferMode {
    /// Same physical rotational HDD: strict alternating Read-then-Write waves so the single
    /// mechanical head never bounces between source and destination tracks.
    AlternatingSameHdd,
    /// Different physical drives, SSD/NVMe, Network, or Unknown media: overlapped parallel
    /// producer-consumer RAM pipeline so source and destination saturate concurrently.
    OverlappedPipeline,
    /// Low RAM / high memory pressure / 32-bit / tiny file count: minimal-footprint streaming.
    DirectStreaming,
}

#[must_use]
fn select_transfer_mode(
    topology: TransferTopology,
    ram_budget: u64,
    eligible_files: usize,
) -> TransferMode {
    if ram_budget < MIN_RAM_BATCH_BYTES || eligible_files < MIN_BATCH_FILE_COUNT {
        return TransferMode::DirectStreaming;
    }
    if topology.same_physical_hdd {
        TransferMode::AlternatingSameHdd
    } else {
        TransferMode::OverlappedPipeline
    }
}

/// Source & destination media characteristics guiding read/write concurrency and RAM transfer mode.
#[derive(Debug, Clone, Copy)]
struct TransferTopology {
    src_is_hdd: bool,
    dst_is_hdd: bool,
    same_physical_hdd: bool,
    read_workers: usize,
    write_workers: usize,
}

fn workers_for_media(media: DriveMediaType) -> usize {
    match media {
        DriveMediaType::Hdd => 1,
        DriveMediaType::Network => 6,
        DriveMediaType::Ssd | DriveMediaType::Cloud | DriveMediaType::Unknown => 4,
    }
}

fn probe_transfer_topology_with_probe(
    src_sample: Option<&Path>,
    dest_path: &Path,
    probe: &dyn DeviceProbe,
) -> TransferTopology {
    let dst_anc = nearest_existing_ancestor(dest_path);
    let dst_media = probe.probe_media_type(&dst_anc);
    let dst_is_hdd = ScanScheduler::is_sequential_media(dst_media);

    let (src_media, src_is_hdd, same_physical_hdd) = if let Some(src) = src_sample {
        let src_anc = nearest_existing_ancestor(src);
        let s_media = probe.probe_media_type(&src_anc);
        let s_hdd = ScanScheduler::is_sequential_media(s_media);
        let same = s_hdd
            && dst_is_hdd
            && probe.physical_disk_id(&src_anc) == probe.physical_disk_id(&dst_anc);
        (s_media, s_hdd, same)
    } else {
        (DriveMediaType::Unknown, false, false)
    };

    TransferTopology {
        src_is_hdd,
        dst_is_hdd,
        same_physical_hdd,
        read_workers: workers_for_media(src_media),
        write_workers: workers_for_media(dst_media),
    }
}

fn probe_transfer_topology(src_sample: Option<&Path>, dest_path: &Path) -> TransferTopology {
    probe_transfer_topology_with_probe(src_sample, dest_path, &OsDeviceProbe)
}

fn clear_readonly_attribute(path: &Path) {
    if let Ok(meta) = fs::symlink_metadata(path) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = meta.permissions();
            let mode = perms.mode();
            if (mode & 0o200) == 0 {
                perms.set_mode(mode | 0o200);
                let _ = fs::set_permissions(path, perms);
            }
        }
        #[cfg(not(unix))]
        {
            let mut perms = meta.permissions();
            if perms.readonly() {
                #[allow(clippy::permissions_set_readonly_false)]
                perms.set_readonly(false);
                let _ = fs::set_permissions(path, perms);
            }
        }
    }
}

fn is_retryable_cleanup_error(err: &io::Error) -> bool {
    if err.kind() == io::ErrorKind::PermissionDenied || is_transient_network_io_error(err) {
        return true;
    }
    matches!(err.raw_os_error(), Some(5 | 32 | 33 | 145 | 995))
}

fn remove_single_entry_once(path: &Path) -> io::Result<()> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if crate::deletion::is_reparse_or_symlink(&meta) {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;
            if (meta.file_attributes() & FILE_ATTRIBUTE_DIRECTORY) != 0 {
                return fs::remove_dir(path);
            }
        }
        return fs::remove_file(path);
    }
    if meta.file_type().is_dir() {
        fs::remove_dir(path)
    } else {
        fs::remove_file(path)
    }
}

/// Removes a single file or symlink/junction with read-only clearing and transient-lock retries
/// (handling Windows Defender scans, Search Indexer, and SMB handle-close latency).
fn force_remove_file_with_retry(path: &Path) -> Result<(), String> {
    const MAX_ATTEMPTS: usize = 12;
    let mut last_err: Option<io::Error> = None;
    for attempt in 0..MAX_ATTEMPTS {
        match remove_single_entry_once(path) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => {
                if e.kind() == io::ErrorKind::PermissionDenied || e.raw_os_error() == Some(5) {
                    clear_readonly_attribute(path);
                    if remove_single_entry_once(path).is_ok() {
                        return Ok(());
                    }
                }
                let retry = is_retryable_cleanup_error(&e);
                last_err = Some(e);
                if !retry || attempt + 1 >= MAX_ATTEMPTS {
                    break;
                }
                let delay_ms = (25u64 * (attempt as u64 + 1)).min(250);
                thread::sleep(Duration::from_millis(delay_ms));
            }
        }
    }
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        _ => Err(format!(
            "cannot remove {}: {}",
            path.display(),
            last_err
                .map_or_else(|| "unknown error".to_string(), |e| e.to_string())
        )),
    }
}

/// Removes an empty directory with read-only clearing and retries for transient SMB/NTFS locks.
fn force_remove_empty_dir_with_retry(dir: &Path) -> Result<(), String> {
    const MAX_ATTEMPTS: usize = 10;
    let mut last_err: Option<io::Error> = None;
    for attempt in 0..MAX_ATTEMPTS {
        match fs::remove_dir(dir) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => {
                if e.kind() == io::ErrorKind::PermissionDenied || e.raw_os_error() == Some(5) {
                    clear_readonly_attribute(dir);
                    if fs::remove_dir(dir).is_ok() {
                        return Ok(());
                    }
                }
                let retry = is_retryable_cleanup_error(&e);
                last_err = Some(e);
                if !retry || attempt + 1 >= MAX_ATTEMPTS {
                    break;
                }
                let delay_ms = (30u64 * (attempt as u64 + 1)).min(250);
                thread::sleep(Duration::from_millis(delay_ms));
            }
        }
    }
    match fs::symlink_metadata(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        _ => Err(format!(
            "cannot remove directory {}: {}",
            dir.display(),
            last_err
                .map_or_else(|| "unknown error".to_string(), |e| e.to_string())
        )),
    }
}

/// Recursively and symlink-safely removes `root` and every file/subdir inside it,
/// clearing read-only bits and retrying on transient Windows/SMB handle locks.
fn force_remove_dir_all_with_retry(root: &Path) -> Result<(), String> {
    let meta = match fs::symlink_metadata(root) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("cannot stat {}: {e}", root.display())),
    };
    if crate::deletion::is_reparse_or_symlink(&meta) || !meta.file_type().is_dir() {
        return force_remove_file_with_retry(root);
    }

    let sequential = is_sequential_media_path(root);
    let mut last_err: Option<String> = None;
    for pass in 0..4usize {
        let mut files: Vec<PathBuf> = Vec::new();
        let mut dirs: Vec<PathBuf> = Vec::new();
        let mut stack = vec![root.to_path_buf()];

        while let Some(dir) = stack.pop() {
            clear_readonly_attribute(&dir);
            dirs.push(dir.clone());
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let p = entry.path();
                let Ok(m) = fs::symlink_metadata(&p) else {
                    continue;
                };
                if crate::deletion::is_reparse_or_symlink(&m) || !m.file_type().is_dir() {
                    files.push(p);
                } else {
                    stack.push(p);
                }
            }
        }

        if files.len() >= 16 && !sequential {
            let next = AtomicUsize::new(0);
            let files_ref = &files;
            let first_err: Mutex<Option<String>> = Mutex::new(None);
            thread::scope(|scope| {
                for _ in 0..4 {
                    scope.spawn(|| loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= files_ref.len() {
                            break;
                        }
                        if let Err(e) = force_remove_file_with_retry(&files_ref[i]) {
                            let mut guard = first_err.lock().unwrap_or_else(|e| e.into_inner());
                            if guard.is_none() {
                                *guard = Some(e);
                            }
                        }
                    });
                }
            });
            if let Some(e) = first_err.into_inner().unwrap_or_else(|e| e.into_inner()) {
                last_err = Some(e);
            }
        } else {
            for f in &files {
                if let Err(e) = force_remove_file_with_retry(f) {
                    last_err = Some(e);
                }
            }
        }

        for dir in dirs.iter().rev() {
            if let Err(e) = force_remove_empty_dir_with_retry(dir) {
                last_err = Some(e);
            }
        }

        match fs::symlink_metadata(root) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            _ => {
                if pass + 1 < 4 {
                    thread::sleep(Duration::from_millis(150 * (pass as u64 + 1)));
                }
            }
        }
    }

    match fs::symlink_metadata(root) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        _ => Err(last_err.unwrap_or_else(|| format!("directory still exists: {}", root.display()))),
    }
}

/// Collects every non-existent directory from `target` upward (ordered deepest-first)
/// before `create_dir_all` creates them, so cancellation can clean empty created ancestors too.
fn collect_missing_ancestors(target: &Path) -> Vec<PathBuf> {
    let mut missing = Vec::new();
    let mut cur = target.to_path_buf();
    while !cur.as_os_str().is_empty() && !cur.exists() {
        missing.push(cur.clone());
        if !cur.pop() {
            break;
        }
    }
    missing
}

fn cleanup_empty_ancestors(ancestors: &[PathBuf]) {
    for dir in ancestors {
        if force_remove_empty_dir_with_retry(dir).is_err() {
            break;
        }
    }
}

fn cleanup_checkpoint_files(cp_path: Option<&Path>) {
    if let Some(cp) = cp_path {
        let _ = force_remove_file_with_retry(cp);
        let _ = force_remove_file_with_retry(&cp.with_extension("json.tmp"));
    }
}

/// Opens a source file for sequential streaming (`FILE_FLAG_SEQUENTIAL_SCAN` on Windows)
/// so multi-gigabyte reads maximize kernel read-ahead without polluting working-set cache.
fn open_source_sequential(path: &Path) -> io::Result<File> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_SEQUENTIAL_SCAN: u32 = 0x0800_0000;
        OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_SEQUENTIAL_SCAN)
            .open(path)
    }
    #[cfg(not(windows))]
    {
        File::open(path)
    }
}

/// Buffered file writer that periodically commits dirty OS cache pages to storage every
/// `sync_interval` bytes, preventing multi-second kernel write-throttling stalls on 2.5 GB+ files.
struct PacedFileWriter {
    file: File,
    buf: Vec<u8>,
    unsynced_bytes: u64,
    sync_interval: u64,
}

impl PacedFileWriter {
    const BUF_CAP: usize = 1024 * 1024;

    fn new(file: File, sync_interval: u64) -> Self {
        Self {
            file,
            buf: Vec::with_capacity(Self::BUF_CAP),
            unsynced_bytes: 0,
            sync_interval,
        }
    }

    fn flush_buf(&mut self) -> io::Result<()> {
        if !self.buf.is_empty() {
            self.file.write_all(&self.buf)?;
            self.unsynced_bytes = self.unsynced_bytes.saturating_add(self.buf.len() as u64);
            self.buf.clear();
            self.maybe_sync()?;
        }
        Ok(())
    }

    fn maybe_sync(&mut self) -> io::Result<()> {
        if self.sync_interval > 0 && self.unsynced_bytes >= self.sync_interval {
            self.file.sync_data()?;
            self.unsynced_bytes = 0;
        }
        Ok(())
    }

    fn set_len(&mut self, size: u64) -> io::Result<()> {
        self.flush_buf()?;
        self.unsynced_bytes = 0;
        self.file.set_len(size)
    }

    fn sync_final(&mut self) -> io::Result<()> {
        self.flush_buf()?;
        if self.unsynced_bytes > 0 {
            self.file.sync_data()?;
            self.unsynced_bytes = 0;
        }
        Ok(())
    }
}

impl Write for PacedFileWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() >= Self::BUF_CAP {
            self.flush_buf()?;
            self.file.write_all(data)?;
            self.unsynced_bytes = self.unsynced_bytes.saturating_add(data.len() as u64);
            self.maybe_sync()?;
            return Ok(data.len());
        }
        if self.buf.len() + data.len() > Self::BUF_CAP {
            self.flush_buf()?;
        }
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flush_buf()
    }
}

impl Seek for PacedFileWriter {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.flush_buf()?;
        self.unsynced_bytes = 0;
        self.file.seek(pos)
    }
}

/// Expands all staged source items into a flat manifest of files using up to 4
/// parallel directory-walker threads for large trees, periodically reporting discovery
/// progress and honoring Pause/Cancel without locking.
fn expand_sources_to_manifest(
    ctx: &TaskCtx<'_>,
    sources: &[BackupSourceItem],
) -> Result<Vec<BackupManifestFile>, ()> {
    let mut files = Vec::new();
    let mut dir_seeds: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut used_roots: HashMap<String, usize> = HashMap::new();

    for src in sources {
        ctx.check_control()?;
        let base_name = if src.name.is_empty() {
            src.path
                .file_name()
                .map_or_else(|| "item".to_string(), |s| s.to_string_lossy().into_owned())
        } else {
            src.name.clone()
        };
        let count = used_roots.entry(base_name.clone()).or_insert(0);
        *count += 1;
        let unique_root = if *count == 1 {
            base_name
        } else {
            format!("{base_name}_{count}")
        };

        if !src.path.is_dir() {
            let size = fs::metadata(&src.path).map_or(src.allocated_bytes, |m| m.len());
            files.push(BackupManifestFile {
                source_path: src.path.clone(),
                relative_path: PathBuf::from(&unique_root),
                expected_bytes: size,
                state: FileCheckpointState::Pending,
            });
        } else {
            dir_seeds.push((src.path.clone(), PathBuf::from(&unique_root)));
        }
    }

    if dir_seeds.is_empty() {
        return Ok(files);
    }

    struct WalkQueue {
        dirs: Vec<(PathBuf, PathBuf)>,
        active_workers: usize,
        cancelled: bool,
    }

    let walk_state = (
        Mutex::new(WalkQueue {
            dirs: dir_seeds,
            active_workers: 0,
            cancelled: false,
        }),
        Condvar::new(),
    );
    let results = Mutex::new(files);
    let discovered = AtomicUsize::new(0);
    let last_ui_ms = AtomicU64::new(0);
    let started = Instant::now();
    let worker_count = if sources.iter().any(|s| is_sequential_media_path(&s.path)) {
        1usize
    } else {
        4usize
    };

    thread::scope(|scope| {
        for _ in 0..worker_count {
            scope.spawn(|| {
                let mut local_files: Vec<BackupManifestFile> = Vec::with_capacity(256);
                let mut local_subdirs: Vec<(PathBuf, PathBuf)> = Vec::new();
                loop {
                    let next_dir = {
                        let mut guard = walk_state.0.lock().unwrap_or_else(|e| e.into_inner());
                        loop {
                            if guard.cancelled {
                                return;
                            }
                            if let Some(item) = guard.dirs.pop() {
                                guard.active_workers += 1;
                                break Some(item);
                            }
                            if guard.active_workers == 0 {
                                walk_state.1.notify_all();
                                break None;
                            }
                            guard = walk_state.1.wait(guard).unwrap_or_else(|e| e.into_inner());
                        }
                    };
                    let Some((dir_path, rel_dir)) = next_dir else {
                        break;
                    };

                    if ctx.check_control().is_err() {
                        let mut guard = walk_state.0.lock().unwrap_or_else(|e| e.into_inner());
                        guard.cancelled = true;
                        guard.active_workers -= 1;
                        walk_state.1.notify_all();
                        return;
                    }

                    if let Ok(entries) = fs::read_dir(&dir_path) {
                        for entry in entries.flatten() {
                            let Ok(ft) = entry.file_type() else {
                                continue;
                            };
                            if ft.is_symlink() {
                                continue;
                            }
                            let child_path = entry.path();
                            let child_rel = rel_dir.join(entry.file_name());
                            if ft.is_dir() {
                                local_subdirs.push((child_path, child_rel));
                            } else if ft.is_file() {
                                let size = entry.metadata().map_or(0, |m| m.len());
                                local_files.push(BackupManifestFile {
                                    source_path: child_path,
                                    relative_path: child_rel,
                                    expected_bytes: size,
                                    state: FileCheckpointState::Pending,
                                });
                            }
                        }
                    }

                    if !local_files.is_empty() {
                        let total =
                            discovered.fetch_add(local_files.len(), Ordering::Relaxed)
                                + local_files.len();
                        let now_ms = started.elapsed().as_millis() as u64;
                        let prev = last_ui_ms.load(Ordering::Relaxed);
                        if now_ms.saturating_sub(prev) >= 60
                            && last_ui_ms
                                .compare_exchange(prev, now_ms, Ordering::Relaxed, Ordering::Relaxed)
                                .is_ok()
                        {
                            ctx.update(|s| {
                                s.current_file_name =
                                    format!("Scanning source files ({total})…");
                                s.total_files = total;
                            });
                        }
                        if local_files.len() >= 512 {
                            results
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .append(&mut local_files);
                        }
                    }

                    {
                        let mut guard = walk_state.0.lock().unwrap_or_else(|e| e.into_inner());
                        guard.active_workers -= 1;
                        if !local_subdirs.is_empty() {
                            guard.dirs.append(&mut local_subdirs);
                            walk_state.1.notify_all();
                        } else if guard.dirs.is_empty() && guard.active_workers == 0 {
                            walk_state.1.notify_all();
                        }
                    }
                }
                if !local_files.is_empty() {
                    results
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .append(&mut local_files);
                }
            });
        }
    });

    if walk_state.0.lock().unwrap_or_else(|e| e.into_inner()).cancelled {
        return Err(());
    }
    Ok(results.into_inner().unwrap_or_else(|e| e.into_inner()))
}

/// Sliding-window throughput estimator (1.5-second horizon sampled every 80 ms)
/// that tracks real committed I/O rate without lagging on stale cache bursts.
struct SpeedMeter {
    started: Instant,
    last_sample: Instant,
    pending_bytes: u64,
    window_bytes: u64,
    samples: VecDeque<(Instant, u64)>,
    last_total: u64,
    smoothed_bps: f64,
}

impl SpeedMeter {
    fn new() -> Self {
        let now = Instant::now();
        let mut samples = VecDeque::with_capacity(24);
        samples.push_back((now, 0));
        Self {
            started: now,
            last_sample: now,
            pending_bytes: 0,
            window_bytes: 0,
            samples,
            last_total: 0,
            smoothed_bps: 0.0,
        }
    }

    fn record_total(&mut self, total: u64) -> f64 {
        let delta = total.saturating_sub(self.last_total);
        self.last_total = total;
        self.record(delta)
    }

    fn record(&mut self, bytes: u64) -> f64 {
        self.pending_bytes = self.pending_bytes.saturating_add(bytes);
        let now = Instant::now();
        if now.duration_since(self.last_sample) >= Duration::from_millis(80) {
            let chunk = self.pending_bytes;
            self.pending_bytes = 0;
            self.last_sample = now;
            self.window_bytes = self.window_bytes.saturating_add(chunk);
            self.samples.push_back((now, chunk));

            while self.samples.len() > 2 {
                if let Some(&(oldest_t, oldest_b)) = self.samples.front() {
                    if now.duration_since(oldest_t) > Duration::from_millis(1500) {
                        self.samples.pop_front();
                        self.window_bytes = self.window_bytes.saturating_sub(oldest_b);
                        continue;
                    }
                }
                break;
            }

            let anchor = self
                .samples
                .front()
                .map_or(self.started, |(t, _)| *t);
            let span = now.duration_since(anchor).as_secs_f64().max(0.02);
            let window_bps = self.window_bytes as f64 / span;
            self.smoothed_bps = if self.smoothed_bps <= 1.0 {
                window_bps
            } else {
                self.smoothed_bps * 0.35 + window_bps * 0.65
            };
        } else if self.smoothed_bps <= 1.0 {
            let total_elapsed = now.duration_since(self.started).as_secs_f64().max(0.02);
            return (self.window_bytes.saturating_add(self.pending_bytes)) as f64 / total_elapsed;
        }
        self.smoothed_bps
    }
}

fn run_backend_backup_job(
    ctx: &TaskCtx<'_>,
    req: BackupRequest,
    source_backend: Arc<dyn StorageOpsBackend>,
    dest_backend: Arc<dyn StorageOpsBackend>,
) {
    let target_path = resolve_backup_target_path(&req);
    ctx.update(|s| {
        s.current_file_name = "Scanning remote sources…".to_string();
    });

    let mut entries = Vec::new();
    let mut walk_skipped_sources = 0usize;
    for src in &req.sources {
        loop {
            if ctx.check_control().is_err() {
                ctx.update(|s| {
                    s.status = TaskStatus::Cancelled;
                    s.current_file_name = "Cancelled — source files untouched".to_string();
                });
                return;
            }
            match source_backend.walk_source(src) {
                Ok(mut walked) => {
                    entries.append(&mut walked);
                    break;
                }
                Err(err) => {
                    let detail = classify_io_error(&src.path, &err);
                    match ctx.wait_error(detail) {
                        ErrorDecision::Retry => continue,
                        ErrorDecision::Skip => {
                            walk_skipped_sources += 1;
                            break;
                        }
                        ErrorDecision::Cancel => {
                            ctx.update(|s| {
                                s.status = TaskStatus::Cancelled;
                                s.current_file_name =
                                    "Cancelled — source files untouched".to_string();
                            });
                            return;
                        }
                    }
                }
            }
        }
    }

    let total_bytes: u64 = entries
        .iter()
        .map(|e| e.size_bytes)
        .fold(0u64, u64::saturating_add);
    let total_files = entries.len().saturating_add(walk_skipped_sources);

    ctx.update(|s| {
        s.status = TaskStatus::Running;
        s.total_bytes = total_bytes;
        s.total_files = total_files;
        s.completed_bytes = 0;
        s.completed_files = 0;
        s.skipped_files = walk_skipped_sources;
    });

    let same_endpoint = Arc::ptr_eq(&source_backend, &dest_backend);
    let mut meter = SpeedMeter::new();
    let mut completed_bytes = 0u64;
    let mut completed_files = 0usize;
    let mut skipped_files = walk_skipped_sources;

    let outcome: Result<(), ()> = match req.mode {
        BackupMode::Copy => (|| {
            if let Err(err) = dest_backend.mkdir_all(&target_path) {
                let _ = ctx.wait_error(classify_io_error(&target_path, &err));
                return Err(());
            }
            let mut buf = vec![0u8; 256 * 1024];
            for entry in &entries {
                if ctx.check_control().is_err() {
                    return Err(());
                }
                let rel_str = entry.relative_path.to_string_lossy();
                let rel_segments: Vec<&str> = rel_str
                    .split(['/', '\\'])
                    .filter(|s| !s.is_empty() && *s != ".")
                    .collect();
                let dst_path = troy_model::join_path_segments_preserving_style(
                    &target_path,
                    rel_segments.iter().copied(),
                    troy_model::SourceKind::Folder,
                );
                let display_name = if troy_model::is_posix_path_str(
                    &target_path.to_string_lossy(),
                    troy_model::SourceKind::Folder,
                ) {
                    rel_segments.join("/")
                } else {
                    entry.relative_path.to_string_lossy().into_owned()
                };
                ctx.update(|s| {
                    s.current_file_name = display_name.clone();
                    s.current_file_bytes = 0;
                    s.current_file_total = entry.size_bytes;
                });

                loop {
                    if ctx.check_control().is_err() {
                        return Err(());
                    }
                    if let Some(parent) = dst_path.parent() {
                        let _ = dest_backend.mkdir_all(parent);
                    }
                    // Attempt endpoint-native server-side copy when source and dest share a backend.
                    if same_endpoint {
                        if let Ok(ServerSideTransferOutcome::Completed) = dest_backend
                            .try_server_side_copy_or_move(&entry.source_path, &dst_path, false)
                        {
                            completed_bytes = completed_bytes.saturating_add(entry.size_bytes);
                            completed_files += 1;
                            let bps = meter.record(entry.size_bytes);
                            let eta = if bps > 1.0 && total_bytes > completed_bytes {
                                Some((total_bytes - completed_bytes) as f64 / bps)
                            } else {
                                Some(0.0)
                            };
                            ctx.update(|s| {
                                s.completed_bytes = completed_bytes;
                                s.completed_files = completed_files;
                                s.current_file_bytes = entry.size_bytes;
                                s.speed_bytes_per_sec = bps;
                                s.eta_secs = eta;
                            });
                            break;
                        }
                    }

                    let xfer_res: io::Result<u64> = (|| {
                        let mut reader = source_backend.open_read(&entry.source_path)?;
                        let mut writer =
                            dest_backend.create_write_stream(&dst_path, Some(entry.size_bytes))?;
                        let mut file_done = 0u64;
                        loop {
                            if ctx.check_control().is_err() {
                                let _ = writer.abort();
                                return Err(io::Error::new(
                                    io::ErrorKind::Interrupted,
                                    "cancelled",
                                ));
                            }
                            let n = reader.read(&mut buf)?;
                            if n == 0 {
                                break;
                            }
                            if let Err(werr) = writer.write_all(&buf[..n]) {
                                let _ = writer.abort();
                                return Err(werr);
                            }
                            file_done = file_done.saturating_add(n as u64);
                            completed_bytes = completed_bytes.saturating_add(n as u64);
                            let bps = meter.record(n as u64);
                            let eta = if bps > 1.0 && total_bytes > completed_bytes {
                                Some((total_bytes - completed_bytes) as f64 / bps)
                            } else {
                                Some(0.0)
                            };
                            ctx.update(|s| {
                                s.completed_bytes = completed_bytes;
                                s.current_file_bytes = file_done;
                                s.speed_bytes_per_sec = bps;
                                s.eta_secs = eta;
                            });
                        }
                        writer.commit()?;
                        let ver = dest_backend.verify_target(&dst_path, Some(file_done))?;
                        if !ver.exists || ver.size_bytes != file_done {
                            return Err(io::Error::other(format!(
                                "target verification failed for {} (expected {} bytes, got {})",
                                dst_path.display(),
                                file_done,
                                ver.size_bytes
                            )));
                        }
                        Ok(file_done)
                    })();

                    match xfer_res {
                        Ok(_) => {
                            completed_files += 1;
                            ctx.update(|s| {
                                s.completed_files = completed_files;
                            });
                            break;
                        }
                        Err(err) if err.kind() == io::ErrorKind::Interrupted => return Err(()),
                        Err(err) => {
                            let detail = classify_io_error(&entry.source_path, &err);
                            match ctx.wait_error(detail) {
                                ErrorDecision::Retry => continue,
                                ErrorDecision::Skip => {
                                    skipped_files += 1;
                                    ctx.update(|s| {
                                        s.skipped_files = skipped_files;
                                    });
                                    break;
                                }
                                ErrorDecision::Cancel => return Err(()),
                            }
                        }
                    }
                }
            }
            Ok(())
        })(),
        BackupMode::Zip(level) => (|| {
            if let Some(parent) = target_path.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = dest_backend.mkdir_all(parent);
                }
            }
            let stream = match dest_backend.create_write_stream(&target_path, None) {
                Ok(s) => s,
                Err(err) => {
                    let _ = ctx.wait_error(classify_io_error(&target_path, &err));
                    return Err(());
                }
            };
            let mut zip = StreamingZipWriter::new(stream);

            for entry in &entries {
                if ctx.check_control().is_err() {
                    let _ = zip.into_inner().abort();
                    return Err(());
                }
                let archive_name = entry.relative_path.to_string_lossy().replace('\\', "/");
                ctx.update(|s| {
                    s.current_file_name = archive_name.clone();
                    s.current_file_bytes = 0;
                    s.current_file_total = entry.size_bytes;
                });

                let mut reader = loop {
                    match source_backend.open_read(&entry.source_path) {
                        Ok(r) => break Some(r),
                        Err(err) => {
                            let detail = classify_io_error(&entry.source_path, &err);
                            match ctx.wait_error(detail) {
                                ErrorDecision::Retry => continue,
                                ErrorDecision::Skip => {
                                    skipped_files += 1;
                                    ctx.update(|s| {
                                        s.skipped_files = skipped_files;
                                    });
                                    break None;
                                }
                                ErrorDecision::Cancel => {
                                    let _ = zip.into_inner().abort();
                                    return Err(());
                                }
                            }
                        }
                    }
                };
                let Some(ref mut reader) = reader else {
                    continue;
                };

                let mut file_done = 0u64;
                let write_res = zip.write_stream(&archive_name, reader, level, |delta| {
                    if ctx.check_control().is_err() {
                        return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
                    }
                    file_done = file_done.saturating_add(delta);
                    completed_bytes = completed_bytes.saturating_add(delta);
                    let bps = meter.record(delta);
                    let eta = if bps > 1.0 && total_bytes > completed_bytes {
                        Some((total_bytes - completed_bytes) as f64 / bps)
                    } else {
                        Some(0.0)
                    };
                    ctx.update(|s| {
                        s.completed_bytes = completed_bytes;
                        s.current_file_bytes = file_done;
                        s.speed_bytes_per_sec = bps;
                        s.eta_secs = eta;
                    });
                    Ok(())
                });

                if let Err(err) = write_res {
                    let _ = zip.into_inner().abort();
                    if err.kind() != io::ErrorKind::Interrupted {
                        let _ = ctx.wait_error(classify_io_error(&entry.source_path, &err));
                    }
                    return Err(());
                }

                completed_files += 1;
                ctx.update(|s| {
                    s.completed_files = completed_files;
                });
            }

            let stream = match zip.finish() {
                Ok(s) => s,
                Err(err) => {
                    let _ = ctx.wait_error(classify_io_error(&target_path, &err));
                    return Err(());
                }
            };
            if let Err(err) = stream.commit() {
                let _ = ctx.wait_error(classify_io_error(&target_path, &err));
                return Err(());
            }
            match dest_backend.verify_target(&target_path, None) {
                Ok(ver) if ver.exists && ver.size_bytes > 0 => Ok(()),
                Ok(_) => {
                    let err = io::Error::other("streaming archive verification failed");
                    let _ = ctx.wait_error(classify_io_error(&target_path, &err));
                    Err(())
                }
                Err(err) => {
                    let _ = ctx.wait_error(classify_io_error(&target_path, &err));
                    Err(())
                }
            }
        })(),
    };

    match outcome {
        Ok(()) => {
            let mut note: Option<String> = None;
            if req.delete_originals_after {
                if skipped_files > 0 {
                    note = Some(format!(
                        "Completed ({skipped_files} file(s) skipped — originals kept)"
                    ));
                } else if ctx.check_control().is_err() {
                    note = Some("Completed — originals kept (cancelled)".to_string());
                } else {
                    ctx.update(|s| {
                        s.current_file_name = "Removing original files…".to_string();
                    });
                    let orig_items: Vec<(PathBuf, u64)> = req
                        .sources
                        .iter()
                        .map(|s| (s.path.clone(), s.allocated_bytes))
                        .collect();
                    let mut allowed = Vec::new();
                    let mut protected_failed = Vec::new();
                    for (p, sz) in orig_items {
                        match source_backend.is_protected_path(&p) {
                            Ok(()) => allowed.push((p, sz)),
                            Err(reason) => protected_failed.push((p, reason)),
                        }
                    }
                    let mut report = if allowed.is_empty() {
                        DeleteBatchReport::default()
                    } else {
                        source_backend.delete_batch(&allowed, DeleteMode::Permanent)
                    };
                    report.failed.extend(protected_failed);
                    let failed_n = report.failed.len();
                    ctx.push_completed_delete(report);
                    note = Some(if failed_n == 0 {
                        "Completed — originals deleted".to_string()
                    } else {
                        format!("Completed — backup saved ({failed_n} original(s) could not be deleted)")
                    });
                }
            }
            ctx.update(|s| {
                s.status = if skipped_files > 0 {
                    TaskStatus::CompletedWithSkipped {
                        skipped: skipped_files,
                    }
                } else {
                    TaskStatus::Completed
                };
                s.completed_bytes = s.total_bytes.max(completed_bytes);
                s.completed_files = total_files.saturating_sub(skipped_files);
                s.skipped_files = skipped_files;
                s.speed_bytes_per_sec = 0.0;
                s.eta_secs = Some(0.0);
                s.current_file_name = note.unwrap_or_else(|| "Completed".to_string());
            });
        }
        Err(()) => {
            let _ = dest_backend.remove_target_cleanup(&target_path);
            ctx.update(|s| {
                s.status = TaskStatus::Cancelled;
                s.speed_bytes_per_sec = 0.0;
                s.eta_secs = None;
                s.current_file_name = "Cancelled — source files untouched".to_string();
            });
        }
    }
}

fn run_backend_delete_job(
    ctx: &TaskCtx<'_>,
    items: Vec<(PathBuf, u64)>,
    mode: DeleteMode,
    backend: &dyn StorageOpsBackend,
) {
    let total_items = items.len();
    ctx.update(|s| {
        s.status = TaskStatus::Running;
        s.total_files = total_items;
    });

    let mut report = DeleteBatchReport::default();
    let mut completed_bytes = 0u64;
    let mut completed_files = 0usize;
    let mut skipped_files = 0usize;

    for (path, bytes) in items {
        if ctx.check_control().is_err() {
            ctx.push_completed_delete(report);
            ctx.update(|s| {
                s.status = TaskStatus::Cancelled;
                s.current_file_name = "Cancelled".to_string();
            });
            return;
        }
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("item")
            .to_string();
        ctx.update(|s| {
            s.current_file_name = name;
            s.current_file_total = bytes;
        });

        if let Err(reason) = backend.is_protected_path(&path) {
            report.failed.push((path, reason));
            skipped_files += 1;
        } else {
            let batch_res = backend.delete_batch(&[(path.clone(), bytes)], mode);
            report.total_freed_bytes = report
                .total_freed_bytes
                .saturating_add(batch_res.total_freed_bytes);
            if !batch_res.succeeded.is_empty() {
                report.succeeded.extend(batch_res.succeeded);
                completed_bytes = completed_bytes.saturating_add(bytes);
                completed_files += 1;
            } else {
                report.failed.extend(batch_res.failed);
                skipped_files += 1;
            }
        }
        ctx.update(|s| {
            s.completed_bytes = completed_bytes;
            s.completed_files = completed_files;
            s.skipped_files = skipped_files;
            s.current_file_bytes = bytes;
        });
    }

    ctx.push_completed_delete(report);
    ctx.update(|s| {
        s.status = if skipped_files > 0 {
            TaskStatus::CompletedWithSkipped {
                skipped: skipped_files,
            }
        } else {
            TaskStatus::Completed
        };
        s.eta_secs = Some(0.0);
        s.current_file_name = "Completed".to_string();
    });
}

fn run_backup_job(ctx: &TaskCtx<'_>, req: BackupRequest, cp_path: Option<&Path>) {
    let target_path = resolve_backup_target_path(&req);

    ctx.update(|s| {
        s.current_file_name = "Scanning files to back up…".to_string();
    });

    let Ok(manifest_files) = expand_sources_to_manifest(ctx, &req.sources) else {
        cleanup_checkpoint_files(cp_path);
        ctx.update(|s| {
            s.status = TaskStatus::Cancelled;
            s.completed_bytes = 0;
            s.buffered_bytes = 0;
            s.ram_batch_active = false;
            s.completed_files = 0;
            s.speed_bytes_per_sec = 0.0;
            s.eta_secs = None;
            s.current_file_name = match req.mode {
                BackupMode::Copy => "Incomplete copy cleaned up — source files untouched",
                BackupMode::Zip(_) => "Incomplete archive cleaned up — source files untouched",
            }
            .to_string();
        });
        return;
    };
    let total_bytes: u64 = manifest_files
        .iter()
        .map(|f| f.expected_bytes)
        .fold(0u64, u64::saturating_add);
    let total_files = manifest_files.len();

    let mut checkpoint = BackupCheckpoint {
        job_id: ctx.task_id,
        mode: req.mode,
        destination_path: target_path.clone(),
        total_bytes,
        files: manifest_files,
    };

    ctx.update(|s| {
        s.status = TaskStatus::Running;
        s.total_bytes = total_bytes;
        s.total_files = total_files;
        s.completed_bytes = 0;
        s.buffered_bytes = 0;
        s.ram_batch_active = false;
        s.completed_files = 0;
        s.skipped_files = 0;
    });

    let outcome = match req.mode {
        BackupMode::Copy => run_copy_backup(ctx, &mut checkpoint, cp_path),
        BackupMode::Zip(level) => run_zip_backup(ctx, &mut checkpoint, level, cp_path),
    };

    match outcome {
        Ok(skipped) => {
            cleanup_checkpoint_files(cp_path);
            let mut post_delete_note: Option<String> = None;
            if req.delete_originals_after {
                if skipped > 0 {
                    post_delete_note = Some(format!(
                        "Completed ({skipped} file(s) skipped — originals kept)"
                    ));
                } else if ctx.check_control().is_err() {
                    post_delete_note =
                        Some("Completed — backup saved (original deletion cancelled)".to_string());
                } else {
                    ctx.update(|s| {
                        s.ram_batch_active = false;
                        s.current_file_name = "Removing original files…".to_string();
                    });
                    let orig_items: Vec<(PathBuf, u64)> = req
                        .sources
                        .iter()
                        .map(|s| (s.path.clone(), s.allocated_bytes))
                        .collect();
                    let policy = crate::safety::OsSystemPathsPolicy::current();
                    let del_report = delete_originals_transactionally(ctx, orig_items, &policy);
                    match del_report {
                        Some(report) => {
                            let failed_n = report.failed.len();
                            ctx.push_completed_delete(report);
                            post_delete_note = Some(if failed_n == 0 {
                                "Completed — originals deleted".to_string()
                            } else {
                                format!(
                                    "Completed — backup saved ({failed_n} original(s) could not be deleted)"
                                )
                            });
                        }
                        None => {
                            post_delete_note = Some(
                                "Completed — backup saved (originals restored on cancel)"
                                    .to_string(),
                            );
                        }
                    }
                }
            }
            ctx.update(|s| {
                s.status = if skipped == 0 {
                    TaskStatus::Completed
                } else {
                    TaskStatus::CompletedWithSkipped { skipped }
                };
                s.completed_bytes = s.total_bytes;
                s.buffered_bytes = s.total_bytes;
                s.ram_batch_active = false;
                s.current_file_bytes = s.current_file_total;
                s.speed_bytes_per_sec = 0.0;
                s.eta_secs = Some(0.0);
                s.current_file_name = post_delete_note.unwrap_or_else(|| {
                    if skipped == 0 {
                        "Completed successfully".to_string()
                    } else {
                        format!("Completed ({skipped} file(s) skipped)")
                    }
                });
            });
        }
        Err(cleanup_warning) => {
            cleanup_checkpoint_files(cp_path);
            ctx.update(|s| {
                s.status = TaskStatus::Cancelled;
                s.completed_bytes = 0;
                s.buffered_bytes = 0;
                s.ram_batch_active = false;
                s.completed_files = 0;
                s.speed_bytes_per_sec = 0.0;
                s.eta_secs = None;
                s.current_file_name = match cleanup_warning {
                    Some(warn) => format!("Cancelled — cleanup warning: {warn}"),
                    None => match req.mode {
                        BackupMode::Copy => "Incomplete copy cleaned up — source files untouched",
                        BackupMode::Zip(_) => {
                            "Incomplete archive cleaned up — source files untouched"
                        }
                    }
                    .to_string(),
                };
            });
        }
    }
}

/// Tracks every directory, partial file, and created target file written during a Copy backup
/// so cancellation wipes 100% of traces whether targeting a new folder or an existing folder.
struct CopyRollbackTracker {
    dest_root: PathBuf,
    created_root: bool,
    created_ancestors: Vec<PathBuf>,
    created_subdirs: Mutex<Vec<PathBuf>>,
    created_files: Mutex<Vec<PathBuf>>,
    touched_parts: Mutex<Vec<PathBuf>>,
}

impl CopyRollbackTracker {
    fn new(dest_root: PathBuf) -> Self {
        let created_root = !dest_root.exists();
        let created_ancestors = if created_root {
            collect_missing_ancestors(&dest_root)
        } else {
            Vec::new()
        };
        Self {
            dest_root,
            created_root,
            created_ancestors,
            created_subdirs: Mutex::new(Vec::new()),
            created_files: Mutex::new(Vec::new()),
            touched_parts: Mutex::new(Vec::new()),
        }
    }

    fn record_missing_subdirs(&self, parent: &Path) {
        if self.created_root {
            return;
        }
        let mut missing = Vec::new();
        let mut cur = parent.to_path_buf();
        while cur != self.dest_root && !cur.exists() {
            missing.push(cur.clone());
            if !cur.pop() {
                break;
            }
        }
        if !missing.is_empty() {
            let mut guard = self.created_subdirs.lock().unwrap_or_else(|e| e.into_inner());
            guard.extend(missing);
        }
    }

    fn record_before_write(&self, dest_file: &Path, part_path: Option<&Path>) {
        if self.created_root {
            return;
        }
        if let Some(part) = part_path {
            self.touched_parts
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(part.to_path_buf());
        }
        if !dest_file.exists() {
            self.created_files
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(dest_file.to_path_buf());
        }
    }

    fn rollback(&self) -> Result<(), String> {
        if self.created_root {
            let res = force_remove_dir_all_with_retry(&self.dest_root);
            if self.created_ancestors.len() > 1 {
                cleanup_empty_ancestors(&self.created_ancestors[1..]);
            }
            return res;
        }

        let mut first_err: Option<String> = None;
        let parts: Vec<PathBuf> = self
            .touched_parts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        for p in parts.iter().rev() {
            if let Err(e) = force_remove_file_with_retry(p) {
                if first_err.is_none() {
                    first_err = Some(e);
                }
            }
        }

        let files: Vec<PathBuf> = self
            .created_files
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        for f in files.iter().rev() {
            if let Err(e) = force_remove_file_with_retry(&part_file_path(f)) {
                if first_err.is_none() {
                    first_err = Some(e);
                }
            }
            if let Err(e) = force_remove_file_with_retry(f) {
                if first_err.is_none() {
                    first_err = Some(e);
                }
            }
        }

        // Remove all newly-created subdirectories deepest-first (preserving pre-existing files).
        let mut subdirs: Vec<PathBuf> = self
            .created_subdirs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        subdirs.sort_by(|a, b| {
            b.components()
                .count()
                .cmp(&a.components().count())
                .then_with(|| b.cmp(a))
        });
        subdirs.dedup();
        for dir in &subdirs {
            if dir != &self.dest_root {
                let _ = force_remove_empty_dir_with_retry(dir);
            }
        }
        // Also walk parents of removed files up to dest_root in case any intermediate dir became empty.
        for f in files.iter().rev() {
            let mut cur = f.parent();
            while let Some(dir) = cur {
                if dir == self.dest_root {
                    break;
                }
                if force_remove_empty_dir_with_retry(dir).is_err() {
                    break;
                }
                cur = dir.parent();
            }
        }

        match first_err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

fn run_copy_backup(
    ctx: &TaskCtx<'_>,
    checkpoint: &mut BackupCheckpoint,
    cp_path: Option<&Path>,
) -> Result<usize, Option<String>> {
    let dest_root = checkpoint.destination_path.clone();
    let tracker = CopyRollbackTracker::new(dest_root.clone());
    match run_copy_backup_inner(ctx, checkpoint, cp_path, &dest_root, &tracker) {
        Ok(skipped) => Ok(skipped),
        Err(()) => {
            ctx.update(|s| {
                s.ram_batch_active = false;
                s.speed_bytes_per_sec = 0.0;
                s.eta_secs = None;
                s.current_file_name = "Cleaning up partial copy…".to_string();
            });
            let warn = tracker.rollback().err();
            Err(warn)
        }
    }
}

fn ensure_parent_dir_cached(
    dest_file: &Path,
    last_dir: &mut Option<PathBuf>,
    created_dirs: &Mutex<HashSet<PathBuf>>,
    tracker: &CopyRollbackTracker,
) -> Result<(), (PathBuf, io::Error)> {
    let Some(parent) = dest_file.parent() else {
        return Ok(());
    };
    if last_dir.as_deref() == Some(parent) {
        return Ok(());
    }
    {
        let cache = created_dirs.lock().unwrap_or_else(|e| e.into_inner());
        if cache.contains(parent) {
            *last_dir = Some(parent.to_path_buf());
            return Ok(());
        }
    }
    tracker.record_missing_subdirs(parent);
    fs::create_dir_all(parent).map_err(|e| (parent.to_path_buf(), e))?;
    {
        let mut cache = created_dirs.lock().unwrap_or_else(|e| e.into_inner());
        cache.insert(parent.to_path_buf());
    }
    *last_dir = Some(parent.to_path_buf());
    Ok(())
}

enum RamReadOutcome {
    Buffered(Vec<u8>),
    TooLargeOrOom,
    IoError(io::Error),
}

/// Reads a single source file completely into RAM with `try_reserve_exact` OOM safety,
/// strict upper size bound (handling concurrently growing files), and chunked progress/cancel checks.
fn read_file_into_ram_bounded<F>(
    src: &Path,
    expected_bytes: u64,
    max_bytes: u64,
    mut on_chunk: F,
) -> RamReadOutcome
where
    F: FnMut(u64) -> io::Result<()>,
{
    if expected_bytes > max_bytes {
        return RamReadOutcome::TooLargeOrOom;
    }
    let Ok(cap) = usize::try_from(expected_bytes) else {
        return RamReadOutcome::TooLargeOrOom;
    };
    let mut data: Vec<u8> = Vec::new();
    if cap > 0 && data.try_reserve_exact(cap).is_err() {
        return RamReadOutcome::TooLargeOrOom;
    }

    let mut reader = match open_source_sequential(src) {
        Ok(f) => f,
        Err(e) => return RamReadOutcome::IoError(e),
    };
    let mut scratch = [0u8; 256 * 1024];
    loop {
        match reader.read(&mut scratch) {
            Ok(0) => return RamReadOutcome::Buffered(data),
            Ok(n) => {
                if (data.len() as u64).saturating_add(n as u64) > max_bytes {
                    return RamReadOutcome::TooLargeOrOom;
                }
                if data.try_reserve(n).is_err() {
                    return RamReadOutcome::TooLargeOrOom;
                }
                data.extend_from_slice(&scratch[..n]);
                if let Err(e) = on_chunk(n as u64) {
                    return RamReadOutcome::IoError(e);
                }
            }
            Err(e) => return RamReadOutcome::IoError(e),
        }
    }
}

/// Writes an in-memory file buffer to disk in 512 KiB slices with optional `.troy_part` staging,
/// paced syncing for large files, and immediate cancellation support.
fn write_ram_slice_to_file<F>(
    data: &[u8],
    dest: &Path,
    part: Option<&Path>,
    dest_is_new_root: bool,
    sync_interval: u64,
    mut on_chunk: F,
) -> Result<(), (PathBuf, io::Error)>
where
    F: FnMut(u64) -> io::Result<()>,
{
    const WRITE_SLICE: usize = 512 * 1024;
    let target_write = part.unwrap_or(dest);
    let raw_writer = File::create(target_write).map_err(|e| (target_write.to_path_buf(), e))?;

    if sync_interval > 0 {
        let mut writer = PacedFileWriter::new(raw_writer, sync_interval);
        for chunk in data.chunks(WRITE_SLICE) {
            writer
                .write_all(chunk)
                .map_err(|e| (target_write.to_path_buf(), e))?;
            on_chunk(chunk.len() as u64).map_err(|e| (target_write.to_path_buf(), e))?;
        }
        writer
            .sync_final()
            .map_err(|e| (target_write.to_path_buf(), e))?;
    } else {
        let mut writer = raw_writer;
        for chunk in data.chunks(WRITE_SLICE) {
            writer
                .write_all(chunk)
                .map_err(|e| (target_write.to_path_buf(), e))?;
            on_chunk(chunk.len() as u64).map_err(|e| (target_write.to_path_buf(), e))?;
        }
        writer
            .flush()
            .map_err(|e| (target_write.to_path_buf(), e))?;
    }

    if let Some(part_path) = part {
        if !dest_is_new_root && dest.exists() {
            let _ = force_remove_file_with_retry(dest);
        }
        fs::rename(part_path, dest).map_err(|e| (dest.to_path_buf(), e))?;
    }
    Ok(())
}

struct BufferedCopyItem {
    idx: usize,
    data: Vec<u8>,
    leased_bytes: u64,
}

fn run_copy_backup_inner(
    ctx: &TaskCtx<'_>,
    checkpoint: &mut BackupCheckpoint,
    cp_path: Option<&Path>,
    dest_root: &Path,
    tracker: &CopyRollbackTracker,
) -> Result<usize, ()> {
    loop {
        ctx.check_control()?;
        match fs::create_dir_all(dest_root) {
            Ok(()) => break,
            Err(e) => match ctx.wait_error(classify_io_error(dest_root, &e)) {
                ErrorDecision::Retry => continue,
                ErrorDecision::Skip | ErrorDecision::Cancel => return Err(()),
            },
        }
    }

    let file_count = checkpoint.files.len();
    let total_bytes = checkpoint.total_bytes;
    let src_sample = checkpoint.files.first().map(|f| f.source_path.as_path());
    let topology = probe_transfer_topology(src_sample, dest_root);
    let sync_interval = dest_sync_interval_bytes(dest_root);
    let created_root = tracker.created_root;

    let completed_bytes_atomic = AtomicU64::new(0);
    let buffered_bytes_atomic = AtomicU64::new(0);
    let completed_files_atomic = AtomicUsize::new(0);
    let skipped_files_atomic = AtomicUsize::new(0);
    let aborted = AtomicBool::new(false);
    let last_ui_ms = AtomicU64::new(0);
    let started = Instant::now();

    let read_meter = Mutex::new(SpeedMeter::new());
    let write_meter = Mutex::new(SpeedMeter::new());
    let created_dirs = Mutex::new({
        let mut set = HashSet::new();
        set.insert(dest_root.to_path_buf());
        set
    });
    let error_gate = Mutex::new(());
    let outcomes = Mutex::new(vec![FileCheckpointState::Pending; file_count]);
    let files_ref = &checkpoint.files;

    // Small files copied into a newly created destination folder skip the extra
    // `.troy_part` + `rename` NTFS metadata roundtrip (full rollback still wipes `dest_root`).
    const DIRECT_WRITE_THRESHOLD: u64 = 1024 * 1024;

    // Choose optimal transfer mode from physical storage topology and live RAM headroom:
    // - Same physical HDD -> strict alternating Read-then-Write waves (zero head bounce!)
    // - Different drives / SSD / Network / Unknown -> overlapped parallel producer-consumer
    //   pipeline (readers & writers run simultaneously at full per-media concurrency!)
    // - Low RAM / high memory load / < 8 small files -> direct streaming.
    let (init_budget, init_global_cap) = current_ram_batch_budget(topology.same_physical_hdd);
    let max_ram_file_bytes = (init_budget / 4).clamp(4 * 1024 * 1024, 32 * 1024 * 1024);
    let mut ram_candidates: Vec<usize> = Vec::new();
    let mut stream_indices: Vec<usize> = Vec::new();
    if init_budget >= MIN_RAM_BATCH_BYTES {
        for (idx, item) in files_ref.iter().enumerate() {
            if item.expected_bytes <= max_ram_file_bytes {
                ram_candidates.push(idx);
            } else {
                stream_indices.push(idx);
            }
        }
    } else {
        stream_indices.extend(0..file_count);
    }

    let batch_mode = select_transfer_mode(topology, init_budget, ram_candidates.len());
    if batch_mode == TransferMode::DirectStreaming && !ram_candidates.is_empty() {
        stream_indices.append(&mut ram_candidates);
        stream_indices.sort_unstable();
    }

    // Phase 1A: Different drives / SSD / Network -> Overlapped Producer-Consumer RAM Pipeline.
    // Readers and writers execute simultaneously at each drive's optimal concurrency while
    // `RamBudgetGate` enforces strict live memory backpressure.
    if batch_mode == TransferMode::OverlappedPipeline && !aborted.load(Ordering::Relaxed) {
        let pipeline_limit = init_budget.min(512 * 1024 * 1024);
        let gate = RamBudgetGate::new(pipeline_limit, init_global_cap);
        let (tx, rx) = crossbeam_channel::bounded::<BufferedCopyItem>(256);
        let next_cand = AtomicUsize::new(0);
        let cand_ref = &ram_candidates;
        let pipe_fallback = Mutex::new(Vec::<usize>::new());
        let r_workers = topology.read_workers.min(cand_ref.len()).max(1);
        let w_workers = topology.write_workers.min(cand_ref.len()).max(1);

        ctx.update(|s| {
            s.ram_batch_active = true;
            s.buffered_bytes = 0;
            s.completed_bytes = 0;
        });

        thread::scope(|scope| {
            let aborted_ref = &aborted;
            let gate_ref = &gate;
            let next_cand_ref = &next_cand;
            let buffered_ref = &buffered_bytes_atomic;
            let completed_ref = &completed_bytes_atomic;
            let comp_files_ref = &completed_files_atomic;
            let skip_files_ref = &skipped_files_atomic;
            let last_ui_ref = &last_ui_ms;
            let outcomes_ref = &outcomes;
            let pipe_fallback_ref = &pipe_fallback;
            let read_meter_ref = &read_meter;
            let write_meter_ref = &write_meter;
            let error_gate_ref = &error_gate;
            let created_dirs_ref = &created_dirs;

            // Spawn parallel reader pool (1 on HDD, 4 on SSD/Unknown, 6 on Network).
            for _ in 0..r_workers {
                let tx_r = tx.clone();
                scope.spawn(move || loop {
                    if aborted_ref.load(Ordering::Relaxed) || ctx.check_control().is_err() {
                        aborted_ref.store(true, Ordering::Relaxed);
                        gate_ref.notify_all();
                        return;
                    }
                    let pos = next_cand_ref.fetch_add(1, Ordering::Relaxed);
                    if pos >= cand_ref.len() {
                        break;
                    }
                    let idx = cand_ref[pos];
                    let item = &files_ref[idx];
                    let dest_file = dest_root.join(&item.relative_path);

                    if item.state == FileCheckpointState::Completed
                        && fs::metadata(&dest_file).is_ok_and(|m| m.len() == item.expected_bytes)
                    {
                        buffered_ref.fetch_add(item.expected_bytes, Ordering::Relaxed);
                        completed_ref.fetch_add(item.expected_bytes, Ordering::Relaxed);
                        comp_files_ref.fetch_add(1, Ordering::Relaxed);
                        outcomes_ref.lock().unwrap_or_else(|e| e.into_inner())[idx] =
                            FileCheckpointState::Completed;
                        continue;
                    }

                    let reserve_sz = item.expected_bytes.max(1);
                    match gate_ref.acquire(reserve_sz, ctx, aborted_ref) {
                        Ok(true) => {}
                        Ok(false) => {
                            pipe_fallback_ref
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .push(idx);
                            continue;
                        }
                        Err(()) => {
                            aborted_ref.store(true, Ordering::Relaxed);
                            gate_ref.notify_all();
                            return;
                        }
                    }

                    let display_name = item.relative_path.to_string_lossy().into_owned();
                    let mut net_retries = 0usize;
                    let mut read_done = false;
                    while !read_done {
                        if aborted_ref.load(Ordering::Relaxed) || ctx.check_control().is_err() {
                            gate_ref.release(reserve_sz);
                            aborted_ref.store(true, Ordering::Relaxed);
                            gate_ref.notify_all();
                            return;
                        }
                        let mut file_read_reported = 0u64;
                        let outcome = read_file_into_ram_bounded(
                            &item.source_path,
                            item.expected_bytes,
                            max_ram_file_bytes,
                            |chunk| {
                                if aborted_ref.load(Ordering::Relaxed)
                                    || ctx.check_control().is_err()
                                {
                                    return Err(io::Error::new(
                                        io::ErrorKind::Interrupted,
                                        "cancelled",
                                    ));
                                }
                                file_read_reported = file_read_reported.saturating_add(chunk);
                                let buf_now = buffered_ref
                                    .fetch_add(chunk, Ordering::Relaxed)
                                    .saturating_add(chunk);
                                let now_ms = started.elapsed().as_millis() as u64;
                                let prev = last_ui_ref.load(Ordering::Relaxed);
                                if now_ms.saturating_sub(prev) >= 50
                                    && last_ui_ref
                                        .compare_exchange(
                                            prev,
                                            now_ms,
                                            Ordering::Relaxed,
                                            Ordering::Relaxed,
                                        )
                                        .is_ok()
                                {
                                    let written_now = completed_ref.load(Ordering::Relaxed);
                                    let bps = if written_now > 0 {
                                        write_meter_ref
                                            .lock()
                                            .unwrap_or_else(|e| e.into_inner())
                                            .record_total(written_now)
                                    } else {
                                        read_meter_ref
                                            .lock()
                                            .unwrap_or_else(|e| e.into_inner())
                                            .record_total(buf_now)
                                    };
                                    let rem = total_bytes.saturating_sub(written_now);
                                    let eta =
                                        if bps > 1.0 { Some(rem as f64 / bps) } else { None };
                                    let cf = comp_files_ref.load(Ordering::Relaxed);
                                    ctx.update(|s| {
                                        s.ram_batch_active = true;
                                        s.current_file_name = format!("Pipelining: {display_name}");
                                        s.buffered_bytes = buf_now;
                                        s.completed_bytes = written_now;
                                        s.completed_files = cf;
                                        s.speed_bytes_per_sec = bps;
                                        s.eta_secs = eta;
                                    });
                                }
                                Ok(())
                            },
                        );

                        match outcome {
                            RamReadOutcome::Buffered(data) => {
                                if tx_r
                                    .send(BufferedCopyItem {
                                        idx,
                                        data,
                                        leased_bytes: reserve_sz,
                                    })
                                    .is_err()
                                {
                                    gate_ref.release(reserve_sz);
                                    aborted_ref.store(true, Ordering::Relaxed);
                                    gate_ref.notify_all();
                                    return;
                                }
                                read_done = true;
                            }
                            RamReadOutcome::TooLargeOrOom => {
                                if file_read_reported > 0 {
                                    buffered_ref.fetch_sub(file_read_reported, Ordering::Relaxed);
                                }
                                gate_ref.release(reserve_sz);
                                pipe_fallback_ref
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .push(idx);
                                read_done = true;
                            }
                            RamReadOutcome::IoError(err) => {
                                if file_read_reported > 0 {
                                    buffered_ref.fetch_sub(file_read_reported, Ordering::Relaxed);
                                }
                                if err.kind() == io::ErrorKind::Interrupted
                                    && err.to_string() == "cancelled"
                                {
                                    gate_ref.release(reserve_sz);
                                    aborted_ref.store(true, Ordering::Relaxed);
                                    gate_ref.notify_all();
                                    return;
                                }
                                if is_transient_network_io_error(&err) && net_retries < 3 {
                                    net_retries += 1;
                                    ctx.update(|s| {
                                        s.current_file_name = format!(
                                            "Network hiccup — retrying ({net_retries}/3): {display_name}"
                                        );
                                    });
                                    thread::sleep(Duration::from_millis(
                                        250 * (1u64 << (net_retries - 1)),
                                    ));
                                    continue;
                                }
                                let _err_guard =
                                    error_gate_ref.lock().unwrap_or_else(|e| e.into_inner());
                                match ctx.wait_error(classify_io_error(&item.source_path, &err)) {
                                    ErrorDecision::Retry => continue,
                                    ErrorDecision::Skip => {
                                        gate_ref.release(reserve_sz);
                                        let sk =
                                            skip_files_ref.fetch_add(1, Ordering::Relaxed) + 1;
                                        let cf =
                                            comp_files_ref.fetch_add(1, Ordering::Relaxed) + 1;
                                        let buf_now = buffered_ref
                                            .fetch_add(item.expected_bytes, Ordering::Relaxed)
                                            .saturating_add(item.expected_bytes);
                                        let done_now = completed_ref
                                            .fetch_add(item.expected_bytes, Ordering::Relaxed)
                                            .saturating_add(item.expected_bytes);
                                        outcomes_ref.lock().unwrap_or_else(|e| e.into_inner())
                                            [idx] = FileCheckpointState::Skipped;
                                        ctx.update(|s| {
                                            s.buffered_bytes = buf_now;
                                            s.completed_bytes = done_now;
                                            s.completed_files = cf;
                                            s.skipped_files = sk;
                                        });
                                        read_done = true;
                                    }
                                    ErrorDecision::Cancel => {
                                        gate_ref.release(reserve_sz);
                                        aborted_ref.store(true, Ordering::Relaxed);
                                        gate_ref.notify_all();
                                        return;
                                    }
                                }
                            }
                        }
                    }
                });
            }
            drop(tx);

            // Spawn parallel writer pool simultaneously draining RAM buffers to destination.
            for _ in 0..w_workers {
                let rx_w = rx.clone();
                scope.spawn(move || {
                    let mut last_dir: Option<PathBuf> = None;
                    while let Ok(BufferedCopyItem {
                        idx,
                        data,
                        leased_bytes,
                    }) = rx_w.recv()
                    {
                        if aborted_ref.load(Ordering::Relaxed) || ctx.check_control().is_err() {
                            drop(data);
                            gate_ref.release(leased_bytes);
                            aborted_ref.store(true, Ordering::Relaxed);
                            gate_ref.notify_all();
                            return;
                        }
                        let item = &files_ref[idx];
                        let dest_file = dest_root.join(&item.relative_path);
                        let display_name = item.relative_path.to_string_lossy().into_owned();
                        let use_direct =
                            created_root && (data.len() as u64) <= DIRECT_WRITE_THRESHOLD;

                        let mut write_done = false;
                        let mut net_retries = 0usize;
                        while !write_done {
                            if aborted_ref.load(Ordering::Relaxed) || ctx.check_control().is_err() {
                                aborted_ref.store(true, Ordering::Relaxed);
                                gate_ref.notify_all();
                                break;
                            }
                            if let Err((err_path, err)) = ensure_parent_dir_cached(
                                &dest_file,
                                &mut last_dir,
                                created_dirs_ref,
                                tracker,
                            ) {
                                let _err_guard =
                                    error_gate_ref.lock().unwrap_or_else(|e| e.into_inner());
                                match ctx.wait_error(classify_io_error(&err_path, &err)) {
                                    ErrorDecision::Retry => continue,
                                    ErrorDecision::Skip => {
                                        let sk =
                                            skip_files_ref.fetch_add(1, Ordering::Relaxed) + 1;
                                        let cf =
                                            comp_files_ref.fetch_add(1, Ordering::Relaxed) + 1;
                                        let done_now = completed_ref
                                            .fetch_add(data.len() as u64, Ordering::Relaxed)
                                            .saturating_add(data.len() as u64);
                                        outcomes_ref.lock().unwrap_or_else(|e| e.into_inner())
                                            [idx] = FileCheckpointState::Skipped;
                                        ctx.update(|s| {
                                            s.completed_bytes = done_now;
                                            s.completed_files = cf;
                                            s.skipped_files = sk;
                                        });
                                        write_done = true;
                                        continue;
                                    }
                                    ErrorDecision::Cancel => {
                                        aborted_ref.store(true, Ordering::Relaxed);
                                        gate_ref.notify_all();
                                        break;
                                    }
                                }
                            }

                            let part_path = if use_direct {
                                None
                            } else {
                                Some(part_file_path(&dest_file))
                            };
                            tracker.record_before_write(&dest_file, part_path.as_deref());

                            let mut written_reported = 0u64;
                            let item_sync = if (data.len() as u64) >= 8 * 1024 * 1024 {
                                sync_interval
                            } else {
                                0
                            };
                            let write_res = write_ram_slice_to_file(
                                &data,
                                &dest_file,
                                part_path.as_deref(),
                                created_root,
                                item_sync,
                                |chunk| {
                                    if aborted_ref.load(Ordering::Relaxed)
                                        || ctx.check_control().is_err()
                                    {
                                        return Err(io::Error::new(
                                            io::ErrorKind::Interrupted,
                                            "cancelled",
                                        ));
                                    }
                                    written_reported = written_reported.saturating_add(chunk);
                                    let done_now = completed_ref
                                        .fetch_add(chunk, Ordering::Relaxed)
                                        .saturating_add(chunk);
                                    let now_ms = started.elapsed().as_millis() as u64;
                                    let prev = last_ui_ref.load(Ordering::Relaxed);
                                    if now_ms.saturating_sub(prev) >= 50
                                        && last_ui_ref
                                            .compare_exchange(
                                                prev,
                                                now_ms,
                                                Ordering::Relaxed,
                                                Ordering::Relaxed,
                                            )
                                            .is_ok()
                                    {
                                        let bps = write_meter_ref
                                            .lock()
                                            .unwrap_or_else(|e| e.into_inner())
                                            .record_total(done_now);
                                        let buf_now = buffered_ref.load(Ordering::Relaxed);
                                        let rem = total_bytes.saturating_sub(done_now);
                                        let eta =
                                            if bps > 1.0 { Some(rem as f64 / bps) } else { None };
                                        let cf = comp_files_ref.load(Ordering::Relaxed);
                                        ctx.update(|s| {
                                            s.ram_batch_active = true;
                                            s.current_file_name =
                                                format!("Writing: {display_name}");
                                            s.buffered_bytes = buf_now.max(done_now);
                                            s.completed_bytes = done_now;
                                            s.completed_files = cf;
                                            s.speed_bytes_per_sec = bps;
                                            s.eta_secs = eta;
                                        });
                                    }
                                    Ok(())
                                },
                            );

                            match write_res {
                                Ok(()) => {
                                    let cf = comp_files_ref.fetch_add(1, Ordering::Relaxed) + 1;
                                    outcomes_ref.lock().unwrap_or_else(|e| e.into_inner())[idx] =
                                        FileCheckpointState::Completed;
                                    let now_ms = started.elapsed().as_millis() as u64;
                                    let prev = last_ui_ref.load(Ordering::Relaxed);
                                    if now_ms.saturating_sub(prev) >= 50
                                        && last_ui_ref
                                            .compare_exchange(
                                                prev,
                                                now_ms,
                                                Ordering::Relaxed,
                                                Ordering::Relaxed,
                                            )
                                            .is_ok()
                                    {
                                        let done_now = completed_ref.load(Ordering::Relaxed);
                                        let buf_now = buffered_ref.load(Ordering::Relaxed);
                                        let bps = write_meter_ref
                                            .lock()
                                            .unwrap_or_else(|e| e.into_inner())
                                            .record_total(done_now);
                                        let rem = total_bytes.saturating_sub(done_now);
                                        let eta =
                                            if bps > 1.0 { Some(rem as f64 / bps) } else { None };
                                        ctx.update(|s| {
                                            s.ram_batch_active = true;
                                            s.current_file_name =
                                                format!("Writing: {display_name}");
                                            s.buffered_bytes = buf_now.max(done_now);
                                            s.completed_bytes = done_now;
                                            s.completed_files = cf;
                                            s.speed_bytes_per_sec = bps;
                                            s.eta_secs = eta;
                                        });
                                    }
                                    write_done = true;
                                }
                                Err((err_path, err)) => {
                                    if written_reported > 0 {
                                        completed_ref
                                            .fetch_sub(written_reported, Ordering::Relaxed);
                                    }
                                    if let Some(ref p) = part_path {
                                        let _ = force_remove_file_with_retry(p);
                                    } else {
                                        let _ = force_remove_file_with_retry(&dest_file);
                                    }
                                    if err.kind() == io::ErrorKind::Interrupted
                                        && err.to_string() == "cancelled"
                                    {
                                        aborted_ref.store(true, Ordering::Relaxed);
                                        gate_ref.notify_all();
                                        break;
                                    }
                                    if is_transient_network_io_error(&err) && net_retries < 3 {
                                        net_retries += 1;
                                        ctx.update(|s| {
                                            s.current_file_name = format!(
                                                "Network hiccup — retrying ({net_retries}/3): {display_name}"
                                            );
                                        });
                                        thread::sleep(Duration::from_millis(
                                            250 * (1u64 << (net_retries - 1)),
                                        ));
                                        continue;
                                    }
                                    let _err_guard =
                                        error_gate_ref.lock().unwrap_or_else(|e| e.into_inner());
                                    match ctx.wait_error(classify_io_error(&err_path, &err)) {
                                        ErrorDecision::Retry => continue,
                                        ErrorDecision::Skip => {
                                            let sk =
                                                skip_files_ref.fetch_add(1, Ordering::Relaxed) + 1;
                                            let cf =
                                                comp_files_ref.fetch_add(1, Ordering::Relaxed) + 1;
                                            let done_now = completed_ref
                                                .fetch_add(data.len() as u64, Ordering::Relaxed)
                                                .saturating_add(data.len() as u64);
                                            outcomes_ref
                                                .lock()
                                                .unwrap_or_else(|e| e.into_inner())[idx] =
                                                FileCheckpointState::Skipped;
                                            ctx.update(|s| {
                                                s.completed_bytes = done_now;
                                                s.completed_files = cf;
                                                s.skipped_files = sk;
                                            });
                                            write_done = true;
                                        }
                                        ErrorDecision::Cancel => {
                                            aborted_ref.store(true, Ordering::Relaxed);
                                            gate_ref.notify_all();
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                        drop(data);
                        gate_ref.release(leased_bytes);
                        if aborted_ref.load(Ordering::Relaxed) {
                            return;
                        }
                    }
                });
            }
            drop(rx);
        });
        let mut fb = pipe_fallback.into_inner().unwrap_or_else(|e| e.into_inner());
        stream_indices.append(&mut fb);
        drop(gate);
    }

    // Phase 1B: Same physical rotational HDD ONLY -> Strict Alternating Read-then-Write RAM waves
    // so the single mechanical disk head reads continuously into RAM and then writes continuously.
    let mut cursor = 0usize;
    while batch_mode == TransferMode::AlternatingSameHdd
        && cursor < ram_candidates.len()
        && !aborted.load(Ordering::Relaxed)
    {
        if ctx.check_control().is_err() {
            aborted.store(true, Ordering::Relaxed);
            break;
        }
        let (wave_budget, global_cap) = current_ram_batch_budget(topology.same_physical_hdd);
        if wave_budget < MIN_RAM_BATCH_BYTES {
            // RAM pressure rose mid-transfer: seamlessly fall back to streaming for remaining files.
            stream_indices.extend_from_slice(&ram_candidates[cursor..]);
            break;
        }
        let wave_max_file = (wave_budget / 4).clamp(4 * 1024 * 1024, 32 * 1024 * 1024);

        let mut wave_indices: Vec<usize> = Vec::new();
        let mut wave_est_bytes = 0u64;
        while cursor < ram_candidates.len() && wave_indices.len() < MAX_WAVE_FILES {
            let idx = ram_candidates[cursor];
            let sz = files_ref[idx].expected_bytes;
            if sz > wave_max_file {
                stream_indices.push(idx);
                cursor += 1;
                continue;
            }
            if !wave_indices.is_empty() && wave_est_bytes.saturating_add(sz) > wave_budget {
                break;
            }
            wave_indices.push(idx);
            wave_est_bytes = wave_est_bytes.saturating_add(sz);
            cursor += 1;
        }
        if wave_indices.is_empty() {
            continue;
        }

        ctx.update(|s| {
            s.ram_batch_active = true;
            s.buffered_bytes = buffered_bytes_atomic.load(Ordering::Relaxed);
            s.completed_bytes = completed_bytes_atomic.load(Ordering::Relaxed);
        });

        let wave_lease = RamBudgetLease::new();
        let buffered_slots: Vec<Mutex<Option<BufferedCopyItem>>> =
            (0..wave_indices.len()).map(|_| Mutex::new(None)).collect();
        let wave_fallback = Mutex::new(Vec::<usize>::new());
        let next_read = AtomicUsize::new(0);
        let r_workers = topology.read_workers.min(wave_indices.len()).max(1);

        // Sub-phase 1A: Pure Read into RAM (wide translucent bar moves ahead).
        thread::scope(|scope| {
            for _ in 0..r_workers {
                scope.spawn(|| loop {
                    if aborted.load(Ordering::Relaxed) || ctx.check_control().is_err() {
                        aborted.store(true, Ordering::Relaxed);
                        return;
                    }
                    let slot_i = next_read.fetch_add(1, Ordering::Relaxed);
                    if slot_i >= wave_indices.len() {
                        break;
                    }
                    let idx = wave_indices[slot_i];
                    let item = &files_ref[idx];
                    let dest_file = dest_root.join(&item.relative_path);

                    // Resume check: already completed and matching destination size -> skip cleanly.
                    if item.state == FileCheckpointState::Completed
                        && fs::metadata(&dest_file).is_ok_and(|m| m.len() == item.expected_bytes)
                    {
                        buffered_bytes_atomic.fetch_add(item.expected_bytes, Ordering::Relaxed);
                        completed_bytes_atomic.fetch_add(item.expected_bytes, Ordering::Relaxed);
                        completed_files_atomic.fetch_add(1, Ordering::Relaxed);
                        outcomes.lock().unwrap_or_else(|e| e.into_inner())[idx] =
                            FileCheckpointState::Completed;
                        continue;
                    }

                    let reserve_sz = item.expected_bytes.max(1);
                    if !wave_lease.try_reserve(reserve_sz, global_cap) {
                        wave_fallback
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(idx);
                        continue;
                    }

                    let display_name = item.relative_path.to_string_lossy().into_owned();
                    let mut net_retries = 0usize;
                    let mut read_done = false;
                    while !read_done {
                        if aborted.load(Ordering::Relaxed) || ctx.check_control().is_err() {
                            wave_lease.release_bytes(reserve_sz);
                            aborted.store(true, Ordering::Relaxed);
                            return;
                        }
                        let mut file_read_reported = 0u64;
                        let outcome = read_file_into_ram_bounded(
                            &item.source_path,
                            item.expected_bytes,
                            wave_max_file,
                            |chunk| {
                                if aborted.load(Ordering::Relaxed) || ctx.check_control().is_err() {
                                    return Err(io::Error::new(
                                        io::ErrorKind::Interrupted,
                                        "cancelled",
                                    ));
                                }
                                file_read_reported = file_read_reported.saturating_add(chunk);
                                let buf_now = buffered_bytes_atomic
                                    .fetch_add(chunk, Ordering::Relaxed)
                                    .saturating_add(chunk);
                                let now_ms = started.elapsed().as_millis() as u64;
                                let prev = last_ui_ms.load(Ordering::Relaxed);
                                if now_ms.saturating_sub(prev) >= 50
                                    && last_ui_ms
                                        .compare_exchange(
                                            prev,
                                            now_ms,
                                            Ordering::Relaxed,
                                            Ordering::Relaxed,
                                        )
                                        .is_ok()
                                {
                                    let bps = read_meter
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .record_total(buf_now);
                                    let written_now =
                                        completed_bytes_atomic.load(Ordering::Relaxed);
                                    let rem = total_bytes.saturating_sub(written_now);
                                    let eta =
                                        if bps > 1.0 { Some(rem as f64 / bps) } else { None };
                                    let cf = completed_files_atomic.load(Ordering::Relaxed);
                                    ctx.update(|s| {
                                        s.ram_batch_active = true;
                                        s.current_file_name = format!("Reading to RAM: {display_name}");
                                        s.buffered_bytes = buf_now;
                                        s.completed_bytes = written_now;
                                        s.completed_files = cf;
                                        s.speed_bytes_per_sec = bps;
                                        s.eta_secs = eta;
                                    });
                                }
                                Ok(())
                            },
                        );

                        match outcome {
                            RamReadOutcome::Buffered(data) => {
                                *buffered_slots[slot_i]
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner()) = Some(BufferedCopyItem {
                                    idx,
                                    data,
                                    leased_bytes: reserve_sz,
                                });
                                read_done = true;
                            }
                            RamReadOutcome::TooLargeOrOom => {
                                if file_read_reported > 0 {
                                    buffered_bytes_atomic
                                        .fetch_sub(file_read_reported, Ordering::Relaxed);
                                }
                                wave_lease.release_bytes(reserve_sz);
                                wave_fallback
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .push(idx);
                                read_done = true;
                            }
                            RamReadOutcome::IoError(err) => {
                                if file_read_reported > 0 {
                                    buffered_bytes_atomic
                                        .fetch_sub(file_read_reported, Ordering::Relaxed);
                                }
                                if err.kind() == io::ErrorKind::Interrupted
                                    && err.to_string() == "cancelled"
                                {
                                    wave_lease.release_bytes(reserve_sz);
                                    aborted.store(true, Ordering::Relaxed);
                                    return;
                                }
                                if is_transient_network_io_error(&err) && net_retries < 3 {
                                    net_retries += 1;
                                    ctx.update(|s| {
                                        s.current_file_name = format!(
                                            "Network hiccup — retrying ({net_retries}/3): {display_name}"
                                        );
                                    });
                                    thread::sleep(Duration::from_millis(
                                        250 * (1u64 << (net_retries - 1)),
                                    ));
                                    continue;
                                }
                                let _err_guard =
                                    error_gate.lock().unwrap_or_else(|e| e.into_inner());
                                match ctx.wait_error(classify_io_error(&item.source_path, &err)) {
                                    ErrorDecision::Retry => continue,
                                    ErrorDecision::Skip => {
                                        wave_lease.release_bytes(reserve_sz);
                                        let sk =
                                            skipped_files_atomic.fetch_add(1, Ordering::Relaxed)
                                                + 1;
                                        let cf =
                                            completed_files_atomic.fetch_add(1, Ordering::Relaxed)
                                                + 1;
                                        let buf_now = buffered_bytes_atomic
                                            .fetch_add(item.expected_bytes, Ordering::Relaxed)
                                            .saturating_add(item.expected_bytes);
                                        let done_now = completed_bytes_atomic
                                            .fetch_add(item.expected_bytes, Ordering::Relaxed)
                                            .saturating_add(item.expected_bytes);
                                        outcomes.lock().unwrap_or_else(|e| e.into_inner())[idx] =
                                            FileCheckpointState::Skipped;
                                        ctx.update(|s| {
                                            s.buffered_bytes = buf_now;
                                            s.completed_bytes = done_now;
                                            s.completed_files = cf;
                                            s.skipped_files = sk;
                                        });
                                        read_done = true;
                                    }
                                    ErrorDecision::Cancel => {
                                        wave_lease.release_bytes(reserve_sz);
                                        aborted.store(true, Ordering::Relaxed);
                                        return;
                                    }
                                }
                            }
                        }
                    }
                });
            }
        });

        let mut fb = wave_fallback.into_inner().unwrap_or_else(|e| e.into_inner());
        stream_indices.append(&mut fb);

        if aborted.load(Ordering::Relaxed) {
            drop(buffered_slots);
            drop(wave_lease);
            break;
        }

        // Push final read-wave progress so the wide bar shows the complete RAM batch before writes begin.
        ctx.update(|s| {
            s.ram_batch_active = true;
            s.buffered_bytes = buffered_bytes_atomic.load(Ordering::Relaxed);
            s.completed_bytes = completed_bytes_atomic.load(Ordering::Relaxed);
        });

        // Sub-phase 1B: Pure Write from RAM to disk (vivid blue bar chases the wide reading bar).
        let next_write = AtomicUsize::new(0);
        let w_workers = topology.write_workers.min(wave_indices.len()).max(1);
        thread::scope(|scope| {
            for _ in 0..w_workers {
                scope.spawn(|| {
                    let mut last_dir: Option<PathBuf> = None;
                    loop {
                        if aborted.load(Ordering::Relaxed) || ctx.check_control().is_err() {
                            aborted.store(true, Ordering::Relaxed);
                            return;
                        }
                        let slot_i = next_write.fetch_add(1, Ordering::Relaxed);
                        if slot_i >= buffered_slots.len() {
                            break;
                        }
                        let Some(buffered_item) = buffered_slots[slot_i]
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .take()
                        else {
                            continue;
                        };
                        let BufferedCopyItem {
                            idx,
                            data,
                            leased_bytes,
                        } = buffered_item;
                        let item = &files_ref[idx];
                        let dest_file = dest_root.join(&item.relative_path);
                        let display_name = item.relative_path.to_string_lossy().into_owned();
                        let use_direct =
                            created_root && (data.len() as u64) <= DIRECT_WRITE_THRESHOLD;

                        let mut write_done = false;
                        let mut net_retries = 0usize;
                        while !write_done {
                            if aborted.load(Ordering::Relaxed) || ctx.check_control().is_err() {
                                aborted.store(true, Ordering::Relaxed);
                                break;
                            }
                            if let Err((err_path, err)) = ensure_parent_dir_cached(
                                &dest_file,
                                &mut last_dir,
                                &created_dirs,
                                tracker,
                            ) {
                                let _err_guard =
                                    error_gate.lock().unwrap_or_else(|e| e.into_inner());
                                match ctx.wait_error(classify_io_error(&err_path, &err)) {
                                    ErrorDecision::Retry => continue,
                                    ErrorDecision::Skip => {
                                        let sk =
                                            skipped_files_atomic.fetch_add(1, Ordering::Relaxed)
                                                + 1;
                                        let cf =
                                            completed_files_atomic.fetch_add(1, Ordering::Relaxed)
                                                + 1;
                                        let done_now = completed_bytes_atomic
                                            .fetch_add(data.len() as u64, Ordering::Relaxed)
                                            .saturating_add(data.len() as u64);
                                        outcomes.lock().unwrap_or_else(|e| e.into_inner())[idx] =
                                            FileCheckpointState::Skipped;
                                        ctx.update(|s| {
                                            s.completed_bytes = done_now;
                                            s.completed_files = cf;
                                            s.skipped_files = sk;
                                        });
                                        write_done = true;
                                        continue;
                                    }
                                    ErrorDecision::Cancel => {
                                        aborted.store(true, Ordering::Relaxed);
                                        break;
                                    }
                                }
                            }

                            let part_path = if use_direct {
                                None
                            } else {
                                Some(part_file_path(&dest_file))
                            };
                            tracker.record_before_write(&dest_file, part_path.as_deref());

                            let mut written_reported = 0u64;
                            let item_sync = if (data.len() as u64) >= 8 * 1024 * 1024 {
                                sync_interval
                            } else {
                                0
                            };
                            let write_res = write_ram_slice_to_file(
                                &data,
                                &dest_file,
                                part_path.as_deref(),
                                created_root,
                                item_sync,
                                |chunk| {
                                    if aborted.load(Ordering::Relaxed)
                                        || ctx.check_control().is_err()
                                    {
                                        return Err(io::Error::new(
                                            io::ErrorKind::Interrupted,
                                            "cancelled",
                                        ));
                                    }
                                    written_reported = written_reported.saturating_add(chunk);
                                    let done_now = completed_bytes_atomic
                                        .fetch_add(chunk, Ordering::Relaxed)
                                        .saturating_add(chunk);
                                    let now_ms = started.elapsed().as_millis() as u64;
                                    let prev = last_ui_ms.load(Ordering::Relaxed);
                                    if now_ms.saturating_sub(prev) >= 50
                                        && last_ui_ms
                                            .compare_exchange(
                                                prev,
                                                now_ms,
                                                Ordering::Relaxed,
                                                Ordering::Relaxed,
                                            )
                                            .is_ok()
                                    {
                                        let bps = write_meter
                                            .lock()
                                            .unwrap_or_else(|e| e.into_inner())
                                            .record_total(done_now);
                                        let buf_now =
                                            buffered_bytes_atomic.load(Ordering::Relaxed);
                                        let rem = total_bytes.saturating_sub(done_now);
                                        let eta =
                                            if bps > 1.0 { Some(rem as f64 / bps) } else { None };
                                        let cf = completed_files_atomic.load(Ordering::Relaxed);
                                        ctx.update(|s| {
                                            s.ram_batch_active = true;
                                            s.current_file_name =
                                                format!("Writing from RAM: {display_name}");
                                            s.buffered_bytes = buf_now;
                                            s.completed_bytes = done_now;
                                            s.completed_files = cf;
                                            s.speed_bytes_per_sec = bps;
                                            s.eta_secs = eta;
                                        });
                                    }
                                    Ok(())
                                },
                            );

                            match write_res {
                                Ok(()) => {
                                    let cf =
                                        completed_files_atomic.fetch_add(1, Ordering::Relaxed) + 1;
                                    outcomes.lock().unwrap_or_else(|e| e.into_inner())[idx] =
                                        FileCheckpointState::Completed;
                                    let now_ms = started.elapsed().as_millis() as u64;
                                    let prev = last_ui_ms.load(Ordering::Relaxed);
                                    if now_ms.saturating_sub(prev) >= 50
                                        && last_ui_ms
                                            .compare_exchange(
                                                prev,
                                                now_ms,
                                                Ordering::Relaxed,
                                                Ordering::Relaxed,
                                            )
                                            .is_ok()
                                    {
                                        let done_now =
                                            completed_bytes_atomic.load(Ordering::Relaxed);
                                        let buf_now =
                                            buffered_bytes_atomic.load(Ordering::Relaxed);
                                        let bps = write_meter
                                            .lock()
                                            .unwrap_or_else(|e| e.into_inner())
                                            .record_total(done_now);
                                        let rem = total_bytes.saturating_sub(done_now);
                                        let eta =
                                            if bps > 1.0 { Some(rem as f64 / bps) } else { None };
                                        ctx.update(|s| {
                                            s.ram_batch_active = true;
                                            s.current_file_name =
                                                format!("Writing from RAM: {display_name}");
                                            s.buffered_bytes = buf_now;
                                            s.completed_bytes = done_now;
                                            s.completed_files = cf;
                                            s.speed_bytes_per_sec = bps;
                                            s.eta_secs = eta;
                                        });
                                    }
                                    write_done = true;
                                }
                                Err((err_path, err)) => {
                                    if written_reported > 0 {
                                        completed_bytes_atomic
                                            .fetch_sub(written_reported, Ordering::Relaxed);
                                    }
                                    if let Some(ref p) = part_path {
                                        let _ = force_remove_file_with_retry(p);
                                    } else {
                                        let _ = force_remove_file_with_retry(&dest_file);
                                    }
                                    if err.kind() == io::ErrorKind::Interrupted
                                        && err.to_string() == "cancelled"
                                    {
                                        aborted.store(true, Ordering::Relaxed);
                                        break;
                                    }
                                    if is_transient_network_io_error(&err) && net_retries < 3 {
                                        net_retries += 1;
                                        ctx.update(|s| {
                                            s.current_file_name = format!(
                                                "Network hiccup — retrying ({net_retries}/3): {display_name}"
                                            );
                                            s.completed_bytes =
                                                completed_bytes_atomic.load(Ordering::Relaxed);
                                        });
                                        thread::sleep(Duration::from_millis(
                                            250 * (1u64 << (net_retries - 1)),
                                        ));
                                        continue;
                                    }
                                    let _err_guard =
                                        error_gate.lock().unwrap_or_else(|e| e.into_inner());
                                    match ctx.wait_error(classify_io_error(&err_path, &err)) {
                                        ErrorDecision::Retry => continue,
                                        ErrorDecision::Skip => {
                                            let sk = skipped_files_atomic
                                                .fetch_add(1, Ordering::Relaxed)
                                                + 1;
                                            let cf = completed_files_atomic
                                                .fetch_add(1, Ordering::Relaxed)
                                                + 1;
                                            let done_now = completed_bytes_atomic
                                                .fetch_add(data.len() as u64, Ordering::Relaxed)
                                                .saturating_add(data.len() as u64);
                                            outcomes.lock().unwrap_or_else(|e| e.into_inner())
                                                [idx] = FileCheckpointState::Skipped;
                                            ctx.update(|s| {
                                                s.completed_bytes = done_now;
                                                s.completed_files = cf;
                                                s.skipped_files = sk;
                                            });
                                            write_done = true;
                                        }
                                        ErrorDecision::Cancel => {
                                            aborted.store(true, Ordering::Relaxed);
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                        // Free this file's RAM and global budget immediately after writing.
                        drop(data);
                        wave_lease.release_bytes(leased_bytes);
                        if aborted.load(Ordering::Relaxed) {
                            return;
                        }
                    }
                });
            }
        });
        drop(buffered_slots);
        drop(wave_lease);
    }

    // Phase 2: Streaming copy for large files (and any low-RAM / fallback files).
    if !stream_indices.is_empty() && !aborted.load(Ordering::Relaxed) {
        let worker_count =
            if stream_indices.len() >= 8 && !topology.src_is_hdd && !topology.dst_is_hdd {
                4usize
            } else {
                1usize
            };
        let next_stream = AtomicUsize::new(0);
        let stream_ref = &stream_indices;

        thread::scope(|scope| {
            for _ in 0..worker_count {
                scope.spawn(|| {
                    let mut buf = vec![0u8; 512 * 1024];
                    let mut last_dir: Option<PathBuf> = None;

                    loop {
                        if aborted.load(Ordering::Relaxed) || ctx.check_control().is_err() {
                            aborted.store(true, Ordering::Relaxed);
                            return;
                        }
                        let pos = next_stream.fetch_add(1, Ordering::Relaxed);
                        if pos >= stream_ref.len() {
                            break;
                        }
                        let idx = stream_ref[pos];
                        let item = &files_ref[idx];
                        let dest_file = dest_root.join(&item.relative_path);

                        if item.state == FileCheckpointState::Completed
                            && fs::metadata(&dest_file)
                                .is_ok_and(|m| m.len() == item.expected_bytes)
                        {
                            buffered_bytes_atomic.fetch_add(item.expected_bytes, Ordering::Relaxed);
                            completed_bytes_atomic.fetch_add(item.expected_bytes, Ordering::Relaxed);
                            completed_files_atomic.fetch_add(1, Ordering::Relaxed);
                            outcomes.lock().unwrap_or_else(|e| e.into_inner())[idx] =
                                FileCheckpointState::Completed;
                            continue;
                        }

                        let display_name = item.relative_path.to_string_lossy().into_owned();
                        let use_direct =
                            created_root && item.expected_bytes <= DIRECT_WRITE_THRESHOLD;

                        // Large files (>= 8 MiB):
                        // - Same physical HDD -> alternating 8-16 MiB Read-then-Write blocks (32x fewer seeks!)
                        // - Different drives / SSD / Network -> overlapped 2-thread recycled-ring pipeline!
                        let (large_budget, large_cap) = if item.expected_bytes >= 8 * 1024 * 1024 {
                            current_ram_batch_budget(topology.same_physical_hdd)
                        } else {
                            (0, 0)
                        };
                        let same_hdd_block = if topology.same_physical_hdd {
                            if large_budget >= 256 * 1024 * 1024 {
                                16 * 1024 * 1024
                            } else if large_budget >= 64 * 1024 * 1024 {
                                8 * 1024 * 1024
                            } else {
                                0
                            }
                        } else {
                            0
                        };
                        let use_pipelined_large = !topology.same_physical_hdd
                            && item.expected_bytes >= 8 * 1024 * 1024
                            && large_budget >= MIN_RAM_BATCH_BYTES;

                        let mut file_done = false;
                        let mut net_retries = 0usize;
                        while !file_done {
                            if aborted.load(Ordering::Relaxed) || ctx.check_control().is_err() {
                                aborted.store(true, Ordering::Relaxed);
                                return;
                            }

                            if let Err((err_path, err)) = ensure_parent_dir_cached(
                                &dest_file,
                                &mut last_dir,
                                &created_dirs,
                                tracker,
                            ) {
                                let _err_guard =
                                    error_gate.lock().unwrap_or_else(|e| e.into_inner());
                                match ctx.wait_error(classify_io_error(&err_path, &err)) {
                                    ErrorDecision::Retry => continue,
                                    ErrorDecision::Skip => {
                                        skipped_files_atomic.fetch_add(1, Ordering::Relaxed);
                                        completed_files_atomic.fetch_add(1, Ordering::Relaxed);
                                        buffered_bytes_atomic
                                            .fetch_add(item.expected_bytes, Ordering::Relaxed);
                                        completed_bytes_atomic
                                            .fetch_add(item.expected_bytes, Ordering::Relaxed);
                                        outcomes.lock().unwrap_or_else(|e| e.into_inner())[idx] =
                                            FileCheckpointState::Skipped;
                                        file_done = true;
                                        continue;
                                    }
                                    ErrorDecision::Cancel => {
                                        aborted.store(true, Ordering::Relaxed);
                                        return;
                                    }
                                }
                            }

                            let part_path = if use_direct {
                                None
                            } else {
                                Some(part_file_path(&dest_file))
                            };
                            tracker.record_before_write(&dest_file, part_path.as_deref());

                            let file_read_reported = AtomicU64::new(0);
                            let file_write_reported = AtomicU64::new(0);
                            let item_sync = if item.expected_bytes >= 8 * 1024 * 1024 {
                                sync_interval
                            } else {
                                0
                            };

                            let copy_res = if same_hdd_block > 0 {
                                copy_single_file_buffered_blocks(
                                    &item.source_path,
                                    &dest_file,
                                    part_path.as_deref(),
                                    created_root,
                                    item_sync,
                                    same_hdd_block,
                                    large_cap,
                                    |read_chunk| {
                                        if aborted.load(Ordering::Relaxed)
                                            || ctx.check_control().is_err()
                                        {
                                            return Err(io::Error::new(
                                                io::ErrorKind::Interrupted,
                                                "cancelled",
                                            ));
                                        }
                                        file_read_reported.fetch_add(read_chunk, Ordering::Relaxed);
                                        let buf_now = buffered_bytes_atomic
                                            .fetch_add(read_chunk, Ordering::Relaxed)
                                            .saturating_add(read_chunk);
                                        let now_ms = started.elapsed().as_millis() as u64;
                                        let prev = last_ui_ms.load(Ordering::Relaxed);
                                        if now_ms.saturating_sub(prev) >= 50
                                            && last_ui_ms
                                                .compare_exchange(
                                                    prev,
                                                    now_ms,
                                                    Ordering::Relaxed,
                                                    Ordering::Relaxed,
                                                )
                                                .is_ok()
                                        {
                                            let bps = read_meter
                                                .lock()
                                                .unwrap_or_else(|e| e.into_inner())
                                                .record_total(buf_now);
                                            let done_now =
                                                completed_bytes_atomic.load(Ordering::Relaxed);
                                            let rem = total_bytes.saturating_sub(done_now);
                                            let eta = if bps > 1.0 {
                                                Some(rem as f64 / bps)
                                            } else {
                                                None
                                            };
                                            let cf = completed_files_atomic.load(Ordering::Relaxed);
                                            ctx.update(|s| {
                                                s.ram_batch_active = true;
                                                s.current_file_name =
                                                    format!("Reading block: {display_name}");
                                                s.buffered_bytes = buf_now;
                                                s.completed_bytes = done_now;
                                                s.completed_files = cf;
                                                s.speed_bytes_per_sec = bps;
                                                s.eta_secs = eta;
                                            });
                                        }
                                        Ok(())
                                    },
                                    |write_chunk, file_copied| {
                                        if aborted.load(Ordering::Relaxed)
                                            || ctx.check_control().is_err()
                                        {
                                            return Err(io::Error::new(
                                                io::ErrorKind::Interrupted,
                                                "cancelled",
                                            ));
                                        }
                                        file_write_reported
                                            .fetch_add(write_chunk, Ordering::Relaxed);
                                        let done_now = completed_bytes_atomic
                                            .fetch_add(write_chunk, Ordering::Relaxed)
                                            .saturating_add(write_chunk);
                                        let now_ms = started.elapsed().as_millis() as u64;
                                        let prev = last_ui_ms.load(Ordering::Relaxed);
                                        if now_ms.saturating_sub(prev) >= 50
                                            && last_ui_ms
                                                .compare_exchange(
                                                    prev,
                                                    now_ms,
                                                    Ordering::Relaxed,
                                                    Ordering::Relaxed,
                                                )
                                                .is_ok()
                                        {
                                            let bps = write_meter
                                                .lock()
                                                .unwrap_or_else(|e| e.into_inner())
                                                .record_total(done_now);
                                            let buf_now =
                                                buffered_bytes_atomic.load(Ordering::Relaxed);
                                            let rem = total_bytes.saturating_sub(done_now);
                                            let eta = if bps > 1.0 {
                                                Some(rem as f64 / bps)
                                            } else {
                                                None
                                            };
                                            let cf = completed_files_atomic.load(Ordering::Relaxed);
                                            ctx.update(|s| {
                                                s.ram_batch_active = true;
                                                s.current_file_name =
                                                    format!("Writing block: {display_name}");
                                                s.buffered_bytes = buf_now;
                                                s.completed_bytes = done_now;
                                                s.completed_files = cf;
                                                s.current_file_bytes = file_copied;
                                                s.current_file_total = item.expected_bytes;
                                                s.speed_bytes_per_sec = bps;
                                                s.eta_secs = eta;
                                            });
                                        }
                                        Ok(())
                                    },
                                )
                            } else if use_pipelined_large {
                                copy_single_file_pipelined(
                                    &item.source_path,
                                    &dest_file,
                                    part_path.as_deref(),
                                    created_root,
                                    item_sync,
                                    large_cap,
                                    |read_chunk| {
                                        if aborted.load(Ordering::Relaxed)
                                            || ctx.check_control().is_err()
                                        {
                                            return Err(io::Error::new(
                                                io::ErrorKind::Interrupted,
                                                "cancelled",
                                            ));
                                        }
                                        file_read_reported
                                            .fetch_add(read_chunk, Ordering::Relaxed);
                                        let buf_now = buffered_bytes_atomic
                                            .fetch_add(read_chunk, Ordering::Relaxed)
                                            .saturating_add(read_chunk);
                                        let now_ms = started.elapsed().as_millis() as u64;
                                        let prev = last_ui_ms.load(Ordering::Relaxed);
                                        if now_ms.saturating_sub(prev) >= 50
                                            && last_ui_ms
                                                .compare_exchange(
                                                    prev,
                                                    now_ms,
                                                    Ordering::Relaxed,
                                                    Ordering::Relaxed,
                                                )
                                                .is_ok()
                                        {
                                            let done_now =
                                                completed_bytes_atomic.load(Ordering::Relaxed);
                                            let bps = if done_now > 0 {
                                                write_meter
                                                    .lock()
                                                    .unwrap_or_else(|e| e.into_inner())
                                                    .record_total(done_now)
                                            } else {
                                                read_meter
                                                    .lock()
                                                    .unwrap_or_else(|e| e.into_inner())
                                                    .record_total(buf_now)
                                            };
                                            let rem = total_bytes.saturating_sub(done_now);
                                            let eta = if bps > 1.0 {
                                                Some(rem as f64 / bps)
                                            } else {
                                                None
                                            };
                                            let cf = completed_files_atomic.load(Ordering::Relaxed);
                                            ctx.update(|s| {
                                                s.ram_batch_active = true;
                                                s.current_file_name = display_name.clone();
                                                s.buffered_bytes = buf_now.max(done_now);
                                                s.completed_bytes = done_now;
                                                s.completed_files = cf;
                                                s.speed_bytes_per_sec = bps;
                                                s.eta_secs = eta;
                                            });
                                        }
                                        Ok(())
                                    },
                                    |write_chunk, file_copied| {
                                        if aborted.load(Ordering::Relaxed)
                                            || ctx.check_control().is_err()
                                        {
                                            return Err(io::Error::new(
                                                io::ErrorKind::Interrupted,
                                                "cancelled",
                                            ));
                                        }
                                        file_write_reported
                                            .fetch_add(write_chunk, Ordering::Relaxed);
                                        let done_now = completed_bytes_atomic
                                            .fetch_add(write_chunk, Ordering::Relaxed)
                                            .saturating_add(write_chunk);
                                        let now_ms = started.elapsed().as_millis() as u64;
                                        let prev = last_ui_ms.load(Ordering::Relaxed);
                                        if now_ms.saturating_sub(prev) >= 50
                                            && last_ui_ms
                                                .compare_exchange(
                                                    prev,
                                                    now_ms,
                                                    Ordering::Relaxed,
                                                    Ordering::Relaxed,
                                                )
                                                .is_ok()
                                        {
                                            let bps = write_meter
                                                .lock()
                                                .unwrap_or_else(|e| e.into_inner())
                                                .record_total(done_now);
                                            let buf_now =
                                                buffered_bytes_atomic.load(Ordering::Relaxed);
                                            let rem = total_bytes.saturating_sub(done_now);
                                            let eta = if bps > 1.0 {
                                                Some(rem as f64 / bps)
                                            } else {
                                                None
                                            };
                                            let cf = completed_files_atomic.load(Ordering::Relaxed);
                                            ctx.update(|s| {
                                                s.ram_batch_active = true;
                                                s.current_file_name = display_name.clone();
                                                s.buffered_bytes = buf_now.max(done_now);
                                                s.completed_bytes = done_now;
                                                s.completed_files = cf;
                                                s.current_file_bytes = file_copied;
                                                s.current_file_total = item.expected_bytes;
                                                s.speed_bytes_per_sec = bps;
                                                s.eta_secs = eta;
                                            });
                                        }
                                        Ok(())
                                    },
                                )
                            } else {
                                copy_single_file_chunked(
                                    &item.source_path,
                                    &dest_file,
                                    part_path.as_deref(),
                                    created_root,
                                    item_sync,
                                    &mut buf,
                                    |chunk_bytes, file_copied| {
                                        if aborted.load(Ordering::Relaxed)
                                            || ctx.check_control().is_err()
                                        {
                                            return Err(io::Error::new(
                                                io::ErrorKind::Interrupted,
                                                "cancelled",
                                            ));
                                        }
                                        file_read_reported
                                            .fetch_add(chunk_bytes, Ordering::Relaxed);
                                        file_write_reported
                                            .fetch_add(chunk_bytes, Ordering::Relaxed);
                                        buffered_bytes_atomic
                                            .fetch_add(chunk_bytes, Ordering::Relaxed);
                                        let done_now = completed_bytes_atomic
                                            .fetch_add(chunk_bytes, Ordering::Relaxed)
                                            .saturating_add(chunk_bytes);
                                        let now_ms = started.elapsed().as_millis() as u64;
                                        let prev = last_ui_ms.load(Ordering::Relaxed);
                                        if now_ms.saturating_sub(prev) >= 60
                                            && last_ui_ms
                                                .compare_exchange(
                                                    prev,
                                                    now_ms,
                                                    Ordering::Relaxed,
                                                    Ordering::Relaxed,
                                                )
                                                .is_ok()
                                        {
                                            let bps = write_meter
                                                .lock()
                                                .unwrap_or_else(|e| e.into_inner())
                                                .record_total(done_now);
                                            let rem = total_bytes.saturating_sub(done_now);
                                            let eta = if bps > 1.0 {
                                                Some(rem as f64 / bps)
                                            } else {
                                                None
                                            };
                                            let cf = completed_files_atomic.load(Ordering::Relaxed);
                                            ctx.update(|s| {
                                                s.ram_batch_active = false;
                                                s.current_file_name = display_name.clone();
                                                s.current_file_total = item.expected_bytes;
                                                s.completed_bytes = done_now;
                                                s.buffered_bytes = done_now;
                                                s.completed_files = cf;
                                                s.current_file_bytes = file_copied;
                                                s.speed_bytes_per_sec = bps;
                                                s.eta_secs = eta;
                                            });
                                        }
                                        Ok(())
                                    },
                                )
                            };

                            match copy_res {
                                Ok(_copied) => {
                                    let cf =
                                        completed_files_atomic.fetch_add(1, Ordering::Relaxed) + 1;
                                    outcomes.lock().unwrap_or_else(|e| e.into_inner())[idx] =
                                        FileCheckpointState::Completed;
                                    let now_ms = started.elapsed().as_millis() as u64;
                                    let prev = last_ui_ms.load(Ordering::Relaxed);
                                    if now_ms.saturating_sub(prev) >= 60
                                        && last_ui_ms
                                            .compare_exchange(
                                                prev,
                                                now_ms,
                                                Ordering::Relaxed,
                                                Ordering::Relaxed,
                                            )
                                            .is_ok()
                                    {
                                        let done_now =
                                            completed_bytes_atomic.load(Ordering::Relaxed);
                                        let bps = write_meter
                                            .lock()
                                            .unwrap_or_else(|e| e.into_inner())
                                            .record_total(done_now);
                                        let rem = total_bytes.saturating_sub(done_now);
                                        let eta =
                                            if bps > 1.0 { Some(rem as f64 / bps) } else { None };
                                        ctx.update(|s| {
                                            s.current_file_name = display_name.clone();
                                            s.completed_bytes = done_now;
                                            s.buffered_bytes =
                                                buffered_bytes_atomic.load(Ordering::Relaxed);
                                            s.completed_files = cf;
                                            s.current_file_bytes = item.expected_bytes;
                                            s.current_file_total = item.expected_bytes;
                                            s.speed_bytes_per_sec = bps;
                                            s.eta_secs = eta;
                                        });
                                    }
                                    file_done = true;
                                }
                                Err((err_path, err)) => {
                                    let r_rep = file_read_reported.load(Ordering::Relaxed);
                                    if r_rep > 0 {
                                        buffered_bytes_atomic.fetch_sub(r_rep, Ordering::Relaxed);
                                    }
                                    let w_rep = file_write_reported.load(Ordering::Relaxed);
                                    if w_rep > 0 {
                                        completed_bytes_atomic.fetch_sub(w_rep, Ordering::Relaxed);
                                    }
                                    if let Some(ref p) = part_path {
                                        let _ = force_remove_file_with_retry(p);
                                    } else {
                                        let _ = force_remove_file_with_retry(&dest_file);
                                    }
                                    if err.kind() == io::ErrorKind::Interrupted
                                        && err.to_string() == "cancelled"
                                    {
                                        aborted.store(true, Ordering::Relaxed);
                                        return;
                                    }
                                    if is_transient_network_io_error(&err) && net_retries < 3 {
                                        net_retries += 1;
                                        ctx.update(|s| {
                                            s.current_file_name = format!(
                                                "Network hiccup — retrying ({net_retries}/3): {display_name}"
                                            );
                                            s.completed_bytes =
                                                completed_bytes_atomic.load(Ordering::Relaxed);
                                            s.current_file_bytes = 0;
                                        });
                                        thread::sleep(Duration::from_millis(
                                            250 * (1u64 << (net_retries - 1)),
                                        ));
                                        continue;
                                    }
                                    let _err_guard =
                                        error_gate.lock().unwrap_or_else(|e| e.into_inner());
                                    match ctx.wait_error(classify_io_error(&err_path, &err)) {
                                        ErrorDecision::Retry => {
                                            ctx.update(|s| {
                                                s.completed_bytes =
                                                    completed_bytes_atomic.load(Ordering::Relaxed);
                                                s.current_file_bytes = 0;
                                            });
                                            continue;
                                        }
                                        ErrorDecision::Skip => {
                                            let sk = skipped_files_atomic
                                                .fetch_add(1, Ordering::Relaxed)
                                                + 1;
                                            let cf = completed_files_atomic
                                                .fetch_add(1, Ordering::Relaxed)
                                                + 1;
                                            let buf_now = buffered_bytes_atomic
                                                .fetch_add(item.expected_bytes, Ordering::Relaxed)
                                                .saturating_add(item.expected_bytes);
                                            let done_now = completed_bytes_atomic
                                                .fetch_add(item.expected_bytes, Ordering::Relaxed)
                                                .saturating_add(item.expected_bytes);
                                            outcomes.lock().unwrap_or_else(|e| e.into_inner())
                                                [idx] = FileCheckpointState::Skipped;
                                            ctx.update(|s| {
                                                s.buffered_bytes = buf_now;
                                                s.completed_bytes = done_now;
                                                s.completed_files = cf;
                                                s.skipped_files = sk;
                                            });
                                            file_done = true;
                                        }
                                        ErrorDecision::Cancel => {
                                            aborted.store(true, Ordering::Relaxed);
                                            return;
                                        }
                                    }
                                }
                            }
                        }
                    }
                });
            }
        });
    }

    let final_outcomes = outcomes.into_inner().unwrap_or_else(|e| e.into_inner());
    for (file, st) in checkpoint.files.iter_mut().zip(final_outcomes) {
        if st != FileCheckpointState::Pending {
            file.state = st;
        }
    }
    let _ = cp_path;

    if aborted.load(Ordering::Relaxed) {
        return Err(());
    }

    let final_done = completed_bytes_atomic.load(Ordering::Relaxed);
    ctx.update(|s| {
        s.completed_bytes = final_done;
        s.buffered_bytes = final_done;
        s.ram_batch_active = false;
        s.completed_files = completed_files_atomic.load(Ordering::Relaxed);
    });
    Ok(skipped_files_atomic.load(Ordering::Relaxed))
}

/// Copies a large file across different drives (or SSD/Network) using a 2-thread
/// zero-allocation recycled `1 MiB` buffer ring so source reads and destination writes
/// execute 100% concurrently (`max(T_read, T_write)` instead of `T_read + T_write`).
#[allow(clippy::too_many_arguments)]
fn copy_single_file_pipelined<FR, FW>(
    src: &Path,
    dest: &Path,
    part: Option<&Path>,
    dest_is_new_root: bool,
    sync_interval: u64,
    global_cap: u64,
    on_read: FR,
    on_write: FW,
) -> Result<u64, (PathBuf, io::Error)>
where
    FR: Fn(u64) -> io::Result<()> + Sync,
    FW: Fn(u64, u64) -> io::Result<()> + Sync,
{
    const CHUNK_SIZE: usize = 1024 * 1024;
    const RING_SLOTS: usize = 16;
    let ring_bytes = (CHUNK_SIZE * RING_SLOTS) as u64;

    let lease = RamBudgetLease::new();
    let mut ring: Vec<Vec<u8>> = Vec::with_capacity(RING_SLOTS);
    let mut alloc_ok = lease.try_reserve(ring_bytes, global_cap);
    if alloc_ok {
        for _ in 0..RING_SLOTS {
            let mut b = Vec::new();
            if b.try_reserve_exact(CHUNK_SIZE).is_err() {
                alloc_ok = false;
                break;
            }
            b.resize(CHUNK_SIZE, 0);
            ring.push(b);
        }
    }
    if !alloc_ok {
        drop(ring);
        drop(lease);
        let mut small_buf = vec![0u8; 512 * 1024];
        return copy_single_file_chunked(
            src,
            dest,
            part,
            dest_is_new_root,
            sync_interval,
            &mut small_buf,
            |n, copied| {
                on_read(n)?;
                on_write(n, copied)
            },
        );
    }

    let target_write = part.unwrap_or(dest);
    let mut reader = open_source_sequential(src).map_err(|e| (src.to_path_buf(), e))?;
    let raw_writer = File::create(target_write).map_err(|e| (target_write.to_path_buf(), e))?;
    let mut writer = PacedFileWriter::new(raw_writer, sync_interval);

    let (free_tx, free_rx) = crossbeam_channel::bounded::<Vec<u8>>(RING_SLOTS);
    let (data_tx, data_rx) = crossbeam_channel::bounded::<(Vec<u8>, usize)>(RING_SLOTS);
    for b in ring {
        let _ = free_tx.send(b);
    }

    let read_err: Mutex<Option<(PathBuf, io::Error)>> = Mutex::new(None);
    let write_err: Mutex<Option<(PathBuf, io::Error)>> = Mutex::new(None);
    let total_copied = AtomicU64::new(0);

    thread::scope(|scope| {
        let on_read_ref = &on_read;
        let read_err_ref = &read_err;
        scope.spawn(move || {
            while let Ok(mut buf) = free_rx.recv() {
                let mut filled = 0usize;
                while filled < CHUNK_SIZE {
                    match reader.read(&mut buf[filled..]) {
                        Ok(0) => break,
                        Ok(n) => {
                            filled += n;
                            if let Err(e) = on_read_ref(n as u64) {
                                *read_err_ref.lock().unwrap_or_else(|e| e.into_inner()) =
                                    Some((src.to_path_buf(), e));
                                return;
                            }
                        }
                        Err(e) => {
                            *read_err_ref.lock().unwrap_or_else(|e| e.into_inner()) =
                                Some((src.to_path_buf(), e));
                            return;
                        }
                    }
                }
                if filled == 0 {
                    break;
                }
                if data_tx.send((buf, filled)).is_err() {
                    return;
                }
            }
        });

        let mut copied = 0u64;
        while let Ok((buf, len)) = data_rx.recv() {
            if let Err(e) = writer.write_all(&buf[..len]) {
                *write_err.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some((target_write.to_path_buf(), e));
                break;
            }
            copied = copied.saturating_add(len as u64);
            if let Err(e) = on_write(len as u64, copied) {
                *write_err.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some((src.to_path_buf(), e));
                break;
            }
            // Returning the buffer to `free_tx` fails harmlessly once the reader hits EOF
            // and drops `free_rx`; keep draining `data_rx` until all buffered chunks are written.
            let _ = free_tx.send(buf);
        }
        drop(data_rx);
        drop(free_tx);
        total_copied.store(copied, Ordering::Release);
    });

    if let Some(err) = write_err.into_inner().unwrap_or_else(|e| e.into_inner()) {
        return Err(err);
    }
    if let Some(err) = read_err.into_inner().unwrap_or_else(|e| e.into_inner()) {
        return Err(err);
    }

    writer
        .sync_final()
        .map_err(|e| (target_write.to_path_buf(), e))?;
    drop(writer);

    if let Some(part_path) = part {
        if !dest_is_new_root && dest.exists() {
            let _ = force_remove_file_with_retry(dest);
        }
        fs::rename(part_path, dest).map_err(|e| (dest.to_path_buf(), e))?;
    }
    Ok(total_copied.load(Ordering::Acquire))
}

/// Copies a large file on the same physical HDD in large RAM blocks (8–16 MiB) so disk heads
/// read sequentially for tens of megabytes and then write sequentially, slashing seeks by 32x
/// while reporting progress every 512 KiB for smooth UI and millisecond cancel response.
#[allow(clippy::too_many_arguments)]
fn copy_single_file_buffered_blocks<FR, FW>(
    src: &Path,
    dest: &Path,
    part: Option<&Path>,
    dest_is_new_root: bool,
    sync_interval: u64,
    block_bytes: usize,
    global_cap: u64,
    mut on_read: FR,
    mut on_write: FW,
) -> Result<u64, (PathBuf, io::Error)>
where
    FR: FnMut(u64) -> io::Result<()>,
    FW: FnMut(u64, u64) -> io::Result<()>,
{
    const STEP: usize = 512 * 1024;
    let lease = RamBudgetLease::new();
    let mut block_buf: Vec<u8> = Vec::new();
    if !lease.try_reserve(block_bytes as u64, global_cap)
        || block_buf.try_reserve_exact(block_bytes).is_err()
    {
        let mut small_buf = vec![0u8; STEP];
        return copy_single_file_chunked(
            src,
            dest,
            part,
            dest_is_new_root,
            sync_interval,
            &mut small_buf,
            |n, copied| {
                on_read(n)?;
                on_write(n, copied)
            },
        );
    }
    block_buf.resize(block_bytes, 0);

    let target_write = part.unwrap_or(dest);
    let mut reader = open_source_sequential(src).map_err(|e| (src.to_path_buf(), e))?;
    let raw_writer = File::create(target_write).map_err(|e| (target_write.to_path_buf(), e))?;
    let mut writer = PacedFileWriter::new(raw_writer, sync_interval);
    let mut copied = 0u64;

    loop {
        let mut filled = 0usize;
        while filled < block_bytes {
            let end = (filled + STEP).min(block_bytes);
            let n = reader
                .read(&mut block_buf[filled..end])
                .map_err(|e| (src.to_path_buf(), e))?;
            if n == 0 {
                break;
            }
            filled += n;
            on_read(n as u64).map_err(|e| (src.to_path_buf(), e))?;
        }
        if filled == 0 {
            break;
        }
        let mut offset = 0usize;
        while offset < filled {
            let end = (offset + STEP).min(filled);
            writer
                .write_all(&block_buf[offset..end])
                .map_err(|e| (target_write.to_path_buf(), e))?;
            let step_n = (end - offset) as u64;
            copied = copied.saturating_add(step_n);
            on_write(step_n, copied).map_err(|e| (target_write.to_path_buf(), e))?;
            offset = end;
        }
    }
    writer
        .sync_final()
        .map_err(|e| (target_write.to_path_buf(), e))?;
    drop(writer);

    if let Some(part_path) = part {
        if !dest_is_new_root && dest.exists() {
            let _ = force_remove_file_with_retry(dest);
        }
        fs::rename(part_path, dest).map_err(|e| (dest.to_path_buf(), e))?;
    }
    Ok(copied)
}

fn copy_single_file_chunked<F>(
    src: &Path,
    dest: &Path,
    part: Option<&Path>,
    dest_is_new_root: bool,
    sync_interval: u64,
    buf: &mut [u8],
    mut on_progress: F,
) -> Result<u64, (PathBuf, io::Error)>
where
    F: FnMut(u64, u64) -> io::Result<()>,
{
    let target_write = part.unwrap_or(dest);
    let mut reader = open_source_sequential(src).map_err(|e| (src.to_path_buf(), e))?;
    let raw_writer = File::create(target_write).map_err(|e| (target_write.to_path_buf(), e))?;
    let mut copied = 0u64;

    if sync_interval > 0 {
        let mut writer = PacedFileWriter::new(raw_writer, sync_interval);
        loop {
            let n = reader.read(buf).map_err(|e| (src.to_path_buf(), e))?;
            if n == 0 {
                break;
            }
            writer
                .write_all(&buf[..n])
                .map_err(|e| (target_write.to_path_buf(), e))?;
            copied = copied.saturating_add(n as u64);
            on_progress(n as u64, copied).map_err(|e| (src.to_path_buf(), e))?;
        }
        writer
            .sync_final()
            .map_err(|e| (target_write.to_path_buf(), e))?;
    } else {
        let mut writer = raw_writer;
        loop {
            let n = reader.read(buf).map_err(|e| (src.to_path_buf(), e))?;
            if n == 0 {
                break;
            }
            writer
                .write_all(&buf[..n])
                .map_err(|e| (target_write.to_path_buf(), e))?;
            copied = copied.saturating_add(n as u64);
            on_progress(n as u64, copied).map_err(|e| (src.to_path_buf(), e))?;
        }
        writer
            .flush()
            .map_err(|e| (target_write.to_path_buf(), e))?;
    }

    if let Some(part_path) = part {
        if !dest_is_new_root && dest.exists() {
            let _ = force_remove_file_with_retry(dest);
        }
        fs::rename(part_path, dest).map_err(|e| (dest.to_path_buf(), e))?;
    }
    Ok(copied)
}

fn cleanup_zip_artifacts(
    ctx: &TaskCtx<'_>,
    part_zip: &Path,
    created_ancestors: &[PathBuf],
) -> Option<String> {
    ctx.update(|s| {
        s.ram_batch_active = false;
        s.speed_bytes_per_sec = 0.0;
        s.eta_secs = None;
        s.current_file_name = "Cleaning up partial archive…".to_string();
    });
    let file_err = force_remove_file_with_retry(part_zip).err();
    cleanup_empty_ancestors(created_ancestors);
    file_err
}

struct ZipPrefetchEntry {
    idx: usize,
    data: Option<Vec<u8>>,
    leased_bytes: u64,
    skipped: bool,
}

fn run_zip_backup(
    ctx: &TaskCtx<'_>,
    checkpoint: &mut BackupCheckpoint,
    level: ZipCompressionLevel,
    _cp_path: Option<&Path>,
) -> Result<usize, Option<String>> {
    let dest_zip = checkpoint.destination_path.clone();
    let part_zip = part_file_path(&dest_zip);
    let created_ancestors = dest_zip
        .parent()
        .map(collect_missing_ancestors)
        .unwrap_or_default();

    ctx.update(|s| {
        s.current_file_name = "Preparing destination archive…".to_string();
    });

    if let Some(parent) = dest_zip.parent() {
        loop {
            if ctx.check_control().is_err() {
                return Err(cleanup_zip_artifacts(ctx, &part_zip, &created_ancestors));
            }
            match fs::create_dir_all(parent) {
                Ok(()) => break,
                Err(e) => match ctx.wait_error(classify_io_error(parent, &e)) {
                    ErrorDecision::Retry => continue,
                    ErrorDecision::Skip | ErrorDecision::Cancel => {
                        return Err(cleanup_zip_artifacts(ctx, &part_zip, &created_ancestors));
                    }
                },
            }
        }
    }

    let zip_file = loop {
        if ctx.check_control().is_err() {
            return Err(cleanup_zip_artifacts(ctx, &part_zip, &created_ancestors));
        }
        match OpenOptions::new()
            .create(true)
            .truncate(true)
            .read(true)
            .write(true)
            .open(&part_zip)
        {
            Ok(f) => break f,
            Err(e) => match ctx.wait_error(classify_io_error(&part_zip, &e)) {
                ErrorDecision::Retry => continue,
                ErrorDecision::Skip | ErrorDecision::Cancel => {
                    return Err(cleanup_zip_artifacts(ctx, &part_zip, &created_ancestors));
                }
            },
        }
    };

    let src_sample = checkpoint.files.first().map(|f| f.source_path.as_path());
    let topology = probe_transfer_topology(src_sample, &dest_zip);
    let sync_interval = dest_sync_interval_bytes(&part_zip);
    let mut zip_writer = ZipStreamWriter::new(PacedFileWriter::new(zip_file, sync_interval));
    let mut read_meter = SpeedMeter::new();
    let mut write_meter = SpeedMeter::new();
    let mut completed_bytes = 0u64;
    let mut buffered_bytes = 0u64;
    let mut completed_files = 0usize;
    let mut skipped_files = 0usize;
    let mut last_ui_push = Instant::now() - Duration::from_millis(100);

    let mut idx = 0usize;
    while idx < checkpoint.files.len() {
        if ctx.check_control().is_err() {
            drop(zip_writer);
            return Err(cleanup_zip_artifacts(ctx, &part_zip, &created_ancestors));
        }

        // Check whether a consecutive run of >= MIN_BATCH_FILE_COUNT small files can be
        // prefetched into RAM in one read wave before compressing/writing to the archive.
        let mut run_len = 0usize;
        while idx + run_len < checkpoint.files.len()
            && run_len < ZIP_RAM_MAX_WAVE_FILES
            && checkpoint.files[idx + run_len].expected_bytes <= ZIP_RAM_MAX_FILE_BYTES
        {
            run_len += 1;
        }
        let (ram_budget, global_cap) = if run_len >= MIN_BATCH_FILE_COUNT {
            current_ram_batch_budget(topology.same_physical_hdd)
        } else {
            (0, 0)
        };

        if run_len >= MIN_BATCH_FILE_COUNT
            && ram_budget >= MIN_RAM_BATCH_BYTES
            && !topology.same_physical_hdd
        {
            // Different drives / SSD / Network: Overlapped Producer-Consumer Prefetch Pipeline.
            // Parallel readers prefetch files into bounded RAM WHILE ZipStreamWriter compresses
            // and writes already-read files concurrently with zero wave barrier.
            let pipe_limit = ram_budget.min(256 * 1024 * 1024);
            let gate = RamBudgetGate::new(pipe_limit, global_cap);
            let (tx, rx) = crossbeam_channel::bounded::<ZipPrefetchEntry>(128);
            let run_slice = &checkpoint.files[idx..idx + run_len];
            let buf_atomic = AtomicU64::new(buffered_bytes);
            let comp_atomic = AtomicU64::new(completed_bytes);
            let comp_files_atomic = AtomicUsize::new(completed_files);
            let next_r = AtomicUsize::new(0);
            let pipe_aborted = AtomicBool::new(false);
            let err_gate = Mutex::new(());
            let read_meter_lock = Mutex::new(&mut read_meter);
            let last_ui_ms = AtomicU64::new(0);
            let pipe_started = Instant::now();
            let r_workers = topology.read_workers.min(run_len).max(1);
            let total_bytes = checkpoint.total_bytes;
            let mut run_states = vec![FileCheckpointState::Pending; run_len];

            ctx.update(|s| {
                s.ram_batch_active = true;
                s.buffered_bytes = buffered_bytes;
                s.completed_bytes = completed_bytes;
            });

            thread::scope(|scope| {
                let pipe_aborted_ref = &pipe_aborted;
                let gate_ref = &gate;
                let next_r_ref = &next_r;
                let buf_atomic_ref = &buf_atomic;
                let comp_atomic_ref = &comp_atomic;
                let comp_files_ref = &comp_files_atomic;
                let last_ui_ref = &last_ui_ms;
                let read_meter_ref = &read_meter_lock;
                let err_gate_ref = &err_gate;

                for _ in 0..r_workers {
                    let tx_r = tx.clone();
                    scope.spawn(move || loop {
                        if pipe_aborted_ref.load(Ordering::Relaxed) || ctx.check_control().is_err()
                        {
                            pipe_aborted_ref.store(true, Ordering::Relaxed);
                            gate_ref.notify_all();
                            return;
                        }
                        let local_i = next_r_ref.fetch_add(1, Ordering::Relaxed);
                        if local_i >= run_len {
                            break;
                        }
                        let file_idx = idx + local_i;
                        let item = &run_slice[local_i];
                        let reserve_sz = item.expected_bytes.max(1);
                        match gate_ref.acquire(reserve_sz, ctx, pipe_aborted_ref) {
                            Ok(true) => {}
                            Ok(false) => {
                                if tx_r
                                    .send(ZipPrefetchEntry {
                                        idx: file_idx,
                                        data: None,
                                        leased_bytes: 0,
                                        skipped: false,
                                    })
                                    .is_err()
                                {
                                    pipe_aborted_ref.store(true, Ordering::Relaxed);
                                    gate_ref.notify_all();
                                    return;
                                }
                                continue;
                            }
                            Err(()) => {
                                pipe_aborted_ref.store(true, Ordering::Relaxed);
                                gate_ref.notify_all();
                                return;
                            }
                        }

                        let rel_str = item.relative_path.to_string_lossy().replace('\\', "/");
                        let mut net_retries = 0usize;
                        let mut done = false;
                        while !done {
                            if pipe_aborted_ref.load(Ordering::Relaxed)
                                || ctx.check_control().is_err()
                            {
                                gate_ref.release(reserve_sz);
                                pipe_aborted_ref.store(true, Ordering::Relaxed);
                                gate_ref.notify_all();
                                return;
                            }
                            let mut read_rep = 0u64;
                            match read_file_into_ram_bounded(
                                &item.source_path,
                                item.expected_bytes,
                                ZIP_RAM_MAX_FILE_BYTES,
                                |chunk| {
                                    if pipe_aborted_ref.load(Ordering::Relaxed)
                                        || ctx.check_control().is_err()
                                    {
                                        return Err(io::Error::new(
                                            io::ErrorKind::Interrupted,
                                            "cancelled",
                                        ));
                                    }
                                    read_rep = read_rep.saturating_add(chunk);
                                    let buf_now = buf_atomic_ref
                                        .fetch_add(chunk, Ordering::Relaxed)
                                        .saturating_add(chunk);
                                    let now_ms = pipe_started.elapsed().as_millis() as u64;
                                    let prev = last_ui_ref.load(Ordering::Relaxed);
                                    if now_ms.saturating_sub(prev) >= 50
                                        && last_ui_ref
                                            .compare_exchange(
                                                prev,
                                                now_ms,
                                                Ordering::Relaxed,
                                                Ordering::Relaxed,
                                            )
                                            .is_ok()
                                    {
                                        let done_now = comp_atomic_ref.load(Ordering::Relaxed);
                                        let bps = read_meter_ref
                                            .lock()
                                            .unwrap_or_else(|e| e.into_inner())
                                            .record_total(buf_now);
                                        let cf = comp_files_ref.load(Ordering::Relaxed);
                                        ctx.update(|s| {
                                            s.ram_batch_active = true;
                                            s.buffered_bytes = buf_now.max(done_now);
                                            s.completed_bytes = done_now;
                                            s.completed_files = cf;
                                            if done_now == 0 && bps > 1.0 {
                                                s.current_file_name =
                                                    format!("Reading to RAM: {rel_str}");
                                                s.speed_bytes_per_sec = bps;
                                                let rem = total_bytes.saturating_sub(done_now);
                                                s.eta_secs = Some(rem as f64 / bps);
                                            }
                                        });
                                    }
                                    Ok(())
                                },
                            ) {
                                RamReadOutcome::Buffered(data) => {
                                    if tx_r
                                        .send(ZipPrefetchEntry {
                                            idx: file_idx,
                                            data: Some(data),
                                            leased_bytes: reserve_sz,
                                            skipped: false,
                                        })
                                        .is_err()
                                    {
                                        gate_ref.release(reserve_sz);
                                        pipe_aborted_ref.store(true, Ordering::Relaxed);
                                        gate_ref.notify_all();
                                        return;
                                    }
                                    done = true;
                                }
                                RamReadOutcome::TooLargeOrOom => {
                                    if read_rep > 0 {
                                        buf_atomic_ref.fetch_sub(read_rep, Ordering::Relaxed);
                                    }
                                    gate_ref.release(reserve_sz);
                                    if tx_r
                                        .send(ZipPrefetchEntry {
                                            idx: file_idx,
                                            data: None,
                                            leased_bytes: 0,
                                            skipped: false,
                                        })
                                        .is_err()
                                    {
                                        pipe_aborted_ref.store(true, Ordering::Relaxed);
                                        gate_ref.notify_all();
                                        return;
                                    }
                                    done = true;
                                }
                                RamReadOutcome::IoError(e) => {
                                    if read_rep > 0 {
                                        buf_atomic_ref.fetch_sub(read_rep, Ordering::Relaxed);
                                    }
                                    if e.kind() == io::ErrorKind::Interrupted
                                        && e.to_string() == "cancelled"
                                    {
                                        gate_ref.release(reserve_sz);
                                        pipe_aborted_ref.store(true, Ordering::Relaxed);
                                        gate_ref.notify_all();
                                        return;
                                    }
                                    if is_transient_network_io_error(&e) && net_retries < 3 {
                                        net_retries += 1;
                                        ctx.update(|s| {
                                            s.current_file_name = format!(
                                                "Network hiccup — retrying ({net_retries}/3): {rel_str}"
                                            );
                                        });
                                        thread::sleep(Duration::from_millis(
                                            250 * (1u64 << (net_retries - 1)),
                                        ));
                                        continue;
                                    }
                                    let _eg =
                                        err_gate_ref.lock().unwrap_or_else(|e| e.into_inner());
                                    match ctx.wait_error(classify_io_error(&item.source_path, &e)) {
                                        ErrorDecision::Retry => continue,
                                        ErrorDecision::Skip => {
                                            gate_ref.release(reserve_sz);
                                            buf_atomic_ref
                                                .fetch_add(item.expected_bytes, Ordering::Relaxed);
                                            if tx_r
                                                .send(ZipPrefetchEntry {
                                                    idx: file_idx,
                                                    data: None,
                                                    leased_bytes: 0,
                                                    skipped: true,
                                                })
                                                .is_err()
                                            {
                                                pipe_aborted_ref.store(true, Ordering::Relaxed);
                                                gate_ref.notify_all();
                                                return;
                                            }
                                            done = true;
                                        }
                                        ErrorDecision::Cancel => {
                                            gate_ref.release(reserve_sz);
                                            pipe_aborted_ref.store(true, Ordering::Relaxed);
                                            gate_ref.notify_all();
                                            return;
                                        }
                                    }
                                }
                            }
                        }
                    });
                }
                drop(tx);

                // Consumer: compress & write arriving RAM buffers concurrently with readers.
                while let Ok(ZipPrefetchEntry {
                    idx: file_idx,
                    data,
                    leased_bytes,
                    skipped,
                }) = rx.recv()
                {
                    if pipe_aborted.load(Ordering::Relaxed) || ctx.check_control().is_err() {
                        drop(data);
                        if leased_bytes > 0 {
                            gate.release(leased_bytes);
                        }
                        pipe_aborted.store(true, Ordering::Relaxed);
                        gate.notify_all();
                        break;
                    }
                    let local_i = file_idx - idx;
                    let item = &run_slice[local_i];
                    if skipped {
                        skipped_files += 1;
                        completed_files += 1;
                        completed_bytes = completed_bytes.saturating_add(item.expected_bytes);
                        comp_atomic.store(completed_bytes, Ordering::Relaxed);
                        comp_files_atomic.store(completed_files, Ordering::Relaxed);
                        run_states[local_i] = FileCheckpointState::Skipped;
                        let buf_now = buf_atomic.load(Ordering::Relaxed).max(completed_bytes);
                        ctx.update(|s| {
                            s.ram_batch_active = true;
                            s.buffered_bytes = buf_now;
                            s.completed_bytes = completed_bytes;
                            s.completed_files = completed_files;
                            s.skipped_files = skipped_files;
                        });
                        continue;
                    }

                    let rel_str = item.relative_path.to_string_lossy().replace('\\', "/");
                    let mut file_done = false;
                    let mut net_retries = 0usize;
                    while !file_done {
                        if pipe_aborted.load(Ordering::Relaxed) || ctx.check_control().is_err() {
                            pipe_aborted.store(true, Ordering::Relaxed);
                            gate.notify_all();
                            break;
                        }
                        let start_pos = zip_writer.position().unwrap_or(0);
                        let mut file_copied = 0u64;
                        let write_res = if let Some(ref mem_bytes) = data {
                            let mut cursor_r = io::Cursor::new(mem_bytes.as_slice());
                            zip_writer.write_stream(&rel_str, &mut cursor_r, level, |chunk| {
                                if pipe_aborted.load(Ordering::Relaxed)
                                    || ctx.check_control().is_err()
                                {
                                    return Err(io::Error::new(
                                        io::ErrorKind::Interrupted,
                                        "cancelled",
                                    ));
                                }
                                file_copied = file_copied.saturating_add(chunk);
                                let bps = write_meter.record(chunk);
                                if last_ui_push.elapsed() >= Duration::from_millis(50) {
                                    let total_done = completed_bytes.saturating_add(file_copied);
                                    comp_atomic.store(total_done, Ordering::Relaxed);
                                    let buf_now =
                                        buf_atomic.load(Ordering::Relaxed).max(total_done);
                                    let rem = total_bytes.saturating_sub(total_done);
                                    let eta =
                                        if bps > 1.0 { Some(rem as f64 / bps) } else { None };
                                    ctx.update(|s| {
                                        s.ram_batch_active = true;
                                        s.current_file_name = format!("Archiving: {rel_str}");
                                        s.buffered_bytes = buf_now;
                                        s.completed_bytes = total_done;
                                        s.completed_files = completed_files;
                                        s.speed_bytes_per_sec = bps;
                                        s.eta_secs = eta;
                                    });
                                    last_ui_push = Instant::now();
                                }
                                Ok(())
                            })
                        } else {
                            match open_source_sequential(&item.source_path) {
                                Ok(mut src_file) => {
                                    zip_writer.write_stream(
                                        &rel_str,
                                        &mut src_file,
                                        level,
                                        |chunk| {
                                            if pipe_aborted.load(Ordering::Relaxed)
                                                || ctx.check_control().is_err()
                                            {
                                                return Err(io::Error::new(
                                                    io::ErrorKind::Interrupted,
                                                    "cancelled",
                                                ));
                                            }
                                            file_copied = file_copied.saturating_add(chunk);
                                            let buf_now = buf_atomic
                                                .fetch_add(chunk, Ordering::Relaxed)
                                                .saturating_add(chunk);
                                            let bps = write_meter.record(chunk);
                                            if last_ui_push.elapsed() >= Duration::from_millis(50) {
                                                let total_done =
                                                    completed_bytes.saturating_add(file_copied);
                                                comp_atomic.store(total_done, Ordering::Relaxed);
                                                let rem = total_bytes.saturating_sub(total_done);
                                                let eta = if bps > 1.0 {
                                                    Some(rem as f64 / bps)
                                                } else {
                                                    None
                                                };
                                                ctx.update(|s| {
                                                    s.ram_batch_active = true;
                                                    s.current_file_name = rel_str.clone();
                                                    s.buffered_bytes = buf_now.max(total_done);
                                                    s.completed_bytes = total_done;
                                                    s.completed_files = completed_files;
                                                    s.speed_bytes_per_sec = bps;
                                                    s.eta_secs = eta;
                                                });
                                                last_ui_push = Instant::now();
                                            }
                                            Ok(())
                                        },
                                    )
                                }
                                Err(e) => Err(e),
                            }
                        };

                        match write_res {
                            Ok(written) => {
                                completed_bytes = completed_bytes.saturating_add(written);
                                completed_files += 1;
                                comp_atomic.store(completed_bytes, Ordering::Relaxed);
                                comp_files_atomic.store(completed_files, Ordering::Relaxed);
                                run_states[local_i] = FileCheckpointState::Completed;
                                if last_ui_push.elapsed() >= Duration::from_millis(50) {
                                    let buf_now =
                                        buf_atomic.load(Ordering::Relaxed).max(completed_bytes);
                                    let rem = total_bytes.saturating_sub(completed_bytes);
                                    let bps = write_meter.smoothed_bps;
                                    let eta =
                                        if bps > 1.0 { Some(rem as f64 / bps) } else { None };
                                    ctx.update(|s| {
                                        s.ram_batch_active = true;
                                        s.current_file_name = format!("Archiving: {rel_str}");
                                        s.buffered_bytes = buf_now;
                                        s.completed_bytes = completed_bytes;
                                        s.completed_files = completed_files;
                                        if bps > 1.0 {
                                            s.speed_bytes_per_sec = bps;
                                            s.eta_secs = eta;
                                        }
                                    });
                                    last_ui_push = Instant::now();
                                }
                                file_done = true;
                            }
                            Err(e) => {
                                if e.kind() == io::ErrorKind::Interrupted
                                    && e.to_string() == "cancelled"
                                {
                                    pipe_aborted.store(true, Ordering::Relaxed);
                                    gate.notify_all();
                                    break;
                                }
                                let _ = zip_writer.rewind_to(start_pos);
                                let _ = zip_writer.inner_mut().set_len(start_pos);
                                if is_transient_network_io_error(&e) && net_retries < 3 {
                                    net_retries += 1;
                                    ctx.update(|s| {
                                        s.current_file_name = format!(
                                            "Network hiccup — retrying ({net_retries}/3): {rel_str}"
                                        );
                                    });
                                    thread::sleep(Duration::from_millis(
                                        250 * (1u64 << (net_retries - 1)),
                                    ));
                                    continue;
                                }
                                let _eg = err_gate.lock().unwrap_or_else(|e| e.into_inner());
                                let err_path = if data.is_some() {
                                    &part_zip
                                } else {
                                    &item.source_path
                                };
                                match ctx.wait_error(classify_io_error(err_path, &e)) {
                                    ErrorDecision::Retry => continue,
                                    ErrorDecision::Skip => {
                                        skipped_files += 1;
                                        completed_files += 1;
                                        completed_bytes =
                                            completed_bytes.saturating_add(item.expected_bytes);
                                        comp_atomic.store(completed_bytes, Ordering::Relaxed);
                                        comp_files_atomic.store(completed_files, Ordering::Relaxed);
                                        run_states[local_i] = FileCheckpointState::Skipped;
                                        let buf_now =
                                            buf_atomic.load(Ordering::Relaxed).max(completed_bytes);
                                        ctx.update(|s| {
                                            s.buffered_bytes = buf_now;
                                            s.completed_bytes = completed_bytes;
                                            s.completed_files = completed_files;
                                            s.skipped_files = skipped_files;
                                        });
                                        file_done = true;
                                    }
                                    ErrorDecision::Cancel => {
                                        pipe_aborted.store(true, Ordering::Relaxed);
                                        gate.notify_all();
                                        break;
                                    }
                                }
                            }
                        }
                    }
                    drop(data);
                    if leased_bytes > 0 {
                        gate.release(leased_bytes);
                    }
                    if pipe_aborted.load(Ordering::Relaxed) {
                        break;
                    }
                }
                drop(rx);
            });

            buffered_bytes = buf_atomic.load(Ordering::Relaxed).max(completed_bytes);
            drop(gate);
            if pipe_aborted.load(Ordering::Relaxed) {
                drop(zip_writer);
                return Err(cleanup_zip_artifacts(ctx, &part_zip, &created_ancestors));
            }
            for (local_i, st) in run_states.into_iter().enumerate() {
                if st != FileCheckpointState::Pending {
                    checkpoint.files[idx + local_i].state = st;
                }
            }
            idx += run_len;
            continue;
        }

        if run_len >= MIN_BATCH_FILE_COUNT
            && ram_budget >= MIN_RAM_BATCH_BYTES
            && topology.same_physical_hdd
        {
            let wave_limit = ram_budget.min(256 * 1024 * 1024);
            let mut wave_count = 0usize;
            let mut wave_bytes = 0u64;
            while wave_count < run_len {
                let sz = checkpoint.files[idx + wave_count].expected_bytes;
                if wave_count > 0 && wave_bytes.saturating_add(sz) > wave_limit {
                    break;
                }
                wave_bytes = wave_bytes.saturating_add(sz);
                wave_count += 1;
            }
            let wave_slice = &checkpoint.files[idx..idx + wave_count];
            let wave_lease = RamBudgetLease::new();
            let slots: Vec<Mutex<Option<ZipPrefetchEntry>>> =
                (0..wave_count).map(|_| Mutex::new(None)).collect();
            let buf_atomic = AtomicU64::new(buffered_bytes);
            let next_r = AtomicUsize::new(0);
            let wave_aborted = AtomicBool::new(false);
            let read_err_gate = Mutex::new(());
            let read_meter_lock = Mutex::new(&mut read_meter);
            let last_ui_ms = AtomicU64::new(0);
            let wave_started = Instant::now();
            let r_workers = topology.read_workers.min(wave_count).max(1);
            let total_bytes = checkpoint.total_bytes;

            ctx.update(|s| {
                s.ram_batch_active = true;
                s.buffered_bytes = buffered_bytes;
                s.completed_bytes = completed_bytes;
            });

            // Sub-phase A: Read small-file batch into RAM (wide translucent bar moves ahead).
            thread::scope(|scope| {
                for _ in 0..r_workers {
                    scope.spawn(|| loop {
                        if wave_aborted.load(Ordering::Relaxed) || ctx.check_control().is_err() {
                            wave_aborted.store(true, Ordering::Relaxed);
                            return;
                        }
                        let local_i = next_r.fetch_add(1, Ordering::Relaxed);
                        if local_i >= wave_count {
                            break;
                        }
                        let file_idx = idx + local_i;
                        let item = &wave_slice[local_i];
                        let reserve_sz = item.expected_bytes.max(1);
                        if !wave_lease.try_reserve(reserve_sz, global_cap) {
                            *slots[local_i].lock().unwrap_or_else(|e| e.into_inner()) =
                                Some(ZipPrefetchEntry {
                                    idx: file_idx,
                                    data: None,
                                    leased_bytes: 0,
                                    skipped: false,
                                });
                            continue;
                        }
                        let rel_str = item.relative_path.to_string_lossy().replace('\\', "/");
                        let mut net_retries = 0usize;
                        let mut done = false;
                        while !done {
                            if wave_aborted.load(Ordering::Relaxed) || ctx.check_control().is_err()
                            {
                                wave_lease.release_bytes(reserve_sz);
                                wave_aborted.store(true, Ordering::Relaxed);
                                return;
                            }
                            let mut read_rep = 0u64;
                            match read_file_into_ram_bounded(
                                &item.source_path,
                                item.expected_bytes,
                                ZIP_RAM_MAX_FILE_BYTES,
                                |chunk| {
                                    if wave_aborted.load(Ordering::Relaxed)
                                        || ctx.check_control().is_err()
                                    {
                                        return Err(io::Error::new(
                                            io::ErrorKind::Interrupted,
                                            "cancelled",
                                        ));
                                    }
                                    read_rep = read_rep.saturating_add(chunk);
                                    let buf_now = buf_atomic
                                        .fetch_add(chunk, Ordering::Relaxed)
                                        .saturating_add(chunk);
                                    let now_ms = wave_started.elapsed().as_millis() as u64;
                                    let prev = last_ui_ms.load(Ordering::Relaxed);
                                    if now_ms.saturating_sub(prev) >= 50
                                        && last_ui_ms
                                            .compare_exchange(
                                                prev,
                                                now_ms,
                                                Ordering::Relaxed,
                                                Ordering::Relaxed,
                                            )
                                            .is_ok()
                                    {
                                        let bps = read_meter_lock
                                            .lock()
                                            .unwrap_or_else(|e| e.into_inner())
                                            .record_total(buf_now);
                                        let rem = total_bytes.saturating_sub(completed_bytes);
                                        let eta =
                                            if bps > 1.0 { Some(rem as f64 / bps) } else { None };
                                        ctx.update(|s| {
                                            s.ram_batch_active = true;
                                            s.current_file_name =
                                                format!("Reading to RAM: {rel_str}");
                                            s.buffered_bytes = buf_now;
                                            s.completed_bytes = completed_bytes;
                                            s.completed_files = completed_files;
                                            s.speed_bytes_per_sec = bps;
                                            s.eta_secs = eta;
                                        });
                                    }
                                    Ok(())
                                },
                            ) {
                                RamReadOutcome::Buffered(data) => {
                                    *slots[local_i].lock().unwrap_or_else(|e| e.into_inner()) =
                                        Some(ZipPrefetchEntry {
                                            idx: file_idx,
                                            data: Some(data),
                                            leased_bytes: reserve_sz,
                                            skipped: false,
                                        });
                                    done = true;
                                }
                                RamReadOutcome::TooLargeOrOom => {
                                    if read_rep > 0 {
                                        buf_atomic.fetch_sub(read_rep, Ordering::Relaxed);
                                    }
                                    wave_lease.release_bytes(reserve_sz);
                                    *slots[local_i].lock().unwrap_or_else(|e| e.into_inner()) =
                                        Some(ZipPrefetchEntry {
                                            idx: file_idx,
                                            data: None,
                                            leased_bytes: 0,
                                            skipped: false,
                                        });
                                    done = true;
                                }
                                RamReadOutcome::IoError(e) => {
                                    if read_rep > 0 {
                                        buf_atomic.fetch_sub(read_rep, Ordering::Relaxed);
                                    }
                                    if e.kind() == io::ErrorKind::Interrupted
                                        && e.to_string() == "cancelled"
                                    {
                                        wave_lease.release_bytes(reserve_sz);
                                        wave_aborted.store(true, Ordering::Relaxed);
                                        return;
                                    }
                                    if is_transient_network_io_error(&e) && net_retries < 3 {
                                        net_retries += 1;
                                        ctx.update(|s| {
                                            s.current_file_name = format!(
                                                "Network hiccup — retrying ({net_retries}/3): {rel_str}"
                                            );
                                        });
                                        thread::sleep(Duration::from_millis(
                                            250 * (1u64 << (net_retries - 1)),
                                        ));
                                        continue;
                                    }
                                    let _eg =
                                        read_err_gate.lock().unwrap_or_else(|e| e.into_inner());
                                    match ctx.wait_error(classify_io_error(&item.source_path, &e)) {
                                        ErrorDecision::Retry => continue,
                                        ErrorDecision::Skip => {
                                            wave_lease.release_bytes(reserve_sz);
                                            buf_atomic
                                                .fetch_add(item.expected_bytes, Ordering::Relaxed);
                                            *slots[local_i]
                                                .lock()
                                                .unwrap_or_else(|e| e.into_inner()) =
                                                Some(ZipPrefetchEntry {
                                                    idx: file_idx,
                                                    data: None,
                                                    leased_bytes: 0,
                                                    skipped: true,
                                                });
                                            done = true;
                                        }
                                        ErrorDecision::Cancel => {
                                            wave_lease.release_bytes(reserve_sz);
                                            wave_aborted.store(true, Ordering::Relaxed);
                                            return;
                                        }
                                    }
                                }
                            }
                        }
                    });
                }
            });

            buffered_bytes = buf_atomic.load(Ordering::Relaxed);
            if wave_aborted.load(Ordering::Relaxed) {
                drop(slots);
                drop(wave_lease);
                drop(zip_writer);
                return Err(cleanup_zip_artifacts(ctx, &part_zip, &created_ancestors));
            }

            // Sub-phase B: Compress & write prefetched batch sequentially (blue bar chases wide bar).
            for slot in &slots {
                if ctx.check_control().is_err() {
                    drop(zip_writer);
                    return Err(cleanup_zip_artifacts(ctx, &part_zip, &created_ancestors));
                }
                let Some(entry) = slot.lock().unwrap_or_else(|e| e.into_inner()).take() else {
                    continue;
                };
                let ZipPrefetchEntry {
                    idx: file_idx,
                    data,
                    leased_bytes,
                    skipped,
                } = entry;
                let item = checkpoint.files[file_idx].clone();
                if skipped {
                    skipped_files += 1;
                    completed_files += 1;
                    completed_bytes = completed_bytes.saturating_add(item.expected_bytes);
                    checkpoint.files[file_idx].state = FileCheckpointState::Skipped;
                    ctx.update(|s| {
                        s.ram_batch_active = true;
                        s.buffered_bytes = buffered_bytes;
                        s.completed_bytes = completed_bytes;
                        s.completed_files = completed_files;
                        s.skipped_files = skipped_files;
                    });
                    continue;
                }

                let rel_str = item.relative_path.to_string_lossy().replace('\\', "/");
                let mut file_done = false;
                let mut net_retries = 0usize;
                while !file_done {
                    if ctx.check_control().is_err() {
                        drop(data);
                        wave_lease.release_bytes(leased_bytes);
                        drop(zip_writer);
                        return Err(cleanup_zip_artifacts(ctx, &part_zip, &created_ancestors));
                    }
                    let start_pos = zip_writer.position().unwrap_or(0);
                    let mut file_copied = 0u64;
                    let write_res = if let Some(ref mem_bytes) = data {
                        let mut cursor_r = io::Cursor::new(mem_bytes.as_slice());
                        zip_writer.write_stream(&rel_str, &mut cursor_r, level, |chunk| {
                            if ctx.check_control().is_err() {
                                return Err(io::Error::new(
                                    io::ErrorKind::Interrupted,
                                    "cancelled",
                                ));
                            }
                            file_copied = file_copied.saturating_add(chunk);
                            let bps = write_meter.record(chunk);
                            if last_ui_push.elapsed() >= Duration::from_millis(50) {
                                let total_done = completed_bytes.saturating_add(file_copied);
                                let rem = checkpoint.total_bytes.saturating_sub(total_done);
                                let eta = if bps > 1.0 { Some(rem as f64 / bps) } else { None };
                                ctx.update(|s| {
                                    s.ram_batch_active = true;
                                    s.current_file_name = format!("Archiving from RAM: {rel_str}");
                                    s.buffered_bytes = buffered_bytes.max(total_done);
                                    s.completed_bytes = total_done;
                                    s.completed_files = completed_files;
                                    s.speed_bytes_per_sec = bps;
                                    s.eta_secs = eta;
                                });
                                last_ui_push = Instant::now();
                            }
                            Ok(())
                        })
                    } else {
                        match open_source_sequential(&item.source_path) {
                            Ok(mut src_file) => {
                                zip_writer.write_stream(&rel_str, &mut src_file, level, |chunk| {
                                    if ctx.check_control().is_err() {
                                        return Err(io::Error::new(
                                            io::ErrorKind::Interrupted,
                                            "cancelled",
                                        ));
                                    }
                                    file_copied = file_copied.saturating_add(chunk);
                                    buffered_bytes = buffered_bytes.saturating_add(chunk);
                                    let bps = write_meter.record(chunk);
                                    if last_ui_push.elapsed() >= Duration::from_millis(50) {
                                        let total_done =
                                            completed_bytes.saturating_add(file_copied);
                                        let rem =
                                            checkpoint.total_bytes.saturating_sub(total_done);
                                        let eta =
                                            if bps > 1.0 { Some(rem as f64 / bps) } else { None };
                                        ctx.update(|s| {
                                            s.ram_batch_active = true;
                                            s.current_file_name = rel_str.clone();
                                            s.buffered_bytes = buffered_bytes.max(total_done);
                                            s.completed_bytes = total_done;
                                            s.completed_files = completed_files;
                                            s.speed_bytes_per_sec = bps;
                                            s.eta_secs = eta;
                                        });
                                        last_ui_push = Instant::now();
                                    }
                                    Ok(())
                                })
                            }
                            Err(e) => Err(e),
                        }
                    };

                    match write_res {
                        Ok(written) => {
                            completed_bytes = completed_bytes.saturating_add(written);
                            buffered_bytes = buffered_bytes.max(completed_bytes);
                            completed_files += 1;
                            checkpoint.files[file_idx].state = FileCheckpointState::Completed;
                            if last_ui_push.elapsed() >= Duration::from_millis(50) {
                                let rem = checkpoint.total_bytes.saturating_sub(completed_bytes);
                                let bps = write_meter.smoothed_bps;
                                let eta = if bps > 1.0 { Some(rem as f64 / bps) } else { None };
                                ctx.update(|s| {
                                    s.ram_batch_active = true;
                                    s.current_file_name = format!("Archiving from RAM: {rel_str}");
                                    s.buffered_bytes = buffered_bytes;
                                    s.completed_bytes = completed_bytes;
                                    s.completed_files = completed_files;
                                    if bps > 1.0 {
                                        s.speed_bytes_per_sec = bps;
                                        s.eta_secs = eta;
                                    }
                                });
                                last_ui_push = Instant::now();
                            }
                            file_done = true;
                        }
                        Err(e) => {
                            if e.kind() == io::ErrorKind::Interrupted
                                && e.to_string() == "cancelled"
                            {
                                drop(data);
                                wave_lease.release_bytes(leased_bytes);
                                drop(zip_writer);
                                return Err(cleanup_zip_artifacts(
                                    ctx,
                                    &part_zip,
                                    &created_ancestors,
                                ));
                            }
                            let _ = zip_writer.rewind_to(start_pos);
                            let _ = zip_writer.inner_mut().set_len(start_pos);
                            if is_transient_network_io_error(&e) && net_retries < 3 {
                                net_retries += 1;
                                ctx.update(|s| {
                                    s.current_file_name = format!(
                                        "Network hiccup — retrying ({net_retries}/3): {rel_str}"
                                    );
                                });
                                thread::sleep(Duration::from_millis(
                                    250 * (1u64 << (net_retries - 1)),
                                ));
                                continue;
                            }
                            let err_path = if data.is_some() {
                                &part_zip
                            } else {
                                &item.source_path
                            };
                            match ctx.wait_error(classify_io_error(err_path, &e)) {
                                ErrorDecision::Retry => continue,
                                ErrorDecision::Skip => {
                                    skipped_files += 1;
                                    completed_files += 1;
                                    completed_bytes =
                                        completed_bytes.saturating_add(item.expected_bytes);
                                    buffered_bytes = buffered_bytes.max(completed_bytes);
                                    checkpoint.files[file_idx].state = FileCheckpointState::Skipped;
                                    ctx.update(|s| {
                                        s.buffered_bytes = buffered_bytes;
                                        s.completed_bytes = completed_bytes;
                                        s.completed_files = completed_files;
                                        s.skipped_files = skipped_files;
                                    });
                                    file_done = true;
                                }
                                ErrorDecision::Cancel => {
                                    drop(data);
                                    wave_lease.release_bytes(leased_bytes);
                                    drop(zip_writer);
                                    return Err(cleanup_zip_artifacts(
                                        ctx,
                                        &part_zip,
                                        &created_ancestors,
                                    ));
                                }
                            }
                        }
                    }
                }
                drop(data);
                wave_lease.release_bytes(leased_bytes);
            }
            drop(slots);
            drop(wave_lease);
            idx += wave_count;
            continue;
        }

        // Standard streaming ZIP path (large files >= 4 MiB or short runs / low RAM).
        let item = checkpoint.files[idx].clone();
        let rel_str = item.relative_path.to_string_lossy().replace('\\', "/");
        if idx == 0
            || item.expected_bytes >= 1024 * 1024
            || last_ui_push.elapsed() >= Duration::from_millis(50)
        {
            ctx.update(|s| {
                s.ram_batch_active = false;
                s.current_file_name = rel_str.clone();
                s.current_file_bytes = 0;
                s.current_file_total = item.expected_bytes;
                s.completed_bytes = completed_bytes;
                s.buffered_bytes = completed_bytes;
                s.completed_files = completed_files;
            });
            last_ui_push = Instant::now();
        }

        let mut file_done = false;
        let mut net_retries = 0usize;
        while !file_done {
            if ctx.check_control().is_err() {
                drop(zip_writer);
                return Err(cleanup_zip_artifacts(ctx, &part_zip, &created_ancestors));
            }

            let start_pos = zip_writer.position().unwrap_or(0);
            let open_res = open_source_sequential(&item.source_path);
            let mut src_file = match open_res {
                Ok(f) => f,
                Err(e) => match ctx.wait_error(classify_io_error(&item.source_path, &e)) {
                    ErrorDecision::Retry => continue,
                    ErrorDecision::Skip => {
                        skipped_files += 1;
                        completed_files += 1;
                        completed_bytes = completed_bytes.saturating_add(item.expected_bytes);
                        buffered_bytes = completed_bytes;
                        checkpoint.files[idx].state = FileCheckpointState::Skipped;
                        ctx.update(|s| {
                            s.completed_bytes = completed_bytes;
                            s.buffered_bytes = buffered_bytes;
                            s.completed_files = completed_files;
                            s.skipped_files = skipped_files;
                        });
                        file_done = true;
                        continue;
                    }
                    ErrorDecision::Cancel => {
                        drop(zip_writer);
                        return Err(cleanup_zip_artifacts(ctx, &part_zip, &created_ancestors));
                    }
                },
            };

            let mut file_copied = 0u64;
            let write_res = zip_writer.write_stream(&rel_str, &mut src_file, level, |chunk| {
                if ctx.check_control().is_err() {
                    return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
                }
                file_copied = file_copied.saturating_add(chunk);
                let bps = write_meter.record(chunk);
                if last_ui_push.elapsed() >= Duration::from_millis(50) {
                    let total_done = completed_bytes.saturating_add(file_copied);
                    let rem = checkpoint.total_bytes.saturating_sub(total_done);
                    let eta = if bps > 1.0 { Some(rem as f64 / bps) } else { None };
                    ctx.update(|s| {
                        s.ram_batch_active = false;
                        s.current_file_name = rel_str.clone();
                        s.current_file_total = item.expected_bytes;
                        s.completed_bytes = total_done;
                        s.buffered_bytes = total_done;
                        s.completed_files = completed_files;
                        s.current_file_bytes = file_copied;
                        s.speed_bytes_per_sec = bps;
                        s.eta_secs = eta;
                    });
                    last_ui_push = Instant::now();
                }
                Ok(())
            });

            match write_res {
                Ok(written) => {
                    completed_bytes = completed_bytes.saturating_add(written);
                    buffered_bytes = completed_bytes;
                    completed_files += 1;
                    checkpoint.files[idx].state = FileCheckpointState::Completed;
                    if item.expected_bytes >= 1024 * 1024
                        || last_ui_push.elapsed() >= Duration::from_millis(50)
                    {
                        let rem = checkpoint.total_bytes.saturating_sub(completed_bytes);
                        let bps = write_meter.smoothed_bps;
                        let eta = if bps > 1.0 { Some(rem as f64 / bps) } else { None };
                        ctx.update(|s| {
                            s.ram_batch_active = false;
                            s.current_file_name = rel_str.clone();
                            s.completed_bytes = completed_bytes;
                            s.buffered_bytes = buffered_bytes;
                            s.completed_files = completed_files;
                            s.current_file_bytes = written;
                            s.current_file_total = item.expected_bytes;
                            if bps > 1.0 {
                                s.speed_bytes_per_sec = bps;
                                s.eta_secs = eta;
                            }
                        });
                        last_ui_push = Instant::now();
                    }
                    file_done = true;
                }
                Err(e) => {
                    if e.kind() == io::ErrorKind::Interrupted && e.to_string() == "cancelled" {
                        // Drop immediately without flushing/truncating before removing `.troy_part`.
                        drop(zip_writer);
                        return Err(cleanup_zip_artifacts(ctx, &part_zip, &created_ancestors));
                    }
                    let _ = zip_writer.rewind_to(start_pos);
                    let _ = zip_writer.inner_mut().set_len(start_pos);
                    if is_transient_network_io_error(&e) && net_retries < 3 {
                        net_retries += 1;
                        ctx.update(|s| {
                            s.current_file_name =
                                format!("Network hiccup — retrying ({net_retries}/3): {rel_str}");
                            s.completed_bytes = completed_bytes;
                            s.current_file_bytes = 0;
                        });
                        thread::sleep(Duration::from_millis(250 * (1u64 << (net_retries - 1))));
                        continue;
                    }
                    match ctx.wait_error(classify_io_error(&item.source_path, &e)) {
                        ErrorDecision::Retry => {
                            ctx.update(|s| {
                                s.completed_bytes = completed_bytes;
                                s.current_file_bytes = 0;
                            });
                            continue;
                        }
                        ErrorDecision::Skip => {
                            skipped_files += 1;
                            completed_files += 1;
                            completed_bytes = completed_bytes.saturating_add(item.expected_bytes);
                            buffered_bytes = completed_bytes;
                            checkpoint.files[idx].state = FileCheckpointState::Skipped;
                            ctx.update(|s| {
                                s.completed_bytes = completed_bytes;
                                s.buffered_bytes = buffered_bytes;
                                s.completed_files = completed_files;
                                s.skipped_files = skipped_files;
                            });
                            file_done = true;
                        }
                        ErrorDecision::Cancel => {
                            drop(zip_writer);
                            return Err(cleanup_zip_artifacts(ctx, &part_zip, &created_ancestors));
                        }
                    }
                }
            }
        }
        idx += 1;
    }

    // Final cancel check BEFORE finalizing and committing `.zip.troy_part -> .zip`.
    if ctx.check_control().is_err() {
        drop(zip_writer);
        return Err(cleanup_zip_artifacts(ctx, &part_zip, &created_ancestors));
    }

    ctx.update(|s| {
        s.ram_batch_active = false;
        s.completed_bytes = completed_bytes;
        s.buffered_bytes = completed_bytes;
        s.completed_files = completed_files;
        s.current_file_name = "Finalizing ZIP archive…".to_string();
    });
    match zip_writer.finish() {
        Ok(mut pw) => {
            if let Err(e) = pw.sync_final() {
                drop(pw);
                let _ = ctx.wait_error(classify_io_error(&part_zip, &e));
                return Err(cleanup_zip_artifacts(ctx, &part_zip, &created_ancestors));
            }
            drop(pw);
        }
        Err(e) => {
            let _ = ctx.wait_error(classify_io_error(&part_zip, &e));
            return Err(cleanup_zip_artifacts(ctx, &part_zip, &created_ancestors));
        }
    }

    // Final cancel check right before touching `dest_zip` so cancelling during finalize wipes `.troy_part`.
    if ctx.check_control().is_err() {
        return Err(cleanup_zip_artifacts(ctx, &part_zip, &created_ancestors));
    }

    loop {
        if dest_zip.exists() {
            let _ = force_remove_file_with_retry(&dest_zip);
        }
        match fs::rename(&part_zip, &dest_zip) {
            Ok(()) => break,
            Err(e) => match ctx.wait_error(classify_io_error(&dest_zip, &e)) {
                ErrorDecision::Retry => continue,
                ErrorDecision::Skip | ErrorDecision::Cancel => {
                    return Err(cleanup_zip_artifacts(ctx, &part_zip, &created_ancestors));
                }
            },
        }
    }

    Ok(skipped_files)
}

/// Permanently removes a staged path, using a 4-thread parallel file deleter for
/// large directories while staying strictly symlink/junction-safe, read-only-safe, and retried.
fn remove_permanently_fast(path: &Path) -> Result<(), String> {
    force_remove_dir_all_with_retry(path)
}

struct StagedDeleteEntry {
    original: PathBuf,
    staged: PathBuf,
    size: u64,
}

fn delete_originals_transactionally(
    ctx: &TaskCtx<'_>,
    items: Vec<(PathBuf, u64)>,
    policy: &dyn SystemPathsPolicy,
) -> Option<DeleteBatchReport> {
    let mut combined = DeleteBatchReport::default();
    let mut staged_items: Vec<StagedDeleteEntry> = Vec::new();
    let mut stage_dirs: Vec<PathBuf> = Vec::new();

    for (idx, (path, size)) in items.into_iter().enumerate() {
        if ctx.check_control().is_err() {
            for entry in staged_items.iter().rev() {
                if entry.staged.exists() {
                    let _ = fs::rename(&entry.staged, &entry.original);
                }
            }
            for dir in stage_dirs.iter().rev() {
                let _ = force_remove_dir_all_with_retry(dir);
            }
            return None;
        }
        if let Err(reason) = policy.check(&path) {
            combined.failed.push((path, reason.to_string()));
            continue;
        }
        if let Ok(meta) = fs::symlink_metadata(&path) {
            if !crate::deletion::is_reparse_or_symlink(&meta) {
                if let Ok(canon) = fs::canonicalize(&path) {
                    if let Err(reason) = policy.check(&canon) {
                        combined.failed.push((path, reason.to_string()));
                        continue;
                    }
                }
            }
        } else {
            continue;
        }
        let Some(parent) = path.parent() else {
            combined
                .failed
                .push((path, "cannot delete root path".to_string()));
            continue;
        };
        let name = path
            .file_name()
            .map_or_else(|| "item".to_string(), |s| s.to_string_lossy().into_owned());
        let stage_dir = parent.join(format!(
            ".troy_backup_del_stage_{}_{}",
            std::process::id(),
            ctx.task_id
        ));
        if !stage_dirs.iter().any(|d| d == &stage_dir) {
            if let Err(e) = fs::create_dir_all(&stage_dir) {
                combined.failed.push((path, e.to_string()));
                continue;
            }
            stage_dirs.push(stage_dir.clone());
        }
        let staged_path = stage_dir.join(format!("{idx}_{name}"));
        match fs::rename(&path, &staged_path) {
            Ok(()) => staged_items.push(StagedDeleteEntry {
                original: path,
                staged: staged_path,
                size,
            }),
            Err(e) => combined.failed.push((path, e.to_string())),
        }
    }

    if ctx.check_control().is_err() {
        for entry in staged_items.iter().rev() {
            if entry.staged.exists() {
                let _ = fs::rename(&entry.staged, &entry.original);
            }
        }
        for dir in stage_dirs.iter().rev() {
            let _ = force_remove_dir_all_with_retry(dir);
        }
        return None;
    }

    for entry in &staged_items {
        match remove_permanently_fast(&entry.staged) {
            Ok(()) => {
                combined.succeeded.push(entry.original.clone());
                combined.total_freed_bytes =
                    combined.total_freed_bytes.saturating_add(entry.size);
            }
            Err(msg) => {
                if entry.staged.exists() {
                    let _ = fs::rename(&entry.staged, &entry.original);
                }
                combined.failed.push((entry.original.clone(), msg));
            }
        }
    }
    for dir in stage_dirs.iter().rev() {
        let _ = force_remove_dir_all_with_retry(dir);
    }
    Some(combined)
}

fn rollback_staged_deletes(
    shared: &(Mutex<QueueInner>, Condvar),
    task_id: u64,
    staged_items: &[StagedDeleteEntry],
    stage_dirs: &[PathBuf],
) {
    update_task(shared, task_id, |s| {
        s.current_file_name = "Restoring cancelled items…".to_string();
    });
    for entry in staged_items.iter().rev() {
        if entry.staged.exists() {
            let _ = fs::rename(&entry.staged, &entry.original);
        }
    }
    for dir in stage_dirs.iter().rev() {
        let _ = force_remove_dir_all_with_retry(dir);
    }
    update_task(shared, task_id, |s| {
        s.status = TaskStatus::Cancelled;
        s.completed_bytes = 0;
        s.buffered_bytes = 0;
        s.ram_batch_active = false;
        s.completed_files = 0;
        s.speed_bytes_per_sec = 0.0;
        s.eta_secs = None;
        s.current_file_name = "All items restored".to_string();
    });
}

fn run_delete_job(
    ctx: &TaskCtx<'_>,
    items: Vec<(PathBuf, u64)>,
    mode: DeleteMode,
    policy: &dyn SystemPathsPolicy,
    trash: &dyn TrashProvider,
) {
    let total_files = items.len();
    let total_bytes: u64 = items.iter().map(|(_, s)| *s).fold(0u64, u64::saturating_add);
    ctx.update(|s| {
        s.status = TaskStatus::Running;
        s.total_files = total_files;
        s.total_bytes = total_bytes;
    });

    let mut combined = DeleteBatchReport::default();
    let mut staged_items: Vec<StagedDeleteEntry> = Vec::new();
    let mut stage_dirs: Vec<PathBuf> = Vec::new();
    let mut done_bytes = 0u64;
    let mut done_files = 0usize;
    let mut last_ui_push = Instant::now() - Duration::from_millis(100);

    // Phase 1: Atomically move each item into a per-parent hidden staging directory
    // on the same volume so cancellation before commit restores every item instantaneously.
    for (idx, (path, size)) in items.into_iter().enumerate() {
        if ctx.check_control().is_err() {
            rollback_staged_deletes(ctx.shared, ctx.task_id, &staged_items, &stage_dirs);
            return;
        }
        let name = path
            .file_name()
            .map_or_else(|| path.to_string_lossy().into_owned(), |s| s.to_string_lossy().into_owned());
        if last_ui_push.elapsed() >= Duration::from_millis(60) {
            ctx.update(|s| {
                s.current_file_name = name.clone();
                s.current_file_bytes = 0;
                s.current_file_total = size;
            });
            last_ui_push = Instant::now();
        }

        // Re-verify safety policy (including canonicalized non-symlink target).
        if let Err(reason) = policy.check(&path) {
            combined.failed.push((path, reason.to_string()));
            done_bytes = done_bytes.saturating_add(size);
            done_files += 1;
            continue;
        }
        match fs::symlink_metadata(&path) {
            Ok(meta) => {
                if !crate::deletion::is_reparse_or_symlink(&meta) {
                    if let Ok(canon) = fs::canonicalize(&path) {
                        if let Err(reason) = policy.check(&canon) {
                            combined.failed.push((path, reason.to_string()));
                            done_bytes = done_bytes.saturating_add(size);
                            done_files += 1;
                            continue;
                        }
                    }
                }
            }
            Err(e) => {
                combined
                    .failed
                    .push((path.clone(), format!("cannot stat {}: {e}", path.display())));
                done_bytes = done_bytes.saturating_add(size);
                done_files += 1;
                continue;
            }
        }

        let Some(parent) = path.parent() else {
            combined
                .failed
                .push((path.clone(), "cannot delete root path".to_string()));
            done_bytes = done_bytes.saturating_add(size);
            done_files += 1;
            continue;
        };
        let stage_dir = parent.join(format!(
            ".troy_delete_stage_{}_{}",
            std::process::id(),
            ctx.task_id
        ));
        if !stage_dirs.iter().any(|d| d == &stage_dir) {
            if let Err(e) = fs::create_dir_all(&stage_dir) {
                combined.failed.push((path, e.to_string()));
                done_bytes = done_bytes.saturating_add(size);
                done_files += 1;
                continue;
            }
            stage_dirs.push(stage_dir.clone());
        }
        let staged_path = stage_dir.join(format!("{idx}_{name}"));
        match fs::rename(&path, &staged_path) {
            Ok(()) => {
                staged_items.push(StagedDeleteEntry {
                    original: path,
                    staged: staged_path,
                    size,
                });
            }
            Err(e) => {
                combined.failed.push((path, e.to_string()));
            }
        }

        done_bytes = done_bytes.saturating_add(size);
        done_files += 1;
        if last_ui_push.elapsed() >= Duration::from_millis(60) {
            ctx.update(|s| {
                s.completed_bytes = done_bytes;
                s.completed_files = done_files;
                s.current_file_bytes = size;
            });
            last_ui_push = Instant::now();
        }
    }

    // Final cancel check before irreversible commit.
    if ctx.check_control().is_err() {
        rollback_staged_deletes(ctx.shared, ctx.task_id, &staged_items, &stage_dirs);
        return;
    }

    // Phase 2: Commit staged deletions and remove temporary staging folders.
    for (i, entry) in staged_items.iter().enumerate() {
        if ctx.check_control().is_err() {
            rollback_staged_deletes(ctx.shared, ctx.task_id, &staged_items[i..], &stage_dirs);
            return;
        }
        let res = match mode {
            DeleteMode::Permanent => remove_permanently_fast(&entry.staged),
            DeleteMode::SystemTrash => match fs::rename(&entry.staged, &entry.original) {
                Ok(()) => trash.move_to_trash(&entry.original),
                Err(e) => Err(e.to_string()),
            },
        };
        match res {
            Ok(()) => {
                combined.succeeded.push(entry.original.clone());
                combined.total_freed_bytes =
                    combined.total_freed_bytes.saturating_add(entry.size);
            }
            Err(msg) => {
                if entry.staged.exists() {
                    let _ = fs::rename(&entry.staged, &entry.original);
                }
                combined.failed.push((entry.original.clone(), msg));
            }
        }
    }

    for dir in stage_dirs.iter().rev() {
        let _ = fs::remove_dir_all(dir);
    }

    let failed_count = combined.failed.len();
    ctx.push_completed_delete(combined);
    ctx.update(|s| {
        s.completed_bytes = done_bytes;
        s.completed_files = done_files;
        s.status = if failed_count == 0 {
            TaskStatus::Completed
        } else {
            TaskStatus::CompletedWithSkipped {
                skipped: failed_count,
            }
        };
        s.current_file_name = if failed_count == 0 {
            "Deleted successfully".to_string()
        } else {
            format!("Deleted ({failed_count} failed)")
        };
    });
}

fn part_file_path(final_path: &Path) -> PathBuf {
    let mut s = final_path.as_os_str().to_os_string();
    s.push(".troy_part");
    PathBuf::from(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_space_names_and_self_recursion() {
        let tmp = tempfile::TempDir::new().unwrap();
        let src_dir = tmp.path().join("src");
        fs::create_dir_all(&src_dir).unwrap();
        let dest_dir = tmp.path().join("dest");
        fs::create_dir_all(&dest_dir).unwrap();

        let src = BackupSourceItem {
            path: src_dir.clone(),
            name: "src".into(),
            allocated_bytes: 1024,
            is_dir: true,
        };

        // Valid request
        let ok = validate_backup_request(&BackupRequest {
            destination_dir: dest_dir.clone(),
            target_name: "my_backup".into(),
            mode: BackupMode::Copy,
            sources: vec![src.clone()],
            delete_originals_after: false,
        });
        assert!(ok.error.is_none());
        assert!(ok.has_enough_space);
        assert!(ok.available_bytes.unwrap() > 0);

        // Self-recursion rejected
        let rec = validate_backup_request(&BackupRequest {
            destination_dir: src_dir.clone(),
            target_name: "nested".into(),
            mode: BackupMode::Copy,
            sources: vec![src.clone()],
            delete_originals_after: false,
        });
        assert!(rec.error.as_deref().unwrap().contains("recursion"));

        // Invalid chars rejected
        let bad = validate_backup_request(&BackupRequest {
            destination_dir: dest_dir.clone(),
            target_name: "bad:name*".into(),
            mode: BackupMode::Zip(ZipCompressionLevel::Strong),
            sources: vec![src],
            delete_originals_after: false,
        });
        assert!(bad.error.is_some());
    }

    #[test]
    fn async_copy_and_zip_backups_complete_cleanly() {
        let tmp = tempfile::TempDir::new().unwrap();
        let src_dir = tmp.path().join("data");
        fs::create_dir_all(src_dir.join("sub")).unwrap();
        fs::write(src_dir.join("a.txt"), b"hello world ".repeat(500)).unwrap();
        fs::write(src_dir.join("sub").join("b.bin"), vec![42u8; 4096]).unwrap();

        let dest_dir = tmp.path().join("backups");
        fs::create_dir_all(&dest_dir).unwrap();

        let mgr = TaskQueueManager::with_checkpoint_dir(tmp.path().join("cp"));
        let source_item = BackupSourceItem {
            path: src_dir.clone(),
            name: "data".into(),
            allocated_bytes: 10_096,
            is_dir: true,
        };

        let copy_id = mgr.enqueue_backup(BackupRequest {
            destination_dir: dest_dir.clone(),
            target_name: "copy_out".into(),
            mode: BackupMode::Copy,
            sources: vec![source_item.clone()],
            delete_originals_after: false,
        });
        let zip_id = mgr.enqueue_backup(BackupRequest {
            destination_dir: dest_dir.clone(),
            target_name: "archive_out".into(),
            mode: BackupMode::Zip(ZipCompressionLevel::Strong),
            sources: vec![source_item],
            delete_originals_after: false,
        });

        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let snap = mgr.snapshot();
            let done = snap
                .tasks
                .iter()
                .filter(|t| t.id == copy_id || t.id == zip_id)
                .all(|t| t.status == TaskStatus::Completed);
            if done {
                break;
            }
            assert!(Instant::now() < deadline, "backup tasks timed out: {snap:?}");
            thread::sleep(Duration::from_millis(20));
        }

        assert!(dest_dir.join("copy_out").join("data").join("a.txt").exists());
        assert!(dest_dir
            .join("copy_out")
            .join("data")
            .join("sub")
            .join("b.bin")
            .exists());
        let zip_bytes = fs::read(dest_dir.join("archive_out.zip")).unwrap();
        assert_eq!(&zip_bytes[0..4], &0x0403_4b50u32.to_le_bytes());
    }

    #[test]
    fn error_recovery_allows_skip_and_retry() {
        let tmp = tempfile::TempDir::new().unwrap();
        let missing = tmp.path().join("does_not_exist.bin");
        let real = tmp.path().join("real.txt");
        fs::write(&real, b"keep me").unwrap();
        let dest_dir = tmp.path().join("dest");
        fs::create_dir_all(&dest_dir).unwrap();

        let mgr = TaskQueueManager::with_checkpoint_dir(tmp.path().join("cp"));
        let id = mgr.enqueue_backup(BackupRequest {
            destination_dir: dest_dir.clone(),
            target_name: "recover_test".into(),
            mode: BackupMode::Copy,
            sources: vec![
                BackupSourceItem {
                    path: missing,
                    name: "does_not_exist.bin".into(),
                    allocated_bytes: 100,
                    is_dir: false,
                },
                BackupSourceItem {
                    path: real,
                    name: "real.txt".into(),
                    allocated_bytes: 7,
                    is_dir: false,
                },
            ],
            delete_originals_after: false,
        });

        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let snap = mgr.snapshot();
            if let Some(t) = snap.tasks.iter().find(|t| t.id == id) {
                if let TaskStatus::PausedWithError(ref detail) = t.status {
                    assert!(!detail.remediation.is_empty());
                    mgr.skip_failed_file(id);
                } else if matches!(t.status, TaskStatus::CompletedWithSkipped { skipped: 1 }) {
                    break;
                }
            }
            assert!(Instant::now() < deadline, "recovery test timed out");
            thread::sleep(Duration::from_millis(20));
        }
        assert!(dest_dir.join("recover_test").join("real.txt").exists());
    }

    #[test]
    fn cancelling_copy_backup_cleans_up_partial_destination() {
        let tmp = tempfile::TempDir::new().unwrap();
        let real = tmp.path().join("ok.txt");
        fs::write(&real, b"hello world").unwrap();
        let missing = tmp.path().join("missing.bin");
        let dest_dir = tmp.path().join("dest");
        fs::create_dir_all(&dest_dir).unwrap();

        let mgr = TaskQueueManager::with_checkpoint_dir(tmp.path().join("cp"));
        let id = mgr.enqueue_backup(BackupRequest {
            destination_dir: dest_dir.clone(),
            target_name: "cancelled_copy".into(),
            mode: BackupMode::Copy,
            sources: vec![
                BackupSourceItem {
                    path: real.clone(),
                    name: "ok.txt".into(),
                    allocated_bytes: 11,
                    is_dir: false,
                },
                BackupSourceItem {
                    path: missing,
                    name: "missing.bin".into(),
                    allocated_bytes: 50,
                    is_dir: false,
                },
            ],
            delete_originals_after: true,
        });

        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let snap = mgr.snapshot();
            if let Some(t) = snap.tasks.iter().find(|t| t.id == id) {
                if matches!(t.status, TaskStatus::PausedWithError(_)) {
                    // First file was already copied; cancel now and verify full cleanup.
                    assert!(dest_dir.join("cancelled_copy").join("ok.txt").exists());
                    mgr.cancel_task(id);
                } else if t.status == TaskStatus::Cancelled {
                    break;
                }
            }
            assert!(Instant::now() < deadline, "cancel rollback test timed out");
            thread::sleep(Duration::from_millis(20));
        }

        assert!(
            !dest_dir.join("cancelled_copy").exists(),
            "partially written backup folder must be removed on cancel"
        );
        assert!(
            real.exists(),
            "original source file must never be deleted when backup is cancelled"
        );
    }

    #[test]
    fn backup_with_delete_originals_removes_sources_after_full_archive() {
        let tmp = tempfile::TempDir::new().unwrap();
        let src_file = tmp.path().join("payload.bin");
        fs::write(&src_file, vec![7u8; 2048]).unwrap();
        let dest_dir = tmp.path().join("dest");
        fs::create_dir_all(&dest_dir).unwrap();

        let mgr = TaskQueueManager::with_checkpoint_dir(tmp.path().join("cp"));
        let id = mgr.enqueue_backup(BackupRequest {
            destination_dir: dest_dir.clone(),
            target_name: "moved_archive".into(),
            mode: BackupMode::Zip(ZipCompressionLevel::Medium),
            sources: vec![BackupSourceItem {
                path: src_file.clone(),
                name: "payload.bin".into(),
                allocated_bytes: 2048,
                is_dir: false,
            }],
            delete_originals_after: true,
        });

        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let snap = mgr.snapshot();
            if snap
                .tasks
                .iter()
                .any(|t| t.id == id && t.status == TaskStatus::Completed)
            {
                break;
            }
            assert!(Instant::now() < deadline, "delete_originals test timed out");
            thread::sleep(Duration::from_millis(20));
        }

        assert!(dest_dir.join("moved_archive.zip").exists());
        assert!(
            !src_file.exists(),
            "original file should be deleted after archive completes"
        );
        let reports = mgr.poll_completed_deletes();
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].succeeded, vec![src_file]);
    }

    #[test]
    fn rollback_staged_deletes_restores_all_files_and_cleans_stage_dirs() {
        let tmp = tempfile::TempDir::new().unwrap();
        let f1 = tmp.path().join("a.txt");
        let f2 = tmp.path().join("b.txt");
        fs::write(&f1, b"alpha").unwrap();
        fs::write(&f2, b"beta").unwrap();

        let stage_dir = tmp.path().join(".troy_delete_stage_test");
        fs::create_dir_all(&stage_dir).unwrap();
        let s1 = stage_dir.join("0_a.txt");
        let s2 = stage_dir.join("1_b.txt");
        fs::rename(&f1, &s1).unwrap();
        fs::rename(&f2, &s2).unwrap();
        assert!(!f1.exists() && !f2.exists());

        let shared = (
            Mutex::new(QueueInner {
                next_id: 1,
                tasks: Vec::new(),
                pending_order: VecDeque::new(),
                completed_deletes: Vec::new(),
                busy_hdd_disks: HashSet::new(),
                repaint_cb: None,
                shutdown: false,
            }),
            Condvar::new(),
        );
        let staged = vec![
            StagedDeleteEntry {
                original: f1.clone(),
                staged: s1,
                size: 5,
            },
            StagedDeleteEntry {
                original: f2.clone(),
                staged: s2,
                size: 4,
            },
        ];
        rollback_staged_deletes(&shared, 1, &staged, std::slice::from_ref(&stage_dir));

        assert_eq!(fs::read(&f1).unwrap(), b"alpha");
        assert_eq!(fs::read(&f2).unwrap(), b"beta");
        assert!(!stage_dir.exists(), "temporary stage dir must be cleaned up");
    }

    #[test]
    fn many_files_parallel_copy_buffered_zip_and_parallel_delete() {
        let tmp = tempfile::TempDir::new().unwrap();
        let src_dir = tmp.path().join("many");
        for sub in 0..10 {
            let sub_dir = src_dir.join(format!("dir_{sub}"));
            fs::create_dir_all(&sub_dir).unwrap();
            for i in 0..20 {
                fs::write(sub_dir.join(format!("file_{i}.txt")), format!("payload {sub}-{i}"))
                    .unwrap();
            }
        }
        let dest_dir = tmp.path().join("out");
        fs::create_dir_all(&dest_dir).unwrap();

        let mgr = TaskQueueManager::with_checkpoint_dir(tmp.path().join("cp"));
        let source = BackupSourceItem {
            path: src_dir.clone(),
            name: "many".into(),
            allocated_bytes: 200 * 16,
            is_dir: true,
        };
        let copy_id = mgr.enqueue_backup(BackupRequest {
            destination_dir: dest_dir.clone(),
            target_name: "many_copy".into(),
            mode: BackupMode::Copy,
            sources: vec![source.clone()],
            delete_originals_after: false,
        });
        let zip_id = mgr.enqueue_backup(BackupRequest {
            destination_dir: dest_dir.clone(),
            target_name: "many_zip".into(),
            mode: BackupMode::Zip(ZipCompressionLevel::Weak),
            sources: vec![source],
            delete_originals_after: false,
        });

        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let snap = mgr.snapshot();
            let done = snap
                .tasks
                .iter()
                .filter(|t| t.id == copy_id || t.id == zip_id)
                .all(|t| t.status == TaskStatus::Completed);
            if done {
                break;
            }
            assert!(Instant::now() < deadline, "many-files backup timed out");
            thread::sleep(Duration::from_millis(20));
        }

        assert!(dest_dir.join("many_copy").join("many").join("dir_9").join("file_19.txt").exists());
        assert!(dest_dir.join("many_zip.zip").exists());

        // Parallel permanent delete of the copied 200-file tree.
        remove_permanently_fast(&dest_dir.join("many_copy")).unwrap();
        assert!(!dest_dir.join("many_copy").exists());
    }

    #[test]
    fn paced_writer_syncs_seeks_truncates_and_speed_meter_tracks_sliding_window() {
        let tmp = tempfile::TempDir::new().unwrap();
        let out_file = tmp.path().join("paced.bin");
        let f = OpenOptions::new()
            .create(true)
            .truncate(true)
            .read(true)
            .write(true)
            .open(&out_file)
            .unwrap();
        let mut pw = PacedFileWriter::new(f, 512 * 1024);
        // Small buffered writes + large direct write (>= BUF_CAP) + seek + set_len + sync_final
        pw.write_all(&vec![1u8; 300 * 1024]).unwrap();
        pw.write_all(&vec![2u8; 400 * 1024]).unwrap();
        pw.write_all(&vec![3u8; PacedFileWriter::BUF_CAP + 64]).unwrap();
        pw.flush().unwrap();
        let pos = pw.seek(SeekFrom::Start(128)).unwrap();
        assert_eq!(pos, 128);
        pw.set_len(128).unwrap();
        pw.write_all(b"tail").unwrap();
        pw.sync_final().unwrap();
        drop(pw);
        assert_eq!(fs::metadata(&out_file).unwrap().len(), 132);

        let mut meter = SpeedMeter::new();
        assert!(meter.record(1024 * 1024) > 0.0);
        thread::sleep(Duration::from_millis(90));
        let bps = meter.record_total(2 * 1024 * 1024);
        assert!(bps > 0.0);
    }

    #[test]
    fn repaint_callback_fires_and_error_paused_task_yields_queue_slot_to_next_task() {
        let tmp = tempfile::TempDir::new().unwrap();
        let missing = tmp.path().join("missing_first.bin");
        let big = tmp.path().join("big_second.bin");
        fs::write(&big, vec![0x5Au8; 2 * 1024 * 1024]).unwrap();
        let dest = tmp.path().join("dest");
        fs::create_dir_all(&dest).unwrap();

        let mgr = TaskQueueManager::with_checkpoint_dir(tmp.path().join("cp"));
        let wakes = Arc::new(AtomicUsize::new(0));
        let wakes_c = Arc::clone(&wakes);
        mgr.set_repaint_callback(Arc::new(move || {
            wakes_c.fetch_add(1, Ordering::Relaxed);
        }));

        // Task 1 will pause on a missing file and yield its running slot to Task 2.
        let id1 = mgr.enqueue_backup(BackupRequest {
            destination_dir: dest.clone(),
            target_name: "first_zip".into(),
            mode: BackupMode::Zip(ZipCompressionLevel::Medium),
            sources: vec![BackupSourceItem {
                path: missing,
                name: "missing_first.bin".into(),
                allocated_bytes: 128,
                is_dir: false,
            }],
            delete_originals_after: false,
        });
        let id2 = mgr.enqueue_backup(BackupRequest {
            destination_dir: dest.clone(),
            target_name: "second_zip".into(),
            mode: BackupMode::Zip(ZipCompressionLevel::Medium),
            sources: vec![BackupSourceItem {
                path: big,
                name: "big_second.bin".into(),
                allocated_bytes: 2 * 1024 * 1024,
                is_dir: false,
            }],
            delete_originals_after: false,
        });

        let deadline = Instant::now() + Duration::from_secs(15);
        let mut t2_done_while_t1_errored = false;
        loop {
            let snap = mgr.snapshot();
            let t1 = snap.tasks.iter().find(|t| t.id == id1).unwrap();
            let t2 = snap.tasks.iter().find(|t| t.id == id2).unwrap();
            if matches!(t1.status, TaskStatus::PausedWithError(_))
                && t2.status == TaskStatus::Completed
            {
                t2_done_while_t1_errored = true;
                mgr.skip_failed_file(id1);
            } else if matches!(t1.status, TaskStatus::CompletedWithSkipped { skipped: 1 })
                && t2.status == TaskStatus::Completed
            {
                break;
            }
            assert!(Instant::now() < deadline, "slot handoff timed out: {snap:?}");
            thread::sleep(Duration::from_millis(20));
        }

        assert!(t2_done_while_t1_errored);
        assert!(dest.join("second_zip.zip").exists());
        assert!(wakes.load(Ordering::Relaxed) >= 4);

        let net_err = io::Error::from_raw_os_error(64);
        assert!(is_transient_network_io_error(&net_err));
        let detail = classify_io_error(Path::new(r"\\nas\share\video.mp4"), &net_err);
        assert!(detail.summary.contains("Network"));
        assert!(!is_transient_network_io_error(&io::Error::from_raw_os_error(5)));
    }

    #[test]
    fn per_hdd_scheduler_runs_ssd_network_unknown_and_distinct_hdd_in_parallel() {
        let tmp = tempfile::TempDir::new().unwrap();
        let ssd_dir = tmp.path().join("ssd");
        let net_dir = tmp.path().join("net");
        let unk_dir = tmp.path().join("unk");
        let hdd1_dir = tmp.path().join("hdd1");
        let hdd2_dir = tmp.path().join("hdd2");
        for d in [&ssd_dir, &net_dir, &unk_dir, &hdd1_dir, &hdd2_dir] {
            fs::create_dir_all(d).unwrap();
        }

        let probe = troy_scanner::MockDeviceProbe::new();
        probe.insert(&ssd_dir, DriveMediaType::Ssd, "PhysicalDrive0");
        probe.insert(&net_dir, DriveMediaType::Network, r"\\nas\share\");
        probe.insert(&unk_dir, DriveMediaType::Unknown, "Unknown0");
        probe.insert(&hdd1_dir, DriveMediaType::Hdd, "PhysicalDrive1");
        probe.insert(&hdd2_dir, DriveMediaType::Hdd, "PhysicalDrive2");

        let ssd_disks = collect_hdd_disks_with_probe(std::slice::from_ref(&ssd_dir), &probe);
        let net_disks = collect_hdd_disks_with_probe(std::slice::from_ref(&net_dir), &probe);
        let unk_disks = collect_hdd_disks_with_probe(std::slice::from_ref(&unk_dir), &probe);
        let hdd1_disks = collect_hdd_disks_with_probe(std::slice::from_ref(&hdd1_dir), &probe);
        let hdd2_disks = collect_hdd_disks_with_probe(std::slice::from_ref(&hdd2_dir), &probe);
        assert!(ssd_disks.is_empty());
        assert!(net_disks.is_empty());
        assert!(unk_disks.is_empty());
        assert_eq!(hdd1_disks, vec!["PhysicalDrive1".to_string()]);
        assert_eq!(hdd2_disks, vec!["PhysicalDrive2".to_string()]);

        let make_rec = |id: u64, disks: Vec<String>| TaskRecord {
            snapshot: TaskProgressSnapshot {
                id,
                title: format!("t{id}"),
                source_scope: None,
                kind: TaskKindSummary::Delete { item_count: 1 },
                status: TaskStatus::Queued,
                total_bytes: 0,
                completed_bytes: 0,
                buffered_bytes: 0,
                ram_batch_active: false,
                total_files: 0,
                completed_files: 0,
                skipped_files: 0,
                current_file_name: String::new(),
                current_file_bytes: 0,
                current_file_total: 0,
                speed_bytes_per_sec: 0.0,
                eta_secs: None,
            },
            control: TaskControl::Run,
            control_flag: Arc::new(AtomicU8::new(CTRL_RUN)),
            payload: None,
            checkpoint_path: None,
            hdd_disks: Some(disks),
        };

        // Task 1 on HDD1, Task 2 on SSD, Task 3 on Network, Task 4 on Unknown, Task 5 on HDD2.
        // While PhysicalDrive1 is busy, SSD/Network/Unknown/HDD2 tasks all run in parallel;
        // Task 1 waits cleanly until PhysicalDrive1 is released.
        let tasks = vec![
            make_rec(1, hdd1_disks),
            make_rec(2, ssd_disks),
            make_rec(3, net_disks),
            make_rec(4, unk_disks),
            make_rec(5, hdd2_disks),
        ];
        let mut pending = VecDeque::from([1, 2, 3, 4, 5]);
        let mut busy = HashSet::from(["PhysicalDrive1".to_string()]);

        for expected_id in [2u64, 3, 4, 5] {
            let idx = find_next_runnable_pending(&pending, &tasks, &busy).unwrap();
            assert_eq!(pending.remove(idx), Some(expected_id));
        }
        assert_eq!(find_next_runnable_pending(&pending, &tasks, &busy), None);
        busy.remove("PhysicalDrive1");
        assert_eq!(find_next_runnable_pending(&pending, &tasks, &busy), Some(0));
    }

    #[test]
    fn cancelling_zip_backup_wipes_partial_archive_and_leaves_no_traces() {
        let tmp = tempfile::TempDir::new().unwrap();
        let src_ok = tmp.path().join("first.bin");
        fs::write(&src_ok, vec![0xABu8; 64 * 1024]).unwrap();
        let src_missing = tmp.path().join("missing.bin");
        let dest_dir = tmp.path().join("zip_dest");
        fs::create_dir_all(&dest_dir).unwrap();
        let cp_dir = tmp.path().join("cp");

        let mgr = TaskQueueManager::with_checkpoint_dir(cp_dir.clone());
        let id = mgr.enqueue_backup(BackupRequest {
            destination_dir: dest_dir.clone(),
            target_name: "aborted_archive".into(),
            mode: BackupMode::Zip(ZipCompressionLevel::Medium),
            sources: vec![
                BackupSourceItem {
                    path: src_ok.clone(),
                    name: "first.bin".into(),
                    allocated_bytes: 64 * 1024,
                    is_dir: false,
                },
                BackupSourceItem {
                    path: src_missing,
                    name: "missing.bin".into(),
                    allocated_bytes: 128,
                    is_dir: false,
                },
            ],
            delete_originals_after: true,
        });

        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let snap = mgr.snapshot();
            if let Some(t) = snap.tasks.iter().find(|t| t.id == id) {
                if matches!(t.status, TaskStatus::PausedWithError(_)) {
                    // Partial `.zip.troy_part` exists right now before cancel.
                    assert!(part_file_path(&dest_dir.join("aborted_archive.zip")).exists());
                    mgr.cancel_task(id);
                } else if t.status == TaskStatus::Cancelled {
                    break;
                }
            }
            assert!(Instant::now() < deadline, "zip cancel cleanup timed out");
            thread::sleep(Duration::from_millis(20));
        }

        // Destination must have ZERO traces (no `.zip`, no `.troy_part`, nothing at all).
        let remaining: Vec<_> = fs::read_dir(&dest_dir).unwrap().flatten().collect();
        assert!(
            remaining.is_empty(),
            "destination must be completely clean after ZIP cancel, found: {remaining:?}"
        );
        assert!(src_ok.exists(), "source must stay untouched");
        if cp_dir.exists() {
            let cp_left: Vec<_> = fs::read_dir(&cp_dir).unwrap().flatten().collect();
            assert!(cp_left.is_empty(), "checkpoint dir must have zero stale files");
        }
    }

    #[test]
    fn cancelling_copy_into_existing_folder_wipes_created_files_parts_and_subdirs_preserving_existing()
    {
        let tmp = tempfile::TempDir::new().unwrap();
        let src_dir = tmp.path().join("src_tree");
        let nested = src_dir.join("deep").join("sub");
        fs::create_dir_all(&nested).unwrap();
        let ok_file = nested.join("ro_payload.txt");
        fs::write(&ok_file, b"readonly test payload").unwrap();

        let dest_dir = tmp.path().join("dest_parent");
        let existing_target = dest_dir.join("existing_folder");
        fs::create_dir_all(&existing_target).unwrap();
        let preexisting = existing_target.join("keep_me.txt");
        fs::write(&preexisting, b"must survive cancel").unwrap();

        let mgr = TaskQueueManager::with_checkpoint_dir(tmp.path().join("cp"));
        let id = mgr.enqueue_backup(BackupRequest {
            destination_dir: dest_dir,
            target_name: "existing_folder".into(),
            mode: BackupMode::Copy,
            sources: vec![
                BackupSourceItem {
                    path: src_dir.clone(),
                    name: "src_tree".into(),
                    allocated_bytes: 21,
                    is_dir: true,
                },
                BackupSourceItem {
                    path: tmp.path().join("definitely_missing.bin"),
                    name: "definitely_missing.bin".into(),
                    allocated_bytes: 64,
                    is_dir: false,
                },
            ],
            delete_originals_after: false,
        });

        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let snap = mgr.snapshot();
            if let Some(t) = snap.tasks.iter().find(|t| t.id == id) {
                if matches!(t.status, TaskStatus::PausedWithError(_)) {
                    let copied = existing_target
                        .join("src_tree")
                        .join("deep")
                        .join("sub")
                        .join("ro_payload.txt");
                    if copied.exists() {
                        // Mark copied file read-only to verify readonly-safe rollback on Windows!
                        let mut perms = fs::metadata(&copied).unwrap().permissions();
                        perms.set_readonly(true);
                        let _ = fs::set_permissions(&copied, perms);
                    }
                    mgr.cancel_task(id);
                } else if t.status == TaskStatus::Cancelled {
                    break;
                }
            }
            assert!(Instant::now() < deadline, "existing-folder cancel timed out");
            thread::sleep(Duration::from_millis(20));
        }

        assert!(
            preexisting.exists(),
            "pre-existing file inside destination folder must survive cancel"
        );
        assert!(
            !existing_target.join("src_tree").exists(),
            "all newly created subdirs and read-only copied files must be wiped on cancel"
        );
        let entries: Vec<_> = fs::read_dir(&existing_target)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(entries, vec![std::ffi::OsString::from("keep_me.txt")]);
    }

    #[test]
    fn cancelling_copy_with_readonly_files_and_nested_ancestors_wipes_completely() {
        let tmp = tempfile::TempDir::new().unwrap();
        let nested_root = tmp.path().join("new_parent").join("backup_target");
        let deep = nested_root.join("a").join("b");
        let tracker = CopyRollbackTracker::new(nested_root.clone());
        fs::create_dir_all(&deep).unwrap();
        let ro_file = deep.join("locked_ro.dat");
        fs::write(&ro_file, b"read only data").unwrap();
        let mut perms = fs::metadata(&ro_file).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&ro_file, perms).unwrap();

        tracker.rollback().unwrap();
        assert!(!nested_root.exists(), "created root must be completely removed");
        assert!(
            !tmp.path().join("new_parent").exists(),
            "newly created empty ancestor directory must also be removed"
        );
        let leftovers: Vec<_> = fs::read_dir(tmp.path()).unwrap().flatten().collect();
        assert!(
            leftovers.is_empty(),
            "zero rollback staging folders or traces may remain: {leftovers:?}"
        );
    }

    #[test]
    fn ram_batch_budget_topology_lease_and_overflow_edge_cases() {
        const GIB: u64 = 1024 * 1024 * 1024;
        const MIB: u64 = 1024 * 1024;

        // 32-bit target -> disabled (0)
        let mem64 = SystemMemoryInfo {
            avail_phys_bytes: 48 * GIB,
            total_phys_bytes: 64 * GIB,
            avail_virtual_bytes: u64::MAX,
            memory_load_pct: 25,
        };
        assert_eq!(compute_ram_batch_budget(mem64, 0, false, false), 0);

        // High memory pressure (>= 85%) -> disabled (0)
        let mem_hot = SystemMemoryInfo {
            memory_load_pct: 86,
            ..mem64
        };
        assert_eq!(compute_ram_batch_budget(mem_hot, 0, true, true), 0);

        // 4 GB low-RAM machine with only 1.2 GiB free -> disabled (0)
        let mem4 = SystemMemoryInfo {
            avail_phys_bytes: 1200 * MIB,
            total_phys_bytes: 4 * GIB,
            avail_virtual_bytes: u64::MAX,
            memory_load_pct: 70,
        };
        assert_eq!(compute_ram_batch_budget(mem4, 0, false, true), 0);

        // 8 GB machine with 4 GiB free -> gentle 256 MiB cap
        let mem8 = SystemMemoryInfo {
            avail_phys_bytes: 4 * GIB,
            total_phys_bytes: 8 * GIB,
            avail_virtual_bytes: u64::MAX,
            memory_load_pct: 50,
        };
        assert_eq!(compute_ram_batch_budget(mem8, 0, false, true), 256 * MIB);

        // 64 GB machine with 48 GiB free -> 512 MiB normal, 1 GiB on same HDD
        assert_eq!(compute_ram_batch_budget(mem64, 0, false, true), 512 * MIB);
        assert_eq!(compute_ram_batch_budget(mem64, 0, true, true), 1024 * MIB);

        // Global contention across concurrent tasks reduces available budget cleanly
        let after_heavy_use = compute_ram_batch_budget(mem64, 1900 * MIB, false, true);
        assert!((MIN_RAM_BATCH_BYTES..=148 * MIB).contains(&after_heavy_use));
        assert_eq!(compute_ram_batch_budget(mem64, 2030 * MIB, false, true), 0);

        // RAII RamBudgetLease releases partial and remaining bytes cleanly on drop
        let before = GLOBAL_RAM_BATCH_IN_USE.load(Ordering::Acquire);
        {
            let lease = RamBudgetLease::new();
            assert!(lease.try_reserve(10 * MIB, before + 20 * MIB));
            assert!(!lease.try_reserve(15 * MIB, before + 20 * MIB));
            lease.release_bytes(4 * MIB);
            assert_eq!(GLOBAL_RAM_BATCH_IN_USE.load(Ordering::Acquire), before + 6 * MIB);
        }
        assert_eq!(GLOBAL_RAM_BATCH_IN_USE.load(Ordering::Acquire), before);

        // Topology detection for same HDD, distinct HDD, HDD->Network, SSD->SSD
        let tmp = tempfile::TempDir::new().unwrap();
        let hdd_a = tmp.path().join("hdd_a");
        let hdd_b = tmp.path().join("hdd_b");
        let net = tmp.path().join("net");
        let ssd = tmp.path().join("ssd");
        for d in [&hdd_a, &hdd_b, &net, &ssd] {
            fs::create_dir_all(d).unwrap();
        }
        let probe = troy_scanner::MockDeviceProbe::new();
        probe.insert(&hdd_a, DriveMediaType::Hdd, "PhysicalDrive1");
        probe.insert(&hdd_b, DriveMediaType::Hdd, "PhysicalDrive2");
        probe.insert(&net, DriveMediaType::Network, r"\\nas\share\");
        probe.insert(&ssd, DriveMediaType::Ssd, "PhysicalDrive0");

        let same_hdd = probe_transfer_topology_with_probe(Some(&hdd_a), &hdd_a, &probe);
        assert!(same_hdd.same_physical_hdd && same_hdd.read_workers == 1 && same_hdd.write_workers == 1);
        assert_eq!(
            select_transfer_mode(same_hdd, 256 * MIB, 20),
            TransferMode::AlternatingSameHdd
        );

        let diff_hdd = probe_transfer_topology_with_probe(Some(&hdd_a), &hdd_b, &probe);
        assert!(!diff_hdd.same_physical_hdd && diff_hdd.read_workers == 1 && diff_hdd.write_workers == 1);
        assert_eq!(
            select_transfer_mode(diff_hdd, 256 * MIB, 20),
            TransferMode::OverlappedPipeline
        );

        let hdd_to_net = probe_transfer_topology_with_probe(Some(&hdd_a), &net, &probe);
        assert!(!hdd_to_net.same_physical_hdd && hdd_to_net.read_workers == 1 && hdd_to_net.write_workers == 6);
        assert_eq!(
            select_transfer_mode(hdd_to_net, 256 * MIB, 20),
            TransferMode::OverlappedPipeline
        );

        let net_to_hdd = probe_transfer_topology_with_probe(Some(&net), &hdd_a, &probe);
        assert!(!net_to_hdd.same_physical_hdd && net_to_hdd.read_workers == 6 && net_to_hdd.write_workers == 1);
        assert_eq!(
            select_transfer_mode(net_to_hdd, 256 * MIB, 20),
            TransferMode::OverlappedPipeline
        );

        let ssd_to_ssd = probe_transfer_topology_with_probe(Some(&ssd), &ssd, &probe);
        assert!(!ssd_to_ssd.same_physical_hdd && ssd_to_ssd.read_workers == 4 && ssd_to_ssd.write_workers == 4);
        assert_eq!(
            select_transfer_mode(ssd_to_ssd, 256 * MIB, 20),
            TransferMode::OverlappedPipeline
        );

        // Low RAM or tiny file count -> DirectStreaming
        assert_eq!(
            select_transfer_mode(same_hdd, 0, 20),
            TransferMode::DirectStreaming
        );
        assert_eq!(
            select_transfer_mode(diff_hdd, 256 * MIB, 3),
            TransferMode::DirectStreaming
        );

        // Bounded RAM read safely returns TooLargeOrOom if file exceeds max_bytes
        let big = tmp.path().join("grew.bin");
        fs::write(&big, vec![0x33u8; 4096]).unwrap();
        assert!(matches!(
            read_file_into_ram_bounded(&big, 1024, 2048, |_| Ok(())),
            RamReadOutcome::TooLargeOrOom
        ));
        assert!(matches!(
            read_file_into_ram_bounded(&big, 4096, 8192, |_| Ok(())),
            RamReadOutcome::Buffered(v) if v.len() == 4096
        ));
    }

    #[test]
    fn buffered_block_and_pipelined_large_copy_roundtrips_preserve_bytes() {
        let tmp = tempfile::TempDir::new().unwrap();
        let src = tmp.path().join("large_src.bin");
        let payload: Vec<u8> = (0..(3 * 1024 * 1024)).map(|i| (i % 251) as u8).collect();
        fs::write(&src, &payload).unwrap();

        // 1. Same-HDD alternating block copy
        let dest = tmp.path().join("large_dst.bin");
        let part = part_file_path(&dest);
        let total_read = AtomicU64::new(0);
        let total_written = AtomicU64::new(0);
        let copied = copy_single_file_buffered_blocks(
            &src,
            &dest,
            Some(&part),
            true,
            1024 * 1024,
            1024 * 1024,
            64 * 1024 * 1024,
            |r| {
                let tr = total_read.fetch_add(r, Ordering::Relaxed) + r;
                assert!(tr >= total_written.load(Ordering::Relaxed));
                Ok(())
            },
            |w, _| {
                let tw = total_written.fetch_add(w, Ordering::Relaxed) + w;
                assert!(total_read.load(Ordering::Relaxed) >= tw);
                Ok(())
            },
        )
        .unwrap();

        assert_eq!(copied, payload.len() as u64);
        assert_eq!(total_read.load(Ordering::Relaxed), payload.len() as u64);
        assert_eq!(total_written.load(Ordering::Relaxed), payload.len() as u64);
        assert!(!part.exists());
        assert_eq!(fs::read(&dest).unwrap(), payload);

        // 2. Different-drive overlapped 2-thread recycled-ring pipelined copy
        let dest2 = tmp.path().join("large_pipelined.bin");
        let part2 = part_file_path(&dest2);
        let pipe_read = AtomicU64::new(0);
        let pipe_written = AtomicU64::new(0);
        let copied2 = copy_single_file_pipelined(
            &src,
            &dest2,
            Some(&part2),
            true,
            1024 * 1024,
            64 * 1024 * 1024,
            |r| {
                pipe_read.fetch_add(r, Ordering::Relaxed);
                Ok(())
            },
            |w, _| {
                let tw = pipe_written.fetch_add(w, Ordering::Relaxed) + w;
                assert!(pipe_read.load(Ordering::Relaxed) >= tw);
                Ok(())
            },
        )
        .unwrap();

        assert_eq!(copied2, payload.len() as u64);
        assert_eq!(pipe_read.load(Ordering::Relaxed), payload.len() as u64);
        assert_eq!(pipe_written.load(Ordering::Relaxed), payload.len() as u64);
        assert!(!part2.exists());
        assert_eq!(fs::read(&dest2).unwrap(), payload);
    }

    #[test]
    fn task_queue_executes_storage_ops_backend_copy_streaming_zip_move_and_delete() {
        use crate::storage_ops::MemoryStorageOpsBackend;

        fn wait_task(mgr: &TaskQueueManager, id: u64) -> TaskProgressSnapshot {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let snap = mgr.snapshot();
                if let Some(t) = snap.tasks.into_iter().find(|t| t.id == id) {
                    if t.status.is_terminal() {
                        return t;
                    }
                }
                assert!(Instant::now() < deadline, "timed out waiting for task {id}");
                thread::sleep(Duration::from_millis(10));
            }
        }

        let tmp = tempfile::TempDir::new().unwrap();
        let mgr = TaskQueueManager::with_checkpoint_dir(tmp.path().join("cp"));

        let src_backend = Arc::new(MemoryStorageOpsBackend::new("SSH prod-01"));
        let dst_backend = Arc::new(MemoryStorageOpsBackend::new("S3 backups"));
        src_backend.insert_file("/remote/logs/app.log", b"line1\nline2\n".repeat(100));
        src_backend.insert_file("/remote/logs/err.log", b"error-trace".to_vec());

        // 1. Cross-protocol Streaming ZIP64 backup (SSH -> S3, zero local temp files!)
        let zip_req = BackupRequest {
            destination_dir: PathBuf::from("/s3/archives"),
            target_name: "prod_logs".to_string(),
            mode: BackupMode::Zip(ZipCompressionLevel::Medium),
            sources: vec![BackupSourceItem {
                path: PathBuf::from("/remote/logs"),
                name: "logs".to_string(),
                allocated_bytes: 1211,
                is_dir: true,
            }],
            delete_originals_after: false,
        };
        let zip_id = mgr.enqueue_backup_with_backends(
            zip_req,
            Some("SSH prod-01".to_string()),
            Arc::clone(&src_backend) as Arc<dyn StorageOpsBackend>,
            Arc::clone(&dst_backend) as Arc<dyn StorageOpsBackend>,
        );
        let zip_task = wait_task(&mgr, zip_id);
        assert_eq!(zip_task.status, TaskStatus::Completed);
        assert_eq!(zip_task.source_scope.as_deref(), Some("SSH prod-01"));
        assert!(zip_task.title.starts_with("[SSH prod-01]"));
        let archive_bytes = dst_backend
            .read_file("/s3/archives/prod_logs.zip")
            .expect("streaming zip committed to S3");
        assert_eq!(&archive_bytes[0..4], &0x0403_4b50u32.to_le_bytes());
        assert!(archive_bytes
            .windows(4)
            .any(|w| w == 0x0807_4b50u32.to_le_bytes()));
        assert!(archive_bytes
            .windows(4)
            .any(|w| w == 0x0605_4b50u32.to_le_bytes()));

        // 2. Cross-protocol streaming Copy (SSH -> S3, exercises open_read -> create_write_stream -> verify_target)
        let copy_req = BackupRequest {
            destination_dir: PathBuf::from("/s3/copied"),
            target_name: "mirror".to_string(),
            mode: BackupMode::Copy,
            sources: vec![BackupSourceItem {
                path: PathBuf::from("/remote/logs"),
                name: "logs".to_string(),
                allocated_bytes: 1211,
                is_dir: true,
            }],
            delete_originals_after: false,
        };
        let copy_id = mgr.enqueue_backup_with_backends(
            copy_req,
            Some("SSH -> S3".to_string()),
            Arc::clone(&src_backend) as Arc<dyn StorageOpsBackend>,
            Arc::clone(&dst_backend) as Arc<dyn StorageOpsBackend>,
        );
        let copy_task = wait_task(&mgr, copy_id);
        assert_eq!(copy_task.status, TaskStatus::Completed);
        assert_eq!(
            dst_backend.read_file("/s3/copied/mirror/logs/err.log").as_deref(),
            Some(b"error-trace".as_slice())
        );

        // 3. Same-endpoint server-side Copy + Move (deletes originals strictly after success)
        src_backend.set_server_side_enabled(true);
        let move_req = BackupRequest {
            destination_dir: PathBuf::from("/remote/moved"),
            target_name: "batch1".to_string(),
            mode: BackupMode::Copy,
            sources: vec![BackupSourceItem {
                path: PathBuf::from("/remote/logs/err.log"),
                name: "err.log".to_string(),
                allocated_bytes: 11,
                is_dir: false,
            }],
            delete_originals_after: true,
        };
        let move_id = mgr.enqueue_backup_with_backend(
            move_req,
            None,
            Arc::clone(&src_backend) as Arc<dyn StorageOpsBackend>,
        );
        let move_task = wait_task(&mgr, move_id);
        assert_eq!(move_task.status, TaskStatus::Completed);
        assert_eq!(src_backend.server_side_ops_count(), 1);
        assert_eq!(
            src_backend.read_file("/remote/moved/batch1/err.log").as_deref(),
            Some(b"error-trace".as_slice())
        );
        assert!(src_backend.read_file("/remote/logs/err.log").is_none());

        // 4. Backend Delete respects protected paths and reports results cleanly.
        src_backend.add_protected_path("/remote/protected");
        let del_id = mgr.enqueue_delete_with_backend(
            vec![
                (PathBuf::from("/remote/protected"), 100),
                (PathBuf::from("/remote/logs/app.log"), 1200),
            ],
            DeleteMode::Permanent,
            Some("SSH prod-01".to_string()),
            Arc::clone(&src_backend) as Arc<dyn StorageOpsBackend>,
        );
        let del_task = wait_task(&mgr, del_id);
        assert_eq!(del_task.status, TaskStatus::CompletedWithSkipped { skipped: 1 });
        let reports = mgr.poll_completed_deletes();
        assert!(!reports.is_empty());
        assert!(src_backend.read_file("/remote/logs/app.log").is_none());

        // 5. Move safety + direct stream abort on ZIP error/cancel:
        //    When a source fails to read and is skipped during Move, originals MUST remain intact.
        //    When cancelled mid-ZIP, into_inner().abort() runs directly without committing.
        let safe_src = Arc::new(MemoryStorageOpsBackend::new("SSH safe"));
        let safe_dst = Arc::new(MemoryStorageOpsBackend::new("S3 safe"));
        safe_src.insert_file("/remote/keep_me.txt", b"precious".to_vec());
        safe_src.insert_file("/remote/broken.txt", b"locked".to_vec());
        safe_src.set_fail_read("/remote/broken.txt");

        let move_with_skip = BackupRequest {
            destination_dir: PathBuf::from("/s3/out"),
            target_name: "move_skip".to_string(),
            mode: BackupMode::Zip(ZipCompressionLevel::None),
            sources: vec![
                BackupSourceItem {
                    path: PathBuf::from("/remote/keep_me.txt"),
                    name: "keep_me.txt".to_string(),
                    allocated_bytes: 8,
                    is_dir: false,
                },
                BackupSourceItem {
                    path: PathBuf::from("/remote/broken.txt"),
                    name: "broken.txt".to_string(),
                    allocated_bytes: 6,
                    is_dir: false,
                },
            ],
            delete_originals_after: true,
        };
        let skip_id = mgr.enqueue_backup_with_backends(
            move_with_skip,
            Some("SSH safe".to_string()),
            Arc::clone(&safe_src) as Arc<dyn StorageOpsBackend>,
            Arc::clone(&safe_dst) as Arc<dyn StorageOpsBackend>,
        );
        // Wait until paused on error for broken.txt, then Skip.
        let dl = Instant::now() + Duration::from_secs(10);
        loop {
            let s = mgr.snapshot();
            if let Some(t) = s.tasks.iter().find(|t| t.id == skip_id) {
                if matches!(t.status, TaskStatus::PausedWithError(_)) {
                    mgr.skip_failed_file(skip_id);
                    break;
                }
            }
            assert!(Instant::now() < dl);
            thread::sleep(Duration::from_millis(10));
        }
        let skip_task = wait_task(&mgr, skip_id);
        assert_eq!(
            skip_task.status,
            TaskStatus::CompletedWithSkipped { skipped: 1 }
        );
        // Originals MUST still exist because 1 file was skipped!
        assert_eq!(
            safe_src.read_file("/remote/keep_me.txt").as_deref(),
            Some(b"precious".as_slice())
        );

        // Now cancel on error during ZIP -> stream.abort() is invoked directly and no archive committed!
        let cancel_zip = BackupRequest {
            destination_dir: PathBuf::from("/s3/aborted"),
            target_name: "aborted_zip".to_string(),
            mode: BackupMode::Zip(ZipCompressionLevel::None),
            sources: vec![BackupSourceItem {
                path: PathBuf::from("/remote/broken.txt"),
                name: "broken.txt".to_string(),
                allocated_bytes: 6,
                is_dir: false,
            }],
            delete_originals_after: true,
        };
        let cancel_id = mgr.enqueue_backup_with_backends(
            cancel_zip,
            Some("SSH safe".to_string()),
            Arc::clone(&safe_src) as Arc<dyn StorageOpsBackend>,
            Arc::clone(&safe_dst) as Arc<dyn StorageOpsBackend>,
        );
        let dl2 = Instant::now() + Duration::from_secs(10);
        loop {
            let s = mgr.snapshot();
            if let Some(t) = s.tasks.iter().find(|t| t.id == cancel_id) {
                if matches!(t.status, TaskStatus::PausedWithError(_)) {
                    mgr.cancel_task(cancel_id);
                    break;
                }
            }
            assert!(Instant::now() < dl2);
            thread::sleep(Duration::from_millis(10));
        }
        let cancel_task = wait_task(&mgr, cancel_id);
        assert_eq!(cancel_task.status, TaskStatus::Cancelled);
        assert!(safe_dst.aborted_streams_count() >= 1);
        assert!(safe_dst.read_file("/s3/aborted/aborted_zip.zip").is_none());
        assert!(safe_src.read_file("/remote/broken.txt").is_some());
    }

    #[test]
    fn resolve_backup_target_path_preserves_posix_and_windows_separators() {
        let posix_copy = BackupRequest {
            destination_dir: PathBuf::from("/backups/daily"),
            target_name: "TroyBackup_2026".to_string(),
            mode: BackupMode::Copy,
            sources: Vec::new(),
            delete_originals_after: false,
        };
        assert_eq!(
            resolve_backup_target_path(&posix_copy).to_string_lossy(),
            "/backups/daily/TroyBackup_2026"
        );
        assert!(!resolve_backup_target_path(&posix_copy)
            .to_string_lossy()
            .contains('\\'));

        let root_zip = BackupRequest {
            destination_dir: PathBuf::from("/"),
            target_name: "archive".to_string(),
            mode: BackupMode::Zip(ZipCompressionLevel::Medium),
            sources: Vec::new(),
            delete_originals_after: false,
        };
        assert_eq!(
            resolve_backup_target_path(&root_zip).to_string_lossy(),
            "/archive.zip"
        );

        let s3_bare = BackupRequest {
            destination_dir: PathBuf::from("backups"),
            target_name: "dump".to_string(),
            mode: BackupMode::Zip(ZipCompressionLevel::Medium),
            sources: Vec::new(),
            delete_originals_after: false,
        };
        assert_eq!(
            resolve_backup_target_path_for_kind(&s3_bare, troy_model::SourceKind::CloudRemote)
                .to_string_lossy(),
            "backups/dump.zip"
        );

        let win_copy = BackupRequest {
            destination_dir: PathBuf::from(r"D:\Backups"),
            target_name: "TroyBackup_2026".to_string(),
            mode: BackupMode::Copy,
            sources: Vec::new(),
            delete_originals_after: false,
        };
        assert_eq!(
            resolve_backup_target_path(&win_copy),
            PathBuf::from(r"D:\Backups").join("TroyBackup_2026")
        );
    }

    #[test]
    fn cross_endpoint_validation_allows_remote_root_to_local_dir_and_rejects_local_self_recursion() {
        // Remote SSH `/` and `/home/bandit0` backed up to local Linux `/home/user/Backups`
        // MUST pass when `same_endpoint = false` (fixes Fedora remote->local false recursion).
        let remote_root = BackupSourceItem {
            path: PathBuf::from("/"),
            name: "/".to_string(),
            allocated_bytes: 1024,
            is_dir: true,
        };
        let remote_home = BackupSourceItem {
            path: PathBuf::from("/home/bandit0"),
            name: "bandit0".to_string(),
            allocated_bytes: 2048,
            is_dir: true,
        };

        for src in [remote_root, remote_home] {
            let req = BackupRequest {
                destination_dir: PathBuf::from("/home/bandit0/Backups"),
                target_name: "TroyBackup_23.12.2026_13-07-06.zip".to_string(),
                mode: BackupMode::Zip(ZipCompressionLevel::Medium),
                sources: vec![src.clone()],
                delete_originals_after: false,
            };
            let cross = validate_backup_request_with_endpoint_info(
                &req,
                Some(true),
                Some(10_000_000),
                false,
                false,
            );
            assert!(
                cross.error.is_none(),
                "cross-endpoint remote->local backup for {} must pass, got {:?}",
                src.path.display(),
                cross.error
            );
        }

        // Same-endpoint Local `/home/user` -> Local `/home/user/Backups` MUST still be rejected!
        let local_home = BackupSourceItem {
            path: PathBuf::from("/home/user"),
            name: "user".to_string(),
            allocated_bytes: 4096,
            is_dir: true,
        };
        let local_rec = validate_backup_request_with_endpoint_info(
            &BackupRequest {
                destination_dir: PathBuf::from("/home/user/Backups"),
                target_name: "user_TroyBackup_23.12.2026_13-07-06.zip".to_string(),
                mode: BackupMode::Zip(ZipCompressionLevel::Medium),
                sources: vec![local_home],
                delete_originals_after: false,
            },
            Some(true),
            Some(10_000_000),
            false,
            true,
        );
        assert!(
            local_rec
                .error
                .as_deref()
                .is_some_and(|e| e.contains("infinite recursion")),
            "same-endpoint local recursion must still be rejected, got {:?}",
            local_rec.error
        );
    }

    #[test]
    fn default_backup_name_for_sources_matches_spec_for_single_multi_length_special_and_cyrillic() {
        // 23.12.2026 13:07:06 UTC
        let ts_secs: i64 = 1_798_031_226;
        let expected_ts = troy_model::format_unix_timestamp(Some(ts_secs))
            .replace(' ', "_")
            .replace(':', "-");
        assert_eq!(expected_ts, "23.12.2026_13-07-06");

        let mk = |name: &str, path: &str, is_dir: bool| BackupSourceItem {
            path: PathBuf::from(path),
            name: name.to_string(),
            allocated_bytes: 100,
            is_dir,
        };

        // 1 file (ZIP & Copy)
        let one_file = [mk("report.pdf", "/docs/report.pdf", false)];
        assert_eq!(
            format_backup_name_for_sources(
                BackupMode::Zip(ZipCompressionLevel::Medium),
                &one_file,
                ts_secs
            ),
            "report.pdf_TroyBackup_23.12.2026_13-07-06.zip"
        );
        assert_eq!(
            format_backup_name_for_sources(BackupMode::Copy, &one_file, ts_secs),
            "report.pdf_TroyBackup_23.12.2026_13-07-06"
        );

        // 1 folder
        let one_dir = [mk("Photos", r"D:\Photos", true)];
        assert_eq!(
            format_backup_name_for_sources(
                BackupMode::Zip(ZipCompressionLevel::Weak),
                &one_dir,
                ts_secs
            ),
            "Photos_TroyBackup_23.12.2026_13-07-06.zip"
        );

        // 2 items (< 100 chars -> comma + space separated)
        let two_items = [
            mk("Docs", "/srv/Docs", true),
            mk("app.conf", "/srv/app.conf", false),
        ];
        assert_eq!(
            format_backup_name_for_sources(
                BackupMode::Zip(ZipCompressionLevel::Medium),
                &two_items,
                ts_secs
            ),
            "Docs, app.conf_TroyBackup_23.12.2026_13-07-06.zip"
        );

        // Exact 99-char boundary (< 100 -> named) vs 100-char boundary (>= 100 -> fallback)
        // Suffix "_TroyBackup_23.12.2026_13-07-06.zip" has 35 chars -> 64-char prefix = 99 chars, 65-char prefix = 100 chars.
        let p64 = "a".repeat(64);
        let name_99 = format_backup_name_for_sources(
            BackupMode::Zip(ZipCompressionLevel::Medium),
            &[mk(&p64, "/a", true)],
            ts_secs,
        );
        assert_eq!(name_99.chars().count(), 99);
        assert!(name_99.starts_with(&p64));

        let p65 = "a".repeat(65);
        let name_100 = format_backup_name_for_sources(
            BackupMode::Zip(ZipCompressionLevel::Medium),
            &[mk(&p65, "/a", true)],
            ts_secs,
        );
        assert_eq!(name_100, "TroyBackup_23.12.2026_13-07-06.zip");

        // Many items exceeding 100 chars -> fallback
        let many: Vec<BackupSourceItem> = (0..12)
            .map(|i| mk(&format!("project_folder_{i:02}"), "/p", true))
            .collect();
        assert_eq!(
            format_backup_name_for_sources(
                BackupMode::Zip(ZipCompressionLevel::Medium),
                &many,
                ts_secs
            ),
            "TroyBackup_23.12.2026_13-07-06.zip"
        );

        // Special/unsafe filesystem characters sanitized cleanly; empty/root falls back
        let special = [mk("bad:dir*name?/ok", "/bad", true)];
        let sanitized = format_backup_name_for_sources(
            BackupMode::Zip(ZipCompressionLevel::Medium),
            &special,
            ts_secs,
        );
        assert_eq!(sanitized, "bad_dir_name_ok_TroyBackup_23.12.2026_13-07-06.zip");
        assert!(!has_invalid_filename_chars(&sanitized));

        let root_only = [mk("/", "/", true)];
        assert_eq!(
            format_backup_name_for_sources(
                BackupMode::Zip(ZipCompressionLevel::Medium),
                &root_only,
                ts_secs
            ),
            "TroyBackup_23.12.2026_13-07-06.zip"
        );

        // Cyrillic preserved & measured in Unicode chars (not UTF-8 bytes)
        let cyrillic = [
            mk("Отчёт.xlsx", "/Отчёт.xlsx", false),
            mk("Документы", "/Документы", true),
        ];
        let cyr_name = format_backup_name_for_sources(
            BackupMode::Zip(ZipCompressionLevel::Medium),
            &cyrillic,
            ts_secs,
        );
        assert_eq!(
            cyr_name,
            "Отчёт.xlsx, Документы_TroyBackup_23.12.2026_13-07-06.zip"
        );
        assert!(cyr_name.chars().count() < MAX_NAMED_BACKUP_LEN_CHARS);
        // 60 Cyrillic chars (~120 UTF-8 bytes) + 35 ASCII chars = 95 chars < 100 -> still named!
        let cyr_60 = "Б".repeat(60);
        let cyr_boundary = format_backup_name_for_sources(
            BackupMode::Zip(ZipCompressionLevel::Medium),
            &[mk(&cyr_60, "/b", true)],
            ts_secs,
        );
        assert_eq!(cyr_boundary.chars().count(), 95);
        assert!(cyr_boundary.starts_with(&cyr_60));
    }

    #[test]
    fn cancel_all_active_clears_uncancelled_flag_and_pause_does_not_clobber_cancel() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mgr = TaskQueueManager::with_checkpoint_dir(tmp.path().join("cp"));

        struct SlowBackend;
        impl StorageOpsBackend for SlowBackend {
            fn backend_label(&self) -> &str {
                "SlowMock"
            }
            fn probe_free_space(&self, _path: &Path) -> io::Result<Option<u64>> {
                Ok(None)
            }
            fn open_read(&self, _path: &Path) -> io::Result<Box<dyn Read + Send>> {
                Err(io::Error::new(io::ErrorKind::NotFound, "unused"))
            }
            fn create_write_stream(
                &self,
                _path: &Path,
                _expected_size: Option<u64>,
            ) -> io::Result<Box<dyn crate::StorageWriteStream>> {
                Err(io::Error::new(io::ErrorKind::Unsupported, "unused"))
            }
            fn mkdir_all(&self, _path: &Path) -> io::Result<()> {
                Ok(())
            }
            fn verify_target(
                &self,
                _path: &Path,
                _expected_size: Option<u64>,
            ) -> io::Result<crate::TargetVerification> {
                Ok(crate::TargetVerification {
                    exists: false,
                    size_bytes: 0,
                    checksum_or_etag: None,
                })
            }
            fn try_server_side_copy_or_move(
                &self,
                _src: &Path,
                _dst: &Path,
                _is_move: bool,
            ) -> io::Result<ServerSideTransferOutcome> {
                Ok(ServerSideTransferOutcome::Unsupported)
            }
            fn delete_batch(
                &self,
                _paths: &[(PathBuf, u64)],
                _mode: DeleteMode,
            ) -> DeleteBatchReport {
                DeleteBatchReport::default()
            }
            fn reveal_in_host(&self, _path: &Path) -> Result<(), String> {
                Ok(())
            }
            fn is_protected_path(&self, _path: &Path) -> Result<(), String> {
                Ok(())
            }
            fn walk_source(&self, _source: &BackupSourceItem) -> io::Result<Vec<crate::StorageWalkEntry>> {
                thread::sleep(Duration::from_secs(2));
                Ok(Vec::new())
            }
        }

        let src = Arc::new(SlowBackend);
        let dst = Arc::new(crate::MemoryStorageOpsBackend::new("MemDst"));
        let _id = mgr.enqueue_backup_with_backends(
            BackupRequest {
                destination_dir: PathBuf::from("/dst"),
                target_name: "slow".to_string(),
                mode: BackupMode::Copy,
                sources: vec![BackupSourceItem {
                    path: PathBuf::from("/slow"),
                    name: "slow".to_string(),
                    allocated_bytes: 100,
                    is_dir: true,
                }],
                delete_originals_after: false,
            },
            Some("SSH slow".to_string()),
            src,
            dst,
        );
        assert!(mgr.has_uncancelled_active_tasks());

        mgr.cancel_all_active();
        assert!(
            !mgr.has_uncancelled_active_tasks(),
            "cancel_all_active must immediately release close guards"
        );
        // pause_all_active must NOT overwrite Cancel back to Pause.
        assert!(mgr.pause_all_active().is_empty());
        assert!(!mgr.has_uncancelled_active_tasks());

        // Dropping mgr must return promptly (<= 400ms, never stall for 5s).
        let t0 = Instant::now();
        drop(mgr);
        assert!(
            t0.elapsed() < Duration::from_secs(1),
            "TaskQueueManager::drop took too long: {:?}",
            t0.elapsed()
        );
    }
}
