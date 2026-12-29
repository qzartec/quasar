use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crc32fast::Hasher as Crc32Hasher;
use flate2::read::DeflateDecoder;
use serde::{Deserialize, Serialize};
use troy_model::diagnostics::{
    CleanupStatus, DataIntegrityGuarantee, ErrorSubsystem, FailureSide, OperationStage, RichError,
    RichErrorCode, Sha256Hasher,
};
use troy_model::path_norm::{classify_windows_path_bytes, WindowsPathKind};

use crate::atomic_tx::{
    build_staging_filename, sync_parent_dir, to_extended_windows_path, AtomicCommitOptions,
    AtomicFileTransaction,
};
use crate::retry_engine::{classify_os_io_error, execute_with_retry, RetryProfile};

pub const BACKUP_MANIFEST_FILENAME: &str = "troy_backup_manifest.json";
pub const DEFAULT_MAX_COMPRESSION_RATIO: f64 = 100.0;
pub const DEFAULT_MIN_BYTES_FOR_RATIO_CHECK: u64 = 64 * 1024;
pub const DEFAULT_MAX_UNCOMPRESSED_BYTES: u64 = 64 * 1024 * 1024 * 1024;
pub const DEFAULT_MAX_ENTRY_COUNT: usize = 500_000;

const SIG_LFH: u32 = 0x0403_4b50;
const SIG_CD: u32 = 0x0201_4b50;
const SIG_ZIP64_EOCD: u32 = 0x0606_4b50;
const SIG_ZIP64_LOCATOR: u32 = 0x0706_4b50;
const SIG_EOCD: u32 = 0x0605_4b50;

const EXTRA_ID_ZIP64: u16 = 0x0001;
const EXTRA_ID_EXTENDED_TIMESTAMP: u16 = 0x5455;

const METHOD_STORE: u16 = 0;
const METHOD_DEFLATE: u16 = 8;

const UNIX_TYPE_MASK: u32 = 0o170_000;
const UNIX_TYPE_DIR: u32 = 0o040_000;
const UNIX_TYPE_SYMLINK: u32 = 0o120_000;
const DOS_ATTR_DIRECTORY: u32 = 0x10;

const STREAM_BUF_SIZE: usize = 64 * 1024;
static RESTORE_BAK_SEQ: AtomicU64 = AtomicU64::new(1);

const fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RestoreSource {
    ZipArchive(PathBuf),
    CopyDirectory(PathBuf),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum RestoreConflictPolicy {
    #[default]
    SkipExisting,
    RestoreToNewSubfolder,
    KeepBothRenamed,
    TransactionalOverwrite,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RestoreLimits {
    pub max_compression_ratio: f64,
    pub min_bytes_for_ratio_check: u64,
    pub max_uncompressed_bytes: u64,
    pub max_entry_count: usize,
}

impl Default for RestoreLimits {
    fn default() -> Self {
        Self {
            max_compression_ratio: DEFAULT_MAX_COMPRESSION_RATIO,
            min_bytes_for_ratio_check: DEFAULT_MIN_BYTES_FOR_RATIO_CHECK,
            max_uncompressed_bytes: DEFAULT_MAX_UNCOMPRESSED_BYTES,
            max_entry_count: DEFAULT_MAX_ENTRY_COUNT,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RestoreRequest {
    pub source: RestoreSource,
    pub destination_dir: PathBuf,
    #[serde(default)]
    pub conflict_policy: RestoreConflictPolicy,
    #[serde(default)]
    pub subfolder_name: Option<String>,
    #[serde(default = "default_true")]
    pub verify_checksums: bool,
    #[serde(default)]
    pub read_back_verify: bool,
    #[serde(default = "default_true")]
    pub restore_metadata: bool,
    #[serde(default)]
    pub limits: RestoreLimits,
    #[serde(default)]
    pub available_space_override: Option<u64>,
}

impl RestoreRequest {
    #[must_use]
    pub fn new(source: RestoreSource, destination_dir: PathBuf) -> Self {
        Self {
            source,
            destination_dir,
            conflict_policy: RestoreConflictPolicy::default(),
            subfolder_name: None,
            verify_checksums: true,
            read_back_verify: false,
            restore_metadata: true,
            limits: RestoreLimits::default(),
            available_space_override: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RestoreSecurityThreatKind {
    ZipSlipPathTraversal,
    AbsoluteOrDrivePath,
    NulByteInPath,
    ZipBombCompressionRatio,
    ZipBombSizeLimitExceeded,
    ZipBombEntryCountExceeded,
    InsufficientDiskSpace,
    MaliciousSymlinkTarget,
    ChecksumMismatch,
    UnsupportedCompressionMethod,
    CorruptArchiveStructure,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreSecurityThreat {
    pub kind: RestoreSecurityThreatKind,
    pub entry_path: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreManifestEntry {
    pub relative_path: String,
    #[serde(default)]
    pub size_bytes: u64,
    #[serde(default)]
    pub crc32: Option<u32>,
    #[serde(default)]
    pub sha256_hex: Option<String>,
    #[serde(default)]
    pub modified_unix_secs: Option<i64>,
    #[serde(default)]
    pub unix_mode: Option<u32>,
    #[serde(default)]
    pub symlink_target: Option<String>,
    #[serde(default)]
    pub is_dir: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RestoreBackupManifest {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub entries: Vec<RestoreManifestEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestorePreflightReport {
    pub effective_destination: PathBuf,
    pub file_count: u64,
    pub dir_count: u64,
    pub symlink_count: u64,
    pub total_uncompressed_bytes: u64,
    pub total_compressed_bytes: u64,
    pub available_space_bytes: Option<u64>,
    pub conflicting_files: Vec<PathBuf>,
    pub threats: Vec<RestoreSecurityThreat>,
    pub manifest_present: bool,
    pub checksums_verified: bool,
}

impl RestorePreflightReport {
    #[must_use]
    pub fn is_safe(&self) -> bool {
        self.threats.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreProgress {
    pub total_files: u64,
    pub completed_files: u64,
    pub skipped_files: u64,
    pub total_bytes: u64,
    pub completed_bytes: u64,
    pub current_entry: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreSummary {
    pub effective_destination: PathBuf,
    pub restored_files: u64,
    pub restored_dirs: u64,
    pub restored_symlinks: u64,
    pub skipped_files: u64,
    pub renamed_files: u64,
    pub overwritten_files: u64,
    pub total_bytes_restored: u64,
    pub restored_paths: Vec<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlannedEntryKind {
    File,
    Directory,
    Symlink,
}

#[derive(Debug, Clone)]
enum PlannedPayload {
    Zip {
        data_offset: u64,
        compressed_size: u64,
        method: u16,
        expected_crc32: u32,
    },
    CopyFile {
        source_path: PathBuf,
    },
    Symlink {
        target: String,
    },
    Directory,
}

#[derive(Debug, Clone)]
struct PlannedEntry {
    relative_path: String,
    relative_segments: Vec<String>,
    kind: PlannedEntryKind,
    uncompressed_size: u64,
    modified_unix_secs: Option<i64>,
    unix_mode: Option<u32>,
    expected_sha256_hex: Option<String>,
    payload: PlannedPayload,
}

struct RestorePlan {
    report: RestorePreflightReport,
    entries: Vec<PlannedEntry>,
}

#[derive(Debug)]
struct OverwrittenBackup {
    final_path: PathBuf,
    prev_bak_path: PathBuf,
}

struct RestoreRollbackJournal {
    overwritten: Vec<OverwrittenBackup>,
    created_files: Vec<PathBuf>,
    created_dirs: Vec<PathBuf>,
}

impl RestoreRollbackJournal {
    fn new() -> Self {
        Self {
            overwritten: Vec::new(),
            created_files: Vec::new(),
            created_dirs: Vec::new(),
        }
    }

    fn record_created_dir_chain(&mut self, root: &Path, target_dir: &Path) {
        let mut missing = Vec::new();
        let mut cur = target_dir.to_path_buf();
        while cur != root {
            if fs::symlink_metadata(&cur).is_ok() {
                break;
            }
            missing.push(cur.clone());
            let Some(parent) = cur.parent() else {
                break;
            };
            if parent.as_os_str().is_empty() {
                break;
            }
            cur = parent.to_path_buf();
        }
        if fs::symlink_metadata(root).is_err() && !self.created_dirs.iter().any(|d| d == root) {
            missing.push(root.to_path_buf());
        }
        for dir in missing.into_iter().rev() {
            if !self.created_dirs.iter().any(|d| d == &dir) {
                self.created_dirs.push(dir);
            }
        }
    }

    fn commit_cleanup(&mut self) {
        let no_cancel = AtomicBool::new(false);
        for item in self.overwritten.drain(..) {
            let os_bak = prepare_os_path(&item.prev_bak_path);
            let _ = remove_file_with_retry(&os_bak, RetryProfile::P2LocalLock, &no_cancel);
        }
        self.created_files.clear();
        self.created_dirs.clear();
    }

    fn rollback_all(&mut self) -> CleanupStatus {
        let no_cancel = AtomicBool::new(false);
        let mut remaining = Vec::new();
        let mut restored_count = 0u64;

        for path in self.created_files.drain(..).rev() {
            let os_path = prepare_os_path(&path);
            if remove_file_with_retry(&os_path, RetryProfile::P2LocalLock, &no_cancel).is_err()
                && fs::symlink_metadata(&os_path).is_ok()
            {
                remaining.push(path);
            }
        }

        for item in self.overwritten.drain(..).rev() {
            let os_final = prepare_os_path(&item.final_path);
            let os_bak = prepare_os_path(&item.prev_bak_path);
            if fs::symlink_metadata(&os_bak).is_err() {
                continue;
            }
            if fs::symlink_metadata(&os_final).is_ok() {
                let _ = remove_file_with_retry(&os_final, RetryProfile::P2LocalLock, &no_cancel);
            }
            let outcome = execute_with_retry(
                OperationStage::RollbackStagedOriginals,
                RetryProfile::P2StageRollback,
                &no_cancel,
                None,
                |_| fs::rename(&os_bak, &os_final),
            );
            match outcome.result {
                Ok(()) => {
                    restored_count = restored_count.saturating_add(1);
                    if let Some(parent) = item
                        .final_path
                        .parent()
                        .filter(|p| !p.as_os_str().is_empty())
                    {
                        let _ = sync_parent_dir(parent);
                    }
                }
                Err(_) => {
                    remaining.push(item.prev_bak_path);
                }
            }
        }

        for dir in self.created_dirs.drain(..).rev() {
            let os_dir = prepare_os_path(&dir);
            let _ = fs::remove_dir(&os_dir);
        }

        if !remaining.is_empty() {
            CleanupStatus::PartialLeftovers {
                remaining_paths: remaining,
                first_platform_code: None,
                manual_action_hint_key: "restore.cleanup.partial_leftovers".to_string(),
            }
        } else if restored_count > 0 {
            CleanupStatus::RestoredFromStaging { restored_count }
        } else {
            CleanupStatus::Clean
        }
    }
}

pub fn preflight_restore(req: &RestoreRequest) -> Result<RestorePreflightReport, Box<RichError>> {
    let plan = build_restore_plan(req)?;
    Ok(plan.report)
}

pub fn execute_restore<F>(
    req: &RestoreRequest,
    cancel: &AtomicBool,
    mut on_progress: F,
) -> Result<RestoreSummary, Box<RichError>>
where
    F: FnMut(&RestoreProgress),
{
    execute_restore_impl(req, cancel, &mut on_progress)
}

fn execute_restore_impl(
    req: &RestoreRequest,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(&RestoreProgress),
) -> Result<RestoreSummary, Box<RichError>> {
    if cancel.load(Ordering::Acquire) {
        return Err(make_cancelled_error(
            &req.destination_dir,
            CleanupStatus::Clean,
        ));
    }

    let plan = build_restore_plan(req)?;
    if !plan.report.threats.is_empty() {
        return Err(threat_list_to_rich_error(
            &req.destination_dir,
            &plan.report.threats,
        ));
    }

    let effective_dest = plan.report.effective_destination.clone();
    let total_files = plan.report.file_count;
    let total_bytes = plan.report.total_uncompressed_bytes;

    let mut journal = RestoreRollbackJournal::new();
    let mut summary = RestoreSummary {
        effective_destination: effective_dest.clone(),
        restored_files: 0,
        restored_dirs: 0,
        restored_symlinks: 0,
        skipped_files: 0,
        renamed_files: 0,
        overwritten_files: 0,
        total_bytes_restored: 0,
        restored_paths: Vec::new(),
    };

    let mut progress = RestoreProgress {
        total_files,
        completed_files: 0,
        skipped_files: 0,
        total_bytes,
        completed_bytes: 0,
        current_entry: String::new(),
    };

    let mut zip_file = match &req.source {
        RestoreSource::ZipArchive(path) => Some(
            File::open(prepare_os_path(path))
                .map_err(|e| map_src_io(e, OperationStage::OpenSourceFile, path))?,
        ),
        RestoreSource::CopyDirectory(_) => None,
    };

    if fs::symlink_metadata(prepare_os_path(&effective_dest)).is_err() {
        journal.record_created_dir_chain(&effective_dest, &effective_dest);
        if let Err(e) = fs::create_dir_all(prepare_os_path(&effective_dest)) {
            let cleanup = journal.rollback_all();
            return Err(io_error_to_rich_error(
                &e,
                OperationStage::CreateStagingTemp,
                FailureSide::Destination,
                Some(&effective_dest),
                cleanup,
            ));
        }
    }

    let exec_result: Result<(), Box<RichError>> = (|| {
        for entry in &plan.entries {
            if cancel.load(Ordering::Acquire) {
                return Err(make_cancelled_error(&effective_dest, CleanupStatus::Clean));
            }

            progress.current_entry = entry.relative_path.clone();
            on_progress(&progress);

            let raw_target = join_segments(&effective_dest, &entry.relative_segments);
            verify_target_within_dest(&effective_dest, &raw_target, &entry.relative_path)?;

            match entry.kind {
                PlannedEntryKind::Directory => {
                    if fs::symlink_metadata(prepare_os_path(&raw_target)).is_err() {
                        journal.record_created_dir_chain(&effective_dest, &raw_target);
                        fs::create_dir_all(prepare_os_path(&raw_target))
                            .map_err(|e| map_dest_io(e, OperationStage::CreateStagingTemp, &raw_target))?;
                        if req.restore_metadata {
                            apply_unix_permissions(&raw_target, entry.unix_mode, true);
                        }
                        summary.restored_dirs = summary.restored_dirs.saturating_add(1);
                        summary.restored_paths.push(raw_target);
                    }
                }
                PlannedEntryKind::Symlink => {
                    let PlannedPayload::Symlink { ref target } = entry.payload else {
                        continue;
                    };
                    let Some(resolved_target) = resolve_conflict_target(
                        &raw_target,
                        req.conflict_policy,
                        &mut summary,
                        &mut journal,
                    )?
                    else {
                        progress.skipped_files = progress.skipped_files.saturating_add(1);
                        on_progress(&progress);
                        continue;
                    };

                    ensure_parent_dir(&effective_dest, &resolved_target, &mut journal)?;
                    let is_overwriting = journal
                        .overwritten
                        .iter()
                        .any(|b| b.final_path == resolved_target);
                    create_validated_symlink(&resolved_target, target)?;
                    if !is_overwriting {
                        journal.created_files.push(resolved_target.clone());
                    }
                    summary.restored_symlinks = summary.restored_symlinks.saturating_add(1);
                    summary.restored_paths.push(resolved_target);
                }
                PlannedEntryKind::File => {
                    let Some(resolved_target) = resolve_conflict_target(
                        &raw_target,
                        req.conflict_policy,
                        &mut summary,
                        &mut journal,
                    )?
                    else {
                        progress.skipped_files = progress.skipped_files.saturating_add(1);
                        on_progress(&progress);
                        continue;
                    };

                    ensure_parent_dir(&effective_dest, &resolved_target, &mut journal)?;
                    let is_overwriting = journal
                        .overwritten
                        .iter()
                        .any(|b| b.final_path == resolved_target);

                    let written = write_entry_atomically(
                        entry,
                        &resolved_target,
                        zip_file.as_mut(),
                        req,
                        cancel,
                        &mut progress,
                        on_progress,
                    )?;

                    if !is_overwriting {
                        journal.created_files.push(resolved_target.clone());
                    }

                    if req.restore_metadata {
                        apply_file_metadata(
                            &resolved_target,
                            entry.modified_unix_secs,
                            entry.unix_mode,
                        );
                    }

                    summary.restored_files = summary.restored_files.saturating_add(1);
                    summary.total_bytes_restored =
                        summary.total_bytes_restored.saturating_add(written);
                    summary.restored_paths.push(resolved_target);
                    progress.completed_files = progress.completed_files.saturating_add(1);
                    on_progress(&progress);
                }
            }
        }
        Ok(())
    })();

    if let Err(mut err) = exec_result {
        let cleanup = journal.rollback_all();
        err.cleanup = cleanup;
        err.integrity.originals_intact = true;
        err.integrity.previous_artifact_intact = true;
        return Err(err);
    }

    journal.commit_cleanup();
    Ok(summary)
}

fn build_restore_plan(req: &RestoreRequest) -> Result<RestorePlan, Box<RichError>> {
    validate_destination_root(&req.destination_dir)?;

    let effective_destination = resolve_effective_destination(req)?;

    let mut report = RestorePreflightReport {
        effective_destination: effective_destination.clone(),
        file_count: 0,
        dir_count: 0,
        symlink_count: 0,
        total_uncompressed_bytes: 0,
        total_compressed_bytes: 0,
        available_space_bytes: None,
        conflicting_files: Vec::new(),
        threats: Vec::new(),
        manifest_present: false,
        checksums_verified: req.verify_checksums,
    };

    let entries = match &req.source {
        RestoreSource::ZipArchive(zip_path) => {
            plan_zip_source(zip_path, req, &effective_destination, &mut report)?
        }
        RestoreSource::CopyDirectory(dir_path) => {
            plan_copy_dir_source(dir_path, req, &effective_destination, &mut report)?
        }
    };

    let avail = req
        .available_space_override
        .or_else(|| probe_available_space_for_dest(&effective_destination));
    report.available_space_bytes = avail;

    if let Some(free) = avail {
        if report.total_uncompressed_bytes > free {
            report.threats.push(RestoreSecurityThreat {
                kind: RestoreSecurityThreatKind::InsufficientDiskSpace,
                entry_path: effective_destination.to_string_lossy().into_owned(),
                detail: format!(
                    "required {} bytes exceeds available {} bytes",
                    report.total_uncompressed_bytes, free
                ),
            });
        }
    }

    for entry in &entries {
        if entry.kind == PlannedEntryKind::Directory {
            continue;
        }
        let target = join_segments(&effective_destination, &entry.relative_segments);
        if fs::symlink_metadata(prepare_os_path(&target)).is_ok() {
            report.conflicting_files.push(target);
        }
    }

    Ok(RestorePlan { report, entries })
}

fn validate_destination_root(dest: &Path) -> Result<(), Box<RichError>> {
    let raw = dest.to_string_lossy();
    if raw.trim().is_empty() || raw.as_bytes().contains(&0) {
        return Err(Box::new(
            RichError::new(
                RichErrorCode::InvalidPathSyntax,
                ErrorSubsystem::RestoreEngine,
                OperationStage::PreflightValidation,
                FailureSide::Destination,
                "restore.error.invalid_destination",
                "restore.remediation.choose_valid_destination",
            )
            .with_path(dest)
            .with_technical_detail("destination directory is empty or contains NUL byte"),
        ));
    }

    match classify_windows_path_bytes(&raw) {
        WindowsPathKind::BlockedDeviceNamespace { .. }
        | WindowsPathKind::MalformedExtendedEmpty => {
            return Err(Box::new(
                RichError::new(
                    RichErrorCode::DeviceNamespaceBlocked,
                    ErrorSubsystem::RestoreEngine,
                    OperationStage::PreflightValidation,
                    FailureSide::Destination,
                    "restore.error.device_namespace_blocked",
                    "restore.remediation.choose_valid_destination",
                )
                .with_path(dest)
                .with_technical_detail("Windows device namespace path is blocked"),
            ));
        }
        _ => {}
    }

    if let Ok(meta) = fs::symlink_metadata(prepare_os_path(dest)) {
        if !meta.is_dir() {
            return Err(Box::new(
                RichError::new(
                    RichErrorCode::InvalidPathSyntax,
                    ErrorSubsystem::RestoreEngine,
                    OperationStage::PreflightValidation,
                    FailureSide::Destination,
                    "restore.error.destination_not_directory",
                    "restore.remediation.choose_valid_destination",
                )
                .with_path(dest)
                .with_technical_detail("destination path exists and is not a directory"),
            ));
        }
    }

    Ok(())
}

fn resolve_effective_destination(req: &RestoreRequest) -> Result<PathBuf, Box<RichError>> {
    if req.conflict_policy != RestoreConflictPolicy::RestoreToNewSubfolder {
        return Ok(req.destination_dir.clone());
    }

    let base_name = if let Some(ref custom) = req.subfolder_name {
        let trimmed = custom.trim();
        if trimmed.is_empty()
            || trimmed == "."
            || trimmed == ".."
            || trimmed.contains('/')
            || trimmed.contains('\\')
            || trimmed.contains('\0')
            || has_drive_prefix_bytes(trimmed.as_bytes())
        {
            return Err(Box::new(
                RichError::new(
                    RichErrorCode::InvalidPathSyntax,
                    ErrorSubsystem::RestoreEngine,
                    OperationStage::PreflightValidation,
                    FailureSide::Destination,
                    "restore.error.invalid_subfolder",
                    "restore.remediation.choose_valid_subfolder",
                )
                .with_path(&req.destination_dir)
                .with_technical_detail(format!("invalid restore subfolder name: {custom}")),
            ));
        }
        trimmed.to_string()
    } else {
        let src_path = match &req.source {
            RestoreSource::ZipArchive(p) | RestoreSource::CopyDirectory(p) => p,
        };
        let stem = src_path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "backup".to_string());
        format!("{stem}_restored")
    };

    let candidate = req.destination_dir.join(&base_name);
    if fs::symlink_metadata(prepare_os_path(&candidate)).is_err() {
        return Ok(candidate);
    }
    for idx in 1u32..10_000 {
        let next = req.destination_dir.join(format!("{base_name}_{idx}"));
        if fs::symlink_metadata(prepare_os_path(&next)).is_err() {
            return Ok(next);
        }
    }
    let seq = RESTORE_BAK_SEQ.fetch_add(1, Ordering::Relaxed);
    Ok(req.destination_dir.join(format!("{base_name}_{seq}")))
}

fn probe_available_space_for_dest(dest: &Path) -> Option<u64> {
    let mut cursor = Some(dest);
    while let Some(path) = cursor {
        if path.exists() {
            if let Ok(avail) = crate::backup::query_available_space(path) {
                return Some(avail);
            }
        }
        cursor = path.parent();
    }
    None
}

fn plan_zip_source(
    zip_path: &Path,
    req: &RestoreRequest,
    effective_dest: &Path,
    report: &mut RestorePreflightReport,
) -> Result<Vec<PlannedEntry>, Box<RichError>> {
    let mut file = File::open(prepare_os_path(zip_path))
        .map_err(|e| map_src_io(e, OperationStage::OpenSourceFile, zip_path))?;
    let file_size = file
        .metadata()
        .map_err(|e| map_src_io(e, OperationStage::OpenSourceFile, zip_path))?
        .len();

    let parsed = match parse_zip_central_directory(&mut file, file_size, req.limits.max_entry_count)
    {
        Ok(p) => p,
        Err(ZipParseFailure::EntryCountExceeded { found, limit }) => {
            report.threats.push(RestoreSecurityThreat {
                kind: RestoreSecurityThreatKind::ZipBombEntryCountExceeded,
                entry_path: zip_path.to_string_lossy().into_owned(),
                detail: format!("archive contains {found} entries, exceeding limit {limit}"),
            });
            return Ok(Vec::new());
        }
        Err(ZipParseFailure::Corrupt(detail)) => {
            report.threats.push(RestoreSecurityThreat {
                kind: RestoreSecurityThreatKind::CorruptArchiveStructure,
                entry_path: zip_path.to_string_lossy().into_owned(),
                detail,
            });
            return Ok(Vec::new());
        }
    };

    let mut manifest_map: HashMap<String, RestoreManifestEntry> = HashMap::new();
    for raw_rec in &parsed {
        if raw_rec.name == BACKUP_MANIFEST_FILENAME {
            if let Ok(data_offset) = read_lfh_data_offset(&mut file, raw_rec.local_header_offset) {
                if let Ok((bytes, crc, _)) = read_zip_entry_to_vec(
                    &mut file,
                    data_offset,
                    raw_rec.compressed_size,
                    raw_rec.method,
                    16 * 1024 * 1024,
                ) {
                    if crc == raw_rec.crc32 {
                        if let Ok(manifest) = serde_json::from_slice::<RestoreBackupManifest>(&bytes)
                        {
                            report.manifest_present = true;
                            for m in manifest.entries {
                                manifest_map.insert(m.relative_path.clone(), m);
                            }
                        }
                    }
                }
            }
        }
    }

    let mut planned = Vec::with_capacity(parsed.len());
    let mut running_uncompressed = 0u64;
    let mut running_compressed = 0u64;

    for raw_rec in parsed {
        if raw_rec.name == BACKUP_MANIFEST_FILENAME {
            continue;
        }

        let is_dir_flag = raw_rec.name.ends_with('/')
            || ((raw_rec.unix_mode.unwrap_or(0) & UNIX_TYPE_MASK) == UNIX_TYPE_DIR)
            || (raw_rec.external_attrs & DOS_ATTR_DIRECTORY) != 0;
        let is_symlink = (raw_rec.unix_mode.unwrap_or(0) & UNIX_TYPE_MASK) == UNIX_TYPE_SYMLINK;

        let segments = match validate_relative_entry_path(&raw_rec.name, is_dir_flag) {
            Ok(segs) => segs,
            Err(threat) => {
                report.threats.push(threat);
                continue;
            }
        };

        let target_path = join_segments(effective_dest, &segments);
        if let Err(threat) = check_lexical_and_canonical_containment(
            effective_dest,
            &target_path,
            &raw_rec.name,
        ) {
            report.threats.push(threat);
            continue;
        }

        if raw_rec.method != METHOD_STORE && raw_rec.method != METHOD_DEFLATE {
            report.threats.push(RestoreSecurityThreat {
                kind: RestoreSecurityThreatKind::UnsupportedCompressionMethod,
                entry_path: raw_rec.name.clone(),
                detail: format!("unsupported ZIP compression method {}", raw_rec.method),
            });
            continue;
        }

        running_uncompressed = running_uncompressed.saturating_add(raw_rec.uncompressed_size);
        running_compressed = running_compressed.saturating_add(raw_rec.compressed_size);

        if running_uncompressed > req.limits.max_uncompressed_bytes {
            report.threats.push(RestoreSecurityThreat {
                kind: RestoreSecurityThreatKind::ZipBombSizeLimitExceeded,
                entry_path: raw_rec.name.clone(),
                detail: format!(
                    "cumulative uncompressed size {running_uncompressed} exceeds limit {}",
                    req.limits.max_uncompressed_bytes
                ),
            });
            continue;
        }

        if let Some(threat) = check_compression_ratio(
            &raw_rec.name,
            raw_rec.uncompressed_size,
            raw_rec.compressed_size,
            &req.limits,
        ) {
            report.threats.push(threat);
            continue;
        }

        let data_offset = match read_lfh_data_offset(&mut file, raw_rec.local_header_offset) {
            Ok(off) => off,
            Err(detail) => {
                report.threats.push(make_threat(
                    RestoreSecurityThreatKind::CorruptArchiveStructure,
                    raw_rec.name.clone(),
                    detail,
                ));
                continue;
            }
        };

        let data_end = data_offset.saturating_add(raw_rec.compressed_size);
        if data_end > file_size {
            report.threats.push(make_threat(
                RestoreSecurityThreatKind::CorruptArchiveStructure,
                raw_rec.name.clone(),
                "entry compressed payload extends past archive EOF",
            ));
            continue;
        }

        let manifest_entry = manifest_map.get(&raw_rec.name);

        if is_symlink {
            let link_cap = raw_rec.uncompressed_size.clamp(4096, 64 * 1024);
            match read_zip_entry_to_vec(
                &mut file,
                data_offset,
                raw_rec.compressed_size,
                raw_rec.method,
                link_cap,
            ) {
                Ok((bytes, crc, _)) => {
                    if req.verify_checksums && crc != raw_rec.crc32 {
                        report.threats.push(make_threat(
                            RestoreSecurityThreatKind::ChecksumMismatch,
                            raw_rec.name.clone(),
                            format!(
                                "symlink CRC32 mismatch: expected {:08x}, got {:08x}",
                                raw_rec.crc32, crc
                            ),
                        ));
                        continue;
                    }
                    let Ok(target_str) = String::from_utf8(bytes) else {
                        report.threats.push(make_threat(
                            RestoreSecurityThreatKind::MaliciousSymlinkTarget,
                            raw_rec.name.clone(),
                            "symlink target is not valid UTF-8",
                        ));
                        continue;
                    };
                    register_planned_symlink(
                        raw_rec.name,
                        segments,
                        target_str,
                        raw_rec.modified_unix_secs,
                        raw_rec.unix_mode,
                        report,
                        &mut planned,
                    );
                }
                Err(detail) => {
                    report.threats.push(make_threat(
                        RestoreSecurityThreatKind::CorruptArchiveStructure,
                        raw_rec.name.clone(),
                        detail,
                    ));
                }
            }
        } else if is_dir_flag {
            report.dir_count = report.dir_count.saturating_add(1);
            planned.push(PlannedEntry {
                relative_path: raw_rec.name,
                relative_segments: segments,
                kind: PlannedEntryKind::Directory,
                uncompressed_size: 0,
                modified_unix_secs: raw_rec.modified_unix_secs,
                unix_mode: raw_rec.unix_mode,
                expected_sha256_hex: None,
                payload: PlannedPayload::Directory,
            });
        } else {
            let expected_sha256 = manifest_entry.and_then(|m| m.sha256_hex.clone());
            if req.verify_checksums {
                let entry_cap = req
                    .limits
                    .max_uncompressed_bytes
                    .min(raw_rec.uncompressed_size.saturating_add(1));
                match verify_zip_entry_stream(
                    &mut file,
                    data_offset,
                    raw_rec.compressed_size,
                    raw_rec.method,
                    entry_cap,
                ) {
                    Ok((actual_size, actual_crc, actual_sha)) => {
                        if actual_size != raw_rec.uncompressed_size {
                            report.threats.push(RestoreSecurityThreat {
                                kind: RestoreSecurityThreatKind::ZipBombSizeLimitExceeded,
                                entry_path: raw_rec.name.clone(),
                                detail: format!(
                                    "actual decompressed size {actual_size} differs from header {}",
                                    raw_rec.uncompressed_size
                                ),
                            });
                            continue;
                        }
                        if actual_crc != raw_rec.crc32 {
                            report.threats.push(RestoreSecurityThreat {
                                kind: RestoreSecurityThreatKind::ChecksumMismatch,
                                entry_path: raw_rec.name.clone(),
                                detail: format!(
                                    "CRC32 mismatch: expected {:08x}, got {:08x}",
                                    raw_rec.crc32, actual_crc
                                ),
                            });
                            continue;
                        }
                        if let Some(ref exp_sha) = expected_sha256 {
                            if !exp_sha.eq_ignore_ascii_case(&actual_sha) {
                                report.threats.push(RestoreSecurityThreat {
                                    kind: RestoreSecurityThreatKind::ChecksumMismatch,
                                    entry_path: raw_rec.name.clone(),
                                    detail: format!(
                                        "SHA-256 mismatch: expected {exp_sha}, got {actual_sha}"
                                    ),
                                });
                                continue;
                            }
                        }
                    }
                    Err(StreamVerifyError::SizeCapExceeded { limit }) => {
                        report.threats.push(RestoreSecurityThreat {
                            kind: RestoreSecurityThreatKind::ZipBombSizeLimitExceeded,
                            entry_path: raw_rec.name.clone(),
                            detail: format!("decompressed stream exceeded cap of {limit} bytes"),
                        });
                        continue;
                    }
                    Err(StreamVerifyError::Io(detail)) => {
                        report.threats.push(make_threat(
                            RestoreSecurityThreatKind::CorruptArchiveStructure,
                            raw_rec.name.clone(),
                            detail,
                        ));
                        continue;
                    }
                }
            }

            report.file_count = report.file_count.saturating_add(1);
            planned.push(PlannedEntry {
                relative_path: raw_rec.name,
                relative_segments: segments,
                kind: PlannedEntryKind::File,
                uncompressed_size: raw_rec.uncompressed_size,
                modified_unix_secs: raw_rec.modified_unix_secs,
                unix_mode: raw_rec.unix_mode,
                expected_sha256_hex: expected_sha256,
                payload: PlannedPayload::Zip {
                    data_offset,
                    compressed_size: raw_rec.compressed_size,
                    method: raw_rec.method,
                    expected_crc32: raw_rec.crc32,
                },
            });
        }
    }

    report.total_uncompressed_bytes = running_uncompressed;
    report.total_compressed_bytes = running_compressed;
    Ok(planned)
}

fn plan_copy_dir_source(
    dir_path: &Path,
    req: &RestoreRequest,
    effective_dest: &Path,
    report: &mut RestorePreflightReport,
) -> Result<Vec<PlannedEntry>, Box<RichError>> {
    let meta = fs::symlink_metadata(prepare_os_path(dir_path)).map_err(|e| {
        io_error_to_rich_error(
            &e,
            OperationStage::OpenSourceFile,
            FailureSide::Source,
            Some(dir_path),
            CleanupStatus::Clean,
        )
    })?;
    if !meta.is_dir() {
        return Err(Box::new(
            RichError::new(
                RichErrorCode::InvalidPathSyntax,
                ErrorSubsystem::RestoreEngine,
                OperationStage::PreflightValidation,
                FailureSide::Source,
                "restore.error.source_not_directory",
                "restore.remediation.choose_valid_source",
            )
            .with_path(dir_path)
            .with_technical_detail("copy restore source is not a directory"),
        ));
    }

    let manifest_path = dir_path.join(BACKUP_MANIFEST_FILENAME);
    let mut manifest_map: HashMap<String, RestoreManifestEntry> = HashMap::new();
    let mut manifest_symlinks: Vec<RestoreManifestEntry> = Vec::new();
    if fs::symlink_metadata(prepare_os_path(&manifest_path)).is_ok() {
        match fs::read(prepare_os_path(&manifest_path))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<RestoreBackupManifest>(&bytes).ok())
        {
            Some(manifest) => {
                report.manifest_present = true;
                for entry in manifest.entries {
                    if entry.symlink_target.is_some() {
                        manifest_symlinks.push(entry);
                    } else {
                        manifest_map.insert(entry.relative_path.clone(), entry);
                    }
                }
            }
            None => {
                report.threats.push(RestoreSecurityThreat {
                    kind: RestoreSecurityThreatKind::CorruptArchiveStructure,
                    entry_path: BACKUP_MANIFEST_FILENAME.to_string(),
                    detail: "troy_backup_manifest.json is unreadable or malformed JSON".to_string(),
                });
                return Ok(Vec::new());
            }
        }
    }

    let mut planned = Vec::new();
    let mut running_uncompressed = 0u64;
    let mut stack: Vec<(PathBuf, Vec<String>)> = vec![(dir_path.to_path_buf(), Vec::new())];

    while let Some((cur_dir, rel_segs)) = stack.pop() {
        let read_dir = fs::read_dir(prepare_os_path(&cur_dir))
            .map_err(|e| map_src_io(e, OperationStage::SourceDiscoveryWalk, &cur_dir))?;

        let mut children: Vec<fs::DirEntry> = Vec::new();
        for item in read_dir {
            let entry =
                item.map_err(|e| map_src_io(e, OperationStage::SourceDiscoveryWalk, &cur_dir))?;
            children.push(entry);
        }
        children.sort_by_key(fs::DirEntry::file_name);

        for child in children {
            if planned.len() >= req.limits.max_entry_count {
                report.threats.push(RestoreSecurityThreat {
                    kind: RestoreSecurityThreatKind::ZipBombEntryCountExceeded,
                    entry_path: cur_dir.to_string_lossy().into_owned(),
                    detail: format!(
                        "copy directory exceeds entry count limit {}",
                        req.limits.max_entry_count
                    ),
                });
                return Ok(planned);
            }

            let name = child.file_name().to_string_lossy().into_owned();
            if rel_segs.is_empty() && name == BACKUP_MANIFEST_FILENAME {
                continue;
            }
            let child_path = child.path();
            let child_meta = fs::symlink_metadata(prepare_os_path(&child_path))
                .map_err(|e| map_src_io(e, OperationStage::SourceDiscoveryWalk, &child_path))?;

            let mut next_segs = rel_segs.clone();
            next_segs.push(name);
            let rel_path_str = next_segs.join("/");

            let validated_segs =
                match validate_relative_entry_path(&rel_path_str, child_meta.is_dir()) {
                    Ok(s) => s,
                    Err(threat) => {
                        report.threats.push(threat);
                        continue;
                    }
                };
            let target_path = join_segments(effective_dest, &validated_segs);
            if let Err(threat) = check_lexical_and_canonical_containment(
                effective_dest,
                &target_path,
                &rel_path_str,
            ) {
                report.threats.push(threat);
                continue;
            }

            let mtime = child_meta.modified().ok().and_then(system_time_to_unix_secs);
            let unix_mode = extract_unix_mode(&child_meta);

            if child_meta.file_type().is_symlink() {
                match fs::read_link(prepare_os_path(&child_path)) {
                    Ok(link_target) => register_planned_symlink(
                        rel_path_str,
                        validated_segs,
                        link_target.to_string_lossy().into_owned(),
                        mtime,
                        unix_mode,
                        report,
                        &mut planned,
                    ),
                    Err(e) => report.threats.push(make_threat(
                        RestoreSecurityThreatKind::MaliciousSymlinkTarget,
                        rel_path_str,
                        format!("unable to read symlink target: {e}"),
                    )),
                }
            } else if child_meta.is_dir() {
                report.dir_count = report.dir_count.saturating_add(1);
                planned.push(PlannedEntry {
                    relative_path: rel_path_str,
                    relative_segments: validated_segs,
                    kind: PlannedEntryKind::Directory,
                    uncompressed_size: 0,
                    modified_unix_secs: mtime,
                    unix_mode,
                    expected_sha256_hex: None,
                    payload: PlannedPayload::Directory,
                });
                stack.push((child_path, next_segs));
            } else if child_meta.is_file() {
                let len = child_meta.len();
                running_uncompressed = running_uncompressed.saturating_add(len);
                if running_uncompressed > req.limits.max_uncompressed_bytes {
                    report.threats.push(RestoreSecurityThreat {
                        kind: RestoreSecurityThreatKind::ZipBombSizeLimitExceeded,
                        entry_path: rel_path_str,
                        detail: format!(
                            "total copy size {running_uncompressed} exceeds limit {}",
                            req.limits.max_uncompressed_bytes
                        ),
                    });
                    continue;
                }

                let m_entry = manifest_map.get(&rel_path_str);
                let expected_sha256 = m_entry.and_then(|m| m.sha256_hex.clone());
                if req.verify_checksums {
                    if let Some(m) = m_entry {
                        if let Err(threat) = verify_copy_file_against_manifest(
                            &child_path,
                            &rel_path_str,
                            m,
                        ) {
                            report.threats.push(threat);
                            continue;
                        }
                    }
                }

                report.file_count = report.file_count.saturating_add(1);
                planned.push(PlannedEntry {
                    relative_path: rel_path_str,
                    relative_segments: validated_segs,
                    kind: PlannedEntryKind::File,
                    uncompressed_size: len,
                    modified_unix_secs: m_entry.and_then(|m| m.modified_unix_secs).or(mtime),
                    unix_mode: m_entry.and_then(|m| m.unix_mode).or(unix_mode),
                    expected_sha256_hex: expected_sha256,
                    payload: PlannedPayload::CopyFile {
                        source_path: child_path,
                    },
                });
            }
        }
    }

    for m_sym in manifest_symlinks {
        let Some(ref target_str) = m_sym.symlink_target else {
            continue;
        };
        if planned
            .iter()
            .any(|p| p.relative_path == m_sym.relative_path)
        {
            continue;
        }
        let validated_segs = match validate_relative_entry_path(&m_sym.relative_path, false) {
            Ok(s) => s,
            Err(threat) => {
                report.threats.push(threat);
                continue;
            }
        };
        register_planned_symlink(
            m_sym.relative_path,
            validated_segs,
            target_str.clone(),
            m_sym.modified_unix_secs,
            m_sym.unix_mode,
            report,
            &mut planned,
        );
    }

    report.total_uncompressed_bytes = running_uncompressed;
    report.total_compressed_bytes = running_uncompressed;
    Ok(planned)
}

fn register_planned_symlink(
    relative_path: String,
    relative_segments: Vec<String>,
    target_str: String,
    modified_unix_secs: Option<i64>,
    unix_mode: Option<u32>,
    report: &mut RestorePreflightReport,
    planned: &mut Vec<PlannedEntry>,
) {
    if let Err(threat) = validate_symlink_target(&relative_path, &relative_segments, &target_str) {
        report.threats.push(threat);
        return;
    }
    report.symlink_count = report.symlink_count.saturating_add(1);
    planned.push(PlannedEntry {
        relative_path,
        relative_segments,
        kind: PlannedEntryKind::Symlink,
        uncompressed_size: target_str.len() as u64,
        modified_unix_secs,
        unix_mode,
        expected_sha256_hex: None,
        payload: PlannedPayload::Symlink { target: target_str },
    });
}

fn verify_copy_file_against_manifest(
    path: &Path,
    rel_path: &str,
    manifest: &RestoreManifestEntry,
) -> Result<(), RestoreSecurityThreat> {
    let mut file = File::open(prepare_os_path(path)).map_err(|e| {
        make_threat(
            RestoreSecurityThreatKind::CorruptArchiveStructure,
            rel_path,
            format!("failed to open source file for verification: {e}"),
        )
    })?;
    let (total, act_crc, act_sha) = drain_zip_stream(&mut file, u64::MAX, None).map_err(|e| {
        let msg = match e {
            StreamVerifyError::Io(m) => m,
            StreamVerifyError::SizeCapExceeded { limit } => format!("exceeded {limit}"),
        };
        make_threat(
            RestoreSecurityThreatKind::CorruptArchiveStructure,
            rel_path,
            format!("failed to read source file for verification: {msg}"),
        )
    })?;

    if manifest.size_bytes > 0 && total != manifest.size_bytes {
        return Err(make_threat(
            RestoreSecurityThreatKind::ChecksumMismatch,
            rel_path,
            format!(
                "file size mismatch: manifest={} actual={total}",
                manifest.size_bytes
            ),
        ));
    }
    if let Some(exp_crc) = manifest.crc32 {
        if act_crc != exp_crc {
            return Err(make_threat(
                RestoreSecurityThreatKind::ChecksumMismatch,
                rel_path,
                format!("CRC32 mismatch: expected {exp_crc:08x}, got {act_crc:08x}"),
            ));
        }
    }
    if let Some(ref exp_sha) = manifest.sha256_hex {
        if !exp_sha.eq_ignore_ascii_case(&act_sha) {
            return Err(make_threat(
                RestoreSecurityThreatKind::ChecksumMismatch,
                rel_path,
                format!("SHA-256 mismatch: expected {exp_sha}, got {act_sha}"),
            ));
        }
    }
    Ok(())
}

fn make_threat(
    kind: RestoreSecurityThreatKind,
    entry_path: impl Into<String>,
    detail: impl Into<String>,
) -> RestoreSecurityThreat {
    RestoreSecurityThreat {
        kind,
        entry_path: entry_path.into(),
        detail: detail.into(),
    }
}

fn validate_relative_entry_path(
    raw: &str,
    is_dir: bool,
) -> Result<Vec<String>, RestoreSecurityThreat> {
    if raw.is_empty() {
        return Err(make_threat(
            RestoreSecurityThreatKind::ZipSlipPathTraversal,
            raw,
            "archive entry path is empty",
        ));
    }
    if raw.as_bytes().contains(&0) {
        return Err(make_threat(
            RestoreSecurityThreatKind::NulByteInPath,
            raw,
            "archive entry path contains NUL byte",
        ));
    }

    if raw.starts_with('/')
        || raw.starts_with('\\')
        || raw.starts_with(r"\\?\")
        || raw.starts_with(r"\\.\")
    {
        return Err(make_threat(
            RestoreSecurityThreatKind::AbsoluteOrDrivePath,
            raw,
            "archive entry path is absolute or uses device prefix",
        ));
    }

    if has_drive_prefix_bytes(raw.as_bytes()) {
        return Err(make_threat(
            RestoreSecurityThreatKind::AbsoluteOrDrivePath,
            raw,
            "archive entry path contains Windows drive letter prefix",
        ));
    }

    let normalized = raw.replace('\\', "/");
    let trimmed = if is_dir {
        normalized.trim_end_matches('/')
    } else {
        normalized.as_str()
    };

    let mut segments = Vec::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(make_threat(
                RestoreSecurityThreatKind::ZipSlipPathTraversal,
                raw,
                "archive entry path contains parent directory traversal '..'",
            ));
        }
        if has_drive_prefix_bytes(seg.as_bytes()) {
            return Err(make_threat(
                RestoreSecurityThreatKind::AbsoluteOrDrivePath,
                raw,
                "archive entry segment contains drive prefix",
            ));
        }
        segments.push(seg.to_string());
    }

    if segments.is_empty() {
        return Err(make_threat(
            RestoreSecurityThreatKind::ZipSlipPathTraversal,
            raw,
            "archive entry path has no valid path components",
        ));
    }

    Ok(segments)
}

fn validate_symlink_target(
    entry_path: &str,
    entry_segments: &[String],
    target: &str,
) -> Result<(), RestoreSecurityThreat> {
    if target.is_empty() || target.as_bytes().contains(&0) {
        return Err(make_threat(
            RestoreSecurityThreatKind::MaliciousSymlinkTarget,
            entry_path,
            "symlink target is empty or contains NUL byte",
        ));
    }
    if target.starts_with('/')
        || target.starts_with('\\')
        || has_drive_prefix_bytes(target.as_bytes())
    {
        return Err(make_threat(
            RestoreSecurityThreatKind::MaliciousSymlinkTarget,
            entry_path,
            format!("symlink target must be relative, got: {target}"),
        ));
    }

    let mut depth: isize = entry_segments.len().saturating_sub(1) as isize;
    for seg in target.replace('\\', "/").split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            depth -= 1;
            if depth < 0 {
                return Err(make_threat(
                    RestoreSecurityThreatKind::MaliciousSymlinkTarget,
                    entry_path,
                    format!("symlink target escapes destination root: {target}"),
                ));
            }
        } else {
            if has_drive_prefix_bytes(seg.as_bytes()) {
                return Err(make_threat(
                    RestoreSecurityThreatKind::MaliciousSymlinkTarget,
                    entry_path,
                    format!("symlink target contains drive prefix: {target}"),
                ));
            }
            depth += 1;
        }
    }

    Ok(())
}

fn check_lexical_and_canonical_containment(
    dest_root: &Path,
    target_path: &Path,
    entry_name: &str,
) -> Result<(), RestoreSecurityThreat> {
    if let Ok(canon_root) = fs::canonicalize(prepare_os_path(dest_root)) {
        if let Some(resolved) = canonicalize_nearest_existing_ancestor(target_path) {
            if !resolved.starts_with(&canon_root) {
                return Err(RestoreSecurityThreat {
                    kind: RestoreSecurityThreatKind::ZipSlipPathTraversal,
                    entry_path: entry_name.to_string(),
                    detail: "canonical target path escapes destination root".to_string(),
                });
            }
        }
    }
    Ok(())
}

fn verify_target_within_dest(
    dest_root: &Path,
    target_path: &Path,
    entry_name: &str,
) -> Result<(), Box<RichError>> {
    check_lexical_and_canonical_containment(dest_root, target_path, entry_name).map_err(|threat| {
        Box::new(
            RichError::new(
                RichErrorCode::InvalidPathSyntax,
                ErrorSubsystem::RestoreEngine,
                OperationStage::PreflightValidation,
                FailureSide::Destination,
                "restore.error.zip_slip_blocked",
                "restore.remediation.inspect_archive",
            )
            .with_path(target_path)
            .with_technical_detail(threat.detail),
        )
    })
}

fn canonicalize_nearest_existing_ancestor(path: &Path) -> Option<PathBuf> {
    if let Ok(c) = fs::canonicalize(prepare_os_path(path)) {
        return Some(c);
    }
    let mut tail = Vec::new();
    let mut cur = path;
    while let Some(name) = cur.file_name() {
        tail.push(name.to_os_string());
        let parent = cur.parent()?;
        if parent.as_os_str().is_empty() {
            break;
        }
        if let Ok(canon_parent) = fs::canonicalize(prepare_os_path(parent)) {
            let mut out = canon_parent;
            for seg in tail.into_iter().rev() {
                out.push(seg);
            }
            return Some(out);
        }
        cur = parent;
    }
    None
}

fn check_compression_ratio(
    entry_name: &str,
    uncompressed: u64,
    compressed: u64,
    limits: &RestoreLimits,
) -> Option<RestoreSecurityThreat> {
    if uncompressed < limits.min_bytes_for_ratio_check {
        return None;
    }
    let ratio = if compressed == 0 {
        f64::INFINITY
    } else {
        uncompressed as f64 / compressed as f64
    };
    if ratio > limits.max_compression_ratio {
        Some(RestoreSecurityThreat {
            kind: RestoreSecurityThreatKind::ZipBombCompressionRatio,
            entry_path: entry_name.to_string(),
            detail: format!(
                "compression ratio {ratio:.1}:1 exceeds limit {:.1}:1 ({uncompressed} / {compressed} bytes)",
                limits.max_compression_ratio
            ),
        })
    } else {
        None
    }
}

fn resolve_conflict_target(
    raw_target: &Path,
    policy: RestoreConflictPolicy,
    summary: &mut RestoreSummary,
    journal: &mut RestoreRollbackJournal,
) -> Result<Option<PathBuf>, Box<RichError>> {
    let exists = fs::symlink_metadata(prepare_os_path(raw_target)).is_ok();
    if !exists {
        return Ok(Some(raw_target.to_path_buf()));
    }

    match policy {
        RestoreConflictPolicy::SkipExisting => {
            summary.skipped_files = summary.skipped_files.saturating_add(1);
            Ok(None)
        }
        RestoreConflictPolicy::RestoreToNewSubfolder => Ok(Some(raw_target.to_path_buf())),
        RestoreConflictPolicy::KeepBothRenamed => {
            let renamed = allocate_non_colliding_sibling(raw_target);
            summary.renamed_files = summary.renamed_files.saturating_add(1);
            Ok(Some(renamed))
        }
        RestoreConflictPolicy::TransactionalOverwrite => {
            let parent = raw_target
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            let final_name = raw_target
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "file".to_string());
            let pid = std::process::id();
            let seq = RESTORE_BAK_SEQ.fetch_add(1, Ordering::Relaxed);
            let bak_name = build_staging_filename(&final_name, pid, seq, "prev_bak");
            let prev_bak_path = parent.join(bak_name);

            let os_final = prepare_os_path(raw_target);
            let os_bak = prepare_os_path(&prev_bak_path);
            let no_cancel = AtomicBool::new(false);
            let outcome = execute_with_retry(
                OperationStage::ThreePhaseAtomicSwap,
                RetryProfile::P2LocalLock,
                &no_cancel,
                None,
                |_| fs::rename(&os_final, &os_bak),
            );
            outcome
                .result
                .map_err(|e| map_dest_io(e, OperationStage::ThreePhaseAtomicSwap, raw_target))?;

            journal.overwritten.push(OverwrittenBackup {
                final_path: raw_target.to_path_buf(),
                prev_bak_path,
            });
            summary.overwritten_files = summary.overwritten_files.saturating_add(1);
            Ok(Some(raw_target.to_path_buf()))
        }
    }
}

fn allocate_non_colliding_sibling(path: &Path) -> PathBuf {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "restored".to_string());
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().into_owned());

    for idx in 1u32..100_000 {
        let name = match &ext {
            Some(e) => format!("{stem} ({idx}).{e}"),
            None => format!("{stem} ({idx})"),
        };
        let candidate = parent.join(name);
        if fs::symlink_metadata(prepare_os_path(&candidate)).is_err() {
            return candidate;
        }
    }
    let seq = RESTORE_BAK_SEQ.fetch_add(1, Ordering::Relaxed);
    parent.join(format!("{stem} ({seq})"))
}

#[allow(clippy::too_many_arguments)]
fn write_entry_atomically(
    entry: &PlannedEntry,
    dest_path: &Path,
    zip_file: Option<&mut File>,
    req: &RestoreRequest,
    cancel: &AtomicBool,
    progress: &mut RestoreProgress,
    on_progress: &mut dyn FnMut(&RestoreProgress),
) -> Result<u64, Box<RichError>> {
    let mut tx = AtomicFileTransaction::create(dest_path)
        .map_err(|e| map_dest_io(e, OperationStage::CreateStagingTemp, dest_path))?;

    let mut expected_crc: Option<u32> = None;

    let written = match &entry.payload {
        PlannedPayload::Zip {
            data_offset,
            compressed_size,
            method,
            expected_crc32,
        } => {
            expected_crc = Some(*expected_crc32);
            let zf = zip_file.ok_or_else(|| {
                map_src_io(
                    io::Error::other("missing zip handle"),
                    OperationStage::ReadSourceStream,
                    dest_path,
                )
            })?;
            zf.seek(SeekFrom::Start(*data_offset))
                .map_err(|e| map_src_io(e, OperationStage::ReadSourceStream, dest_path))?;
            let mut limited = zf.take(*compressed_size);
            if *method == METHOD_STORE {
                stream_copy_checked(
                    &mut limited,
                    &mut tx,
                    entry.uncompressed_size,
                    cancel,
                    progress,
                    on_progress,
                    dest_path,
                )?
            } else {
                let mut decoder = DeflateDecoder::new(limited);
                stream_copy_checked(
                    &mut decoder,
                    &mut tx,
                    entry.uncompressed_size,
                    cancel,
                    progress,
                    on_progress,
                    dest_path,
                )?
            }
        }
        PlannedPayload::CopyFile { source_path } => {
            let mut src = File::open(prepare_os_path(source_path))
                .map_err(|e| map_src_io(e, OperationStage::OpenSourceFile, source_path))?;
            stream_copy_checked(
                &mut src,
                &mut tx,
                entry.uncompressed_size,
                cancel,
                progress,
                on_progress,
                dest_path,
            )?
        }
        PlannedPayload::Symlink { .. } | PlannedPayload::Directory => 0,
    };

    if cancel.load(Ordering::Acquire) {
        let _ = tx.abort();
        return Err(make_cancelled_error(dest_path, CleanupStatus::NotApplicable));
    }

    let receipt = tx
        .commit(AtomicCommitOptions {
            read_back_verify: req.read_back_verify,
            retry_profile: RetryProfile::P2LocalLock,
            cancel: Some(cancel),
        })
        .map_err(|e| {
            if cancel.load(Ordering::Acquire) {
                make_cancelled_error(dest_path, CleanupStatus::NotApplicable)
            } else {
                map_dest_io(e, OperationStage::ThreePhaseAtomicSwap, dest_path)
            }
        })?;

    if req.verify_checksums {
        verify_written_receipt(
            dest_path,
            receipt.crc32,
            &receipt.sha256_hex,
            expected_crc,
            entry.expected_sha256_hex.as_deref(),
        )?;
    }

    Ok(written)
}

fn verify_written_receipt(
    dest_path: &Path,
    actual_crc: u32,
    actual_sha: &str,
    expected_crc: Option<u32>,
    expected_sha: Option<&str>,
) -> Result<(), Box<RichError>> {
    if let Some(exp_crc) = expected_crc {
        if actual_crc != exp_crc {
            return Err(Box::new(
                RichError::new(
                    RichErrorCode::CorruptArchiveOrChecksumMismatch,
                    ErrorSubsystem::RestoreEngine,
                    OperationStage::VerifyArtifactIntegrity,
                    FailureSide::Source,
                    "restore.error.checksum_mismatch",
                    "restore.remediation.verify_backup",
                )
                .with_path(dest_path)
                .with_technical_detail(format!(
                    "post-write CRC32 mismatch: expected {exp_crc:08x}, got {actual_crc:08x}"
                )),
            ));
        }
    }
    if let Some(exp_sha) = expected_sha {
        if !exp_sha.eq_ignore_ascii_case(actual_sha) {
            return Err(Box::new(
                RichError::new(
                    RichErrorCode::CorruptArchiveOrChecksumMismatch,
                    ErrorSubsystem::RestoreEngine,
                    OperationStage::VerifyArtifactIntegrity,
                    FailureSide::Source,
                    "restore.error.checksum_mismatch",
                    "restore.remediation.verify_backup",
                )
                .with_path(dest_path)
                .with_technical_detail(format!(
                    "post-write SHA-256 mismatch: expected {exp_sha}, got {actual_sha}"
                )),
            ));
        }
    }
    Ok(())
}

fn ensure_parent_dir(
    effective_dest: &Path,
    resolved_target: &Path,
    journal: &mut RestoreRollbackJournal,
) -> Result<(), Box<RichError>> {
    if let Some(parent) = resolved_target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
    {
        if fs::symlink_metadata(prepare_os_path(parent)).is_err() {
            journal.record_created_dir_chain(effective_dest, parent);
            fs::create_dir_all(prepare_os_path(parent))
                .map_err(|e| map_dest_io(e, OperationStage::CreateStagingTemp, parent))?;
        }
    }
    Ok(())
}

fn map_src_io(err: io::Error, stage: OperationStage, path: &Path) -> Box<RichError> {
    io_error_to_rich_error(
        &err,
        stage,
        FailureSide::Source,
        Some(path),
        CleanupStatus::NotApplicable,
    )
}

fn map_dest_io(err: io::Error, stage: OperationStage, path: &Path) -> Box<RichError> {
    io_error_to_rich_error(
        &err,
        stage,
        FailureSide::Destination,
        Some(path),
        CleanupStatus::NotApplicable,
    )
}

fn stream_copy_checked(
    reader: &mut dyn Read,
    tx: &mut AtomicFileTransaction,
    expected_bytes: u64,
    cancel: &AtomicBool,
    progress: &mut RestoreProgress,
    on_progress: &mut dyn FnMut(&RestoreProgress),
    dest_path: &Path,
) -> Result<u64, Box<RichError>> {
    let mut buf = [0u8; STREAM_BUF_SIZE];
    let mut written = 0u64;

    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(make_cancelled_error(dest_path, CleanupStatus::NotApplicable));
        }

        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(map_src_io(e, OperationStage::ReadSourceStream, dest_path)),
        };

        written = written.saturating_add(n as u64);
        if written > expected_bytes {
            return Err(Box::new(
                RichError::new(
                    RichErrorCode::CorruptArchiveOrChecksumMismatch,
                    ErrorSubsystem::RestoreEngine,
                    OperationStage::WriteStagingStream,
                    FailureSide::Source,
                    "restore.error.zip_bomb_detected",
                    "restore.remediation.inspect_archive",
                )
                .with_path(dest_path)
                .with_technical_detail(format!(
                    "decompressed stream exceeded declared size {expected_bytes}"
                )),
            ));
        }

        tx.write_all(&buf[..n])
            .map_err(|e| map_dest_io(e, OperationStage::WriteStagingStream, dest_path))?;

        progress.completed_bytes = progress.completed_bytes.saturating_add(n as u64);
        on_progress(progress);
    }

    Ok(written)
}

fn create_validated_symlink(link_path: &Path, target: &str) -> Result<(), Box<RichError>> {
    let os_link = prepare_os_path(link_path);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, &os_link).map_err(|e| {
            io_error_to_rich_error(
                &e,
                OperationStage::WriteStagingStream,
                FailureSide::Destination,
                Some(link_path),
                CleanupStatus::NotApplicable,
            )
        })
    }
    #[cfg(windows)]
    {
        let res = std::os::windows::fs::symlink_file(target, &os_link);
        res.map_err(|e| {
            if e.raw_os_error() == Some(1314) {
                Box::new(
                    RichError::new(
                        RichErrorCode::ElevationRequiredOrCancelled,
                        ErrorSubsystem::RestoreEngine,
                        OperationStage::WriteStagingStream,
                        FailureSide::Destination,
                        "restore.error.symlink_privilege_required",
                        "restore.remediation.enable_developer_mode_or_admin",
                    )
                    .with_path(link_path)
                    .with_technical_detail(e.to_string()),
                )
            } else {
                map_dest_io(e, OperationStage::WriteStagingStream, link_path)
            }
        })
    }
}

fn apply_file_metadata(path: &Path, modified_unix_secs: Option<i64>, unix_mode: Option<u32>) {
    if let Some(secs) = modified_unix_secs {
        if let Some(st) = unix_secs_to_system_time(secs) {
            if let Ok(file) = OpenOptions::new().write(true).open(prepare_os_path(path)) {
                let _ = file.set_modified(st);
            }
        }
    }
    apply_unix_permissions(path, unix_mode, false);
}

fn apply_unix_permissions(path: &Path, unix_mode: Option<u32>, is_dir: bool) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Some(mode) = unix_mode {
            let perm_bits = mode & 0o7777;
            if perm_bits != 0 {
                let effective = if is_dir {
                    perm_bits | 0o700
                } else {
                    perm_bits
                };
                let _ = fs::set_permissions(path, fs::Permissions::from_mode(effective));
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (path, unix_mode, is_dir);
    }
}

fn extract_unix_mode(meta: &fs::Metadata) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Some(meta.permissions().mode())
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        None
    }
}

fn unix_secs_to_system_time(secs: i64) -> Option<SystemTime> {
    if secs >= 0 {
        UNIX_EPOCH.checked_add(Duration::from_secs(secs as u64))
    } else {
        UNIX_EPOCH.checked_sub(Duration::from_secs(secs.unsigned_abs()))
    }
}

fn system_time_to_unix_secs(st: SystemTime) -> Option<i64> {
    match st.duration_since(UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_secs()).ok(),
        Err(e) => i64::try_from(e.duration().as_secs()).ok().map(|v| -v),
    }
}

struct RawZipCdRecord {
    name: String,
    compressed_size: u64,
    uncompressed_size: u64,
    local_header_offset: u64,
    crc32: u32,
    method: u16,
    external_attrs: u32,
    unix_mode: Option<u32>,
    modified_unix_secs: Option<i64>,
}

enum ZipParseFailure {
    EntryCountExceeded { found: u64, limit: usize },
    Corrupt(String),
}

trait ReadSeek: Read + Seek {}
impl<T: Read + Seek> ReadSeek for T {}

fn parse_zip_central_directory(
    reader: &mut dyn ReadSeek,
    file_size: u64,
    max_entry_count: usize,
) -> Result<Vec<RawZipCdRecord>, ZipParseFailure> {
    if file_size < 22 {
        return Err(ZipParseFailure::Corrupt(
            "ZIP archive is smaller than minimum 22-byte EOCD record".to_string(),
        ));
    }

    let tail_len = file_size.min(65_577) as usize;
    let tail_start = file_size - tail_len as u64;
    reader
        .seek(SeekFrom::Start(tail_start))
        .map_err(|e| ZipParseFailure::Corrupt(e.to_string()))?;
    let mut tail = vec![0u8; tail_len];
    reader
        .read_exact(&mut tail)
        .map_err(|e| ZipParseFailure::Corrupt(e.to_string()))?;

    let eocd_sig_bytes = SIG_EOCD.to_le_bytes();
    let mut eocd_rel = None;
    let mut idx = tail_len.saturating_sub(22);
    loop {
        if tail[idx..idx + 4] == eocd_sig_bytes {
            let comment_len = usize::from(
                read_u16_le(&tail, idx + 20)
                    .map_err(|e| ZipParseFailure::Corrupt(e.to_string()))?,
            );
            if idx + 22 + comment_len == tail_len {
                eocd_rel = Some(idx);
                break;
            }
        }
        if idx == 0 {
            break;
        }
        idx -= 1;
    }

    let eocd_rel = eocd_rel.ok_or_else(|| {
        ZipParseFailure::Corrupt("ZIP End of Central Directory (EOCD) not found".to_string())
    })?;
    let eocd_abs = tail_start + eocd_rel as u64;

    let eocd_entries = u64::from(
        read_u16_le(&tail, eocd_rel + 10).map_err(|e| ZipParseFailure::Corrupt(e.to_string()))?,
    );
    let eocd_cd_size = u64::from(
        read_u32_le(&tail, eocd_rel + 12).map_err(|e| ZipParseFailure::Corrupt(e.to_string()))?,
    );
    let eocd_cd_offset = u64::from(
        read_u32_le(&tail, eocd_rel + 16).map_err(|e| ZipParseFailure::Corrupt(e.to_string()))?,
    );

    let needs_zip64 = eocd_entries == u64::from(u16::MAX)
        || eocd_cd_size == u64::from(u32::MAX)
        || eocd_cd_offset == u64::from(u32::MAX);

    let (entry_count, cd_size, cd_offset, cd_end_limit) = if eocd_abs >= 20 {
        let locator_abs = eocd_abs - 20;
        let loc_rel = (locator_abs - tail_start) as usize;
        let locator = &tail[loc_rel..loc_rel + 20];
        let sig = le_u32(locator, 0);
        if sig == SIG_ZIP64_LOCATOR {
            let z64_offset = le_u64(locator, 8);
            if z64_offset.saturating_add(56) > locator_abs {
                return Err(ZipParseFailure::Corrupt(
                    "ZIP64 EOCD offset points past ZIP64 locator".to_string(),
                ));
            }
            reader
                .seek(SeekFrom::Start(z64_offset))
                .map_err(|e| ZipParseFailure::Corrupt(e.to_string()))?;
            let mut z64 = [0u8; 56];
            reader
                .read_exact(&mut z64)
                .map_err(|e| ZipParseFailure::Corrupt(e.to_string()))?;
            if le_u32(&z64, 0) != SIG_ZIP64_EOCD {
                return Err(ZipParseFailure::Corrupt(
                    "invalid ZIP64 EOCD signature".to_string(),
                ));
            }
            let z64_entries = le_u64(&z64, 32);
            let z64_cd_size = le_u64(&z64, 40);
            let z64_cd_offset = le_u64(&z64, 48);
            (z64_entries, z64_cd_size, z64_cd_offset, z64_offset)
        } else if needs_zip64 {
            return Err(ZipParseFailure::Corrupt(
                "EOCD has ZIP64 sentinels but ZIP64 locator is missing".to_string(),
            ));
        } else {
            (eocd_entries, eocd_cd_size, eocd_cd_offset, eocd_abs)
        }
    } else if needs_zip64 {
        return Err(ZipParseFailure::Corrupt(
            "EOCD has ZIP64 sentinels in archive too small for ZIP64 locator".to_string(),
        ));
    } else {
        (eocd_entries, eocd_cd_size, eocd_cd_offset, eocd_abs)
    };

    if entry_count > max_entry_count as u64 {
        return Err(ZipParseFailure::EntryCountExceeded {
            found: entry_count,
            limit: max_entry_count,
        });
    }

    let cd_end = cd_offset
        .checked_add(cd_size)
        .ok_or_else(|| ZipParseFailure::Corrupt("ZIP Central Directory overflow".to_string()))?;
    if cd_end > cd_end_limit || cd_end > file_size {
        return Err(ZipParseFailure::Corrupt(
            "ZIP Central Directory extends past EOCD or file end".to_string(),
        ));
    }

    reader
        .seek(SeekFrom::Start(cd_offset))
        .map_err(|e| ZipParseFailure::Corrupt(e.to_string()))?;

    let mut records = Vec::with_capacity(entry_count as usize);
    let mut consumed = 0u64;
    let mut fixed = [0u8; 46];
    let mut var_buf = Vec::new();

    for _ in 0..entry_count {
        if consumed.saturating_add(46) > cd_size {
            return Err(ZipParseFailure::Corrupt(
                "ZIP Central Directory truncated mid-record".to_string(),
            ));
        }
        reader
            .read_exact(&mut fixed)
            .map_err(|e| ZipParseFailure::Corrupt(e.to_string()))?;
        if le_u32(&fixed, 0) != SIG_CD {
            return Err(ZipParseFailure::Corrupt(
                "invalid Central Directory entry signature".to_string(),
            ));
        }

        let version_made_by = le_u16(&fixed, 4);
        let method = le_u16(&fixed, 10);
        let dos_time = le_u16(&fixed, 12);
        let dos_date = le_u16(&fixed, 14);
        let crc32 = le_u32(&fixed, 16);
        let comp32 = le_u32(&fixed, 20);
        let uncomp32 = le_u32(&fixed, 24);
        let name_len = usize::from(le_u16(&fixed, 28));
        let extra_len = usize::from(le_u16(&fixed, 30));
        let comment_len = usize::from(le_u16(&fixed, 32));
        let external_attrs = le_u32(&fixed, 38);
        let lfh_offset32 = le_u32(&fixed, 42);

        let var_len = name_len + extra_len + comment_len;
        if consumed.saturating_add(46 + var_len as u64) > cd_size {
            return Err(ZipParseFailure::Corrupt(
                "ZIP Central Directory variable fields exceed cd_size".to_string(),
            ));
        }
        var_buf.resize(var_len, 0);
        reader
            .read_exact(&mut var_buf)
            .map_err(|e| ZipParseFailure::Corrupt(e.to_string()))?;
        consumed += 46 + var_len as u64;

        let name_slice = &var_buf[..name_len];
        let name = String::from_utf8(name_slice.to_vec())
            .map_err(|_| ZipParseFailure::Corrupt("ZIP entry filename is not valid UTF-8".to_string()))?;
        let extra_slice = &var_buf[name_len..name_len + extra_len];

        let need_uncomp = uncomp32 == u32::MAX;
        let need_comp = comp32 == u32::MAX;
        let need_offset = lfh_offset32 == u32::MAX;
        let (uncompressed_size, compressed_size, local_header_offset) =
            if need_uncomp || need_comp || need_offset {
                let z64 = parse_zip64_extra(extra_slice, need_uncomp, need_comp, need_offset)
                    .map_err(ZipParseFailure::Corrupt)?;
                (
                    z64.uncompressed.unwrap_or_else(|| u64::from(uncomp32)),
                    z64.compressed.unwrap_or_else(|| u64::from(comp32)),
                    z64.offset.unwrap_or_else(|| u64::from(lfh_offset32)),
                )
            } else {
                (
                    u64::from(uncomp32),
                    u64::from(comp32),
                    u64::from(lfh_offset32),
                )
            };

        let host_os = version_made_by >> 8;
        let unix_mode = if host_os == 3 {
            Some(external_attrs >> 16)
        } else {
            let candidate = external_attrs >> 16;
            if candidate != 0 {
                Some(candidate)
            } else {
                None
            }
        };

        let modified_unix_secs = parse_extended_timestamp_extra(extra_slice)
            .or_else(|| dos_datetime_to_unix_secs(dos_time, dos_date));

        records.push(RawZipCdRecord {
            name,
            compressed_size,
            uncompressed_size,
            local_header_offset,
            crc32,
            method,
            external_attrs,
            unix_mode,
            modified_unix_secs,
        });
    }

    Ok(records)
}

fn read_lfh_data_offset(reader: &mut dyn ReadSeek, lfh_offset: u64) -> Result<u64, String> {
    reader
        .seek(SeekFrom::Start(lfh_offset))
        .map_err(|e| format!("failed to seek to LFH at {lfh_offset}: {e}"))?;
    let mut lfh = [0u8; 30];
    reader
        .read_exact(&mut lfh)
        .map_err(|e| format!("truncated LFH at {lfh_offset}: {e}"))?;
    let sig = read_u32_le(&lfh, 0).map_err(|e| e.to_string())?;
    if sig != SIG_LFH {
        return Err(format!("invalid LFH signature at offset {lfh_offset}"));
    }
    let name_len = u64::from(read_u16_le(&lfh, 26).map_err(|e| e.to_string())?);
    let extra_len = u64::from(read_u16_le(&lfh, 28).map_err(|e| e.to_string())?);
    Ok(lfh_offset
        .saturating_add(30)
        .saturating_add(name_len)
        .saturating_add(extra_len))
}

fn drain_zip_stream(
    reader: &mut dyn Read,
    max_bytes: u64,
    mut collect: Option<&mut Vec<u8>>,
) -> Result<(u64, u32, String), StreamVerifyError> {
    let mut crc = Crc32Hasher::new();
    let mut sha = Sha256Hasher::new();
    let mut buf = [0u8; STREAM_BUF_SIZE];
    let mut total = 0u64;
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| StreamVerifyError::Io(e.to_string()))?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > max_bytes {
            return Err(StreamVerifyError::SizeCapExceeded { limit: max_bytes });
        }
        crc.update(&buf[..n]);
        sha.update(&buf[..n]);
        if let Some(ref mut out) = collect {
            out.extend_from_slice(&buf[..n]);
        }
    }
    Ok((total, crc.finalize(), sha.finalize_hex()))
}

fn read_zip_entry_to_vec(
    reader: &mut dyn ReadSeek,
    data_offset: u64,
    compressed_size: u64,
    method: u16,
    max_bytes: u64,
) -> Result<(Vec<u8>, u32, String), String> {
    reader
        .seek(SeekFrom::Start(data_offset))
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let mut limited = reader.take(compressed_size);
    let res = if method == METHOD_STORE {
        drain_zip_stream(&mut limited, max_bytes, Some(&mut out))
    } else {
        let mut dec = DeflateDecoder::new(limited);
        drain_zip_stream(&mut dec, max_bytes, Some(&mut out))
    };
    match res {
        Ok((_, crc, sha)) => Ok((out, crc, sha)),
        Err(StreamVerifyError::SizeCapExceeded { limit }) => {
            Err(format!("entry exceeded max buffer size {limit}"))
        }
        Err(StreamVerifyError::Io(msg)) => Err(msg),
    }
}

enum StreamVerifyError {
    SizeCapExceeded { limit: u64 },
    Io(String),
}

fn verify_zip_entry_stream(
    reader: &mut dyn ReadSeek,
    data_offset: u64,
    compressed_size: u64,
    method: u16,
    max_bytes: u64,
) -> Result<(u64, u32, String), StreamVerifyError> {
    reader
        .seek(SeekFrom::Start(data_offset))
        .map_err(|e| StreamVerifyError::Io(e.to_string()))?;
    let mut limited = reader.take(compressed_size);
    if method == METHOD_STORE {
        drain_zip_stream(&mut limited, max_bytes, None)
    } else {
        let mut dec = DeflateDecoder::new(limited);
        drain_zip_stream(&mut dec, max_bytes, None)
    }
}

struct Zip64ExtraFields {
    uncompressed: Option<u64>,
    compressed: Option<u64>,
    offset: Option<u64>,
}

fn parse_zip64_extra(
    extra: &[u8],
    need_uncomp: bool,
    need_comp: bool,
    need_offset: bool,
) -> Result<Zip64ExtraFields, String> {
    let mut cursor = 0usize;
    while cursor + 4 <= extra.len() {
        let header_id = read_u16_le(extra, cursor).map_err(|e| e.to_string())?;
        let data_size = usize::from(read_u16_le(extra, cursor + 2).map_err(|e| e.to_string())?);
        let data_start = cursor + 4;
        let data_end = data_start.saturating_add(data_size);
        if data_end > extra.len() {
            return Err("truncated ZIP extra field in Central Directory".to_string());
        }
        if header_id == EXTRA_ID_ZIP64 {
            let payload = &extra[data_start..data_end];
            let mut pos = 0usize;
            let uncompressed = if need_uncomp {
                let v = read_u64_le(payload, pos).map_err(|e| e.to_string())?;
                pos += 8;
                Some(v)
            } else {
                None
            };
            let compressed = if need_comp {
                let v = read_u64_le(payload, pos).map_err(|e| e.to_string())?;
                pos += 8;
                Some(v)
            } else {
                None
            };
            let offset = if need_offset {
                let v = read_u64_le(payload, pos).map_err(|e| e.to_string())?;
                Some(v)
            } else {
                None
            };
            return Ok(Zip64ExtraFields {
                uncompressed,
                compressed,
                offset,
            });
        }
        cursor = data_end;
    }
    Err("missing 0x0001 ZIP64 extra field for 32-bit sentinel".to_string())
}

fn parse_extended_timestamp_extra(extra: &[u8]) -> Option<i64> {
    let mut cursor = 0usize;
    while cursor + 4 <= extra.len() {
        let header_id = read_u16_le(extra, cursor).ok()?;
        let data_size = usize::from(read_u16_le(extra, cursor + 2).ok()?);
        let data_start = cursor + 4;
        let data_end = data_start.saturating_add(data_size);
        if data_end > extra.len() {
            return None;
        }
        if header_id == EXTRA_ID_EXTENDED_TIMESTAMP && data_size >= 5 {
            let flags = extra[data_start];
            if (flags & 0x01) != 0 {
                let mtime_raw = read_u32_le(extra, data_start + 1).ok()? as i32;
                return Some(i64::from(mtime_raw));
            }
        }
        cursor = data_end;
    }
    None
}

fn dos_datetime_to_unix_secs(dos_time: u16, dos_date: u16) -> Option<i64> {
    let day = i64::from(dos_date & 0x1F);
    let month = i64::from((dos_date >> 5) & 0x0F);
    let year = i64::from((dos_date >> 9) & 0x7F) + 1980;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let second = i64::from((dos_time & 0x1F) * 2);
    let minute = i64::from((dos_time >> 5) & 0x3F);
    let hour = i64::from((dos_time >> 11) & 0x1F);
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m_adj = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * m_adj + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hour * 3600 + minute * 60 + second)
}

fn has_drive_prefix_bytes(bytes: &[u8]) -> bool {
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn join_segments(root: &Path, segments: &[String]) -> PathBuf {
    let mut out = root.to_path_buf();
    for seg in segments {
        out.push(seg);
    }
    out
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

fn remove_file_with_retry(
    path: &Path,
    profile: RetryProfile,
    cancel: &AtomicBool,
) -> io::Result<()> {
    let outcome = execute_with_retry(
        OperationStage::UnlinkPermanent,
        profile,
        cancel,
        None,
        |_| match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        },
    );
    outcome.result
}

fn le_u16(slice: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([slice[offset], slice[offset + 1]])
}

fn le_u32(slice: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        slice[offset],
        slice[offset + 1],
        slice[offset + 2],
        slice[offset + 3],
    ])
}

fn le_u64(slice: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes([
        slice[offset],
        slice[offset + 1],
        slice[offset + 2],
        slice[offset + 3],
        slice[offset + 4],
        slice[offset + 5],
        slice[offset + 6],
        slice[offset + 7],
    ])
}

fn read_u16_le(slice: &[u8], offset: usize) -> io::Result<u16> {
    let bytes: [u8; 2] = slice
        .get(offset..offset + 2)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "truncated u16"))?;
    Ok(u16::from_le_bytes(bytes))
}

fn read_u32_le(slice: &[u8], offset: usize) -> io::Result<u32> {
    let bytes: [u8; 4] = slice
        .get(offset..offset + 4)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "truncated u32"))?;
    Ok(u32::from_le_bytes(bytes))
}

fn read_u64_le(slice: &[u8], offset: usize) -> io::Result<u64> {
    let bytes: [u8; 8] = slice
        .get(offset..offset + 8)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "truncated u64"))?;
    Ok(u64::from_le_bytes(bytes))
}

fn make_cancelled_error(path: &Path, cleanup: CleanupStatus) -> Box<RichError> {
    Box::new(
        RichError::new(
            RichErrorCode::CancelledByUser,
            ErrorSubsystem::RestoreEngine,
            OperationStage::WriteStagingStream,
            FailureSide::Destination,
            "restore.error.cancelled",
            "restore.remediation.retry",
        )
        .with_path(path)
        .with_integrity(DataIntegrityGuarantee::all_intact())
        .with_cleanup(cleanup)
        .with_technical_detail("restore operation cancelled by user"),
    )
}

fn io_error_to_rich_error(
    err: &io::Error,
    stage: OperationStage,
    side: FailureSide,
    path: Option<&Path>,
    cleanup: CleanupStatus,
) -> Box<RichError> {
    let classified = classify_os_io_error(err, stage);
    let mut rich = RichError::new(
        classified.code,
        ErrorSubsystem::RestoreEngine,
        stage,
        side,
        "restore.error.io_failed",
        "restore.remediation.check_permissions_and_space",
    )
    .with_integrity(DataIntegrityGuarantee::all_intact())
    .with_cleanup(cleanup)
    .with_technical_detail(err.to_string());
    if let Some(p) = path {
        rich = rich.with_path(p);
    }
    if let Some(pcode) = classified.platform_code {
        rich = rich.with_platform_code(pcode);
    }
    Box::new(rich)
}

fn threat_list_to_rich_error(dest: &Path, threats: &[RestoreSecurityThreat]) -> Box<RichError> {
    let first = &threats[0];
    let code = match first.kind {
        RestoreSecurityThreatKind::ZipSlipPathTraversal
        | RestoreSecurityThreatKind::AbsoluteOrDrivePath
        | RestoreSecurityThreatKind::NulByteInPath
        | RestoreSecurityThreatKind::MaliciousSymlinkTarget => RichErrorCode::InvalidPathSyntax,
        RestoreSecurityThreatKind::InsufficientDiskSpace => RichErrorCode::DiskFullEnospc,
        RestoreSecurityThreatKind::ZipBombEntryCountExceeded => RichErrorCode::ZipEntryLimitExceeded,
        RestoreSecurityThreatKind::ZipBombCompressionRatio
        | RestoreSecurityThreatKind::ZipBombSizeLimitExceeded
        | RestoreSecurityThreatKind::ChecksumMismatch
        | RestoreSecurityThreatKind::UnsupportedCompressionMethod
        | RestoreSecurityThreatKind::CorruptArchiveStructure => {
            RichErrorCode::CorruptArchiveOrChecksumMismatch
        }
    };
    let side = if first.kind == RestoreSecurityThreatKind::InsufficientDiskSpace {
        FailureSide::Destination
    } else {
        FailureSide::Source
    };
    let detail = threats
        .iter()
        .map(|t| format!("[{:?}] {}: {}", t.kind, t.entry_path, t.detail))
        .collect::<Vec<_>>()
        .join("; ");
    Box::new(
        RichError::new(
            code,
            ErrorSubsystem::RestoreEngine,
            OperationStage::PreflightValidation,
            side,
            "restore.error.preflight_blocked",
            "restore.remediation.inspect_archive",
        )
        .with_path(dest)
        .with_integrity(DataIntegrityGuarantee::all_intact())
        .with_cleanup(CleanupStatus::Clean)
        .with_technical_detail(detail),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zip_writer::{ZipCompressionLevel, ZipEntryMetadata, ZipStreamWriter};

    struct CustomZipEntrySpec<'a> {
        name: &'a str,
        payload: &'a [u8],
        method: u16,
        crc_override: u32,
        ext_attrs: u32,
        uncomp_override: Option<u32>,
    }

    struct CustomZipCdEntry {
        name_bytes: Vec<u8>,
        method: u16,
        crc: u32,
        comp_len: u32,
        uncomp_len: u32,
        ext_attrs: u32,
        lfh_offset: u32,
    }

    fn write_raw_zip_with_custom_entries(path: &Path, entries: &[CustomZipEntrySpec<'_>]) {
        let mut out = Vec::new();
        let mut cd_entries: Vec<CustomZipCdEntry> = Vec::new();
        for spec in entries {
            let lfh_offset = out.len() as u32;
            let comp_bytes = if spec.method == METHOD_DEFLATE {
                let mut enc = flate2::write::DeflateEncoder::new(
                    Vec::new(),
                    flate2::Compression::default(),
                );
                enc.write_all(spec.payload).unwrap();
                enc.finish().unwrap()
            } else {
                spec.payload.to_vec()
            };
            let crc = if spec.crc_override != 0 {
                spec.crc_override
            } else {
                let mut h = Crc32Hasher::new();
                h.update(spec.payload);
                h.finalize()
            };
            let comp_len = comp_bytes.len() as u32;
            let uncomp_len = spec.uncomp_override.unwrap_or(spec.payload.len() as u32);
            let name_bytes = spec.name.as_bytes();

            out.extend_from_slice(&SIG_LFH.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0x0800u16.to_le_bytes());
            out.extend_from_slice(&spec.method.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0x5421u16.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&comp_len.to_le_bytes());
            out.extend_from_slice(&uncomp_len.to_le_bytes());
            out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name_bytes);
            out.extend_from_slice(&comp_bytes);

            cd_entries.push(CustomZipCdEntry {
                name_bytes: name_bytes.to_vec(),
                method: spec.method,
                crc,
                comp_len,
                uncomp_len,
                ext_attrs: spec.ext_attrs,
                lfh_offset,
            });
        }

        let cd_offset = out.len() as u32;
        for rec in &cd_entries {
            out.extend_from_slice(&SIG_CD.to_le_bytes());
            out.extend_from_slice(&((3u16 << 8) | 45u16).to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0x0800u16.to_le_bytes());
            out.extend_from_slice(&rec.method.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0x5421u16.to_le_bytes());
            out.extend_from_slice(&rec.crc.to_le_bytes());
            out.extend_from_slice(&rec.comp_len.to_le_bytes());
            out.extend_from_slice(&rec.uncomp_len.to_le_bytes());
            out.extend_from_slice(&(rec.name_bytes.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&rec.ext_attrs.to_le_bytes());
            out.extend_from_slice(&rec.lfh_offset.to_le_bytes());
            out.extend_from_slice(&rec.name_bytes);
        }
        let cd_size = (out.len() as u32) - cd_offset;
        let count = cd_entries.len() as u16;
        out.extend_from_slice(&SIG_EOCD.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());

        fs::write(path, &out).unwrap();
    }

    fn create_sample_zip(path: &Path) {
        let f = File::create(path).unwrap();
        let mut zw = ZipStreamWriter::new(f);
        let meta = ZipEntryMetadata {
            modified_unix_secs: Some(1_700_000_000),
            unix_mode: Some(0o100_644),
            dos_attrs: 0,
            preserve_backslash: false,
            compute_sha256: true,
        };
        zw.write_directory("empty_dir/").unwrap();
        let d1 = zw
            .write_bytes_with_metadata(
                "docs/alpha.txt",
                b"hello stored world",
                ZipCompressionLevel::None,
                &meta,
            )
            .unwrap();
        let big_compressible = "compressible-line-0123456789\n".repeat(400);
        let d2 = zw
            .write_bytes_with_metadata(
                "docs/beta.txt",
                big_compressible.as_bytes(),
                ZipCompressionLevel::Medium,
                &meta,
            )
            .unwrap();

        let manifest = RestoreBackupManifest {
            version: 1,
            entries: vec![
                RestoreManifestEntry {
                    relative_path: "docs/alpha.txt".to_string(),
                    size_bytes: d1.uncompressed_size,
                    crc32: Some(d1.crc32),
                    sha256_hex: Some(troy_model::sha256_hex(b"hello stored world")),
                    modified_unix_secs: Some(1_700_000_000),
                    unix_mode: Some(0o100_644),
                    symlink_target: None,
                    is_dir: false,
                },
                RestoreManifestEntry {
                    relative_path: "docs/beta.txt".to_string(),
                    size_bytes: d2.uncompressed_size,
                    crc32: Some(d2.crc32),
                    sha256_hex: Some(troy_model::sha256_hex(big_compressible.as_bytes())),
                    modified_unix_secs: Some(1_700_000_000),
                    unix_mode: Some(0o100_644),
                    symlink_target: None,
                    is_dir: false,
                },
            ],
        };
        let manifest_bytes = serde_json::to_vec(&manifest).unwrap();
        zw.write_bytes(
            BACKUP_MANIFEST_FILENAME,
            &manifest_bytes,
            ZipCompressionLevel::None,
        )
        .unwrap();
        zw.finish().unwrap();
    }

    #[test]
    fn test_restore_engine_blocks_zip_slip_bomb_and_rolls_back() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dest = tmp.path().join("dest");
        fs::create_dir_all(&dest).unwrap();

        let slip_zip = tmp.path().join("zip_slip.zip");
        write_raw_zip_with_custom_entries(
            &slip_zip,
            &[
                CustomZipEntrySpec {
                    name: "../../evil.dll",
                    payload: b"malicious",
                    method: METHOD_STORE,
                    crc_override: 0,
                    ext_attrs: 0o100_644 << 16,
                    uncomp_override: None,
                },
                CustomZipEntrySpec {
                    name: r"C:\evil.dll",
                    payload: b"drive",
                    method: METHOD_STORE,
                    crc_override: 0,
                    ext_attrs: 0o100_644 << 16,
                    uncomp_override: None,
                },
                CustomZipEntrySpec {
                    name: "sub/bad_link",
                    payload: b"../../../etc/passwd",
                    method: METHOD_STORE,
                    crc_override: 0,
                    ext_attrs: UNIX_TYPE_SYMLINK << 16,
                    uncomp_override: None,
                },
            ],
        );
        let slip_req = RestoreRequest::new(RestoreSource::ZipArchive(slip_zip), dest.clone());
        let slip_report = preflight_restore(&slip_req).unwrap();
        assert!(!slip_report.is_safe());
        assert!(slip_report
            .threats
            .iter()
            .any(|t| t.kind == RestoreSecurityThreatKind::ZipSlipPathTraversal));
        assert!(slip_report
            .threats
            .iter()
            .any(|t| t.kind == RestoreSecurityThreatKind::AbsoluteOrDrivePath));
        assert!(slip_report
            .threats
            .iter()
            .any(|t| t.kind == RestoreSecurityThreatKind::MaliciousSymlinkTarget));
        let slip_err = execute_restore(&slip_req, &AtomicBool::new(false), |_| {}).unwrap_err();
        assert_eq!(slip_err.code, RichErrorCode::InvalidPathSyntax);
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 0);

        let bad_crc_zip = tmp.path().join("bad_crc.zip");
        write_raw_zip_with_custom_entries(
            &bad_crc_zip,
            &[CustomZipEntrySpec {
                name: "ok.txt",
                payload: b"payload",
                method: METHOD_STORE,
                crc_override: 0xDEAD_BEEF,
                ext_attrs: 0o100_644 << 16,
                uncomp_override: None,
            }],
        );
        let crc_req = RestoreRequest::new(RestoreSource::ZipArchive(bad_crc_zip), dest.clone());
        let crc_report = preflight_restore(&crc_req).unwrap();
        assert!(crc_report
            .threats
            .iter()
            .any(|t| t.kind == RestoreSecurityThreatKind::ChecksumMismatch));
        assert_eq!(
            execute_restore(&crc_req, &AtomicBool::new(false), |_| {})
                .unwrap_err()
                .code,
            RichErrorCode::CorruptArchiveOrChecksumMismatch
        );

        let bomb_zip = tmp.path().join("bomb.zip");
        let zeroes = vec![0u8; 256 * 1024];
        write_raw_zip_with_custom_entries(
            &bomb_zip,
            &[CustomZipEntrySpec {
                name: "zero.bin",
                payload: &zeroes,
                method: METHOD_DEFLATE,
                crc_override: 0,
                ext_attrs: 0o100_644 << 16,
                uncomp_override: None,
            }],
        );
        let bomb_req = RestoreRequest::new(RestoreSource::ZipArchive(bomb_zip.clone()), dest.clone());
        let bomb_report = preflight_restore(&bomb_req).unwrap();
        assert!(bomb_report
            .threats
            .iter()
            .any(|t| t.kind == RestoreSecurityThreatKind::ZipBombCompressionRatio));

        let mut space_req = RestoreRequest::new(RestoreSource::ZipArchive(bomb_zip), dest.clone());
        space_req.limits.max_compression_ratio = 10_000.0;
        space_req.available_space_override = Some(1024);
        let space_report = preflight_restore(&space_req).unwrap();
        assert!(space_report
            .threats
            .iter()
            .any(|t| t.kind == RestoreSecurityThreatKind::InsufficientDiskSpace));
        assert_eq!(
            execute_restore(&space_req, &AtomicBool::new(false), |_| {})
                .unwrap_err()
                .code,
            RichErrorCode::DiskFullEnospc
        );

        let rollback_zip = tmp.path().join("rollback.zip");
        let f = File::create(&rollback_zip).unwrap();
        let mut zw = ZipStreamWriter::new(f);
        zw.write_bytes("first.txt", b"new-first", ZipCompressionLevel::None)
            .unwrap();
        zw.write_bytes("second.txt", b"new-second", ZipCompressionLevel::Medium)
            .unwrap();
        zw.finish().unwrap();

        let existing_first = dest.join("first.txt");
        let existing_second = dest.join("second.txt");
        fs::write(&existing_first, b"original-first-safe").unwrap();
        fs::write(&existing_second, b"original-second-safe").unwrap();

        let mut rb_req = RestoreRequest::new(RestoreSource::ZipArchive(rollback_zip), dest.clone());
        rb_req.conflict_policy = RestoreConflictPolicy::TransactionalOverwrite;
        let cancel = AtomicBool::new(false);
        let rb_err = execute_restore(&rb_req, &cancel, |prog| {
            if prog.completed_files >= 1 {
                cancel.store(true, Ordering::Release);
            }
        })
        .unwrap_err();
        assert_eq!(rb_err.code, RichErrorCode::CancelledByUser);
        assert!(rb_err.integrity.originals_intact);
        assert!(rb_err.integrity.previous_artifact_intact);
        assert_eq!(fs::read(&existing_first).unwrap(), b"original-first-safe");
        assert_eq!(fs::read(&existing_second).unwrap(), b"original-second-safe");

        for entry in fs::read_dir(&dest).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            assert!(!name.contains(".troy_part"), "leftover part: {name}");
            assert!(!name.contains(".prev_bak"), "leftover bak: {name}");
        }
    }

    #[test]
    fn restore_zip_store_deflate_and_all_four_conflict_policies() {
        let tmp = tempfile::TempDir::new().unwrap();
        let zip_path = tmp.path().join("backup.zip");
        create_sample_zip(&zip_path);

        let dest = tmp.path().join("out");
        fs::create_dir_all(dest.join("docs")).unwrap();
        fs::write(dest.join("docs").join("alpha.txt"), b"pre-existing-alpha").unwrap();

        let req_skip = RestoreRequest::new(RestoreSource::ZipArchive(zip_path.clone()), dest.clone());
        let pre = preflight_restore(&req_skip).unwrap();
        assert!(pre.is_safe());
        assert!(pre.manifest_present);
        assert_eq!(pre.file_count, 2);
        assert_eq!(pre.dir_count, 1);
        assert_eq!(pre.conflicting_files.len(), 1);

        let mut progress_ticks = 0usize;
        let sum_skip = execute_restore(&req_skip, &AtomicBool::new(false), |_| {
            progress_ticks += 1;
        })
        .unwrap();
        assert!(progress_ticks >= 2);
        assert_eq!(sum_skip.skipped_files, 1);
        assert_eq!(sum_skip.restored_files, 1);
        assert_eq!(sum_skip.restored_dirs, 1);
        assert_eq!(
            fs::read(dest.join("docs").join("alpha.txt")).unwrap(),
            b"pre-existing-alpha"
        );
        assert!(dest.join("empty_dir").is_dir());
        assert!(fs::read_to_string(dest.join("docs").join("beta.txt"))
            .unwrap()
            .starts_with("compressible-line-"));

        let mut req_keep = RestoreRequest::new(RestoreSource::ZipArchive(zip_path.clone()), dest.clone());
        req_keep.conflict_policy = RestoreConflictPolicy::KeepBothRenamed;
        let sum_keep = execute_restore(&req_keep, &AtomicBool::new(false), |_| {}).unwrap();
        assert_eq!(sum_keep.renamed_files, 2);
        assert_eq!(
            fs::read(dest.join("docs").join("alpha (1).txt")).unwrap(),
            b"hello stored world"
        );
        assert!(dest.join("docs").join("beta (1).txt").exists());

        let mut req_over = RestoreRequest::new(RestoreSource::ZipArchive(zip_path.clone()), dest.clone());
        req_over.conflict_policy = RestoreConflictPolicy::TransactionalOverwrite;
        req_over.read_back_verify = true;
        let sum_over = execute_restore(&req_over, &AtomicBool::new(false), |_| {}).unwrap();
        assert_eq!(sum_over.overwritten_files, 2);
        assert_eq!(
            fs::read(dest.join("docs").join("alpha.txt")).unwrap(),
            b"hello stored world"
        );
        for entry in fs::read_dir(dest.join("docs")).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            assert!(!name.contains(".prev_bak"));
            assert!(!name.contains(".troy_part"));
        }

        let mut req_sub = RestoreRequest::new(RestoreSource::ZipArchive(zip_path.clone()), dest.clone());
        req_sub.conflict_policy = RestoreConflictPolicy::RestoreToNewSubfolder;
        let sum_sub = execute_restore(&req_sub, &AtomicBool::new(false), |_| {}).unwrap();
        assert_eq!(sum_sub.effective_destination, dest.join("backup_restored"));
        assert_eq!(
            fs::read(sum_sub.effective_destination.join("docs").join("alpha.txt")).unwrap(),
            b"hello stored world"
        );

        let sum_sub2 = execute_restore(&req_sub, &AtomicBool::new(false), |_| {}).unwrap();
        assert_eq!(
            sum_sub2.effective_destination,
            dest.join("backup_restored_1")
        );
    }

    #[test]
    fn restore_copy_directory_with_manifest_verification_and_tamper_detection() {
        let tmp = tempfile::TempDir::new().unwrap();
        let src_dir = tmp.path().join("copy_backup");
        fs::create_dir_all(src_dir.join("nested").join("empty_sub")).unwrap();
        let payload = b"important copy backup data";
        fs::write(src_dir.join("nested").join("data.bin"), payload).unwrap();

        let mut crc = Crc32Hasher::new();
        crc.update(payload);
        let manifest = RestoreBackupManifest {
            version: 1,
            entries: vec![RestoreManifestEntry {
                relative_path: "nested/data.bin".to_string(),
                size_bytes: payload.len() as u64,
                crc32: Some(crc.finalize()),
                sha256_hex: Some(troy_model::sha256_hex(payload)),
                modified_unix_secs: Some(1_700_000_000),
                unix_mode: Some(0o100_644),
                symlink_target: None,
                is_dir: false,
            }],
        };
        fs::write(
            src_dir.join(BACKUP_MANIFEST_FILENAME),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();

        let dest = tmp.path().join("restored_copy");
        let req = RestoreRequest::new(RestoreSource::CopyDirectory(src_dir.clone()), dest.clone());
        let pre = preflight_restore(&req).unwrap();
        assert!(pre.is_safe());
        assert!(pre.manifest_present);
        assert_eq!(pre.file_count, 1);

        let sum = execute_restore(&req, &AtomicBool::new(false), |_| {}).unwrap();
        assert_eq!(sum.restored_files, 1);
        assert_eq!(fs::read(dest.join("nested").join("data.bin")).unwrap(), payload);
        assert!(dest.join("nested").join("empty_sub").is_dir());

        fs::write(src_dir.join("nested").join("data.bin"), b"tampered copy backup data!").unwrap();
        let tampered_pre = preflight_restore(&req).unwrap();
        assert!(!tampered_pre.is_safe());
        assert!(tampered_pre
            .threats
            .iter()
            .any(|t| t.kind == RestoreSecurityThreatKind::ChecksumMismatch));
    }

    #[test]
    fn restore_validation_edge_cases_and_helpers() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dummy_zip = tmp.path().join("empty.zip");
        fs::write(&dummy_zip, b"not-a-zip").unwrap();

        let bad_dest = RestoreRequest::new(
            RestoreSource::ZipArchive(dummy_zip.clone()),
            PathBuf::from(r"\\.\PhysicalDrive0"),
        );
        assert_eq!(
            preflight_restore(&bad_dest).unwrap_err().code,
            RichErrorCode::DeviceNamespaceBlocked
        );

        let empty_dest = RestoreRequest::new(
            RestoreSource::ZipArchive(dummy_zip.clone()),
            PathBuf::from(""),
        );
        assert_eq!(
            preflight_restore(&empty_dest).unwrap_err().code,
            RichErrorCode::InvalidPathSyntax
        );

        let file_as_dest = tmp.path().join("not_dir.txt");
        fs::write(&file_as_dest, b"x").unwrap();
        let file_dest_req = RestoreRequest::new(
            RestoreSource::ZipArchive(dummy_zip.clone()),
            file_as_dest,
        );
        assert_eq!(
            preflight_restore(&file_dest_req).unwrap_err().code,
            RichErrorCode::InvalidPathSyntax
        );

        let mut bad_sub = RestoreRequest::new(
            RestoreSource::ZipArchive(dummy_zip.clone()),
            tmp.path().join("dest_sub"),
        );
        bad_sub.conflict_policy = RestoreConflictPolicy::RestoreToNewSubfolder;
        bad_sub.subfolder_name = Some("../escape".to_string());
        assert_eq!(
            preflight_restore(&bad_sub).unwrap_err().code,
            RichErrorCode::InvalidPathSyntax
        );

        let corrupt_pre = preflight_restore(&RestoreRequest::new(
            RestoreSource::ZipArchive(dummy_zip.clone()),
            tmp.path().join("dest_corrupt"),
        ))
        .unwrap();
        assert!(corrupt_pre
            .threats
            .iter()
            .any(|t| t.kind == RestoreSecurityThreatKind::CorruptArchiveStructure));

        let pre_cancelled = AtomicBool::new(true);
        let cancel_err = execute_restore(
            &RestoreRequest::new(RestoreSource::ZipArchive(dummy_zip), tmp.path().join("c")),
            &pre_cancelled,
            |_| {},
        )
        .unwrap_err();
        assert_eq!(cancel_err.code, RichErrorCode::CancelledByUser);

        assert!(validate_relative_entry_path("a\0b", false).is_err());
        assert!(validate_relative_entry_path("/abs/file", false).is_err());
        assert!(validate_relative_entry_path(r"\\?\C:\x", false).is_err());
        assert!(validate_relative_entry_path("a/C:/b", false).is_err());
        assert!(validate_relative_entry_path("", false).is_err());
        assert!(validate_relative_entry_path("./", true).is_err());
        assert_eq!(
            validate_relative_entry_path("dir/./sub/file.txt", false).unwrap(),
            vec!["dir", "sub", "file.txt"]
        );

        assert!(validate_symlink_target("a/link", &["a".into(), "link".into()], "../ok").is_ok());
        assert!(
            validate_symlink_target("a/link", &["a".into(), "link".into()], "../../escape").is_err()
        );
        assert!(
            validate_symlink_target("a/link", &["a".into(), "link".into()], "/etc/passwd").is_err()
        );
        assert!(validate_symlink_target("a/link", &["a".into(), "link".into()], "").is_err());
        assert!(
            validate_symlink_target("a/link", &["a".into(), "link".into()], "C:\\win").is_err()
        );

        assert!(dos_datetime_to_unix_secs(0, (1 << 5) | 1).is_some());
        assert!(dos_datetime_to_unix_secs(0, 0).is_none());
        assert!(unix_secs_to_system_time(1_700_000_000).is_some());
        assert!(unix_secs_to_system_time(-10).is_some());

        let bad_method_zip = tmp.path().join("bad_method.zip");
        write_raw_zip_with_custom_entries(
            &bad_method_zip,
            &[CustomZipEntrySpec {
                name: "x.bin",
                payload: b"1234",
                method: 99,
                crc_override: 0,
                ext_attrs: 0o100_644 << 16,
                uncomp_override: None,
            }],
        );
        let bm_pre = preflight_restore(&RestoreRequest::new(
            RestoreSource::ZipArchive(bad_method_zip),
            tmp.path().join("bm_dest"),
        ))
        .unwrap();
        assert!(bm_pre
            .threats
            .iter()
            .any(|t| t.kind == RestoreSecurityThreatKind::UnsupportedCompressionMethod));

        let limit_zip = tmp.path().join("entry_limit.zip");
        write_raw_zip_with_custom_entries(
            &limit_zip,
            &[
                CustomZipEntrySpec {
                    name: "a.txt",
                    payload: b"a",
                    method: METHOD_STORE,
                    crc_override: 0,
                    ext_attrs: 0o100_644 << 16,
                    uncomp_override: None,
                },
                CustomZipEntrySpec {
                    name: "b.txt",
                    payload: b"b",
                    method: METHOD_STORE,
                    crc_override: 0,
                    ext_attrs: 0o100_644 << 16,
                    uncomp_override: None,
                },
            ],
        );
        let mut lim_req = RestoreRequest::new(
            RestoreSource::ZipArchive(limit_zip.clone()),
            tmp.path().join("lim_dest"),
        );
        lim_req.limits.max_entry_count = 1;
        let lim_pre = preflight_restore(&lim_req).unwrap();
        assert!(lim_pre
            .threats
            .iter()
            .any(|t| t.kind == RestoreSecurityThreatKind::ZipBombEntryCountExceeded));
        assert_eq!(
            execute_restore(&lim_req, &AtomicBool::new(false), |_| {})
                .unwrap_err()
                .code,
            RichErrorCode::ZipEntryLimitExceeded
        );

        let mut size_lim_req = RestoreRequest::new(
            RestoreSource::ZipArchive(limit_zip),
            tmp.path().join("size_lim_dest"),
        );
        size_lim_req.limits.max_uncompressed_bytes = 1;
        let size_pre = preflight_restore(&size_lim_req).unwrap();
        assert!(size_pre
            .threats
            .iter()
            .any(|t| t.kind == RestoreSecurityThreatKind::ZipBombSizeLimitExceeded));
    }

    #[test]
    fn restore_serde_roundtrip_and_zip64_parsing() {
        let req = RestoreRequest {
            source: RestoreSource::ZipArchive(PathBuf::from("a.zip")),
            destination_dir: PathBuf::from("dest"),
            conflict_policy: RestoreConflictPolicy::KeepBothRenamed,
            subfolder_name: Some("sub".to_string()),
            verify_checksums: true,
            read_back_verify: true,
            restore_metadata: true,
            limits: RestoreLimits::default(),
            available_space_override: Some(1024),
        };
        let req_json = serde_json::to_string(&req).unwrap();
        let req_back: RestoreRequest = serde_json::from_str(&req_json).unwrap();
        assert_eq!(req, req_back);

        let report = RestorePreflightReport {
            effective_destination: PathBuf::from("dest"),
            file_count: 1,
            dir_count: 0,
            symlink_count: 0,
            total_uncompressed_bytes: 10,
            total_compressed_bytes: 10,
            available_space_bytes: Some(100),
            conflicting_files: vec![PathBuf::from("dest/a.txt")],
            threats: vec![RestoreSecurityThreat {
                kind: RestoreSecurityThreatKind::ChecksumMismatch,
                entry_path: "a.txt".to_string(),
                detail: "mismatch".to_string(),
            }],
            manifest_present: true,
            checksums_verified: true,
        };
        let rep_back: RestorePreflightReport =
            serde_json::from_str(&serde_json::to_string(&report).unwrap()).unwrap();
        assert_eq!(report, rep_back);

        let prog = RestoreProgress {
            total_files: 2,
            completed_files: 1,
            skipped_files: 0,
            total_bytes: 20,
            completed_bytes: 10,
            current_entry: "a.txt".to_string(),
        };
        let prog_back: RestoreProgress =
            serde_json::from_str(&serde_json::to_string(&prog).unwrap()).unwrap();
        assert_eq!(prog, prog_back);

        let summary = RestoreSummary {
            effective_destination: PathBuf::from("dest"),
            restored_files: 1,
            restored_dirs: 1,
            restored_symlinks: 0,
            skipped_files: 0,
            renamed_files: 0,
            overwritten_files: 0,
            total_bytes_restored: 10,
            restored_paths: vec![PathBuf::from("dest/a.txt")],
        };
        let sum_back: RestoreSummary =
            serde_json::from_str(&serde_json::to_string(&summary).unwrap()).unwrap();
        assert_eq!(summary, sum_back);

        assert!(!format!("{:?}", req_back.clone()).is_empty());
        assert!(!format!("{:?}", RestoreSource::CopyDirectory(PathBuf::from("d")).clone()).is_empty());
        assert!(!format!("{:?}", RestoreLimits::default()).is_empty());
        assert!(!format!("{:?}", report.clone()).is_empty());
        assert!(!format!("{:?}", prog.clone()).is_empty());
        assert!(!format!("{:?}", summary.clone()).is_empty());

        let payload = b"zip64-payload-data";
        let mut h = Crc32Hasher::new();
        h.update(payload);
        let crc = h.finalize();
        let name = b"z64/item.txt";
        let mut out = Vec::new();
        let lfh_offset = 0u64;
        out.extend_from_slice(&SIG_LFH.to_le_bytes());
        out.extend_from_slice(&45u16.to_le_bytes());
        out.extend_from_slice(&0x0800u16.to_le_bytes());
        out.extend_from_slice(&METHOD_STORE.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0x5421u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name);
        out.extend_from_slice(payload);

        let cd_offset = out.len() as u64;
        let mut extra = Vec::new();
        extra.extend_from_slice(&EXTRA_ID_ZIP64.to_le_bytes());
        extra.extend_from_slice(&24u16.to_le_bytes());
        extra.extend_from_slice(&(payload.len() as u64).to_le_bytes());
        extra.extend_from_slice(&(payload.len() as u64).to_le_bytes());
        extra.extend_from_slice(&lfh_offset.to_le_bytes());

        out.extend_from_slice(&SIG_CD.to_le_bytes());
        out.extend_from_slice(&((3u16 << 8) | 45u16).to_le_bytes());
        out.extend_from_slice(&45u16.to_le_bytes());
        out.extend_from_slice(&0x0800u16.to_le_bytes());
        out.extend_from_slice(&METHOD_STORE.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0x5421u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&u32::MAX.to_le_bytes());
        out.extend_from_slice(&u32::MAX.to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&(extra.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(0o100_644u32 << 16).to_le_bytes());
        out.extend_from_slice(&u32::MAX.to_le_bytes());
        out.extend_from_slice(name);
        out.extend_from_slice(&extra);

        let cd_size = (out.len() as u64) - cd_offset;
        let z64_eocd_offset = out.len() as u64;
        out.extend_from_slice(&SIG_ZIP64_EOCD.to_le_bytes());
        out.extend_from_slice(&44u64.to_le_bytes());
        out.extend_from_slice(&((3u16 << 8) | 45u16).to_le_bytes());
        out.extend_from_slice(&45u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&1u64.to_le_bytes());
        out.extend_from_slice(&1u64.to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());

        out.extend_from_slice(&SIG_ZIP64_LOCATOR.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&z64_eocd_offset.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());

        out.extend_from_slice(&SIG_EOCD.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&u16::MAX.to_le_bytes());
        out.extend_from_slice(&u16::MAX.to_le_bytes());
        out.extend_from_slice(&u32::MAX.to_le_bytes());
        out.extend_from_slice(&u32::MAX.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());

        let tmp = tempfile::TempDir::new().unwrap();
        let z64_path = tmp.path().join("zip64.zip");
        fs::write(&z64_path, &out).unwrap();
        let dest = tmp.path().join("z64_out");
        let z64_req = RestoreRequest::new(RestoreSource::ZipArchive(z64_path), dest.clone());
        let sum = execute_restore(&z64_req, &AtomicBool::new(false), |_| {}).unwrap();
        assert_eq!(sum.restored_files, 1);
        assert_eq!(fs::read(dest.join("z64").join("item.txt")).unwrap(), payload);
    }

    #[test]
    fn restore_corrupt_zip_forged_headers_and_copy_dir_edge_cases() {
        let tmp = tempfile::TempDir::new().unwrap();

        let forged_zip = tmp.path().join("forged.zip");
        let real_data = b"this payload is much longer than 4 bytes";
        write_raw_zip_with_custom_entries(
            &forged_zip,
            &[CustomZipEntrySpec {
                name: "forged.txt",
                payload: real_data,
                method: METHOD_DEFLATE,
                crc_override: 0,
                ext_attrs: 0o100_644 << 16,
                uncomp_override: Some(4),
            }],
        );
        let forged_pre = preflight_restore(&RestoreRequest::new(
            RestoreSource::ZipArchive(forged_zip),
            tmp.path().join("f_out"),
        ))
        .unwrap();
        assert!(forged_pre
            .threats
            .iter()
            .any(|t| t.kind == RestoreSecurityThreatKind::ZipBombSizeLimitExceeded));

        let bad_sym_zip = tmp.path().join("bad_sym.zip");
        write_raw_zip_with_custom_entries(
            &bad_sym_zip,
            &[
                CustomZipEntrySpec {
                    name: "sym_bad_crc",
                    payload: b"rel_target",
                    method: METHOD_DEFLATE,
                    crc_override: 0x1234_5678,
                    ext_attrs: UNIX_TYPE_SYMLINK << 16,
                    uncomp_override: None,
                },
                CustomZipEntrySpec {
                    name: "sym_bad_utf8",
                    payload: &[0xFF, 0xFE],
                    method: METHOD_STORE,
                    crc_override: 0,
                    ext_attrs: UNIX_TYPE_SYMLINK << 16,
                    uncomp_override: None,
                },
            ],
        );
        let bs_pre = preflight_restore(&RestoreRequest::new(
            RestoreSource::ZipArchive(bad_sym_zip),
            tmp.path().join("bs_out"),
        ))
        .unwrap();
        assert!(bs_pre
            .threats
            .iter()
            .any(|t| t.kind == RestoreSecurityThreatKind::ChecksumMismatch));
        assert!(bs_pre
            .threats
            .iter()
            .any(|t| t.kind == RestoreSecurityThreatKind::MaliciousSymlinkTarget));

        let sha_zip = tmp.path().join("sha_mismatch.zip");
        let bad_manifest = RestoreBackupManifest {
            version: 1,
            entries: vec![RestoreManifestEntry {
                relative_path: "a.txt".to_string(),
                size_bytes: 3,
                crc32: None,
                sha256_hex: Some("0000000000000000000000000000000000000000000000000000000000000000".to_string()),
                modified_unix_secs: None,
                unix_mode: None,
                symlink_target: None,
                is_dir: false,
            }],
        };
        let manifest_bytes = serde_json::to_vec(&bad_manifest).unwrap();
        write_raw_zip_with_custom_entries(
            &sha_zip,
            &[
                CustomZipEntrySpec {
                    name: BACKUP_MANIFEST_FILENAME,
                    payload: &manifest_bytes,
                    method: METHOD_DEFLATE,
                    crc_override: 0,
                    ext_attrs: 0o100_644 << 16,
                    uncomp_override: None,
                },
                CustomZipEntrySpec {
                    name: "a.txt",
                    payload: b"abc",
                    method: METHOD_STORE,
                    crc_override: 0,
                    ext_attrs: 0o100_644 << 16,
                    uncomp_override: None,
                },
            ],
        );
        let sha_pre = preflight_restore(&RestoreRequest::new(
            RestoreSource::ZipArchive(sha_zip),
            tmp.path().join("sha_out"),
        ))
        .unwrap();
        assert!(sha_pre
            .threats
            .iter()
            .any(|t| t.kind == RestoreSecurityThreatKind::ChecksumMismatch));

        let missing_dir = tmp.path().join("does_not_exist");
        assert!(preflight_restore(&RestoreRequest::new(
            RestoreSource::CopyDirectory(missing_dir),
            tmp.path().join("d1"),
        ))
        .is_err());

        let file_src = tmp.path().join("plain_file.txt");
        fs::write(&file_src, b"hi").unwrap();
        assert_eq!(
            preflight_restore(&RestoreRequest::new(
                RestoreSource::CopyDirectory(file_src),
                tmp.path().join("d2"),
            ))
            .unwrap_err()
            .code,
            RichErrorCode::InvalidPathSyntax
        );

        let bad_manifest_dir = tmp.path().join("bad_manifest_dir");
        fs::create_dir_all(&bad_manifest_dir).unwrap();
        fs::write(bad_manifest_dir.join(BACKUP_MANIFEST_FILENAME), b"{broken json").unwrap();
        let bm_pre = preflight_restore(&RestoreRequest::new(
            RestoreSource::CopyDirectory(bad_manifest_dir),
            tmp.path().join("d3"),
        ))
        .unwrap();
        assert!(bm_pre
            .threats
            .iter()
            .any(|t| t.kind == RestoreSecurityThreatKind::CorruptArchiveStructure));

        let copy_sym_dir = tmp.path().join("copy_sym_dir");
        fs::create_dir_all(&copy_sym_dir).unwrap();
        fs::write(copy_sym_dir.join("README"), b"readme-v2").unwrap();
        let sym_manifest = RestoreBackupManifest {
            version: 1,
            entries: vec![
                RestoreManifestEntry {
                    relative_path: "bad_sym".to_string(),
                    size_bytes: 0,
                    crc32: None,
                    sha256_hex: None,
                    modified_unix_secs: None,
                    unix_mode: None,
                    symlink_target: Some("../../outside".to_string()),
                    is_dir: false,
                },
                RestoreManifestEntry {
                    relative_path: "README".to_string(),
                    size_bytes: 9,
                    crc32: None,
                    sha256_hex: Some("deadbeef".to_string()),
                    modified_unix_secs: None,
                    unix_mode: None,
                    symlink_target: None,
                    is_dir: false,
                },
            ],
        };
        fs::write(
            copy_sym_dir.join(BACKUP_MANIFEST_FILENAME),
            serde_json::to_vec(&sym_manifest).unwrap(),
        )
        .unwrap();
        let cs_pre = preflight_restore(&RestoreRequest::new(
            RestoreSource::CopyDirectory(copy_sym_dir.clone()),
            tmp.path().join("d4"),
        ))
        .unwrap();
        assert!(cs_pre
            .threats
            .iter()
            .any(|t| t.kind == RestoreSecurityThreatKind::MaliciousSymlinkTarget));
        assert!(cs_pre
            .threats
            .iter()
            .any(|t| t.kind == RestoreSecurityThreatKind::ChecksumMismatch));

        fs::remove_file(copy_sym_dir.join(BACKUP_MANIFEST_FILENAME)).unwrap();
        let mut copy_lim_req = RestoreRequest::new(
            RestoreSource::CopyDirectory(copy_sym_dir.clone()),
            tmp.path().join("d5"),
        );
        copy_lim_req.limits.max_uncompressed_bytes = 2;
        assert!(preflight_restore(&copy_lim_req)
            .unwrap()
            .threats
            .iter()
            .any(|t| t.kind == RestoreSecurityThreatKind::ZipBombSizeLimitExceeded));

        let mut copy_cnt_req = RestoreRequest::new(
            RestoreSource::CopyDirectory(copy_sym_dir.clone()),
            tmp.path().join("d6"),
        );
        copy_cnt_req.limits.max_entry_count = 0;
        assert!(preflight_restore(&copy_cnt_req)
            .unwrap()
            .threats
            .iter()
            .any(|t| t.kind == RestoreSecurityThreatKind::ZipBombEntryCountExceeded));

        let rename_dest = tmp.path().join("rename_noext");
        fs::create_dir_all(&rename_dest).unwrap();
        fs::write(rename_dest.join("README"), b"old-readme").unwrap();
        let mut ren_req = RestoreRequest::new(
            RestoreSource::CopyDirectory(copy_sym_dir.clone()),
            rename_dest.clone(),
        );
        ren_req.conflict_policy = RestoreConflictPolicy::KeepBothRenamed;
        let ren_sum = execute_restore(&ren_req, &AtomicBool::new(false), |_| {}).unwrap();
        assert_eq!(ren_sum.renamed_files, 1);
        assert_eq!(fs::read(rename_dest.join("README (1)")).unwrap(), b"readme-v2");

        let mut custom_sub_req = RestoreRequest::new(
            RestoreSource::CopyDirectory(copy_sym_dir.clone()),
            rename_dest.clone(),
        );
        custom_sub_req.conflict_policy = RestoreConflictPolicy::RestoreToNewSubfolder;
        custom_sub_req.subfolder_name = Some("custom_folder".to_string());
        let cs_sum = execute_restore(&custom_sub_req, &AtomicBool::new(false), |_| {}).unwrap();
        assert_eq!(cs_sum.effective_destination, rename_dest.join("custom_folder"));

        let rb_new_dest = tmp.path().join("rb_new_dest");
        fs::write(copy_sym_dir.join("second.txt"), b"second-file").unwrap();
        let cancel_new = AtomicBool::new(false);
        let rb_new_req = RestoreRequest::new(
            RestoreSource::CopyDirectory(copy_sym_dir),
            rb_new_dest.clone(),
        );
        let rb_new_err = execute_restore(&rb_new_req, &cancel_new, |p| {
            if p.completed_files >= 1 {
                cancel_new.store(true, Ordering::Release);
            }
        })
        .unwrap_err();
        assert_eq!(rb_new_err.code, RichErrorCode::CancelledByUser);
        assert!(!rb_new_dest.exists());

        assert!(check_compression_ratio("zero.bin", 100_000, 0, &RestoreLimits::default()).is_some());
        assert!(parse_zip64_extra(&[0x01, 0x00, 0x08, 0x00], true, false, false).is_err());
        assert!(parse_zip64_extra(&[0x99, 0x00, 0x00, 0x00], true, false, false).is_err());
        assert!(parse_extended_timestamp_extra(&[0x55, 0x54, 0x05, 0x00, 0x01, 1, 0, 0, 0]).is_some());
        assert!(parse_extended_timestamp_extra(&[0x55, 0x54, 0x10, 0x00]).is_none());
        assert!(dos_datetime_to_unix_secs(0xFFFF, (1 << 5) | 1).is_none());
        let io_e = io::Error::from_raw_os_error(5);
        let rich_e = io_error_to_rich_error(
            &io_e,
            OperationStage::OpenSourceFile,
            FailureSide::Source,
            Some(Path::new("x")),
            CleanupStatus::Clean,
        );
        assert!(rich_e.platform_code.is_some());

        assert!(verify_written_receipt(Path::new("x"), 1, "aa", Some(2), None).is_err());
        assert!(verify_written_receipt(Path::new("x"), 1, "aa", Some(1), Some("bb")).is_err());
        assert!(verify_written_receipt(Path::new("x"), 1, "aa", Some(1), Some("AA")).is_ok());

        let mut short_cur = io::Cursor::new(vec![0u8; 10]);
        assert!(parse_zip_central_directory(&mut short_cur, 10, 10).is_err());

        let mut no_eocd = io::Cursor::new(vec![0u8; 64]);
        assert!(parse_zip_central_directory(&mut no_eocd, 64, 10).is_err());

        let mut eocd_z64_missing_loc = vec![0u8; 22];
        eocd_z64_missing_loc[0..4].copy_from_slice(&SIG_EOCD.to_le_bytes());
        eocd_z64_missing_loc[10..12].copy_from_slice(&u16::MAX.to_le_bytes());
        assert!(parse_zip_central_directory(
            &mut io::Cursor::new(&eocd_z64_missing_loc),
            22,
            10
        )
        .is_err());

        let mut bad_loc_buf = vec![0u8; 64];
        let eocd_pos = 42;
        bad_loc_buf[eocd_pos..eocd_pos + 4].copy_from_slice(&SIG_EOCD.to_le_bytes());
        bad_loc_buf[eocd_pos + 10..eocd_pos + 12].copy_from_slice(&u16::MAX.to_le_bytes());
        assert!(parse_zip_central_directory(&mut io::Cursor::new(&bad_loc_buf), 64, 10).is_err());

        let mut bad_z64_sig = vec![0u8; 120];
        let z64_loc = 120 - 22 - 20;
        bad_z64_sig[z64_loc..z64_loc + 4].copy_from_slice(&SIG_ZIP64_LOCATOR.to_le_bytes());
        bad_z64_sig[z64_loc + 8..z64_loc + 16].copy_from_slice(&0u64.to_le_bytes());
        bad_z64_sig[120 - 22..120 - 18].copy_from_slice(&SIG_EOCD.to_le_bytes());
        assert!(parse_zip_central_directory(&mut io::Cursor::new(&bad_z64_sig), 120, 10).is_err());

        let mut bad_lfh = io::Cursor::new(vec![0u8; 40]);
        assert!(read_lfh_data_offset(&mut bad_lfh, 0).is_err());

        let sym_zip = tmp.path().join("valid_sym.zip");
        write_raw_zip_with_custom_entries(
            &sym_zip,
            &[
                CustomZipEntrySpec {
                    name: "dir/target.txt",
                    payload: b"hello-target",
                    method: METHOD_STORE,
                    crc_override: 0,
                    ext_attrs: 0o100_644 << 16,
                    uncomp_override: None,
                },
                CustomZipEntrySpec {
                    name: "dir/link.txt",
                    payload: b"target.txt",
                    method: METHOD_STORE,
                    crc_override: 0,
                    ext_attrs: UNIX_TYPE_SYMLINK << 16,
                    uncomp_override: None,
                },
            ],
        );
        let sym_dest = tmp.path().join("sym_out");
        let sym_req = RestoreRequest::new(RestoreSource::ZipArchive(sym_zip), sym_dest.clone());
        let sym_pre = preflight_restore(&sym_req).unwrap();
        assert!(sym_pre.is_safe());
        assert_eq!(sym_pre.symlink_count, 1);
        match execute_restore(&sym_req, &AtomicBool::new(false), |_| {}) {
            Ok(s) => assert_eq!(s.restored_symlinks, 1),
            Err(e) => assert_eq!(e.code, RichErrorCode::ElevationRequiredOrCancelled),
        }

        let sc_target = tmp.path().join("sc_out.bin");
        let mut sc_tx = AtomicFileTransaction::create(&sc_target).unwrap();
        let mut sc_prog = RestoreProgress {
            total_files: 1,
            completed_files: 0,
            skipped_files: 0,
            total_bytes: 2,
            completed_bytes: 0,
            current_entry: "sc".to_string(),
        };
        let sc_err = stream_copy_checked(
            &mut io::Cursor::new(b"too-many-bytes"),
            &mut sc_tx,
            2,
            &AtomicBool::new(false),
            &mut sc_prog,
            &mut |_| {},
            &sc_target,
        )
        .unwrap_err();
        assert_eq!(sc_err.code, RichErrorCode::CorruptArchiveOrChecksumMismatch);
        let _ = sc_tx.abort();

        let mut sc_tx2 = AtomicFileTransaction::create(&sc_target).unwrap();
        let sc_cancel = stream_copy_checked(
            &mut io::Cursor::new(b"abc"),
            &mut sc_tx2,
            3,
            &AtomicBool::new(true),
            &mut sc_prog,
            &mut |_| {},
            &sc_target,
        )
        .unwrap_err();
        assert_eq!(sc_cancel.code, RichErrorCode::CancelledByUser);
        let _ = sc_tx2.abort();

        let minimal_req_json = r#"{"source":{"ZipArchive":"x.zip"},"destination_dir":"out"}"#;
        let parsed_min: RestoreRequest = serde_json::from_str(minimal_req_json).unwrap();
        assert!(parsed_min.verify_checksums);
        assert!(parsed_min.restore_metadata);
        assert_eq!(parsed_min.conflict_policy, RestoreConflictPolicy::SkipExisting);

        let crc_copy_dir = tmp.path().join("crc_copy_dir");
        fs::create_dir_all(&crc_copy_dir).unwrap();
        fs::write(crc_copy_dir.join("f.bin"), b"12345").unwrap();
        let crc_manifest = RestoreBackupManifest {
            version: 1,
            entries: vec![
                RestoreManifestEntry {
                    relative_path: "f.bin".to_string(),
                    size_bytes: 5,
                    crc32: Some(0xDEAD_BEEF),
                    sha256_hex: None,
                    modified_unix_secs: None,
                    unix_mode: None,
                    symlink_target: None,
                    is_dir: false,
                },
                RestoreManifestEntry {
                    relative_path: "ok_sym".to_string(),
                    size_bytes: 0,
                    crc32: None,
                    sha256_hex: None,
                    modified_unix_secs: None,
                    unix_mode: None,
                    symlink_target: Some("f.bin".to_string()),
                    is_dir: false,
                },
            ],
        };
        fs::write(
            crc_copy_dir.join(BACKUP_MANIFEST_FILENAME),
            serde_json::to_vec(&crc_manifest).unwrap(),
        )
        .unwrap();
        let crc_pre = preflight_restore(&RestoreRequest::new(
            RestoreSource::CopyDirectory(crc_copy_dir),
            tmp.path().join("crc_out"),
        ))
        .unwrap();
        assert_eq!(crc_pre.symlink_count, 1);
        assert!(crc_pre
            .threats
            .iter()
            .any(|t| t.kind == RestoreSecurityThreatKind::ChecksumMismatch));

        let mut bad_z64_off = vec![0u8; 64];
        bad_z64_off[22..26].copy_from_slice(&SIG_ZIP64_LOCATOR.to_le_bytes());
        bad_z64_off[30..38].copy_from_slice(&999u64.to_le_bytes());
        bad_z64_off[42..46].copy_from_slice(&SIG_EOCD.to_le_bytes());
        assert!(parse_zip_central_directory(&mut io::Cursor::new(&bad_z64_off), 64, 10).is_err());

        let mut bad_cd_bounds = vec![0u8; 44];
        bad_cd_bounds[22..26].copy_from_slice(&SIG_EOCD.to_le_bytes());
        bad_cd_bounds[32..34].copy_from_slice(&1u16.to_le_bytes());
        bad_cd_bounds[34..38].copy_from_slice(&100u32.to_le_bytes());
        assert!(parse_zip_central_directory(&mut io::Cursor::new(&bad_cd_bounds), 44, 10).is_err());

        let mut trunc_cd = vec![0u8; 44];
        trunc_cd[22..26].copy_from_slice(&SIG_EOCD.to_le_bytes());
        trunc_cd[32..34].copy_from_slice(&1u16.to_le_bytes());
        trunc_cd[34..38].copy_from_slice(&10u32.to_le_bytes());
        assert!(parse_zip_central_directory(&mut io::Cursor::new(&trunc_cd), 44, 10).is_err());

        let mut bad_cd_sig = vec![0u8; 80];
        bad_cd_sig[58..62].copy_from_slice(&SIG_EOCD.to_le_bytes());
        bad_cd_sig[68..70].copy_from_slice(&1u16.to_le_bytes());
        bad_cd_sig[70..74].copy_from_slice(&50u32.to_le_bytes());
        assert!(parse_zip_central_directory(&mut io::Cursor::new(&bad_cd_sig), 80, 10).is_err());

        let mut bad_var_len = vec![0u8; 80];
        bad_var_len[0..4].copy_from_slice(&SIG_CD.to_le_bytes());
        bad_var_len[28..30].copy_from_slice(&100u16.to_le_bytes());
        bad_var_len[58..62].copy_from_slice(&SIG_EOCD.to_le_bytes());
        bad_var_len[68..70].copy_from_slice(&1u16.to_le_bytes());
        bad_var_len[70..74].copy_from_slice(&50u32.to_le_bytes());
        assert!(parse_zip_central_directory(&mut io::Cursor::new(&bad_var_len), 80, 10).is_err());

        let mut bad_utf8_cd = vec![0u8; 80];
        bad_utf8_cd[0..4].copy_from_slice(&SIG_CD.to_le_bytes());
        bad_utf8_cd[28..30].copy_from_slice(&2u16.to_le_bytes());
        bad_utf8_cd[46] = 0xFF;
        bad_utf8_cd[47] = 0xFE;
        bad_utf8_cd[58..62].copy_from_slice(&SIG_EOCD.to_le_bytes());
        bad_utf8_cd[68..70].copy_from_slice(&1u16.to_le_bytes());
        bad_utf8_cd[70..74].copy_from_slice(&48u32.to_le_bytes());
        assert!(parse_zip_central_directory(&mut io::Cursor::new(&bad_utf8_cd), 80, 10).is_err());

        let man_dbg = format!("{:?}", crc_manifest.clone());
        assert!(!man_dbg.is_empty());

        let _ = map_src_io(io::Error::other("s"), OperationStage::OpenSourceFile, Path::new("s"));
        let _ = map_dest_io(io::Error::other("d"), OperationStage::WriteStagingStream, Path::new("d"));
        assert!(validate_symlink_target("a/l", &["a".into(), "l".into()], "sub/C:/x").is_err());

        let outside = tmp.path().join("outside_root");
        let inner_root = tmp.path().join("inner_root");
        fs::create_dir_all(&outside).unwrap();
        fs::create_dir_all(&inner_root).unwrap();
        assert!(verify_target_within_dest(&inner_root, &outside.join("x"), "x").is_err());

        let short_claim_zip = tmp.path().join("short_claim.zip");
        write_raw_zip_with_custom_entries(
            &short_claim_zip,
            &[CustomZipEntrySpec {
                name: "short.txt",
                payload: b"123",
                method: METHOD_STORE,
                crc_override: 0,
                ext_attrs: 0o100_644 << 16,
                uncomp_override: Some(100),
            }],
        );
        let sc_pre = preflight_restore(&RestoreRequest::new(
            RestoreSource::ZipArchive(short_claim_zip),
            tmp.path().join("sc_dest"),
        ))
        .unwrap();
        assert!(sc_pre
            .threats
            .iter()
            .any(|t| t.kind == RestoreSecurityThreatKind::ZipBombSizeLimitExceeded));

        let size_mismatch_manifest = RestoreManifestEntry {
            relative_path: "f.bin".to_string(),
            size_bytes: 999,
            crc32: None,
            sha256_hex: None,
            modified_unix_secs: None,
            unix_mode: None,
            symlink_target: None,
            is_dir: false,
        };
        let f_tmp = tmp.path().join("size_m.bin");
        fs::write(&f_tmp, b"123").unwrap();
        assert!(verify_copy_file_against_manifest(&f_tmp, "f.bin", &size_mismatch_manifest).is_err());
        assert!(verify_copy_file_against_manifest(
            &tmp.path().join("missing_m.bin"),
            "missing_m.bin",
            &size_mismatch_manifest
        )
        .is_err());

        for policy in [
            RestoreConflictPolicy::SkipExisting,
            RestoreConflictPolicy::RestoreToNewSubfolder,
            RestoreConflictPolicy::KeepBothRenamed,
            RestoreConflictPolicy::TransactionalOverwrite,
        ] {
            let j = serde_json::to_string(&policy).unwrap();
            assert_eq!(serde_json::from_str::<RestoreConflictPolicy>(&j).unwrap(), policy);
            assert!(!format!("{policy:?}").is_empty());
        }
        for kind in [
            RestoreSecurityThreatKind::ZipSlipPathTraversal,
            RestoreSecurityThreatKind::AbsoluteOrDrivePath,
            RestoreSecurityThreatKind::NulByteInPath,
            RestoreSecurityThreatKind::ZipBombCompressionRatio,
            RestoreSecurityThreatKind::ZipBombSizeLimitExceeded,
            RestoreSecurityThreatKind::ZipBombEntryCountExceeded,
            RestoreSecurityThreatKind::InsufficientDiskSpace,
            RestoreSecurityThreatKind::MaliciousSymlinkTarget,
            RestoreSecurityThreatKind::ChecksumMismatch,
            RestoreSecurityThreatKind::UnsupportedCompressionMethod,
            RestoreSecurityThreatKind::CorruptArchiveStructure,
        ] {
            let j = serde_json::to_string(&kind).unwrap();
            assert_eq!(serde_json::from_str::<RestoreSecurityThreatKind>(&j).unwrap(), kind);
            assert!(!format!("{kind:?}").is_empty());
        }
        let def_man = RestoreBackupManifest::default();
        assert_eq!(
            serde_json::from_str::<RestoreBackupManifest>(&serde_json::to_string(&def_man).unwrap()).unwrap(),
            def_man
        );

        let skip_sym_dest = tmp.path().join("skip_sym_dest");
        fs::create_dir_all(skip_sym_dest.join("dir")).unwrap();
        fs::write(skip_sym_dest.join("dir").join("link.txt"), b"existing").unwrap();
        let skip_sym_zip = tmp.path().join("skip_sym.zip");
        write_raw_zip_with_custom_entries(
            &skip_sym_zip,
            &[CustomZipEntrySpec {
                name: "dir/link.txt",
                payload: b"target.txt",
                method: METHOD_STORE,
                crc_override: 0,
                ext_attrs: UNIX_TYPE_SYMLINK << 16,
                uncomp_override: None,
            }],
        );
        let skip_sym_sum = execute_restore(
            &RestoreRequest::new(RestoreSource::ZipArchive(skip_sym_zip), skip_sym_dest),
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
        assert_eq!(skip_sym_sum.skipped_files, 1);

        let mut bad_deflate = Vec::new();
        let name_b = b"bad.bin";
        let garbage = [0xFFu8, 0xFF, 0xFF, 0xFF];
        bad_deflate.extend_from_slice(&SIG_LFH.to_le_bytes());
        bad_deflate.extend_from_slice(&20u16.to_le_bytes());
        bad_deflate.extend_from_slice(&0x0800u16.to_le_bytes());
        bad_deflate.extend_from_slice(&METHOD_DEFLATE.to_le_bytes());
        bad_deflate.extend_from_slice(&0u16.to_le_bytes());
        bad_deflate.extend_from_slice(&0x5421u16.to_le_bytes());
        bad_deflate.extend_from_slice(&0u32.to_le_bytes());
        bad_deflate.extend_from_slice(&(garbage.len() as u32).to_le_bytes());
        bad_deflate.extend_from_slice(&10u32.to_le_bytes());
        bad_deflate.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
        bad_deflate.extend_from_slice(&0u16.to_le_bytes());
        bad_deflate.extend_from_slice(name_b);
        bad_deflate.extend_from_slice(&garbage);
        let cd_off = bad_deflate.len() as u32;
        bad_deflate.extend_from_slice(&SIG_CD.to_le_bytes());
        bad_deflate.extend_from_slice(&20u16.to_le_bytes());
        bad_deflate.extend_from_slice(&20u16.to_le_bytes());
        bad_deflate.extend_from_slice(&0x0800u16.to_le_bytes());
        bad_deflate.extend_from_slice(&METHOD_DEFLATE.to_le_bytes());
        bad_deflate.extend_from_slice(&0u16.to_le_bytes());
        bad_deflate.extend_from_slice(&0x5421u16.to_le_bytes());
        bad_deflate.extend_from_slice(&0u32.to_le_bytes());
        bad_deflate.extend_from_slice(&(garbage.len() as u32).to_le_bytes());
        bad_deflate.extend_from_slice(&10u32.to_le_bytes());
        bad_deflate.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
        bad_deflate.extend_from_slice(&0u16.to_le_bytes());
        bad_deflate.extend_from_slice(&0u16.to_le_bytes());
        bad_deflate.extend_from_slice(&0u16.to_le_bytes());
        bad_deflate.extend_from_slice(&0u16.to_le_bytes());
        bad_deflate.extend_from_slice(&(0o100_644u32 << 16).to_le_bytes());
        bad_deflate.extend_from_slice(&0u32.to_le_bytes());
        bad_deflate.extend_from_slice(name_b);
        let cd_sz = (bad_deflate.len() as u32) - cd_off;
        bad_deflate.extend_from_slice(&SIG_EOCD.to_le_bytes());
        bad_deflate.extend_from_slice(&0u16.to_le_bytes());
        bad_deflate.extend_from_slice(&0u16.to_le_bytes());
        bad_deflate.extend_from_slice(&1u16.to_le_bytes());
        bad_deflate.extend_from_slice(&1u16.to_le_bytes());
        bad_deflate.extend_from_slice(&cd_sz.to_le_bytes());
        bad_deflate.extend_from_slice(&cd_off.to_le_bytes());
        bad_deflate.extend_from_slice(&0u16.to_le_bytes());
        let bd_path = tmp.path().join("bad_deflate.zip");
        fs::write(&bd_path, &bad_deflate).unwrap();
        let bd_pre = preflight_restore(&RestoreRequest::new(
            RestoreSource::ZipArchive(bd_path),
            tmp.path().join("bd_out"),
        ))
        .unwrap();
        assert!(bd_pre
            .threats
            .iter()
            .any(|t| t.kind == RestoreSecurityThreatKind::CorruptArchiveStructure));

        let leftover_dir = tmp.path().join("unremovable_dir_as_file");
        fs::create_dir_all(&leftover_dir).unwrap();
        let mut j = RestoreRollbackJournal::new();
        j.created_files.push(leftover_dir.clone());
        let status = j.rollback_all();
        assert!(matches!(status, CleanupStatus::PartialLeftovers { .. }));
    }

    #[test]
    fn restore_deep_error_paths_and_parsers() {
        let tmp = tempfile::TempDir::new().unwrap();

        let mut extra_skip = Vec::new();
        extra_skip.extend_from_slice(&0x9999u16.to_le_bytes());
        extra_skip.extend_from_slice(&2u16.to_le_bytes());
        extra_skip.extend_from_slice(&[0u8, 0]);
        extra_skip.extend_from_slice(&EXTRA_ID_ZIP64.to_le_bytes());
        extra_skip.extend_from_slice(&8u16.to_le_bytes());
        extra_skip.extend_from_slice(&42u64.to_le_bytes());
        let z1 = parse_zip64_extra(&extra_skip, true, false, false).unwrap();
        assert_eq!(z1.uncompressed, Some(42));
        assert_eq!(z1.compressed, None);
        assert_eq!(z1.offset, None);
        let z2 = parse_zip64_extra(&extra_skip, false, true, false).unwrap();
        assert_eq!(z2.compressed, Some(42));
        let z3 = parse_zip64_extra(&extra_skip, false, false, true).unwrap();
        assert_eq!(z3.offset, Some(42));
        assert!(parse_zip64_extra(&[0x01, 0x00, 0xFF, 0x00], true, false, false).is_err());

        let mut ts_extra = Vec::new();
        ts_extra.extend_from_slice(&0x9999u16.to_le_bytes());
        ts_extra.extend_from_slice(&1u16.to_le_bytes());
        ts_extra.push(0);
        ts_extra.extend_from_slice(&EXTRA_ID_EXTENDED_TIMESTAMP.to_le_bytes());
        ts_extra.extend_from_slice(&5u16.to_le_bytes());
        ts_extra.push(0x00);
        ts_extra.extend_from_slice(&100i32.to_le_bytes());
        assert_eq!(parse_extended_timestamp_extra(&ts_extra), None);

        assert!(read_u16_le(&[], 0).is_err());
        assert!(read_u32_le(&[], 0).is_err());
        assert!(read_u64_le(&[], 0).is_err());

        let pre_epoch = UNIX_EPOCH - Duration::from_secs(10);
        assert_eq!(system_time_to_unix_secs(pre_epoch), Some(-10));
        assert!(canonicalize_nearest_existing_ancestor(Path::new("nonexistent_rel_x/y")).is_none());

        let mut cap_cur = io::Cursor::new(b"abcdefghij".to_vec());
        assert!(read_zip_entry_to_vec(&mut cap_cur, 0, 10, METHOD_STORE, 4).is_err());
        let mut bad_def_cur = io::Cursor::new(vec![0xFFu8; 8]);
        assert!(read_zip_entry_to_vec(&mut bad_def_cur, 0, 8, METHOD_DEFLATE, 64).is_err());

        let mut bad_lfh_zip = Vec::new();
        let name_b = b"badlfh.txt";
        bad_lfh_zip.extend_from_slice(&[0u8; 40]);
        let cd_off = bad_lfh_zip.len() as u32;
        bad_lfh_zip.extend_from_slice(&SIG_CD.to_le_bytes());
        bad_lfh_zip.extend_from_slice(&((3u16 << 8) | 45u16).to_le_bytes());
        bad_lfh_zip.extend_from_slice(&20u16.to_le_bytes());
        bad_lfh_zip.extend_from_slice(&0x0800u16.to_le_bytes());
        bad_lfh_zip.extend_from_slice(&METHOD_STORE.to_le_bytes());
        bad_lfh_zip.extend_from_slice(&0u16.to_le_bytes());
        bad_lfh_zip.extend_from_slice(&0x5421u16.to_le_bytes());
        bad_lfh_zip.extend_from_slice(&0u32.to_le_bytes());
        bad_lfh_zip.extend_from_slice(&5u32.to_le_bytes());
        bad_lfh_zip.extend_from_slice(&5u32.to_le_bytes());
        bad_lfh_zip.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
        bad_lfh_zip.extend_from_slice(&0u16.to_le_bytes());
        bad_lfh_zip.extend_from_slice(&0u16.to_le_bytes());
        bad_lfh_zip.extend_from_slice(&0u16.to_le_bytes());
        bad_lfh_zip.extend_from_slice(&0u16.to_le_bytes());
        bad_lfh_zip.extend_from_slice(&(0o100_644u32 << 16).to_le_bytes());
        bad_lfh_zip.extend_from_slice(&0u32.to_le_bytes());
        bad_lfh_zip.extend_from_slice(name_b);
        let cd_sz = (bad_lfh_zip.len() as u32) - cd_off;
        bad_lfh_zip.extend_from_slice(&SIG_EOCD.to_le_bytes());
        bad_lfh_zip.extend_from_slice(&0u16.to_le_bytes());
        bad_lfh_zip.extend_from_slice(&0u16.to_le_bytes());
        bad_lfh_zip.extend_from_slice(&1u16.to_le_bytes());
        bad_lfh_zip.extend_from_slice(&1u16.to_le_bytes());
        bad_lfh_zip.extend_from_slice(&cd_sz.to_le_bytes());
        bad_lfh_zip.extend_from_slice(&cd_off.to_le_bytes());
        bad_lfh_zip.extend_from_slice(&0u16.to_le_bytes());
        let bad_lfh_path = tmp.path().join("bad_lfh.zip");
        fs::write(&bad_lfh_path, &bad_lfh_zip).unwrap();
        let bl_pre = preflight_restore(&RestoreRequest::new(
            RestoreSource::ZipArchive(bad_lfh_path),
            tmp.path().join("bl_out"),
        ))
        .unwrap();
        assert!(bl_pre
            .threats
            .iter()
            .any(|t| t.kind == RestoreSecurityThreatKind::CorruptArchiveStructure));

        let mut eof_zip = Vec::new();
        let eof_name = b"eof.txt";
        eof_zip.extend_from_slice(&SIG_LFH.to_le_bytes());
        eof_zip.extend_from_slice(&20u16.to_le_bytes());
        eof_zip.extend_from_slice(&0x0800u16.to_le_bytes());
        eof_zip.extend_from_slice(&METHOD_STORE.to_le_bytes());
        eof_zip.extend_from_slice(&0u16.to_le_bytes());
        eof_zip.extend_from_slice(&0x5421u16.to_le_bytes());
        eof_zip.extend_from_slice(&0u32.to_le_bytes());
        eof_zip.extend_from_slice(&9999u32.to_le_bytes());
        eof_zip.extend_from_slice(&9999u32.to_le_bytes());
        eof_zip.extend_from_slice(&(eof_name.len() as u16).to_le_bytes());
        eof_zip.extend_from_slice(&0u16.to_le_bytes());
        eof_zip.extend_from_slice(eof_name);
        let eof_cd_off = eof_zip.len() as u32;
        eof_zip.extend_from_slice(&SIG_CD.to_le_bytes());
        eof_zip.extend_from_slice(&20u16.to_le_bytes());
        eof_zip.extend_from_slice(&20u16.to_le_bytes());
        eof_zip.extend_from_slice(&0x0800u16.to_le_bytes());
        eof_zip.extend_from_slice(&METHOD_STORE.to_le_bytes());
        eof_zip.extend_from_slice(&0u16.to_le_bytes());
        eof_zip.extend_from_slice(&0x5421u16.to_le_bytes());
        eof_zip.extend_from_slice(&0u32.to_le_bytes());
        eof_zip.extend_from_slice(&9999u32.to_le_bytes());
        eof_zip.extend_from_slice(&9999u32.to_le_bytes());
        eof_zip.extend_from_slice(&(eof_name.len() as u16).to_le_bytes());
        eof_zip.extend_from_slice(&0u16.to_le_bytes());
        eof_zip.extend_from_slice(&0u16.to_le_bytes());
        eof_zip.extend_from_slice(&0u16.to_le_bytes());
        eof_zip.extend_from_slice(&0u16.to_le_bytes());
        eof_zip.extend_from_slice(&0u32.to_le_bytes());
        eof_zip.extend_from_slice(&0u32.to_le_bytes());
        eof_zip.extend_from_slice(eof_name);
        let eof_cd_sz = (eof_zip.len() as u32) - eof_cd_off;
        eof_zip.extend_from_slice(&SIG_EOCD.to_le_bytes());
        eof_zip.extend_from_slice(&0u16.to_le_bytes());
        eof_zip.extend_from_slice(&0u16.to_le_bytes());
        eof_zip.extend_from_slice(&1u16.to_le_bytes());
        eof_zip.extend_from_slice(&1u16.to_le_bytes());
        eof_zip.extend_from_slice(&eof_cd_sz.to_le_bytes());
        eof_zip.extend_from_slice(&eof_cd_off.to_le_bytes());
        eof_zip.extend_from_slice(&0u16.to_le_bytes());
        let eof_path = tmp.path().join("past_eof.zip");
        fs::write(&eof_path, &eof_zip).unwrap();
        let eof_pre = preflight_restore(&RestoreRequest::new(
            RestoreSource::ZipArchive(eof_path),
            tmp.path().join("eof_out"),
        ))
        .unwrap();
        assert!(eof_pre
            .threats
            .iter()
            .any(|t| t.kind == RestoreSecurityThreatKind::CorruptArchiveStructure));

        let mut bad_sym_def = Vec::new();
        let sym_name = b"badsym";
        let sym_garbage = [0xFFu8, 0xFF, 0xFF, 0xFF];
        bad_sym_def.extend_from_slice(&SIG_LFH.to_le_bytes());
        bad_sym_def.extend_from_slice(&20u16.to_le_bytes());
        bad_sym_def.extend_from_slice(&0x0800u16.to_le_bytes());
        bad_sym_def.extend_from_slice(&METHOD_DEFLATE.to_le_bytes());
        bad_sym_def.extend_from_slice(&0u16.to_le_bytes());
        bad_sym_def.extend_from_slice(&0x5421u16.to_le_bytes());
        bad_sym_def.extend_from_slice(&0u32.to_le_bytes());
        bad_sym_def.extend_from_slice(&(sym_garbage.len() as u32).to_le_bytes());
        bad_sym_def.extend_from_slice(&5u32.to_le_bytes());
        bad_sym_def.extend_from_slice(&(sym_name.len() as u16).to_le_bytes());
        bad_sym_def.extend_from_slice(&0u16.to_le_bytes());
        bad_sym_def.extend_from_slice(sym_name);
        bad_sym_def.extend_from_slice(&sym_garbage);
        let bsd_cd_off = bad_sym_def.len() as u32;
        bad_sym_def.extend_from_slice(&SIG_CD.to_le_bytes());
        bad_sym_def.extend_from_slice(&((3u16 << 8) | 45u16).to_le_bytes());
        bad_sym_def.extend_from_slice(&20u16.to_le_bytes());
        bad_sym_def.extend_from_slice(&0x0800u16.to_le_bytes());
        bad_sym_def.extend_from_slice(&METHOD_DEFLATE.to_le_bytes());
        bad_sym_def.extend_from_slice(&0u16.to_le_bytes());
        bad_sym_def.extend_from_slice(&0x5421u16.to_le_bytes());
        bad_sym_def.extend_from_slice(&0u32.to_le_bytes());
        bad_sym_def.extend_from_slice(&(sym_garbage.len() as u32).to_le_bytes());
        bad_sym_def.extend_from_slice(&5u32.to_le_bytes());
        bad_sym_def.extend_from_slice(&(sym_name.len() as u16).to_le_bytes());
        bad_sym_def.extend_from_slice(&0u16.to_le_bytes());
        bad_sym_def.extend_from_slice(&0u16.to_le_bytes());
        bad_sym_def.extend_from_slice(&0u16.to_le_bytes());
        bad_sym_def.extend_from_slice(&0u16.to_le_bytes());
        bad_sym_def.extend_from_slice(&(UNIX_TYPE_SYMLINK << 16).to_le_bytes());
        bad_sym_def.extend_from_slice(&0u32.to_le_bytes());
        bad_sym_def.extend_from_slice(sym_name);
        let bsd_cd_sz = (bad_sym_def.len() as u32) - bsd_cd_off;
        bad_sym_def.extend_from_slice(&SIG_EOCD.to_le_bytes());
        bad_sym_def.extend_from_slice(&0u16.to_le_bytes());
        bad_sym_def.extend_from_slice(&0u16.to_le_bytes());
        bad_sym_def.extend_from_slice(&1u16.to_le_bytes());
        bad_sym_def.extend_from_slice(&1u16.to_le_bytes());
        bad_sym_def.extend_from_slice(&bsd_cd_sz.to_le_bytes());
        bad_sym_def.extend_from_slice(&bsd_cd_off.to_le_bytes());
        bad_sym_def.extend_from_slice(&0u16.to_le_bytes());
        let bsd_path = tmp.path().join("bad_sym_def.zip");
        fs::write(&bsd_path, &bad_sym_def).unwrap();
        let bsd_pre = preflight_restore(&RestoreRequest::new(
            RestoreSource::ZipArchive(bsd_path),
            tmp.path().join("bsd_out"),
        ))
        .unwrap();
        assert!(bsd_pre
            .threats
            .iter()
            .any(|t| t.kind == RestoreSecurityThreatKind::CorruptArchiveStructure));

        let blocker_file = tmp.path().join("blocker_file");
        fs::write(&blocker_file, b"x").unwrap();
        let ok_zip = tmp.path().join("ok_small.zip");
        create_sample_zip(&ok_zip);
        let mut blocked_req = RestoreRequest::new(
            RestoreSource::ZipArchive(ok_zip.clone()),
            blocker_file.join("nested_dest"),
        );
        blocked_req.verify_checksums = false;
        blocked_req.restore_metadata = false;
        assert!(execute_restore(&blocked_req, &AtomicBool::new(false), |_| {}).is_err());

        let mut j = RestoreRollbackJournal::new();
        j.overwritten.push(OverwrittenBackup {
            final_path: tmp.path().join("absent_final.bin"),
            prev_bak_path: tmp.path().join("absent_bak.bin"),
        });
        assert_eq!(j.rollback_all(), CleanupStatus::Clean);

        struct FlakyReader {
            step: u8,
        }
        impl Read for FlakyReader {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                self.step += 1;
                match self.step {
                    1 => Err(io::Error::new(io::ErrorKind::Interrupted, "eintr")),
                    2 => {
                        buf[0] = b'A';
                        Ok(1)
                    }
                    _ => Err(io::Error::other("read-boom")),
                }
            }
        }
        let fl_target = tmp.path().join("flaky.bin");
        let mut fl_tx = AtomicFileTransaction::create(&fl_target).unwrap();
        let mut fl_prog = RestoreProgress {
            total_files: 1,
            completed_files: 0,
            skipped_files: 0,
            total_bytes: 10,
            completed_bytes: 0,
            current_entry: "flaky".to_string(),
        };
        assert!(stream_copy_checked(
            &mut FlakyReader { step: 0 },
            &mut fl_tx,
            10,
            &AtomicBool::new(false),
            &mut fl_prog,
            &mut |_| {},
            &fl_target,
        )
        .is_err());
        let _ = fl_tx.abort();

        let no_zip_entry = PlannedEntry {
            relative_path: "z.bin".to_string(),
            relative_segments: vec!["z.bin".to_string()],
            kind: PlannedEntryKind::File,
            uncompressed_size: 1,
            modified_unix_secs: None,
            unix_mode: None,
            expected_sha256_hex: None,
            payload: PlannedPayload::Zip {
                data_offset: 0,
                compressed_size: 1,
                method: METHOD_STORE,
                expected_crc32: 0,
            },
        };
        let dummy_req = RestoreRequest::new(RestoreSource::ZipArchive(ok_zip), tmp.path().join("nz"));
        assert!(write_entry_atomically(
            &no_zip_entry,
            &tmp.path().join("nz_out.bin"),
            None,
            &dummy_req,
            &AtomicBool::new(false),
            &mut fl_prog,
            &mut |_| {},
        )
        .is_err());

        assert!(execute_restore(
            &RestoreRequest::new(
                RestoreSource::ZipArchive(tmp.path().join("nonexistent.zip")),
                tmp.path().join("ne_dest"),
            ),
            &AtomicBool::new(false),
            |_| {},
        )
        .is_err());
    }

    #[test]
    fn restore_nested_copy_and_zip_roundtrip_without_metadata_or_checksums() {
        let tmp = tempfile::TempDir::new().unwrap();
        let src_dir = tmp.path().join("tree_src");
        fs::create_dir_all(src_dir.join("a").join("b").join("c")).unwrap();
        fs::create_dir_all(src_dir.join("empty_leaf")).unwrap();
        let f1 = src_dir.join("a").join("one.txt");
        let f2 = src_dir.join("a").join("b").join("c").join("two.bin");
        let payload1 = b"nested-one-payload";
        let payload2: Vec<u8> = (0..(96 * 1024))
            .map(|i: usize| ((i.wrapping_mul(31).wrapping_add(17)) ^ (i >> 5)) as u8)
            .collect();
        fs::write(&f1, payload1).unwrap();
        fs::write(&f2, &payload2).unwrap();

        let zip_path = tmp.path().join("nested.zip");
        let zf = File::create(&zip_path).unwrap();
        let mut zw = ZipStreamWriter::new(zf);
        zw.write_directory("empty_leaf/").unwrap();
        zw.write_bytes("a/one.txt", payload1, ZipCompressionLevel::None)
            .unwrap();
        zw.write_bytes("a/b/c/two.bin", &payload2, ZipCompressionLevel::Strong)
            .unwrap();
        zw.finish().unwrap();

        let dest_zip = tmp.path().join("dest_zip");
        let mut req_zip = RestoreRequest::new(RestoreSource::ZipArchive(zip_path), dest_zip.clone());
        req_zip.verify_checksums = false;
        req_zip.restore_metadata = false;
        req_zip.read_back_verify = true;
        let sum_zip = execute_restore(&req_zip, &AtomicBool::new(false), |_| {}).unwrap();
        assert_eq!(sum_zip.restored_files, 2);
        assert_eq!(sum_zip.restored_dirs, 1);
        assert_eq!(fs::read(dest_zip.join("a").join("one.txt")).unwrap(), payload1);
        assert_eq!(
            fs::read(dest_zip.join("a").join("b").join("c").join("two.bin")).unwrap(),
            payload2
        );
        assert!(dest_zip.join("empty_leaf").is_dir());

        let dest_copy = tmp.path().join("dest_copy");
        let mut req_copy =
            RestoreRequest::new(RestoreSource::CopyDirectory(src_dir), dest_copy.clone());
        req_copy.conflict_policy = RestoreConflictPolicy::TransactionalOverwrite;
        req_copy.read_back_verify = true;
        let sum_copy = execute_restore(&req_copy, &AtomicBool::new(false), |_| {}).unwrap();
        assert_eq!(sum_copy.restored_files, 2);
        assert_eq!(
            fs::read(dest_copy.join("a").join("b").join("c").join("two.bin")).unwrap(),
            payload2
        );

        let sum_copy_over = execute_restore(&req_copy, &AtomicBool::new(false), |_| {}).unwrap();
        assert_eq!(sum_copy_over.overwritten_files, 2);
        assert_eq!(sum_copy_over.restored_files, 2);
    }

    #[test]
    fn restore_multi_file_cancel_and_overwrite_stress() {
        let tmp = tempfile::TempDir::new().unwrap();
        let zip_path = tmp.path().join("stress.zip");
        let zf = File::create(&zip_path).unwrap();
        let mut zw = ZipStreamWriter::new(zf);
        let chunk_a: Vec<u8> = (0..(80 * 1024))
            .map(|i: usize| ((i.wrapping_mul(13).wrapping_add(7)) ^ (i >> 3)) as u8)
            .collect();
        let chunk_b: Vec<u8> = (0..(80 * 1024))
            .map(|i: usize| ((i.wrapping_mul(29).wrapping_add(3)) ^ (i >> 4)) as u8)
            .collect();
        zw.write_bytes("keep_a.bin", &chunk_a, ZipCompressionLevel::None)
            .unwrap();
        zw.write_bytes("sub/new_b.bin", &chunk_b, ZipCompressionLevel::Medium)
            .unwrap();
        zw.write_bytes("keep_c.bin", &chunk_a, ZipCompressionLevel::Weak)
            .unwrap();
        zw.write_bytes("sub/new_d.bin", &chunk_b, ZipCompressionLevel::None)
            .unwrap();
        zw.finish().unwrap();

        let dest = tmp.path().join("stress_dest");
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("keep_a.bin"), b"original-a").unwrap();
        fs::write(dest.join("keep_c.bin"), b"original-c").unwrap();

        let mut req = RestoreRequest::new(RestoreSource::ZipArchive(zip_path.clone()), dest.clone());
        req.conflict_policy = RestoreConflictPolicy::TransactionalOverwrite;
        let cancel = AtomicBool::new(false);
        let err = execute_restore(&req, &cancel, |p| {
            if p.completed_files >= 2 {
                cancel.store(true, Ordering::Release);
            }
        })
        .unwrap_err();
        assert_eq!(err.code, RichErrorCode::CancelledByUser);
        assert!(matches!(err.cleanup, CleanupStatus::RestoredFromStaging { restored_count } if restored_count >= 1));
        assert_eq!(fs::read(dest.join("keep_a.bin")).unwrap(), b"original-a");
        assert_eq!(fs::read(dest.join("keep_c.bin")).unwrap(), b"original-c");
        assert!(!dest.join("sub").join("new_b.bin").exists());
        assert!(!dest.join("sub").exists());

        for entry in fs::read_dir(&dest).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            assert!(!name.contains(".troy_part"));
            assert!(!name.contains(".prev_bak"));
        }

        let ok_sum = execute_restore(&req, &AtomicBool::new(false), |_| {}).unwrap();
        assert_eq!(ok_sum.restored_files, 4);
        assert_eq!(ok_sum.overwritten_files, 2);
        assert_eq!(fs::read(dest.join("keep_a.bin")).unwrap(), chunk_a);
        assert_eq!(fs::read(dest.join("sub").join("new_b.bin")).unwrap(), chunk_b);
        assert_eq!(fs::read(dest.join("keep_c.bin")).unwrap(), chunk_a);
        assert_eq!(fs::read(dest.join("sub").join("new_d.bin")).unwrap(), chunk_b);

        assert!(serde_json::from_str::<RestoreSource>("{}").is_err());
        assert!(serde_json::from_str::<RestoreConflictPolicy>("\"Invalid\"").is_err());
        assert!(serde_json::from_str::<RestoreLimits>("{}").is_err());
        assert!(serde_json::from_str::<RestoreRequest>("{}").is_err());
        assert!(serde_json::from_str::<RestoreSecurityThreatKind>("\"Bad\"").is_err());
        assert!(serde_json::from_str::<RestoreSecurityThreat>("{}").is_err());
        assert!(serde_json::from_str::<RestoreManifestEntry>("{}").is_err());
        assert!(serde_json::from_str::<RestoreBackupManifest>("123").is_err());
        assert!(serde_json::from_str::<RestorePreflightReport>("{}").is_err());
        assert!(serde_json::from_str::<RestoreProgress>("{}").is_err());
        assert!(serde_json::from_str::<RestoreSummary>("{}").is_err());
    }
}
