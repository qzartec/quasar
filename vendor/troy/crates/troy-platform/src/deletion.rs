//! Safe batch deletion service with mandatory policy re-verification.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::safety::SystemPathsPolicy;

/// Deletion mode chosen by the user when emptying the Collector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeleteMode {
    /// Permanently removes files (`remove_file`) and directories (`remove_dir_all`).
    Permanent,
    /// Moves items into the operating system Recycle Bin / Trash.
    SystemTrash,
}

/// Summary report returned after executing a batch deletion.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeleteBatchReport {
    pub succeeded: Vec<PathBuf>,
    pub failed: Vec<(PathBuf, String)>,
    pub total_freed_bytes: u64,
}

/// Abstraction over the operating system Trash / Recycle Bin.
pub trait TrashProvider: Send + Sync {
    /// Moves `path` to the OS trash/recycle bin.
    ///
    /// # Errors
    ///
    /// Returns a human-readable error message when moving fails.
    fn move_to_trash(&self, path: &Path) -> Result<(), String>;
}

/// Operating-system backed [`TrashProvider`].
#[derive(Debug, Default, Clone, Copy)]
pub struct OsTrashProvider;

impl TrashProvider for OsTrashProvider {
    fn move_to_trash(&self, path: &Path) -> Result<(), String> {
        os_move_to_trash(path)
    }
}

#[cfg(windows)]
fn os_move_to_trash(path: &Path) -> Result<(), String> {
    use windows_sys::Win32::UI::Shell::{
        SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FO_DELETE,
        SHFILEOPSTRUCTW,
    };

    if !path.exists() {
        return Err(format!("path does not exist: {}", path.display()));
    }

    let wide = encode_double_nul_utf16(path);
    let mut op = SHFILEOPSTRUCTW {
        hwnd: std::ptr::null_mut(),
        wFunc: FO_DELETE,
        pFrom: wide.as_ptr(),
        pTo: std::ptr::null(),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT) as u16,
        fAnyOperationsAborted: 0,
        hNameMappings: std::ptr::null_mut(),
        lpszProgressTitle: std::ptr::null(),
    };

    // SAFETY: `wide` is double-NUL terminated and outlives `SHFileOperationW`.
    let rc = unsafe { SHFileOperationW(&mut op) };
    check_sh_file_op_result(rc, op.fAnyOperationsAborted)
}

#[cfg(any(windows, test))]
fn encode_double_nul_utf16(path: &Path) -> Vec<u16> {
    // SHFileOperationW rejects the `\\?\` extended-length prefix; strip it when present.
    let mut wide: Vec<u16> = {
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            path.as_os_str().encode_wide().collect()
        }
        #[cfg(not(windows))]
        {
            path.as_os_str().to_string_lossy().encode_utf16().collect()
        }
    };
    const EXT_PREFIX: [u16; 4] = [b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16];
    const UNC_PREFIX: [u16; 8] = [
        b'\\' as u16,
        b'\\' as u16,
        b'?' as u16,
        b'\\' as u16,
        b'U' as u16,
        b'N' as u16,
        b'C' as u16,
        b'\\' as u16,
    ];
    if wide.len() >= UNC_PREFIX.len()
        && wide[..4] == EXT_PREFIX
        && wide[4..8]
            .iter()
            .zip(&UNC_PREFIX[4..8])
            .all(|(&a, &b)| a.to_le_bytes()[0].eq_ignore_ascii_case(&(b as u8)) && a < 128)
    {
        let mut unc = vec![b'\\' as u16, b'\\' as u16];
        unc.extend_from_slice(&wide[8..]);
        wide = unc;
    } else if wide.starts_with(&EXT_PREFIX) {
        wide.drain(..4);
    }
    wide.push(0);
    wide.push(0);
    wide
}

#[cfg(any(windows, test))]
fn check_sh_file_op_result(rc: i32, aborted: i32) -> Result<(), String> {
    if rc == 0 && aborted == 0 {
        Ok(())
    } else {
        Err(format!("SHFileOperationW failed with code {rc}"))
    }
}

#[cfg(not(windows))]
fn os_move_to_trash(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("path does not exist: {}", path.display()));
    }
    let trash_dir = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .ok_or_else(|| "unable to locate XDG Trash directory".to_string())?
        .join("Trash/files");
    std::fs::create_dir_all(&trash_dir).map_err(|e| e.to_string())?;
    let name = path
        .file_name()
        .ok_or_else(|| "path has no file name".to_string())?;
    let mut dest = trash_dir.join(name);
    if dest.exists() {
        let base = name.to_string_lossy();
        for suffix in 2u32..10_000 {
            let candidate = trash_dir.join(format!("{base}.{suffix}"));
            if !candidate.exists() {
                dest = candidate;
                break;
            }
        }
    }
    std::fs::rename(path, dest).map_err(|e| e.to_string())
}

/// Deterministic in-memory [`TrashProvider`] for unit and integration tests.
#[derive(Debug, Default)]
pub struct MockTrashProvider {
    trashed: Mutex<Vec<PathBuf>>,
    failures: Mutex<HashMap<PathBuf, String>>,
}

impl MockTrashProvider {
    /// Creates an empty mock trash provider.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Configures `move_to_trash` to fail with `message` for `path`.
    pub fn fail_for(&self, path: impl Into<PathBuf>, message: impl Into<String>) {
        if let Ok(mut map) = self.failures.lock() {
            map.insert(path.into(), message.into());
        }
    }

    /// Returns the list of paths successfully sent to trash.
    #[must_use]
    pub fn trashed_paths(&self) -> Vec<PathBuf> {
        self.trashed.lock().map(|v| v.clone()).unwrap_or_default()
    }
}

impl TrashProvider for MockTrashProvider {
    fn move_to_trash(&self, path: &Path) -> Result<(), String> {
        if let Ok(map) = self.failures.lock() {
            if let Some(msg) = map.get(path) {
                return Err(msg.clone());
            }
        }
        if let Ok(mut list) = self.trashed.lock() {
            list.push(path.to_path_buf());
        }
        Ok(())
    }
}

/// Executes batch deletions while enforcing [`SystemPathsPolicy`] on every item.
#[derive(Debug, Default, Clone, Copy)]
pub struct DeletionService;

impl DeletionService {
    /// Creates a new [`DeletionService`].
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    /// Re-verifies `policy.check(path)` for every entry and deletes each item
    /// according to `mode`. Failures on individual paths are recorded in
    /// [`DeleteBatchReport::failed`] without aborting the rest of the batch.
    #[must_use]
    pub fn delete_paths(
        &self,
        items: &[(PathBuf, u64)],
        mode: DeleteMode,
        policy: &dyn SystemPathsPolicy,
        trash: &dyn TrashProvider,
    ) -> DeleteBatchReport {
        let mut report = DeleteBatchReport::default();

        for (path, estimated_bytes) in items {
            if let Err(reason) = policy.check(path) {
                report.failed.push((path.clone(), reason.to_string()));
                continue;
            }
            // Also re-check canonicalized destination for non-symlink paths so a path
            // passing through a symlink/junction into a protected system tree is blocked.
            if let Ok(meta) = std::fs::symlink_metadata(path) {
                if !is_reparse_or_symlink(&meta) {
                    if let Ok(canon) = std::fs::canonicalize(path) {
                        if let Err(reason) = policy.check(&canon) {
                            report.failed.push((path.clone(), reason.to_string()));
                            continue;
                        }
                    }
                }
            }

            let result = match mode {
                DeleteMode::Permanent => remove_permanently(path),
                DeleteMode::SystemTrash => trash.move_to_trash(path),
            };

            match result {
                Ok(()) => {
                    report.succeeded.push(path.clone());
                    report.total_freed_bytes =
                        report.total_freed_bytes.saturating_add(*estimated_bytes);
                }
                Err(msg) => {
                    report.failed.push((path.clone(), msg));
                }
            }
        }

        report
    }
}

pub(crate) fn is_reparse_or_symlink(meta: &std::fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
        (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

pub(crate) fn remove_permanently(path: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(path)
        .map_err(|e| format!("cannot stat {}: {e}", path.display()))?;
    let is_link = is_reparse_or_symlink(&meta);
    let res = if is_link {
        // On Windows, directory symlinks and NTFS junctions have FILE_ATTRIBUTE_DIRECTORY
        // and must be unlinked via `remove_dir` (never `remove_dir_all`, which would risk
        // traversing into the target, and never `remove_file`, which returns AccessDenied).
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;
            if (meta.file_attributes() & FILE_ATTRIBUTE_DIRECTORY) != 0 {
                std::fs::remove_dir(path)
            } else {
                std::fs::remove_file(path)
            }
        }
        #[cfg(not(windows))]
        {
            std::fs::remove_file(path)
        }
    } else if meta.file_type().is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    res.map_err(|e| format!("cannot remove {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::safety::{MockSystemPathsPolicy, OsSystemPathsPolicy, TargetOs};
    use tempfile::TempDir;

    #[test]
    fn permanent_delete_files_dirs_and_continues_on_error() {
        let dir = TempDir::new().expect("tempdir");
        let f1 = dir.path().join("a.bin");
        let sub = dir.path().join("sub");
        let nested = sub.join("b.bin");
        let missing = dir.path().join("missing.bin");
        let blocked = dir.path().join("blocked.bin");

        std::fs::write(&f1, vec![0u8; 128]).expect("write f1");
        std::fs::create_dir(&sub).expect("create sub");
        std::fs::write(&nested, vec![0u8; 256]).expect("write nested");
        std::fs::write(&blocked, vec![0u8; 64]).expect("write blocked");

        let policy = MockSystemPathsPolicy::new([blocked.clone()]);
        let trash = MockTrashProvider::new();
        let svc = DeletionService::new();

        let report = svc.delete_paths(
            &[
                (blocked.clone(), 64),
                (missing.clone(), 50),
                (f1.clone(), 128),
                (sub.clone(), 256),
            ],
            DeleteMode::Permanent,
            &policy,
            &trash,
        );

        assert_eq!(report.succeeded, vec![f1.clone(), sub.clone()]);
        assert_eq!(report.total_freed_bytes, 384);
        assert_eq!(report.failed.len(), 2);
        assert_eq!(report.failed[0].0, blocked);
        assert_eq!(report.failed[1].0, missing);
        assert!(!f1.exists());
        assert!(!sub.exists());
        assert!(blocked.exists());
        assert!(trash.trashed_paths().is_empty());
    }

    #[test]
    fn trash_delete_rechecks_policy_and_records_failures() {
        let policy = OsSystemPathsPolicy::new(TargetOs::Windows, None);
        let trash = MockTrashProvider::new();
        let ok_path = PathBuf::from(r"D:\Work\temp.log");
        let bad_trash = PathBuf::from(r"D:\Work\locked.log");
        let sys_path = PathBuf::from(r"C:\Windows\System32");

        trash.fail_for(&bad_trash, "access denied");

        let svc = DeletionService;
        let report = svc.delete_paths(
            &[
                (sys_path.clone(), 9999),
                (bad_trash.clone(), 100),
                (ok_path.clone(), 500),
            ],
            DeleteMode::SystemTrash,
            &policy,
            &trash,
        );

        assert_eq!(report.succeeded, vec![ok_path.clone()]);
        assert_eq!(report.total_freed_bytes, 500);
        assert_eq!(report.failed.len(), 2);
        assert_eq!(report.failed[0].0, sys_path);
        assert_eq!(report.failed[1].0, bad_trash);
        assert_eq!(trash.trashed_paths(), vec![ok_path]);
    }

    #[test]
    fn os_trash_provider_missing_path_errors() {
        let dir = TempDir::new().expect("tempdir");
        let missing = dir.path().join("does_not_exist.tmp");
        let err = OsTrashProvider.move_to_trash(&missing).unwrap_err();
        assert!(!err.is_empty());

        let wide = encode_double_nul_utf16(Path::new(r"C:\a"));
        assert!(wide.ends_with(&[0, 0]));
        let ext_wide = encode_double_nul_utf16(Path::new(r"\\?\C:\a"));
        assert_eq!(ext_wide, wide);
        assert!(check_sh_file_op_result(0, 0).is_ok());
        assert!(check_sh_file_op_result(5, 0).is_err());
        assert!(check_sh_file_op_result(0, 1).is_err());
    }
}
