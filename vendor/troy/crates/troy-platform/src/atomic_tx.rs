use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crc32fast::Hasher as Crc32Hasher;
use troy_model::diagnostics::{OperationStage, RetryAttemptRecord};
use troy_model::path_norm::{classify_windows_path_bytes, WindowsPathKind};
use troy_model::Sha256Hasher;

use crate::retry_engine::{execute_with_retry, RetryProfile};

const MAX_COMPONENT_UTF8_BYTES: usize = 255;
const WINDOWS_EXTENDED_PATH_THRESHOLD: usize = 240;
static TX_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy)]
pub struct AtomicCommitOptions<'a> {
    pub read_back_verify: bool,
    pub retry_profile: RetryProfile,
    pub cancel: Option<&'a AtomicBool>,
}

impl Default for AtomicCommitOptions<'_> {
    fn default() -> Self {
        Self {
            read_back_verify: false,
            retry_profile: RetryProfile::P2LocalLock,
            cancel: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AtomicCommitReceipt {
    pub final_path: PathBuf,
    pub bytes_written: u64,
    pub crc32: u32,
    pub sha256_hex: String,
    pub read_back_verified: bool,
    pub retry_history: Vec<RetryAttemptRecord>,
}

#[derive(Debug)]
pub struct TempFileCommitGuard {
    temp_path: PathBuf,
    committed: bool,
}

impl TempFileCommitGuard {
    #[must_use]
    pub fn new(temp_path: PathBuf) -> Self {
        Self {
            temp_path,
            committed: false,
        }
    }

    #[must_use]
    pub fn temp_path(&self) -> &Path {
        &self.temp_path
    }

    pub fn disarm(&mut self) {
        self.committed = true;
    }

    #[must_use]
    pub const fn is_committed(&self) -> bool {
        self.committed
    }
}

impl Drop for TempFileCommitGuard {
    fn drop(&mut self) {
        if !self.committed {
            let never_cancel = AtomicBool::new(false);
            let _ = remove_file_with_retry(&self.temp_path, RetryProfile::P2LocalLock, &never_cancel);
        }
    }
}

#[must_use]
pub fn to_extended_windows_path(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if raw.len() < WINDOWS_EXTENDED_PATH_THRESHOLD {
        return path.to_path_buf();
    }
    match classify_windows_path_bytes(&raw) {
        WindowsPathKind::ExtendedDrive { .. }
        | WindowsPathKind::ExtendedUnc { .. }
        | WindowsPathKind::ExtendedVolumeGuid { .. }
        | WindowsPathKind::BlockedDeviceNamespace { .. }
        | WindowsPathKind::MalformedExtendedEmpty => path.to_path_buf(),
        WindowsPathKind::StandardUnc {
            server_and_share_tail,
        } => PathBuf::from(format!(
            "\\\\?\\UNC\\{}",
            server_and_share_tail.replace('/', "\\")
        )),
        WindowsPathKind::StandardLocalOrRelative { raw } => {
            let b = raw.as_bytes();
            if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/') {
                PathBuf::from(format!("\\\\?\\{}", raw.replace('/', "\\")))
            } else {
                path.to_path_buf()
            }
        }
    }
}

#[must_use]
pub fn build_staging_filename(final_name: &str, pid: u32, seq: u64, suffix: &str) -> String {
    let tail = format!(".{pid}-{seq}.{suffix}");
    let max_stem_bytes = MAX_COMPONENT_UTF8_BYTES
        .saturating_sub(1)
        .saturating_sub(tail.len());
    let sanitized_stem: String = final_name
        .chars()
        .filter(|&c| c != '/' && c != '\\' && c != '\0')
        .collect();
    let stem = if sanitized_stem.is_empty() {
        "file"
    } else {
        sanitized_stem.as_str()
    };
    let truncated = truncate_utf8_bytes(stem, max_stem_bytes);
    format!(".{truncated}{tail}")
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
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

pub fn sync_parent_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        let dir_file = File::open(dir)?;
        dir_file.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

pub struct AtomicFileTransaction {
    file: Option<File>,
    guard: TempFileCommitGuard,
    final_path: PathBuf,
    prev_bak_path: PathBuf,
    crc32: Crc32Hasher,
    sha256: Sha256Hasher,
    bytes_written: u64,
}

impl AtomicFileTransaction {
    pub fn create(final_path: &Path) -> io::Result<Self> {
        let parent = final_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(prepare_os_path(parent))?;

        let final_name = final_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".to_string());
        let pid = std::process::id();

        for _ in 0..16 {
            let seq = TX_SEQ.fetch_add(1, Ordering::Relaxed);
            let temp_name = build_staging_filename(&final_name, pid, seq, "troy_part");
            let bak_name = build_staging_filename(&final_name, pid, seq, "prev_bak");
            let temp_path = parent.join(temp_name);
            let prev_bak_path = parent.join(bak_name);
            let open_path = prepare_os_path(&temp_path);

            match OpenOptions::new().write(true).create_new(true).open(&open_path) {
                Ok(file) => {
                    return Ok(Self {
                        file: Some(file),
                        guard: TempFileCommitGuard::new(temp_path),
                        final_path: final_path.to_path_buf(),
                        prev_bak_path,
                        crc32: Crc32Hasher::new(),
                        sha256: Sha256Hasher::new(),
                        bytes_written: 0,
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }

        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "unable to allocate unique staging file name",
        ))
    }

    #[must_use]
    pub fn temp_path(&self) -> &Path {
        self.guard.temp_path()
    }

    #[must_use]
    pub fn final_path(&self) -> &Path {
        &self.final_path
    }

    #[must_use]
    pub fn prev_bak_path(&self) -> &Path {
        &self.prev_bak_path
    }

    #[must_use]
    pub const fn bytes_written(&self) -> u64 {
        self.bytes_written
    }

    pub fn commit(mut self, options: AtomicCommitOptions<'_>) -> io::Result<AtomicCommitReceipt> {
        if let Some(mut file) = self.file.take() {
            file.flush()?;
            file.sync_all()?;
        } else {
            return Err(io::Error::other("atomic transaction already finalized"));
        }

        let expected_crc = self.crc32.clone().finalize();
        let expected_sha = self.sha256.clone().finalize_hex();
        let expected_bytes = self.bytes_written;

        if options.read_back_verify {
            verify_file_hashes(
                &prepare_os_path(self.guard.temp_path()),
                expected_bytes,
                expected_crc,
                &expected_sha,
            )?;
        }

        let default_cancel = AtomicBool::new(false);
        let cancel = options.cancel.unwrap_or(&default_cancel);
        let mut retry_history = Vec::new();

        let os_final = prepare_os_path(&self.final_path);
        let os_temp = prepare_os_path(self.guard.temp_path());
        let os_bak = prepare_os_path(&self.prev_bak_path);

        let moved_existing_to_bak = if fs::symlink_metadata(&os_final).is_ok() {
            let outcome = execute_with_retry(
                OperationStage::ThreePhaseAtomicSwap,
                options.retry_profile,
                cancel,
                None,
                |_| fs::rename(&os_final, &os_bak),
            );
            retry_history.extend(outcome.attempts);
            outcome.result?;
            true
        } else {
            false
        };

        let swap_outcome = execute_with_retry(
            OperationStage::ThreePhaseAtomicSwap,
            options.retry_profile,
            cancel,
            None,
            |_| fs::rename(&os_temp, &os_final),
        );
        retry_history.extend(swap_outcome.attempts);

        if let Err(swap_err) = swap_outcome.result {
            if moved_existing_to_bak {
                let no_cancel = AtomicBool::new(false);
                let _ = execute_with_retry(
                    OperationStage::RollbackStagedOriginals,
                    RetryProfile::P2StageRollback,
                    &no_cancel,
                    None,
                    |_| fs::rename(&os_bak, &os_final),
                );
            }
            return Err(swap_err);
        }

        self.guard.disarm();

        if let Some(parent) = self.final_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            let _ = sync_parent_dir(parent);
        }

        if moved_existing_to_bak {
            let no_cancel = AtomicBool::new(false);
            let _ = remove_file_with_retry(&os_bak, RetryProfile::P2LocalLock, &no_cancel);
        }

        Ok(AtomicCommitReceipt {
            final_path: self.final_path.clone(),
            bytes_written: expected_bytes,
            crc32: expected_crc,
            sha256_hex: expected_sha,
            read_back_verified: options.read_back_verify,
            retry_history,
        })
    }

    pub fn abort(mut self) -> io::Result<()> {
        drop(self.file.take());
        let no_cancel = AtomicBool::new(false);
        let res = remove_file_with_retry(
            &prepare_os_path(self.guard.temp_path()),
            RetryProfile::P2LocalLock,
            &no_cancel,
        );
        self.guard.disarm();
        res
    }
}

impl Write for AtomicFileTransaction {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let file = self
            .file
            .as_mut()
            .ok_or_else(|| io::Error::other("atomic transaction already finalized"))?;
        let n = file.write(buf)?;
        if n > 0 {
            self.crc32.update(&buf[..n]);
            self.sha256.update(&buf[..n]);
            self.bytes_written = self.bytes_written.saturating_add(n as u64);
        }
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(file) = self.file.as_mut() {
            file.flush()?;
        }
        Ok(())
    }
}

impl Seek for AtomicFileTransaction {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let file = self
            .file
            .as_mut()
            .ok_or_else(|| io::Error::other("atomic transaction already finalized"))?;
        file.seek(pos)
    }
}

fn verify_file_hashes(
    path: &Path,
    expected_bytes: u64,
    expected_crc32: u32,
    expected_sha256_hex: &str,
) -> io::Result<()> {
    let mut file = File::open(path)?;
    let mut crc = Crc32Hasher::new();
    let mut sha = Sha256Hasher::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;

    loop {
        let n = match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        crc.update(&buf[..n]);
        sha.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }

    let actual_crc = crc.finalize();
    let actual_sha = sha.finalize_hex();
    if total != expected_bytes || actual_crc != expected_crc32 || actual_sha != expected_sha256_hex {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "read-back integrity mismatch: bytes={total}/{expected_bytes} crc={actual_crc:08x}/{expected_crc32:08x}"
            ),
        ));
    }
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_tx_commits_with_readback_and_preserves_3_phase_swap() {
        let tmp = tempfile::TempDir::new().unwrap();
        let target = tmp.path().join("report.bin");

        let mut tx1 = AtomicFileTransaction::create(&target).unwrap();
        tx1.write_all(b"version-1-data").unwrap();
        tx1.flush().unwrap();
        assert_eq!(tx1.bytes_written(), 14);
        assert!(tx1.temp_path().exists());
        let receipt1 = tx1
            .commit(AtomicCommitOptions {
                read_back_verify: true,
                ..AtomicCommitOptions::default()
            })
            .unwrap();
        assert_eq!(receipt1.bytes_written, 14);
        assert!(receipt1.read_back_verified);
        assert_eq!(fs::read(&target).unwrap(), b"version-1-data");

        let mut tx2 = AtomicFileTransaction::create(&target).unwrap();
        let bak_path = tx2.prev_bak_path().to_path_buf();
        tx2.write_all(b"version-2-replaced").unwrap();
        let receipt2 = tx2
            .commit(AtomicCommitOptions {
                read_back_verify: true,
                ..AtomicCommitOptions::default()
            })
            .unwrap();
        assert_eq!(receipt2.bytes_written, 18);
        assert_eq!(fs::read(&target).unwrap(), b"version-2-replaced");
        assert!(!bak_path.exists());
    }

    #[test]
    fn atomic_tx_drop_and_abort_leave_no_temp_garbage_and_preserve_old() {
        let tmp = tempfile::TempDir::new().unwrap();
        let target = tmp.path().join("keep.txt");
        fs::write(&target, b"precious").unwrap();

        let temp_path = {
            let mut tx = AtomicFileTransaction::create(&target).unwrap();
            tx.write_all(b"incomplete").unwrap();
            tx.temp_path().to_path_buf()
        };
        assert!(!temp_path.exists());
        assert_eq!(fs::read(&target).unwrap(), b"precious");

        let mut tx_abort = AtomicFileTransaction::create(&target).unwrap();
        let abort_temp = tx_abort.temp_path().to_path_buf();
        tx_abort.write_all(b"aborted").unwrap();
        tx_abort.abort().unwrap();
        assert!(!abort_temp.exists());
        assert_eq!(fs::read(&target).unwrap(), b"precious");
    }

    #[test]
    fn staging_filename_respects_255_byte_limit_and_extended_windows_path() {
        let long_cyrillic = "Ф".repeat(200);
        let staged = build_staging_filename(&long_cyrillic, 12345, 99, "troy_part");
        assert!(staged.len() <= MAX_COMPONENT_UTF8_BYTES);
        assert!(staged.starts_with('.'));
        assert!(staged.ends_with(".12345-99.troy_part"));

        let short = to_extended_windows_path(Path::new(r"C:\short\file.txt"));
        assert_eq!(short, PathBuf::from(r"C:\short\file.txt"));

        let long_drive = format!(r"C:\{}\file.txt", "a".repeat(260));
        let ext_drive = to_extended_windows_path(Path::new(&long_drive));
        assert!(ext_drive.to_string_lossy().starts_with(r"\\?\C:\"));

        let long_unc = format!(r"\\server\share\{}\file.txt", "b".repeat(260));
        let ext_unc = to_extended_windows_path(Path::new(&long_unc));
        assert!(ext_unc.to_string_lossy().starts_with(r"\\?\UNC\server\share\"));

        let already_ext = format!(r"\\?\C:\{}\file.txt", "c".repeat(260));
        assert_eq!(
            to_extended_windows_path(Path::new(&already_ext)),
            PathBuf::from(&already_ext)
        );
    }

    #[test]
    fn read_back_verify_detects_corruption() {
        let tmp = tempfile::TempDir::new().unwrap();
        let f = tmp.path().join("corrupt.bin");
        fs::write(&f, b"actual").unwrap();
        let err = verify_file_hashes(&f, 6, 0xDEAD_BEEF, "0000").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn atomic_tx_seek_guard_helpers_and_edge_cases() {
        let tmp = tempfile::TempDir::new().unwrap();
        let target = tmp.path().join("seekable.bin");

        let mut tx = AtomicFileTransaction::create(&target).unwrap();
        assert_eq!(tx.final_path(), target.as_path());
        tx.write_all(b"abcdef").unwrap();
        assert_eq!(tx.seek(SeekFrom::Start(0)).unwrap(), 0);
        tx.write_all(b"XY").unwrap();
        let receipt = tx.commit(AtomicCommitOptions::default()).unwrap();
        assert_eq!(receipt.final_path, target);
        assert_eq!(fs::read(&target).unwrap(), b"XYcdef");

        let mut guard = TempFileCommitGuard::new(tmp.path().join("g.part"));
        assert!(!guard.is_committed());
        guard.disarm();
        assert!(guard.is_committed());

        assert!(sync_parent_dir(tmp.path()).is_ok());
        assert!(build_staging_filename("///", 1, 2, "troy_part").starts_with(".file."));

        let long_rel = format!("{}/file.txt", "r".repeat(250));
        assert_eq!(
            to_extended_windows_path(Path::new(&long_rel)),
            PathBuf::from(&long_rel)
        );

        let large_target = tmp.path().join("large_verify.bin");
        let payload = vec![0xA5u8; 150 * 1024];
        let mut ltx = AtomicFileTransaction::create(&large_target).unwrap();
        ltx.write_all(&payload).unwrap();
        let lrec = ltx
            .commit(AtomicCommitOptions {
                read_back_verify: true,
                ..AtomicCommitOptions::default()
            })
            .unwrap();
        assert_eq!(lrec.bytes_written, payload.len() as u64);
        assert!(lrec.read_back_verified);
        assert_eq!(fs::read(&large_target).unwrap().len(), payload.len());

        let rollback_target = tmp.path().join("rollback_target.bin");
        fs::write(&rollback_target, b"original-safe").unwrap();
        let mut rtx = AtomicFileTransaction::create(&rollback_target).unwrap();
        rtx.write_all(b"new-content").unwrap();
        let vanished_temp = rtx.temp_path().to_path_buf();
        rtx.flush().unwrap();
        let _ = fs::remove_file(&vanished_temp);
        assert!(rtx.commit(AtomicCommitOptions::default()).is_err());
        assert_eq!(fs::read(&rollback_target).unwrap(), b"original-safe");

        let blocker_file = tmp.path().join("not_a_dir");
        fs::write(&blocker_file, b"x").unwrap();
        assert!(AtomicFileTransaction::create(&blocker_file.join("child.bin")).is_err());

        let long_blocked = format!(r"\\.\PhysicalDrive0\{}", "x".repeat(250));
        assert_eq!(
            to_extended_windows_path(Path::new(&long_blocked)),
            PathBuf::from(&long_blocked)
        );
    }
}
