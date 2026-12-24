//! Cross-protocol transfer engine (`CrossProtocolTransferEngine`), bounded 8–16 MiB
//! streaming `RingBufferPipe`, and QUASAR-hardened [`QuasarStorageOpsBackend`] wrapper
//! enforcing protocol protected paths, permanent-delete-only remote semantics, 16 KiB
//! preview caps, Streamer Mode label masking, and host Reveal routing.

#![allow(dead_code)]

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use troy_platform::{
    BackupMode, BackupRequest, DeleteBatchReport, DeleteMode, ServerSideTransferOutcome,
    StorageOpsBackend, StorageWalkEntry, StorageWriteStream, StreamingZipWriter,
    TargetVerification, TaskQueueManager, PREVIEW_HEAD_BYTES,
};

use crate::troy_audit::types::{
    paths_eq_case_aware, AuditProtocol, QuasarEndpoint, RevealRequest,
};

/// Default bounded ring-buffer capacity for cross-protocol streaming (8 MiB).
pub const DEFAULT_RING_BUFFER_BYTES: usize = 8 * 1024 * 1024;
/// Upper bound for bounded ring-buffer capacity (16 MiB).
pub const MAX_RING_BUFFER_BYTES: usize = 16 * 1024 * 1024;
/// Default streaming chunk size (256 KiB).
pub const DEFAULT_PIPE_CHUNK_BYTES: usize = 256 * 1024;

/// Protected POSIX root and top-level system directories rejected on SSH/SFTP endpoints.
const PROTECTED_POSIX_DIRS: &[&str] = &[
    "/",
    "/bin",
    "/boot",
    "/dev",
    "/etc",
    "/lib",
    "/lib64",
    "/proc",
    "/root",
    "/run",
    "/sbin",
    "/sys",
    "/usr",
    "/var",
];

/// Callback invoked when embedded Troy triggers "Reveal" on a local or remote item.
pub type RevealHandler = Arc<dyn Fn(RevealRequest) -> Result<(), String> + Send + Sync>;

/// Hardened [`StorageOpsBackend`] adapter decorating any protocol backend with:
/// - Streamer Mode safe `backend_label()`,
/// - Protocol-specific protected-path guards (SSH/SFTP system roots, FTP `/`, S3 bucket root, SMB share root),
/// - Permanent-delete-only enforcement on remote protocols,
/// - 16 KiB Quick Preview cap,
/// - Host `RevealRequest` emission into QUASAR's File Manager / SSH Explorer / S3 Browser.
pub struct QuasarStorageOpsBackend {
    endpoint: QuasarEndpoint,
    inner: Arc<dyn StorageOpsBackend>,
    streamer_mode: bool,
    effective_label: String,
    reveal_handler: Option<RevealHandler>,
}

impl QuasarStorageOpsBackend {
    /// Wraps `inner` for `endpoint` with optional Streamer Mode masking and host reveal routing.
    #[must_use]
    pub fn new(
        endpoint: QuasarEndpoint,
        inner: Arc<dyn StorageOpsBackend>,
        streamer_mode: bool,
        reveal_handler: Option<RevealHandler>,
    ) -> Self {
        let effective_label = if streamer_mode {
            endpoint.masked_label()
        } else {
            format!("{} {}", endpoint.protocol().badge(), endpoint.display_label())
        };
        Self {
            endpoint,
            inner,
            streamer_mode,
            effective_label,
            reveal_handler,
        }
    }

    /// Returns the underlying QUASAR endpoint descriptor.
    #[must_use]
    pub fn endpoint(&self) -> &QuasarEndpoint {
        &self.endpoint
    }

    /// Returns `true` when Streamer Mode masking is active on this adapter.
    #[must_use]
    pub const fn streamer_mode(&self) -> bool {
        self.streamer_mode
    }

    /// Returns the inner protocol backend.
    #[must_use]
    pub fn inner(&self) -> &Arc<dyn StorageOpsBackend> {
        &self.inner
    }

    /// Evaluates protocol-specific protected-path guards for `endpoint` and `path`.
    pub fn check_protocol_protected_path(
        endpoint: &QuasarEndpoint,
        path: &Path,
    ) -> Result<(), String> {
        match endpoint {
            QuasarEndpoint::Local { .. } => Ok(()),
            QuasarEndpoint::Ssh { .. } | QuasarEndpoint::Sftp { .. } => {
                let norm = normalize_posix_path(path);
                if norm.is_empty() || PROTECTED_POSIX_DIRS.contains(&norm.as_str()) {
                    return Err(format!(
                        "Refusing destructive operation on protected remote system path: {}",
                        if norm.is_empty() { "/" } else { &norm }
                    ));
                }
                Ok(())
            }
            QuasarEndpoint::Ftp { .. } => {
                let norm = normalize_posix_path(path);
                if norm.is_empty() || norm == "/" {
                    return Err(
                        "Refusing destructive operation on protected FTP root directory (/)"
                            .to_string(),
                    );
                }
                Ok(())
            }
            QuasarEndpoint::S3 { bucket, .. } => {
                let raw = path.to_string_lossy().replace('\\', "/");
                let trimmed = raw.trim();
                let stripped = trimmed
                    .strip_prefix("s3://")
                    .or_else(|| trimmed.strip_prefix("S3://"))
                    .unwrap_or(trimmed);
                let clean = stripped.trim_matches('/');
                if clean.is_empty() || clean == bucket.as_str() {
                    return Err(format!(
                        "Refusing destructive operation on protected S3 bucket root: s3://{bucket}"
                    ));
                }
                Ok(())
            }
            QuasarEndpoint::Smb { share_root, .. } => {
                let raw = path.to_string_lossy();
                if raw.trim().is_empty()
                    || paths_eq_case_aware(path, share_root)
                    || is_unc_server_only(&raw)
                {
                    return Err(format!(
                        "Refusing destructive operation on protected SMB share root: {}",
                        share_root.display()
                    ));
                }
                Ok(())
            }
        }
    }
}

impl StorageOpsBackend for QuasarStorageOpsBackend {
    fn backend_label(&self) -> &str {
        &self.effective_label
    }

    fn probe_free_space(&self, path: &Path) -> io::Result<Option<u64>> {
        if self.endpoint.protocol() == AuditProtocol::S3 {
            return Ok(None);
        }
        self.inner.probe_free_space(path)
    }

    fn open_read(&self, path: &Path) -> io::Result<Box<dyn Read + Send>> {
        self.inner.open_read(path)
    }

    fn create_write_stream(
        &self,
        path: &Path,
        expected_size: Option<u64>,
    ) -> io::Result<Box<dyn StorageWriteStream>> {
        self.inner.create_write_stream(path, expected_size)
    }

    fn mkdir_all(&self, path: &Path) -> io::Result<()> {
        self.inner.mkdir_all(path)
    }

    fn verify_target(
        &self,
        path: &Path,
        expected_size: Option<u64>,
    ) -> io::Result<TargetVerification> {
        self.inner.verify_target(path, expected_size)
    }

    fn try_server_side_copy_or_move(
        &self,
        src: &Path,
        dst: &Path,
        is_move: bool,
    ) -> io::Result<ServerSideTransferOutcome> {
        if is_move {
            if let Err(reason) = self.is_protected_path(src) {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, reason));
            }
        }
        self.inner.try_server_side_copy_or_move(src, dst, is_move)
    }

    fn delete_batch(&self, paths: &[(PathBuf, u64)], mode: DeleteMode) -> DeleteBatchReport {
        let effective_mode = if self.endpoint.protocol().permanent_delete_only() {
            DeleteMode::Permanent
        } else {
            mode
        };

        let mut report = DeleteBatchReport::default();
        let mut allowed = Vec::with_capacity(paths.len());
        for (path, size) in paths {
            match self.is_protected_path(path) {
                Ok(()) => allowed.push((path.clone(), *size)),
                Err(reason) => report.failed.push((path.clone(), reason)),
            }
        }

        if !allowed.is_empty() {
            let sub = self.inner.delete_batch(&allowed, effective_mode);
            report.succeeded.extend(sub.succeeded);
            report.failed.extend(sub.failed);
            report.total_freed_bytes = report
                .total_freed_bytes
                .saturating_add(sub.total_freed_bytes);
        }
        report
    }

    fn preview_head_16k(&self, path: &Path) -> io::Result<Vec<u8>> {
        let mut bytes = self.inner.preview_head_16k(path)?;
        if bytes.len() > PREVIEW_HEAD_BYTES {
            bytes.truncate(PREVIEW_HEAD_BYTES);
        }
        Ok(bytes)
    }

    fn reveal_in_host(&self, path: &Path) -> Result<(), String> {
        if let Some(handler) = &self.reveal_handler {
            let remote_path = format_remote_path_for_protocol(self.endpoint.protocol(), path);
            return handler(RevealRequest {
                protocol: self.endpoint.protocol(),
                endpoint: self.endpoint.clone(),
                path: path.to_path_buf(),
                remote_path,
            });
        }
        if self.endpoint.protocol() == AuditProtocol::Local {
            return self.inner.reveal_in_host(path);
        }
        Err(format!(
            "No QUASAR host reveal handler registered for {} endpoint",
            self.endpoint.protocol().label()
        ))
    }

    fn is_protected_path(&self, path: &Path) -> Result<(), String> {
        Self::check_protocol_protected_path(&self.endpoint, path)?;
        self.inner.is_protected_path(path)
    }

    fn walk_source(&self, source: &troy_platform::BackupSourceItem) -> io::Result<Vec<StorageWalkEntry>> {
        self.inner.walk_source(source)
    }

    fn remove_target_cleanup(&self, path: &Path) -> io::Result<()> {
        if self.is_protected_path(path).is_err() {
            return Ok(());
        }
        self.inner.remove_target_cleanup(path)
    }
}

/// Bounded streaming ring-buffer pipe decoupling source reads from destination writes at
/// constant 8–16 MiB peak RAM even for multi-gigabyte cross-protocol transfers.
#[derive(Debug, Clone, Copy)]
pub struct RingBufferPipe {
    capacity_bytes: usize,
    chunk_bytes: usize,
}

impl Default for RingBufferPipe {
    fn default() -> Self {
        Self {
            capacity_bytes: DEFAULT_RING_BUFFER_BYTES,
            chunk_bytes: DEFAULT_PIPE_CHUNK_BYTES,
        }
    }
}

impl RingBufferPipe {
    /// Creates a ring-buffer pipe with `capacity_bytes` total buffered capacity and
    /// `chunk_bytes` transfer chunk size (capped at [`MAX_RING_BUFFER_BYTES`]).
    #[must_use]
    pub fn new(capacity_bytes: usize, chunk_bytes: usize) -> Self {
        let clamped_chunk = chunk_bytes.clamp(4 * 1024, 1024 * 1024);
        let clamped_cap = capacity_bytes.clamp(clamped_chunk * 2, MAX_RING_BUFFER_BYTES);
        Self {
            capacity_bytes: clamped_cap,
            chunk_bytes: clamped_chunk,
        }
    }

    /// Returns the configured buffer capacity in bytes.
    #[must_use]
    pub const fn capacity_bytes(&self) -> usize {
        self.capacity_bytes
    }

    /// Returns the number of bounded chunk slots in flight between reader and writer.
    #[must_use]
    pub fn slot_count(&self) -> usize {
        (self.capacity_bytes / self.chunk_bytes).max(2)
    }

    /// Streams all bytes from `reader` into `writer` across a bounded concurrent ring buffer,
    /// calling `writer.commit()` on clean EOF or `writer.abort()` on any read error, write error,
    /// or cancellation.
    pub fn pump<F>(
        &self,
        mut reader: Box<dyn Read + Send>,
        mut writer: Box<dyn StorageWriteStream>,
        cancel: &AtomicBool,
        on_progress: F,
    ) -> io::Result<u64>
    where
        F: Fn(u64) + Send + Sync,
    {
        if cancel.load(Ordering::Relaxed) {
            let _ = writer.abort();
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "transfer cancelled",
            ));
        }

        let slots = self.slot_count();
        let chunk_bytes = self.chunk_bytes;
        let (data_tx, data_rx) = mpsc::sync_channel::<io::Result<Vec<u8>>>(slots);
        let (free_tx, free_rx) = mpsc::sync_channel::<Vec<u8>>(slots + 2);

        // Pre-allocate bounded buffer pool so RAM stays strictly capped at `<= capacity_bytes`.
        for _ in 0..slots {
            let _ = free_tx.send(vec![0u8; chunk_bytes]);
        }

        let stop_flag = AtomicBool::new(false);
        let on_progress_ref = &on_progress;

        let result: io::Result<u64> = thread::scope(|scope| {
            let stop_ref = &stop_flag;
            let reader_free_tx = free_tx.clone();
            let reader_handle = scope.spawn(move || -> io::Result<()> {
                loop {
                    if cancel.load(Ordering::Relaxed) || stop_ref.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    let mut buf = match free_rx.recv_timeout(Duration::from_millis(50)) {
                        Ok(b) => b,
                        Err(RecvTimeoutError::Timeout) => continue,
                        Err(RecvTimeoutError::Disconnected) => return Ok(()),
                    };
                    if buf.len() != chunk_bytes {
                        buf.resize(chunk_bytes, 0);
                    }
                    match reader.read(&mut buf) {
                        Ok(0) => return Ok(()),
                        Ok(n) => {
                            buf.truncate(n);
                            if data_tx.send(Ok(buf)).is_err() {
                                return Ok(());
                            }
                        }
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                            let _ = reader_free_tx.send(buf);
                            continue;
                        }
                        Err(e) => {
                            let _ = data_tx.send(Err(e));
                            return Ok(());
                        }
                    }
                }
            });

            // Writer runs on the current scoped thread so `writer` is committed/aborted cleanly.
            let mut total_written = 0u64;
            let mut transfer_err: Option<io::Error> = None;

            loop {
                if cancel.load(Ordering::Relaxed) {
                    stop_flag.store(true, Ordering::Relaxed);
                    transfer_err = Some(io::Error::new(
                        io::ErrorKind::Interrupted,
                        "transfer cancelled",
                    ));
                    break;
                }
                match data_rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(Ok(mut chunk)) => {
                        let len = chunk.len() as u64;
                        if let Err(e) = writer.write_all(&chunk) {
                            stop_flag.store(true, Ordering::Relaxed);
                            transfer_err = Some(e);
                            break;
                        }
                        total_written = total_written.saturating_add(len);
                        on_progress_ref(len);
                        chunk.resize(chunk_bytes, 0);
                        let _ = free_tx.send(chunk);
                    }
                    Ok(Err(read_err)) => {
                        stop_flag.store(true, Ordering::Relaxed);
                        transfer_err = Some(read_err);
                        break;
                    }
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }

            // Drop receiver & recycler sender before joining so reader unblocks immediately.
            drop(data_rx);
            drop(free_tx);
            let _ = reader_handle.join();

            if let Some(err) = transfer_err {
                let _ = writer.abort();
                return Err(err);
            }
            if cancel.load(Ordering::Relaxed) {
                let _ = writer.abort();
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "transfer cancelled",
                ));
            }
            writer.commit()?;
            Ok(total_written)
        });

        result
    }
}

/// Summary statistics returned by [`CrossProtocolTransferEngine::execute_transfer`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TransferReport {
    pub files_transferred: usize,
    pub server_side_files: usize,
    pub streamed_files: usize,
    pub bytes_transferred: u64,
    pub originals_deleted: usize,
    pub originals_preserved: bool,
}

/// Orchestrates cross-protocol Copy, Streaming ZIP64 (zero local temp disk),
/// same-endpoint server-side fast paths, and verified Move across any pair of
/// [`QuasarStorageOpsBackend`] endpoints.
#[derive(Debug, Clone, Default)]
pub struct CrossProtocolTransferEngine {
    pipe: RingBufferPipe,
}

impl CrossProtocolTransferEngine {
    /// Creates an engine using the default 8 MiB ring-buffer pipe.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates an engine with a custom bounded [`RingBufferPipe`].
    #[must_use]
    pub fn with_pipe(pipe: RingBufferPipe) -> Self {
        Self { pipe }
    }

    /// Enqueues a cross-protocol backup/move task into Troy's [`TaskQueueManager`] with
    /// Streamer-Mode-aware source scoping and zero local temporary files.
    pub fn enqueue_backup_task(
        queue: &TaskQueueManager,
        source: Arc<QuasarStorageOpsBackend>,
        dest: Arc<QuasarStorageOpsBackend>,
        req: BackupRequest,
    ) -> u64 {
        let scope = Some(source.backend_label().to_string());
        queue.enqueue_backup_with_backends(req, scope, source, dest)
    }

    /// Executes a complete Copy, Streaming ZIP64, or Verified Move synchronously on the
    /// caller's worker thread.
    ///
    /// Guarantees:
    /// - Same-endpoint Copy/Move attempts native server-side transfer first (`0` relay bytes).
    /// - Cross-protocol Copy uses [`RingBufferPipe`] at constant 8–16 MiB RAM.
    /// - Cross-protocol ZIP uses [`StreamingZipWriter`] directly into `dest.create_write_stream`
    ///   with zero local temporary disk files.
    /// - Verified Move (`req.delete_originals_after == true`) deletes original sources ONLY
    ///   when every file succeeds, zero files are skipped, transfer is not cancelled, and every
    ///   destination target passes `dest.verify_target` (exists + exact byte size match).
    ///   Any error, cancel, or verification mismatch preserves source originals 100% untouched.
    pub fn execute_transfer<F>(
        &self,
        source: &Arc<QuasarStorageOpsBackend>,
        dest: &Arc<QuasarStorageOpsBackend>,
        req: &BackupRequest,
        cancel: &AtomicBool,
        on_progress: F,
    ) -> io::Result<TransferReport>
    where
        F: Fn(u64) + Send + Sync,
    {
        if req.sources.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "transfer request contains no source items",
            ));
        }
        let target_name = req.target_name.trim();
        if target_name.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "transfer target name cannot be empty",
            ));
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "transfer cancelled before start",
            ));
        }

        // Expand all top-level sources into concrete file entries.
        let mut entries: Vec<StorageWalkEntry> = Vec::new();
        for item in &req.sources {
            if cancel.load(Ordering::Relaxed) {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "transfer cancelled while walking sources",
                ));
            }
            let walked = source.walk_source(item)?;
            entries.extend(walked);
        }

        let file_entries: Vec<StorageWalkEntry> =
            entries.into_iter().filter(|e| !e.is_dir).collect();
        let same_endpoint = source.endpoint().same_endpoint(dest.endpoint());
        let dest_proto = dest.endpoint().protocol();
        let mut report = TransferReport {
            originals_preserved: true,
            ..TransferReport::default()
        };

        let mut moved_in_place = false;

        match req.mode {
            BackupMode::Copy => {
                let target_root =
                    join_protocol_path(dest_proto, &req.destination_dir, Path::new(target_name));
                dest.mkdir_all(&target_root)?;

                for entry in &file_entries {
                    if cancel.load(Ordering::Relaxed) {
                        return Err(io::Error::new(
                            io::ErrorKind::Interrupted,
                            "transfer cancelled",
                        ));
                    }
                    let dst_path = join_protocol_path(dest_proto, &target_root, &entry.relative_path);
                    if let Some(parent) = dst_path.parent() {
                        if !parent.as_os_str().is_empty() {
                            dest.mkdir_all(parent)?;
                        }
                    }

                    // Attempt native server-side fast path when source and destination share an endpoint.
                    let mut handled_server_side = false;
                    if same_endpoint {
                        let try_native_move =
                            req.delete_originals_after && file_entries.len() == 1;
                        match source.try_server_side_copy_or_move(
                            &entry.source_path,
                            &dst_path,
                            try_native_move,
                        )? {
                            ServerSideTransferOutcome::Completed => {
                                let ver = dest.verify_target(&dst_path, None)?;
                                if !ver.exists {
                                    return Err(io::Error::other(format!(
                                        "server-side target verification failed (missing): {}",
                                        dst_path.display()
                                    )));
                                }
                                if entry.size_bytes > 0 && ver.size_bytes != entry.size_bytes {
                                    return Err(io::Error::other(format!(
                                        "server-side target size mismatch for {}: expected {}, got {}",
                                        dst_path.display(),
                                        entry.size_bytes,
                                        ver.size_bytes
                                    )));
                                }
                                handled_server_side = true;
                                if try_native_move {
                                    moved_in_place = true;
                                }
                                report.server_side_files += 1;
                                report.files_transferred += 1;
                                report.bytes_transferred =
                                    report.bytes_transferred.saturating_add(ver.size_bytes);
                                on_progress(ver.size_bytes);
                            }
                            ServerSideTransferOutcome::Unsupported => {}
                        }
                    }

                    if !handled_server_side {
                        let reader = source.open_read(&entry.source_path)?;
                        let writer = dest.create_write_stream(&dst_path, Some(entry.size_bytes))?;
                        let written = self.pipe.pump(reader, writer, cancel, &on_progress)?;
                        let ver = dest.verify_target(&dst_path, Some(written))?;
                        if !ver.exists || ver.size_bytes != written {
                            return Err(io::Error::other(format!(
                                "destination verification failed for {}: exists={}, expected={} bytes, got={} bytes",
                                dst_path.display(),
                                ver.exists,
                                written,
                                ver.size_bytes
                            )));
                        }
                        report.streamed_files += 1;
                        report.files_transferred += 1;
                        report.bytes_transferred = report.bytes_transferred.saturating_add(written);
                    }
                }
            }
            BackupMode::Zip(level) => {
                let archive_name = if target_name.to_ascii_lowercase().ends_with(".zip") {
                    target_name.to_string()
                } else {
                    format!("{target_name}.zip")
                };
                let zip_path =
                    join_protocol_path(dest_proto, &req.destination_dir, Path::new(&archive_name));
                if let Some(parent) = zip_path.parent() {
                    if !parent.as_os_str().is_empty() {
                        dest.mkdir_all(parent)?;
                    }
                }

                let raw_stream = dest.create_write_stream(&zip_path, None)?;
                let counter = Arc::new(AtomicU64::new(0));
                let counting_stream = CountingStorageWriteStream {
                    inner: raw_stream,
                    bytes_written: Arc::clone(&counter),
                };
                let mut zip = StreamingZipWriter::new(counting_stream);

                for entry in &file_entries {
                    if cancel.load(Ordering::Relaxed) {
                        let _ = zip.into_inner().abort();
                        return Err(io::Error::new(
                            io::ErrorKind::Interrupted,
                            "ZIP transfer cancelled",
                        ));
                    }
                    let mut reader = match source.open_read(&entry.source_path) {
                        Ok(r) => r,
                        Err(err) => {
                            let _ = zip.into_inner().abort();
                            return Err(err);
                        }
                    };
                    let archive_entry_path = entry
                        .relative_path
                        .to_string_lossy()
                        .replace('\\', "/");
                    let write_res = zip.write_stream(
                        &archive_entry_path,
                        &mut reader,
                        level,
                        |chunk_bytes| {
                            if cancel.load(Ordering::Relaxed) {
                                return Err(io::Error::new(
                                    io::ErrorKind::Interrupted,
                                    "ZIP transfer cancelled",
                                ));
                            }
                            on_progress(chunk_bytes);
                            Ok(())
                        },
                    );
                    if let Err(err) = write_res {
                        let _ = zip.into_inner().abort();
                        return Err(err);
                    }
                    report.streamed_files += 1;
                    report.files_transferred += 1;
                }

                if cancel.load(Ordering::Relaxed) {
                    let _ = zip.into_inner().abort();
                    return Err(io::Error::new(
                        io::ErrorKind::Interrupted,
                        "ZIP transfer cancelled before finish",
                    ));
                }

                let finished_stream = zip.finish()?;
                let total_zip_bytes = counter.load(Ordering::Relaxed);
                finished_stream.commit()?;

                let ver = dest.verify_target(&zip_path, Some(total_zip_bytes))?;
                if !ver.exists || ver.size_bytes != total_zip_bytes {
                    return Err(io::Error::other(format!(
                        "ZIP archive verification failed for {}: exists={}, expected={} bytes, got={} bytes",
                        zip_path.display(),
                        ver.exists,
                        total_zip_bytes,
                        ver.size_bytes
                    )));
                }
                report.bytes_transferred = total_zip_bytes;
            }
        }

        // Verified Move deletion step: runs ONLY when every target succeeded & verified cleanly.
        if req.delete_originals_after {
            if moved_in_place {
                report.originals_deleted = req.sources.len();
                report.originals_preserved = false;
            } else {
                if cancel.load(Ordering::Relaxed) {
                    return Err(io::Error::new(
                        io::ErrorKind::Interrupted,
                        "transfer cancelled before deleting originals",
                    ));
                }
                let delete_items: Vec<(PathBuf, u64)> = req
                    .sources
                    .iter()
                    .map(|s| (s.path.clone(), s.allocated_bytes))
                    .collect();
                for (path, _) in &delete_items {
                    if let Err(reason) = source.is_protected_path(path) {
                        return Err(io::Error::new(io::ErrorKind::PermissionDenied, reason));
                    }
                }
                let del_report = source.delete_batch(&delete_items, DeleteMode::Permanent);
                if !del_report.failed.is_empty() {
                    let details = del_report
                        .failed
                        .iter()
                        .map(|(p, e)| format!("{}: {e}", p.display()))
                        .collect::<Vec<_>>()
                        .join("; ");
                    return Err(io::Error::other(format!(
                        "destination verified, but failed to delete original source(s): {details}"
                    )));
                }
                report.originals_deleted = del_report.succeeded.len();
                report.originals_preserved = false;
            }
        }

        Ok(report)
    }
}

struct CountingStorageWriteStream {
    inner: Box<dyn StorageWriteStream>,
    bytes_written: Arc<AtomicU64>,
}

impl CountingStorageWriteStream {
    fn commit(self) -> io::Result<()> {
        self.inner.commit()
    }

    fn abort(self) -> io::Result<()> {
        self.inner.abort()
    }
}

impl Write for CountingStorageWriteStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.bytes_written.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn normalize_posix_path(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let mut parts = Vec::new();
    for seg in trimmed.split('/') {
        if !seg.is_empty() && seg != "." {
            parts.push(seg);
        }
    }
    if parts.is_empty() {
        "/".to_string()
    } else if trimmed.starts_with('/') {
        format!("/{}", parts.join("/"))
    } else {
        parts.join("/")
    }
}

fn is_unc_server_only(raw: &str) -> bool {
    let norm = raw.trim().replace('/', "\\");
    if let Some(rest) = norm.strip_prefix("\\\\") {
        let parts: Vec<&str> = rest.split('\\').filter(|s| !s.is_empty()).collect();
        return parts.len() <= 1;
    }
    false
}

fn format_remote_path_for_protocol(protocol: AuditProtocol, path: &Path) -> String {
    match protocol {
        AuditProtocol::Local | AuditProtocol::Smb => path.to_string_lossy().into_owned(),
        AuditProtocol::Ssh | AuditProtocol::Sftp | AuditProtocol::Ftp => normalize_posix_path(path),
        AuditProtocol::S3 => path
            .to_string_lossy()
            .replace('\\', "/")
            .trim_start_matches('/')
            .to_string(),
    }
}

fn join_protocol_path(protocol: AuditProtocol, base: &Path, rel: &Path) -> PathBuf {
    match protocol {
        AuditProtocol::Local | AuditProtocol::Smb => base.join(rel),
        AuditProtocol::Ssh | AuditProtocol::Sftp | AuditProtocol::Ftp | AuditProtocol::S3 => {
            let b = base.to_string_lossy().replace('\\', "/");
            let r = rel.to_string_lossy().replace('\\', "/");
            let b_trim = b.trim_end_matches('/');
            let r_trim = r.trim_start_matches('/');
            if b_trim.is_empty() {
                if b.starts_with('/') {
                    PathBuf::from(format!("/{r_trim}"))
                } else {
                    PathBuf::from(r_trim)
                }
            } else if r_trim.is_empty() {
                PathBuf::from(b_trim)
            } else {
                PathBuf::from(format!("{b_trim}/{r_trim}"))
            }
        }
    }
}


