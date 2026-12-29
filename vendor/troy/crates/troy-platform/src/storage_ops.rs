use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::atomic_tx::{AtomicCommitOptions, AtomicFileTransaction};
use crate::backup::{query_available_space, BackupSourceItem};
use crate::deletion::{
    is_reparse_or_symlink, DeleteBatchReport, DeleteMode, DeletionService, OsTrashProvider,
};
use crate::integration::{FileManagerBridge, OsFileManagerBridge};
use crate::safety::{OsSystemPathsPolicy, SystemPathsPolicy};

pub const PREVIEW_HEAD_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetVerification {
    pub exists: bool,
    pub size_bytes: u64,
    pub checksum_or_etag: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerSideTransferOutcome {
    Completed,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageWalkEntry {
    pub source_path: PathBuf,
    pub relative_path: PathBuf,
    pub size_bytes: u64,
    pub is_dir: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DetailedWalkReport {
    pub entries: Vec<StorageWalkEntry>,
    pub skipped_symlinks: Vec<PathBuf>,
}

pub trait StorageWriteStream: Write + Send {
    fn commit(self: Box<Self>) -> io::Result<()>;

    fn abort(self: Box<Self>) -> io::Result<()>;
}

pub struct FileWriteStream {
    tx: Option<AtomicFileTransaction>,
    read_back_verify: bool,
}

impl FileWriteStream {
    pub fn create(final_path: PathBuf) -> io::Result<Self> {
        let tx = AtomicFileTransaction::create(&final_path)?;
        Ok(Self {
            tx: Some(tx),
            read_back_verify: false,
        })
    }

    pub fn create_verified(final_path: PathBuf) -> io::Result<Self> {
        let tx = AtomicFileTransaction::create(&final_path)?;
        Ok(Self {
            tx: Some(tx),
            read_back_verify: true,
        })
    }
}

impl Write for FileWriteStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let tx = self
            .tx
            .as_mut()
            .ok_or_else(|| io::Error::other("write stream already finalized"))?;
        tx.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(tx) = self.tx.as_mut() {
            tx.flush()?;
        }
        Ok(())
    }
}

impl StorageWriteStream for FileWriteStream {
    fn commit(mut self: Box<Self>) -> io::Result<()> {
        let tx = self
            .tx
            .take()
            .ok_or_else(|| io::Error::other("write stream already finalized"))?;
        let _receipt = tx.commit(AtomicCommitOptions {
            read_back_verify: self.read_back_verify,
            ..AtomicCommitOptions::default()
        })?;
        Ok(())
    }

    fn abort(mut self: Box<Self>) -> io::Result<()> {
        if let Some(tx) = self.tx.take() {
            tx.abort()?;
        }
        Ok(())
    }
}

#[must_use]
pub fn is_cloud_placeholder_metadata(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
        const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
        const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
        let attrs = meta.file_attributes();
        (attrs
            & (FILE_ATTRIBUTE_OFFLINE
                | FILE_ATTRIBUTE_RECALL_ON_OPEN
                | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS))
            != 0
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        false
    }
}

fn is_cross_device_error(err: &io::Error) -> bool {
    match err.raw_os_error() {
        #[cfg(windows)]
        Some(17) => true,
        #[cfg(unix)]
        Some(18) => true,
        _ => false,
    }
}

fn rename_no_replace(src: &Path, dst: &Path) -> io::Result<()> {
    if fs::symlink_metadata(dst).is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("destination already exists: {}", dst.display()),
        ));
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

        let src_w: Vec<u16> = src
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let dst_w: Vec<u16> = dst
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let ok = unsafe { MoveFileExW(src_w.as_ptr(), dst_w.as_ptr(), 0) };
        if ok != 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
    #[cfg(not(windows))]
    {
        fs::rename(src, dst)
    }
}

pub trait StorageOpsBackend: Send + Sync {
    fn backend_label(&self) -> &str;

    fn probe_free_space(&self, path: &Path) -> io::Result<Option<u64>>;

    fn open_read(&self, path: &Path) -> io::Result<Box<dyn Read + Send>>;

    fn create_write_stream(
        &self,
        path: &Path,
        expected_size: Option<u64>,
    ) -> io::Result<Box<dyn StorageWriteStream>>;

    fn mkdir_all(&self, path: &Path) -> io::Result<()>;

    fn verify_target(&self, path: &Path, expected_size: Option<u64>) -> io::Result<TargetVerification>;

    fn try_server_side_copy_or_move(
        &self,
        src: &Path,
        dst: &Path,
        is_move: bool,
    ) -> io::Result<ServerSideTransferOutcome>;

    fn delete_batch(&self, paths: &[(PathBuf, u64)], mode: DeleteMode) -> DeleteBatchReport;

    fn preview_head_16k(&self, path: &Path) -> io::Result<Vec<u8>> {
        let mut reader = self.open_read(path)?;
        let mut buf = Vec::new();
        reader.by_ref().take(PREVIEW_HEAD_BYTES as u64).read_to_end(&mut buf)?;
        Ok(buf)
    }

    fn reveal_in_host(&self, path: &Path) -> Result<(), String>;

    fn is_protected_path(&self, path: &Path) -> Result<(), String>;

    fn walk_source(&self, source: &BackupSourceItem) -> io::Result<Vec<StorageWalkEntry>> {
        Ok(vec![StorageWalkEntry {
            source_path: source.path.clone(),
            relative_path: PathBuf::from(&source.name),
            size_bytes: source.allocated_bytes,
            is_dir: source.is_dir,
        }])
    }

    fn remove_target_cleanup(&self, path: &Path) -> io::Result<()> {
        let report = self.delete_batch(&[(path.to_path_buf(), 0)], DeleteMode::Permanent);
        if let Some((_, msg)) = report.failed.into_iter().next() {
            Err(io::Error::other(msg))
        } else {
            Ok(())
        }
    }
}

pub struct LocalStorageOpsBackend {
    label: String,
    policy: OsSystemPathsPolicy,
}

impl Default for LocalStorageOpsBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl LocalStorageOpsBackend {
    #[must_use]
    pub fn new() -> Self {
        Self {
            label: "Local".to_string(),
            policy: OsSystemPathsPolicy::current(),
        }
    }

    pub fn walk_source_detailed(&self, source: &BackupSourceItem) -> io::Result<DetailedWalkReport> {
        let mut report = DetailedWalkReport::default();
        let root_meta = fs::symlink_metadata(&source.path)?;
        if is_reparse_or_symlink(&root_meta) {
            report.skipped_symlinks.push(source.path.clone());
            return Ok(report);
        }
        if !source.is_dir || !root_meta.file_type().is_dir() {
            report.entries.push(StorageWalkEntry {
                source_path: source.path.clone(),
                relative_path: PathBuf::from(&source.name),
                size_bytes: root_meta.len(),
                is_dir: false,
            });
            return Ok(report);
        }

        let mut stack = vec![(source.path.clone(), PathBuf::from(&source.name))];
        while let Some((cur_src, cur_rel)) = stack.pop() {
            let mut has_children = false;
            for entry_res in fs::read_dir(&cur_src)? {
                let entry = entry_res?;
                let child_src = entry.path();
                let child_meta = fs::symlink_metadata(&child_src)?;
                if is_reparse_or_symlink(&child_meta) {
                    report.skipped_symlinks.push(child_src);
                    continue;
                }
                has_children = true;
                let child_rel = cur_rel.join(entry.file_name());
                if child_meta.file_type().is_dir() {
                    stack.push((child_src, child_rel));
                } else {
                    report.entries.push(StorageWalkEntry {
                        source_path: child_src,
                        relative_path: child_rel,
                        size_bytes: child_meta.len(),
                        is_dir: false,
                    });
                }
            }
            if !has_children {
                report.entries.push(StorageWalkEntry {
                    source_path: cur_src,
                    relative_path: cur_rel,
                    size_bytes: 0,
                    is_dir: true,
                });
            }
        }
        Ok(report)
    }
}

impl StorageOpsBackend for LocalStorageOpsBackend {
    fn backend_label(&self) -> &str {
        &self.label
    }

    fn probe_free_space(&self, path: &Path) -> io::Result<Option<u64>> {
        match query_available_space(path) {
            Ok(avail) => Ok(Some(avail)),
            Err(msg) => Err(io::Error::other(msg)),
        }
    }

    fn open_read(&self, path: &Path) -> io::Result<Box<dyn Read + Send>> {
        Ok(Box::new(File::open(path)?))
    }

    fn create_write_stream(
        &self,
        path: &Path,
        _expected_size: Option<u64>,
    ) -> io::Result<Box<dyn StorageWriteStream>> {
        Ok(Box::new(FileWriteStream::create(path.to_path_buf())?))
    }

    fn mkdir_all(&self, path: &Path) -> io::Result<()> {
        fs::create_dir_all(path)
    }

    fn verify_target(
        &self,
        path: &Path,
        _expected_size: Option<u64>,
    ) -> io::Result<TargetVerification> {
        match fs::metadata(path) {
            Ok(meta) => Ok(TargetVerification {
                exists: true,
                size_bytes: meta.len(),
                checksum_or_etag: None,
            }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(TargetVerification {
                exists: false,
                size_bytes: 0,
                checksum_or_etag: None,
            }),
            Err(e) => Err(e),
        }
    }

    fn try_server_side_copy_or_move(
        &self,
        src: &Path,
        dst: &Path,
        is_move: bool,
    ) -> io::Result<ServerSideTransferOutcome> {
        if !is_move {
            return Ok(ServerSideTransferOutcome::Unsupported);
        }
        if let Err(reason) = self.policy.check(src) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                reason.to_string(),
            ));
        }
        if let Err(reason) = self.policy.check(dst) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                reason.to_string(),
            ));
        }
        if let Some(parent) = dst.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        match rename_no_replace(src, dst) {
            Ok(()) => Ok(ServerSideTransferOutcome::Completed),
            Err(e) if is_cross_device_error(&e) => Ok(ServerSideTransferOutcome::Unsupported),
            Err(e) => Err(e),
        }
    }

    fn delete_batch(&self, paths: &[(PathBuf, u64)], mode: DeleteMode) -> DeleteBatchReport {
        let svc = DeletionService::new();
        let trash = OsTrashProvider;
        svc.delete_paths(paths, mode, &self.policy, &trash)
    }

    fn preview_head_16k(&self, path: &Path) -> io::Result<Vec<u8>> {
        let sym_meta = fs::symlink_metadata(path)?;
        if is_cloud_placeholder_metadata(&sym_meta) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "cloud placeholder file not hydrated",
            ));
        }
        let target_meta = if sym_meta.file_type().is_symlink() {
            fs::metadata(path)?
        } else {
            sym_meta
        };
        if !target_meta.file_type().is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "preview only supports regular files",
            ));
        }
        if is_cloud_placeholder_metadata(&target_meta) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "cloud placeholder file not hydrated",
            ));
        }
        let mut file = File::open(path)?;
        let mut buf = Vec::new();
        io::Read::by_ref(&mut file)
            .take(PREVIEW_HEAD_BYTES as u64)
            .read_to_end(&mut buf)?;
        Ok(buf)
    }

    fn reveal_in_host(&self, path: &Path) -> Result<(), String> {
        OsFileManagerBridge.reveal_in_file_manager(path)
    }

    fn is_protected_path(&self, path: &Path) -> Result<(), String> {
        self.policy
            .check(path)
            .map_err(|r| r.description().to_string())
    }

    fn walk_source(&self, source: &BackupSourceItem) -> io::Result<Vec<StorageWalkEntry>> {
        Ok(self.walk_source_detailed(source)?.entries)
    }
}

#[derive(Debug, Default)]
struct MemoryStorageState {
    files: BTreeMap<String, Vec<u8>>,
    dirs: BTreeSet<String>,
    protected: BTreeSet<String>,
    free_space: Option<u64>,
    enable_server_side: bool,
    server_side_ops: usize,
    aborted_streams: usize,
    revealed_paths: Vec<PathBuf>,
    fail_read_paths: BTreeSet<String>,
}

fn normalize_mem_key(path: &Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    s.trim_end_matches('/').to_string()
}

#[derive(Debug, Clone)]
pub struct MemoryStorageOpsBackend {
    label: String,
    state: Arc<Mutex<MemoryStorageState>>,
}

impl MemoryStorageOpsBackend {
    fn lock_state(&self) -> std::sync::MutexGuard<'_, MemoryStorageState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            state: Arc::new(Mutex::new(MemoryStorageState::default())),
        }
    }

    pub fn insert_file(&self, path: impl AsRef<Path>, data: impl Into<Vec<u8>>) {
        let mut st = self.lock_state();
        st.files.insert(normalize_mem_key(path.as_ref()), data.into());
    }

    #[must_use]
    pub fn read_file(&self, path: impl AsRef<Path>) -> Option<Vec<u8>> {
        self.lock_state()
            .files
            .get(&normalize_mem_key(path.as_ref()))
            .cloned()
    }

    pub fn set_free_space(&self, bytes: Option<u64>) {
        self.lock_state().free_space = bytes;
    }

    pub fn set_server_side_enabled(&self, enabled: bool) {
        self.lock_state().enable_server_side = enabled;
    }

    pub fn add_protected_path(&self, path: impl AsRef<Path>) {
        self.lock_state()
            .protected
            .insert(normalize_mem_key(path.as_ref()));
    }

    pub fn set_fail_read(&self, path: impl AsRef<Path>) {
        self.lock_state()
            .fail_read_paths
            .insert(normalize_mem_key(path.as_ref()));
    }

    #[must_use]
    pub fn server_side_ops_count(&self) -> usize {
        self.lock_state().server_side_ops
    }

    #[must_use]
    pub fn aborted_streams_count(&self) -> usize {
        self.lock_state().aborted_streams
    }

    #[must_use]
    pub fn revealed_paths(&self) -> Vec<PathBuf> {
        self.lock_state().revealed_paths.clone()
    }
}

struct MemoryWriteStream {
    key: String,
    buf: Vec<u8>,
    state: Arc<Mutex<MemoryStorageState>>,
    finalized: bool,
}

impl Write for MemoryWriteStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl StorageWriteStream for MemoryWriteStream {
    fn commit(mut self: Box<Self>) -> io::Result<()> {
        self.finalized = true;
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.files.insert(self.key.clone(), std::mem::take(&mut self.buf));
        Ok(())
    }

    fn abort(mut self: Box<Self>) -> io::Result<()> {
        self.finalized = true;
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.aborted_streams += 1;
        Ok(())
    }
}

impl Drop for MemoryWriteStream {
    fn drop(&mut self) {
        if !self.finalized {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.aborted_streams += 1;
        }
    }
}

impl StorageOpsBackend for MemoryStorageOpsBackend {
    fn backend_label(&self) -> &str {
        &self.label
    }

    fn probe_free_space(&self, _path: &Path) -> io::Result<Option<u64>> {
        Ok(self.state.lock().unwrap_or_else(|e| e.into_inner()).free_space)
    }

    fn open_read(&self, path: &Path) -> io::Result<Box<dyn Read + Send>> {
        let key = normalize_mem_key(path);
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.fail_read_paths.contains(&key) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("injected read error for {key}"),
            ));
        }
        let data = st
            .files
            .get(&key)
            .cloned()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("not found: {key}")))?;
        Ok(Box::new(io::Cursor::new(data)))
    }

    fn create_write_stream(
        &self,
        path: &Path,
        _expected_size: Option<u64>,
    ) -> io::Result<Box<dyn StorageWriteStream>> {
        Ok(Box::new(MemoryWriteStream {
            key: normalize_mem_key(path),
            buf: Vec::new(),
            state: Arc::clone(&self.state),
            finalized: false,
        }))
    }

    fn mkdir_all(&self, path: &Path) -> io::Result<()> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.dirs.insert(normalize_mem_key(path));
        Ok(())
    }

    fn verify_target(
        &self,
        path: &Path,
        _expected_size: Option<u64>,
    ) -> io::Result<TargetVerification> {
        let key = normalize_mem_key(path);
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(data) = st.files.get(&key) {
            Ok(TargetVerification {
                exists: true,
                size_bytes: data.len() as u64,
                checksum_or_etag: Some(format!("{:08x}", crc32fast::hash(data))),
            })
        } else {
            Ok(TargetVerification {
                exists: false,
                size_bytes: 0,
                checksum_or_etag: None,
            })
        }
    }

    fn try_server_side_copy_or_move(
        &self,
        src: &Path,
        dst: &Path,
        is_move: bool,
    ) -> io::Result<ServerSideTransferOutcome> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !st.enable_server_side {
            return Ok(ServerSideTransferOutcome::Unsupported);
        }
        let src_key = normalize_mem_key(src);
        let dst_key = normalize_mem_key(dst);
        let Some(data) = st.files.get(&src_key).cloned() else {
            return Ok(ServerSideTransferOutcome::Unsupported);
        };
        st.files.insert(dst_key, data);
        if is_move {
            st.files.remove(&src_key);
        }
        st.server_side_ops += 1;
        Ok(ServerSideTransferOutcome::Completed)
    }

    fn delete_batch(&self, paths: &[(PathBuf, u64)], _mode: DeleteMode) -> DeleteBatchReport {
        let mut report = DeleteBatchReport::default();
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        for (path, bytes) in paths {
            let key = normalize_mem_key(path);
            if st.protected.contains(&key) {
                report.failed.push((path.clone(), "protected path".to_string()));
                continue;
            }
            let prefix = format!("{key}/");
            let removed_exact = st.files.remove(&key).is_some();
            let nested: Vec<String> = st
                .files
                .keys()
                .filter(|k| k.starts_with(&prefix))
                .cloned()
                .collect();
            for nk in &nested {
                st.files.remove(nk);
            }
            st.dirs.remove(&key);
            if removed_exact || !nested.is_empty() {
                report.succeeded.push(path.clone());
                report.total_freed_bytes = report.total_freed_bytes.saturating_add(*bytes);
            } else {
                report
                    .failed
                    .push((path.clone(), "path not found".to_string()));
            }
        }
        report
    }

    fn reveal_in_host(&self, path: &Path) -> Result<(), String> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .revealed_paths
            .push(path.to_path_buf());
        Ok(())
    }

    fn is_protected_path(&self, path: &Path) -> Result<(), String> {
        let key = normalize_mem_key(path);
        if self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .protected
            .contains(&key)
        {
            Err(format!("Protected path: {key}"))
        } else {
            Ok(())
        }
    }

    fn walk_source(&self, source: &BackupSourceItem) -> io::Result<Vec<StorageWalkEntry>> {
        let root_key = normalize_mem_key(&source.path);
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !source.is_dir {
            let size = st
                .files
                .get(&root_key)
                .map_or(source.allocated_bytes, |v| v.len() as u64);
            return Ok(vec![StorageWalkEntry {
                source_path: source.path.clone(),
                relative_path: PathBuf::from(&source.name),
                size_bytes: size,
                is_dir: false,
            }]);
        }
        let prefix = format!("{root_key}/");
        let mut out = Vec::new();
        for (k, v) in &st.files {
            if let Some(tail) = k.strip_prefix(&prefix) {
                out.push(StorageWalkEntry {
                    source_path: PathBuf::from(k),
                    relative_path: PathBuf::from(&source.name).join(tail),
                    size_bytes: v.len() as u64,
                    is_dir: false,
                });
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_storage_backend_covers_streaming_preview_server_side_and_protection() {
        let mem = MemoryStorageOpsBackend::new("S3: test-bucket");
        assert_eq!(mem.backend_label(), "S3: test-bucket");
        mem.set_free_space(Some(10_000));
        assert_eq!(mem.probe_free_space(Path::new("/")).unwrap(), Some(10_000));

        let large = vec![b'X'; PREVIEW_HEAD_BYTES + 4096];
        let mut ws = mem
            .create_write_stream(Path::new("/bucket/large.bin"), Some(large.len() as u64))
            .unwrap();
        ws.write_all(&large).unwrap();
        ws.flush().unwrap();
        ws.commit().unwrap();

        let ver = mem
            .verify_target(Path::new("/bucket/large.bin"), Some(large.len() as u64))
            .unwrap();
        assert!(ver.exists);
        assert_eq!(ver.size_bytes, large.len() as u64);
        assert!(ver.checksum_or_etag.is_some());

        let head = mem.preview_head_16k(Path::new("/bucket/large.bin")).unwrap();
        assert_eq!(head.len(), PREVIEW_HEAD_BYTES);

        let mut ws2 = mem
            .create_write_stream(Path::new("/bucket/aborted.bin"), None)
            .unwrap();
        ws2.write_all(b"partial").unwrap();
        ws2.abort().unwrap();
        assert_eq!(mem.aborted_streams_count(), 1);
        assert!(!mem
            .verify_target(Path::new("/bucket/aborted.bin"), None)
            .unwrap()
            .exists);

        assert_eq!(
            mem.try_server_side_copy_or_move(
                Path::new("/bucket/large.bin"),
                Path::new("/bucket/copy.bin"),
                false
            )
            .unwrap(),
            ServerSideTransferOutcome::Unsupported
        );
        mem.set_server_side_enabled(true);
        assert_eq!(
            mem.try_server_side_copy_or_move(
                Path::new("/bucket/large.bin"),
                Path::new("/bucket/copy.bin"),
                false
            )
            .unwrap(),
            ServerSideTransferOutcome::Completed
        );
        assert_eq!(mem.server_side_ops_count(), 1);

        mem.add_protected_path(Path::new("/bucket"));
        assert!(mem.is_protected_path(Path::new("/bucket")).is_err());
        assert!(mem.is_protected_path(Path::new("/bucket/copy.bin")).is_ok());
        mem.reveal_in_host(Path::new("/bucket/copy.bin")).unwrap();
        assert_eq!(mem.revealed_paths().len(), 1);

        let report = mem.delete_batch(
            &[
                (PathBuf::from("/bucket"), 100),
                (PathBuf::from("/bucket/copy.bin"), 200),
            ],
            DeleteMode::Permanent,
        );
        assert_eq!(report.succeeded.len(), 1);
        assert_eq!(report.failed.len(), 1);
    }

    #[test]
    fn local_storage_backend_uses_atomic_tx_empty_dirs_and_safe_server_side_move() {
        let tmp = tempfile::TempDir::new().unwrap();
        let backend = LocalStorageOpsBackend::default();
        assert_eq!(backend.backend_label(), "Local");
        assert!(backend.probe_free_space(tmp.path()).unwrap().is_some());

        let sub = tmp.path().join("src_dir");
        let empty_sub = sub.join("empty_folder");
        backend.mkdir_all(&empty_sub).unwrap();
        let f1 = sub.join("hello.txt");
        let mut ws = backend.create_write_stream(&f1, Some(5)).unwrap();
        ws.write_all(b"hello").unwrap();
        ws.commit().unwrap();

        let ver = backend.verify_target(&f1, Some(5)).unwrap();
        assert!(ver.exists);
        assert_eq!(ver.size_bytes, 5);
        assert_eq!(backend.preview_head_16k(&f1).unwrap(), b"hello");
        assert!(backend.preview_head_16k(&sub).is_err());

        let walked = backend
            .walk_source(&BackupSourceItem {
                path: sub.clone(),
                name: "src_dir".to_string(),
                allocated_bytes: 5,
                is_dir: true,
            })
            .unwrap();
        assert_eq!(walked.len(), 2);
        assert!(walked.iter().any(|e| !e.is_dir && e.relative_path == PathBuf::from("src_dir").join("hello.txt")));
        assert!(walked.iter().any(|e| e.is_dir && e.relative_path == PathBuf::from("src_dir").join("empty_folder")));

        let aborted = tmp.path().join("aborted.bin");
        let mut ws_abort = backend.create_write_stream(&aborted, None).unwrap();
        ws_abort.write_all(b"temp").unwrap();
        ws_abort.abort().unwrap();
        assert!(!aborted.exists());

        let existing_dst = tmp.path().join("existing.txt");
        fs::write(&existing_dst, b"do-not-overwrite").unwrap();
        assert_eq!(
            backend
                .try_server_side_copy_or_move(&f1, &existing_dst, true)
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(&existing_dst).unwrap(), b"do-not-overwrite");

        #[cfg(windows)]
        {
            let err = backend
                .try_server_side_copy_or_move(&f1, Path::new(r"C:\Windows\evil.txt"), true)
                .unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        }

        let moved = tmp.path().join("moved.txt");
        assert_eq!(
            backend.try_server_side_copy_or_move(&f1, &moved, true).unwrap(),
            ServerSideTransferOutcome::Completed
        );
        assert!(moved.exists());
        assert!(!f1.exists());
        assert_eq!(
            backend.try_server_side_copy_or_move(&moved, &f1, false).unwrap(),
            ServerSideTransferOutcome::Unsupported
        );

        let verified_file = tmp.path().join("verified.bin");
        let mut vws = Box::new(FileWriteStream::create_verified(verified_file.clone()).unwrap());
        vws.write_all(b"verify-me").unwrap();
        vws.flush().unwrap();
        vws.commit().unwrap();
        let mut rdr = backend.open_read(&verified_file).unwrap();
        let mut read_back = Vec::new();
        rdr.read_to_end(&mut read_back).unwrap();
        assert_eq!(read_back, b"verify-me");

        let single_walk = backend
            .walk_source(&BackupSourceItem {
                path: verified_file.clone(),
                name: "verified.bin".to_string(),
                allocated_bytes: 9,
                is_dir: false,
            })
            .unwrap();
        assert_eq!(single_walk.len(), 1);
        assert!(backend.is_protected_path(&verified_file).is_ok());
        assert!(backend.remove_target_cleanup(&verified_file).is_ok());
        assert!(!verified_file.exists());
        assert!(backend.remove_target_cleanup(&verified_file).is_err());

        let mem = MemoryStorageOpsBackend::new("MemExtra");
        mem.insert_file("/dir/a.txt", b"aaa".to_vec());
        assert_eq!(mem.read_file("/dir/a.txt"), Some(b"aaa".to_vec()));
        mem.set_fail_read("/dir/a.txt");
        assert!(mem.open_read(Path::new("/dir/a.txt")).is_err());
        let walked_mem = mem
            .walk_source(&BackupSourceItem {
                path: PathBuf::from("/dir"),
                name: "dir".to_string(),
                allocated_bytes: 3,
                is_dir: true,
            })
            .unwrap();
        assert_eq!(walked_mem.len(), 1);
        let walked_mem_file = mem
            .walk_source(&BackupSourceItem {
                path: PathBuf::from("/dir/a.txt"),
                name: "a.txt".to_string(),
                allocated_bytes: 3,
                is_dir: false,
            })
            .unwrap();
        assert_eq!(walked_mem_file.len(), 1);
        let dropped_ws = mem.create_write_stream(Path::new("/dir/drop.bin"), None).unwrap();
        drop(dropped_ws);
        assert_eq!(mem.aborted_streams_count(), 1);

        mem.mkdir_all(Path::new("/dir/sub")).unwrap();
        mem.set_server_side_enabled(true);
        assert_eq!(
            mem.try_server_side_copy_or_move(
                Path::new("/dir/missing.txt"),
                Path::new("/dir/dst.txt"),
                true
            )
            .unwrap(),
            ServerSideTransferOutcome::Unsupported
        );
        assert_eq!(
            mem.try_server_side_copy_or_move(
                Path::new("/dir/a.txt"),
                Path::new("/dir/moved.txt"),
                true
            )
            .unwrap(),
            ServerSideTransferOutcome::Completed
        );
        assert!(mem.read_file("/dir/a.txt").is_none());
        assert_eq!(mem.read_file("/dir/moved.txt"), Some(b"aaa".to_vec()));
        let del_rep = mem.delete_batch(
            &[
                (PathBuf::from("/dir"), 3),
                (PathBuf::from("/nonexistent"), 1),
            ],
            DeleteMode::Permanent,
        );
        assert_eq!(del_rep.succeeded.len(), 1);
        assert_eq!(del_rep.failed.len(), 1);

        assert!(!backend
            .verify_target(&tmp.path().join("absent_target.bin"), None)
            .unwrap()
            .exists);
        let to_del = tmp.path().join("local_del.bin");
        fs::write(&to_del, b"1234").unwrap();
        let local_del_rep = backend.delete_batch(&[(to_del.clone(), 4)], DeleteMode::Permanent);
        assert_eq!(local_del_rep.succeeded, vec![to_del]);
        assert!(backend
            .walk_source(&BackupSourceItem {
                path: tmp.path().join("no_such_src"),
                name: "no_such_src".to_string(),
                allocated_bytes: 0,
                is_dir: true,
            })
            .is_err());
        #[cfg(windows)]
        {
            assert!(backend.is_protected_path(Path::new(r"C:\Windows")).is_err());
            assert_eq!(
                backend
                    .try_server_side_copy_or_move(
                        Path::new(r"C:\Windows\notepad.exe"),
                        &tmp.path().join("dst.exe"),
                        true
                    )
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::PermissionDenied
            );
            assert!(!is_cross_device_error(&io::Error::other("x")));
            assert!(is_cross_device_error(&io::Error::from_raw_os_error(17)));

            let offline_file = tmp.path().join("cloud_stub.bin");
            fs::write(&offline_file, b"stub").unwrap();
            {
                use std::os::windows::ffi::OsStrExt;
                use windows_sys::Win32::Storage::FileSystem::{
                    SetFileAttributesW, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_OFFLINE,
                };
                let wide: Vec<u16> = offline_file
                    .as_os_str()
                    .encode_wide()
                    .chain(std::iter::once(0))
                    .collect();
                let ok = unsafe { SetFileAttributesW(wide.as_ptr(), FILE_ATTRIBUTE_OFFLINE) };
                if ok != 0 {
                    let err = backend.preview_head_16k(&offline_file).unwrap_err();
                    assert_eq!(err.kind(), io::ErrorKind::Unsupported);
                    let _ = unsafe { SetFileAttributesW(wide.as_ptr(), FILE_ATTRIBUTE_NORMAL) };
                }
            }

            let target_dir = tmp.path().join("junc_target");
            fs::create_dir_all(&target_dir).unwrap();
            let walk_root = tmp.path().join("walk_with_junc");
            fs::create_dir_all(&walk_root).unwrap();
            let junc_path = walk_root.join("link_dir");
            let status = std::process::Command::new("cmd")
                .args([
                    "/C",
                    "mklink",
                    "/J",
                    &junc_path.to_string_lossy(),
                    &target_dir.to_string_lossy(),
                ])
                .status();
            if status.is_ok_and(|s| s.success()) {
                let detailed = backend
                    .walk_source_detailed(&BackupSourceItem {
                        path: walk_root.clone(),
                        name: "walk_with_junc".to_string(),
                        allocated_bytes: 0,
                        is_dir: true,
                    })
                    .unwrap();
                assert_eq!(detailed.skipped_symlinks.len(), 1);
                let root_junc = backend
                    .walk_source_detailed(&BackupSourceItem {
                        path: junc_path.clone(),
                        name: "link_dir".to_string(),
                        allocated_bytes: 0,
                        is_dir: true,
                    })
                    .unwrap();
                assert_eq!(root_junc.skipped_symlinks.len(), 1);
                let _ = fs::remove_dir(&junc_path);
            }
        }

        struct MinimalBackend;
        impl StorageOpsBackend for MinimalBackend {
            fn backend_label(&self) -> &str {
                "Minimal"
            }
            fn probe_free_space(&self, _path: &Path) -> io::Result<Option<u64>> {
                Ok(None)
            }
            fn open_read(&self, _path: &Path) -> io::Result<Box<dyn Read + Send>> {
                Ok(Box::new(io::Cursor::new(b"mini".to_vec())))
            }
            fn create_write_stream(
                &self,
                _path: &Path,
                _expected_size: Option<u64>,
            ) -> io::Result<Box<dyn StorageWriteStream>> {
                Err(io::Error::other("unsupported"))
            }
            fn mkdir_all(&self, _path: &Path) -> io::Result<()> {
                Ok(())
            }
            fn verify_target(
                &self,
                _path: &Path,
                _expected_size: Option<u64>,
            ) -> io::Result<TargetVerification> {
                Ok(TargetVerification {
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
            fn delete_batch(&self, _paths: &[(PathBuf, u64)], _mode: DeleteMode) -> DeleteBatchReport {
                DeleteBatchReport::default()
            }
            fn reveal_in_host(&self, _path: &Path) -> Result<(), String> {
                Ok(())
            }
            fn is_protected_path(&self, _path: &Path) -> Result<(), String> {
                Ok(())
            }
        }

        let mini = MinimalBackend;
        assert_eq!(mini.backend_label(), "Minimal");
        assert_eq!(mini.probe_free_space(Path::new("/")).unwrap(), None);
        assert!(mini.create_write_stream(Path::new("/a"), None).is_err());
        assert!(mini.mkdir_all(Path::new("/d")).is_ok());
        assert!(!mini.verify_target(Path::new("/a"), None).unwrap().exists);
        assert_eq!(
            mini.try_server_side_copy_or_move(Path::new("/a"), Path::new("/b"), false)
                .unwrap(),
            ServerSideTransferOutcome::Unsupported
        );
        assert!(mini.delete_batch(&[], DeleteMode::Permanent).succeeded.is_empty());
        assert!(mini.reveal_in_host(Path::new("/a")).is_ok());
        assert!(mini.is_protected_path(Path::new("/a")).is_ok());
        assert_eq!(mini.preview_head_16k(Path::new("/a")).unwrap(), b"mini");
        let default_walk = mini
            .walk_source(&BackupSourceItem {
                path: PathBuf::from("/a"),
                name: "a".to_string(),
                allocated_bytes: 4,
                is_dir: false,
            })
            .unwrap();
        assert_eq!(default_walk.len(), 1);
    }
}
