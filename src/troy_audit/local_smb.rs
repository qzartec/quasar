//! Local and SMB/UNC Troy Disk Auditor scan driver and storage operations backend.
//!
//! - Uses `troy_scanner`'s native engine with `DriveMediaType::Network` profile for SMB/UNC
//!   (bounded 4–6 workers auto-throttling down to 2, 256 KiB Win32 `NtQueryDirectoryFile` buffer,
//!   `FileId == 0` hard-link deduplication guard, and deferred/opt-in Owner indexing).
//! - Reuses authorized QUASAR `WNet` (Windows) / `gio` CIFS (Linux) leases when active.
//! - Uses OS native fast paths inside a single share/volume (`CopyFileExW` → SMB3
//!   `FSCTL_SRV_COPYCHUNK` on Windows, `copy_file_range` on Linux, O(1) `rename` for moves).
//! - Enforces OS system-path and SMB share-root deletion protection, 16 KiB Quick Preview,
//!   and QUASAR host Reveal routing.

#![allow(dead_code)]

use std::collections::HashMap;
use std::fs;
use std::io::{self, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use troy_model::{DriveMediaType, ScanStreamEvent, SourceKind};
use troy_platform::{
    connect_network_folder, extract_unc_share_root, query_available_space,
    should_auto_index_owners, BackupSourceItem, DeleteBatchReport, DeleteMode, DeletionService,
    FileManagerBridge, FileWriteStream, NetworkConnectResult, OsFileManagerBridge,
    OsSystemPathsPolicy, OsTrashProvider, ServerSideTransferOutcome, StorageOpsBackend,
    StorageWalkEntry, StorageWriteStream, SystemPathsPolicy, TargetVerification,
    PREVIEW_HEAD_BYTES,
};
use troy_scanner::{
    scan, CancellationToken, DeviceProbe, FsBackend, OsDeviceProbe, OsFsBackend, ScanDriver,
    ScanError, ScanOptions, ScanResult, ScanSink, StreamScanEntry, StreamScanMetadata,
};

use crate::troy_audit::types::{
    paths_eq_case_aware, AuditAuthInput, AuditProtocol, QuasarEndpoint, RevealRequest,
};

/// Sequential I/O read-ahead buffer size (1 MiB) for SMB / network file streams.
pub const SMB_SEQUENTIAL_BUFFER_BYTES: usize = 1024 * 1024;

/// Returns `true` when `path` is a Windows UNC share, a Linux GVFS SMB mount, or
/// resides on [`DriveMediaType::Network`].
#[must_use]
pub fn is_smb_or_network_path(path: &Path) -> bool {
    if extract_smb_share_root(path).is_some() {
        return true;
    }
    OsDeviceProbe.probe_media_type(path) == DriveMediaType::Network
}

/// Extracts the canonical SMB share root for protection & same-share fast-path checks:
/// - Windows UNC: `\\server\share\sub\file` → `Some("\\server\share")`
/// - Linux GVFS SMB: `/run/user/1000/gvfs/smb-share:server=nas,share=data/sub`
///   → `Some("/run/user/1000/gvfs/smb-share:server=nas,share=data")`
#[must_use]
pub fn extract_smb_share_root(path: &Path) -> Option<PathBuf> {
    if let Some(unc) = extract_unc_share_root(path) {
        return Some(PathBuf::from(unc));
    }
    let raw = path.to_string_lossy();
    let norm = raw.replace('\\', "/");
    if let Some(idx) = norm.find("/gvfs/smb-share:") {
        let after_gvfs = &norm[idx + "/gvfs/".len()..];
        let mount_name = after_gvfs.split('/').next().unwrap_or("");
        if !mount_name.is_empty() {
            let root = format!("{}/gvfs/{mount_name}", &norm[..idx]);
            return Some(PathBuf::from(root));
        }
    }
    None
}

/// Returns `true` when `a` and `b` reside on the exact same SMB share (or same local drive letter
/// on Windows), making server-side copy (`CopyFileExW` / `FSCTL_SRV_COPYCHUNK`) or O(1) `rename`
/// valid without cross-share traffic.
#[must_use]
pub fn is_same_share_or_volume(a: &Path, b: &Path) -> bool {
    match (extract_smb_share_root(a), extract_smb_share_root(b)) {
        (Some(ra), Some(rb)) => paths_eq_case_aware(&ra, &rb),
        (Some(_), None) | (None, Some(_)) => false,
        (None, None) => {
            #[cfg(windows)]
            {
                let pa = a.to_string_lossy().replace('/', "\\");
                let pb = b.to_string_lossy().replace('/', "\\");
                let ba = pa.as_bytes();
                let bb = pb.as_bytes();
                if ba.len() >= 2 && ba[1] == b':' && bb.len() >= 2 && bb[1] == b':' {
                    ba[0].eq_ignore_ascii_case(&bb[0])
                } else {
                    false
                }
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                fn nearest_existing_dev(p: &Path) -> Option<u64> {
                    let mut cur = p;
                    loop {
                        if let Ok(meta) = fs::metadata(cur) {
                            return Some(meta.dev());
                        }
                        cur = cur.parent()?;
                    }
                }
                match (nearest_existing_dev(a), nearest_existing_dev(b)) {
                    (Some(da), Some(db)) => da == db,
                    _ => false,
                }
            }
            #[cfg(all(not(windows), not(unix)))]
            {
                let _ = (a, b);
                false
            }
        }
    }
}

/// Validates that `path` is not a protected OS system path OR an SMB share/mount root.
pub fn is_protected_local_or_smb_path(
    path: &Path,
    configured_share_root: Option<&Path>,
    policy: &dyn SystemPathsPolicy,
) -> Result<(), String> {
    policy
        .check(path)
        .map_err(|reason| reason.description().to_string())?;

    if let Some(root) = configured_share_root {
        if paths_eq_case_aware(path, root) {
            return Err(format!(
                "Cannot delete SMB share root: {}",
                root.display()
            ));
        }
    }
    if let Some(detected_root) = extract_smb_share_root(path) {
        if paths_eq_case_aware(path, &detected_root) {
            return Err(format!(
                "Cannot delete SMB share root: {}",
                detected_root.display()
            ));
        }
    }
    Ok(())
}

/// How long a verified SMB share lease stays warm before re-running `connect_network_folder`.
const SMB_LEASE_CACHE_TTL: Duration = Duration::from_secs(60);

/// Process-wide cache of verified SMB share roots so repeat scans and Backup folder browses
/// avoid re-invoking slow OS `WNetAddConnection2W` / GVFS mount probes on every click.
static SMB_LEASE_CACHE: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();

fn canonical_smb_lease_key(share_root: &Path, path: &Path) -> String {
    let base = if !share_root.as_os_str().is_empty() {
        share_root
    } else {
        path
    };
    extract_smb_share_root(base)
        .unwrap_or_else(|| base.to_path_buf())
        .to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

fn is_smb_lease_cached_fresh(key: &str) -> bool {
    if key.is_empty() {
        return false;
    }
    let cache = SMB_LEASE_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    cache
        .lock()
        .ok()
        .and_then(|g| g.get(key).copied())
        .is_some_and(|verified_at| verified_at.elapsed() <= SMB_LEASE_CACHE_TTL)
}

fn record_smb_lease_verified(key: &str) {
    if key.is_empty() {
        return;
    }
    let cache = SMB_LEASE_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(mut g) = cache.lock() {
        if g.len() >= 128 && !g.contains_key(key) {
            g.retain(|_, ts| ts.elapsed() <= SMB_LEASE_CACHE_TTL);
            if g.len() >= 128 {
                g.clear();
            }
        }
        g.insert(key.to_owned(), Instant::now());
    }
}

fn evict_smb_lease_cache(key: &str) {
    if key.is_empty() {
        return;
    }
    if let Some(cache) = SMB_LEASE_CACHE.get() {
        if let Ok(mut g) = cache.lock() {
            g.remove(key);
        }
    }
}

/// Verifies/reuses a QUASAR SMB lease (`WNet` on Windows, `gio`/CIFS mount on Linux) before scanning.
pub struct SmbLeaseContext {
    pub is_active_lease: bool,
    pub share_root: PathBuf,
}

impl SmbLeaseContext {
    /// Ensures `path` is reachable, reusing an active QUASAR `WNet`/`gio` lease or a recently
    /// verified share lease without re-auth whenever already mounted, and falling back to
    /// ephemeral credentials if needed.
    pub fn ensure_accessible(&self, path: &Path, auth: &AuditAuthInput) -> Result<(), String> {
        let lease_key = canonical_smb_lease_key(&self.share_root, path);
        if self.is_active_lease && path.is_dir() {
            record_smb_lease_verified(&lease_key);
            return Ok(());
        }
        if is_smb_lease_cached_fresh(&lease_key) {
            if path.is_dir() {
                return Ok(());
            }
            evict_smb_lease_cache(&lease_key);
        }
        let (user, pass) = match auth {
            AuditAuthInput::Credentials {
                username,
                password,
                domain,
            } => {
                let full_user = match domain.as_deref().filter(|d| !d.trim().is_empty()) {
                    Some(dom) => format!("{dom}\\{username}"),
                    None => username.clone(),
                };
                (Some(full_user), Some(password.as_str()))
            }
            AuditAuthInput::Password(pw) => (None, Some(pw.as_str())),
            _ => (None, None),
        };
        match connect_network_folder(path, user.as_deref(), pass) {
            NetworkConnectResult::Ready => {
                record_smb_lease_verified(&lease_key);
                Ok(())
            }
            NetworkConnectResult::AuthRequired(msg) | NetworkConnectResult::Failed(msg) => {
                evict_smb_lease_cache(&lease_key);
                Err(msg)
            }
        }
    }
}

/// Device probe wrapper that forces [`DriveMediaType::Network`] when auditing an SMB endpoint
/// so `troy_scanner` always selects the bounded 4–6 thread auto-throttling network profile,
/// 256 KiB Win32 `NtQueryDirectoryFile` buffers, and `FileId == 0` guard.
struct NetworkOverrideDeviceProbe<'a> {
    inner: &'a dyn DeviceProbe,
    force_network: bool,
}

impl DeviceProbe for NetworkOverrideDeviceProbe<'_> {
    fn probe_media_type(&self, path: &Path) -> DriveMediaType {
        if self.force_network || extract_smb_share_root(path).is_some() {
            DriveMediaType::Network
        } else {
            self.inner.probe_media_type(path)
        }
    }

    fn physical_disk_id(&self, path: &Path) -> String {
        if let Some(root) = extract_smb_share_root(path) {
            return root.to_string_lossy().into_owned();
        }
        self.inner.physical_disk_id(path)
    }
}

/// Local + SMB/UNC scan driver bridging QUASAR endpoints to `troy_scanner`.
#[derive(Debug, Clone)]
pub struct LocalSmbScanDriver {
    pub endpoint: QuasarEndpoint,
    pub force_network_profile: bool,
    pub is_admin: bool,
    pub stay_on_one_fs: bool,
    pub include_hidden_space: bool,
    pub opt_in_network_owners: bool,
    pub request_id: u64,
}

impl LocalSmbScanDriver {
    /// Creates a scan driver targeting a local disk or folder.
    #[must_use]
    pub fn new_local(root_path: PathBuf, is_admin: bool, include_hidden_space: bool) -> Self {
        let is_net = extract_smb_share_root(&root_path).is_some();
        Self {
            endpoint: QuasarEndpoint::Local { root_path },
            force_network_profile: is_net,
            is_admin,
            stay_on_one_fs: true,
            include_hidden_space: include_hidden_space && !is_net,
            opt_in_network_owners: false,
            request_id: 1,
        }
    }

    /// Creates a scan driver targeting an SMB / UNC share with the `DriveMediaType::Network` profile
    /// and deferred/opt-in owner indexing.
    #[must_use]
    pub fn new_smb(endpoint: QuasarEndpoint) -> Self {
        Self {
            endpoint,
            force_network_profile: true,
            is_admin: false,
            stay_on_one_fs: true,
            include_hidden_space: false,
            opt_in_network_owners: false,
            request_id: 1,
        }
    }

    /// Binds the scan driver's emitted stream events to the host's active `session_id`.
    #[must_use]
    pub const fn with_request_id(mut self, request_id: u64) -> Self {
        self.request_id = request_id;
        self
    }

    /// Returns `true` when post-scan owner indexing should run automatically for `root`.
    ///
    /// Always `false` for SMB / [`DriveMediaType::Network`] unless explicitly opted in.
    #[must_use]
    pub fn should_auto_index_owners_with_probe(&self, root: &Path, probe: &dyn DeviceProbe) -> bool {
        let media = if self.force_network_profile || extract_smb_share_root(root).is_some() {
            DriveMediaType::Network
        } else {
            probe.probe_media_type(root)
        };
        self.opt_in_network_owners || should_auto_index_owners(media)
    }

    /// Runs the native `troy_scanner` engine using injected `backend` and `probe` (ideal for tests),
    /// enforcing `DriveMediaType::Network` scheduling & `FileId == 0` safety for SMB shares.
    pub fn scan_with_backend(
        &self,
        root: &Path,
        backend: &dyn FsBackend,
        probe: &dyn DeviceProbe,
        cancel: &CancellationToken,
        events: Option<&Sender<ScanStreamEvent>>,
    ) -> Result<ScanResult, ScanError> {
        let wrapped_probe = NetworkOverrideDeviceProbe {
            inner: probe,
            force_network: self.force_network_profile,
        };
        let is_net = wrapped_probe.probe_media_type(root) == DriveMediaType::Network;
        let opts = ScanOptions {
            request_id: self.request_id,
            source_kind: if is_net {
                SourceKind::Folder
            } else if self.include_hidden_space {
                SourceKind::LocalVolume
            } else {
                SourceKind::Folder
            },
            is_admin: self.is_admin,
            stay_on_one_fs: self.stay_on_one_fs,
            skip_virtual_fs: true,
            include_hidden_space: self.include_hidden_space && !is_net,
            ..ScanOptions::default()
        };
        let mut res = scan(root, backend, &wrapped_probe, &opts, cancel, events)?;
        res.tree.protocol_badge = Some(if is_net {
            "SMB".to_string()
        } else {
            "Local".to_string()
        });
        Ok(res)
    }

    /// Runs a real OS scan against `root` using [`OsFsBackend`] and [`OsDeviceProbe`].
    pub fn scan_os(
        &self,
        root: &Path,
        cancel: &CancellationToken,
        events: Option<&Sender<ScanStreamEvent>>,
    ) -> Result<ScanResult, ScanError> {
        let backend = OsFsBackend::new();
        let probe = OsDeviceProbe;
        self.scan_with_backend(root, &backend, &probe, cancel, events)
    }
}

impl ScanDriver for LocalSmbScanDriver {
    fn driver_name(&self) -> &str {
        if self.force_network_profile {
            "SMB"
        } else {
            "Local"
        }
    }

    fn scan_stream(
        &self,
        root: &Path,
        cancel: &CancellationToken,
        sink: &mut dyn ScanSink,
    ) -> Result<(), ScanError> {
        let backend = OsFsBackend::new();
        let probe = OsDeviceProbe;
        let is_net =
            self.force_network_profile || probe.probe_media_type(root) == DriveMediaType::Network;
        let vol_stats = backend.volume_stats(root).ok();
        sink.set_metadata(StreamScanMetadata {
            protocol_mode: if is_net { "SMB" } else { "Local" }.to_string(),
            volume_stats: vol_stats,
            is_admin: self.is_admin,
            logical_size_only: false,
        });

        let root_meta = backend.stat_root(root)?;
        if !root_meta.is_dir {
            return Err(ScanError::InvalidPath {
                path: root.to_path_buf(),
            });
        }
        let read_opts = backend.read_options(
            &root_meta,
            if is_net {
                DriveMediaType::Network
            } else {
                probe.probe_media_type(root)
            },
        );
        let same_fs_matcher = if self.stay_on_one_fs {
            backend.same_fs_matcher(root, root_meta.dev_id)
        } else {
            None
        };
        let mut stack: Vec<(PathBuf, String)> = vec![(root.to_path_buf(), String::new())];
        while let Some((dir_path, rel_prefix)) = stack.pop() {
            if sink.is_stopping() || cancel.is_stopping() {
                return Err(ScanError::Cancelled);
            }
            sink.report_current_path(&dir_path.to_string_lossy());
            let mut process_batch = |batch: troy_scanner::DirListingBatch| -> Result<(), ScanError> {
                for entry in &batch.entries {
                    if sink.is_stopping() || cancel.is_stopping() {
                        return Err(ScanError::Cancelled);
                    }
                    let name = batch.name(entry);
                    let child_rel = if rel_prefix.is_empty() {
                        name.to_string()
                    } else {
                        format!("{rel_prefix}/{name}")
                    };
                    if entry.is_dir {
                        sink.push_entry(StreamScanEntry {
                            relative_path: child_rel.clone(),
                            is_dir: true,
                            is_symlink: entry.is_symlink,
                            is_cloud_only: entry.is_cloud_only,
                            is_restricted: entry.access_denied,
                            allocated_bytes: 0,
                            logical_bytes: 0,
                            file_id: entry.file_id.filter(|f| f.is_valid_for_hardlink_dedup()),
                            nlink: entry.nlink,
                            owner: None,
                        })?;
                        if !entry.is_symlink
                            && !entry.is_reparse_point
                            && !entry.access_denied
                        {
                            let child_path = dir_path.join(name);
                            let same_fs = !self.stay_on_one_fs
                                || match (root_meta.dev_id, entry.dev_id) {
                                    (Some(rdev), Some(edev)) if rdev != edev => same_fs_matcher
                                        .as_deref()
                                        .is_some_and(|m| m.is_same_fs_dir(&child_path, edev)),
                                    _ => true,
                                };
                            if same_fs && !backend.is_virtual_fs_path(&child_path) {
                                stack.push((child_path, child_rel));
                            }
                        }
                    } else {
                        sink.push_entry(StreamScanEntry {
                            relative_path: child_rel,
                            is_dir: false,
                            is_symlink: entry.is_symlink,
                            is_cloud_only: entry.is_cloud_only,
                            is_restricted: entry.access_denied,
                            allocated_bytes: entry.allocated_bytes,
                            logical_bytes: entry.logical_bytes,
                            file_id: entry.file_id.filter(|f| f.is_valid_for_hardlink_dedup()),
                            nlink: entry.nlink,
                            owner: None,
                        })?;
                    }
                }
                Ok(())
            };

            match backend.read_dir_chunked(&dir_path, read_opts, &mut process_batch) {
                Ok(last_batch) => process_batch(last_batch)?,
                Err(ScanError::AccessDenied { path }) => sink.report_access_denied(path),
                Err(ScanError::Cancelled) => return Err(ScanError::Cancelled),
                Err(err) => {
                    if dir_path == root {
                        return Err(err);
                    }
                    if is_net {
                        match backend.read_dir_chunked(&dir_path, read_opts, &mut process_batch) {
                            Ok(last_batch) => {
                                process_batch(last_batch)?;
                                continue;
                            }
                            Err(ScanError::Cancelled) => return Err(ScanError::Cancelled),
                            Err(ScanError::AccessDenied { path }) => {
                                sink.report_access_denied(path);
                                continue;
                            }
                            Err(_) => {}
                        }
                    }
                    sink.report_access_denied(dir_path);
                }
            }
        }
        Ok(())
    }
}

#[cfg(windows)]
struct CopyProgressCtx {
    cancel: Option<*const AtomicBool>,
    bytes_transferred: u64,
}

#[cfg(windows)]
unsafe extern "system" fn copy_file_progress_cb(
    _total_file_size: i64,
    total_bytes_transferred: i64,
    _stream_size: i64,
    _stream_bytes_transferred: i64,
    _stream_number: u32,
    _callback_reason: u32,
    _source_file: windows_sys::Win32::Foundation::HANDLE,
    _destination_file: windows_sys::Win32::Foundation::HANDLE,
    lp_data: *const std::ffi::c_void,
) -> u32 {
    const PROGRESS_CONTINUE: u32 = 0;
    const PROGRESS_CANCEL: u32 = 1;
    if !lp_data.is_null() {
        // SAFETY: `lp_data` points to the stack-pinned `CopyProgressCtx` alive for the entire
        // synchronous `CopyFileExW` call on this thread; `CopyFileExW` invokes the callback
        // serially on the calling thread.
        let ctx = unsafe { &mut *(lp_data as *mut CopyProgressCtx) };
        if total_bytes_transferred > 0 {
            ctx.bytes_transferred = total_bytes_transferred as u64;
        }
        if let Some(flag_ptr) = ctx.cancel {
            // SAFETY: `flag_ptr` points to a valid `AtomicBool` borrowed for the duration of
            // `native_server_side_file_copy_with_cancel`.
            let cancelled = unsafe { (*flag_ptr).load(Ordering::Acquire) };
            if cancelled {
                return PROGRESS_CANCEL;
            }
        }
    }
    PROGRESS_CONTINUE
}

fn native_server_side_file_copy_with_cancel(
    src: &Path,
    dst: &Path,
    cancel: Option<&AtomicBool>,
) -> io::Result<()> {
    if let Some(parent) = dst.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
    }
    #[cfg(windows)]
    {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::CopyFileExW;

        let src_w: Vec<u16> = OsStr::new(src).encode_wide().chain(Some(0)).collect();
        let dst_w: Vec<u16> = OsStr::new(dst).encode_wide().chain(Some(0)).collect();
        let mut cancel_flag: i32 = 0;
        let mut progress_ctx = CopyProgressCtx {
            cancel: cancel.map(|c| c as *const AtomicBool),
            bytes_transferred: 0,
        };
        // SAFETY: `src_w` and `dst_w` are NUL-terminated UTF-16 buffers, `progress_ctx` and
        // `cancel_flag` remain pinned on the stack for the entire synchronous `CopyFileExW` call.
        let ok = unsafe {
            CopyFileExW(
                src_w.as_ptr(),
                dst_w.as_ptr(),
                Some(copy_file_progress_cb),
                (&mut progress_ctx as *mut CopyProgressCtx).cast(),
                &mut cancel_flag,
                0,
            )
        };
        if ok == 0 {
            let err = io::Error::last_os_error();
            if cancel.is_some_and(|c| c.load(Ordering::Acquire))
                || err.raw_os_error() == Some(1235)
            {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
            }
            return Err(err);
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        fs::copy(src, dst)?;
        Ok(())
    }
}

fn native_server_side_file_copy(src: &Path, dst: &Path) -> io::Result<()> {
    native_server_side_file_copy_with_cancel(src, dst, None)
}

fn is_smb_disconnect_io_error(err: &io::Error) -> bool {
    if troy_platform::backup::is_transient_network_io_error(err) {
        return true;
    }
    matches!(
        err.raw_os_error(),
        Some(53 | 54 | 56 | 59 | 64 | 67 | 71 | 121 | 1231 | 1311 | 2250)
    )
}

/// Pluggable [`StorageOpsBackend`] for QUASAR Local and SMB/UNC endpoints.
pub struct LocalSmbStorageBackend {
    label: String,
    endpoint: QuasarEndpoint,
    share_root: Option<PathBuf>,
    policy: Arc<dyn SystemPathsPolicy>,
    reveal_tx: Option<mpsc::Sender<RevealRequest>>,
    auth: AuditAuthInput,
    lease_ensured: AtomicBool,
}

impl LocalSmbStorageBackend {
    /// Creates a Local or SMB storage backend using QUASAR's system path protection policy.
    #[must_use]
    pub fn new(
        endpoint: QuasarEndpoint,
        reveal_tx: Option<mpsc::Sender<RevealRequest>>,
    ) -> Self {
        Self::with_policy_and_auth(
            endpoint,
            Arc::new(OsSystemPathsPolicy::current()),
            AuditAuthInput::None,
            reveal_tx,
        )
    }

    /// Creates a Local or SMB storage backend with ephemeral/Vault SMB credentials so unmounted
    /// shares are authenticated via [`SmbLeaseContext::ensure_accessible`] before I/O.
    #[must_use]
    pub fn with_auth(
        endpoint: QuasarEndpoint,
        auth: AuditAuthInput,
        reveal_tx: Option<mpsc::Sender<RevealRequest>>,
    ) -> Self {
        Self::with_policy_and_auth(
            endpoint,
            Arc::new(OsSystemPathsPolicy::current()),
            auth,
            reveal_tx,
        )
    }

    /// Creates a Local or SMB storage backend with an injected [`SystemPathsPolicy`] (for tests).
    #[must_use]
    pub fn with_policy(
        endpoint: QuasarEndpoint,
        policy: Arc<dyn SystemPathsPolicy>,
        reveal_tx: Option<mpsc::Sender<RevealRequest>>,
    ) -> Self {
        Self::with_policy_and_auth(endpoint, policy, AuditAuthInput::None, reveal_tx)
    }

    /// Creates a Local or SMB storage backend with an injected policy and SMB auth credentials.
    #[must_use]
    pub fn with_policy_and_auth(
        endpoint: QuasarEndpoint,
        policy: Arc<dyn SystemPathsPolicy>,
        auth: AuditAuthInput,
        reveal_tx: Option<mpsc::Sender<RevealRequest>>,
    ) -> Self {
        let share_root = match &endpoint {
            QuasarEndpoint::Smb { share_root, .. } => Some(share_root.clone()),
            QuasarEndpoint::Local { root_path } => extract_smb_share_root(root_path),
            _ => None,
        };
        let label = format!("{} {}", endpoint.protocol().badge(), endpoint.display_label());
        Self {
            label,
            endpoint,
            share_root,
            policy,
            reveal_tx,
            auth,
            lease_ensured: AtomicBool::new(false),
        }
    }

    #[must_use]
    pub fn is_smb(&self) -> bool {
        self.endpoint.protocol() == AuditProtocol::Smb || self.share_root.is_some()
    }

    pub fn reset_smb_lease(&self) {
        self.lease_ensured.store(false, Ordering::Release);
    }

    #[must_use]
    pub fn is_lease_ensured(&self) -> bool {
        self.lease_ensured.load(Ordering::Acquire)
    }

    fn handle_smb_io_result<T>(&self, res: io::Result<T>) -> io::Result<T> {
        if let Err(ref err) = res {
            if self.is_smb() && is_smb_disconnect_io_error(err) {
                self.lease_ensured.store(false, Ordering::Release);
            }
        }
        res
    }

    fn ensure_smb_accessible(&self, path: &Path) -> io::Result<()> {
        if !self.is_smb() || self.lease_ensured.load(Ordering::Acquire) {
            return Ok(());
        }
        let (share_root, is_active_lease) = match &self.endpoint {
            QuasarEndpoint::Smb {
                share_root,
                is_active_lease,
                ..
            } => (share_root.clone(), *is_active_lease),
            _ => (
                self.share_root
                    .clone()
                    .or_else(|| extract_smb_share_root(path))
                    .unwrap_or_else(|| path.to_path_buf()),
                false,
            ),
        };
        let lease = SmbLeaseContext {
            is_active_lease,
            share_root: share_root.clone(),
        };
        let target = if share_root.as_os_str().is_empty() {
            path
        } else {
            share_root.as_path()
        };
        lease
            .ensure_accessible(target, &self.auth)
            .map_err(|msg| io::Error::new(io::ErrorKind::PermissionDenied, msg))?;
        self.lease_ensured.store(true, Ordering::Release);
        Ok(())
    }
}

impl StorageOpsBackend for LocalSmbStorageBackend {
    fn backend_label(&self) -> &str {
        &self.label
    }

    fn probe_free_space(&self, path: &Path) -> io::Result<Option<u64>> {
        self.ensure_smb_accessible(path)?;
        match query_available_space(path) {
            Ok(avail) => Ok(Some(avail)),
            Err(_) if self.is_smb() || extract_smb_share_root(path).is_some() => Ok(None),
            Err(msg) => Err(io::Error::other(msg)),
        }
    }

    fn open_read(&self, path: &Path) -> io::Result<Box<dyn Read + Send>> {
        self.ensure_smb_accessible(path)?;
        #[cfg(windows)]
        let file = {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_FLAG_SEQUENTIAL_SCAN: u32 = 0x0800_0000;
            self.handle_smb_io_result(
                fs::OpenOptions::new()
                    .read(true)
                    .custom_flags(FILE_FLAG_SEQUENTIAL_SCAN)
                    .open(path),
            )?
        };
        #[cfg(not(windows))]
        let file = self.handle_smb_io_result(fs::File::open(path))?;

        if self.is_smb() || extract_smb_share_root(path).is_some() {
            Ok(Box::new(BufReader::with_capacity(
                SMB_SEQUENTIAL_BUFFER_BYTES,
                file,
            )))
        } else {
            Ok(Box::new(file))
        }
    }

    fn create_write_stream(
        &self,
        path: &Path,
        _expected_size: Option<u64>,
    ) -> io::Result<Box<dyn StorageWriteStream>> {
        self.ensure_smb_accessible(path)?;
        let ws = self.handle_smb_io_result(FileWriteStream::create(path.to_path_buf()))?;
        Ok(Box::new(ws))
    }

    fn mkdir_all(&self, path: &Path) -> io::Result<()> {
        self.ensure_smb_accessible(path)?;
        self.handle_smb_io_result(fs::create_dir_all(path))
    }

    fn verify_target(
        &self,
        path: &Path,
        _expected_size: Option<u64>,
    ) -> io::Result<TargetVerification> {
        self.ensure_smb_accessible(path)?;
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
            Err(e) => self.handle_smb_io_result(Err(e)),
        }
    }

    fn try_server_side_copy_or_move(
        &self,
        src: &Path,
        dst: &Path,
        is_move: bool,
    ) -> io::Result<ServerSideTransferOutcome> {
        self.ensure_smb_accessible(src)?;
        self.ensure_smb_accessible(dst)?;
        if !is_same_share_or_volume(src, dst) {
            return Ok(ServerSideTransferOutcome::Unsupported);
        }
        if is_move {
            if let Some(parent) = dst.parent() {
                if !parent.as_os_str().is_empty() {
                    self.handle_smb_io_result(fs::create_dir_all(parent))?;
                }
            }
            match fs::rename(src, dst) {
                Ok(()) => return Ok(ServerSideTransferOutcome::Completed),
                Err(e) => {
                    let _ = self.handle_smb_io_result::<()>(Err(e));
                    return Ok(ServerSideTransferOutcome::Unsupported);
                }
            }
        }

        if src.is_file() {
            match native_server_side_file_copy(src, dst) {
                Ok(()) => return Ok(ServerSideTransferOutcome::Completed),
                Err(e) => {
                    let _ = self.handle_smb_io_result::<()>(Err(e));
                }
            }
        }
        Ok(ServerSideTransferOutcome::Unsupported)
    }

    fn delete_batch(&self, paths: &[(PathBuf, u64)], mode: DeleteMode) -> DeleteBatchReport {
        if let Some((first_path, _)) = paths.first() {
            if let Err(err) = self.ensure_smb_accessible(first_path) {
                let mut report = DeleteBatchReport::default();
                let msg = err.to_string();
                for (path, _) in paths {
                    report.failed.push((path.clone(), msg.clone()));
                }
                return report;
            }
        }
        let effective_mode = if self.is_smb() {
            DeleteMode::Permanent
        } else {
            mode
        };
        let mut allowed = Vec::new();
        let mut report = DeleteBatchReport::default();
        for (path, size) in paths {
            match self.is_protected_path(path) {
                Ok(()) => allowed.push((path.clone(), *size)),
                Err(reason) => report.failed.push((path.clone(), reason)),
            }
        }
        if !allowed.is_empty() {
            let svc = DeletionService::new();
            let trash = OsTrashProvider;
            let del = svc.delete_paths(&allowed, effective_mode, self.policy.as_ref(), &trash);
            report.succeeded.extend(del.succeeded);
            report.failed.extend(del.failed);
            report.total_freed_bytes = report
                .total_freed_bytes
                .saturating_add(del.total_freed_bytes);
        }
        report
    }

    fn preview_head_16k(&self, path: &Path) -> io::Result<Vec<u8>> {
        let mut reader = self.open_read(path)?;
        let mut buf = Vec::new();
        reader
            .by_ref()
            .take(PREVIEW_HEAD_BYTES as u64)
            .read_to_end(&mut buf)?;
        Ok(buf)
    }

    fn reveal_in_host(&self, path: &Path) -> Result<(), String> {
        if let Some(ref tx) = self.reveal_tx {
            let req = RevealRequest {
                protocol: self.endpoint.protocol(),
                endpoint: self.endpoint.clone(),
                path: path.to_path_buf(),
                remote_path: path.to_string_lossy().into_owned(),
            };
            return tx
                .send(req)
                .map_err(|e| format!("failed to dispatch reveal request: {e}"));
        }
        OsFileManagerBridge.reveal_in_file_manager(path)
    }

    fn is_protected_path(&self, path: &Path) -> Result<(), String> {
        is_protected_local_or_smb_path(path, self.share_root.as_deref(), self.policy.as_ref())
    }

    fn walk_source(&self, source: &BackupSourceItem) -> io::Result<Vec<StorageWalkEntry>> {
        self.ensure_smb_accessible(&source.path)?;
        if !source.is_dir {
            let size = fs::metadata(&source.path).map_or(source.allocated_bytes, |m| m.len());
            return Ok(vec![StorageWalkEntry {
                source_path: source.path.clone(),
                relative_path: PathBuf::from(&source.name),
                size_bytes: size,
                is_dir: false,
            }]);
        }
        let mut out = Vec::new();
        let mut stack = vec![(source.path.clone(), PathBuf::from(&source.name))];
        while let Some((cur_src, cur_rel)) = stack.pop() {
            for entry_res in fs::read_dir(&cur_src)? {
                let entry = entry_res?;
                let ft = entry.file_type()?;
                // Never descend into symlinks / reparse junctions to avoid DFS/cycle loops.
                if ft.is_symlink() {
                    continue;
                }
                let child_src = entry.path();
                let child_rel = cur_rel.join(entry.file_name());
                if ft.is_dir() {
                    stack.push((child_src, child_rel));
                } else {
                    let size = entry.metadata().map_or(0, |m| m.len());
                    out.push(StorageWalkEntry {
                        source_path: child_src,
                        relative_path: child_rel,
                        size_bytes: size,
                        is_dir: false,
                    });
                }
            }
        }
        Ok(out)
    }
}


