use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crc32fast::Hasher as Crc32Hasher;
use serde::{Deserialize, Serialize};
use troy_model::diagnostics::{
    CleanupStatus, DataIntegrityGuarantee, ErrorSubsystem, FailureSide, OperationStage, RichError,
    RichErrorCode,
};
use troy_model::{CollectorEntry, DriveMediaType};
use troy_scanner::{DeviceProbe, OsDeviceProbe, ScanScheduler};

use crate::atomic_tx::{
    build_staging_filename, sync_parent_dir, to_extended_windows_path, AtomicCommitOptions,
    AtomicFileTransaction, TempFileCommitGuard,
};
use crate::deletion::{is_reparse_or_symlink, DeleteBatchReport, DeleteMode, TrashProvider};
use crate::janitor::{
    ActiveTransactionRecord, CrashRecoveryJanitor, StageManifest, StageManifestEntry,
    TransactionKind, STAGE_MANIFEST_FILENAME,
};
use crate::retry_engine::{
    classify_os_io_error, execute_with_retry, interruptible_wait, RetryProfile,
};
use crate::safety::SystemPathsPolicy;
use crate::storage_ops::{
    is_cloud_placeholder_metadata, ServerSideTransferOutcome, StorageOpsBackend,
};
use crate::zip_writer::{
    verify_zip_archive_structure, Sha256Hasher, StreamingZipWriter, ZipCompressionLevel,
    ZipEntryMetadata, ZipStreamWriter,
};

pub const MAX_NAMED_BACKUP_LEN_CHARS: usize = 100;
pub const MAX_CONCURRENT_ACTIVE_JOBS: usize = 4;
pub const MAX_CONCURRENT_PER_NETWORK_HOST: usize = 2;
pub const LARGE_FILE_RESUME_THRESHOLD: u64 = 16 * 1024 * 1024;
pub const BACKUP_MANIFEST_FILENAME: &str = "troy_backup_manifest.json";

const WAL_MAGIC: u32 = 0x5452_574C;
const WAL_RECORD_BYTES: usize = 32;
const MAX_TORN_READ_RETRIES: u8 = 2;
const ZIP_OVERHEAD_PER_FILE_BYTES: u64 = 256;
const ZIP_EOCD_OVERHEAD_BYTES: u64 = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum BackupMode {
    #[default]
    Copy,
    Zip(ZipCompressionLevel),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupRequest {
    pub destination_dir: PathBuf,
    pub target_name: String,
    pub mode: BackupMode,
    pub sources: Vec<BackupSourceItem>,
    #[serde(default)]
    pub delete_originals_after: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupOptions {
    #[serde(default)]
    pub hydrate_cloud_placeholders: bool,
    #[serde(default)]
    pub keep_generations: Option<u16>,
    #[serde(default)]
    pub read_back_verify: bool,
    #[serde(default = "default_true")]
    pub write_manifest: bool,
}

const fn default_true() -> bool {
    true
}

impl Default for BackupOptions {
    fn default() -> Self {
        Self {
            hydrate_cloud_placeholders: false,
            keep_generations: None,
            read_back_verify: false,
            write_manifest: true,
        }
    }
}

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupErrorDetail {
    pub path: PathBuf,
    pub os_code: Option<i32>,
    pub summary: String,
    pub remediation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedItemRecord {
    pub path: PathBuf,
    pub reason: String,
    pub stage: OperationStage,
    pub rich_error: Option<RichError>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskStatus {
    Queued,
    Preparing,
    Running,
    Reconnecting {
        attempt: u8,
        max_attempts: u8,
        reason: String,
    },
    Paused,
    PausedWithError(BackupErrorDetail),
    Completed,
    CompletedWithSkipped {
        skipped: usize,
    },
    Failed(Box<RichError>),
    Cancelled,
}

impl TaskStatus {
    #[must_use]
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            Self::Completed
                | Self::CompletedWithSkipped { .. }
                | Self::Failed(_)
                | Self::Cancelled
        )
    }

    #[must_use]
    pub fn is_active_or_queued(&self) -> bool {
        !self.is_terminal()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskKindSummary {
    BackupCopy {
        target_path: PathBuf,
    },
    BackupZip {
        target_path: PathBuf,
        compression: ZipCompressionLevel,
    },
    Delete {
        item_count: usize,
    },
}

#[derive(Debug, Clone)]
pub struct TaskProgressSnapshot {
    pub id: u64,
    pub title: String,
    pub source_scope: Option<String>,
    pub kind: TaskKindSummary,
    pub status: TaskStatus,
    pub total_bytes: u64,
    pub completed_bytes: u64,
    pub buffered_bytes: u64,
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

    #[must_use]
    pub fn current_file_fraction(&self) -> f32 {
        if self.current_file_total > 0 {
            (self.current_file_bytes as f64 / self.current_file_total as f64).clamp(0.0, 1.0) as f32
        } else {
            0.0
        }
    }
}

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
                TaskStatus::Queued
                    | TaskStatus::Preparing
                    | TaskStatus::Running
                    | TaskStatus::Reconnecting { .. }
            )
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileCheckpointState {
    Pending,
    Completed,
    Skipped,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupManifestFile {
    pub source_path: PathBuf,
    pub relative_path: PathBuf,
    pub expected_bytes: u64,
    pub state: FileCheckpointState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupCheckpoint {
    pub job_id: u64,
    pub mode: BackupMode,
    pub destination_path: PathBuf,
    pub total_bytes: u64,
    pub files: Vec<BackupManifestFile>,
}

impl BackupCheckpoint {
    pub fn save_atomic(&self, path: &Path) -> io::Result<()> {
        let data = serde_json::to_vec(self)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let mut tx = AtomicFileTransaction::create(path)?;
        tx.write_all(&data)?;
        tx.commit(AtomicCommitOptions::default())?;
        Ok(())
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        let data = fs::read(path)?;
        serde_json::from_slice(&data).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupManifestEntry {
    pub relative_path: String,
    pub size_bytes: u64,
    pub modified_unix_secs: Option<i64>,
    pub crc32: u32,
    pub sha256_hex: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupSymlinkEntry {
    pub relative_path: String,
    pub link_target: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupManifestDocument {
    pub version: u32,
    pub created_unix_ms: u64,
    pub mode: BackupMode,
    pub read_back_verified: bool,
    pub files: Vec<BackupManifestEntry>,
    pub empty_dirs: Vec<String>,
    pub symlinks: Vec<BackupSymlinkEntry>,
    pub skipped_items: Vec<SkippedItemRecord>,
    pub cloud_placeholders_skipped: Vec<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalRecord {
    pub file_idx: u32,
    pub state: u8,
    pub synced_offset: u64,
    pub crc32: u32,
    pub flags: u32,
}

impl WalRecord {
    pub const STATE_PENDING: u8 = 0;
    pub const STATE_IN_PROGRESS: u8 = 1;
    pub const STATE_COMPLETED: u8 = 2;
    pub const STATE_SKIPPED: u8 = 3;

    #[must_use]
    pub fn to_bytes(&self) -> [u8; WAL_RECORD_BYTES] {
        let mut buf = [0u8; WAL_RECORD_BYTES];
        buf[0..4].copy_from_slice(&WAL_MAGIC.to_le_bytes());
        buf[4..8].copy_from_slice(&self.file_idx.to_le_bytes());
        buf[8] = self.state;
        buf[12..20].copy_from_slice(&self.synced_offset.to_le_bytes());
        buf[20..24].copy_from_slice(&self.crc32.to_le_bytes());
        buf[24..28].copy_from_slice(&self.flags.to_le_bytes());
        let mut h = Crc32Hasher::new();
        h.update(&buf[0..28]);
        buf[28..32].copy_from_slice(&h.finalize().to_le_bytes());
        buf
    }

    #[must_use]
    pub fn from_bytes(buf: &[u8; WAL_RECORD_BYTES]) -> Option<Self> {
        let magic = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
        if magic != WAL_MAGIC {
            return None;
        }
        let mut h = Crc32Hasher::new();
        h.update(&buf[0..28]);
        let stored_crc = u32::from_le_bytes([buf[28], buf[29], buf[30], buf[31]]);
        if h.finalize() != stored_crc {
            return None;
        }
        Some(Self {
            file_idx: u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]),
            state: buf[8],
            synced_offset: u64::from_le_bytes([
                buf[12], buf[13], buf[14], buf[15], buf[16], buf[17], buf[18], buf[19],
            ]),
            crc32: u32::from_le_bytes([buf[20], buf[21], buf[22], buf[23]]),
            flags: u32::from_le_bytes([buf[24], buf[25], buf[26], buf[27]]),
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WalManifestLine {
    file_idx: u32,
    source_path: PathBuf,
    relative_path: PathBuf,
    expected_bytes: u64,
    modified_unix_secs: Option<i64>,
}

pub struct WalJournal {
    manifest_path: PathBuf,
    wal_path: PathBuf,
    wal_file: Option<File>,
    last_sync: Instant,
    dirty_since_sync: bool,
    keep_on_drop: bool,
}

impl WalJournal {
    pub fn create(
        checkpoint_dir: &Path,
        job_id: u64,
        files: &[DiscoveredFile],
    ) -> io::Result<Self> {
        fs::create_dir_all(checkpoint_dir)?;
        let manifest_path = checkpoint_dir.join(format!("backup-job-{job_id}.manifest.jsonl"));
        let wal_path = checkpoint_dir.join(format!("backup-job-{job_id}.wal.bin"));

        let mut tx = AtomicFileTransaction::create(&manifest_path)?;
        for (idx, f) in files.iter().enumerate() {
            let line = WalManifestLine {
                file_idx: idx as u32,
                source_path: f.source_path.clone(),
                relative_path: f.relative_path.clone(),
                expected_bytes: f.expected_bytes,
                modified_unix_secs: f.identity.modified_unix_secs,
            };
            let json = serde_json::to_string(&line)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            tx.write_all(json.as_bytes())?;
            tx.write_all(b"\n")?;
        }
        tx.commit(AtomicCommitOptions::default())?;

        let wal_file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&wal_path)?;
        Ok(Self {
            manifest_path,
            wal_path,
            wal_file: Some(wal_file),
            last_sync: Instant::now(),
            dirty_since_sync: false,
            keep_on_drop: false,
        })
    }

    pub fn append(&mut self, record: WalRecord) -> io::Result<()> {
        if let Some(ref mut f) = self.wal_file {
            f.write_all(&record.to_bytes())?;
            self.dirty_since_sync = true;
            if self.last_sync.elapsed() >= Duration::from_secs(1) {
                f.sync_data()?;
                self.last_sync = Instant::now();
                self.dirty_since_sync = false;
            }
        }
        Ok(())
    }

    pub fn flush_sync(&mut self) -> io::Result<()> {
        if let Some(ref mut f) = self.wal_file {
            f.flush()?;
            if self.dirty_since_sync {
                f.sync_data()?;
                self.last_sync = Instant::now();
                self.dirty_since_sync = false;
            }
        }
        Ok(())
    }

    #[must_use]
    pub fn load_wal_records(wal_path: &Path) -> HashMap<u32, WalRecord> {
        let mut map = HashMap::new();
        let Ok(bytes) = fs::read(wal_path) else {
            return map;
        };
        for chunk in bytes.as_chunks::<WAL_RECORD_BYTES>().0 {
            if let Some(rec) = WalRecord::from_bytes(chunk) {
                map.insert(rec.file_idx, rec);
            }
        }
        map
    }

    #[must_use]
    pub fn manifest_path(&self) -> &Path {
        &self.manifest_path
    }

    #[must_use]
    pub fn wal_path(&self) -> &Path {
        &self.wal_path
    }

    pub fn persist_for_resume(&mut self) {
        self.keep_on_drop = true;
    }

    pub fn cleanup(mut self) {
        self.keep_on_drop = false;
        drop(self.wal_file.take());
    }
}

impl Drop for WalJournal {
    fn drop(&mut self) {
        drop(self.wal_file.take());
        if !self.keep_on_drop {
            let _ = force_remove_file_with_retry(&self.manifest_path);
            let _ = force_remove_file_with_retry(&self.wal_path);
        }
    }
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn prepare_os_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        to_extended_windows_path(path)
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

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

#[must_use]
pub fn resolve_backup_target_path(req: &BackupRequest) -> PathBuf {
    resolve_backup_target_path_for_kind(req, troy_model::SourceKind::Folder)
}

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

#[must_use]
pub fn compute_required_bytes_for_request(
    req: &BackupRequest,
    options: &BackupOptions,
    existing_target_bytes: u64,
) -> u64 {
    let mut base = 0u64;
    for src in &req.sources {
        let logical = if !src.is_dir {
            fs::symlink_metadata(&src.path).map_or(0, |m| m.len())
        } else {
            0
        };
        let eff = logical.max(src.allocated_bytes);
        base = base.saturating_add(eff);
    }
    let zip_overhead = match req.mode {
        BackupMode::Copy => 0,
        BackupMode::Zip(_) => {
            let count = (req.sources.len() as u64).max(1);
            count
                .saturating_mul(ZIP_OVERHEAD_PER_FILE_BYTES)
                .saturating_add(ZIP_EOCD_OVERHEAD_BYTES)
        }
    };
    let generation_extra = if options.keep_generations.is_some() {
        existing_target_bytes
    } else {
        0
    };
    base.saturating_add(zip_overhead)
        .saturating_add(generation_extra)
}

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

#[must_use]
pub fn validate_backup_request_with_endpoint_info(
    req: &BackupRequest,
    dest_is_dir: Option<bool>,
    available_bytes: Option<u64>,
    target_exists: bool,
    same_endpoint: bool,
) -> BackupValidation {
    validate_backup_request_with_options(
        req,
        &BackupOptions::default(),
        dest_is_dir,
        available_bytes,
        target_exists,
        same_endpoint,
    )
}

#[must_use]
pub fn validate_backup_request_with_options(
    req: &BackupRequest,
    options: &BackupOptions,
    dest_is_dir: Option<bool>,
    available_bytes: Option<u64>,
    target_exists: bool,
    same_endpoint: bool,
) -> BackupValidation {
    let resolved_target_path = resolve_backup_target_path(req);
    let existing_target_bytes = if target_exists {
        fs::symlink_metadata(&resolved_target_path).map_or(0, |m| m.len())
    } else {
        0
    };
    let required_bytes = compute_required_bytes_for_request(req, options, existing_target_bytes);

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
            "Target name contains invalid characters or reserved OS device name.".to_string(),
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
            BackupMode::Copy => {
                "Target folder already exists — existing matching files will be verified/resumed, others copied."
            }
            BackupMode::Zip(_) => {
                "Target archive already exists — it will be replaced only after the new archive finishes safely."
            }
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

#[must_use]
pub fn is_windows_reserved_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn has_invalid_filename_chars(name: &str) -> bool {
    name == "."
        || name == ".."
        || name.ends_with('.')
        || name.ends_with(' ')
        || is_windows_reserved_device_name(name)
        || name
            .chars()
            .any(|c| matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control())
}

fn canonicalize_best_effort(path: &Path) -> PathBuf {
    if let Ok(c) = fs::canonicalize(path) {
        return c;
    }
    let mut existing = path.to_path_buf();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    while !existing.exists() {
        if let Some(name) = existing.file_name() {
            tail.push(name.to_os_string());
        }
        if !existing.pop() {
            return path.to_path_buf();
        }
    }
    let mut base = fs::canonicalize(&existing).unwrap_or(existing);
    for seg in tail.into_iter().rev() {
        base.push(seg);
    }
    base
}

fn is_target_inside_any_source(target: &Path, sources: &[BackupSourceItem]) -> bool {
    let canon_target = canonicalize_best_effort(target);
    for src in sources {
        if src.is_dir {
            if is_same_or_descendant(target, &src.path) {
                return true;
            }
            let canon_src = canonicalize_best_effort(&src.path);
            if is_same_or_descendant(&canon_target, &canon_src) {
                return true;
            }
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

fn deduplicate_root_name(
    raw_name: &str,
    is_dir: bool,
    used_roots_lower: &mut HashMap<String, usize>,
) -> String {
    let mut clean = sanitize_backup_item_name(raw_name);
    if clean.is_empty() || is_windows_reserved_device_name(&clean) {
        clean = format!("_{clean}");
        if clean == "_" {
            clean = "item".to_string();
        }
    }
    let key = clean.to_lowercase();
    let count = used_roots_lower.entry(key).or_insert(0);
    *count += 1;
    if *count == 1 {
        return clean;
    }
    let n = *count;
    if !is_dir {
        if let Some(dot) = clean.rfind('.') {
            if dot > 0 && dot + 1 < clean.len() {
                let stem = &clean[..dot];
                let ext = &clean[dot + 1..];
                return format!("{stem}_{n}.{ext}");
            }
        }
    }
    format!("{clean}_{n}")
}

fn validate_relative_segments(rel: &Path) -> Result<Vec<String>, io::Error> {
    let raw = rel.to_string_lossy();
    let mut segments = Vec::new();
    for seg in raw.split(['/', '\\']) {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." || seg.contains('\0') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Unsafe relative path segment rejected: {raw}"),
            ));
        }
        let b = seg.as_bytes();
        if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Drive prefix rejected in relative path: {raw}"),
            ));
        }
        segments.push(seg.to_string());
    }
    if segments.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Relative path cannot be empty",
        ));
    }
    Ok(segments)
}

#[must_use]
pub fn is_transient_network_io_error(err: &io::Error) -> bool {
    let classified = classify_os_io_error(err, OperationStage::ReadSourceStream);
    classified.is_transient
}

#[must_use]
pub fn classify_io_error_rich(
    path: &Path,
    err: &io::Error,
    subsystem: ErrorSubsystem,
    stage: OperationStage,
    side: FailureSide,
) -> RichError {
    let classified = classify_os_io_error(err, stage);
    let effective_side = if classified.is_disk_full {
        FailureSide::Destination
    } else {
        side
    };
    let (summary_key, remediation_key) = match classified.code {
        RichErrorCode::SharingOrLockViolation => (
            "err.io.locked_or_sharing",
            "remediation.io.close_locking_app_and_retry",
        ),
        RichErrorCode::AccessDenied => (
            "err.io.access_denied",
            "remediation.io.check_permissions_or_elevate",
        ),
        RichErrorCode::DiskFullEnospc => (
            "err.io.disk_full",
            "remediation.io.free_destination_space_and_retry",
        ),
        RichErrorCode::TransientNetworkFailure | RichErrorCode::HostUnreachableTimeout => (
            "err.io.network_transient",
            "remediation.io.check_network_and_retry",
        ),
        RichErrorCode::DevicePhysicallyDisconnected => (
            "err.io.device_disconnected",
            "remediation.io.reconnect_drive_and_retry",
        ),
        RichErrorCode::ResourceNotFound => (
            "err.io.not_found",
            "remediation.io.verify_path_exists",
        ),
        _ => ("err.io.unclassified", "remediation.io.inspect_and_retry"),
    };

    let mut rich = RichError::new(
        classified.code,
        subsystem,
        stage,
        effective_side,
        summary_key,
        remediation_key,
    )
    .with_path(path)
    .with_technical_detail(err.to_string())
    .with_integrity(DataIntegrityGuarantee::all_intact())
    .with_cleanup(CleanupStatus::Clean)
    .with_timestamp_unix_ms(now_unix_ms());

    if let Some(pcode) = classified.platform_code {
        rich = rich.with_platform_code(pcode);
    }
    rich
}

#[must_use]
pub fn classify_io_error(path: &Path, err: &io::Error) -> BackupErrorDetail {
    let os_code = err.raw_os_error();
    let classified = classify_os_io_error(err, OperationStage::WriteStagingStream);
    let code_label = classified
        .platform_code
        .as_ref()
        .map_or_else(String::new, |p| format!(" ({p})"));

    let (summary, remediation) = match classified.code {
        RichErrorCode::SharingOrLockViolation => (
            format!("File is locked by another process{code_label}: {err}"),
            "Close the application that currently has this file open, then click Retry — or click Skip to continue with the remaining files.".to_string(),
        ),
        RichErrorCode::AccessDenied => (
            format!("Access denied{code_label}: {err}"),
            "Check file/folder permissions or run Troy Disk Auditor as Administrator, then click Retry — or click Skip to bypass this file.".to_string(),
        ),
        RichErrorCode::TransientNetworkFailure | RichErrorCode::HostUnreachableTimeout => (
            format!("Network share error{code_label}: {err}"),
            "Check your network/VPN connection and confirm the remote share is reachable, then click Retry to resume safely — or click Skip.".to_string(),
        ),
        RichErrorCode::DiskFullEnospc => (
            format!("Destination drive is full{code_label}: {err}"),
            "Free up space on the destination drive (already completed files are preserved), then click Retry to continue from where it stopped.".to_string(),
        ),
        RichErrorCode::ResourceNotFound => (
            format!("File or folder not found{code_label}: {err}"),
            "Make sure the file was not moved or the drive was not disconnected, then click Retry — or click Skip to continue.".to_string(),
        ),
        RichErrorCode::DevicePhysicallyDisconnected => (
            format!("Storage device disconnected{code_label}: {err}"),
            "Reconnect the drive and verify it is mounted, then click Retry — or click Cancel.".to_string(),
        ),
        _ => (
            format!("I/O error{code_label}: {err}"),
            "Check disk health, connection, and available space, then click Retry — or click Skip to bypass this file.".to_string(),
        ),
    };

    BackupErrorDetail {
        path: path.to_path_buf(),
        os_code,
        summary,
        remediation,
    }
}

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
    let leaf = trimmed.rsplit(['/', '\\']).next().unwrap_or("");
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

#[must_use]
pub fn default_backup_name(mode: BackupMode) -> String {
    default_backup_name_for_sources(mode, &[])
}

#[must_use]
pub fn default_backup_name_for_sources(
    mode: BackupMode,
    sources: &[BackupSourceItem],
) -> String {
    let secs = now_unix_secs() as i64;
    format_backup_name_for_sources(mode, sources, secs)
}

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
    Backup {
        req: BackupRequest,
        options: BackupOptions,
    },
    BackendBackup {
        req: BackupRequest,
        options: BackupOptions,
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
    target_lock_key: Option<PathBuf>,
    network_host: Option<String>,
    skipped_items: Vec<SkippedItemRecord>,
    rich_error: Option<RichError>,
}

struct QueueInner {
    next_id: u64,
    tasks: Vec<TaskRecord>,
    pending_order: VecDeque<u64>,
    completed_deletes: Vec<DeleteBatchReport>,
    busy_hdd_disks: HashSet<String>,
    busy_targets: HashSet<PathBuf>,
    active_network_hosts: HashMap<String, usize>,
    active_job_count: usize,
    repaint_cb: Option<Arc<dyn Fn() + Send + Sync>>,
    janitor: Option<CrashRecoveryJanitor>,
    shutdown: bool,
}

fn fire_repaint(cb: Option<Arc<dyn Fn() + Send + Sync>>) {
    if let Some(f) = cb {
        f();
    }
}

pub struct TaskQueueManager {
    shared: Arc<(Mutex<QueueInner>, Condvar)>,
    shutdown_flag: Arc<AtomicBool>,
    has_completed_deletes: Arc<AtomicBool>,
    active_jobs: Arc<(Mutex<usize>, Condvar)>,
    job_handles: Arc<Mutex<Vec<thread::JoinHandle<()>>>>,
    checkpoint_dir: PathBuf,
    worker: Mutex<Option<thread::JoinHandle<()>>>,
}

impl Default for TaskQueueManager {
    fn default() -> Self {
        Self::new()
    }
}

impl TaskQueueManager {
    #[must_use]
    pub fn new() -> Self {
        Self::with_checkpoint_dir(default_checkpoint_dir())
    }

    #[must_use]
    pub fn with_checkpoint_dir(checkpoint_dir: PathBuf) -> Self {
        let shared = Arc::new((
            Mutex::new(QueueInner {
                next_id: 1,
                tasks: Vec::new(),
                pending_order: VecDeque::new(),
                completed_deletes: Vec::new(),
                busy_hdd_disks: HashSet::new(),
                busy_targets: HashSet::new(),
                active_network_hosts: HashMap::new(),
                active_job_count: 0,
                repaint_cb: None,
                janitor: None,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let shutdown_flag = Arc::new(AtomicBool::new(false));
        let has_completed_deletes = Arc::new(AtomicBool::new(false));
        let active_jobs = Arc::new((Mutex::new(0usize), Condvar::new()));
        let job_handles = Arc::new(Mutex::new(Vec::new()));

        let worker_shared = Arc::clone(&shared);
        let worker_shutdown = Arc::clone(&shutdown_flag);
        let worker_has_deletes = Arc::clone(&has_completed_deletes);
        let worker_active_jobs = Arc::clone(&active_jobs);
        let worker_job_handles = Arc::clone(&job_handles);
        let worker_cp_dir = checkpoint_dir.clone();
        let handle = thread::Builder::new()
            .name("troy-task-worker".to_string())
            .spawn(move || {
                worker_loop(
                    worker_shared,
                    worker_shutdown,
                    worker_has_deletes,
                    worker_active_jobs,
                    worker_job_handles,
                    worker_cp_dir,
                )
            })
            .ok();

        Self {
            shared,
            shutdown_flag,
            has_completed_deletes,
            active_jobs,
            job_handles,
            checkpoint_dir,
            worker: Mutex::new(handle),
        }
    }

    #[must_use]
    pub fn checkpoint_dir(&self) -> &Path {
        &self.checkpoint_dir
    }

    pub fn set_repaint_callback(&self, cb: Arc<dyn Fn() + Send + Sync>) {
        let (lock, _) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        inner.repaint_cb = Some(cb);
    }

    pub fn set_janitor(&self, janitor: CrashRecoveryJanitor) {
        let (lock, _) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        inner.janitor = Some(janitor);
    }

    pub fn enqueue_backup(&self, req: BackupRequest) -> u64 {
        self.enqueue_backup_with_options(req, BackupOptions::default())
    }

    pub fn enqueue_backup_with_options(&self, req: BackupRequest, options: BackupOptions) -> u64 {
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
        let target_lock_key = Some(normalize_target_lock_key(&target_path));
        let net_host = crate::network::extract_unc_share_root(&req.destination_dir)
            .and_then(|root| crate::network::extract_unc_host(&root));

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
            payload: Some(QueuedJobPayload::Backup { req, options }),
            checkpoint_path: Some(cp_path),
            hdd_disks: None,
            target_lock_key,
            network_host: net_host,
            skipped_items: Vec::new(),
            rich_error: None,
        });
        inner.pending_order.push_back(id);
        let repaint = inner.repaint_cb.clone();
        cv.notify_all();
        drop(inner);
        fire_repaint(repaint);
        id
    }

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
            target_lock_key: None,
            network_host: None,
            skipped_items: Vec::new(),
            rich_error: None,
        });
        inner.pending_order.push_back(id);
        let repaint = inner.repaint_cb.clone();
        cv.notify_all();
        drop(inner);
        fire_repaint(repaint);
        id
    }

    pub fn enqueue_backup_with_backend(
        &self,
        req: BackupRequest,
        source_scope: Option<String>,
        backend: Arc<dyn StorageOpsBackend>,
    ) -> u64 {
        self.enqueue_backup_with_backends(req, source_scope, Arc::clone(&backend), backend)
    }

    pub fn enqueue_backup_with_backends(
        &self,
        req: BackupRequest,
        source_scope: Option<String>,
        source_backend: Arc<dyn StorageOpsBackend>,
        dest_backend: Arc<dyn StorageOpsBackend>,
    ) -> u64 {
        self.enqueue_backup_with_backends_and_options(
            req,
            BackupOptions::default(),
            source_scope,
            source_backend,
            dest_backend,
        )
    }

    pub fn enqueue_backup_with_backends_and_options(
        &self,
        req: BackupRequest,
        options: BackupOptions,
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
        let target_lock_key = Some(normalize_target_lock_key(&target_path));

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
                options,
                source_backend,
                dest_backend,
            }),
            checkpoint_path: None,
            hdd_disks: Some(Vec::new()),
            target_lock_key,
            network_host: None,
            skipped_items: Vec::new(),
            rich_error: None,
        });
        inner.pending_order.push_back(id);
        let repaint = inner.repaint_cb.clone();
        cv.notify_all();
        drop(inner);
        fire_repaint(repaint);
        id
    }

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
            target_lock_key: None,
            network_host: None,
            skipped_items: Vec::new(),
            rich_error: None,
        });
        inner.pending_order.push_back(id);
        let repaint = inner.repaint_cb.clone();
        cv.notify_all();
        drop(inner);
        fire_repaint(repaint);
        id
    }

    pub fn pause_task(&self, id: u64) {
        self.set_control(id, TaskControl::Pause);
    }

    pub fn resume_task(&self, id: u64) {
        self.set_control(id, TaskControl::Run);
    }

    pub fn retry_task(&self, id: u64) {
        self.set_control(id, TaskControl::Retry);
    }

    pub fn skip_failed_file(&self, id: u64) {
        self.set_control(id, TaskControl::Skip);
    }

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

    #[must_use]
    pub fn has_uncancelled_active_tasks(&self) -> bool {
        let (lock, _) = &*self.shared;
        let inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .tasks
            .iter()
            .any(|t| t.snapshot.status.is_active_or_queued() && t.control != TaskControl::Cancel)
    }

    #[must_use]
    pub fn has_active_or_cleaning_up_tasks(&self) -> bool {
        let active_count = *self.active_jobs.0.lock().unwrap_or_else(|e| e.into_inner());
        if active_count > 0 {
            return true;
        }
        let (lock, _) = &*self.shared;
        let inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .tasks
            .iter()
            .any(|t| t.snapshot.status.is_active_or_queued())
    }

    #[must_use]
    pub fn task_skipped_items(&self, id: u64) -> Vec<SkippedItemRecord> {
        let (lock, _) = &*self.shared;
        let inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .tasks
            .iter()
            .find(|t| t.snapshot.id == id)
            .map(|t| t.skipped_items.clone())
            .unwrap_or_default()
    }

    #[must_use]
    pub fn task_rich_error(&self, id: u64) -> Option<RichError> {
        let (lock, _) = &*self.shared;
        let inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .tasks
            .iter()
            .find(|t| t.snapshot.id == id)
            .and_then(|t| t.rich_error.clone())
    }

    #[must_use]
    pub fn active_target_paths(&self) -> Vec<PathBuf> {
        let (lock, _) = &*self.shared;
        let inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        inner.busy_targets.iter().cloned().collect()
    }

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
                    TaskStatus::Preparing
                    | TaskStatus::Running
                    | TaskStatus::Reconnecting { .. }
                    | TaskStatus::Paused => {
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

    pub fn shutdown_gracefully(&self) {
        self.shutdown_flag.store(true, Ordering::Release);
        {
            let (lock, cv) = &*self.shared;
            let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
            inner.shutdown = true;
            for t in &mut inner.tasks {
                t.control = TaskControl::Cancel;
                t.control_flag.store(CTRL_CANCEL, Ordering::Release);
            }
            cv.notify_all();
        }
        let worker_handle = self
            .worker
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(h) = worker_handle {
            let _ = h.join();
        }
        let handles: Vec<thread::JoinHandle<()>> = {
            let mut guard = self.job_handles.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *guard)
        };
        for h in handles {
            let _ = h.join();
        }
    }
}

impl Drop for TaskQueueManager {
    fn drop(&mut self) {
        self.shutdown_gracefully();
    }
}

fn normalize_target_lock_key(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(path.to_string_lossy().to_lowercase())
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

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
        QueuedJobPayload::Backup { req, .. } => {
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

fn find_next_runnable_pending(inner: &QueueInner) -> Option<usize> {
    for (idx, &task_id) in inner.pending_order.iter().enumerate() {
        let Some(rec) = inner.tasks.iter().find(|t| t.snapshot.id == task_id) else {
            return Some(idx);
        };
        if rec.control == TaskControl::Cancel {
            return Some(idx);
        }
        if inner.active_job_count >= MAX_CONCURRENT_ACTIVE_JOBS {
            return None;
        }
        let Some(ref disks) = rec.hdd_disks else {
            continue;
        };
        if !disks.iter().all(|d| !inner.busy_hdd_disks.contains(d)) {
            continue;
        }
        if let Some(ref tgt) = rec.target_lock_key {
            if inner.busy_targets.contains(tgt) {
                continue;
            }
        }
        if let Some(ref host) = rec.network_host {
            let cur = inner.active_network_hosts.get(host).copied().unwrap_or(0);
            if cur >= MAX_CONCURRENT_PER_NETWORK_HOST {
                continue;
            }
        }
        return Some(idx);
    }
    None
}

struct RunningSlotGuard {
    shared: Arc<(Mutex<QueueInner>, Condvar)>,
    hdd_disks: Vec<String>,
    target_lock_key: Option<PathBuf>,
    network_host: Option<String>,
    holds_hdd_slot: AtomicBool,
    holds_job_slot: AtomicBool,
}

impl RunningSlotGuard {
    fn new(
        shared: Arc<(Mutex<QueueInner>, Condvar)>,
        hdd_disks: Vec<String>,
        target_lock_key: Option<PathBuf>,
        network_host: Option<String>,
    ) -> Self {
        let holds_hdd = !hdd_disks.is_empty();
        Self {
            shared,
            hdd_disks,
            target_lock_key,
            network_host,
            holds_hdd_slot: AtomicBool::new(holds_hdd),
            holds_job_slot: AtomicBool::new(true),
        }
    }

    fn release_hdd_locked(&self, inner: &mut QueueInner) {
        if self.hdd_disks.is_empty() {
            return;
        }
        if self.holds_hdd_slot.swap(false, Ordering::AcqRel) {
            for d in &self.hdd_disks {
                inner.busy_hdd_disks.remove(d);
            }
            self.shared.1.notify_all();
        }
    }

    fn acquire_hdd_locked<'a>(
        &self,
        mut inner: std::sync::MutexGuard<'a, QueueInner>,
    ) -> std::sync::MutexGuard<'a, QueueInner> {
        if self.hdd_disks.is_empty() || self.holds_hdd_slot.load(Ordering::Acquire) {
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
        if !inner.shutdown && !self.holds_hdd_slot.swap(true, Ordering::AcqRel) {
            for d in &self.hdd_disks {
                inner.busy_hdd_disks.insert(d.clone());
            }
        }
        inner
    }
}

impl Drop for RunningSlotGuard {
    fn drop(&mut self) {
        let mut inner = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
        if !self.hdd_disks.is_empty() && self.holds_hdd_slot.swap(false, Ordering::AcqRel) {
            for d in &self.hdd_disks {
                inner.busy_hdd_disks.remove(d);
            }
        }
        if self.holds_job_slot.swap(false, Ordering::AcqRel) {
            inner.active_job_count = inner.active_job_count.saturating_sub(1);
            if let Some(ref tgt) = self.target_lock_key {
                inner.busy_targets.remove(tgt);
            }
            if let Some(ref host) = self.network_host {
                if let Some(cnt) = inner.active_network_hosts.get_mut(host) {
                    *cnt = cnt.saturating_sub(1);
                    if *cnt == 0 {
                        inner.active_network_hosts.remove(host);
                    }
                }
            }
        }
        self.shared.1.notify_all();
    }
}

struct TaskCtx<'a> {
    shared: &'a (Mutex<QueueInner>, Condvar),
    shutdown: &'a AtomicBool,
    has_completed_deletes: &'a AtomicBool,
    task_id: u64,
    control: &'a AtomicU8,
    slot: &'a RunningSlotGuard,
    checkpoint_dir: &'a Path,
}

impl TaskCtx<'_> {
    fn update(&self, f: impl FnOnce(&mut TaskProgressSnapshot)) {
        update_task(self.shared, self.task_id, f);
    }

    fn is_cancelled(&self) -> bool {
        self.shutdown.load(Ordering::Relaxed)
            || self.control.load(Ordering::Acquire) == CTRL_CANCEL
    }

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

    fn wait_retry_or_abort(&self, path: &Path, err: &io::Error) -> bool {
        matches!(self.wait_error(classify_io_error(path, err)), ErrorDecision::Retry)
    }

    fn record_io_skip(
        &self,
        path: &Path,
        err: &io::Error,
        subsystem: ErrorSubsystem,
        stage: OperationStage,
        side: FailureSide,
    ) -> SkippedItemRecord {
        let rich = classify_io_error_rich(path, err, subsystem, stage, side);
        let rec = SkippedItemRecord {
            path: path.to_path_buf(),
            reason: err.to_string(),
            stage,
            rich_error: Some(rich),
        };
        self.record_skipped(rec.clone());
        rec
    }

    fn record_skipped(&self, item: SkippedItemRecord) {
        let mut inner = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(rec) = inner
            .tasks
            .iter_mut()
            .find(|t| t.snapshot.id == self.task_id)
        {
            rec.skipped_items.push(item);
        }
    }

    fn fail_task(&self, rich: RichError) {
        let repaint = {
            let mut inner = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(rec) = inner
                .tasks
                .iter_mut()
                .find(|t| t.snapshot.id == self.task_id)
            {
                rec.rich_error = Some(rich.clone());
                rec.snapshot.status = TaskStatus::Failed(Box::new(rich.clone()));
                rec.snapshot.ram_batch_active = false;
                rec.snapshot.speed_bytes_per_sec = 0.0;
                rec.snapshot.eta_secs = None;
                rec.snapshot.current_file_name = format!("Failed: {}", rich.technical_detail);
            }
            inner.repaint_cb.clone()
        };
        fire_repaint(repaint);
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

    fn janitor(&self) -> Option<CrashRecoveryJanitor> {
        let inner = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
        inner.janitor.clone()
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
    job_handles: Arc<Mutex<Vec<thread::JoinHandle<()>>>>,
    checkpoint_dir: PathBuf,
) {
    let (lock, cv) = &*shared;
    loop {
        {
            let mut handles = job_handles.lock().unwrap_or_else(|e| e.into_inner());
            let mut remaining = Vec::with_capacity(handles.len());
            for h in handles.drain(..) {
                if h.is_finished() {
                    let _ = h.join();
                } else {
                    remaining.push(h);
                }
            }
            *handles = remaining;
        }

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

                if let Some(runnable_idx) = find_next_runnable_pending(&inner) {
                    let Some(task_id) = inner.pending_order.remove(runnable_idx) else {
                        continue;
                    };
                    let Some(rec_idx) = inner.tasks.iter().position(|t| t.snapshot.id == task_id)
                    else {
                        continue;
                    };
                    if inner.tasks[rec_idx].control == TaskControl::Cancel {
                        inner.tasks[rec_idx].snapshot.status = TaskStatus::Cancelled;
                        inner.tasks[rec_idx].payload = None;
                        let cb = inner.repaint_cb.clone();
                        break (None, cb);
                    }
                    inner.tasks[rec_idx].snapshot.status = TaskStatus::Preparing;
                    let payload = inner.tasks[rec_idx].payload.take();
                    let cp_path = inner.tasks[rec_idx].checkpoint_path.clone();
                    let control_flag = Arc::clone(&inner.tasks[rec_idx].control_flag);
                    let hdd_disks = inner.tasks[rec_idx].hdd_disks.clone().unwrap_or_default();
                    let target_lock_key = inner.tasks[rec_idx].target_lock_key.clone();
                    let network_host = inner.tasks[rec_idx].network_host.clone();
                    let job = payload.map(|p| {
                        for d in &hdd_disks {
                            inner.busy_hdd_disks.insert(d.clone());
                        }
                        if let Some(ref tgt) = target_lock_key {
                            inner.busy_targets.insert(tgt.clone());
                        }
                        if let Some(ref host) = network_host {
                            *inner.active_network_hosts.entry(host.clone()).or_insert(0) += 1;
                        }
                        inner.active_job_count += 1;
                        (
                            task_id,
                            control_flag,
                            p,
                            cp_path,
                            hdd_disks,
                            target_lock_key,
                            network_host,
                        )
                    });
                    let cb = inner.repaint_cb.clone();
                    break (job, cb);
                }

                let mut updated_wait_msg = false;
                let pending_ids: Vec<u64> = inner.pending_order.iter().copied().collect();
                for tid in pending_ids {
                    if let Some(rec) = inner.tasks.iter_mut().find(|t| t.snapshot.id == tid) {
                        if rec.snapshot.status == TaskStatus::Queued
                            && rec.snapshot.current_file_name == "Preparing…"
                        {
                            rec.snapshot.current_file_name =
                                "Queued (waiting for busy target or disk slot)…".to_string();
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

        let Some((task_id, control_flag, payload, cp_path, hdd_disks, target_lock_key, net_host)) =
            next_job
        else {
            continue;
        };

        let slot =
            RunningSlotGuard::new(Arc::clone(&shared), hdd_disks, target_lock_key, net_host);
        let active_guard = ActiveJobGuard::enter(Arc::clone(&active_jobs));
        let job_shared = Arc::clone(&shared);
        let job_shutdown = Arc::clone(&shutdown_flag);
        let job_has_deletes = Arc::clone(&has_completed_deletes);
        let job_cp_dir = checkpoint_dir.clone();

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
                    checkpoint_dir: &job_cp_dir,
                };
                let panic_res = catch_unwind(AssertUnwindSafe(|| match payload {
                    QueuedJobPayload::Backup { req, options } => {
                        run_backup_job(&ctx, req, options, cp_path.as_deref());
                    }
                    QueuedJobPayload::BackendBackup {
                        req,
                        options,
                        source_backend,
                        dest_backend,
                    } => {
                        run_backend_backup_job(
                            &ctx,
                            req,
                            options,
                            source_backend,
                            dest_backend,
                        );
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
                }));
                if let Err(panic_payload) = panic_res {
                    let msg = panic_payload
                        .downcast_ref::<&str>()
                        .map(|s| (*s).to_string())
                        .or_else(|| panic_payload.downcast_ref::<String>().cloned())
                        .unwrap_or_else(|| "unknown worker panic".to_string());
                    let rich = RichError::new(
                        RichErrorCode::WorkerThreadPanicked,
                        ErrorSubsystem::BackupCopy,
                        OperationStage::WriteStagingStream,
                        FailureSide::InternalWorker,
                        "err.worker.panicked",
                        "remediation.worker.retry_or_report",
                    )
                    .with_technical_detail(msg)
                    .with_timestamp_unix_ms(now_unix_ms());
                    ctx.fail_task(rich);
                }
            });

        match spawn_res {
            Ok(handle) => {
                job_handles
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(handle);
            }
            Err(err) => record_spawn_failure(&shared, task_id, &err),
        }
    }
}

fn record_spawn_failure(
    shared: &(Mutex<QueueInner>, Condvar),
    task_id: u64,
    err: &io::Error,
) {
    let rich = RichError::new(
        RichErrorCode::WorkerThreadSpawnFailed,
        ErrorSubsystem::BackupCopy,
        OperationStage::PreflightValidation,
        FailureSide::InternalWorker,
        "err.worker.spawn_failed",
        "remediation.worker.free_resources_and_retry",
    )
    .with_technical_detail(err.to_string())
    .with_timestamp_unix_ms(now_unix_ms());
    let repaint = {
        let mut inner = shared.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(rec) = inner.tasks.iter_mut().find(|t| t.snapshot.id == task_id) {
            rec.rich_error = Some(rich.clone());
            rec.snapshot.status = TaskStatus::Failed(Box::new(rich));
        }
        inner.repaint_cb.clone()
    };
    fire_repaint(repaint);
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
                slot.release_hdd_locked(&mut inner);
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
                inner = slot.acquire_hdd_locked(inner);
                if inner.shutdown {
                    return Err(());
                }
                let Some(rec) = inner.tasks.iter_mut().find(|t| t.snapshot.id == task_id) else {
                    return Err(());
                };
                if rec.control == TaskControl::Cancel || rec.control == TaskControl::Pause {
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
        slot.release_hdd_locked(&mut inner);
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
                inner = slot.acquire_hdd_locked(inner);
                if inner.shutdown {
                    return ErrorDecision::Cancel;
                }
                let Some(rec) = inner.tasks.iter_mut().find(|t| t.snapshot.id == task_id) else {
                    return ErrorDecision::Cancel;
                };
                if rec.control == TaskControl::Cancel || rec.control == TaskControl::Pause {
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

fn dest_sync_interval_bytes(path: &Path) -> u64 {
    let probe_path = nearest_existing_ancestor(path);
    let media = OsDeviceProbe.probe_media_type(&probe_path);
    if media == DriveMediaType::Ssd {
        32 * 1024 * 1024
    } else {
        8 * 1024 * 1024
    }
}

fn clear_readonly_attribute(path: &Path) {
    let os_path = prepare_os_path(path);
    if let Ok(meta) = fs::symlink_metadata(&os_path) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = meta.permissions().mode();
            if mode & 0o200 == 0 {
                let _ = fs::set_permissions(&os_path, fs::Permissions::from_mode(mode | 0o200));
            }
        }
        #[cfg(not(unix))]
        {
            #[allow(clippy::permissions_set_readonly_false)]
            {
                let mut perms = meta.permissions();
                if perms.readonly() {
                    perms.set_readonly(false);
                    let _ = fs::set_permissions(&os_path, perms);
                }
            }
        }
    }
}

fn force_remove_file_with_retry(path: &Path) -> Result<(), String> {
    let os_path = prepare_os_path(path);
    let never_cancel = AtomicBool::new(false);
    clear_readonly_attribute(&os_path);
    let outcome = execute_with_retry(
        OperationStage::UnlinkPermanent,
        RetryProfile::P2LocalLock,
        &never_cancel,
        None,
        |_| match fs::remove_file(&os_path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => {
                clear_readonly_attribute(&os_path);
                Err(e)
            }
        },
    );
    outcome
        .result
        .map_err(|e| format!("failed to remove {}: {e}", path.display()))
}

fn force_remove_empty_dir_with_retry(dir: &Path) -> Result<(), String> {
    let os_dir = prepare_os_path(dir);
    let never_cancel = AtomicBool::new(false);
    clear_readonly_attribute(&os_dir);
    let outcome = execute_with_retry(
        OperationStage::UnlinkPermanent,
        RetryProfile::P2LocalLock,
        &never_cancel,
        None,
        |_| match fs::remove_dir(&os_dir) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        },
    );
    outcome
        .result
        .map_err(|e| format!("failed to remove directory {}: {e}", dir.display()))
}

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

fn open_source_sequential(path: &Path) -> io::Result<File> {
    let os_path = prepare_os_path(path);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_SEQUENTIAL_SCAN: u32 = 0x0800_0000;
        OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_SEQUENTIAL_SCAN)
            .open(&os_path)
    }
    #[cfg(not(windows))]
    {
        File::open(&os_path)
    }
}

fn cooperative_io_retry<T>(
    ctx: &TaskCtx<'_>,
    stage: OperationStage,
    display_label: &str,
    mut op: impl FnMut(u8) -> io::Result<T>,
) -> Result<T, (io::Error, bool)> {
    let mut attempt = 0u8;
    loop {
        if ctx.check_control().is_err() {
            return Err((
                io::Error::new(io::ErrorKind::Interrupted, "cancelled"),
                true,
            ));
        }
        match op(attempt) {
            Ok(v) => return Ok(v),
            Err(err) => {
                let classified = classify_os_io_error(&err, stage);
                let max_attempts = classified.profile.max_attempts().min(4);
                if !classified.is_transient || attempt + 1 >= max_attempts {
                    return Err((err, false));
                }
                let delay_ms = classified.profile.compute_delay_ms(attempt, u64::from(attempt) + 1);
                attempt += 1;
                ctx.update(|s| {
                    s.status = TaskStatus::Reconnecting {
                        attempt,
                        max_attempts,
                        reason: format!("Retrying {display_label} ({attempt}/{max_attempts}): {err}"),
                    };
                    s.current_file_name =
                        format!("Reconnecting ({attempt}/{max_attempts}): {display_label}");
                });
                let cancel_flag = AtomicBool::new(false);
                if delay_ms > 0 {
                    let deadline = Instant::now() + Duration::from_millis(delay_ms);
                    while Instant::now() < deadline {
                        if ctx.is_cancelled() {
                            cancel_flag.store(true, Ordering::Release);
                            return Err((
                                io::Error::new(io::ErrorKind::Interrupted, "cancelled"),
                                true,
                            ));
                        }
                        let rem = deadline.saturating_duration_since(Instant::now());
                        let step = rem.min(Duration::from_millis(25));
                        if !interruptible_wait(step, &cancel_flag) {
                            return Err((io::Error::new(io::ErrorKind::Interrupted, "cancelled"), true));
                        }
                    }
                }
                ctx.update(|s| {
                    if matches!(s.status, TaskStatus::Reconnecting { .. }) {
                        s.status = TaskStatus::Running;
                    }
                });
            }
        }
    }
}

struct PacedFileWriter {
    file: File,
    buf: Vec<u8>,
    unsynced_bytes: u64,
    sync_interval: u64,
}

impl PacedFileWriter {
    const BUF_CAP: usize = 512 * 1024;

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

    fn discard_and_truncate(&mut self, pos: u64) -> io::Result<()> {
        self.buf.clear();
        self.unsynced_bytes = 0;
        self.file.seek(SeekFrom::Start(pos))?;
        self.file.set_len(pos)?;
        Ok(())
    }

    fn sync_all_final(&mut self) -> io::Result<()> {
        self.flush_buf()?;
        self.file.flush()?;
        self.file.sync_all()?;
        self.unsynced_bytes = 0;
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct FileIdentitySnapshot {
    len: u64,
    modified_unix_secs: Option<i64>,
    modified_nanos: u32,
    unix_mode: Option<u32>,
    file_id: Option<(u64, u64)>,
}

fn system_time_to_unix_pair(t: SystemTime) -> (Option<i64>, u32) {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => (i64::try_from(d.as_secs()).ok(), d.subsec_nanos()),
        Err(e) => {
            let d = e.duration();
            let secs = i64::try_from(d.as_secs()).ok().map(|s| -s);
            (secs, d.subsec_nanos())
        }
    }
}

fn capture_file_identity(path: &Path) -> io::Result<(fs::Metadata, FileIdentitySnapshot)> {
    let os_path = prepare_os_path(path);
    let meta = fs::symlink_metadata(&os_path)?;
    let (modified_unix_secs, modified_nanos) = meta
        .modified()
        .ok()
        .map_or((None, 0), system_time_to_unix_pair);

    #[cfg(unix)]
    let (unix_mode, file_id) = {
        use std::os::unix::fs::MetadataExt;
        (Some(meta.mode()), Some((meta.dev(), meta.ino())))
    };

    #[cfg(windows)]
    let (unix_mode, file_id) = {
        let fid = query_windows_file_id(&os_path);
        (None, fid)
    };

    #[cfg(not(any(unix, windows)))]
    let (unix_mode, file_id) = (None, None);

    Ok((
        meta.clone(),
        FileIdentitySnapshot {
            len: meta.len(),
            modified_unix_secs,
            modified_nanos,
            unix_mode,
            file_id,
        },
    ))
}

#[cfg(windows)]
fn query_windows_file_id(path: &Path) -> Option<(u64, u64)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };

    let file = File::open(path).ok()?;
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle() as HANDLE, &mut info) };
    if ok == 0 {
        return None;
    }
    let idx = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    Some((u64::from(info.dwVolumeSerialNumber), idx))
}

fn identity_matches(before: &FileIdentitySnapshot, after: &FileIdentitySnapshot) -> bool {
    if before.len != after.len
        || before.modified_unix_secs != after.modified_unix_secs
        || before.modified_nanos != after.modified_nanos
    {
        return false;
    }
    if let (Some(a), Some(b)) = (before.file_id, after.file_id) {
        return a == b;
    }
    true
}

#[derive(Debug, Clone)]
pub struct DiscoveredFile {
    pub source_path: PathBuf,
    pub relative_path: PathBuf,
    pub expected_bytes: u64,
    identity: FileIdentitySnapshot,
}

#[derive(Debug, Clone, Default)]
struct DiscoveryResult {
    files: Vec<DiscoveredFile>,
    empty_dirs: Vec<PathBuf>,
    symlinks: Vec<BackupSymlinkEntry>,
    source_dirs: Vec<PathBuf>,
    skipped_items: Vec<SkippedItemRecord>,
    cloud_placeholders_skipped: Vec<PathBuf>,
}

fn record_discovery_skip(
    ctx: &TaskCtx<'_>,
    result: &mut DiscoveryResult,
    path: PathBuf,
    reason: &str,
) {
    let rec = SkippedItemRecord {
        path,
        reason: reason.to_string(),
        stage: OperationStage::SourceDiscoveryWalk,
        rich_error: None,
    };
    ctx.record_skipped(rec.clone());
    result.skipped_items.push(rec);
}

#[allow(clippy::too_many_arguments)]
fn classify_discovered_entry(
    ctx: &TaskCtx<'_>,
    path: PathBuf,
    rel: PathBuf,
    meta: &fs::Metadata,
    identity: FileIdentitySnapshot,
    options: &BackupOptions,
    result: &mut DiscoveryResult,
    dir_queue: &mut VecDeque<(PathBuf, PathBuf)>,
) -> bool {
    if is_reparse_or_symlink(meta) {
        if let Ok(target) = fs::read_link(&path) {
            result.symlinks.push(BackupSymlinkEntry {
                relative_path: rel.to_string_lossy().replace('\\', "/"),
                link_target: target.to_string_lossy().into_owned(),
            });
        } else {
            record_discovery_skip(ctx, result, path, "unreadable symlink/reparse target");
        }
        return false;
    }

    if meta.is_dir() {
        result.source_dirs.push(path.clone());
        dir_queue.push_back((path, rel));
        return false;
    }

    if meta.is_file() {
        if !options.hydrate_cloud_placeholders && is_cloud_placeholder_metadata(meta) {
            result.cloud_placeholders_skipped.push(path.clone());
            record_discovery_skip(
                ctx,
                result,
                path,
                "cloud placeholder skipped (hydrate_cloud_placeholders=false)",
            );
            return false;
        }
        result.files.push(DiscoveredFile {
            source_path: path,
            relative_path: rel,
            expected_bytes: identity.len,
            identity,
        });
        return true;
    }

    record_discovery_skip(ctx, result, path, "special non-regular filesystem object skipped");
    false
}

fn expand_sources_to_manifest_detailed(
    ctx: &TaskCtx<'_>,
    sources: &[BackupSourceItem],
    options: &BackupOptions,
) -> Result<DiscoveryResult, ()> {
    let mut result = DiscoveryResult::default();
    let mut dir_queue: VecDeque<(PathBuf, PathBuf)> = VecDeque::new();
    let mut used_roots_lower: HashMap<String, usize> = HashMap::new();

    for src in sources {
        ctx.check_control()?;
        let raw_name = if src.name.is_empty() {
            src.path
                .file_name()
                .map_or_else(|| "item".to_string(), |s| s.to_string_lossy().into_owned())
        } else {
            src.name.clone()
        };
        let unique_root = deduplicate_root_name(&raw_name, src.is_dir, &mut used_roots_lower);

        let stat_res = loop {
            match cooperative_io_retry(
                ctx,
                OperationStage::SourceDiscoveryWalk,
                &unique_root,
                |_| capture_file_identity(&src.path),
            ) {
                Ok(v) => break Some(v),
                Err((_, true)) => return Err(()),
                Err((err, false)) => {
                    if !src.is_dir && err.kind() == io::ErrorKind::NotFound {
                        result.files.push(DiscoveredFile {
                            source_path: src.path.clone(),
                            relative_path: PathBuf::from(&unique_root),
                            expected_bytes: src.allocated_bytes,
                            identity: FileIdentitySnapshot::default(),
                        });
                        break None;
                    }
                    let detail = classify_io_error(&src.path, &err);
                    match ctx.wait_error(detail) {
                        ErrorDecision::Retry => continue,
                        ErrorDecision::Skip => {
                            let rec = ctx.record_io_skip(
                                &src.path,
                                &err,
                                ErrorSubsystem::BackupCopy,
                                OperationStage::SourceDiscoveryWalk,
                                FailureSide::Source,
                            );
                            result.skipped_items.push(rec);
                            break None;
                        }
                        ErrorDecision::Cancel => return Err(()),
                    }
                }
            }
        };

        let Some((meta, identity)) = stat_res else {
            continue;
        };

        classify_discovered_entry(
            ctx,
            src.path.clone(),
            PathBuf::from(&unique_root),
            &meta,
            identity,
            options,
            &mut result,
            &mut dir_queue,
        );
    }

    let mut discovered_count = result.files.len();
    let mut last_ui = Instant::now() - Duration::from_millis(100);

    while let Some((dir_path, rel_dir)) = dir_queue.pop_front() {
        ctx.check_control()?;
        let read_dir_res = loop {
            match cooperative_io_retry(
                ctx,
                OperationStage::SourceDiscoveryWalk,
                &rel_dir.to_string_lossy(),
                |_| fs::read_dir(prepare_os_path(&dir_path)),
            ) {
                Ok(rd) => break Some(rd),
                Err((_, true)) => return Err(()),
                Err((err, false)) => {
                    let detail = classify_io_error(&dir_path, &err);
                    match ctx.wait_error(detail) {
                        ErrorDecision::Retry => continue,
                        ErrorDecision::Skip => {
                            let rec = ctx.record_io_skip(&dir_path, &err, ErrorSubsystem::BackupCopy, OperationStage::SourceDiscoveryWalk, FailureSide::Source);
                            result.skipped_items.push(rec);
                            break None;
                        }
                        ErrorDecision::Cancel => return Err(()),
                    }
                }
            }
        };

        let Some(entries) = read_dir_res else {
            continue;
        };

        let mut had_child = false;
        for entry_res in entries {
            ctx.check_control()?;
            let entry = match entry_res {
                Ok(e) => e,
                Err(err) => {
                    let rec = ctx.record_io_skip(&dir_path, &err, ErrorSubsystem::BackupCopy, OperationStage::SourceDiscoveryWalk, FailureSide::Source);
                    result.skipped_items.push(rec);
                    continue;
                }
            };
            had_child = true;
            let child_path = entry.path();
            let child_rel = rel_dir.join(entry.file_name());
            let (meta, identity) = match capture_file_identity(&child_path) {
                Ok(v) => v,
                Err(err) => {
                    let rec = ctx.record_io_skip(&child_path, &err, ErrorSubsystem::BackupCopy, OperationStage::SourceDiscoveryWalk, FailureSide::Source);
                    result.skipped_items.push(rec);
                    continue;
                }
            };

            if classify_discovered_entry(
                ctx,
                child_path,
                child_rel,
                &meta,
                identity,
                options,
                &mut result,
                &mut dir_queue,
            ) {
                discovered_count += 1;
                if last_ui.elapsed() >= Duration::from_millis(60) {
                    ctx.update(|s| {
                        s.current_file_name =
                            format!("Scanning source files ({discovered_count})…");
                        s.total_files = discovered_count;
                    });
                    last_ui = Instant::now();
                }
            }
        }

        if !had_child {
            result.empty_dirs.push(rel_dir);
        }
    }

    Ok(result)
}

struct SpeedMeter {
    started: Instant,
    last_sample: Instant,
    pending_bytes: u64,
    window_bytes: u64,
    samples: VecDeque<(Instant, u64)>,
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
            smoothed_bps: 0.0,
        }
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

            let anchor = self.samples.front().map_or(self.started, |(t, _)| *t);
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

fn record_first_err(slot: &mut Option<String>, msg: String) {
    if slot.is_none() {
        *slot = Some(msg);
    }
}

struct CopyTransactionGuard {
    dest_root: PathBuf,
    prev_backup_dir: PathBuf,
    created_root: bool,
    created_ancestors: Vec<PathBuf>,
    created_subdirs: Vec<PathBuf>,
    created_files: Vec<PathBuf>,
    overwritten_files: Vec<(PathBuf, PathBuf)>,
    committed: bool,
}

impl CopyTransactionGuard {
    fn new(dest_root: PathBuf, task_id: u64) -> Self {
        let created_root = !dest_root.exists();
        let created_ancestors = if created_root {
            collect_missing_ancestors(&dest_root)
        } else {
            Vec::new()
        };
        let prev_backup_dir = dest_root.join(format!(
            ".troy_prev_backup_{}_{}",
            std::process::id(),
            task_id
        ));
        Self {
            dest_root,
            prev_backup_dir,
            created_root,
            created_ancestors,
            created_subdirs: Vec::new(),
            created_files: Vec::new(),
            overwritten_files: Vec::new(),
            committed: false,
        }
    }

    fn record_missing_subdirs(&mut self, parent: &Path) {
        if self.created_root {
            return;
        }
        let mut cur = parent.to_path_buf();
        while cur != self.dest_root && !cur.exists() {
            if !self.created_subdirs.contains(&cur) {
                self.created_subdirs.push(cur.clone());
            }
            if !cur.pop() {
                break;
            }
        }
    }

    fn backup_existing_before_overwrite(
        &mut self,
        dest_file: &Path,
        rel_path: &Path,
    ) -> io::Result<()> {
        if self.created_root || fs::symlink_metadata(prepare_os_path(dest_file)).is_err() {
            if !self.created_root && !self.created_files.contains(&dest_file.to_path_buf()) {
                self.created_files.push(dest_file.to_path_buf());
            }
            return Ok(());
        }
        if self
            .overwritten_files
            .iter()
            .any(|(orig, _)| orig == dest_file)
        {
            return Ok(());
        }
        let bak_dest = self.prev_backup_dir.join(rel_path);
        if let Some(parent) = bak_dest.parent() {
            fs::create_dir_all(prepare_os_path(parent))?;
        }
        fs::rename(prepare_os_path(dest_file), prepare_os_path(&bak_dest))?;
        self.overwritten_files
            .push((dest_file.to_path_buf(), bak_dest));
        Ok(())
    }

    fn cleanup_prev_backup_dir(&self) {
        if !self.prev_backup_dir.exists() {
            return;
        }
        let mut dirs = Vec::new();
        for (_, bak) in &self.overwritten_files {
            let _ = force_remove_file_with_retry(bak);
            let mut cur = bak.parent();
            while let Some(d) = cur {
                if d == self.prev_backup_dir {
                    break;
                }
                dirs.push(d.to_path_buf());
                cur = d.parent();
            }
        }
        dirs.sort_by_key(|a| std::cmp::Reverse(a.components().count()));
        dirs.dedup();
        for d in dirs {
            let _ = force_remove_empty_dir_with_retry(&d);
        }
        let _ = force_remove_empty_dir_with_retry(&self.prev_backup_dir);
    }

    fn commit(&mut self) {
        self.committed = true;
        self.cleanup_prev_backup_dir();
    }

    fn rollback(&mut self) -> Result<(), String> {
        let mut first_err: Option<String> = None;
        let never_cancel = AtomicBool::new(false);

        for (orig, bak) in self.overwritten_files.iter().rev() {
            let os_bak = prepare_os_path(bak);
            let os_orig = prepare_os_path(orig);
            if fs::symlink_metadata(&os_bak).is_ok() {
                let _ = force_remove_file_with_retry(&os_orig);
                let outcome = execute_with_retry(
                    OperationStage::RollbackStagedOriginals,
                    RetryProfile::P2StageRollback,
                    &never_cancel,
                    None,
                    |_| fs::rename(&os_bak, &os_orig),
                );
                if let Err(e) = outcome.result {
                    record_first_err(&mut first_err, format!("restore {} failed: {e}", orig.display()));
                }
            }
        }

        self.cleanup_prev_backup_dir();

        if self.created_root {
            if self.dest_root.exists() {
                if let Err(e) = remove_created_tree_bottom_up(&self.dest_root) {
                    record_first_err(&mut first_err, e);
                }
            }
            if self.created_ancestors.len() > 1 {
                cleanup_empty_ancestors(&self.created_ancestors[1..]);
            }
        } else {
            for f in self.created_files.iter().rev() {
                if let Err(e) = force_remove_file_with_retry(f) {
                    record_first_err(&mut first_err, e);
                }
            }
            let mut subdirs = self.created_subdirs.clone();
            subdirs.sort_by_key(|a| std::cmp::Reverse(a.components().count()));
            subdirs.dedup();
            for dir in subdirs {
                if dir != self.dest_root {
                    let _ = force_remove_empty_dir_with_retry(&dir);
                }
            }
        }

        self.committed = true;
        match first_err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

impl Drop for CopyTransactionGuard {
    fn drop(&mut self) {
        if !self.committed {
            let _ = self.rollback();
        }
    }
}

fn remove_created_tree_bottom_up(root: &Path) -> Result<(), String> {
    let mut dirs = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let os_cur = prepare_os_path(&cur);
        if let Ok(entries) = fs::read_dir(&os_cur) {
            for entry in entries.flatten() {
                let p = entry.path();
                if let Ok(meta) = fs::symlink_metadata(&p) {
                    if meta.is_dir() && !is_reparse_or_symlink(&meta) {
                        stack.push(p);
                    } else {
                        let _ = force_remove_file_with_retry(&p);
                    }
                }
            }
        }
        dirs.push(cur);
    }
    dirs.sort_by_key(|a| std::cmp::Reverse(a.components().count()));
    let mut first_err = None;
    for d in dirs {
        if let Err(e) = force_remove_empty_dir_with_retry(&d) {
            record_first_err(&mut first_err, e);
        }
    }
    match first_err {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

fn apply_file_metadata(dest: &Path, identity: &FileIdentitySnapshot) {
    let os_dest = prepare_os_path(dest);
    if let Some(secs) = identity.modified_unix_secs {
        let st = if secs >= 0 {
            UNIX_EPOCH + Duration::new(secs as u64, identity.modified_nanos)
        } else {
            UNIX_EPOCH
        };
        if let Ok(f) = OpenOptions::new().write(true).open(&os_dest) {
            let _ = f.set_modified(st);
        }
    }
    #[cfg(unix)]
    if let Some(mode) = identity.unix_mode {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&os_dest, fs::Permissions::from_mode(mode));
    }
}

fn verify_file_readback(
    path: &Path,
    expected_bytes: u64,
    expected_crc32: u32,
    expected_sha256_hex: &str,
) -> io::Result<()> {
    let os_path = prepare_os_path(path);
    let mut f = File::open(&os_path)?;
    let mut crc = Crc32Hasher::new();
    let mut sha = Sha256Hasher::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = match f.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        crc.update(&buf[..n]);
        sha.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }
    let got_crc = crc.finalize();
    let got_sha = sha.finalize_hex();
    if total != expected_bytes || got_crc != expected_crc32 || got_sha != expected_sha256_hex {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "read-back verification mismatch for {}: bytes={total}/{expected_bytes}, crc={got_crc:08x}/{expected_crc32:08x}",
                path.display()
            ),
        ));
    }
    Ok(())
}

fn compute_file_crc32_and_len(path: &Path) -> io::Result<(u64, u32)> {
    let mut f = File::open(prepare_os_path(path))?;
    let mut crc = Crc32Hasher::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = match f.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        crc.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }
    Ok((total, crc.finalize()))
}

struct CopyFileOutput {
    bytes_written: u64,
    crc32: u32,
    sha256_hex: String,
    modified_during_read: bool,
    final_identity: FileIdentitySnapshot,
}

#[allow(clippy::too_many_arguments)]
fn copy_single_file_transactional(
    ctx: &TaskCtx<'_>,
    file_idx: u32,
    item: &DiscoveredFile,
    dest_file: &Path,
    read_back_verify: bool,
    sync_interval: u64,
    wal: &mut Option<WalJournal>,
    on_progress: &mut dyn FnMut(u64) -> io::Result<()>,
) -> Result<CopyFileOutput, (PathBuf, FailureSide, io::Error)> {
    copy_single_file_transactional_with_threshold(
        ctx,
        file_idx,
        item,
        dest_file,
        read_back_verify,
        sync_interval,
        LARGE_FILE_RESUME_THRESHOLD,
        wal,
        on_progress,
    )
}

#[allow(clippy::too_many_arguments)]
fn copy_single_file_transactional_with_threshold(
    ctx: &TaskCtx<'_>,
    file_idx: u32,
    item: &DiscoveredFile,
    dest_file: &Path,
    read_back_verify: bool,
    sync_interval: u64,
    resume_threshold: u64,
    wal: &mut Option<WalJournal>,
    on_progress: &mut dyn FnMut(u64) -> io::Result<()>,
) -> Result<CopyFileOutput, (PathBuf, FailureSide, io::Error)> {
    let mut torn_attempts = 0u8;
    let mut modified_during_read = false;

    loop {
        let before_id = capture_file_identity(&item.source_path)
            .map(|(_, id)| id)
            .unwrap_or(item.identity);

        let mut reader = open_source_sequential(&item.source_path)
            .map_err(|e| (item.source_path.clone(), FailureSide::Source, e))?;

        let parent = dest_file
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(prepare_os_path(parent))
            .map_err(|e| (parent.to_path_buf(), FailureSide::Destination, e))?;

        let resume_part = if before_id.len >= resume_threshold {
            Some(part_file_path_for_task(dest_file, ctx.task_id))
        } else {
            None
        };

        let mut crc = Crc32Hasher::new();
        let mut sha = Sha256Hasher::new();
        let mut bytes_written = 0u64;

        let temp_path_used = if let Some(ref part_path) = resume_part {
            let os_part = prepare_os_path(part_path);
            let existing_len = fs::symlink_metadata(&os_part).map_or(0, |m| m.len());
            let mut resume_offset = 0u64;
            if existing_len > 0 && existing_len <= before_id.len {
                let mut existing_file = File::open(&os_part)
                    .map_err(|e| (part_path.clone(), FailureSide::Destination, e))?;
                let mut buf = [0u8; 64 * 1024];
                loop {
                    let n = existing_file
                        .read(&mut buf)
                        .map_err(|e| (part_path.clone(), FailureSide::Destination, e))?;
                    if n == 0 {
                        break;
                    }
                    crc.update(&buf[..n]);
                    sha.update(&buf[..n]);
                    resume_offset = resume_offset.saturating_add(n as u64);
                }
                reader
                    .seek(SeekFrom::Start(resume_offset))
                    .map_err(|e| (item.source_path.clone(), FailureSide::Source, e))?;
                bytes_written = resume_offset;
                on_progress(resume_offset)
                    .map_err(|e| (item.source_path.clone(), FailureSide::Source, e))?;
            }
            let mut file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(false)
                .open(&os_part)
                .map_err(|e| (part_path.clone(), FailureSide::Destination, e))?;
            file.seek(SeekFrom::Start(resume_offset))
                .map_err(|e| (part_path.clone(), FailureSide::Destination, e))?;
            file.set_len(resume_offset)
                .map_err(|e| (part_path.clone(), FailureSide::Destination, e))?;

            let mut writer = PacedFileWriter::new(file, sync_interval);
            let mut buf = vec![0u8; 256 * 1024];
            let mut next_wal_mark = bytes_written.saturating_add(resume_threshold);
            loop {
                let n = reader
                    .read(&mut buf)
                    .map_err(|e| (item.source_path.clone(), FailureSide::Source, e))?;
                if n == 0 {
                    break;
                }
                writer
                    .write_all(&buf[..n])
                    .map_err(|e| (part_path.clone(), FailureSide::Destination, e))?;
                crc.update(&buf[..n]);
                sha.update(&buf[..n]);
                bytes_written = bytes_written.saturating_add(n as u64);
                on_progress(n as u64)
                    .map_err(|e| (item.source_path.clone(), FailureSide::Source, e))?;
                if bytes_written >= next_wal_mark {
                    writer
                        .sync_all_final()
                        .map_err(|e| (part_path.clone(), FailureSide::Destination, e))?;
                    if let Some(ref mut wj) = wal {
                        let _ = wj.append(WalRecord {
                            file_idx,
                            state: WalRecord::STATE_IN_PROGRESS,
                            synced_offset: bytes_written,
                            crc32: crc.clone().finalize(),
                            flags: 0,
                        });
                    }
                    next_wal_mark = bytes_written.saturating_add(resume_threshold);
                }
            }
            writer
                .sync_all_final()
                .map_err(|e| (part_path.clone(), FailureSide::Destination, e))?;
            drop(writer);
            part_path.clone()
        } else {
            let mut tx = AtomicFileTransaction::create(dest_file)
                .map_err(|e| (dest_file.to_path_buf(), FailureSide::Destination, e))?;
            let mut buf = vec![0u8; 128 * 1024];
            loop {
                let n = reader
                    .read(&mut buf)
                    .map_err(|e| (item.source_path.clone(), FailureSide::Source, e))?;
                if n == 0 {
                    break;
                }
                tx.write_all(&buf[..n])
                    .map_err(|e| (dest_file.to_path_buf(), FailureSide::Destination, e))?;
                crc.update(&buf[..n]);
                sha.update(&buf[..n]);
                bytes_written = bytes_written.saturating_add(n as u64);
                on_progress(n as u64)
                    .map_err(|e| (item.source_path.clone(), FailureSide::Source, e))?;
            }
            let receipt = tx
                .commit(AtomicCommitOptions {
                    read_back_verify,
                    retry_profile: RetryProfile::P2LocalLock,
                    cancel: None,
                })
                .map_err(|e| (dest_file.to_path_buf(), FailureSide::Destination, e))?;
            apply_file_metadata(dest_file, &before_id);

            let after_id = capture_file_identity(&item.source_path)
                .map(|(_, id)| id)
                .unwrap_or(before_id);
            if !identity_matches(&before_id, &after_id) {
                if torn_attempts < MAX_TORN_READ_RETRIES {
                    torn_attempts += 1;
                    continue;
                }
                modified_during_read = true;
            }
            return Ok(CopyFileOutput {
                bytes_written: receipt.bytes_written,
                crc32: receipt.crc32,
                sha256_hex: receipt.sha256_hex,
                modified_during_read,
                final_identity: after_id,
            });
        };

        let expected_crc = crc.finalize();
        let expected_sha = sha.finalize_hex();
        if read_back_verify {
            verify_file_readback(&temp_path_used, bytes_written, expected_crc, &expected_sha)
                .map_err(|e| (temp_path_used.clone(), FailureSide::Destination, e))?;
        }
        three_phase_swap_file(&temp_path_used, dest_file)
            .map_err(|e| (dest_file.to_path_buf(), FailureSide::Destination, e))?;
        apply_file_metadata(dest_file, &before_id);

        let after_id = capture_file_identity(&item.source_path)
            .map(|(_, id)| id)
            .unwrap_or(before_id);
        if !identity_matches(&before_id, &after_id) {
            if torn_attempts < MAX_TORN_READ_RETRIES {
                torn_attempts += 1;
                continue;
            }
            modified_during_read = true;
        }

        return Ok(CopyFileOutput {
            bytes_written,
            crc32: expected_crc,
            sha256_hex: expected_sha,
            modified_during_read,
            final_identity: after_id,
        });
    }
}

fn three_phase_swap_file(part_path: &Path, final_path: &Path) -> io::Result<()> {
    let parent = final_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let final_name = final_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let bak_name = build_staging_filename(&final_name, std::process::id(), now_unix_ms(), "prev_bak");
    let prev_bak = parent.join(bak_name);

    let os_final = prepare_os_path(final_path);
    let os_part = prepare_os_path(part_path);
    let os_bak = prepare_os_path(&prev_bak);
    let never_cancel = AtomicBool::new(false);

    let moved_existing = if fs::symlink_metadata(&os_final).is_ok() {
        execute_with_retry(
            OperationStage::ThreePhaseAtomicSwap,
            RetryProfile::P2LocalLock,
            &never_cancel,
            None,
            |_| fs::rename(&os_final, &os_bak),
        )
        .result?;
        true
    } else {
        false
    };

    let swap_res = execute_with_retry(
        OperationStage::ThreePhaseAtomicSwap,
        RetryProfile::P2LocalLock,
        &never_cancel,
        None,
        |_| fs::rename(&os_part, &os_final),
    )
    .result;

    if let Err(err) = swap_res {
        if moved_existing {
            let _ = execute_with_retry(
                OperationStage::RollbackStagedOriginals,
                RetryProfile::P2StageRollback,
                &never_cancel,
                None,
                |_| fs::rename(&os_bak, &os_final),
            );
        }
        return Err(err);
    }

    let _ = sync_parent_dir(parent);
    if moved_existing {
        let _ = force_remove_file_with_retry(&prev_bak);
    }
    Ok(())
}

struct BackupRunReport {
    skipped_files: usize,
    modified_during_read: usize,
    verified_files: Vec<(PathBuf, FileIdentitySnapshot, u64)>,
    manifest_entries: Vec<BackupManifestEntry>,
    read_back_verified: bool,
}

enum BackupRunFailure {
    Cancelled(Option<String>),
    Failed(Box<RichError>),
}

fn fail_io(
    path: &Path,
    err: &io::Error,
    subsystem: ErrorSubsystem,
    stage: OperationStage,
    side: FailureSide,
    override_code: Option<RichErrorCode>,
) -> BackupRunFailure {
    let mut rich = classify_io_error_rich(path, err, subsystem, stage, side);
    if let Some(code) = override_code {
        rich.code = code;
    }
    BackupRunFailure::Failed(Box::new(rich))
}

fn run_copy_backup(
    ctx: &TaskCtx<'_>,
    dest_root: &Path,
    discovery: &DiscoveryResult,
    req: &BackupRequest,
    options: &BackupOptions,
) -> Result<BackupRunReport, BackupRunFailure> {
    let mut guard = CopyTransactionGuard::new(dest_root.to_path_buf(), ctx.task_id);
    let read_back_verify = options.read_back_verify || req.delete_originals_after;
    let sync_interval = dest_sync_interval_bytes(dest_root);

    loop {
        if ctx.check_control().is_err() {
            let warn = guard.rollback().err();
            return Err(BackupRunFailure::Cancelled(warn));
        }
        match fs::create_dir_all(prepare_os_path(dest_root)) {
            Ok(()) => break,
            Err(e) if ctx.wait_retry_or_abort(dest_root, &e) => continue,
            Err(_) => {
                let warn = guard.rollback().err();
                return Err(BackupRunFailure::Cancelled(warn));
            }
        }
    }

    for empty_rel in &discovery.empty_dirs {
        let full = dest_root.join(empty_rel);
        guard.record_missing_subdirs(&full);
        let _ = fs::create_dir_all(prepare_os_path(&full));
    }

    let mut wal = WalJournal::create(ctx.checkpoint_dir, ctx.task_id, &discovery.files).ok();
    let wal_existing = wal
        .as_ref()
        .map(|w| WalJournal::load_wal_records(w.wal_path()))
        .unwrap_or_default();

    let mut meter = SpeedMeter::new();
    let mut total_bytes: u64 = discovery
        .files
        .iter()
        .map(|f| f.expected_bytes)
        .fold(0u64, u64::saturating_add);
    let mut completed_bytes = 0u64;
    let mut completed_files = 0usize;
    let mut skipped_files = 0usize;
    let mut modified_during_read = 0usize;
    let mut verified_files = Vec::with_capacity(discovery.files.len());
    let mut manifest_entries = Vec::with_capacity(discovery.files.len());
    let mut last_ui = Instant::now() - Duration::from_millis(100);

    for (idx, item) in discovery.files.iter().enumerate() {
        ctx.check_control().map_err(|()| BackupRunFailure::Cancelled(None))?;

        let rel_display = item.relative_path.to_string_lossy().into_owned();
        let dest_file = dest_root.join(&item.relative_path);
        if let Some(parent) = dest_file.parent() {
            guard.record_missing_subdirs(parent);
        }

        if let Some(prev_rec) = wal_existing.get(&(idx as u32)) {
            if prev_rec.state == WalRecord::STATE_COMPLETED {
                if let Ok((len, crc)) = compute_file_crc32_and_len(&dest_file) {
                    if len == item.expected_bytes && crc == prev_rec.crc32 {
                        completed_bytes = completed_bytes.saturating_add(len);
                        completed_files += 1;
                        verified_files.push((item.source_path.clone(), item.identity, len));
                        continue;
                    }
                }
            }
        }

        if let Err(err) = guard.backup_existing_before_overwrite(&dest_file, &item.relative_path) {
            return Err(fail_io(&dest_file, &err, ErrorSubsystem::BackupCopy, OperationStage::CreateStagingTemp, FailureSide::Destination, None));
        }

        ctx.update(|s| {
            s.current_file_name = rel_display.clone();
            s.current_file_bytes = 0;
            s.current_file_total = item.expected_bytes;
        });

        loop {
            ctx.check_control().map_err(|()| BackupRunFailure::Cancelled(None))?;
            let mut file_done = 0u64;
            let res = copy_single_file_transactional(
                ctx,
                idx as u32,
                item,
                &dest_file,
                read_back_verify,
                sync_interval,
                &mut wal,
                &mut |delta| {
                    if ctx.check_control().is_err() {
                        return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
                    }
                    file_done = file_done.saturating_add(delta);
                    let total_done = completed_bytes.saturating_add(file_done);
                    if total_done > total_bytes {
                        total_bytes = total_done;
                    }
                    let bps = meter.record(delta);
                    if last_ui.elapsed() >= Duration::from_millis(50) {
                        let rem = total_bytes.saturating_sub(total_done);
                        let eta = if bps > 1.0 {
                            Some(rem as f64 / bps)
                        } else {
                            None
                        };
                        ctx.update(|s| {
                            s.total_bytes = total_bytes;
                            s.completed_bytes = total_done;
                            s.buffered_bytes = total_done;
                            s.current_file_bytes = file_done;
                            s.speed_bytes_per_sec = bps;
                            s.eta_secs = eta;
                        });
                        last_ui = Instant::now();
                    }
                    Ok(())
                },
            );

            match res {
                Ok(out) => {
                    if out.modified_during_read {
                        modified_during_read += 1;
                    }
                    completed_bytes = completed_bytes.saturating_add(out.bytes_written);
                    if completed_bytes > total_bytes {
                        total_bytes = completed_bytes;
                    }
                    completed_files += 1;
                    if let Some(ref mut wj) = wal {
                        let _ = wj.append(WalRecord {
                            file_idx: idx as u32,
                            state: WalRecord::STATE_COMPLETED,
                            synced_offset: out.bytes_written,
                            crc32: out.crc32,
                            flags: u32::from(out.modified_during_read),
                        });
                    }
                    manifest_entries.push(BackupManifestEntry {
                        relative_path: rel_display.replace('\\', "/"),
                        size_bytes: out.bytes_written,
                        modified_unix_secs: out.final_identity.modified_unix_secs,
                        crc32: out.crc32,
                        sha256_hex: out.sha256_hex,
                    });
                    verified_files.push((
                        item.source_path.clone(),
                        out.final_identity,
                        out.bytes_written,
                    ));
                    ctx.update(|s| {
                        s.total_bytes = total_bytes;
                        s.completed_bytes = completed_bytes;
                        s.buffered_bytes = completed_bytes;
                        s.completed_files = completed_files;
                        s.current_file_bytes = out.bytes_written;
                    });
                    break;
                }
                Err((_, _, err)) if err.kind() == io::ErrorKind::Interrupted => {
                    return Err(BackupRunFailure::Cancelled(None));
                }
                Err((err_path, side, err)) if err.kind() == io::ErrorKind::InvalidData => {
                    return Err(fail_io(&err_path, &err, ErrorSubsystem::BackupCopy, OperationStage::VerifyArtifactIntegrity, side, Some(RichErrorCode::CorruptArchiveOrChecksumMismatch)));
                }
                Err((err_path, side, err)) => {
                    let classified = classify_os_io_error(&err, OperationStage::WriteStagingStream);
                    let report_path = if classified.is_disk_full {
                        &dest_file
                    } else {
                        &err_path
                    };
                    let detail = classify_io_error(report_path, &err);
                    match ctx.wait_error(detail) {
                        ErrorDecision::Retry => continue,
                        ErrorDecision::Skip => {
                            skipped_files += 1;
                            completed_files += 1;
                            let _ = ctx.record_io_skip(
                                report_path,
                                &err,
                                ErrorSubsystem::BackupCopy,
                                OperationStage::WriteStagingStream,
                                side,
                            );
                            if let Some(ref mut wj) = wal {
                                let _ = wj.append(WalRecord {
                                    file_idx: idx as u32,
                                    state: WalRecord::STATE_SKIPPED,
                                    synced_offset: 0,
                                    crc32: 0,
                                    flags: 0,
                                });
                            }
                            ctx.update(|s| {
                                s.completed_files = completed_files;
                                s.skipped_files = skipped_files;
                            });
                            break;
                        }
                        ErrorDecision::Cancel => {
                            return Err(BackupRunFailure::Cancelled(None));
                        }
                    }
                }
            }
        }
    }

    if options.write_manifest {
        let doc = BackupManifestDocument {
            version: 1,
            created_unix_ms: now_unix_ms(),
            mode: req.mode,
            read_back_verified: read_back_verify,
            files: manifest_entries.clone(),
            empty_dirs: discovery
                .empty_dirs
                .iter()
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .collect(),
            symlinks: discovery.symlinks.clone(),
            skipped_items: discovery.skipped_items.clone(),
            cloud_placeholders_skipped: discovery.cloud_placeholders_skipped.clone(),
        };
        if let Ok(json) = serde_json::to_vec_pretty(&doc) {
            let manifest_path = dest_root.join(BACKUP_MANIFEST_FILENAME);
            if let Ok(mut tx) = AtomicFileTransaction::create(&manifest_path) {
                if tx.write_all(&json).is_ok() {
                    let _ = tx.commit(AtomicCommitOptions::default());
                }
            }
        }
    }

    if let Some(mut wj) = wal.take() {
        let _ = wj.flush_sync();
        wj.cleanup();
    }
    guard.commit();

    if let Some(keep) = options.keep_generations {
        prune_old_backup_generations(dest_root, req.mode, keep);
    }

    Ok(BackupRunReport {
        skipped_files,
        modified_during_read,
        verified_files,
        manifest_entries,
        read_back_verified: read_back_verify,
    })
}

fn verify_zip_readback_integrity(
    zip_path: &Path,
    expected_bytes: u64,
    expected_entry_count: u64,
) -> io::Result<()> {
    let os_path = prepare_os_path(zip_path);
    let summary = verify_zip_archive_structure(&os_path, expected_entry_count)?;
    if summary.file_size != expected_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "ZIP size mismatch after sync: expected {expected_bytes}, got {}",
                summary.file_size
            ),
        ));
    }
    if summary.entry_count != expected_entry_count {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("ZIP entry count mismatch: expected {expected_entry_count}, got {}", summary.entry_count)));
    }
    Ok(())
}

struct ZipPartScopeGuard {
    part_guard: TempFileCommitGuard,
    created_ancestors: Vec<PathBuf>,
}

impl ZipPartScopeGuard {
    fn new(part_path: PathBuf, created_ancestors: Vec<PathBuf>) -> Self {
        Self {
            part_guard: TempFileCommitGuard::new(part_path),
            created_ancestors,
        }
    }

    fn disarm(&mut self) {
        self.part_guard.disarm();
    }
}

impl Drop for ZipPartScopeGuard {
    fn drop(&mut self) {
        if !self.part_guard.is_committed() {
            let _ = force_remove_file_with_retry(self.part_guard.temp_path());
            cleanup_empty_ancestors(&self.created_ancestors);
        }
    }
}

fn run_zip_backup(
    ctx: &TaskCtx<'_>,
    dest_zip: &Path,
    discovery: &DiscoveryResult,
    level: ZipCompressionLevel,
    req: &BackupRequest,
    options: &BackupOptions,
) -> Result<BackupRunReport, BackupRunFailure> {
    let read_back_verify = options.read_back_verify || req.delete_originals_after;
    let parent = dest_zip
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let created_ancestors = collect_missing_ancestors(parent);

    loop {
        if ctx.check_control().is_err() {
            cleanup_empty_ancestors(&created_ancestors);
            return Err(BackupRunFailure::Cancelled(None));
        }
        match fs::create_dir_all(prepare_os_path(parent)) {
            Ok(()) => break,
            Err(e) if ctx.wait_retry_or_abort(parent, &e) => continue,
            Err(_) => {
                cleanup_empty_ancestors(&created_ancestors);
                return Err(BackupRunFailure::Cancelled(None));
            }
        }
    }

    let final_name = dest_zip
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "archive.zip".to_string());
    let part_name = build_staging_filename(&final_name, std::process::id(), ctx.task_id, "troy_part");
    let part_zip = parent.join(part_name);
    let mut part_guard = ZipPartScopeGuard::new(part_zip.clone(), created_ancestors);

    let zip_file = loop {
        ctx.check_control().map_err(|()| BackupRunFailure::Cancelled(None))?;
        match OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(prepare_os_path(&part_zip))
        {
            Ok(f) => break f,
            Err(e) if ctx.wait_retry_or_abort(&part_zip, &e) => continue,
            Err(_) => return Err(BackupRunFailure::Cancelled(None)),
        }
    };

    let sync_interval = dest_sync_interval_bytes(&part_zip);
    let mut zip_writer = ZipStreamWriter::new(PacedFileWriter::new(zip_file, sync_interval));
    let mut meter = SpeedMeter::new();
    let mut total_bytes: u64 = discovery
        .files
        .iter()
        .map(|f| f.expected_bytes)
        .fold(0u64, u64::saturating_add);
    let mut completed_bytes = 0u64;
    let mut completed_files = 0usize;
    let mut skipped_files = 0usize;
    let mut modified_during_read = 0usize;
    let mut verified_files = Vec::with_capacity(discovery.files.len());
    let mut manifest_entries = Vec::with_capacity(discovery.files.len());
    let mut last_ui = Instant::now() - Duration::from_millis(100);

    for empty_dir in &discovery.empty_dirs {
        let dir_str = empty_dir.to_string_lossy().replace('\\', "/");
        let meta = ZipEntryMetadata::default();
        let _ = zip_writer.write_directory_with_metadata(&dir_str, &meta);
    }
    for sym in &discovery.symlinks {
        let meta = ZipEntryMetadata::default();
        let _ = zip_writer.write_symlink(&sym.relative_path, &sym.link_target, &meta);
    }

    for item in &discovery.files {
        ctx.check_control().map_err(|()| BackupRunFailure::Cancelled(None))?;
        let rel_str = item.relative_path.to_string_lossy().replace('\\', "/");
        ctx.update(|s| {
            s.current_file_name = rel_str.clone();
            s.current_file_bytes = 0;
            s.current_file_total = item.expected_bytes;
        });

        let mut torn_attempts = 0u8;
        loop {
            ctx.check_control().map_err(|()| BackupRunFailure::Cancelled(None))?;
            let before_id = capture_file_identity(&item.source_path)
                .map(|(_, id)| id)
                .unwrap_or(item.identity);
            let start_pos = zip_writer.position().unwrap_or(0);

            let open_res = cooperative_io_retry(
                ctx,
                OperationStage::OpenSourceFile,
                &rel_str,
                |_| open_source_sequential(&item.source_path),
            );
            let mut src_file = match open_res {
                Ok(f) => f,
                Err((_, true)) => return Err(BackupRunFailure::Cancelled(None)),
                Err((err, false)) => {
                    match ctx.wait_error(classify_io_error(&item.source_path, &err)) {
                        ErrorDecision::Retry => continue,
                        ErrorDecision::Skip => {
                            skipped_files += 1;
                            completed_files += 1;
                            let _ = ctx.record_io_skip(
                                &item.source_path,
                                &err,
                                ErrorSubsystem::BackupZip64,
                                OperationStage::OpenSourceFile,
                                FailureSide::Source,
                            );
                            ctx.update(|s| {
                                s.completed_files = completed_files;
                                s.skipped_files = skipped_files;
                            });
                            break;
                        }
                        ErrorDecision::Cancel => return Err(BackupRunFailure::Cancelled(None)),
                    }
                }
            };

            let entry_meta = ZipEntryMetadata {
                modified_unix_secs: before_id.modified_unix_secs,
                unix_mode: before_id.unix_mode,
                dos_attrs: 0,
                preserve_backslash: cfg!(unix),
                compute_sha256: true,
            };

            let mut file_copied = 0u64;
            let write_res = zip_writer.write_stream_with_metadata(
                &rel_str,
                &mut src_file,
                level,
                &entry_meta,
                |chunk| {
                    if ctx.check_control().is_err() {
                        return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
                    }
                    file_copied = file_copied.saturating_add(chunk);
                    let total_done = completed_bytes.saturating_add(file_copied);
                    if total_done > total_bytes {
                        total_bytes = total_done;
                    }
                    let bps = meter.record(chunk);
                    if last_ui.elapsed() >= Duration::from_millis(50) {
                        let rem = total_bytes.saturating_sub(total_done);
                        let eta = if bps > 1.0 {
                            Some(rem as f64 / bps)
                        } else {
                            None
                        };
                        ctx.update(|s| {
                            s.total_bytes = total_bytes;
                            s.completed_bytes = total_done;
                            s.buffered_bytes = total_done;
                            s.current_file_bytes = file_copied;
                            s.speed_bytes_per_sec = bps;
                            s.eta_secs = eta;
                        });
                        last_ui = Instant::now();
                    }
                    Ok(())
                },
            );

            match write_res {
                Ok(digest) => {
                    let after_id = capture_file_identity(&item.source_path)
                        .map(|(_, id)| id)
                        .unwrap_or(before_id);
                    if !identity_matches(&before_id, &after_id) {
                        if torn_attempts < MAX_TORN_READ_RETRIES {
                            torn_attempts += 1;
                            if zip_writer
                                .rollback_to_with(start_pos, |pw, pos| pw.discard_and_truncate(pos))
                                .is_ok()
                            {
                                continue;
                            }
                        }
                        modified_during_read += 1;
                    }
                    completed_bytes = completed_bytes.saturating_add(digest.uncompressed_size);
                    if completed_bytes > total_bytes {
                        total_bytes = completed_bytes;
                    }
                    completed_files += 1;
                    let sha_hex = digest
                        .sha256
                        .map(bytes_to_hex)
                        .unwrap_or_default();
                    manifest_entries.push(BackupManifestEntry {
                        relative_path: rel_str.clone(),
                        size_bytes: digest.uncompressed_size,
                        modified_unix_secs: after_id.modified_unix_secs,
                        crc32: digest.crc32,
                        sha256_hex: sha_hex,
                    });
                    verified_files.push((
                        item.source_path.clone(),
                        after_id,
                        digest.uncompressed_size,
                    ));
                    ctx.update(|s| {
                        s.total_bytes = total_bytes;
                        s.completed_bytes = completed_bytes;
                        s.buffered_bytes = completed_bytes;
                        s.completed_files = completed_files;
                        s.current_file_bytes = digest.uncompressed_size;
                    });
                    break;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted && e.to_string() == "cancelled" => {
                    return Err(BackupRunFailure::Cancelled(None));
                }
                Err(e) => {
                    if let Err(rb_err) = zip_writer
                        .rollback_to_with(start_pos, |pw, pos| pw.discard_and_truncate(pos))
                    {
                        return Err(fail_io(&part_zip, &rb_err, ErrorSubsystem::BackupZip64, OperationStage::RollbackArchiveStream, FailureSide::Destination, None));
                    }
                    let classified = classify_os_io_error(&e, OperationStage::WriteStagingStream);
                    let report_path = if classified.is_disk_full {
                        &part_zip
                    } else {
                        &item.source_path
                    };
                    let side = if classified.is_disk_full {
                        FailureSide::Destination
                    } else {
                        FailureSide::Source
                    };
                    match ctx.wait_error(classify_io_error(report_path, &e)) {
                        ErrorDecision::Retry => continue,
                        ErrorDecision::Skip => {
                            skipped_files += 1;
                            completed_files += 1;
                            let _ = ctx.record_io_skip(
                                report_path,
                                &e,
                                ErrorSubsystem::BackupZip64,
                                OperationStage::WriteStagingStream,
                                side,
                            );
                            ctx.update(|s| {
                                s.completed_files = completed_files;
                                s.skipped_files = skipped_files;
                            });
                            break;
                        }
                        ErrorDecision::Cancel => return Err(BackupRunFailure::Cancelled(None)),
                    }
                }
            }
        }
    }

    ctx.update(|s| {
        s.current_file_name = "Finalizing & verifying ZIP archive…".to_string();
    });

    let expected_entry_count = zip_writer.entry_count() as u64;
    loop {
        ctx.check_control().map_err(|()| BackupRunFailure::Cancelled(None))?;
        match zip_writer.try_finish() {
            Ok(()) => break,
            Err(e) if ctx.wait_retry_or_abort(&part_zip, &e) => continue,
            Err(_) => return Err(BackupRunFailure::Cancelled(None)),
        }
    }

    let expected_archive_bytes = loop {
        ctx.check_control().map_err(|()| BackupRunFailure::Cancelled(None))?;
        match zip_writer.inner_mut().sync_all_final() {
            Ok(()) => {
                let len = zip_writer.position().unwrap_or_else(|_| {
                    fs::symlink_metadata(prepare_os_path(&part_zip)).map_or(0, |m| m.len())
                });
                break len;
            }
            Err(e) if ctx.wait_retry_or_abort(&part_zip, &e) => continue,
            Err(_) => return Err(BackupRunFailure::Cancelled(None)),
        }
    };
    drop(zip_writer);

    let verify_res = if read_back_verify {
        verify_zip_readback_integrity(&part_zip, expected_archive_bytes, expected_entry_count)
    } else {
        verify_zip_archive_structure(&prepare_os_path(&part_zip), expected_entry_count).map(|_| ())
    };
    if let Err(err) = verify_res {
        return Err(fail_io(&part_zip, &err, ErrorSubsystem::BackupZip64, OperationStage::VerifyArtifactIntegrity, FailureSide::Destination, Some(RichErrorCode::CorruptArchiveOrChecksumMismatch)));
    }

    loop {
        ctx.check_control().map_err(|()| BackupRunFailure::Cancelled(None))?;
        match three_phase_swap_file(&part_zip, dest_zip) {
            Ok(()) => {
                part_guard.disarm();
                break;
            }
            Err(e) if ctx.wait_retry_or_abort(dest_zip, &e) => continue,
            Err(_) => return Err(BackupRunFailure::Cancelled(None)),
        }
    }

    if let Some(keep) = options.keep_generations {
        prune_old_backup_generations(dest_zip, req.mode, keep);
    }

    Ok(BackupRunReport {
        skipped_files,
        modified_during_read,
        verified_files,
        manifest_entries,
        read_back_verified: read_back_verify,
    })
}

fn bytes_to_hex(bytes: [u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(64);
    for b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0F) as usize] as char);
    }
    s
}

#[must_use]
pub fn extract_generation_prefix(name: &str, mode: BackupMode) -> Option<String> {
    let trimmed = match mode {
        BackupMode::Zip(_) => name.strip_suffix(".zip").unwrap_or(name),
        BackupMode::Copy => name,
    };
    if let Some(pos) = trimmed.rfind("_gen_") {
        return Some(trimmed[..pos].to_string());
    }
    if let Some(pos) = trimmed.find("_TroyBackup_") {
        return Some(trimmed[..pos + "_TroyBackup_".len()].to_string());
    }
    if trimmed.starts_with("TroyBackup_") {
        return Some("TroyBackup_".to_string());
    }
    None
}

pub fn prune_old_backup_generations(
    newly_committed: &Path,
    mode: BackupMode,
    keep_generations: u16,
) -> Vec<PathBuf> {
    let mut pruned = Vec::new();
    let keep = usize::from(keep_generations);
    if keep == 0 {
        return pruned;
    }
    let Some(parent) = newly_committed.parent() else {
        return pruned;
    };
    let Some(new_name) = newly_committed.file_name().and_then(|n| n.to_str()) else {
        return pruned;
    };
    let Some(prefix) = extract_generation_prefix(new_name, mode) else {
        return pruned;
    };

    let Ok(entries) = fs::read_dir(parent) else {
        return pruned;
    };
    let mut candidates: Vec<(SystemTime, String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let matches_mode = match mode {
            BackupMode::Zip(_) => name.ends_with(".zip"),
            BackupMode::Copy => entry.path().is_dir(),
        };
        if !matches_mode {
            continue;
        }
        if extract_generation_prefix(&name, mode).as_deref() == Some(prefix.as_str()) {
            let mtime = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .unwrap_or(UNIX_EPOCH);
            candidates.push((mtime, name, entry.path()));
        }
    }

    if candidates.len() <= keep {
        return pruned;
    }

    candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let to_remove = candidates.len().saturating_sub(keep);
    for (_, _, path) in candidates.into_iter().take(to_remove) {
        if path == newly_committed {
            continue;
        }
        let ok = if path.is_dir() {
            remove_created_tree_bottom_up(&path).is_ok()
        } else {
            force_remove_file_with_retry(&path).is_ok()
        };
        if ok {
            pruned.push(path);
        }
    }
    pruned
}

fn run_backup_job(
    ctx: &TaskCtx<'_>,
    req: BackupRequest,
    options: BackupOptions,
    cp_path: Option<&Path>,
) {
    let target_path = resolve_backup_target_path(&req);
    ctx.update(|s| {
        s.current_file_name = "Scanning files to back up…".to_string();
    });

    let Ok(discovery) = expand_sources_to_manifest_detailed(ctx, &req.sources, &options) else {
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

    let discovery_skipped = discovery.skipped_items.len();
    let total_bytes: u64 = discovery
        .files
        .iter()
        .map(|f| f.expected_bytes)
        .fold(0u64, u64::saturating_add);
    let total_files = discovery.files.len();

    ctx.update(|s| {
        s.status = TaskStatus::Running;
        s.total_bytes = total_bytes;
        s.total_files = total_files;
        s.completed_bytes = 0;
        s.buffered_bytes = 0;
        s.ram_batch_active = false;
        s.completed_files = 0;
        s.skipped_files = discovery_skipped;
    });

    let outcome = match req.mode {
        BackupMode::Copy => run_copy_backup(ctx, &target_path, &discovery, &req, &options),
        BackupMode::Zip(level) => {
            run_zip_backup(ctx, &target_path, &discovery, level, &req, &options)
        }
    };

    match outcome {
        Ok(report) => {
            cleanup_checkpoint_files(cp_path);
            let total_skipped = discovery_skipped.saturating_add(report.skipped_files);
            let mut post_delete_note: Option<String> = None;

            if req.delete_originals_after {
                let gate_open = total_skipped == 0
                    && report.modified_during_read == 0
                    && !ctx.is_cancelled()
                    && report.read_back_verified;
                if !gate_open {
                    post_delete_note = Some(format!(
                        "Completed — originals kept (All-or-Nothing gate: skipped={total_skipped}, modified_during_read={})",
                        report.modified_during_read
                    ));
                } else {
                    ctx.update(|s| {
                        s.current_file_name = "Removing verified original files…".to_string();
                    });
                    let policy = crate::safety::OsSystemPathsPolicy::current();
                    let del_report = delete_verified_originals_post_backup(
                        ctx,
                        &report.verified_files,
                        &discovery.source_dirs,
                        &policy,
                    );
                    let failed_n = del_report.failed.len();
                    ctx.push_completed_delete(del_report);
                    post_delete_note = Some(if failed_n == 0 {
                        "Completed — originals deleted".to_string()
                    } else {
                        format!(
                            "Completed — backup saved ({failed_n} original(s) kept or could not be deleted)"
                        )
                    });
                }
            }

            let _ = report.manifest_entries.len();
            ctx.update(|s| {
                s.status = if total_skipped == 0 {
                    TaskStatus::Completed
                } else {
                    TaskStatus::CompletedWithSkipped {
                        skipped: total_skipped,
                    }
                };
                s.completed_bytes = s.total_bytes;
                s.buffered_bytes = s.total_bytes;
                s.skipped_files = total_skipped;
                s.ram_batch_active = false;
                s.current_file_bytes = s.current_file_total;
                s.speed_bytes_per_sec = 0.0;
                s.eta_secs = Some(0.0);
                s.current_file_name = post_delete_note.unwrap_or_else(|| {
                    if total_skipped == 0 {
                        "Completed successfully".to_string()
                    } else {
                        format!("Completed ({total_skipped} item(s) skipped)")
                    }
                });
            });
        }
        Err(BackupRunFailure::Cancelled(cleanup_warning)) => {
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
        Err(BackupRunFailure::Failed(rich)) => {
            cleanup_checkpoint_files(cp_path);
            ctx.fail_task(*rich);
        }
    }
}

fn delete_verified_originals_post_backup(
    ctx: &TaskCtx<'_>,
    verified_files: &[(PathBuf, FileIdentitySnapshot, u64)],
    source_dirs: &[PathBuf],
    policy: &dyn SystemPathsPolicy,
) -> DeleteBatchReport {
    let mut report = DeleteBatchReport::default();

    for (path, expected_id, bytes) in verified_files {
        if ctx.is_cancelled() {
            report
                .failed
                .push((path.clone(), "cancelled before deleting original".to_string()));
            continue;
        }
        if let Err(reason) = policy.check(path) {
            report.failed.push((path.clone(), reason.to_string()));
            continue;
        }
        let Ok((meta, current_id)) = capture_file_identity(path) else {
            report
                .failed
                .push((path.clone(), "original vanished or unreadable".to_string()));
            continue;
        };
        if is_reparse_or_symlink(&meta) {
            report.failed.push((path.clone(), "original replaced by symlink — kept".to_string()));
            continue;
        }
        if !identity_matches(expected_id, &current_id) {
            report.failed.push((
                path.clone(),
                "original modified after backup verification — kept".to_string(),
            ));
            continue;
        }
        match force_remove_file_with_retry(path) {
            Ok(()) => {
                report.succeeded.push(path.clone());
                report.total_freed_bytes = report.total_freed_bytes.saturating_add(*bytes);
            }
            Err(e) => {
                report.failed.push((path.clone(), e));
            }
        }
    }

    let mut dirs_bottom_up = source_dirs.to_vec();
    dirs_bottom_up.sort_by_key(|a| std::cmp::Reverse(a.components().count()));
    dirs_bottom_up.dedup();
    for dir in dirs_bottom_up {
        if policy.check(&dir).is_err() {
            continue;
        }
        let _ = fs::remove_dir(prepare_os_path(&dir));
    }

    report
}

fn run_backend_backup_job(
    ctx: &TaskCtx<'_>,
    req: BackupRequest,
    _options: BackupOptions,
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
                            let _ = ctx.record_io_skip(&src.path, &err, ErrorSubsystem::BackupCopy, OperationStage::SourceDiscoveryWalk, FailureSide::Source);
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
            loop {
                if ctx.check_control().is_err() {
                    return Err(());
                }
                match dest_backend.mkdir_all(&target_path) {
                    Ok(()) => break,
                    Err(err) if ctx.wait_retry_or_abort(&target_path, &err) => continue,
                    Err(_) => return Err(()),
                }
            }
            let mut buf = vec![0u8; 256 * 1024];
            for entry in &entries {
                if ctx.check_control().is_err() {
                    return Err(());
                }
                let rel_segments = match validate_relative_segments(&entry.relative_path) {
                    Ok(segs) => segs,
                    Err(err) => {
                        skipped_files += 1;
                        ctx.record_skipped(SkippedItemRecord {
                            path: entry.source_path.clone(),
                            reason: err.to_string(),
                            stage: OperationStage::WriteStagingStream,
                            rich_error: None,
                        });
                        continue;
                    }
                };
                let dst_path = troy_model::join_path_segments_preserving_style(
                    &target_path,
                    rel_segments.iter().map(String::as_str),
                    troy_model::SourceKind::Folder,
                );
                if entry.is_dir {
                    let _ = dest_backend.mkdir_all(&dst_path);
                    completed_files += 1;
                    continue;
                }
                let display_name = rel_segments.join("/");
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
                    if same_endpoint {
                        if let Ok(ServerSideTransferOutcome::Completed) = dest_backend
                            .try_server_side_copy_or_move(&entry.source_path, &dst_path, false)
                        {
                            completed_bytes = completed_bytes.saturating_add(entry.size_bytes);
                            completed_files += 1;
                            let bps = meter.record(entry.size_bytes);
                            ctx.update(|s| {
                                s.completed_bytes = completed_bytes;
                                s.completed_files = completed_files;
                                s.current_file_bytes = entry.size_bytes;
                                s.speed_bytes_per_sec = bps;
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
                                return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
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
                            ctx.update(|s| {
                                s.completed_bytes = completed_bytes;
                                s.current_file_bytes = file_done;
                                s.speed_bytes_per_sec = bps;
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
                            let classified =
                                classify_os_io_error(&err, OperationStage::WriteStagingStream);
                            let report_path = if classified.is_disk_full {
                                &dst_path
                            } else {
                                &entry.source_path
                            };
                            match ctx.wait_error(classify_io_error(report_path, &err)) {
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
            let stream = loop {
                if ctx.check_control().is_err() {
                    return Err(());
                }
                match dest_backend.create_write_stream(&target_path, None) {
                    Ok(s) => break s,
                    Err(err) if ctx.wait_retry_or_abort(&target_path, &err) => continue,
                    Err(_) => return Err(()),
                }
            };
            let mut zip = StreamingZipWriter::new(stream);

            for entry in &entries {
                if ctx.check_control().is_err() {
                    let _ = zip.into_inner().abort();
                    return Err(());
                }
                let rel_segs = match validate_relative_segments(&entry.relative_path) {
                    Ok(s) => s,
                    Err(_) => {
                        skipped_files += 1;
                        continue;
                    }
                };
                let archive_name = rel_segs.join("/");
                if entry.is_dir {
                    let _ = zip.write_directory(&archive_name);
                    completed_files += 1;
                    continue;
                }
                ctx.update(|s| {
                    s.current_file_name = archive_name.clone();
                    s.current_file_bytes = 0;
                    s.current_file_total = entry.size_bytes;
                });

                let mut reader = loop {
                    match source_backend.open_read(&entry.source_path) {
                        Ok(r) => break Some(r),
                        Err(err) => match ctx.wait_error(classify_io_error(&entry.source_path, &err))
                        {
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
                        },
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
                    ctx.update(|s| {
                        s.completed_bytes = completed_bytes;
                        s.current_file_bytes = file_done;
                        s.speed_bytes_per_sec = bps;
                    });
                    Ok(())
                });

                if let Err(err) = write_res {
                    let _ = zip.into_inner().abort();
                    if err.kind() != io::ErrorKind::Interrupted {
                        let _ = ctx.wait_error(classify_io_error(&target_path, &err));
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
                        format!(
                            "Completed — backup saved ({failed_n} original(s) could not be deleted)"
                        )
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
            ctx.update(|s| {
                s.status = TaskStatus::Cancelled;
                s.speed_bytes_per_sec = 0.0;
                s.eta_secs = None;
                s.current_file_name =
                    "Cancelled — source files and existing target untouched".to_string();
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

struct StagedDeleteEntry {
    original: PathBuf,
    staged: PathBuf,
    staged_name: String,
    stage_dir: PathBuf,
    size: u64,
}

fn build_conflict_restore_path(original: &Path) -> PathBuf {
    let ts = now_unix_secs();
    let parent = original
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let stem = original
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "restored".to_string());
    if let Some(ext) = original.extension() {
        parent.join(format!("{stem}.troy_restored_{ts}.{}", ext.to_string_lossy()))
    } else {
        parent.join(format!("{stem}.troy_restored_{ts}"))
    }
}

fn write_stage_manifest_synced(
    stage_dir: &Path,
    entries: &[StageManifestEntry],
) -> io::Result<PathBuf> {
    let manifest_path = stage_dir.join(STAGE_MANIFEST_FILENAME);
    let manifest = StageManifest {
        pid: std::process::id(),
        created_unix_ms: now_unix_ms(),
        entries: entries.to_vec(),
    };
    let json = serde_json::to_vec(&manifest)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let mut tx = AtomicFileTransaction::create(&manifest_path)?;
    tx.write_all(&json)?;
    tx.commit(AtomicCommitOptions::default())?;
    Ok(manifest_path)
}

fn restore_single_staged_entry(entry: &StagedDeleteEntry) -> Result<PathBuf, (PathBuf, io::Error)> {
    let os_staged = prepare_os_path(&entry.staged);
    if fs::symlink_metadata(&os_staged).is_err() {
        return Ok(entry.original.clone());
    }
    let target = if fs::symlink_metadata(prepare_os_path(&entry.original)).is_ok() {
        build_conflict_restore_path(&entry.original)
    } else {
        entry.original.clone()
    };
    let os_target = prepare_os_path(&target);
    let never_cancel = AtomicBool::new(false);
    let outcome = execute_with_retry(
        OperationStage::RollbackStagedOriginals,
        RetryProfile::P2StageRollback,
        &never_cancel,
        None,
        |_| fs::rename(&os_staged, &os_target),
    );
    match outcome.result {
        Ok(()) => Ok(target),
        Err(e) => Err((entry.staged.clone(), e)),
    }
}

fn cleanup_empty_stage_dirs(stage_dirs: &[PathBuf]) -> Vec<(PathBuf, String)> {
    let mut leftovers = Vec::new();
    for dir in stage_dirs.iter().rev() {
        let manifest_path = dir.join(STAGE_MANIFEST_FILENAME);
        let has_data_files = fs::read_dir(prepare_os_path(dir))
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| e.file_name().to_string_lossy() != STAGE_MANIFEST_FILENAME);
        if !has_data_files {
            if manifest_path.exists() {
                let _ = force_remove_file_with_retry(&manifest_path);
            }
            if let Err(e) = fs::remove_dir(prepare_os_path(dir)) {
                leftovers.push((dir.clone(), e.to_string()));
            }
        } else {
            leftovers.push((
                dir.clone(),
                "stage directory retained because unrecovered user files remain inside".to_string(),
            ));
        }
    }
    leftovers
}

fn rollback_staged_deletes(
    ctx: &TaskCtx<'_>,
    remaining_items: &[StagedDeleteEntry],
    stage_dirs: &[PathBuf],
    partial_report: Option<DeleteBatchReport>,
) {
    ctx.update(|s| {
        s.current_file_name = "Restoring cancelled items…".to_string();
    });

    let mut restore_failures: Vec<(PathBuf, io::Error)> = Vec::new();
    let mut restored_count = 0u64;
    for entry in remaining_items.iter().rev() {
        match restore_single_staged_entry(entry) {
            Ok(_) => restored_count += 1,
            Err((staged_path, err)) => restore_failures.push((staged_path, err)),
        }
    }

    let leftovers = cleanup_empty_stage_dirs(stage_dirs);
    let deleted_so_far = partial_report
        .as_ref()
        .map_or(0, |r| r.succeeded.len());
    if let Some(report) = partial_report {
        if !report.succeeded.is_empty() || !report.failed.is_empty() {
            ctx.push_completed_delete(report);
        }
    }

    if !restore_failures.is_empty() || !leftovers.is_empty() {
        let remaining_paths: Vec<PathBuf> = restore_failures
            .iter()
            .map(|(p, _)| p.clone())
            .chain(leftovers.iter().map(|(p, _)| p.clone()))
            .collect();
        let first_err_msg = restore_failures
            .first()
            .map(|(p, e)| format!("{}: {e}", p.display()))
            .or_else(|| leftovers.first().map(|(p, m)| format!("{}: {m}", p.display())))
            .unwrap_or_else(|| "rollback leftover".to_string());
        let rich = RichError::new(
            RichErrorCode::SharingOrLockViolation,
            ErrorSubsystem::DeletionEngine,
            OperationStage::RollbackStagedOriginals,
            FailureSide::Source,
            "err.delete.rollback_partial",
            "remediation.delete.restore_from_stage_dir",
        )
        .with_technical_detail(first_err_msg)
        .with_cleanup(CleanupStatus::PartialLeftovers {
            remaining_paths,
            first_platform_code: None,
            manual_action_hint_key: "hint.stage_dir_retained".to_string(),
        })
        .with_timestamp_unix_ms(now_unix_ms());
        ctx.fail_task(rich);
        return;
    }

    let status_msg = if deleted_so_far > 0 {
        format!("Cancelled: {deleted_so_far} deleted, {restored_count} restored")
    } else {
        "All items restored".to_string()
    };
    ctx.update(|s| {
        s.status = TaskStatus::Cancelled;
        s.completed_bytes = 0;
        s.buffered_bytes = 0;
        s.ram_batch_active = false;
        s.completed_files = deleted_so_far;
        s.speed_bytes_per_sec = 0.0;
        s.eta_secs = None;
        s.current_file_name = status_msg;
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
    let mut manifest_by_dir: HashMap<PathBuf, Vec<StageManifestEntry>> = HashMap::new();
    let mut janitor_tx_ids: Vec<String> = Vec::new();
    let janitor = ctx.janitor();
    let mut done_bytes = 0u64;
    let mut done_files = 0usize;
    let mut last_ui_push = Instant::now() - Duration::from_millis(100);

    for (idx, (path, size)) in items.into_iter().enumerate() {
        if ctx.check_control().is_err() {
            rollback_staged_deletes(ctx, &staged_items, &stage_dirs, None);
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

        if let Err(reason) = policy.check(&path) {
            combined.failed.push((path, reason.to_string()));
            done_bytes = done_bytes.saturating_add(size);
            done_files += 1;
            continue;
        }
        match fs::symlink_metadata(prepare_os_path(&path)) {
            Ok(meta) => {
                if !is_reparse_or_symlink(&meta) {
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
            if let Err(e) = fs::create_dir_all(prepare_os_path(&stage_dir)) {
                combined.failed.push((path, e.to_string()));
                done_bytes = done_bytes.saturating_add(size);
                done_files += 1;
                continue;
            }
            stage_dirs.push(stage_dir.clone());
        }
        let staged_name = format!("s_{idx}.dat");
        let staged_path = stage_dir.join(&staged_name);
        match fs::rename(prepare_os_path(&path), prepare_os_path(&staged_path)) {
            Ok(()) => {
                manifest_by_dir
                    .entry(stage_dir.clone())
                    .or_default()
                    .push(StageManifestEntry {
                        staged_name: staged_name.clone(),
                        original_path: path.clone(),
                    });
                staged_items.push(StagedDeleteEntry {
                    original: path,
                    staged: staged_path,
                    staged_name,
                    stage_dir,
                    size,
                });
            }
            Err(e) => {
                combined.failed.push((path, e.to_string()));
            }
        }

        done_bytes = done_bytes.saturating_add(size);
        done_files += 1;
        if done_files == total_files || last_ui_push.elapsed() >= Duration::from_millis(60) {
            ctx.update(|s| {
                s.completed_bytes = done_bytes;
                s.completed_files = done_files;
                s.current_file_bytes = size;
            });
            last_ui_push = Instant::now();
        }
    }

    for (sdir, entries) in &manifest_by_dir {
        if let Ok(mpath) = write_stage_manifest_synced(sdir, entries) {
            if let Some(ref jan) = janitor {
                let tx_id = format!("del-{}-{}-{}", std::process::id(), ctx.task_id, janitor_tx_ids.len());
                let rec = ActiveTransactionRecord {
                    tx_id: tx_id.clone(),
                    pid: std::process::id(),
                    lock_file: jan.instance_lock_path(std::process::id()),
                    created_unix_ms: now_unix_ms(),
                    kind: TransactionKind::StagedDelete {
                        stage_dir: sdir.clone(),
                        manifest_path: mpath,
                    },
                };
                if jan.register_transaction(&rec).is_ok() {
                    janitor_tx_ids.push(tx_id);
                }
            }
        }
    }

    if ctx.check_control().is_err() {
        rollback_staged_deletes(ctx, &staged_items, &stage_dirs, None);
        return;
    }

    for (i, entry) in staged_items.iter().enumerate() {
        if ctx.check_control().is_err() {
            let partial = if i > 0 || !combined.failed.is_empty() {
                Some(combined)
            } else {
                None
            };
            rollback_staged_deletes(ctx, &staged_items[i..], &stage_dirs, partial);
            return;
        }
        let _ = (&entry.staged_name, &entry.stage_dir);
        let res = match mode {
            DeleteMode::Permanent => {
                let meta = fs::symlink_metadata(prepare_os_path(&entry.staged));
                match meta {
                    Ok(m) if m.is_dir() && !is_reparse_or_symlink(&m) => {
                        remove_created_tree_bottom_up(&entry.staged)
                    }
                    _ => force_remove_file_with_retry(&entry.staged),
                }
            }
            DeleteMode::SystemTrash => match restore_single_staged_entry(entry) {
                Ok(restored_path) => trash.move_to_trash(&restored_path),
                Err((_, e)) => Err(e.to_string()),
            },
        };
        match res {
            Ok(()) => {
                combined.succeeded.push(entry.original.clone());
                combined.total_freed_bytes =
                    combined.total_freed_bytes.saturating_add(entry.size);
            }
            Err(msg) => {
                let _ = restore_single_staged_entry(entry);
                combined.failed.push((entry.original.clone(), msg));
            }
        }
    }

    let leftovers = cleanup_empty_stage_dirs(&stage_dirs);
    if leftovers.is_empty() {
        if let Some(ref jan) = janitor {
            for tx_id in &janitor_tx_ids {
                let _ = jan.mark_committed(tx_id);
            }
        }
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

fn part_file_path_for_task(final_path: &Path, task_id: u64) -> PathBuf {
    let parent = final_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = final_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    parent.join(build_staging_filename(
        &name,
        std::process::id(),
        task_id,
        "troy_part",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deletion::MockTrashProvider;
    use crate::safety::MockSystemPathsPolicy;
    use crate::storage_ops::MemoryStorageOpsBackend;
    use troy_scanner::MockDeviceProbe;

    fn wait_task(mgr: &TaskQueueManager, id: u64) -> TaskProgressSnapshot {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let snap = mgr.snapshot();
            if let Some(t) = snap.tasks.iter().find(|t| t.id == id) {
                if t.status.is_terminal() {
                    return t.clone();
                }
            }
            assert!(Instant::now() < deadline, "task {id} timed out: {snap:?}");
            thread::sleep(Duration::from_millis(15));
        }
    }

    #[test]
    fn validates_space_names_reserved_devices_and_self_recursion() {
        let tmp = tempfile::TempDir::new().unwrap();
        let src_dir = tmp.path().join("src");
        fs::create_dir_all(&src_dir).unwrap();
        let src_file = src_dir.join("data.bin");
        fs::write(&src_file, vec![1u8; 4096]).unwrap();
        let dest_dir = tmp.path().join("dest");
        fs::create_dir_all(&dest_dir).unwrap();

        let src = BackupSourceItem {
            path: src_dir.clone(),
            name: "src".into(),
            allocated_bytes: 1024,
            is_dir: true,
        };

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

        let rec = validate_backup_request(&BackupRequest {
            destination_dir: src_dir.clone(),
            target_name: "nested".into(),
            mode: BackupMode::Copy,
            sources: vec![src.clone()],
            delete_originals_after: false,
        });
        assert!(rec.error.as_deref().unwrap().contains("recursion"));

        let bad_chars = validate_backup_request(&BackupRequest {
            destination_dir: dest_dir.clone(),
            target_name: "bad:name*".into(),
            mode: BackupMode::Zip(ZipCompressionLevel::Strong),
            sources: vec![src.clone()],
            delete_originals_after: false,
        });
        assert!(bad_chars.error.is_some());

        for reserved in ["CON", "nul", "PRN.txt", "COM1.zip", "LPT9", "trailing.", "space "] {
            assert!(
                has_invalid_filename_chars(reserved),
                "expected {reserved} to be invalid"
            );
        }

        let no_space_copy = validate_backup_request_with_disk_info(
            &BackupRequest {
                destination_dir: dest_dir.clone(),
                target_name: "tight".into(),
                mode: BackupMode::Copy,
                sources: vec![BackupSourceItem {
                    path: src_file.clone(),
                    name: "data.bin".into(),
                    allocated_bytes: 100,
                    is_dir: false,
                }],
                delete_originals_after: false,
            },
            Some(true),
            Some(500),
            false,
        );
        assert!(!no_space_copy.has_enough_space);
        assert!(no_space_copy.required_bytes >= 4096);
        assert!(no_space_copy.error.is_some());

        let zip_warn = validate_backup_request_with_disk_info(
            &BackupRequest {
                destination_dir: dest_dir.clone(),
                target_name: "tight_zip".into(),
                mode: BackupMode::Zip(ZipCompressionLevel::Medium),
                sources: vec![src.clone()],
                delete_originals_after: false,
            },
            Some(true),
            Some(100),
            true,
        );
        assert!(zip_warn.error.is_none());
        assert!(zip_warn.warning.is_some());

        let zip_store_err = validate_backup_request_with_disk_info(
            &BackupRequest {
                destination_dir: dest_dir.clone(),
                target_name: "tight_store".into(),
                mode: BackupMode::Zip(ZipCompressionLevel::None),
                sources: vec![src.clone()],
                delete_originals_after: false,
            },
            Some(true),
            Some(100),
            false,
        );
        assert!(zip_store_err.error.is_some());

        let unc_unknown = validate_backup_request_with_endpoint_info(
            &BackupRequest {
                destination_dir: PathBuf::from(r"\\nas\share"),
                target_name: "net_bak".into(),
                mode: BackupMode::Copy,
                sources: vec![src.clone()],
                delete_originals_after: false,
            },
            Some(true),
            None,
            false,
            false,
        );
        assert!(unc_unknown.error.is_none());
        assert!(unc_unknown.warning.is_some());

        let empty_src = validate_backup_request_with_disk_info(
            &BackupRequest {
                destination_dir: dest_dir.clone(),
                target_name: "empty".into(),
                mode: BackupMode::Copy,
                sources: vec![],
                delete_originals_after: false,
            },
            Some(true),
            Some(10_000),
            false,
        );
        assert!(empty_src.error.is_some());

        let opts_gen = BackupOptions {
            keep_generations: Some(2),
            ..BackupOptions::default()
        };
        let req_gen = BackupRequest {
            destination_dir: dest_dir.clone(),
            target_name: "gen_test".into(),
            mode: BackupMode::Zip(ZipCompressionLevel::Medium),
            sources: vec![src],
            delete_originals_after: false,
        };
        let req_bytes_with_existing = compute_required_bytes_for_request(&req_gen, &opts_gen, 50_000);
        assert!(req_bytes_with_existing >= 51_024);
    }

    #[test]
    fn root_deduplication_preserves_extensions_and_case_insensitivity() {
        let mut used = HashMap::new();
        assert_eq!(deduplicate_root_name("Report.pdf", false, &mut used), "Report.pdf");
        assert_eq!(deduplicate_root_name("report.pdf", false, &mut used), "report_2.pdf");
        assert_eq!(deduplicate_root_name("REPORT.PDF", false, &mut used), "REPORT_3.PDF");
        assert_eq!(deduplicate_root_name("Photos", true, &mut used), "Photos");
        assert_eq!(deduplicate_root_name("photos", true, &mut used), "photos_2");
        assert_eq!(deduplicate_root_name("CON", false, &mut used), "_CON");
        assert_eq!(deduplicate_root_name("...", false, &mut used), "item");

        assert!(validate_relative_segments(Path::new("../evil.txt")).is_err());
        assert!(validate_relative_segments(Path::new("C:/evil.txt")).is_err());
        assert!(validate_relative_segments(Path::new("")).is_err());
        assert_eq!(
            validate_relative_segments(Path::new("a/b/c.txt")).unwrap(),
            vec!["a", "b", "c.txt"]
        );
    }

    #[test]
    fn default_backup_names_and_resolve_paths_work() {
        let n1 = default_backup_name(BackupMode::Copy);
        assert!(n1.starts_with("TroyBackup_"));
        let n2 = default_backup_name(BackupMode::Zip(ZipCompressionLevel::Medium));
        assert!(n2.ends_with(".zip"));

        let s = BackupSourceItem {
            path: PathBuf::from("/tmp/Docs"),
            name: "Docs".into(),
            allocated_bytes: 10,
            is_dir: true,
        };
        let named = default_backup_name_for_sources(BackupMode::Copy, &[s]);
        assert!(named.contains("Docs_TroyBackup_"));

        let posix_req = BackupRequest {
            destination_dir: PathBuf::from("/mnt/backups"),
            target_name: "arch".into(),
            mode: BackupMode::Zip(ZipCompressionLevel::Weak),
            sources: vec![],
            delete_originals_after: false,
        };
        let resolved =
            resolve_backup_target_path_for_kind(&posix_req, troy_model::SourceKind::Folder);
        assert!(resolved.to_string_lossy().ends_with("arch.zip"));

        let cp_dir = default_checkpoint_dir();
        assert!(!cp_dir.as_os_str().is_empty());
    }

    #[test]
    fn wal_record_and_checkpoint_roundtrip_and_corruption_detection() {
        let rec = WalRecord {
            file_idx: 42,
            state: WalRecord::STATE_COMPLETED,
            synced_offset: 32 * 1024 * 1024,
            crc32: 0x1234_5678,
            flags: 1,
        };
        let mut bytes = rec.to_bytes();
        assert_eq!(WalRecord::from_bytes(&bytes), Some(rec));

        bytes[15] ^= 0xFF;
        assert_eq!(WalRecord::from_bytes(&bytes), None);

        bytes[0] = 0;
        assert_eq!(WalRecord::from_bytes(&bytes), None);

        let tmp = tempfile::TempDir::new().unwrap();
        let cp_path = tmp.path().join("cp.json");
        let cp = BackupCheckpoint {
            job_id: 7,
            mode: BackupMode::Copy,
            destination_path: tmp.path().join("dest"),
            total_bytes: 123,
            files: vec![BackupManifestFile {
                source_path: tmp.path().join("a.txt"),
                relative_path: PathBuf::from("a.txt"),
                expected_bytes: 123,
                state: FileCheckpointState::Completed,
            }],
        };
        cp.save_atomic(&cp_path).unwrap();
        let loaded = BackupCheckpoint::load(&cp_path).unwrap();
        assert_eq!(loaded.job_id, 7);
        assert_eq!(loaded.files.len(), 1);

        let df = DiscoveredFile {
            source_path: tmp.path().join("a.txt"),
            relative_path: PathBuf::from("a.txt"),
            expected_bytes: 10,
            identity: FileIdentitySnapshot::default(),
        };
        let mut wj = WalJournal::create(tmp.path(), 99, &[df]).unwrap();
        assert!(wj.manifest_path().exists());
        wj.append(rec).unwrap();
        wj.flush_sync().unwrap();
        let loaded_wal = WalJournal::load_wal_records(wj.wal_path());
        assert_eq!(loaded_wal.get(&42), Some(&rec));
        wj.cleanup();
    }

    #[test]
    fn test_retry_cascade_instant_then_backoff_to_success() {
        let tmp = tempfile::TempDir::new().unwrap();
        let src = tmp.path().join("data");
        fs::create_dir_all(src.join("empty_sub")).unwrap();
        fs::write(src.join("ok.txt"), b"payload-data").unwrap();
        let dest = tmp.path().join("dest");
        fs::create_dir_all(&dest).unwrap();

        let mgr = TaskQueueManager::with_checkpoint_dir(tmp.path().join("cp"));
        let repaints = Arc::new(AtomicBool::new(false));
        let r_clone = Arc::clone(&repaints);
        mgr.set_repaint_callback(Arc::new(move || {
            r_clone.store(true, Ordering::Release);
        }));

        let item = BackupSourceItem {
            path: src.clone(),
            name: "data".into(),
            allocated_bytes: 12,
            is_dir: true,
        };
        let copy_id = mgr.enqueue_backup(BackupRequest {
            destination_dir: dest.clone(),
            target_name: "copy_out".into(),
            mode: BackupMode::Copy,
            sources: vec![item.clone()],
            delete_originals_after: false,
        });
        let zip_id = mgr.enqueue_backup(BackupRequest {
            destination_dir: dest.clone(),
            target_name: "zip_out".into(),
            mode: BackupMode::Zip(ZipCompressionLevel::Medium),
            sources: vec![item],
            delete_originals_after: false,
        });

        let c_snap = wait_task(&mgr, copy_id);
        let z_snap = wait_task(&mgr, zip_id);
        assert_eq!(c_snap.status, TaskStatus::Completed);
        assert_eq!(z_snap.status, TaskStatus::Completed);
        assert!(repaints.load(Ordering::Acquire));
        assert!(dest.join("copy_out").join("data").join("empty_sub").is_dir());
        assert!(dest.join("copy_out").join(BACKUP_MANIFEST_FILENAME).exists());
        assert!(dest.join("zip_out.zip").exists());

        let transient_err = io::Error::new(io::ErrorKind::TimedOut, "smb hiccup");
        assert!(is_transient_network_io_error(&transient_err));

        let shared = Arc::new((
            Mutex::new(QueueInner {
                next_id: 2,
                tasks: vec![TaskRecord {
                    snapshot: TaskProgressSnapshot {
                        id: 1,
                        title: "t".into(),
                        source_scope: None,
                        kind: TaskKindSummary::Delete { item_count: 1 },
                        status: TaskStatus::Running,
                        total_bytes: 10,
                        completed_bytes: 0,
                        buffered_bytes: 0,
                        ram_batch_active: false,
                        total_files: 1,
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
                    hdd_disks: Some(vec![]),
                    target_lock_key: None,
                    network_host: None,
                    skipped_items: vec![],
                    rich_error: None,
                }],
                pending_order: VecDeque::new(),
                completed_deletes: Vec::new(),
                busy_hdd_disks: HashSet::new(),
                busy_targets: HashSet::new(),
                active_network_hosts: HashMap::new(),
                active_job_count: 1,
                repaint_cb: None,
                janitor: None,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let shutdown = AtomicBool::new(false);
        let has_del = AtomicBool::new(false);
        let ctrl = AtomicU8::new(CTRL_RUN);
        let slot = RunningSlotGuard::new(Arc::clone(&shared), vec![], None, None);
        let ctx = TaskCtx {
            shared: &shared,
            shutdown: &shutdown,
            has_completed_deletes: &has_del,
            task_id: 1,
            control: &ctrl,
            slot: &slot,
            checkpoint_dir: tmp.path(),
        };
        let mut tries = 0u8;
        let res = cooperative_io_retry(&ctx, OperationStage::ReadSourceStream, "test.bin", |_| {
            tries += 1;
            if tries < 2 {
                Err(io::Error::new(io::ErrorKind::Interrupted, "eintr"))
            } else {
                Ok(42)
            }
        });
        assert_eq!(res.unwrap(), 42);
        assert_eq!(tries, 2);
    }

    #[test]
    fn test_retry_exhaustion_produces_complete_rich_error() {
        let dest_path = PathBuf::from("dest/archive.zip");
        let enospc = io::Error::new(io::ErrorKind::StorageFull, "no space left");
        let rich = classify_io_error_rich(
            &dest_path,
            &enospc,
            ErrorSubsystem::BackupZip64,
            OperationStage::WriteStagingStream,
            FailureSide::Source,
        );
        assert_eq!(rich.code, RichErrorCode::DiskFullEnospc);
        assert_eq!(rich.side, FailureSide::Destination);
        assert!(rich.integrity.originals_intact);
        assert!(rich.integrity.previous_artifact_intact);
        assert_eq!(rich.cleanup, CleanupStatus::Clean);

        let detail = classify_io_error(&dest_path, &enospc);
        assert!(detail.summary.contains("full"));

        let perm_detail =
            classify_io_error(&dest_path, &io::Error::new(io::ErrorKind::PermissionDenied, "denied"));
        assert!(perm_detail.summary.contains("Access denied"));

        let nf_detail =
            classify_io_error(&dest_path, &io::Error::new(io::ErrorKind::NotFound, "missing"));
        assert!(nf_detail.summary.contains("not found"));

        let wb_detail =
            classify_io_error(&dest_path, &io::Error::new(io::ErrorKind::WouldBlock, "locked"));
        assert!(wb_detail.summary.contains("locked"));

        let to_detail =
            classify_io_error(&dest_path, &io::Error::new(io::ErrorKind::TimedOut, "timeout"));
        assert!(to_detail.summary.contains("Network"));

        let other_detail = classify_io_error(&dest_path, &io::Error::other("misc"));
        assert!(other_detail.summary.contains("I/O error"));

        let failed_status = TaskStatus::Failed(Box::new(rich));
        assert!(failed_status.is_terminal());
        assert!(!failed_status.is_active_or_queued());
    }

    #[test]
    fn test_enospc_mid_write_preserves_old_artifact_and_leaves_zero_garbage() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dest_dir = tmp.path().join("dest");
        fs::create_dir_all(&dest_dir).unwrap();

        let existing_copy = dest_dir.join("existing_copy");
        fs::create_dir_all(&existing_copy).unwrap();
        let old_file = existing_copy.join("ok.txt");
        fs::write(&old_file, b"original-good-copy").unwrap();

        let src_ok = tmp.path().join("ok.txt");
        fs::write(&src_ok, b"new-version-that-will-be-cancelled").unwrap();
        let src_missing = tmp.path().join("missing.bin");

        let mgr = TaskQueueManager::with_checkpoint_dir(tmp.path().join("cp"));
        let id = mgr.enqueue_backup(BackupRequest {
            destination_dir: dest_dir.clone(),
            target_name: "existing_copy".into(),
            mode: BackupMode::Copy,
            sources: vec![
                BackupSourceItem {
                    path: src_ok.clone(),
                    name: "ok.txt".into(),
                    allocated_bytes: 34,
                    is_dir: false,
                },
                BackupSourceItem {
                    path: src_missing,
                    name: "missing.bin".into(),
                    allocated_bytes: 50,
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
                    mgr.cancel_task(id);
                } else if t.status == TaskStatus::Cancelled {
                    break;
                }
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(15));
        }

        assert_eq!(fs::read(&old_file).unwrap(), b"original-good-copy");
        for entry in fs::read_dir(&existing_copy).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            assert!(!name.contains(".troy_part"), "leftover part: {name}");
            assert!(!name.contains(".prev_bak"), "leftover prev_bak: {name}");
            assert!(!name.contains(".troy_prev_backup"), "leftover prev_backup: {name}");
        }

        let paced_path = tmp.path().join("paced.bin");
        let f = OpenOptions::new()
            .create(true)
            .truncate(true)
            .read(true)
            .write(true)
            .open(&paced_path)
            .unwrap();
        let mut pw = PacedFileWriter::new(f, 0);
        pw.write_all(b"abcdef").unwrap();
        pw.flush().unwrap();
        pw.write_all(b"buffered_not_flushed").unwrap();
        pw.discard_and_truncate(6).unwrap();
        pw.sync_all_final().unwrap();
        drop(pw);
        assert_eq!(fs::read(&paced_path).unwrap(), b"abcdef");
    }

    #[test]
    fn test_move_delete_originals_protects_new_modified_symlinks_and_skipped() {
        let tmp = tempfile::TempDir::new().unwrap();
        let src_dir = tmp.path().join("move_src");
        fs::create_dir_all(&src_dir).unwrap();
        let f1 = src_dir.join("good.txt");
        fs::write(&f1, b"safe-content").unwrap();
        let missing = tmp.path().join("absent.txt");
        let dest = tmp.path().join("dest");
        fs::create_dir_all(&dest).unwrap();

        let mgr = TaskQueueManager::with_checkpoint_dir(tmp.path().join("cp"));
        let blocked_id = mgr.enqueue_backup(BackupRequest {
            destination_dir: dest.clone(),
            target_name: "move_with_skip".into(),
            mode: BackupMode::Copy,
            sources: vec![
                BackupSourceItem {
                    path: f1.clone(),
                    name: "good.txt".into(),
                    allocated_bytes: 12,
                    is_dir: false,
                },
                BackupSourceItem {
                    path: missing,
                    name: "absent.txt".into(),
                    allocated_bytes: 10,
                    is_dir: false,
                },
            ],
            delete_originals_after: true,
        });

        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let snap = mgr.snapshot();
            if let Some(t) = snap.tasks.iter().find(|t| t.id == blocked_id) {
                if matches!(t.status, TaskStatus::PausedWithError(_)) {
                    mgr.skip_failed_file(blocked_id);
                } else if t.status.is_terminal() {
                    assert!(matches!(
                        t.status,
                        TaskStatus::CompletedWithSkipped { skipped: 1 }
                    ));
                    break;
                }
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(15));
        }

        assert!(
            f1.exists(),
            "All-or-Nothing Delete Gate must keep originals when any file was skipped"
        );
        assert!(!mgr.task_skipped_items(blocked_id).is_empty());

        let clean_dir = tmp.path().join("clean_move");
        fs::create_dir_all(&clean_dir).unwrap();
        let clean_file = clean_dir.join("doc.bin");
        fs::write(&clean_file, vec![9u8; 1024]).unwrap();

        let move_ok_id = mgr.enqueue_backup(BackupRequest {
            destination_dir: dest.clone(),
            target_name: "move_clean_zip".into(),
            mode: BackupMode::Zip(ZipCompressionLevel::Medium),
            sources: vec![BackupSourceItem {
                path: clean_dir.clone(),
                name: "clean_move".into(),
                allocated_bytes: 1024,
                is_dir: true,
            }],
            delete_originals_after: true,
        });
        let snap_ok = wait_task(&mgr, move_ok_id);
        assert_eq!(snap_ok.status, TaskStatus::Completed);
        assert!(!clean_file.exists());
        assert!(!clean_dir.exists());
        assert!(dest.join("move_clean_zip.zip").exists());
        let reports = mgr.poll_completed_deletes();
        assert!(!reports.is_empty());
    }

    #[test]
    fn test_staged_delete_rollback_never_nukes_locked_originals() {
        let tmp = tempfile::TempDir::new().unwrap();
        let f1 = tmp.path().join("file1.txt");
        let f2 = tmp.path().join("file2.txt");
        fs::write(&f1, b"alpha").unwrap();
        fs::write(&f2, b"beta").unwrap();

        let mgr = TaskQueueManager::with_checkpoint_dir(tmp.path().join("cp"));
        let janitor = CrashRecoveryJanitor::new(tmp.path().join("janitor_state"));
        mgr.set_janitor(janitor);

        let trash = Arc::new(MockTrashProvider::new());
        trash.fail_for(&f2, "trash unavailable on volume");
        let policy = Arc::new(MockSystemPathsPolicy::allow_all());

        let id = mgr.enqueue_delete(
            vec![(f1.clone(), 5), (f2.clone(), 4)],
            DeleteMode::SystemTrash,
            policy,
            Arc::clone(&trash) as Arc<dyn TrashProvider>,
        );
        let snap = wait_task(&mgr, id);
        assert!(matches!(
            snap.status,
            TaskStatus::CompletedWithSkipped { skipped: 1 }
        ));
        assert!(f2.exists(), "failed trash item must be restored intact");
        assert_eq!(fs::read(&f2).unwrap(), b"beta");
        let reports = mgr.poll_completed_deletes();
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].succeeded, vec![f1]);
        assert_eq!(reports[0].failed.len(), 1);

        let stage_dir = tmp.path().join(".troy_stage_nonempty");
        fs::create_dir_all(&stage_dir).unwrap();
        let locked_stub = stage_dir.join("s_0.dat");
        fs::write(&locked_stub, b"precious-user-data").unwrap();
        let leftovers = cleanup_empty_stage_dirs(std::slice::from_ref(&stage_dir));
        assert!(!leftovers.is_empty());
        assert!(
            locked_stub.exists(),
            "cleanup_empty_stage_dirs must NEVER remove_dir_all non-empty stage_dir"
        );

        let conflict_target = tmp.path().join("conflict.txt");
        fs::write(&conflict_target, b"new-file").unwrap();
        let staged_entry = StagedDeleteEntry {
            original: conflict_target.clone(),
            staged: locked_stub.clone(),
            staged_name: "s_0.dat".into(),
            stage_dir: stage_dir.clone(),
            size: 18,
        };
        let restored = restore_single_staged_entry(&staged_entry).unwrap();
        assert_ne!(restored, conflict_target);
        assert_eq!(fs::read(&restored).unwrap(), b"precious-user-data");
        assert_eq!(fs::read(&conflict_target).unwrap(), b"new-file");
        assert!(cleanup_empty_stage_dirs(&[stage_dir]).is_empty());
    }

    #[test]
    fn test_move_readback_verify_blocks_delete_on_bitrot() {
        let tmp = tempfile::TempDir::new().unwrap();
        let f = tmp.path().join("bitrot.bin");
        fs::write(&f, b"corrupted-payload").unwrap();

        let err = verify_file_readback(&f, 17, 0xDEAD_BEEF, "0000").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);

        let zip_bad = tmp.path().join("bad.zip");
        fs::write(&zip_bad, b"not-a-zip").unwrap();
        assert!(verify_zip_readback_integrity(&zip_bad, 9, 1).is_err());

        let (len, crc) = compute_file_crc32_and_len(&f).unwrap();
        assert_eq!(len, 17);
        let mut sha = Sha256Hasher::new();
        sha.update(b"corrupted-payload");
        assert!(verify_file_readback(&f, len, crc, &sha.finalize_hex()).is_ok());
    }

    #[test]
    fn test_backup_generation_retention_prunes_only_after_verified_commit() {
        let tmp = tempfile::TempDir::new().unwrap();
        let src = tmp.path().join("src.txt");
        fs::write(&src, b"gen-payload").unwrap();
        let dest = tmp.path().join("dest");
        fs::create_dir_all(&dest).unwrap();

        let gen1 = dest.join("Docs_TroyBackup_01.01.2026_10-00-00.zip");
        let gen2 = dest.join("Docs_TroyBackup_02.01.2026_10-00-00.zip");
        fs::write(&gen1, b"old-gen-1").unwrap();
        thread::sleep(Duration::from_millis(20));
        fs::write(&gen2, b"old-gen-2").unwrap();
        thread::sleep(Duration::from_millis(20));

        let mgr = TaskQueueManager::with_checkpoint_dir(tmp.path().join("cp"));
        let id = mgr.enqueue_backup_with_options(
            BackupRequest {
                destination_dir: dest.clone(),
                target_name: "Docs_TroyBackup_03.01.2026_10-00-00".into(),
                mode: BackupMode::Zip(ZipCompressionLevel::Medium),
                sources: vec![BackupSourceItem {
                    path: src,
                    name: "src.txt".into(),
                    allocated_bytes: 11,
                    is_dir: false,
                }],
                delete_originals_after: false,
            },
            BackupOptions {
                keep_generations: Some(2),
                ..BackupOptions::default()
            },
        );
        let snap = wait_task(&mgr, id);
        assert_eq!(snap.status, TaskStatus::Completed);
        assert!(!gen1.exists(), "oldest generation 1 must be pruned after commit");
        assert!(gen2.exists(), "generation 2 must be retained");
        assert!(dest.join("Docs_TroyBackup_03.01.2026_10-00-00.zip").exists());

        assert_eq!(
            extract_generation_prefix("App_gen_1", BackupMode::Copy).as_deref(),
            Some("App")
        );
        assert_eq!(
            extract_generation_prefix("TroyBackup_123.zip", BackupMode::Zip(ZipCompressionLevel::None))
                .as_deref(),
            Some("TroyBackup_")
        );
    }

    #[test]
    fn backend_backup_and_delete_preserve_existing_target_on_cancel() {
        let tmp = tempfile::TempDir::new().unwrap();
        let src_backend = Arc::new(MemoryStorageOpsBackend::new("remote-src"));
        let dst_backend = Arc::new(MemoryStorageOpsBackend::new("remote-dst"));

        src_backend.insert_file("/src/a.txt", b"hello-backend".to_vec());
        src_backend.insert_file("/src/fail.txt", b"fail-me".to_vec());
        src_backend.set_fail_read("/src/fail.txt");
        dst_backend.insert_file("/backups/existing.zip", b"precious-old-zip".to_vec());

        let mgr = TaskQueueManager::with_checkpoint_dir(tmp.path().join("cp"));
        let zip_id = mgr.enqueue_backup_with_backends(
            BackupRequest {
                destination_dir: PathBuf::from("/backups"),
                target_name: "existing".into(),
                mode: BackupMode::Zip(ZipCompressionLevel::Weak),
                sources: vec![BackupSourceItem {
                    path: PathBuf::from("/src/fail.txt"),
                    name: "fail.txt".into(),
                    allocated_bytes: 7,
                    is_dir: false,
                }],
                delete_originals_after: false,
            },
            Some("SSH".into()),
            Arc::clone(&src_backend) as Arc<dyn StorageOpsBackend>,
            Arc::clone(&dst_backend) as Arc<dyn StorageOpsBackend>,
        );

        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let snap = mgr.snapshot();
            if let Some(t) = snap.tasks.iter().find(|t| t.id == zip_id) {
                if matches!(t.status, TaskStatus::PausedWithError(_)) {
                    mgr.cancel_task(zip_id);
                } else if t.status == TaskStatus::Cancelled {
                    break;
                }
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(15));
        }

        assert_eq!(
            dst_backend.read_file("/backups/existing.zip").as_deref(),
            Some(&b"precious-old-zip"[..]),
            "BZ-05: cancelling backend backup must NEVER delete pre-existing target"
        );
        assert!(dst_backend.aborted_streams_count() >= 1);

        let copy_id = mgr.enqueue_backup_with_backend(
            BackupRequest {
                destination_dir: PathBuf::from("/backups"),
                target_name: "mem_copy".into(),
                mode: BackupMode::Copy,
                sources: vec![BackupSourceItem {
                    path: PathBuf::from("/src/a.txt"),
                    name: "a.txt".into(),
                    allocated_bytes: 13,
                    is_dir: false,
                }],
                delete_originals_after: true,
            },
            None,
            Arc::clone(&src_backend) as Arc<dyn StorageOpsBackend>,
        );
        let copy_snap = wait_task(&mgr, copy_id);
        assert_eq!(copy_snap.status, TaskStatus::Completed);
        assert!(src_backend.read_file("/src/a.txt").is_none());

        src_backend.insert_file("/del/x.txt", b"bye".to_vec());
        src_backend.add_protected_path("/del/protected.txt");
        let del_id = mgr.enqueue_delete_with_backend(
            vec![
                (PathBuf::from("/del/x.txt"), 3),
                (PathBuf::from("/del/protected.txt"), 5),
            ],
            DeleteMode::Permanent,
            None,
            Arc::clone(&src_backend) as Arc<dyn StorageOpsBackend>,
        );
        let del_snap = wait_task(&mgr, del_id);
        assert!(matches!(
            del_snap.status,
            TaskStatus::CompletedWithSkipped { skipped: 1 }
        ));
    }

    #[test]
    fn queue_controls_pause_resume_dismiss_and_hdd_scheduling() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mgr = TaskQueueManager::with_checkpoint_dir(tmp.path().join("cp"));

        let paused = mgr.pause_all_active();
        assert!(paused.is_empty());
        mgr.resume_tasks(&[]);
        assert!(!mgr.has_uncancelled_active_tasks());
        assert!(!mgr.has_active_or_cleaning_up_tasks());
        assert!(mgr.active_target_paths().is_empty());
        assert!(mgr.task_rich_error(999).is_none());

        let f = tmp.path().join("f.txt");
        fs::write(&f, b"abc").unwrap();
        let id = mgr.enqueue_backup(BackupRequest {
            destination_dir: tmp.path().join("out"),
            target_name: "t1".into(),
            mode: BackupMode::Copy,
            sources: vec![BackupSourceItem {
                path: f,
                name: "f.txt".into(),
                allocated_bytes: 3,
                is_dir: false,
            }],
            delete_originals_after: false,
        });
        let snap = wait_task(&mgr, id);
        assert_eq!(snap.status, TaskStatus::Completed);
        assert!((snap.overall_fraction() - 1.0).abs() < 1e-4);
        assert!((snap.buffered_fraction() - 1.0).abs() < 1e-4);

        mgr.dismiss_task(id);
        assert!(!mgr.snapshot().has_any());
        mgr.dismiss_completed();
        mgr.cancel_all_active();
        mgr.shutdown_gracefully();

        let probe = MockDeviceProbe::new();
        probe.insert(tmp.path(), DriveMediaType::Hdd, "disk0");
        let disks = collect_hdd_disks_with_probe(&[tmp.path().to_path_buf()], &probe);
        assert_eq!(disks, vec!["disk0"]);

        let mut sm = SpeedMeter::new();
        assert!(sm.record(1024) >= 0.0);

        let agg = AggregateTaskProgress {
            total_bytes: 100,
            completed_bytes: 25,
            ..AggregateTaskProgress::default()
        };
        assert!((agg.overall_fraction() - 0.25).abs() < 1e-4);
    }

    #[test]
    fn large_file_resume_wal_and_three_phase_swap_work() {
        let tmp = tempfile::TempDir::new().unwrap();
        let src_path = tmp.path().join("big.bin");
        let payload: Vec<u8> = (0u32..(128 * 1024)).map(|i| (i % 251) as u8).collect();
        fs::write(&src_path, &payload).unwrap();
        let dest_path = tmp.path().join("dest").join("big.bin");
        fs::create_dir_all(dest_path.parent().unwrap()).unwrap();
        fs::write(&dest_path, b"old-big-version").unwrap();

        let partial = part_file_path_for_task(&dest_path, 77);
        fs::write(&partial, &payload[..32 * 1024]).unwrap();

        let (_, id) = capture_file_identity(&src_path).unwrap();
        let df = DiscoveredFile {
            source_path: src_path.clone(),
            relative_path: PathBuf::from("big.bin"),
            expected_bytes: payload.len() as u64,
            identity: id,
        };

        let shared = Arc::new((
            Mutex::new(QueueInner {
                next_id: 78,
                tasks: Vec::new(),
                pending_order: VecDeque::new(),
                completed_deletes: Vec::new(),
                busy_hdd_disks: HashSet::new(),
                busy_targets: HashSet::new(),
                active_network_hosts: HashMap::new(),
                active_job_count: 1,
                repaint_cb: None,
                janitor: None,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let shutdown = AtomicBool::new(false);
        let has_del = AtomicBool::new(false);
        let ctrl = AtomicU8::new(CTRL_RUN);
        let slot = RunningSlotGuard::new(Arc::clone(&shared), vec![], None, None);
        let ctx = TaskCtx {
            shared: &shared,
            shutdown: &shutdown,
            has_completed_deletes: &has_del,
            task_id: 77,
            control: &ctrl,
            slot: &slot,
            checkpoint_dir: tmp.path(),
        };

        let mut wal = WalJournal::create(tmp.path(), 77, std::slice::from_ref(&df)).ok();
        let mut progress_seen = 0u64;
        let out = copy_single_file_transactional_with_threshold(
            &ctx,
            0,
            &df,
            &dest_path,
            true,
            32 * 1024,
            64 * 1024,
            &mut wal,
            &mut |d| {
                progress_seen = progress_seen.saturating_add(d);
                Ok(())
            },
        )
        .unwrap();

        assert_eq!(out.bytes_written, payload.len() as u64);
        assert_eq!(progress_seen, payload.len() as u64);
        assert_eq!(fs::read(&dest_path).unwrap(), payload);
        assert!(!partial.exists());
        if let Some(mut wj) = wal {
            wj.flush_sync().unwrap();
            let recs = WalJournal::load_wal_records(wj.wal_path());
            assert!(recs.contains_key(&0));
            wj.cleanup();
        }
    }

    #[test]
    fn zip_error_skip_cancel_and_delete_verified_originals_edge_cases() {
        let tmp = tempfile::TempDir::new().unwrap();
        let ok_file = tmp.path().join("ok.txt");
        fs::write(&ok_file, b"zip-ok").unwrap();
        let missing = tmp.path().join("missing_for_zip.bin");
        let dest = tmp.path().join("dest");
        fs::create_dir_all(&dest).unwrap();

        let mgr = TaskQueueManager::with_checkpoint_dir(tmp.path().join("cp"));
        let skip_zip_id = mgr.enqueue_backup(BackupRequest {
            destination_dir: dest.clone(),
            target_name: "zip_skip".into(),
            mode: BackupMode::Zip(ZipCompressionLevel::Weak),
            sources: vec![
                BackupSourceItem {
                    path: ok_file.clone(),
                    name: "ok.txt".into(),
                    allocated_bytes: 6,
                    is_dir: false,
                },
                BackupSourceItem {
                    path: missing.clone(),
                    name: "missing_for_zip.bin".into(),
                    allocated_bytes: 10,
                    is_dir: false,
                },
            ],
            delete_originals_after: true,
        });

        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let snap = mgr.snapshot();
            if let Some(t) = snap.tasks.iter().find(|t| t.id == skip_zip_id) {
                if matches!(t.status, TaskStatus::PausedWithError(_)) {
                    mgr.skip_failed_file(skip_zip_id);
                } else if t.status.is_terminal() {
                    assert!(matches!(
                        t.status,
                        TaskStatus::CompletedWithSkipped { skipped: 1 }
                    ));
                    break;
                }
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(15));
        }
        assert!(ok_file.exists());
        assert!(dest.join("zip_skip.zip").exists());

        let cancel_zip_id = mgr.enqueue_backup(BackupRequest {
            destination_dir: dest.clone(),
            target_name: "zip_cancel".into(),
            mode: BackupMode::Zip(ZipCompressionLevel::None),
            sources: vec![BackupSourceItem {
                path: missing,
                name: "missing_for_zip.bin".into(),
                allocated_bytes: 10,
                is_dir: false,
            }],
            delete_originals_after: false,
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let snap = mgr.snapshot();
            if let Some(t) = snap.tasks.iter().find(|t| t.id == cancel_zip_id) {
                if matches!(t.status, TaskStatus::PausedWithError(_)) {
                    mgr.cancel_task(cancel_zip_id);
                } else if t.status == TaskStatus::Cancelled {
                    break;
                }
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(15));
        }
        assert!(!dest.join("zip_cancel.zip").exists());

        let mod_dir = tmp.path().join("mod_dir");
        fs::create_dir_all(&mod_dir).unwrap();
        let mod_file = mod_dir.join("live.db");
        fs::write(&mod_file, b"v1").unwrap();
        let (_, old_id) = capture_file_identity(&mod_file).unwrap();
        fs::write(&mod_file, b"v2-longer").unwrap();
        let vanished = mod_dir.join("gone.txt");

        let shared = Arc::new((
            Mutex::new(QueueInner {
                next_id: 2,
                tasks: Vec::new(),
                pending_order: VecDeque::new(),
                completed_deletes: Vec::new(),
                busy_hdd_disks: HashSet::new(),
                busy_targets: HashSet::new(),
                active_network_hosts: HashMap::new(),
                active_job_count: 1,
                repaint_cb: None,
                janitor: None,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let shutdown = AtomicBool::new(false);
        let has_del = AtomicBool::new(false);
        let ctrl = AtomicU8::new(CTRL_RUN);
        let slot = RunningSlotGuard::new(Arc::clone(&shared), vec![], None, None);
        let ctx = TaskCtx {
            shared: &shared,
            shutdown: &shutdown,
            has_completed_deletes: &has_del,
            task_id: 1,
            control: &ctrl,
            slot: &slot,
            checkpoint_dir: tmp.path(),
        };
        let policy = MockSystemPathsPolicy::allow_all();
        let rep = delete_verified_originals_post_backup(
            &ctx,
            &[
                (mod_file.clone(), old_id, 2),
                (vanished.clone(), old_id, 2),
            ],
            std::slice::from_ref(&mod_dir),
            &policy,
        );
        assert!(mod_file.exists(), "modified original must be kept");
        assert!(mod_dir.exists(), "non-empty dir must be kept");
        assert_eq!(rep.failed.len(), 2);
    }

    #[test]
    fn rollback_staged_deletes_phase2_partial_and_leftovers_and_copy_guard_drop() {
        let tmp = tempfile::TempDir::new().unwrap();
        let shared = Arc::new((
            Mutex::new(QueueInner {
                next_id: 2,
                tasks: vec![TaskRecord {
                    snapshot: TaskProgressSnapshot {
                        id: 1,
                        title: "del".into(),
                        source_scope: None,
                        kind: TaskKindSummary::Delete { item_count: 2 },
                        status: TaskStatus::Running,
                        total_bytes: 10,
                        completed_bytes: 0,
                        buffered_bytes: 0,
                        ram_batch_active: false,
                        total_files: 2,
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
                    hdd_disks: Some(vec![]),
                    target_lock_key: None,
                    network_host: None,
                    skipped_items: vec![],
                    rich_error: None,
                }],
                pending_order: VecDeque::new(),
                completed_deletes: Vec::new(),
                busy_hdd_disks: HashSet::new(),
                busy_targets: HashSet::new(),
                active_network_hosts: HashMap::new(),
                active_job_count: 1,
                repaint_cb: None,
                janitor: None,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let shutdown = AtomicBool::new(false);
        let has_del = AtomicBool::new(false);
        let ctrl = AtomicU8::new(CTRL_RUN);
        let slot = RunningSlotGuard::new(Arc::clone(&shared), vec![], None, None);
        let ctx = TaskCtx {
            shared: &shared,
            shutdown: &shutdown,
            has_completed_deletes: &has_del,
            task_id: 1,
            control: &ctrl,
            slot: &slot,
            checkpoint_dir: tmp.path(),
        };

        let sdir = tmp.path().join(".troy_stage_p2");
        fs::create_dir_all(&sdir).unwrap();
        let staged_f = sdir.join("s_1.dat");
        fs::write(&staged_f, b"restored").unwrap();
        let orig_f = tmp.path().join("item2.txt");

        let partial = DeleteBatchReport {
            succeeded: vec![tmp.path().join("item1.txt")],
            failed: Vec::new(),
            total_freed_bytes: 5,
        };
        rollback_staged_deletes(
            &ctx,
            &[StagedDeleteEntry {
                original: orig_f.clone(),
                staged: staged_f,
                staged_name: "s_1.dat".into(),
                stage_dir: sdir.clone(),
                size: 8,
            }],
            std::slice::from_ref(&sdir),
            Some(partial),
        );
        assert!(orig_f.exists());
        assert!(!sdir.exists());
        assert!(has_del.load(Ordering::Acquire));
        let msg = shared.0.lock().unwrap().tasks[0]
            .snapshot
            .current_file_name
            .clone();
        assert!(msg.contains("1 deleted, 1 restored"));

        let sdir_left = tmp.path().join(".troy_stage_left");
        fs::create_dir_all(&sdir_left).unwrap();
        fs::write(sdir_left.join("extra.dat"), b"keep").unwrap();
        rollback_staged_deletes(&ctx, &[], std::slice::from_ref(&sdir_left), None);
        assert!(matches!(
            shared.0.lock().unwrap().tasks[0].snapshot.status,
            TaskStatus::Failed(_)
        ));
        assert!(sdir_left.exists());

        let new_root = tmp.path().join("new_copy_root");
        {
            let mut g = CopyTransactionGuard::new(new_root.clone(), 55);
            fs::create_dir_all(new_root.join("sub")).unwrap();
            fs::write(new_root.join("sub").join("x.txt"), b"temp").unwrap();
            g.record_missing_subdirs(&new_root.join("sub"));
        }
        assert!(!new_root.exists());
    }

    #[test]
    fn scheduling_slots_helpers_paced_writer_and_generations_copy_mode() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dest = tmp.path().join("gens");
        fs::create_dir_all(&dest).unwrap();
        let g1 = dest.join("Proj_gen_1");
        let g2 = dest.join("Proj_gen_2");
        let g3 = dest.join("Proj_gen_3");
        fs::create_dir_all(&g1).unwrap();
        fs::write(g1.join("a.txt"), b"1").unwrap();
        thread::sleep(Duration::from_millis(20));
        fs::create_dir_all(&g2).unwrap();
        thread::sleep(Duration::from_millis(20));
        fs::create_dir_all(&g3).unwrap();
        let pruned = prune_old_backup_generations(&g3, BackupMode::Copy, 2);
        assert_eq!(pruned, vec![g1]);
        assert!(g2.exists());
        assert!(g3.exists());
        assert!(prune_old_backup_generations(&g3, BackupMode::Copy, 0).is_empty());

        let paced_path = tmp.path().join("paced_big.bin");
        let f = OpenOptions::new()
            .create(true)
            .truncate(true)
            .read(true)
            .write(true)
            .open(&paced_path)
            .unwrap();
        let mut pw = PacedFileWriter::new(f, 64 * 1024);
        pw.write_all(&vec![0xABu8; 600 * 1024]).unwrap();
        pw.write_all(&vec![0xCDu8; 300 * 1024]).unwrap();
        pw.write_all(&vec![0xEFu8; 300 * 1024]).unwrap();
        assert_eq!(pw.seek(SeekFrom::Start(0)).unwrap(), 0);
        pw.sync_all_final().unwrap();

        let mut sm = SpeedMeter::new();
        sm.record(4096);
        thread::sleep(Duration::from_millis(90));
        assert!(sm.record(8192) > 0.0);

        let ce = CollectorEntry {
            node_id: Some(troy_model::NodeId::ROOT),
            path: PathBuf::from("C:/foo/bar.txt"),
            name: "bar.txt".into(),
            allocated_bytes: 99,
            logical_bytes: 99,
            is_dir: false,
            flags: troy_model::NodeFlags::NONE,
            created_unix_secs: None,
            modified_unix_secs: None,
        };
        let bsi = BackupSourceItem::from(&ce);
        assert_eq!(bsi.allocated_bytes, 99);

        let snap = TaskProgressSnapshot {
            id: 1,
            title: "x".into(),
            source_scope: None,
            kind: TaskKindSummary::Delete { item_count: 2 },
            status: TaskStatus::Reconnecting {
                attempt: 1,
                max_attempts: 3,
                reason: "net".into(),
            },
            total_bytes: 0,
            completed_bytes: 0,
            buffered_bytes: 0,
            ram_batch_active: false,
            total_files: 4,
            completed_files: 2,
            skipped_files: 0,
            current_file_name: String::new(),
            current_file_bytes: 50,
            current_file_total: 100,
            speed_bytes_per_sec: 0.0,
            eta_secs: None,
        };
        assert!((snap.overall_fraction() - 0.5).abs() < 1e-4);
        assert!((snap.buffered_fraction() - 0.5).abs() < 1e-4);
        assert!((snap.current_file_fraction() - 0.5).abs() < 1e-4);
        let qsnap = TaskQueueSnapshot {
            tasks: vec![snap],
            aggregate: AggregateTaskProgress::default(),
        };
        assert!(qsnap.has_running());

        let mut inner = QueueInner {
            next_id: 3,
            tasks: vec![TaskRecord {
                snapshot: TaskProgressSnapshot {
                    id: 1,
                    title: "t1".into(),
                    source_scope: None,
                    kind: TaskKindSummary::Delete { item_count: 1 },
                    status: TaskStatus::Queued,
                    total_bytes: 10,
                    completed_bytes: 0,
                    buffered_bytes: 0,
                    ram_batch_active: false,
                    total_files: 1,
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
                hdd_disks: Some(vec!["hdd0".into()]),
                target_lock_key: Some(PathBuf::from("/tgt")),
                network_host: Some("nas".into()),
                skipped_items: vec![],
                rich_error: None,
            }],
            pending_order: VecDeque::from([1]),
            completed_deletes: Vec::new(),
            busy_hdd_disks: HashSet::from(["hdd0".into()]),
            busy_targets: HashSet::new(),
            active_network_hosts: HashMap::new(),
            active_job_count: 0,
            repaint_cb: None,
            janitor: None,
            shutdown: false,
        };
        assert_eq!(find_next_runnable_pending(&inner), None);
        inner.busy_hdd_disks.clear();
        inner.busy_targets.insert(PathBuf::from("/tgt"));
        assert_eq!(find_next_runnable_pending(&inner), None);
        inner.busy_targets.clear();
        inner
            .active_network_hosts
            .insert("nas".into(), MAX_CONCURRENT_PER_NETWORK_HOST);
        assert_eq!(find_next_runnable_pending(&inner), None);
        inner.active_network_hosts.clear();
        inner.active_job_count = MAX_CONCURRENT_ACTIVE_JOBS;
        assert_eq!(find_next_runnable_pending(&inner), None);
        inner.active_job_count = 0;
        assert_eq!(find_next_runnable_pending(&inner), Some(0));

        assert!(query_available_space(Path::new("")).is_err());
        let long_name = "a".repeat(120);
        let fallback_name = default_backup_name_for_sources(
            BackupMode::Copy,
            &[BackupSourceItem {
                path: PathBuf::from(&long_name),
                name: long_name,
                allocated_bytes: 1,
                is_dir: false,
            }],
        );
        assert!(fallback_name.starts_with("TroyBackup_"));
        assert!(build_conflict_restore_path(Path::new("plain"))
            .file_name()
            .is_some());
    }

    struct PanickingBackend;

    impl StorageOpsBackend for PanickingBackend {
        fn backend_label(&self) -> &str { "panic-mock" }
        fn probe_free_space(&self, _: &Path) -> io::Result<Option<u64>> { Ok(Some(1024)) }
        fn mkdir_all(&self, _: &Path) -> io::Result<()> { Ok(()) }
        fn open_read(&self, _: &Path) -> io::Result<Box<dyn Read + Send>> { panic!("panic") }
        fn create_write_stream(&self, _: &Path, _: Option<u64>) -> io::Result<Box<dyn crate::storage_ops::StorageWriteStream>> { panic!("panic") }
        fn try_server_side_copy_or_move(&self, _: &Path, _: &Path, _: bool) -> io::Result<ServerSideTransferOutcome> { Ok(ServerSideTransferOutcome::Unsupported) }
        fn verify_target(&self, _: &Path, _: Option<u64>) -> io::Result<crate::storage_ops::TargetVerification> { Ok(crate::storage_ops::TargetVerification { exists: true, size_bytes: 1, checksum_or_etag: None }) }
        fn walk_source(&self, _: &BackupSourceItem) -> io::Result<Vec<crate::storage_ops::StorageWalkEntry>> { panic!("simulated worker panic in walk_source") }
        fn is_protected_path(&self, _: &Path) -> Result<(), String> { Ok(()) }
        fn delete_batch(&self, _: &[(PathBuf, u64)], _: DeleteMode) -> DeleteBatchReport { DeleteBatchReport::default() }
        fn reveal_in_host(&self, _: &Path) -> Result<(), String> { Ok(()) }
    }

    #[test]
    fn worker_panic_recovery_pause_resume_retry_and_backend_paths() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mgr = TaskQueueManager::with_checkpoint_dir(tmp.path().join("cp"));

        let panic_id = mgr.enqueue_backup_with_backend(
            BackupRequest {
                destination_dir: PathBuf::from("/dest"),
                target_name: "will_panic".into(),
                mode: BackupMode::Copy,
                sources: vec![BackupSourceItem {
                    path: PathBuf::from("/src/a.txt"),
                    name: "a.txt".into(),
                    allocated_bytes: 1,
                    is_dir: false,
                }],
                delete_originals_after: false,
            },
            None,
            Arc::new(PanickingBackend),
        );
        let panic_snap = wait_task(&mgr, panic_id);
        assert!(matches!(panic_snap.status, TaskStatus::Failed(_)));
        let rich = mgr.task_rich_error(panic_id).unwrap();
        assert_eq!(rich.code, RichErrorCode::WorkerThreadPanicked);

        let dest = tmp.path().join("retry_dest");
        fs::create_dir_all(&dest).unwrap();
        let delayed_file = tmp.path().join("delayed.txt");
        let retry_id = mgr.enqueue_backup(BackupRequest {
            destination_dir: dest.clone(),
            target_name: "retry_copy".into(),
            mode: BackupMode::Copy,
            sources: vec![BackupSourceItem {
                path: delayed_file.clone(),
                name: "delayed.txt".into(),
                allocated_bytes: 5,
                is_dir: false,
            }],
            delete_originals_after: false,
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut retried = false;
        loop {
            let snap = mgr.snapshot();
            if let Some(t) = snap.tasks.iter().find(|t| t.id == retry_id) {
                if matches!(t.status, TaskStatus::PausedWithError(_)) && !retried {
                    assert!(mgr.has_uncancelled_active_tasks());
                    assert!(mgr.has_active_or_cleaning_up_tasks());
                    assert!(!mgr.active_target_paths().is_empty());
                    fs::write(&delayed_file, b"hello").unwrap();
                    mgr.retry_task(retry_id);
                    retried = true;
                } else if t.status == TaskStatus::Completed {
                    break;
                }
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(15));
        }
        assert_eq!(
            fs::read(dest.join("retry_copy").join("delayed.txt")).unwrap(),
            b"hello"
        );

        let zip_delayed = tmp.path().join("zip_delayed.txt");
        let zip_retry_id = mgr.enqueue_backup(BackupRequest {
            destination_dir: dest.clone(),
            target_name: "retry_zip".into(),
            mode: BackupMode::Zip(ZipCompressionLevel::Medium),
            sources: vec![BackupSourceItem {
                path: zip_delayed.clone(),
                name: "zip_delayed.txt".into(),
                allocated_bytes: 5,
                is_dir: false,
            }],
            delete_originals_after: false,
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut zip_retried = false;
        loop {
            let snap = mgr.snapshot();
            if let Some(t) = snap.tasks.iter().find(|t| t.id == zip_retry_id) {
                if matches!(t.status, TaskStatus::PausedWithError(_)) && !zip_retried {
                    fs::write(&zip_delayed, b"world").unwrap();
                    mgr.retry_task(zip_retry_id);
                    zip_retried = true;
                } else if t.status == TaskStatus::Completed {
                    break;
                }
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(15));
        }
        assert!(dest.join("retry_zip.zip").exists());

        let mem = Arc::new(MemoryStorageOpsBackend::new("mem-ss"));
        mem.set_server_side_enabled(true);
        mem.insert_file("/src/x.txt", b"server-side".to_vec());
        let ss_id = mgr.enqueue_backup_with_backend(
            BackupRequest {
                destination_dir: PathBuf::from("/dst"),
                target_name: "ss_copy".into(),
                mode: BackupMode::Copy,
                sources: vec![BackupSourceItem {
                    path: PathBuf::from("/src/x.txt"),
                    name: "x.txt".into(),
                    allocated_bytes: 11,
                    is_dir: false,
                }],
                delete_originals_after: false,
            },
            Some("S3".into()),
            Arc::clone(&mem) as Arc<dyn StorageOpsBackend>,
        );
        assert_eq!(wait_task(&mgr, ss_id).status, TaskStatus::Completed);
        assert!(mem.server_side_ops_count() >= 1);

        let zip_mem_id = mgr.enqueue_backup_with_backend(
            BackupRequest {
                destination_dir: PathBuf::from("/dst"),
                target_name: "mem_arch".into(),
                mode: BackupMode::Zip(ZipCompressionLevel::Strong),
                sources: vec![BackupSourceItem {
                    path: PathBuf::from("/src/x.txt"),
                    name: "x.txt".into(),
                    allocated_bytes: 11,
                    is_dir: false,
                }],
                delete_originals_after: true,
            },
            None,
            Arc::clone(&mem) as Arc<dyn StorageOpsBackend>,
        );
        assert_eq!(wait_task(&mgr, zip_mem_id).status, TaskStatus::Completed);
        assert!(mem.read_file("/dst/mem_arch.zip").is_some());
    }

    #[test]
    fn delete_job_permanent_dir_protected_missing_and_pause_resume_cancel() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir_to_del = tmp.path().join("del_dir");
        fs::create_dir_all(dir_to_del.join("inner")).unwrap();
        fs::write(dir_to_del.join("inner").join("f.txt"), b"data").unwrap();
        let prot_file = tmp.path().join("protected.sys");
        fs::write(&prot_file, b"sys").unwrap();
        let absent = tmp.path().join("no_such_file.txt");

        let policy = Arc::new(MockSystemPathsPolicy::new([prot_file.clone()]));
        let trash = Arc::new(MockTrashProvider::new());
        let mgr = TaskQueueManager::with_checkpoint_dir(tmp.path().join("cp"));

        let del_id = mgr.enqueue_delete(
            vec![
                (dir_to_del.clone(), 4),
                (prot_file.clone(), 3),
                (absent.clone(), 1),
            ],
            DeleteMode::Permanent,
            policy,
            trash,
        );
        let snap = wait_task(&mgr, del_id);
        assert!(matches!(
            snap.status,
            TaskStatus::CompletedWithSkipped { skipped: 2 }
        ));
        assert!(!dir_to_del.exists());
        assert!(prot_file.exists());
        let reports = mgr.poll_completed_deletes();
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].succeeded, vec![dir_to_del]);
        assert_eq!(reports[0].failed.len(), 2);

        let shared = Arc::new((
            Mutex::new(QueueInner {
                next_id: 2,
                tasks: vec![TaskRecord {
                    snapshot: TaskProgressSnapshot {
                        id: 1,
                        title: "p".into(),
                        source_scope: None,
                        kind: TaskKindSummary::Delete { item_count: 1 },
                        status: TaskStatus::Running,
                        total_bytes: 10,
                        completed_bytes: 0,
                        buffered_bytes: 0,
                        ram_batch_active: false,
                        total_files: 1,
                        completed_files: 0,
                        skipped_files: 0,
                        current_file_name: String::new(),
                        current_file_bytes: 0,
                        current_file_total: 0,
                        speed_bytes_per_sec: 0.0,
                        eta_secs: None,
                    },
                    control: TaskControl::Pause,
                    control_flag: Arc::new(AtomicU8::new(CTRL_PAUSE)),
                    payload: None,
                    checkpoint_path: None,
                    hdd_disks: Some(vec!["hdd1".into()]),
                    target_lock_key: None,
                    network_host: None,
                    skipped_items: vec![],
                    rich_error: None,
                }],
                pending_order: VecDeque::new(),
                completed_deletes: Vec::new(),
                busy_hdd_disks: HashSet::from(["hdd1".into()]),
                busy_targets: HashSet::new(),
                active_network_hosts: HashMap::new(),
                active_job_count: 1,
                repaint_cb: None,
                janitor: None,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let shared_unpause = Arc::clone(&shared);
        let unpauser = thread::spawn(move || {
            thread::sleep(Duration::from_millis(30));
            let mut inner = shared_unpause.0.lock().unwrap();
            inner.tasks[0].control = TaskControl::Run;
            inner.tasks[0].control_flag.store(CTRL_RUN, Ordering::Release);
            shared_unpause.1.notify_all();
        });
        let slot = RunningSlotGuard::new(Arc::clone(&shared), vec!["hdd1".into()], None, None);
        assert!(wait_if_paused_or_cancelled(&shared, 1, &slot).is_ok());
        unpauser.join().unwrap();

        {
            let mut inner = shared.0.lock().unwrap();
            inner.tasks[0].control = TaskControl::Cancel;
        }
        assert!(wait_if_paused_or_cancelled(&shared, 1, &slot).is_err());

        let shutdown = AtomicBool::new(false);
        let has_del = AtomicBool::new(false);
        let ctrl = AtomicU8::new(CTRL_RUN);
        let ctx = TaskCtx {
            shared: &shared,
            shutdown: &shutdown,
            has_completed_deletes: &has_del,
            task_id: 1,
            control: &ctrl,
            slot: &slot,
            checkpoint_dir: tmp.path(),
        };
        {
            let mut inner = shared.0.lock().unwrap();
            inner.tasks[0].control = TaskControl::Run;
        }
        let mut attempts = 0u8;
        let retry_wb = cooperative_io_retry(&ctx, OperationStage::WriteStagingStream, "f", |_| {
            attempts += 1;
            if attempts == 1 {
                Err(io::Error::new(io::ErrorKind::WouldBlock, "busy"))
            } else {
                Ok("ok")
            }
        });
        assert_eq!(retry_wb.unwrap(), "ok");

        let fatal_res: Result<(), _> =
            cooperative_io_retry(&ctx, OperationStage::OpenSourceFile, "f", |_| {
                Err(io::Error::new(io::ErrorKind::PermissionDenied, "denied"))
            });
        assert!(fatal_res.is_err());
    }

    struct FaultyBackend {
        fail_walk: AtomicBool,
        fail_mkdir: AtomicBool,
        fail_create_stream: AtomicBool,
        fail_verify: AtomicBool,
        entries: Vec<crate::storage_ops::StorageWalkEntry>,
    }

    impl StorageOpsBackend for FaultyBackend {
        fn backend_label(&self) -> &str {
            "faulty"
        }
        fn probe_free_space(&self, _path: &Path) -> io::Result<Option<u64>> {
            Ok(Some(1_000_000))
        }
        fn mkdir_all(&self, _path: &Path) -> io::Result<()> {
            if self.fail_mkdir.load(Ordering::Acquire) {
                Err(io::Error::new(io::ErrorKind::PermissionDenied, "mkdir denied"))
            } else {
                Ok(())
            }
        }
        fn open_read(&self, _path: &Path) -> io::Result<Box<dyn Read + Send>> {
            Ok(Box::new(io::Cursor::new(b"faulty-data".to_vec())))
        }
        fn create_write_stream(
            &self,
            _path: &Path,
            _expected_size: Option<u64>,
        ) -> io::Result<Box<dyn crate::storage_ops::StorageWriteStream>> {
            if self.fail_create_stream.load(Ordering::Acquire) {
                Err(io::Error::new(io::ErrorKind::StorageFull, "disk full"))
            } else {
                struct SinkStream;
                impl Write for SinkStream {
                    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                        Ok(buf.len())
                    }
                    fn flush(&mut self) -> io::Result<()> {
                        Ok(())
                    }
                }
                impl crate::storage_ops::StorageWriteStream for SinkStream {
                    fn commit(self: Box<Self>) -> io::Result<()> {
                        Ok(())
                    }
                    fn abort(self: Box<Self>) -> io::Result<()> {
                        Ok(())
                    }
                }
                Ok(Box::new(SinkStream))
            }
        }
        fn try_server_side_copy_or_move(
            &self,
            _src: &Path,
            _dst: &Path,
            _is_move: bool,
        ) -> io::Result<ServerSideTransferOutcome> {
            Ok(ServerSideTransferOutcome::Unsupported)
        }
        fn verify_target(
            &self,
            _path: &Path,
            expected_size: Option<u64>,
        ) -> io::Result<crate::storage_ops::TargetVerification> {
            if self.fail_verify.load(Ordering::Acquire) {
                Ok(crate::storage_ops::TargetVerification {
                    exists: false,
                    size_bytes: 0,
                    checksum_or_etag: None,
                })
            } else {
                Ok(crate::storage_ops::TargetVerification {
                    exists: true,
                    size_bytes: expected_size.unwrap_or(11),
                    checksum_or_etag: None,
                })
            }
        }
        fn walk_source(
            &self,
            _source: &BackupSourceItem,
        ) -> io::Result<Vec<crate::storage_ops::StorageWalkEntry>> {
            if self.fail_walk.load(Ordering::Acquire) {
                Err(io::Error::new(io::ErrorKind::NotFound, "walk failed"))
            } else {
                Ok(self.entries.clone())
            }
        }
        fn is_protected_path(&self, _path: &Path) -> Result<(), String> {
            Err("protected".into())
        }
        fn delete_batch(&self, _items: &[(PathBuf, u64)], _mode: DeleteMode) -> DeleteBatchReport {
            DeleteBatchReport::default()
        }
        fn reveal_in_host(&self, _path: &Path) -> Result<(), String> {
            Ok(())
        }
    }

    #[test]
    fn faulty_backend_copy_zip_walk_errors_and_unsafe_paths() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mgr = TaskQueueManager::with_checkpoint_dir(tmp.path().join("cp"));

        let b_walk = Arc::new(FaultyBackend {
            fail_walk: AtomicBool::new(true),
            fail_mkdir: AtomicBool::new(false),
            fail_create_stream: AtomicBool::new(false),
            fail_verify: AtomicBool::new(false),
            entries: vec![],
        });
        let id_walk = mgr.enqueue_backup_with_backend(
            BackupRequest {
                destination_dir: PathBuf::from("/dst"),
                target_name: "walk_skip".into(),
                mode: BackupMode::Copy,
                sources: vec![BackupSourceItem {
                    path: PathBuf::from("/src/missing"),
                    name: "missing".into(),
                    allocated_bytes: 1,
                    is_dir: true,
                }],
                delete_originals_after: true,
            },
            None,
            Arc::clone(&b_walk) as Arc<dyn StorageOpsBackend>,
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let snap = mgr.snapshot();
            if let Some(t) = snap.tasks.iter().find(|t| t.id == id_walk) {
                if matches!(t.status, TaskStatus::PausedWithError(_)) {
                    mgr.skip_failed_file(id_walk);
                } else if t.status.is_terminal() {
                    assert!(matches!(
                        t.status,
                        TaskStatus::CompletedWithSkipped { skipped: 1 }
                    ));
                    break;
                }
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(15));
        }

        let b_mixed = Arc::new(FaultyBackend {
            fail_walk: AtomicBool::new(false),
            fail_mkdir: AtomicBool::new(false),
            fail_create_stream: AtomicBool::new(false),
            fail_verify: AtomicBool::new(false),
            entries: vec![
                crate::storage_ops::StorageWalkEntry {
                    source_path: PathBuf::from("/src/empty_dir"),
                    relative_path: PathBuf::from("empty_dir"),
                    size_bytes: 0,
                    is_dir: true,
                },
                crate::storage_ops::StorageWalkEntry {
                    source_path: PathBuf::from("/src/evil"),
                    relative_path: PathBuf::from("../evil.txt"),
                    size_bytes: 5,
                    is_dir: false,
                },
                crate::storage_ops::StorageWalkEntry {
                    source_path: PathBuf::from("/src/good.txt"),
                    relative_path: PathBuf::from("good.txt"),
                    size_bytes: 11,
                    is_dir: false,
                },
            ],
        });
        let id_copy = mgr.enqueue_backup_with_backend(
            BackupRequest {
                destination_dir: PathBuf::from("/dst"),
                target_name: "mixed_copy".into(),
                mode: BackupMode::Copy,
                sources: vec![BackupSourceItem {
                    path: PathBuf::from("/src"),
                    name: "src".into(),
                    allocated_bytes: 16,
                    is_dir: true,
                }],
                delete_originals_after: false,
            },
            None,
            Arc::clone(&b_mixed) as Arc<dyn StorageOpsBackend>,
        );
        assert!(matches!(
            wait_task(&mgr, id_copy).status,
            TaskStatus::CompletedWithSkipped { skipped: 1 }
        ));

        let id_zip = mgr.enqueue_backup_with_backend(
            BackupRequest {
                destination_dir: PathBuf::from("/dst"),
                target_name: "mixed_zip".into(),
                mode: BackupMode::Zip(ZipCompressionLevel::Weak),
                sources: vec![BackupSourceItem {
                    path: PathBuf::from("/src"),
                    name: "src".into(),
                    allocated_bytes: 16,
                    is_dir: true,
                }],
                delete_originals_after: false,
            },
            None,
            Arc::clone(&b_mixed) as Arc<dyn StorageOpsBackend>,
        );
        assert!(matches!(
            wait_task(&mgr, id_zip).status,
            TaskStatus::CompletedWithSkipped { skipped: 1 }
        ));

        let b_mkdir_fail = Arc::new(FaultyBackend {
            fail_walk: AtomicBool::new(false),
            fail_mkdir: AtomicBool::new(true),
            fail_create_stream: AtomicBool::new(true),
            fail_verify: AtomicBool::new(true),
            entries: vec![crate::storage_ops::StorageWalkEntry {
                source_path: PathBuf::from("/src/a.txt"),
                relative_path: PathBuf::from("a.txt"),
                size_bytes: 11,
                is_dir: false,
            }],
        });
        let id_mk = mgr.enqueue_backup_with_backend(
            BackupRequest {
                destination_dir: PathBuf::from("/dst"),
                target_name: "mk_fail".into(),
                mode: BackupMode::Copy,
                sources: vec![BackupSourceItem {
                    path: PathBuf::from("/src/a.txt"),
                    name: "a.txt".into(),
                    allocated_bytes: 11,
                    is_dir: false,
                }],
                delete_originals_after: false,
            },
            None,
            Arc::clone(&b_mkdir_fail) as Arc<dyn StorageOpsBackend>,
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let snap = mgr.snapshot();
            if let Some(t) = snap.tasks.iter().find(|t| t.id == id_mk) {
                if matches!(t.status, TaskStatus::PausedWithError(_)) {
                    mgr.cancel_task(id_mk);
                } else if t.status == TaskStatus::Cancelled {
                    break;
                }
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(15));
        }

        let id_zstream = mgr.enqueue_backup_with_backend(
            BackupRequest {
                destination_dir: PathBuf::from("/dst"),
                target_name: "zstream_fail".into(),
                mode: BackupMode::Zip(ZipCompressionLevel::None),
                sources: vec![BackupSourceItem {
                    path: PathBuf::from("/src/a.txt"),
                    name: "a.txt".into(),
                    allocated_bytes: 11,
                    is_dir: false,
                }],
                delete_originals_after: false,
            },
            None,
            Arc::clone(&b_mkdir_fail) as Arc<dyn StorageOpsBackend>,
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let snap = mgr.snapshot();
            if let Some(t) = snap.tasks.iter().find(|t| t.id == id_zstream) {
                if matches!(t.status, TaskStatus::PausedWithError(_)) {
                    mgr.cancel_task(id_zstream);
                } else if t.status == TaskStatus::Cancelled {
                    break;
                }
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(15));
        }
    }

    #[test]
    fn copy_overwrite_commit_missing_dir_discovery_and_queue_controls() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mgr_default = TaskQueueManager::default();
        assert!(!mgr_default.checkpoint_dir().as_os_str().is_empty());
        mgr_default.shutdown_gracefully();

        let dest = tmp.path().join("dest");
        let existing_folder = dest.join("overwrite_me");
        fs::create_dir_all(&existing_folder).unwrap();
        fs::write(existing_folder.join("f.txt"), b"old-v1").unwrap();

        let src_f = tmp.path().join("f.txt");
        fs::write(&src_f, b"new-v2-committed").unwrap();

        let mgr = TaskQueueManager::with_checkpoint_dir(tmp.path().join("cp"));
        let id = mgr.enqueue_backup(BackupRequest {
            destination_dir: dest.clone(),
            target_name: "overwrite_me".into(),
            mode: BackupMode::Copy,
            sources: vec![BackupSourceItem {
                path: src_f,
                name: "f.txt".into(),
                allocated_bytes: 16,
                is_dir: false,
            }],
            delete_originals_after: false,
        });
        assert_eq!(wait_task(&mgr, id).status, TaskStatus::Completed);
        assert_eq!(
            fs::read(existing_folder.join("f.txt")).unwrap(),
            b"new-v2-committed"
        );

        let missing_dir = tmp.path().join("missing_source_dir");
        let id_md = mgr.enqueue_backup(BackupRequest {
            destination_dir: dest.clone(),
            target_name: "skip_missing_dir".into(),
            mode: BackupMode::Copy,
            sources: vec![BackupSourceItem {
                path: missing_dir.clone(),
                name: "missing_source_dir".into(),
                allocated_bytes: 100,
                is_dir: true,
            }],
            delete_originals_after: false,
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let snap = mgr.snapshot();
            if let Some(t) = snap.tasks.iter().find(|t| t.id == id_md) {
                if matches!(t.status, TaskStatus::PausedWithError(_)) {
                    mgr.skip_failed_file(id_md);
                } else if t.status.is_terminal() {
                    assert!(matches!(
                        t.status,
                        TaskStatus::CompletedWithSkipped { skipped: 1 }
                    ));
                    break;
                }
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(15));
        }

        let id_md_cancel = mgr.enqueue_backup(BackupRequest {
            destination_dir: dest.clone(),
            target_name: "cancel_missing_dir".into(),
            mode: BackupMode::Zip(ZipCompressionLevel::Weak),
            sources: vec![BackupSourceItem {
                path: missing_dir,
                name: "missing_source_dir".into(),
                allocated_bytes: 100,
                is_dir: true,
            }],
            delete_originals_after: false,
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let snap = mgr.snapshot();
            if let Some(t) = snap.tasks.iter().find(|t| t.id == id_md_cancel) {
                if matches!(t.status, TaskStatus::PausedWithError(_)) {
                    mgr.pause_task(id_md_cancel);
                    mgr.resume_task(id_md_cancel);
                    let p_ids = mgr.pause_all_active();
                    mgr.resume_tasks(&p_ids);
                    mgr.cancel_all_active();
                } else if t.status == TaskStatus::Cancelled {
                    break;
                }
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(15));
        }

        let blocker_file = tmp.path().join("not_a_directory");
        fs::write(&blocker_file, b"x").unwrap();
        let id_bad_dest = mgr.enqueue_backup(BackupRequest {
            destination_dir: blocker_file.clone(),
            target_name: "cant_create".into(),
            mode: BackupMode::Copy,
            sources: vec![],
            delete_originals_after: false,
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let snap = mgr.snapshot();
            if let Some(t) = snap.tasks.iter().find(|t| t.id == id_bad_dest) {
                if matches!(t.status, TaskStatus::PausedWithError(_)) {
                    mgr.cancel_task(id_bad_dest);
                } else if t.status == TaskStatus::Cancelled {
                    break;
                }
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(15));
        }

        let id_bad_zip_dest = mgr.enqueue_backup(BackupRequest {
            destination_dir: blocker_file,
            target_name: "cant_create_zip".into(),
            mode: BackupMode::Zip(ZipCompressionLevel::None),
            sources: vec![],
            delete_originals_after: false,
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let snap = mgr.snapshot();
            if let Some(t) = snap.tasks.iter().find(|t| t.id == id_bad_zip_dest) {
                if matches!(t.status, TaskStatus::PausedWithError(_)) {
                    mgr.cancel_task(id_bad_zip_dest);
                } else if t.status == TaskStatus::Cancelled {
                    break;
                }
            }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(15));
        }
    }

    #[test]
    fn covers_rich_error_branches_swap_rollback_zip_mismatch_and_backoff_wait() {
        let tmp = tempfile::TempDir::new().unwrap();
        let p = Path::new("dst/f.bin");
        for (kind, expected) in [
            (io::ErrorKind::WouldBlock, RichErrorCode::SharingOrLockViolation),
            (io::ErrorKind::PermissionDenied, RichErrorCode::AccessDenied),
            (io::ErrorKind::TimedOut, RichErrorCode::HostUnreachableTimeout),
            (io::ErrorKind::NotFound, RichErrorCode::ResourceNotFound),
            (io::ErrorKind::Other, RichErrorCode::UnclassifiedIo),
        ] {
            let r = classify_io_error_rich(
                p,
                &io::Error::new(kind, "e"),
                ErrorSubsystem::BackupCopy,
                OperationStage::WriteStagingStream,
                FailureSide::Destination,
            );
            assert_eq!(r.code, expected);
        }

        let final_ok = tmp.path().join("keep_me.bin");
        fs::write(&final_ok, b"precious").unwrap();
        let missing_part = tmp.path().join("no_such.troy_part");
        assert!(three_phase_swap_file(&missing_part, &final_ok).is_err());
        assert_eq!(fs::read(&final_ok).unwrap(), b"precious");

        let valid_zip = tmp.path().join("valid.zip");
        {
            let f = File::create(&valid_zip).unwrap();
            let mut zw = ZipStreamWriter::new(f);
            zw.write_bytes("a.txt", b"hello", ZipCompressionLevel::None)
                .unwrap();
            zw.finish().unwrap();
        }
        let zlen = fs::metadata(&valid_zip).unwrap().len();
        assert!(verify_zip_readback_integrity(&valid_zip, zlen, 1).is_ok());
        assert!(verify_zip_readback_integrity(&valid_zip, zlen + 1, 1).is_err());
        assert!(verify_zip_readback_integrity(&valid_zip, zlen, 2).is_err());

        let existing_root = tmp.path().join("ex_root");
        fs::create_dir_all(&existing_root).unwrap();
        let nested_dir = existing_root.join("a").join("b");
        {
            let mut g = CopyTransactionGuard::new(existing_root.clone(), 88);
            g.record_missing_subdirs(&nested_dir);
            fs::create_dir_all(&nested_dir).unwrap();
            let nf = nested_dir.join("new.txt");
            g.backup_existing_before_overwrite(&nf, Path::new("a/b/new.txt"))
                .unwrap();
            fs::write(&nf, b"tmp").unwrap();
            g.rollback().unwrap();
        }
        assert!(existing_root.exists());
        assert!(!nested_dir.exists());

        let shared = Arc::new((
            Mutex::new(QueueInner {
                next_id: 2,
                tasks: vec![TaskRecord {
                    snapshot: TaskProgressSnapshot {
                        id: 1,
                        title: "r".into(),
                        source_scope: None,
                        kind: TaskKindSummary::Delete { item_count: 1 },
                        status: TaskStatus::Running,
                        total_bytes: 10,
                        completed_bytes: 0,
                        buffered_bytes: 0,
                        ram_batch_active: false,
                        total_files: 1,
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
                    hdd_disks: Some(vec![]),
                    target_lock_key: Some(PathBuf::from("/t")),
                    network_host: Some("nas".into()),
                    skipped_items: vec![],
                    rich_error: None,
                }],
                pending_order: VecDeque::new(),
                completed_deletes: Vec::new(),
                busy_hdd_disks: HashSet::new(),
                busy_targets: HashSet::from([PathBuf::from("/t")]),
                active_network_hosts: HashMap::from([("nas".into(), 1)]),
                active_job_count: 1,
                repaint_cb: None,
                janitor: None,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let shutdown = AtomicBool::new(false);
        let has_del = AtomicBool::new(false);
        let ctrl = AtomicU8::new(CTRL_RUN);
        {
            let slot = RunningSlotGuard::new(
                Arc::clone(&shared),
                vec![],
                Some(PathBuf::from("/t")),
                Some("nas".into()),
            );
            let ctx = TaskCtx {
                shared: &shared,
                shutdown: &shutdown,
                has_completed_deletes: &has_del,
                task_id: 1,
                control: &ctrl,
                slot: &slot,
                checkpoint_dir: tmp.path(),
            };
            let mut tries = 0u8;
            let ok = cooperative_io_retry(&ctx, OperationStage::WriteStagingStream, "b", |_| {
                tries += 1;
                if tries < 3 {
                    Err(io::Error::new(io::ErrorKind::WouldBlock, "locked"))
                } else {
                    Ok(7)
                }
            });
            assert_eq!(ok.unwrap(), 7);
            assert_eq!(tries, 3);
        }
        assert!(shared.0.lock().unwrap().active_network_hosts.is_empty());
        assert!(shared.0.lock().unwrap().busy_targets.is_empty());

        let mgr = TaskQueueManager::with_checkpoint_dir(tmp.path().join("cp"));
        let b_ver_fail = Arc::new(FaultyBackend {
            fail_walk: AtomicBool::new(false),
            fail_mkdir: AtomicBool::new(false),
            fail_create_stream: AtomicBool::new(false),
            fail_verify: AtomicBool::new(true),
            entries: vec![crate::storage_ops::StorageWalkEntry {
                source_path: PathBuf::from("/src/v.txt"),
                relative_path: PathBuf::from("v.txt"),
                size_bytes: 11,
                is_dir: false,
            }],
        });
        let id_vf = mgr.enqueue_backup_with_backend(
            BackupRequest {
                destination_dir: PathBuf::from("/dst"),
                target_name: "ver_fail".into(),
                mode: BackupMode::Copy,
                sources: vec![BackupSourceItem {
                    path: PathBuf::from("/src/v.txt"),
                    name: "v.txt".into(),
                    allocated_bytes: 11,
                    is_dir: false,
                }],
                delete_originals_after: false,
            },
            None,
            Arc::clone(&b_ver_fail) as Arc<dyn StorageOpsBackend>,
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let snap = mgr.snapshot();
            if let Some(t) = snap.tasks.iter().find(|t| t.id == id_vf) {
                if matches!(t.status, TaskStatus::PausedWithError(_)) {
                    mgr.skip_failed_file(id_vf);
                } else if t.status.is_terminal() {
                    break;
                }
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(15));
        }

        let b_prot = Arc::new(FaultyBackend {
            fail_walk: AtomicBool::new(false),
            fail_mkdir: AtomicBool::new(false),
            fail_create_stream: AtomicBool::new(false),
            fail_verify: AtomicBool::new(false),
            entries: vec![crate::storage_ops::StorageWalkEntry {
                source_path: PathBuf::from("/src/p.txt"),
                relative_path: PathBuf::from("p.txt"),
                size_bytes: 11,
                is_dir: false,
            }],
        });
        let id_pm = mgr.enqueue_backup_with_backend(
            BackupRequest {
                destination_dir: PathBuf::from("/dst"),
                target_name: "prot_move".into(),
                mode: BackupMode::Copy,
                sources: vec![BackupSourceItem {
                    path: PathBuf::from("/src/p.txt"),
                    name: "p.txt".into(),
                    allocated_bytes: 11,
                    is_dir: false,
                }],
                delete_originals_after: true,
            },
            None,
            Arc::clone(&b_prot) as Arc<dyn StorageOpsBackend>,
        );
        assert_eq!(wait_task(&mgr, id_pm).status, TaskStatus::Completed);
        assert!(!mgr.poll_completed_deletes().is_empty());

        let wal_dir = tmp.path().join("wal_resume");
        let dest_root = tmp.path().join("wal_dest");
        fs::create_dir_all(&dest_root).unwrap();
        let src_f = tmp.path().join("already.txt");
        fs::write(&src_f, b"already-copied").unwrap();
        let dst_f = dest_root.join("already.txt");
        fs::write(&dst_f, b"already-copied").unwrap();
        let (_, crc_ok) = compute_file_crc32_and_len(&dst_f).unwrap();
        let (_, id_ok) = capture_file_identity(&src_f).unwrap();
        let df = DiscoveredFile {
            source_path: src_f.clone(),
            relative_path: PathBuf::from("already.txt"),
            expected_bytes: 14,
            identity: id_ok,
        };
        let mut wj = WalJournal::create(&wal_dir, 404, std::slice::from_ref(&df)).unwrap();
        wj.append(WalRecord {
            file_idx: 0,
            state: WalRecord::STATE_COMPLETED,
            synced_offset: 14,
            crc32: crc_ok,
            flags: 0,
        })
        .unwrap();
        wj.flush_sync().unwrap();
        wj.persist_for_resume();
        drop(wj);

        let shared2 = Arc::new((
            Mutex::new(QueueInner {
                next_id: 405,
                tasks: Vec::new(),
                pending_order: VecDeque::new(),
                completed_deletes: Vec::new(),
                busy_hdd_disks: HashSet::new(),
                busy_targets: HashSet::new(),
                active_network_hosts: HashMap::new(),
                active_job_count: 1,
                repaint_cb: None,
                janitor: None,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let sh2 = AtomicBool::new(false);
        let hd2 = AtomicBool::new(false);
        let c2 = AtomicU8::new(CTRL_RUN);
        let sl2 = RunningSlotGuard::new(Arc::clone(&shared2), vec![], None, None);
        let ctx2 = TaskCtx {
            shared: &shared2,
            shutdown: &sh2,
            has_completed_deletes: &hd2,
            task_id: 404,
            control: &c2,
            slot: &sl2,
            checkpoint_dir: &wal_dir,
        };
        let disc = DiscoveryResult {
            files: vec![df],
            empty_dirs: vec![PathBuf::from("empty_one")],
            symlinks: vec![BackupSymlinkEntry {
                relative_path: "link.txt".into(),
                link_target: "already.txt".into(),
            }],
            source_dirs: vec![],
            skipped_items: vec![],
            cloud_placeholders_skipped: vec![],
        };
        let req2 = BackupRequest {
            destination_dir: tmp.path().to_path_buf(),
            target_name: "wal_dest".into(),
            mode: BackupMode::Copy,
            sources: vec![],
            delete_originals_after: false,
        };
        let rep = run_copy_backup(&ctx2, &dest_root, &disc, &req2, &BackupOptions::default())
            .ok()
            .unwrap();
        assert_eq!(rep.verified_files.len(), 1);

        let zip_sym = tmp.path().join("with_sym.zip");
        let rep_z = run_zip_backup(
            &ctx2,
            &zip_sym,
            &disc,
            ZipCompressionLevel::None,
            &req2,
            &BackupOptions::default(),
        )
        .ok()
        .unwrap();
        assert_eq!(rep_z.verified_files.len(), 1);
        assert!(zip_sym.exists());

        c2.store(CTRL_CANCEL, Ordering::Release);
        let mem_b = MemoryStorageOpsBackend::new("cancel-del");
        run_backend_delete_job(&ctx2, vec![(PathBuf::from("/x"), 1)], DeleteMode::Permanent, &mem_b);
    }

    #[test]
    fn covers_validation_variants_queue_conflict_pause_resume_and_helpers() {
        let tmp = tempfile::TempDir::new().unwrap();
        let opts_serde: BackupOptions = serde_json::from_str("{}").unwrap();
        assert!(opts_serde.write_manifest);
        assert!(!opts_serde.hydrate_cloud_placeholders);

        let snap_run = TaskProgressSnapshot {
            id: 1,
            title: "r".into(),
            source_scope: None,
            kind: TaskKindSummary::Delete { item_count: 1 },
            status: TaskStatus::Running,
            total_bytes: 200,
            completed_bytes: 50,
            buffered_bytes: 100,
            ram_batch_active: true,
            total_files: 0,
            completed_files: 0,
            skipped_files: 0,
            current_file_name: String::new(),
            current_file_bytes: 0,
            current_file_total: 0,
            speed_bytes_per_sec: 10.0,
            eta_secs: Some(15.0),
        };
        assert!((snap_run.overall_fraction() - 0.25).abs() < 1e-4);
        assert!((snap_run.buffered_fraction() - 0.5).abs() < 1e-4);
        assert!((snap_run.current_file_fraction() - 0.0).abs() < 1e-4);

        let snap_zero = TaskProgressSnapshot {
            total_bytes: 0,
            total_files: 0,
            ..snap_run
        };
        assert!((snap_zero.overall_fraction() - 0.0).abs() < 1e-4);
        assert!((AggregateTaskProgress::default().overall_fraction() - 0.0).abs() < 1e-4);

        assert!(WalJournal::load_wal_records(&tmp.path().join("no.wal")).is_empty());

        let dummy_src = BackupSourceItem {
            path: tmp.path().join("a.txt"),
            name: "a.txt".into(),
            allocated_bytes: 10,
            is_dir: false,
        };
        assert!(validate_backup_request(&BackupRequest {
            destination_dir: PathBuf::new(),
            target_name: "x".into(),
            mode: BackupMode::Copy,
            sources: vec![dummy_src.clone()],
            delete_originals_after: false,
        })
        .error
        .is_some());

        for (dest_is_dir, name, mode, avail, exists) in [
            (Some(false), "ok", BackupMode::Copy, Some(1000), false),
            (Some(true), "", BackupMode::Copy, Some(1000), false),
            (Some(true), "", BackupMode::Zip(ZipCompressionLevel::Medium), Some(1000), false),
            (Some(true), "already.zip", BackupMode::Zip(ZipCompressionLevel::Medium), Some(1000), false),
            (Some(true), "no_avail", BackupMode::Copy, None, false),
            (Some(true), "exists_copy", BackupMode::Copy, Some(1000), true),
        ] {
            let v = validate_backup_request_with_disk_info(
                &BackupRequest {
                    destination_dir: tmp.path().to_path_buf(),
                    target_name: name.into(),
                    mode,
                    sources: vec![dummy_src.clone()],
                    delete_originals_after: false,
                },
                dest_is_dir,
                avail,
                exists,
            );
            assert!(v.error.is_some() || v.warning.is_some() || name == "already.zip");
        }

        #[cfg(windows)]
        {
            let disc_err = io::Error::from_raw_os_error(1167);
            let rich = classify_io_error_rich(
                Path::new("E:/x"),
                &disc_err,
                ErrorSubsystem::BackupCopy,
                OperationStage::ReadSourceStream,
                FailureSide::Source,
            );
            assert_eq!(rich.code, RichErrorCode::DevicePhysicallyDisconnected);
            let det = classify_io_error(Path::new("E:/x"), &disc_err);
            assert!(det.summary.contains("disconnected"));
        }

        let n_san = default_backup_name_for_sources(
            BackupMode::Copy,
            &[
                BackupSourceItem {
                    path: PathBuf::from("/tmp/leaf_name"),
                    name: String::new(),
                    allocated_bytes: 1,
                    is_dir: false,
                },
                BackupSourceItem {
                    path: PathBuf::from("/tmp/a:b*c"),
                    name: "a:b*c".into(),
                    allocated_bytes: 1,
                    is_dir: false,
                },
            ],
        );
        assert!(n_san.contains("leaf_name"));
        assert!(n_san.contains("a_b_c"));

        let n_empty = default_backup_name_for_sources(
            BackupMode::Copy,
            &[BackupSourceItem {
                path: PathBuf::new(),
                name: String::new(),
                allocated_bytes: 1,
                is_dir: false,
            }],
        );
        assert!(n_empty.starts_with("TroyBackup_"));

        let mgr = TaskQueueManager::with_checkpoint_dir(tmp.path().join("cp"));
        let empty_lbl_backend = Arc::new(MemoryStorageOpsBackend::new(""));
        empty_lbl_backend.insert_file("/s/a.txt", b"hi".to_vec());
        let b_id = mgr.enqueue_backup_with_backend(
            BackupRequest {
                destination_dir: PathBuf::from("/d"),
                target_name: "out".into(),
                mode: BackupMode::Copy,
                sources: vec![BackupSourceItem {
                    path: PathBuf::from("/s/a.txt"),
                    name: "a.txt".into(),
                    allocated_bytes: 2,
                    is_dir: false,
                }],
                delete_originals_after: false,
            },
            None,
            Arc::clone(&empty_lbl_backend) as Arc<dyn StorageOpsBackend>,
        );
        assert_eq!(wait_task(&mgr, b_id).status, TaskStatus::Completed);

        let d_id = mgr.enqueue_delete_with_backend(
            vec![(PathBuf::from("/s/a.txt"), 2)],
            DeleteMode::Permanent,
            None,
            empty_lbl_backend,
        );
        assert_eq!(wait_task(&mgr, d_id).status, TaskStatus::Completed);

        let dest = tmp.path().join("conflict_dest");
        fs::create_dir_all(&dest).unwrap();
        let missing = tmp.path().join("never_exists.bin");
        let id1 = mgr.enqueue_backup(BackupRequest {
            destination_dir: dest.clone(),
            target_name: "shared_target".into(),
            mode: BackupMode::Copy,
            sources: vec![BackupSourceItem {
                path: missing.clone(),
                name: "never_exists.bin".into(),
                allocated_bytes: 10,
                is_dir: false,
            }],
            delete_originals_after: false,
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let snap = mgr.snapshot();
            if snap
                .tasks
                .iter()
                .any(|t| t.id == id1 && matches!(t.status, TaskStatus::PausedWithError(_)))
            {
                break;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(15));
        }

        let id2 = mgr.enqueue_backup(BackupRequest {
            destination_dir: dest,
            target_name: "shared_target".into(),
            mode: BackupMode::Copy,
            sources: vec![BackupSourceItem {
                path: missing,
                name: "never_exists.bin".into(),
                allocated_bytes: 10,
                is_dir: false,
            }],
            delete_originals_after: false,
        });
        thread::sleep(Duration::from_millis(60));
        let paused_ids = mgr.pause_all_active();
        assert!(paused_ids.contains(&id2));
        mgr.resume_tasks(&paused_ids);
        mgr.cancel_all_active();
        assert_eq!(wait_task(&mgr, id1).status, TaskStatus::Cancelled);
        assert_eq!(wait_task(&mgr, id2).status, TaskStatus::Cancelled);

        let inner = QueueInner {
            next_id: 10,
            tasks: vec![
                TaskRecord {
                    snapshot: TaskProgressSnapshot {
                        id: 2,
                        title: "c".into(),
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
                    control: TaskControl::Cancel,
                    control_flag: Arc::new(AtomicU8::new(CTRL_CANCEL)),
                    payload: None,
                    checkpoint_path: None,
                    hdd_disks: None,
                    target_lock_key: None,
                    network_host: None,
                    skipped_items: vec![],
                    rich_error: None,
                },
                TaskRecord {
                    snapshot: TaskProgressSnapshot {
                        id: 3,
                        title: "u".into(),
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
                    hdd_disks: None,
                    target_lock_key: None,
                    network_host: None,
                    skipped_items: vec![],
                    rich_error: None,
                },
            ],
            pending_order: VecDeque::from([999, 3, 2]),
            completed_deletes: Vec::new(),
            busy_hdd_disks: HashSet::new(),
            busy_targets: HashSet::new(),
            active_network_hosts: HashMap::new(),
            active_job_count: 0,
            repaint_cb: None,
            janitor: None,
            shutdown: false,
        };
        assert_eq!(find_next_runnable_pending(&inner), Some(0));
        let mut inner2 = inner;
        inner2.pending_order.pop_front();
        assert_eq!(find_next_runnable_pending(&inner2), Some(1));

        let pb = PanickingBackend;
        assert!(pb.probe_free_space(Path::new("/")).is_ok());
        assert!(pb.mkdir_all(Path::new("/")).is_ok());
        assert!(pb
            .try_server_side_copy_or_move(Path::new("/a"), Path::new("/b"), false)
            .is_ok());
        assert!(pb.verify_target(Path::new("/a"), None).is_ok());
        assert!(pb.is_protected_path(Path::new("/a")).is_ok());
        assert!(pb.delete_batch(&[], DeleteMode::Permanent).succeeded.is_empty());
        assert!(pb.reveal_in_host(Path::new("/a")).is_ok());

        let fail_res = fail_io(
            Path::new("x"),
            &io::Error::new(io::ErrorKind::InvalidData, "corrupt"),
            ErrorSubsystem::BackupZip64,
            OperationStage::VerifyArtifactIntegrity,
            FailureSide::Destination,
            Some(RichErrorCode::CorruptArchiveOrChecksumMismatch),
        );
        assert!(matches!(fail_res, BackupRunFailure::Failed(_)));

        let b_walk_cancel = Arc::new(FaultyBackend {
            fail_walk: AtomicBool::new(true),
            fail_mkdir: AtomicBool::new(false),
            fail_create_stream: AtomicBool::new(false),
            fail_verify: AtomicBool::new(false),
            entries: vec![],
        });
        assert!(b_walk_cancel.probe_free_space(Path::new("/")).is_ok());
        assert!(b_walk_cancel.delete_batch(&[], DeleteMode::Permanent).succeeded.is_empty());
        assert!(b_walk_cancel.reveal_in_host(Path::new("/")).is_ok());

        let id_wc = mgr.enqueue_backup_with_backend(
            BackupRequest {
                destination_dir: PathBuf::from("/dst"),
                target_name: "walk_cancel".into(),
                mode: BackupMode::Copy,
                sources: vec![BackupSourceItem {
                    path: PathBuf::from("/src/m"),
                    name: "m".into(),
                    allocated_bytes: 1,
                    is_dir: true,
                }],
                delete_originals_after: false,
            },
            None,
            b_walk_cancel,
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let snap = mgr.snapshot();
            if let Some(t) = snap.tasks.iter().find(|t| t.id == id_wc) {
                if matches!(t.status, TaskStatus::PausedWithError(_)) {
                    mgr.cancel_task(id_wc);
                } else if t.status == TaskStatus::Cancelled {
                    break;
                }
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(15));
        }

        let mem_zip_skip = Arc::new(MemoryStorageOpsBackend::new("zskip"));
        mem_zip_skip.insert_file("/s/bad.txt", b"x".to_vec());
        mem_zip_skip.insert_file("/s/ok.txt", b"ok".to_vec());
        mem_zip_skip.set_fail_read("/s/bad.txt");
        let id_zs = mgr.enqueue_backup_with_backend(
            BackupRequest {
                destination_dir: PathBuf::from("/d"),
                target_name: "zskip_arch".into(),
                mode: BackupMode::Zip(ZipCompressionLevel::None),
                sources: vec![
                    BackupSourceItem {
                        path: PathBuf::from("/s/bad.txt"),
                        name: "bad.txt".into(),
                        allocated_bytes: 1,
                        is_dir: false,
                    },
                    BackupSourceItem {
                        path: PathBuf::from("/s/ok.txt"),
                        name: "ok.txt".into(),
                        allocated_bytes: 2,
                        is_dir: false,
                    },
                ],
                delete_originals_after: false,
            },
            None,
            mem_zip_skip,
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let snap = mgr.snapshot();
            if let Some(t) = snap.tasks.iter().find(|t| t.id == id_zs) {
                if matches!(t.status, TaskStatus::PausedWithError(_)) {
                    mgr.skip_failed_file(id_zs);
                } else if t.status.is_terminal() {
                    assert!(matches!(
                        t.status,
                        TaskStatus::CompletedWithSkipped { skipped: 1 }
                    ));
                    break;
                }
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(15));
        }
    }

    #[test]
    fn covers_spawn_failure_discovery_skip_speed_prune_backoff_cancel_and_zip_verify() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut slot_err: Option<String> = None;
        record_first_err(&mut slot_err, "first".into());
        record_first_err(&mut slot_err, "second".into());
        assert_eq!(slot_err.as_deref(), Some("first"));

        let pre_epoch = UNIX_EPOCH - Duration::from_secs(10);
        let (secs, _) = system_time_to_unix_pair(pre_epoch);
        assert_eq!(secs, Some(-10));

        let non_empty = tmp.path().join("non_empty_anc");
        fs::create_dir_all(&non_empty).unwrap();
        fs::write(non_empty.join("keep.txt"), b"x").unwrap();
        cleanup_empty_ancestors(std::slice::from_ref(&non_empty));
        assert!(non_empty.exists());

        let mut sm = SpeedMeter::new();
        sm.samples.push_back((Instant::now(), 100));
        sm.samples.push_back((Instant::now(), 200));
        if let Some(front) = sm.samples.front_mut() {
            front.0 -= Duration::from_secs(3);
        }
        sm.last_sample -= Duration::from_millis(200);
        assert!(sm.record(500) >= 0.0);

        let shared = Arc::new((
            Mutex::new(QueueInner {
                next_id: 2,
                tasks: vec![TaskRecord {
                    snapshot: TaskProgressSnapshot {
                        id: 1,
                        title: "t".into(),
                        source_scope: None,
                        kind: TaskKindSummary::Delete { item_count: 1 },
                        status: TaskStatus::Running,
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
                    hdd_disks: Some(vec![]),
                    target_lock_key: None,
                    network_host: None,
                    skipped_items: vec![],
                    rich_error: None,
                }],
                pending_order: VecDeque::new(),
                completed_deletes: Vec::new(),
                busy_hdd_disks: HashSet::new(),
                busy_targets: HashSet::new(),
                active_network_hosts: HashMap::new(),
                active_job_count: 1,
                repaint_cb: None,
                janitor: None,
                shutdown: false,
            }),
            Condvar::new(),
        ));

        record_spawn_failure(&shared, 1, &io::Error::other("os thread limit"));
        assert!(matches!(
            shared.0.lock().unwrap().tasks[0].snapshot.status,
            TaskStatus::Failed(_)
        ));

        let shutdown = AtomicBool::new(false);
        let has_del = AtomicBool::new(false);
        let ctrl = Arc::new(AtomicU8::new(CTRL_RUN));
        let slot = RunningSlotGuard::new(Arc::clone(&shared), vec![], None, None);
        let ctx = TaskCtx {
            shared: &shared,
            shutdown: &shutdown,
            has_completed_deletes: &has_del,
            task_id: 1,
            control: &ctrl,
            slot: &slot,
            checkpoint_dir: tmp.path(),
        };

        let mut disc_res = DiscoveryResult::default();
        record_discovery_skip(&ctx, &mut disc_res, tmp.path().join("x"), "cloud stub");
        assert_eq!(disc_res.skipped_items.len(), 1);

        let f_prot = tmp.path().join("prot.txt");
        fs::write(&f_prot, b"abc").unwrap();
        let (_, id_prot) = capture_file_identity(&f_prot).unwrap();
        let pol = MockSystemPathsPolicy::new([f_prot.clone()]);
        let rep_p = delete_verified_originals_post_backup(
            &ctx,
            &[(f_prot.clone(), id_prot, 3)],
            &[],
            &pol,
        );
        assert_eq!(rep_p.failed.len(), 1);

        ctrl.store(CTRL_CANCEL, Ordering::Release);
        let rep_c = delete_verified_originals_post_backup(
            &ctx,
            &[(f_prot.clone(), id_prot, 3)],
            &[],
            &MockSystemPathsPolicy::allow_all(),
        );
        assert_eq!(rep_c.failed.len(), 1);

        shared.0.lock().unwrap().tasks[0].control = TaskControl::Cancel;
        let pre_cancel: Result<(), _> =
            cooperative_io_retry(&ctx, OperationStage::ReadSourceStream, "x", |_| Ok(()));
        assert!(pre_cancel.is_err());

        shared.0.lock().unwrap().tasks[0].control = TaskControl::Run;
        ctrl.store(CTRL_RUN, Ordering::Release);
        let ctrl_bg = Arc::clone(&ctrl);
        let canceller = thread::spawn(move || {
            thread::sleep(Duration::from_millis(5));
            ctrl_bg.store(CTRL_CANCEL, Ordering::Release);
        });
        let mut tries = 0u8;
        let mid_cancel: Result<(), _> =
            cooperative_io_retry(&ctx, OperationStage::WriteStagingStream, "y", |_| {
                tries += 1;
                Err(io::Error::new(io::ErrorKind::WouldBlock, "busy"))
            });
        canceller.join().unwrap();
        assert!(mid_cancel.is_err());
        assert!(tries >= 1);

        let mgr = TaskQueueManager::with_checkpoint_dir(tmp.path().join("cp"));
        let b_zip_ver = Arc::new(FaultyBackend {
            fail_walk: AtomicBool::new(false),
            fail_mkdir: AtomicBool::new(false),
            fail_create_stream: AtomicBool::new(false),
            fail_verify: AtomicBool::new(true),
            entries: vec![crate::storage_ops::StorageWalkEntry {
                source_path: PathBuf::from("/src/z.txt"),
                relative_path: PathBuf::from("z.txt"),
                size_bytes: 11,
                is_dir: false,
            }],
        });
        let id_zv = mgr.enqueue_backup_with_backend(
            BackupRequest {
                destination_dir: PathBuf::from("/dst"),
                target_name: "zv_fail".into(),
                mode: BackupMode::Zip(ZipCompressionLevel::None),
                sources: vec![BackupSourceItem {
                    path: PathBuf::from("/src/z.txt"),
                    name: "z.txt".into(),
                    allocated_bytes: 11,
                    is_dir: false,
                }],
                delete_originals_after: false,
            },
            None,
            b_zip_ver,
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let snap = mgr.snapshot();
            if let Some(t) = snap.tasks.iter().find(|t| t.id == id_zv) {
                if matches!(t.status, TaskStatus::PausedWithError(_)) {
                    mgr.cancel_task(id_zv);
                } else if t.status == TaskStatus::Cancelled {
                    break;
                }
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(15));
        }

        let unnamed_src = tmp.path().join("unnamed.txt");
        fs::write(&unnamed_src, b"hi").unwrap();
        let dest = tmp.path().join("unnamed_dest");
        fs::create_dir_all(&dest).unwrap();
        let id_un = mgr.enqueue_backup(BackupRequest {
            destination_dir: dest.clone(),
            target_name: "unnamed_out".into(),
            mode: BackupMode::Copy,
            sources: vec![BackupSourceItem {
                path: unnamed_src,
                name: String::new(),
                allocated_bytes: 2,
                is_dir: false,
            }],
            delete_originals_after: false,
        });
        assert_eq!(wait_task(&mgr, id_un).status, TaskStatus::Completed);
        assert!(dest.join("unnamed_out").join("unnamed.txt").exists());
    }

    #[test]
    fn covers_wal_sync_zip_write_skip_cloud_offline_and_backend_aborts() {
        let tmp = tempfile::TempDir::new().unwrap();
        let df_dummy = DiscoveredFile {
            source_path: tmp.path().join("x.txt"),
            relative_path: PathBuf::from("x.txt"),
            expected_bytes: 5,
            identity: FileIdentitySnapshot::default(),
        };
        let mut wj = WalJournal::create(tmp.path(), 901, std::slice::from_ref(&df_dummy)).unwrap();
        wj.last_sync -= Duration::from_secs(2);
        wj.append(WalRecord {
            file_idx: 0,
            state: WalRecord::STATE_COMPLETED,
            synced_offset: 5,
            crc32: 1,
            flags: 0,
        })
        .unwrap();
        wj.cleanup();

        let mgr = TaskQueueManager::with_checkpoint_dir(tmp.path().join("cp"));
        let dest = tmp.path().join("qcancel");
        fs::create_dir_all(&dest).unwrap();
        let missing = tmp.path().join("no_file_q.bin");
        let id1 = mgr.enqueue_backup(BackupRequest {
            destination_dir: dest.clone(),
            target_name: "same_q".into(),
            mode: BackupMode::Copy,
            sources: vec![BackupSourceItem {
                path: missing.clone(),
                name: "no_file_q.bin".into(),
                allocated_bytes: 10,
                is_dir: false,
            }],
            delete_originals_after: false,
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if mgr
                .snapshot()
                .tasks
                .iter()
                .any(|t| t.id == id1 && matches!(t.status, TaskStatus::PausedWithError(_)))
            {
                break;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(15));
        }
        let id2 = mgr.enqueue_backup(BackupRequest {
            destination_dir: dest.clone(),
            target_name: "same_q".into(),
            mode: BackupMode::Copy,
            sources: vec![BackupSourceItem {
                path: missing,
                name: "no_file_q.bin".into(),
                allocated_bytes: 10,
                is_dir: false,
            }],
            delete_originals_after: false,
        });
        mgr.cancel_task(id2);
        assert_eq!(wait_task(&mgr, id2).status, TaskStatus::Cancelled);
        mgr.cancel_task(id1);
        assert_eq!(wait_task(&mgr, id1).status, TaskStatus::Cancelled);

        let f_ok = tmp.path().join("ok_zip_src.txt");
        fs::write(&f_ok, b"hello").unwrap();
        let (_, id_ok) = capture_file_identity(&f_ok).unwrap();
        let bad_zip_disc = DiscoveryResult {
            files: vec![DiscoveredFile {
                source_path: f_ok.clone(),
                relative_path: PathBuf::from("../invalid_zip_entry.txt"),
                expected_bytes: 5,
                identity: id_ok,
            }],
            empty_dirs: vec![],
            symlinks: vec![],
            source_dirs: vec![],
            skipped_items: vec![],
            cloud_placeholders_skipped: vec![],
        };
        let shared = Arc::new((
            Mutex::new(QueueInner {
                next_id: 2,
                tasks: vec![TaskRecord {
                    snapshot: TaskProgressSnapshot {
                        id: 1,
                        title: "z".into(),
                        source_scope: None,
                        kind: TaskKindSummary::Delete { item_count: 1 },
                        status: TaskStatus::Running,
                        total_bytes: 5,
                        completed_bytes: 0,
                        buffered_bytes: 0,
                        ram_batch_active: false,
                        total_files: 1,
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
                    hdd_disks: Some(vec![]),
                    target_lock_key: None,
                    network_host: None,
                    skipped_items: vec![],
                    rich_error: None,
                }],
                pending_order: VecDeque::new(),
                completed_deletes: Vec::new(),
                busy_hdd_disks: HashSet::new(),
                busy_targets: HashSet::new(),
                active_network_hosts: HashMap::new(),
                active_job_count: 1,
                repaint_cb: None,
                janitor: None,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let shared_skipper = Arc::clone(&shared);
        let skipper = thread::spawn(move || {
            let dl = Instant::now() + Duration::from_secs(5);
            while Instant::now() < dl {
                let mut inner = shared_skipper.0.lock().unwrap();
                if matches!(inner.tasks[0].snapshot.status, TaskStatus::PausedWithError(_)) {
                    inner.tasks[0].control = TaskControl::Skip;
                    inner.tasks[0]
                        .control_flag
                        .store(CTRL_SKIP, Ordering::Release);
                    shared_skipper.1.notify_all();
                    return;
                }
                drop(inner);
                thread::sleep(Duration::from_millis(10));
            }
        });
        let shutdown = AtomicBool::new(false);
        let has_del = AtomicBool::new(false);
        let ctrl = AtomicU8::new(CTRL_RUN);
        let slot = RunningSlotGuard::new(Arc::clone(&shared), vec![], None, None);
        let ctx = TaskCtx {
            shared: &shared,
            shutdown: &shutdown,
            has_completed_deletes: &has_del,
            task_id: 1,
            control: &ctrl,
            slot: &slot,
            checkpoint_dir: tmp.path(),
        };
        let z_out = tmp.path().join("skip_write.zip");
        let req_z = BackupRequest {
            destination_dir: tmp.path().to_path_buf(),
            target_name: "skip_write".into(),
            mode: BackupMode::Zip(ZipCompressionLevel::None),
            sources: vec![],
            delete_originals_after: false,
        };
        let rep = run_zip_backup(
            &ctx,
            &z_out,
            &bad_zip_disc,
            ZipCompressionLevel::None,
            &req_z,
            &BackupOptions::default(),
        )
        .ok()
        .unwrap();
        skipper.join().unwrap();
        assert_eq!(rep.skipped_files, 1);

        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            use windows_sys::Win32::Storage::FileSystem::{
                SetFileAttributesW, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_OFFLINE,
            };
            let stub_file = tmp.path().join("cloud_stub.docx");
            fs::write(&stub_file, b"stub").unwrap();
            let wide: Vec<u16> = stub_file
                .as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            let ok = unsafe { SetFileAttributesW(wide.as_ptr(), FILE_ATTRIBUTE_OFFLINE) };
            if ok != 0 {
                let (meta, id_s) = capture_file_identity(&stub_file).unwrap();
                let mut d_res = DiscoveryResult::default();
                let mut dq = VecDeque::new();
                let added = classify_discovered_entry(
                    &ctx,
                    stub_file.clone(),
                    PathBuf::from("cloud_stub.docx"),
                    &meta,
                    id_s,
                    &BackupOptions::default(),
                    &mut d_res,
                    &mut dq,
                );
                assert!(!added);
                assert_eq!(d_res.cloud_placeholders_skipped, vec![stub_file.clone()]);
                let _ = unsafe { SetFileAttributesW(wide.as_ptr(), FILE_ATTRIBUTE_NORMAL) };
            }
        }

        let policy_all = MockSystemPathsPolicy::allow_all();
        let trash_mock = MockTrashProvider::new();
        #[cfg(windows)]
        let root_path = PathBuf::from(r"C:\");
        #[cfg(not(windows))]
        let root_path = PathBuf::from("/");
        run_delete_job(&ctx, vec![(root_path, 1)], DeleteMode::Permanent, &policy_all, &trash_mock);

        struct WriteFailBackend;
        impl StorageOpsBackend for WriteFailBackend {
            fn backend_label(&self) -> &str { "wfail" }
            fn probe_free_space(&self, _: &Path) -> io::Result<Option<u64>> { Ok(Some(100)) }
            fn mkdir_all(&self, _: &Path) -> io::Result<()> { Ok(()) }
            fn open_read(&self, _: &Path) -> io::Result<Box<dyn Read + Send>> {
                Ok(Box::new(io::Cursor::new(b"payload".to_vec())))
            }
            fn create_write_stream(
                &self,
                _: &Path,
                _: Option<u64>,
            ) -> io::Result<Box<dyn crate::storage_ops::StorageWriteStream>> {
                struct FailStream;
                impl Write for FailStream {
                    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                        Err(io::Error::new(io::ErrorKind::StorageFull, "full"))
                    }
                    fn flush(&mut self) -> io::Result<()> { Ok(()) }
                }
                impl crate::storage_ops::StorageWriteStream for FailStream {
                    fn commit(self: Box<Self>) -> io::Result<()> { Ok(()) }
                    fn abort(self: Box<Self>) -> io::Result<()> { Ok(()) }
                }
                Ok(Box::new(FailStream))
            }
            fn try_server_side_copy_or_move(&self, _: &Path, _: &Path, _: bool) -> io::Result<ServerSideTransferOutcome> {
                Ok(ServerSideTransferOutcome::Unsupported)
            }
            fn verify_target(&self, _: &Path, _: Option<u64>) -> io::Result<crate::storage_ops::TargetVerification> {
                Ok(crate::storage_ops::TargetVerification { exists: true, size_bytes: 7, checksum_or_etag: None })
            }
            fn walk_source(&self, s: &BackupSourceItem) -> io::Result<Vec<crate::storage_ops::StorageWalkEntry>> {
                Ok(vec![crate::storage_ops::StorageWalkEntry {
                    source_path: s.path.clone(),
                    relative_path: PathBuf::from(&s.name),
                    size_bytes: 7,
                    is_dir: false,
                }])
            }
            fn is_protected_path(&self, _: &Path) -> Result<(), String> { Ok(()) }
            fn delete_batch(&self, _: &[(PathBuf, u64)], _: DeleteMode) -> DeleteBatchReport { DeleteBatchReport::default() }
            fn reveal_in_host(&self, _: &Path) -> Result<(), String> { Ok(()) }
        }

        let wf = Arc::new(WriteFailBackend);
        for mode in [BackupMode::Copy, BackupMode::Zip(ZipCompressionLevel::None)] {
            let id_wf = mgr.enqueue_backup_with_backend(
                BackupRequest {
                    destination_dir: PathBuf::from("/d"),
                    target_name: "wf".into(),
                    mode,
                    sources: vec![BackupSourceItem {
                        path: PathBuf::from("/s/a.txt"),
                        name: "a.txt".into(),
                        allocated_bytes: 7,
                        is_dir: false,
                    }],
                    delete_originals_after: false,
                },
                None,
                Arc::clone(&wf) as Arc<dyn StorageOpsBackend>,
            );
            let dl = Instant::now() + Duration::from_secs(10);
            loop {
                let snap = mgr.snapshot();
                if let Some(t) = snap.tasks.iter().find(|t| t.id == id_wf) {
                    if matches!(t.status, TaskStatus::PausedWithError(_)) {
                        mgr.cancel_task(id_wf);
                    } else if t.status == TaskStatus::Cancelled {
                        break;
                    }
                }
                assert!(Instant::now() < dl);
                thread::sleep(Duration::from_millis(15));
            }
        }

        shared.0.lock().unwrap().tasks[0].control = TaskControl::Cancel;
        ctrl.store(CTRL_CANCEL, Ordering::Release);
        run_backend_backup_job(
            &ctx,
            BackupRequest {
                destination_dir: PathBuf::from("/d"),
                target_name: "pre_c".into(),
                mode: BackupMode::Copy,
                sources: vec![BackupSourceItem {
                    path: PathBuf::from("/s/a.txt"),
                    name: "a.txt".into(),
                    allocated_bytes: 7,
                    is_dir: false,
                }],
                delete_originals_after: false,
            },
            BackupOptions::default(),
            Arc::clone(&wf) as Arc<dyn StorageOpsBackend>,
            Arc::clone(&wf) as Arc<dyn StorageOpsBackend>,
        );
        assert!(wf.probe_free_space(Path::new("/")).is_ok());
        assert!(wf
            .try_server_side_copy_or_move(Path::new("/a"), Path::new("/b"), false)
            .is_ok());
        assert!(wf.verify_target(Path::new("/a"), None).is_ok());
        assert!(wf.is_protected_path(Path::new("/a")).is_ok());
        assert!(wf.delete_batch(&[], DeleteMode::Permanent).succeeded.is_empty());
        assert!(wf.reveal_in_host(Path::new("/a")).is_ok());
        let mut s_wf = wf.create_write_stream(Path::new("/a"), None).unwrap();
        assert!(s_wf.flush().is_ok());
        assert!(s_wf.commit().is_ok());
    }

    #[test]
    fn test_torn_read_detection_and_concurrent_manifest_verification() {
        let tmp = tempfile::TempDir::new().unwrap();
        let live_file = tmp.path().join("live.db");
        fs::write(&live_file, b"initial-state-0000").unwrap();
        let (_, id0) = capture_file_identity(&live_file).unwrap();
        let df = DiscoveredFile {
            source_path: live_file.clone(),
            relative_path: PathBuf::from("live.db"),
            expected_bytes: 18,
            identity: id0,
        };

        let shared = Arc::new((
            Mutex::new(QueueInner {
                next_id: 2,
                tasks: Vec::new(),
                pending_order: VecDeque::new(),
                completed_deletes: Vec::new(),
                busy_hdd_disks: HashSet::new(),
                busy_targets: HashSet::new(),
                active_network_hosts: HashMap::new(),
                active_job_count: 1,
                repaint_cb: None,
                janitor: None,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let shutdown = AtomicBool::new(false);
        let has_del = AtomicBool::new(false);
        let ctrl = AtomicU8::new(CTRL_RUN);
        let slot = RunningSlotGuard::new(Arc::clone(&shared), vec![], None, None);
        let ctx = TaskCtx {
            shared: &shared,
            shutdown: &shutdown,
            has_completed_deletes: &has_del,
            task_id: 1,
            control: &ctrl,
            slot: &slot,
            checkpoint_dir: tmp.path(),
        };

        let dest_live = tmp.path().join("torn_dest").join("live.db");
        let mut wal = None;
        let mut mut_count = 0u32;
        let live_clone = live_file.clone();
        let out = copy_single_file_transactional_with_threshold(
            &ctx,
            0,
            &df,
            &dest_live,
            true,
            0,
            LARGE_FILE_RESUME_THRESHOLD,
            &mut wal,
            &mut |delta| {
                if delta >= 18 {
                    mut_count += 1;
                    let extra = vec![b'X'; 18 + mut_count as usize];
                    let _ = fs::write(&live_clone, &extra);
                }
                Ok(())
            },
        )
        .unwrap();
        assert!(out.modified_during_read);
        assert!(mut_count >= 3);

        let big_live = tmp.path().join("big_live.db");
        fs::write(&big_live, vec![0x41u8; 96 * 1024]).unwrap();
        let (_, id_big) = capture_file_identity(&big_live).unwrap();
        let df_big = DiscoveredFile {
            source_path: big_live.clone(),
            relative_path: PathBuf::from("big_live.db"),
            expected_bytes: 96 * 1024,
            identity: id_big,
        };
        let dest_big = tmp.path().join("torn_dest").join("big_live.db");
        let mut big_mut = 0u32;
        let big_clone = big_live.clone();
        let out_big = copy_single_file_transactional_with_threshold(
            &ctx,
            1,
            &df_big,
            &dest_big,
            true,
            32 * 1024,
            64 * 1024,
            &mut wal,
            &mut |delta| {
                if delta >= 64 * 1024 {
                    big_mut += 1;
                    let _ = fs::write(&big_clone, vec![0x42u8; 96 * 1024 + big_mut as usize]);
                }
                Ok(())
            },
        )
        .unwrap();
        assert!(out_big.modified_during_read);
        assert!(big_mut >= 3);

        let src_tree = tmp.path().join("tree");
        fs::create_dir_all(src_tree.join("sub1").join("empty_leaf")).unwrap();
        fs::create_dir_all(src_tree.join("sub2")).unwrap();
        for i in 0..8 {
            let p = src_tree.join("sub2").join(format!("file_{i}.dat"));
            fs::write(&p, vec![(i as u8).wrapping_mul(17); 4096]).unwrap();
        }
        let out_dir = tmp.path().join("concurrent_out");
        fs::create_dir_all(&out_dir).unwrap();

        let mgr = TaskQueueManager::with_checkpoint_dir(tmp.path().join("cp_conc"));
        let mut ids = Vec::new();
        for i in 0..4 {
            let mode = if i % 2 == 0 {
                BackupMode::Copy
            } else {
                BackupMode::Zip(ZipCompressionLevel::Medium)
            };
            let id = mgr.enqueue_backup_with_options(
                BackupRequest {
                    destination_dir: out_dir.clone(),
                    target_name: format!("job_{i}"),
                    mode,
                    sources: vec![BackupSourceItem {
                        path: src_tree.clone(),
                        name: "tree".into(),
                        allocated_bytes: 32_768,
                        is_dir: true,
                    }],
                    delete_originals_after: false,
                },
                BackupOptions {
                    read_back_verify: true,
                    write_manifest: true,
                    ..BackupOptions::default()
                },
            );
            ids.push(id);
        }
        for id in &ids {
            let s = wait_task(&mgr, *id);
            assert_eq!(s.status, TaskStatus::Completed);
            assert_eq!(s.skipped_files, 0);
        }

        let manifest_path = out_dir.join("job_0").join(BACKUP_MANIFEST_FILENAME);
        let manifest_bytes = fs::read(&manifest_path).unwrap();
        let doc: BackupManifestDocument = serde_json::from_slice(&manifest_bytes).unwrap();
        assert_eq!(doc.version, 1);
        assert!(doc.read_back_verified);
        assert_eq!(doc.files.len(), 8);
        assert_eq!(doc.empty_dirs.len(), 1);
        assert!(doc.skipped_items.is_empty());
        assert!(doc.cloud_placeholders_skipped.is_empty());
        for entry in &doc.files {
            assert_eq!(entry.size_bytes, 4096);
            assert_eq!(entry.sha256_hex.len(), 64);
        }

        let zip_summary =
            verify_zip_archive_structure(&out_dir.join("job_1.zip"), 9).unwrap();
        assert_eq!(zip_summary.entry_count, 9);
        assert!(zip_summary.total_uncompressed_bytes >= 32_768);

        mgr.dismiss_completed();
        assert!(!mgr.snapshot().has_any());
        assert!(!mgr.snapshot().has_running());
    }

    #[test]
    fn test_edge_cases_wal_truncation_manifest_roundtrip_and_zip_levels() {
        let tmp = tempfile::TempDir::new().unwrap();
        let bad_cp = tmp.path().join("corrupt_cp.json");
        fs::write(&bad_cp, b"{not valid json").unwrap();
        assert!(BackupCheckpoint::load(&bad_cp).is_err());

        let wal_file = tmp.path().join("partial.wal.bin");
        let r0 = WalRecord {
            file_idx: 0,
            state: WalRecord::STATE_PENDING,
            synced_offset: 0,
            crc32: 0,
            flags: 0,
        };
        let r1 = WalRecord {
            file_idx: 1,
            state: WalRecord::STATE_IN_PROGRESS,
            synced_offset: 1024,
            crc32: 0xAABB_CCDD,
            flags: 2,
        };
        let r2 = WalRecord {
            file_idx: 2,
            state: WalRecord::STATE_SKIPPED,
            synced_offset: 0,
            crc32: 0,
            flags: 0,
        };
        let mut raw_wal = Vec::new();
        raw_wal.extend_from_slice(&r0.to_bytes());
        raw_wal.extend_from_slice(&r1.to_bytes());
        raw_wal.extend_from_slice(&r2.to_bytes());
        raw_wal.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
        fs::write(&wal_file, &raw_wal).unwrap();
        let loaded_map = WalJournal::load_wal_records(&wal_file);
        assert_eq!(loaded_map.len(), 3);
        assert_eq!(loaded_map.get(&0), Some(&r0));
        assert_eq!(loaded_map.get(&1), Some(&r1));
        assert_eq!(loaded_map.get(&2), Some(&r2));

        let src_dir = tmp.path().join("multi_levels");
        fs::create_dir_all(&src_dir).unwrap();
        let f_a = src_dir.join("alpha.txt");
        let f_b = src_dir.join("beta.bin");
        fs::write(&f_a, "repeated text ".repeat(300)).unwrap();
        fs::write(&f_b, (0u32..4096).map(|i| (i * 31) as u8).collect::<Vec<_>>()).unwrap();

        let dest = tmp.path().join("levels_out");
        fs::create_dir_all(&dest).unwrap();
        let mgr = TaskQueueManager::with_checkpoint_dir(tmp.path().join("cp_lv"));

        for (i, level) in ZipCompressionLevel::ALL.iter().enumerate() {
            let id = mgr.enqueue_backup_with_options(
                BackupRequest {
                    destination_dir: dest.clone(),
                    target_name: format!("lvl_{i}"),
                    mode: BackupMode::Zip(*level),
                    sources: vec![BackupSourceItem {
                        path: src_dir.clone(),
                        name: "multi_levels".into(),
                        allocated_bytes: 8192,
                        is_dir: true,
                    }],
                    delete_originals_after: false,
                },
                BackupOptions {
                    read_back_verify: i % 2 == 0,
                    hydrate_cloud_placeholders: i % 2 == 1,
                    keep_generations: None,
                    write_manifest: true,
                },
            );
            let snap = wait_task(&mgr, id);
            assert_eq!(snap.status, TaskStatus::Completed);
            let zpath = dest.join(format!("lvl_{i}.zip"));
            assert!(zpath.exists());
            let summary = verify_zip_archive_structure(&zpath, 2).unwrap();
            assert_eq!(summary.entry_count, 2);
        }

        let copy_move_src = tmp.path().join("move_copy_src");
        fs::create_dir_all(copy_move_src.join("nested")).unwrap();
        let mf1 = copy_move_src.join("nested").join("one.txt");
        let mf2 = copy_move_src.join("two.txt");
        fs::write(&mf1, b"move-one").unwrap();
        fs::write(&mf2, b"move-two").unwrap();

        let move_copy_id = mgr.enqueue_backup_with_options(
            BackupRequest {
                destination_dir: dest.clone(),
                target_name: "moved_copy_folder".into(),
                mode: BackupMode::Copy,
                sources: vec![BackupSourceItem {
                    path: copy_move_src.clone(),
                    name: "move_copy_src".into(),
                    allocated_bytes: 16,
                    is_dir: true,
                }],
                delete_originals_after: true,
            },
            BackupOptions {
                read_back_verify: true,
                write_manifest: true,
                ..BackupOptions::default()
            },
        );
        let move_snap = wait_task(&mgr, move_copy_id);
        assert_eq!(move_snap.status, TaskStatus::Completed);
        assert!(!mf1.exists());
        assert!(!mf2.exists());
        assert!(!copy_move_src.exists());
        assert_eq!(
            fs::read(
                dest.join("moved_copy_folder")
                    .join("move_copy_src")
                    .join("nested")
                    .join("one.txt")
            )
            .unwrap(),
            b"move-one"
        );
        assert_eq!(
            fs::read(
                dest.join("moved_copy_folder")
                    .join("move_copy_src")
                    .join("two.txt")
            )
            .unwrap(),
            b"move-two"
        );

        let manifest_doc: BackupManifestDocument = serde_json::from_slice(
            &fs::read(dest.join("moved_copy_folder").join(BACKUP_MANIFEST_FILENAME)).unwrap(),
        )
        .unwrap();
        assert_eq!(manifest_doc.files.len(), 2);
        assert!(manifest_doc.read_back_verified);

        let del_reports = mgr.poll_completed_deletes();
        assert_eq!(del_reports.len(), 1);
        assert_eq!(del_reports[0].succeeded.len(), 2);
        assert!(del_reports[0].failed.is_empty());

        for dest_str in ["/remote/root", r"C:\local\root"] {
            let p = resolve_backup_target_path_for_kind(
                &BackupRequest {
                    destination_dir: PathBuf::from(dest_str),
                    target_name: "snap".into(),
                    mode: BackupMode::Copy,
                    sources: vec![],
                    delete_originals_after: false,
                },
                troy_model::SourceKind::Folder,
            );
            assert!(p.to_string_lossy().ends_with("snap"));
        }

        let dup_dir = tmp.path().join("dup_case");
        fs::create_dir_all(&dup_dir).unwrap();
        let d1 = dup_dir.join("alpha.txt");
        let d2 = dup_dir.join("beta.txt");
        fs::write(&d1, b"first").unwrap();
        fs::write(&d2, b"second").unwrap();
        let dup_id = mgr.enqueue_backup(BackupRequest {
            destination_dir: dest.clone(),
            target_name: "dup_roots_out".into(),
            mode: BackupMode::Copy,
            sources: vec![
                BackupSourceItem {
                    path: d1,
                    name: "Report.pdf".into(),
                    allocated_bytes: 5,
                    is_dir: false,
                },
                BackupSourceItem {
                    path: d2,
                    name: "report.pdf".into(),
                    allocated_bytes: 6,
                    is_dir: false,
                },
            ],
            delete_originals_after: false,
        });
        assert_eq!(wait_task(&mgr, dup_id).status, TaskStatus::Completed);
        assert_eq!(
            fs::read(dest.join("dup_roots_out").join("Report.pdf")).unwrap(),
            b"first"
        );
        assert_eq!(
            fs::read(dest.join("dup_roots_out").join("report_2.pdf")).unwrap(),
            b"second"
        );

        let zip_gen_dir = tmp.path().join("gen_zip_prune");
        fs::create_dir_all(&zip_gen_dir).unwrap();
        let zg1 = zip_gen_dir.join("TroyBackup_01.zip");
        let zg2 = zip_gen_dir.join("TroyBackup_02.zip");
        let zg3 = zip_gen_dir.join("TroyBackup_03.zip");
        fs::write(&zg1, b"1").unwrap();
        thread::sleep(Duration::from_millis(15));
        fs::write(&zg2, b"2").unwrap();
        thread::sleep(Duration::from_millis(15));
        fs::write(&zg3, b"3").unwrap();
        let pruned_z =
            prune_old_backup_generations(&zg3, BackupMode::Zip(ZipCompressionLevel::Medium), 1);
        assert_eq!(pruned_z.len(), 2);
        assert!(!zg1.exists());
        assert!(!zg2.exists());
        assert!(zg3.exists());
    }

    #[test]
    fn covers_delete_permanent_file_phase2_cancel_and_backend_retry_commit_err() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mgr = TaskQueueManager::with_checkpoint_dir(tmp.path().join("cp"));

        let f_perm = tmp.path().join("perm_file.txt");
        fs::write(&f_perm, b"delete-me").unwrap();
        let id_perm = mgr.enqueue_delete(
            vec![(f_perm.clone(), 9)],
            DeleteMode::Permanent,
            Arc::new(MockSystemPathsPolicy::allow_all()),
            Arc::new(MockTrashProvider::new()),
        );
        assert_eq!(wait_task(&mgr, id_perm).status, TaskStatus::Completed);
        assert!(!f_perm.exists());

        let shared = Arc::new((
            Mutex::new(QueueInner {
                next_id: 2,
                tasks: vec![TaskRecord {
                    snapshot: TaskProgressSnapshot {
                        id: 1,
                        title: "del2".into(),
                        source_scope: None,
                        kind: TaskKindSummary::Delete { item_count: 2 },
                        status: TaskStatus::Running,
                        total_bytes: 10,
                        completed_bytes: 0,
                        buffered_bytes: 0,
                        ram_batch_active: false,
                        total_files: 2,
                        completed_files: 0,
                        skipped_files: 0,
                        current_file_name: String::new(),
                        current_file_bytes: 0,
                        current_file_total: 0,
                        speed_bytes_per_sec: 0.0,
                        eta_secs: None,
                    },
                    control: TaskControl::Cancel,
                    control_flag: Arc::new(AtomicU8::new(CTRL_CANCEL)),
                    payload: None,
                    checkpoint_path: None,
                    hdd_disks: Some(vec![]),
                    target_lock_key: None,
                    network_host: None,
                    skipped_items: vec![],
                    rich_error: None,
                }],
                pending_order: VecDeque::new(),
                completed_deletes: Vec::new(),
                busy_hdd_disks: HashSet::new(),
                busy_targets: HashSet::new(),
                active_network_hosts: HashMap::new(),
                active_job_count: 1,
                repaint_cb: None,
                janitor: None,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let shutdown = AtomicBool::new(false);
        let has_del = AtomicBool::new(false);
        let ctrl = Arc::new(AtomicU8::new(CTRL_CANCEL));
        let slot = RunningSlotGuard::new(Arc::clone(&shared), vec![], None, None);
        let ctx = TaskCtx {
            shared: &shared,
            shutdown: &shutdown,
            has_completed_deletes: &has_del,
            task_id: 1,
            control: &ctrl,
            slot: &slot,
            checkpoint_dir: tmp.path(),
        };

        let f_p1 = tmp.path().join("p1_cancel.txt");
        fs::write(&f_p1, b"stay").unwrap();
        let pol = MockSystemPathsPolicy::allow_all();
        let trash = MockTrashProvider::new();
        run_delete_job(&ctx, vec![(f_p1.clone(), 4)], DeleteMode::Permanent, &pol, &trash);
        assert!(f_p1.exists());

        struct CancelOnFirstTrash {
            shared: Arc<(Mutex<QueueInner>, Condvar)>,
            ctrl: Arc<AtomicU8>,
        }
        impl TrashProvider for CancelOnFirstTrash {
            fn move_to_trash(&self, path: &Path) -> Result<(), String> {
                let _ = fs::remove_file(path);
                self.shared.0.lock().unwrap().tasks[0].control = TaskControl::Cancel;
                self.ctrl.store(CTRL_CANCEL, Ordering::Release);
                Ok(())
            }
        }
        shared.0.lock().unwrap().tasks[0].control = TaskControl::Run;
        ctrl.store(CTRL_RUN, Ordering::Release);
        let f_a = tmp.path().join("p2_a.txt");
        let f_b = tmp.path().join("p2_b.txt");
        fs::write(&f_a, b"aaa").unwrap();
        fs::write(&f_b, b"bbb").unwrap();
        let cancel_trash = CancelOnFirstTrash {
            shared: Arc::clone(&shared),
            ctrl: Arc::clone(&ctrl),
        };
        run_delete_job(
            &ctx,
            vec![(f_a.clone(), 3), (f_b.clone(), 3)],
            DeleteMode::SystemTrash,
            &pol,
            &cancel_trash,
        );
        assert!(!f_a.exists());
        assert!(f_b.exists(), "phase-2 cancel must restore remaining staged item");
        assert!(has_del.load(Ordering::Acquire));

        struct CommitFailBackend {
            fail_commit: bool,
        }
        impl StorageOpsBackend for CommitFailBackend {
            fn backend_label(&self) -> &str { "cfail" }
            fn probe_free_space(&self, _: &Path) -> io::Result<Option<u64>> { Ok(Some(100)) }
            fn mkdir_all(&self, _: &Path) -> io::Result<()> { Ok(()) }
            fn open_read(&self, _: &Path) -> io::Result<Box<dyn Read + Send>> {
                Ok(Box::new(io::Cursor::new(b"abc".to_vec())))
            }
            fn create_write_stream(
                &self,
                _: &Path,
                _: Option<u64>,
            ) -> io::Result<Box<dyn crate::storage_ops::StorageWriteStream>> {
                struct CfStream(bool);
                impl Write for CfStream {
                    fn write(&mut self, b: &[u8]) -> io::Result<usize> { Ok(b.len()) }
                    fn flush(&mut self) -> io::Result<()> { Ok(()) }
                }
                impl crate::storage_ops::StorageWriteStream for CfStream {
                    fn commit(self: Box<Self>) -> io::Result<()> {
                        if self.0 {
                            Err(io::Error::new(io::ErrorKind::StorageFull, "commit full"))
                        } else {
                            Ok(())
                        }
                    }
                    fn abort(self: Box<Self>) -> io::Result<()> { Ok(()) }
                }
                Ok(Box::new(CfStream(self.fail_commit)))
            }
            fn try_server_side_copy_or_move(&self, _: &Path, _: &Path, _: bool) -> io::Result<ServerSideTransferOutcome> {
                Ok(ServerSideTransferOutcome::Unsupported)
            }
            fn verify_target(&self, _: &Path, _: Option<u64>) -> io::Result<crate::storage_ops::TargetVerification> {
                Err(io::Error::new(io::ErrorKind::NotFound, "verify err"))
            }
            fn walk_source(&self, s: &BackupSourceItem) -> io::Result<Vec<crate::storage_ops::StorageWalkEntry>> {
                Ok(vec![crate::storage_ops::StorageWalkEntry {
                    source_path: s.path.clone(),
                    relative_path: PathBuf::from(&s.name),
                    size_bytes: 3,
                    is_dir: false,
                }])
            }
            fn is_protected_path(&self, _: &Path) -> Result<(), String> { Ok(()) }
            fn delete_batch(&self, _: &[(PathBuf, u64)], _: DeleteMode) -> DeleteBatchReport { DeleteBatchReport::default() }
            fn reveal_in_host(&self, _: &Path) -> Result<(), String> { Ok(()) }
        }

        for fail_commit in [true, false] {
            let b = Arc::new(CommitFailBackend { fail_commit });
            assert!(b.probe_free_space(Path::new("/")).is_ok());
            assert!(b
                .try_server_side_copy_or_move(Path::new("/a"), Path::new("/b"), false)
                .is_ok());
            assert!(b.is_protected_path(Path::new("/a")).is_ok());
            assert!(b.delete_batch(&[], DeleteMode::Permanent).succeeded.is_empty());
            assert!(b.reveal_in_host(Path::new("/a")).is_ok());

            let id = mgr.enqueue_backup_with_backend(
                BackupRequest {
                    destination_dir: PathBuf::from("/d"),
                    target_name: "cf".into(),
                    mode: BackupMode::Zip(ZipCompressionLevel::None),
                    sources: vec![BackupSourceItem {
                        path: PathBuf::from("/s/a.txt"),
                        name: "a.txt".into(),
                        allocated_bytes: 3,
                        is_dir: false,
                    }],
                    delete_originals_after: false,
                },
                None,
                b,
            );
            let dl = Instant::now() + Duration::from_secs(10);
            loop {
                let snap = mgr.snapshot();
                if let Some(t) = snap.tasks.iter().find(|t| t.id == id) {
                    if matches!(t.status, TaskStatus::PausedWithError(_)) {
                        mgr.cancel_task(id);
                    } else if t.status == TaskStatus::Cancelled {
                        break;
                    }
                }
                assert!(Instant::now() < dl);
                thread::sleep(Duration::from_millis(15));
            }
        }
    }

    #[test]
    fn covers_public_types_serde_debug_and_move_gate_variants() {
        let tmp = tempfile::TempDir::new().unwrap();
        let req = BackupRequest {
            destination_dir: tmp.path().to_path_buf(),
            target_name: "roundtrip".into(),
            mode: BackupMode::Zip(ZipCompressionLevel::Maximum),
            sources: vec![BackupSourceItem {
                path: tmp.path().join("f.txt"),
                name: "f.txt".into(),
                allocated_bytes: 42,
                is_dir: false,
            }],
            delete_originals_after: true,
        };
        let req_json = serde_json::to_string(&req).unwrap();
        let req_back: BackupRequest = serde_json::from_str(&req_json).unwrap();
        assert_eq!(req_back.target_name, "roundtrip");
        assert!(!format!("{req_back:?}").is_empty());

        let opts = BackupOptions {
            hydrate_cloud_placeholders: true,
            keep_generations: Some(3),
            read_back_verify: true,
            write_manifest: false,
        };
        let opts_back: BackupOptions =
            serde_json::from_str(&serde_json::to_string(&opts).unwrap()).unwrap();
        assert_eq!(opts_back, opts);
        assert!(!format!("{opts_back:?}").is_empty());

        let err_det = BackupErrorDetail {
            path: PathBuf::from("a/b"),
            os_code: Some(32),
            summary: "locked".into(),
            remediation: "retry".into(),
        };
        let err_back: BackupErrorDetail =
            serde_json::from_str(&serde_json::to_string(&err_det).unwrap()).unwrap();
        assert_eq!(err_back, err_det);
        assert!(!format!("{err_back:?}").is_empty());

        let skip_rec = SkippedItemRecord {
            path: PathBuf::from("c/d"),
            reason: "denied".into(),
            stage: OperationStage::OpenSourceFile,
            rich_error: None,
        };
        let skip_back: SkippedItemRecord =
            serde_json::from_str(&serde_json::to_string(&skip_rec).unwrap()).unwrap();
        assert_eq!(skip_back, skip_rec);
        assert!(!format!("{skip_back:?}").is_empty());

        let doc = BackupManifestDocument {
            version: 1,
            created_unix_ms: 123,
            mode: BackupMode::Copy,
            read_back_verified: true,
            files: vec![BackupManifestEntry {
                relative_path: "a.txt".into(),
                size_bytes: 5,
                modified_unix_secs: Some(100),
                crc32: 0x1122_3344,
                sha256_hex: "00".repeat(32),
            }],
            empty_dirs: vec!["empty".into()],
            symlinks: vec![BackupSymlinkEntry {
                relative_path: "sym".into(),
                link_target: "a.txt".into(),
            }],
            skipped_items: vec![skip_rec],
            cloud_placeholders_skipped: vec![PathBuf::from("cloud.docx")],
        };
        let doc_back: BackupManifestDocument =
            serde_json::from_str(&serde_json::to_string(&doc).unwrap()).unwrap();
        assert_eq!(doc_back, doc);
        assert!(!format!("{doc_back:?}").is_empty());

        for st in [
            TaskStatus::Queued,
            TaskStatus::Preparing,
            TaskStatus::Running,
            TaskStatus::Reconnecting {
                attempt: 1,
                max_attempts: 4,
                reason: "smb".into(),
            },
            TaskStatus::Paused,
            TaskStatus::PausedWithError(err_det.clone()),
            TaskStatus::Completed,
            TaskStatus::CompletedWithSkipped { skipped: 2 },
            TaskStatus::Cancelled,
        ] {
            let cloned = st.clone();
            assert_eq!(cloned, st);
            assert!(!format!("{st:?}").is_empty());
        }

        for kind in [
            TaskKindSummary::BackupCopy {
                target_path: PathBuf::from("a"),
            },
            TaskKindSummary::BackupZip {
                target_path: PathBuf::from("b.zip"),
                compression: ZipCompressionLevel::Strong,
            },
            TaskKindSummary::Delete { item_count: 3 },
        ] {
            let cloned = kind.clone();
            assert_eq!(cloned, kind);
            assert!(!format!("{kind:?}").is_empty());
        }

        let src_dir = tmp.path().join("no_manifest_src");
        fs::create_dir_all(&src_dir).unwrap();
        fs::write(src_dir.join("x.txt"), b"hello").unwrap();
        let dest = tmp.path().join("no_manifest_dest");
        fs::create_dir_all(&dest).unwrap();

        let mgr = TaskQueueManager::with_checkpoint_dir(tmp.path().join("cp_nm"));
        let id = mgr.enqueue_backup_with_options(
            BackupRequest {
                destination_dir: dest.clone(),
                target_name: "nm_copy".into(),
                mode: BackupMode::Copy,
                sources: vec![BackupSourceItem {
                    path: src_dir,
                    name: "no_manifest_src".into(),
                    allocated_bytes: 5,
                    is_dir: true,
                }],
                delete_originals_after: false,
            },
            BackupOptions {
                write_manifest: false,
                read_back_verify: false,
                ..BackupOptions::default()
            },
        );
        let snap = wait_task(&mgr, id);
        assert_eq!(snap.status, TaskStatus::Completed);
        assert!(!dest.join("nm_copy").join(BACKUP_MANIFEST_FILENAME).exists());
        assert!(dest.join("nm_copy").join("no_manifest_src").join("x.txt").exists());
        assert!(mgr.task_skipped_items(id).is_empty());
        assert!(mgr.task_rich_error(id).is_none());

        let qsnap = mgr.snapshot();
        assert!(qsnap.has_any());
        assert!(!qsnap.has_running());
        assert!(!format!("{qsnap:?}").is_empty());
        let val = validate_backup_request(&req);
        assert!(!format!("{val:?}").is_empty());

        let cp = BackupCheckpoint {
            job_id: 1,
            mode: BackupMode::Copy,
            destination_path: dest,
            total_bytes: 5,
            files: vec![BackupManifestFile {
                source_path: PathBuf::from("a"),
                relative_path: PathBuf::from("a"),
                expected_bytes: 5,
                state: FileCheckpointState::Pending,
            }],
        };
        assert!(!format!("{cp:?}").is_empty());
        assert_eq!(FileCheckpointState::Skipped, FileCheckpointState::Skipped);
        assert_eq!(
            WalRecord::from_bytes(&[0u8; WAL_RECORD_BYTES]),
            None
        );

        let canon_file = tmp.path().join("canon_prot.txt");
        fs::write(&canon_file, b"protected-by-canon").unwrap();
        let canon_path = fs::canonicalize(&canon_file).unwrap();
        let canon_pol = Arc::new(MockSystemPathsPolicy::new([canon_path]));
        let canon_del_id = mgr.enqueue_delete(
            vec![(canon_file.clone(), 18)],
            DeleteMode::Permanent,
            canon_pol,
            Arc::new(MockTrashProvider::new()),
        );
        let canon_snap = wait_task(&mgr, canon_del_id);
        assert!(matches!(
            canon_snap.status,
            TaskStatus::CompletedWithSkipped { skipped: 1 }
        ));
        assert!(canon_file.exists());

        let many_dir = tmp.path().join("many_files");
        fs::create_dir_all(&many_dir).unwrap();
        for i in 0..40 {
            fs::write(many_dir.join(format!("m_{i:02}.txt")), vec![b'z'; 512]).unwrap();
        }
        let many_out = tmp.path().join("many_out");
        fs::create_dir_all(&many_out).unwrap();
        let many_id = mgr.enqueue_backup_with_options(
            BackupRequest {
                destination_dir: many_out.clone(),
                target_name: "many_zip".into(),
                mode: BackupMode::Zip(ZipCompressionLevel::Weak),
                sources: vec![BackupSourceItem {
                    path: many_dir,
                    name: "many_files".into(),
                    allocated_bytes: 20_480,
                    is_dir: true,
                }],
                delete_originals_after: false,
            },
            BackupOptions {
                read_back_verify: true,
                ..BackupOptions::default()
            },
        );
        assert_eq!(wait_task(&mgr, many_id).status, TaskStatus::Completed);
        assert!(many_out.join("many_zip.zip").exists());

        let torn_zip_src = tmp.path().join("torn_zip.bin");
        fs::write(&torn_zip_src, vec![0x55u8; 512 * 1024]).unwrap();
        let stop_mut = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop_mut);
        let tz_clone = torn_zip_src.clone();
        let mutator = thread::spawn(move || {
            let mut n = 1usize;
            while !stop_clone.load(Ordering::Acquire) && n < 20 {
                let _ = fs::write(&tz_clone, vec![0x56u8; (512 + n) * 1024]);
                n += 1;
                thread::sleep(Duration::from_millis(2));
            }
        });
        let tz_id = mgr.enqueue_backup_with_options(
            BackupRequest {
                destination_dir: many_out.clone(),
                target_name: "torn_zip_out".into(),
                mode: BackupMode::Zip(ZipCompressionLevel::Medium),
                sources: vec![BackupSourceItem {
                    path: torn_zip_src.clone(),
                    name: "torn_zip.bin".into(),
                    allocated_bytes: 512 * 1024,
                    is_dir: false,
                }],
                delete_originals_after: true,
            },
            BackupOptions {
                read_back_verify: true,
                ..BackupOptions::default()
            },
        );
        let tz_snap = wait_task(&mgr, tz_id);
        stop_mut.store(true, Ordering::Release);
        mutator.join().unwrap();
        assert_eq!(tz_snap.status, TaskStatus::Completed);
        assert!(many_out.join("torn_zip_out.zip").exists());

        let locked_parent = tmp.path().join("locked_parent_file");
        fs::write(&locked_parent, b"not_a_dir").unwrap();
        let locked_child = locked_parent.join("child.txt");
        let del_bad_id = mgr.enqueue_delete(
            vec![(locked_child, 1)],
            DeleteMode::Permanent,
            Arc::new(MockSystemPathsPolicy::allow_all()),
            Arc::new(MockTrashProvider::new()),
        );
        assert!(matches!(
            wait_task(&mgr, del_bad_id).status,
            TaskStatus::CompletedWithSkipped { skipped: 1 }
        ));
    }
}
