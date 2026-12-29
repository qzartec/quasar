use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasherDefault, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use crossbeam_channel::{bounded, Sender};
use troy_model::{
    DriveMediaType, ErrorSubsystem, FailureSide, HelperNodeBatchItem, HiddenSpaceBreakdown,
    NewNodeSpec, NodeFlags, NodeId, OperationStage, RichError, RichErrorCode, ScanErrorKind,
    ScanProgress, ScanStreamEvent, ScanTree, SourceKind,
};

use crate::scheduler::{network_throttle_for_path, NetworkThrottleController, ScanScheduler};
use crate::traits::{
    CompactDirEntry, DeviceProbe, DirListingBatch, DirReadOptions, FileIdentity, FsBackend,
    MetadataOrder, SameFsMatcher, ScanError, VolumeStats,
};

#[derive(Default)]
pub(crate) struct FxHasher {
    hash: u64,
}

impl Hasher for FxHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.hash
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        const K: u64 = 0x517c_c1b7_2722_0a95;
        let mut h = self.hash;
        let (chunks, remainder) = bytes.as_chunks::<8>();
        for chunk in chunks {
            let word = u64::from_ne_bytes(*chunk);
            h = (h.rotate_left(5) ^ word).wrapping_mul(K);
        }
        for &b in remainder {
            h = (h.rotate_left(5) ^ u64::from(b)).wrapping_mul(K);
        }
        self.hash = h;
    }

    #[inline]
    fn write_u32(&mut self, i: u32) {
        const K: u64 = 0x517c_c1b7_2722_0a95;
        self.hash = (self.hash.rotate_left(5) ^ u64::from(i)).wrapping_mul(K);
    }

    #[inline]
    fn write_u64(&mut self, i: u64) {
        const K: u64 = 0x517c_c1b7_2722_0a95;
        self.hash = (self.hash.rotate_left(5) ^ i).wrapping_mul(K);
    }

    #[inline]
    fn write_u128(&mut self, i: u128) {
        self.write_u64(i as u64);
        self.write_u64((i >> 64) as u64);
    }
}

pub(crate) type FxBuildHasher = BuildHasherDefault<FxHasher>;
pub(crate) type FxHashMap<K, V> = HashMap<K, V, FxBuildHasher>;

pub(crate) const PRIMARY_ALREADY_MARKED: NodeId = NodeId(u32::MAX);

pub const DEFAULT_ENGINE_SOFT_NODE_CAP: usize = 5_000_000;
const MIN_ADAPTIVE_SOFT_NODE_CAP: usize = 100_000;
const ESTIMATED_BYTES_PER_NODE: u64 = 120;
const IO_RESULT_CHANNEL_CAPACITY: usize = 128;
const EIO_CIRCUIT_BREAKER_STREAK: u32 = 8;
const MAX_STORED_DIAGNOSTICS: usize = 64;

#[cfg(windows)]
fn available_system_ram_bytes() -> Option<u64> {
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

    const _: () = {
        assert!(std::mem::size_of::<MemoryStatusEx>() == 64);
    };

    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalMemoryStatusEx(lp_buffer: *mut MemoryStatusEx) -> i32;
    }

    let mut status = MemoryStatusEx {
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
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    (ok != 0 && status.ull_avail_phys > 0).then_some(status.ull_avail_phys)
}

#[cfg(unix)]
fn available_system_ram_bytes() -> Option<u64> {
    let content = std::fs::read_to_string("/proc/meminfo").ok()?;
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("MemAvailable:") {
            let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
            return Some(kb.saturating_mul(1024));
        }
    }
    None
}

#[cfg(not(any(windows, unix)))]
fn available_system_ram_bytes() -> Option<u64> {
    None
}

#[must_use]
pub fn adaptive_soft_node_cap(configured_cap: Option<usize>) -> usize {
    if let Some(cap) = configured_cap.filter(|&c| c > 0) {
        return cap;
    }
    let Some(avail_bytes) = available_system_ram_bytes() else {
        return DEFAULT_ENGINE_SOFT_NODE_CAP;
    };
    let budget_bytes = avail_bytes.saturating_mul(40) / 100;
    let ram_nodes = (budget_bytes / ESTIMATED_BYTES_PER_NODE) as usize;
    ram_nodes.clamp(MIN_ADAPTIVE_SOFT_NODE_CAP, DEFAULT_ENGINE_SOFT_NODE_CAP)
}

fn scan_io_pool() -> Option<&'static rayon::ThreadPool> {
    static POOL: OnceLock<Option<rayon::ThreadPool>> = OnceLock::new();
    POOL.get_or_init(|| {
        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(4, 16);
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|i| format!("troy-scan-io-{i}"))
            .build()
            .ok()
    })
    .as_ref()
}

fn network_scan_io_pool() -> Option<&'static rayon::ThreadPool> {
    static POOL: OnceLock<Option<rayon::ThreadPool>> = OnceLock::new();
    POOL.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(16)
            .thread_name(|i| format!("troy-net-io-{i}"))
            .build()
            .ok()
    })
    .as_ref()
}

#[derive(Debug, Clone)]
pub struct ScanOptions {
    pub request_id: u64,
    pub source_kind: SourceKind,
    pub is_admin: bool,
    pub stay_on_one_fs: bool,
    pub skip_virtual_fs: bool,
    pub include_hidden_space: bool,
    pub progress_interval: Duration,
    pub stream_batch_nodes: bool,
    pub node_batch_size: usize,
    pub hidden_space_label: String,
    pub soft_node_cap: Option<usize>,
    pub tail_label: String,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            request_id: 1,
            source_kind: SourceKind::LocalVolume,
            is_admin: false,
            stay_on_one_fs: true,
            skip_virtual_fs: true,
            include_hidden_space: true,
            progress_interval: Duration::from_millis(33),
            stream_batch_nodes: false,
            node_batch_size: 256,
            hidden_space_label: "(hidden space)".to_string(),
            soft_node_cap: None,
            tail_label: "(other small files)".to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct CancellationToken {
    cancelled: Arc<AtomicBool>,
    partial_stop: Arc<AtomicBool>,
}

impl Default for CancellationToken {
    fn default() -> Self {
        Self {
            cancelled: Arc::new(AtomicBool::new(false)),
            partial_stop: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl CancellationToken {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    pub fn stop_and_show_partial(&self) {
        self.partial_stop.store(true, Ordering::Release);
    }

    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    #[must_use]
    pub fn is_partial_stop(&self) -> bool {
        self.partial_stop.load(Ordering::Acquire)
    }

    #[must_use]
    pub fn is_stopping(&self) -> bool {
        self.is_cancelled() || self.is_partial_stop()
    }

    pub fn reset(&self) {
        self.cancelled.store(false, Ordering::Release);
        self.partial_stop.store(false, Ordering::Release);
    }
}

#[derive(Debug, Clone)]
pub struct ScanResult {
    pub tree: ScanTree,
    pub access_denied_count: u32,
    pub scanned_files: u64,
    pub scanned_dirs: u64,
    pub is_partial: bool,
    pub diagnostics: Vec<RichError>,
}

const BLOOM_WORDS: usize = 262_144;
const BLOOM_BITS: usize = BLOOM_WORDS * 64;

pub(crate) struct HardlinkTracker {
    root_dev: Option<u64>,
    max_exact_entries: usize,
    same_dev_u64: FxHashMap<u64, NodeId>,
    other: FxHashMap<FileIdentity, NodeId>,
    overflow_bloom: Option<Vec<u64>>,
}

impl HardlinkTracker {
    pub(crate) fn with_cap(root_dev: Option<u64>, max_exact_entries: usize) -> Self {
        Self {
            root_dev,
            max_exact_entries: max_exact_entries.max(1024),
            same_dev_u64: FxHashMap::default(),
            other: FxHashMap::default(),
            overflow_bloom: None,
        }
    }

    #[inline]
    pub(crate) fn group_id_for(fid: FileIdentity) -> u64 {
        let mut hasher = FxHasher::default();
        hasher.write_u64(fid.dev);
        hasher.write_u128(fid.ino);
        hasher.finish()
    }

    fn bloom_check_and_insert(&mut self, fid: FileIdentity) -> bool {
        let bloom = self
            .overflow_bloom
            .get_or_insert_with(|| vec![0u64; BLOOM_WORDS]);
        let h1 = Self::group_id_for(fid);
        let h2 = h1.rotate_left(27).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let b1 = (h1 as usize) & (BLOOM_BITS - 1);
        let b2 = (h2 as usize) & (BLOOM_BITS - 1);
        let m1 = 1u64 << (b1 & 63);
        let m2 = 1u64 << (b2 & 63);
        let seen = (bloom[b1 >> 6] & m1) != 0 && (bloom[b2 >> 6] & m2) != 0;
        bloom[b1 >> 6] |= m1;
        bloom[b2 >> 6] |= m2;
        seen
    }

    #[inline]
    pub(crate) fn record(&mut self, fid: FileIdentity, first: NodeId) -> Option<NodeId> {
        if self.root_dev == Some(fid.dev) && fid.ino <= u64::MAX as u128 {
            let key = fid.ino as u64;
            if let Some(slot) = self.same_dev_u64.get_mut(&key) {
                return Some(std::mem::replace(slot, PRIMARY_ALREADY_MARKED));
            }
            if self.same_dev_u64.len() < self.max_exact_entries {
                self.same_dev_u64.insert(key, first);
                return None;
            }
            return self
                .bloom_check_and_insert(fid)
                .then_some(PRIMARY_ALREADY_MARKED);
        }

        if let Some(slot) = self.other.get_mut(&fid) {
            return Some(std::mem::replace(slot, PRIMARY_ALREADY_MARKED));
        }
        if self.other.len() < self.max_exact_entries {
            self.other.insert(fid, first);
            return None;
        }
        self.bloom_check_and_insert(fid)
            .then_some(PRIMARY_ALREADY_MARKED)
    }
}

struct SubtreeAccumulator<'a> {
    hardlinks: HardlinkTracker,
    tail_nodes: FxHashMap<NodeId, NodeId>,
    soft_node_cap: usize,
    access_denied_count: u32,
    scanned_files: u64,
    scanned_dirs: u64,
    allocated_bytes: u64,
    logical_bytes: u64,
    eio_streak: u32,
    device_disconnected: bool,
    receiver_closed: bool,
    diagnostics: Vec<RichError>,
    batch_buf: Vec<HelperNodeBatchItem>,
    last_progress: Instant,
    started_at: Instant,
    events: Option<&'a Sender<ScanStreamEvent>>,
    opts: &'a ScanOptions,
    cancel: &'a CancellationToken,
}

impl<'a> SubtreeAccumulator<'a> {
    fn new(
        root_dev_id: Option<u64>,
        opts: &'a ScanOptions,
        cancel: &'a CancellationToken,
        events: Option<&'a Sender<ScanStreamEvent>>,
    ) -> Self {
        let now = Instant::now();
        let soft_node_cap = adaptive_soft_node_cap(opts.soft_node_cap);
        Self {
            hardlinks: HardlinkTracker::with_cap(root_dev_id, soft_node_cap.min(2_000_000)),
            tail_nodes: FxHashMap::default(),
            soft_node_cap,
            access_denied_count: 0,
            scanned_files: 0,
            scanned_dirs: 0,
            allocated_bytes: 0,
            logical_bytes: 0,
            eio_streak: 0,
            device_disconnected: false,
            receiver_closed: false,
            diagnostics: Vec::new(),
            batch_buf: Vec::new(),
            last_progress: now,
            started_at: now,
            events,
            opts,
            cancel,
        }
    }

    fn emit(&mut self, event: ScanStreamEvent) {
        if self.receiver_closed {
            return;
        }
        if let Some(tx) = self.events {
            if tx.send(event).is_err() {
                self.receiver_closed = true;
                self.cancel.cancel();
            }
        }
    }

    fn push_diagnostic(&mut self, err: RichError) {
        if self.diagnostics.len() < MAX_STORED_DIAGNOSTICS {
            self.diagnostics.push(err);
        }
    }

    fn trip_device_disconnect(
        &mut self,
        tree: &mut ScanTree,
        parent_id: NodeId,
        path: &Path,
        message: &str,
    ) {
        self.device_disconnected = true;
        tree.is_partial = true;
        tree.degraded_reason = Some(RichErrorCode::DevicePhysicallyDisconnected);
        if let Some(node) = tree.node_mut(parent_id) {
            node.flags.insert(NodeFlags::IO_ERROR);
        }
        self.push_diagnostic(
            RichError::new(
                RichErrorCode::DevicePhysicallyDisconnected,
                ErrorSubsystem::ScannerEngine,
                OperationStage::QueryDirectoryEntries,
                FailureSide::Source,
                "err.scan.device_disconnected",
                "rem.scan.reconnect_volume",
            )
            .with_path(path.to_path_buf())
            .with_technical_detail(message.to_string()),
        );
        self.emit(ScanStreamEvent::Error {
            request_id: self.opts.request_id,
            kind: ScanErrorKind::DeviceDisconnected,
            message: message.to_string(),
        });
        self.cancel.stop_and_show_partial();
    }

    fn maybe_emit_progress(&mut self, current_path: &Path, node_cap_reached: bool, force: bool) {
        if self.events.is_none() || self.receiver_closed {
            return;
        }
        let elapsed = self.last_progress.elapsed();
        if !force && elapsed < self.opts.progress_interval {
            return;
        }
        self.last_progress = Instant::now();
        let total_secs = self.started_at.elapsed().as_secs_f64().max(1e-6);
        let progress = ScanProgress {
            scanned_files: self.scanned_files,
            scanned_dirs: self.scanned_dirs,
            allocated_bytes: self.allocated_bytes,
            logical_bytes: self.logical_bytes,
            files_per_sec: self.scanned_files as f64 / total_secs,
            current_path: current_path.to_string_lossy().into_owned(),
            restricted_count: u64::from(self.access_denied_count),
            protocol_mode: None,
            node_cap_reached,
        };
        self.emit(ScanStreamEvent::Progress {
            request_id: self.opts.request_id,
            progress,
        });
    }

    fn push_batch_item(&mut self, item: HelperNodeBatchItem) {
        if !self.opts.stream_batch_nodes || self.events.is_none() || self.receiver_closed {
            return;
        }
        self.batch_buf.push(item);
        if self.batch_buf.len() >= self.opts.node_batch_size.max(1) {
            self.flush_batch();
        }
    }

    fn flush_batch(&mut self) {
        if !self.batch_buf.is_empty() {
            let nodes = std::mem::take(&mut self.batch_buf);
            self.emit(ScanStreamEvent::BatchNodes {
                request_id: self.opts.request_id,
                nodes,
            });
        }
    }

    fn fold_into_parent_tail(
        &mut self,
        tree: &mut ScanTree,
        parent: NodeId,
        alloc: u64,
        logical: u64,
    ) {
        tree.node_cap_reached = true;
        let tail_id = if let Some(&existing) = self.tail_nodes.get(&parent) {
            existing
        } else {
            let tail_flags = NodeFlags::from_bits_truncate(
                NodeFlags::FILE.bits() | NodeFlags::AGGREGATED_TAIL.bits(),
            );
            match tree.add_child(parent, &self.opts.tail_label, tail_flags, 0, 0) {
                Ok(tid) => {
                    if let Some(node) = tree.node_mut(tid) {
                        node.file_count = 0;
                    }
                    self.tail_nodes.insert(parent, tid);
                    tid
                }
                Err(_) => return,
            }
        };
        let _ = tree.fold_into_tail_node(tail_id, alloc, logical, 1);
    }

    #[inline]
    fn classify_entry(
        &mut self,
        tree: &mut ScanTree,
        entry: &CompactDirEntry,
        materialize_node: bool,
    ) -> (NodeFlags, u64, u64, Option<u64>) {
        if entry.is_special {
            let mut flags = NodeFlags::PROTECTED;
            if entry.access_denied {
                flags.insert(NodeFlags::RESTRICTED);
            }
            if entry.io_error {
                flags.insert(NodeFlags::IO_ERROR);
            }
            return (flags, 0, 0, None);
        }

        let mut flags = NodeFlags::empty();
        if entry.is_dir {
            flags.insert(NodeFlags::DIR);
        } else {
            flags.insert(NodeFlags::FILE);
        }
        if entry.is_symlink {
            flags.insert(NodeFlags::SYMLINK);
        }
        if entry.is_reparse_point {
            flags.insert(NodeFlags::REPARSE);
        }
        if entry.access_denied {
            flags.insert(NodeFlags::RESTRICTED);
        }
        if entry.io_error {
            flags.insert(NodeFlags::IO_ERROR);
        }
        if entry.is_cloud_only {
            flags.insert(NodeFlags::CLOUD_ONLY);
            return (flags, 0, entry.logical_bytes, None);
        }

        if !entry.is_dir && entry.nlink != 1 {
            if let Some(fid) = entry.file_id.filter(|f| f.is_valid_for_hardlink_dedup()) {
                let next_node_id = if materialize_node {
                    u32::try_from(tree.len())
                        .ok()
                        .filter(|&n| n < PRIMARY_ALREADY_MARKED.0)
                        .map(NodeId)
                } else {
                    None
                };
                let first = if entry.nlink == 0 {
                    next_node_id.unwrap_or(PRIMARY_ALREADY_MARKED)
                } else {
                    PRIMARY_ALREADY_MARKED
                };
                let group_id = HardlinkTracker::group_id_for(fid);
                if let Some(prev) = self.hardlinks.record(fid, first) {
                    if prev != PRIMARY_ALREADY_MARKED {
                        if let Some(node) = tree.node_mut(prev) {
                            node.flags.insert(NodeFlags::HARDLINK_PRIMARY);
                        }
                        tree.register_hardlink(group_id, prev);
                    }
                    flags.insert(NodeFlags::HARDLINK_SECONDARY);
                    return (flags, 0, entry.logical_bytes, Some(group_id));
                }
                if entry.nlink > 1 {
                    flags.insert(NodeFlags::HARDLINK_PRIMARY);
                    return (flags, entry.allocated_bytes, entry.logical_bytes, Some(group_id));
                }
            }
        }

        (flags, entry.allocated_bytes, entry.logical_bytes, None)
    }
}

#[inline]
fn should_skip_dir_descent(
    entry: &CompactDirEntry,
    ctx: &TraversalContext<'_>,
    child_path: impl FnOnce() -> PathBuf,
) -> bool {
    if !entry.is_dir
        || entry.is_symlink
        || entry.is_reparse_point
        || entry.access_denied
        || entry.is_special
        || entry.io_error
    {
        return true;
    }
    if ctx.opts.stay_on_one_fs {
        if let (Some(root_dev), Some(entry_dev)) = (ctx.root_dev_id, entry.dev_id) {
            if root_dev != entry_dev {
                return !ctx
                    .same_fs_matcher
                    .as_deref()
                    .is_some_and(|m| m.is_same_fs_dir(&child_path(), entry_dev));
            }
        }
    }
    false
}

struct TraversalContext<'a> {
    root_path: &'a Path,
    root_dev_id: Option<u64>,
    same_fs_matcher: Option<Box<dyn SameFsMatcher>>,
    read_options: DirReadOptions,
    media_type: DriveMediaType,
    backend: &'a dyn FsBackend,
    opts: &'a ScanOptions,
    cancel: &'a CancellationToken,
}

struct ScannedDirMessage {
    dir_token: u32,
    parent_path: PathBuf,
    listing: Result<DirListingBatch, ScanError>,
    child_dir_tokens: Vec<(u32, u32)>,
}

#[derive(Default)]
struct HddQueue {
    pending: VecDeque<(NodeId, PathBuf, Option<u64>, bool)>,
    window: Vec<(NodeId, PathBuf, Option<u64>, bool)>,
    last_key: Option<u64>,
}

impl HddQueue {
    fn push(
        &mut self,
        id: NodeId,
        path: PathBuf,
        fid: Option<FileIdentity>,
        order: MetadataOrder,
        follow_reparse: bool,
    ) {
        let key = fid.and_then(|fid| match order {
            MetadataOrder::NtfsMft => Some(fid.ino as u64 & 0x0000_ffff_ffff_ffff),
            MetadataOrder::Inode => u64::try_from(fid.ino).ok(),
            MetadataOrder::Native => None,
        });
        self.pending.push_back((id, path, key, follow_reparse));
    }

    fn pop(&mut self) -> Option<(NodeId, PathBuf, bool)> {
        if self.window.is_empty() {
            let n = self.pending.len().min(2048);
            if n < 2 || self.pending.front()?.2.is_none() {
                return self
                    .pending
                    .pop_front()
                    .map(|(id, path, _, follow)| (id, path, follow));
            }
            self.window.extend(self.pending.drain(..n));
            if self.window.iter().all(|entry| entry.2.is_some()) {
                self.window.sort_unstable_by_key(|entry| entry.2);
                if let (Some(low), Some(high)) = (
                    self.window.first().and_then(|e| e.2),
                    self.window.last().and_then(|e| e.2),
                ) {
                    if self
                        .last_key
                        .is_none_or(|k| k.abs_diff(low) <= k.abs_diff(high))
                    {
                        self.window.reverse();
                    }
                }
            } else {
                self.window.reverse();
            }
        }
        let (id, path, key, follow) = self.window.pop()?;
        self.last_key = key;
        Some((id, path, follow))
    }
}

enum DescentHandler<'a> {
    Sequential(&'a mut HddQueue),
    Parallel {
        tokens: &'a [(u32, u32)],
        token_to_node: &'a mut Vec<Option<NodeId>>,
    },
}

fn ingest_dir_listing(
    tree: &mut ScanTree,
    parent_id: NodeId,
    parent_path: &Path,
    res: Result<DirListingBatch, ScanError>,
    ctx: &TraversalContext<'_>,
    acc: &mut SubtreeAccumulator<'_>,
    mut descent: DescentHandler<'_>,
) -> Result<(), ScanError> {
    let batch = match res {
        Ok(batch) => {
            acc.eio_streak = 0;
            batch
        }
        Err(err @ (ScanError::Cancelled | ScanError::InvalidNode(_) | ScanError::CapacityExceeded)) => {
            return Err(err);
        }
        Err(ScanError::DeviceDisconnected { path, message }) => {
            acc.trip_device_disconnect(tree, parent_id, &path, &message);
            return Ok(());
        }
        Err(ScanError::AccessDenied { path }) => {
            acc.eio_streak = 0;
            acc.access_denied_count = acc.access_denied_count.saturating_add(1);
            if let Some(node) = tree.node_mut(parent_id) {
                node.flags.insert(NodeFlags::RESTRICTED);
            }
            acc.emit(ScanStreamEvent::AccessDenied {
                request_id: ctx.opts.request_id,
                path,
            });
            return Ok(());
        }
        Err(err) => {
            if let Some(node) = tree.node_mut(parent_id) {
                node.flags.insert(NodeFlags::IO_ERROR);
            }
            let kind = match err {
                ScanError::NotFound { .. } => ScanErrorKind::NotFound,
                ScanError::InvalidPath { .. } => ScanErrorKind::InvalidPath,
                _ => ScanErrorKind::Io,
            };
            acc.push_diagnostic(
                RichError::new(
                    kind.to_rich_code(),
                    ErrorSubsystem::ScannerEngine,
                    OperationStage::QueryDirectoryEntries,
                    FailureSide::Source,
                    "err.scan.dir_read_failed",
                    "rem.scan.check_disk",
                )
                .with_path(parent_path.to_path_buf())
                .with_technical_detail(err.to_string()),
            );
            acc.emit(ScanStreamEvent::Error {
                request_id: ctx.opts.request_id,
                kind,
                message: err.to_string(),
            });
            if matches!(err, ScanError::Io { .. }) {
                acc.eio_streak = acc.eio_streak.saturating_add(1);
                if acc.eio_streak >= EIO_CIRCUIT_BREAKER_STREAK {
                    if let Err(root_err) = ctx.backend.stat_root_ctx(ctx.root_path, Some(ctx.cancel)) {
                        let msg = format!(
                            "volume lost after {} consecutive I/O errors: {}",
                            acc.eio_streak, root_err
                        );
                        acc.trip_device_disconnect(tree, parent_id, ctx.root_path, &msg);
                    } else {
                        acc.eio_streak = 0;
                    }
                }
            }
            return Ok(());
        }
    };

    let check_vfs = ctx.opts.skip_virtual_fs && ctx.backend.may_have_virtual_children(parent_path);
    let stream_batch = ctx.opts.stream_batch_nodes && acc.events.is_some() && !acc.receiver_closed;
    let mut tok_cursor = 0usize;

    for (idx, entry) in batch.entries.iter().enumerate() {
        let name = batch.name(entry);
        let idx_u32 = idx as u32;

        let matched_token = match &descent {
            DescentHandler::Parallel { tokens, .. }
                if tok_cursor < tokens.len() && tokens[tok_cursor].0 == idx_u32 =>
            {
                let tok = tokens[tok_cursor].1;
                tok_cursor += 1;
                Some(tok)
            }
            _ => None,
        };

        let mut lazy_child_path: Option<PathBuf> = None;
        if check_vfs {
            let child_path = batch.child_path(parent_path, idx_u32, entry);
            if ctx.backend.is_virtual_fs_path(&child_path) {
                continue;
            }
            lazy_child_path = Some(child_path);
        }

        let under_cap = tree.len() < acc.soft_node_cap;
        let (mut flags, alloc, logical, hardlink_group) =
            acc.classify_entry(tree, entry, under_cap);
        let raw_os_name = batch.raw_os_name(idx_u32).cloned();
        if raw_os_name.is_some() {
            flags.insert(NodeFlags::NON_UTF8_NAME);
        }

        if !under_cap {
            tree.node_cap_reached = true;
            if entry.is_dir {
                acc.scanned_dirs = acc.scanned_dirs.saturating_add(1);
                if entry.access_denied {
                    acc.access_denied_count = acc.access_denied_count.saturating_add(1);
                    let denied_path = lazy_child_path
                        .take()
                        .unwrap_or_else(|| batch.child_path(parent_path, idx_u32, entry));
                    acc.emit(ScanStreamEvent::AccessDenied {
                        request_id: ctx.opts.request_id,
                        path: denied_path,
                    });
                }
                match &mut descent {
                    DescentHandler::Parallel { token_to_node, .. } => {
                        if let Some(sub_tok) = matched_token {
                            let sub_idx = sub_tok as usize;
                            if sub_idx >= token_to_node.len() {
                                token_to_node.resize(sub_idx + 1, None);
                            }
                            token_to_node[sub_idx] = Some(parent_id);
                        }
                    }
                    DescentHandler::Sequential(queue) => {
                        let skip = should_skip_dir_descent(entry, ctx, || {
                            lazy_child_path
                                .get_or_insert_with(|| batch.child_path(parent_path, idx_u32, entry))
                                .clone()
                        });
                        if !skip {
                            let child_path = lazy_child_path
                                .take()
                                .unwrap_or_else(|| batch.child_path(parent_path, idx_u32, entry));
                            queue.push(
                                parent_id,
                                child_path,
                                entry.file_id,
                                ctx.read_options.order,
                                false,
                            );
                        }
                    }
                }
            } else if !entry.is_special {
                acc.fold_into_parent_tail(tree, parent_id, alloc, logical);
                acc.scanned_files = acc.scanned_files.saturating_add(1);
                acc.allocated_bytes = acc.allocated_bytes.saturating_add(alloc);
                acc.logical_bytes = acc.logical_bytes.saturating_add(logical);
            }
            continue;
        }

        let child_id = tree
            .add_child(parent_id, name, flags, alloc, logical)
            .map_err(|_| ScanError::CapacityExceeded)?;

        if let Some(raw) = raw_os_name {
            tree.set_raw_os_name(child_id, raw);
        }
        if let Some(group_id) = hardlink_group {
            tree.register_hardlink(group_id, child_id);
        }

        if entry.access_denied {
            acc.access_denied_count = acc.access_denied_count.saturating_add(1);
            let denied_path = lazy_child_path
                .take()
                .unwrap_or_else(|| batch.child_path(parent_path, idx_u32, entry));
            acc.emit(ScanStreamEvent::AccessDenied {
                request_id: ctx.opts.request_id,
                path: denied_path,
            });
        }

        if entry.is_dir {
            acc.scanned_dirs = acc.scanned_dirs.saturating_add(1);
            match &mut descent {
                DescentHandler::Parallel { token_to_node, .. } => {
                    if let Some(sub_tok) = matched_token {
                        let sub_idx = sub_tok as usize;
                        if sub_idx >= token_to_node.len() {
                            token_to_node.resize(sub_idx + 1, None);
                        }
                        token_to_node[sub_idx] = Some(child_id);
                    }
                }
                DescentHandler::Sequential(queue) => {
                    let skip = should_skip_dir_descent(entry, ctx, || {
                        lazy_child_path
                            .get_or_insert_with(|| batch.child_path(parent_path, idx_u32, entry))
                            .clone()
                    });
                    if !skip {
                        let child_path = lazy_child_path
                            .take()
                            .unwrap_or_else(|| batch.child_path(parent_path, idx_u32, entry));
                        queue.push(
                            child_id,
                            child_path,
                            entry.file_id,
                            ctx.read_options.order,
                            false,
                        );
                    }
                }
            }
        } else if !entry.is_special {
            acc.scanned_files = acc.scanned_files.saturating_add(1);
            acc.allocated_bytes = acc.allocated_bytes.saturating_add(alloc);
            acc.logical_bytes = acc.logical_bytes.saturating_add(logical);
        }

        if stream_batch {
            acc.push_batch_item(HelperNodeBatchItem {
                parent_index: parent_id.0,
                name: name.to_owned(),
                flags,
                allocated_bytes: alloc,
                logical_bytes: logical,
            });
        }
    }

    acc.maybe_emit_progress(parent_path, tree.node_cap_reached, false);
    Ok(())
}

fn traverse_hdd(
    tree: &mut ScanTree,
    start_node: NodeId,
    start_path: PathBuf,
    ctx: &TraversalContext<'_>,
    acc: &mut SubtreeAccumulator<'_>,
) -> Result<(), ScanError> {
    let mut queue = HddQueue::default();
    queue.push(start_node, start_path, None, MetadataOrder::Native, true);

    while let Some((parent_id, parent_path, follow_reparse)) = queue.pop() {
        if ctx.cancel.is_cancelled() || acc.receiver_closed {
            return Err(ScanError::Cancelled);
        }
        if ctx.cancel.is_partial_stop() || acc.device_disconnected {
            break;
        }

        let mut dir_opts = ctx.read_options;
        dir_opts.follow_reparse = follow_reparse;

        let res = ctx.backend.read_dir_chunked_ctx(
            &parent_path,
            dir_opts,
            Some(ctx.cancel),
            None,
            &mut |batch| {
                if ctx.cancel.is_stopping() || acc.receiver_closed {
                    return Err(ScanError::Cancelled);
                }
                ingest_dir_listing(
                    tree,
                    parent_id,
                    &parent_path,
                    Ok(batch),
                    ctx,
                    acc,
                    DescentHandler::Sequential(&mut queue),
                )
            },
        );
        if ctx.cancel.is_cancelled() || acc.receiver_closed {
            return Err(ScanError::Cancelled);
        }
        if ctx.cancel.is_partial_stop() || acc.device_disconnected {
            if let Ok(batch) = res {
                let _ = ingest_dir_listing(
                    tree,
                    parent_id,
                    &parent_path,
                    Ok(batch),
                    ctx,
                    acc,
                    DescentHandler::Sequential(&mut queue),
                );
            }
            break;
        }
        ingest_dir_listing(
            tree,
            parent_id,
            &parent_path,
            res,
            ctx,
            acc,
            DescentHandler::Sequential(&mut queue),
        )?;
    }

    acc.flush_batch();
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn scan_dir_worker<'scope>(
    io_scope: &rayon::Scope<'scope>,
    mut dir_token: u32,
    mut path: PathBuf,
    mut follow_reparse: bool,
    ctx: &'scope TraversalContext<'scope>,
    has_vfs: bool,
    next_token: &'scope AtomicU32,
    net_throttle: Option<&'scope NetworkThrottleController>,
    result_tx: Sender<ScannedDirMessage>,
) {
    loop {
        if ctx.cancel.is_stopping() {
            return;
        }

        let mut first_child = None;
        let mut publish = |parent_path: PathBuf, listing: Result<DirListingBatch, ScanError>| {
            if ctx.cancel.is_stopping() {
                return Err(ScanError::Cancelled);
            }
            let mut child_dir_tokens = Vec::new();
            let mut subdirs = Vec::new();

            if let Ok(batch) = &listing {
                for (idx, entry) in batch.entries.iter().enumerate() {
                    let mut lazy_child_path: Option<PathBuf> = None;
                    if should_skip_dir_descent(entry, ctx, || {
                        lazy_child_path
                            .get_or_insert_with(|| batch.child_path(&parent_path, idx as u32, entry))
                            .clone()
                    }) {
                        continue;
                    }
                    let child_path = lazy_child_path
                        .unwrap_or_else(|| batch.child_path(&parent_path, idx as u32, entry));
                    if has_vfs && ctx.backend.is_virtual_fs_path(&child_path) {
                        continue;
                    }
                    let sub_tok = next_token.fetch_add(1, Ordering::Relaxed);
                    child_dir_tokens.push((idx as u32, sub_tok));
                    subdirs.push((sub_tok, child_path));
                }
            }

            result_tx
                .send(ScannedDirMessage {
                    dir_token,
                    parent_path,
                    listing,
                    child_dir_tokens,
                })
                .map_err(|_| ScanError::Cancelled)?;

            for (tok, child) in subdirs {
                if first_child.is_none() {
                    first_child = Some((tok, child));
                    continue;
                }
                let tx = result_tx.clone();
                io_scope.spawn(move |s| {
                    scan_dir_worker(
                        s,
                        tok,
                        child,
                        false,
                        ctx,
                        has_vfs,
                        next_token,
                        net_throttle,
                        tx,
                    );
                });
            }
            Ok(())
        };

        let permit = match net_throttle {
            Some(ctrl) => match ctrl.acquire(|| ctx.cancel.is_stopping()) {
                Some(p) => Some(p),
                None => return,
            },
            None => None,
        };
        let mut dir_opts = ctx.read_options;
        dir_opts.follow_reparse = follow_reparse;
        let retry_signal = || {
            if let Some(ctrl) = net_throttle {
                ctrl.record_stall_or_error();
            }
        };
        let on_retry_ref: Option<&dyn Fn()> = net_throttle.is_some().then_some(&retry_signal as &dyn Fn());
        let last = ctx.backend.read_dir_chunked_ctx(
            &path,
            dir_opts,
            Some(ctx.cancel),
            on_retry_ref,
            &mut |batch| publish(path.clone(), Ok(batch)),
        );
        if let Some(p) = permit {
            let had_net_err = matches!(
                last,
                Err(ScanError::Io { .. } | ScanError::DeviceDisconnected { .. })
            );
            p.finish(had_net_err);
        }
        if publish(path, last).is_err() {
            return;
        }
        let Some((first_tok, first_path)) = first_child else {
            return;
        };
        dir_token = first_tok;
        path = first_path;
        follow_reparse = false;
    }
}

fn traverse_parallel_work_stealing(
    tree: &mut ScanTree,
    start_node: NodeId,
    start_path: PathBuf,
    ctx: &TraversalContext<'_>,
    acc: &mut SubtreeAccumulator<'_>,
) -> Result<(), ScanError> {
    let pool = if ScanScheduler::is_network_media(ctx.media_type) {
        network_scan_io_pool()
    } else {
        scan_io_pool()
    };
    let Some(pool) = pool else {
        return traverse_hdd(tree, start_node, start_path, ctx, acc);
    };

    let (result_tx, result_rx) = bounded::<ScannedDirMessage>(IO_RESULT_CHANNEL_CAPACITY);
    let next_token = AtomicU32::new(1);
    let has_vfs = ctx.opts.skip_virtual_fs && ctx.backend.has_virtual_fs_paths();
    let net_throttle: Option<Arc<NetworkThrottleController>> =
        ScanScheduler::is_network_media(ctx.media_type)
            .then(|| network_throttle_for_path(ctx.root_path));

    let consume_result: Result<(), ScanError> = std::thread::scope(|thread_scope| {
        let next_token_ref = &next_token;
        let net_throttle_ref = net_throttle.as_deref();
        let producer = thread_scope.spawn(move || {
            pool.scope(|io_scope| {
                io_scope.spawn(move |s| {
                    scan_dir_worker(
                        s,
                        0,
                        start_path,
                        true,
                        ctx,
                        has_vfs,
                        next_token_ref,
                        net_throttle_ref,
                        result_tx,
                    );
                });
            });
        });

        let mut token_to_node: Vec<Option<NodeId>> = vec![Some(start_node)];
        let mut outcome = Ok(());

        for msg in &result_rx {
            if ctx.cancel.is_cancelled() || acc.receiver_closed {
                outcome = Err(ScanError::Cancelled);
                break;
            }
            if ctx.cancel.is_partial_stop() || acc.device_disconnected {
                break;
            }
            let Some(parent_id) = token_to_node.get(msg.dir_token as usize).copied().flatten()
            else {
                outcome = Err(ScanError::InvalidNode(msg.dir_token));
                break;
            };
            outcome = ingest_dir_listing(
                tree,
                parent_id,
                &msg.parent_path,
                msg.listing,
                ctx,
                acc,
                DescentHandler::Parallel {
                    tokens: &msg.child_dir_tokens,
                    token_to_node: &mut token_to_node,
                },
            );
            if outcome.is_err() || acc.device_disconnected {
                break;
            }
        }

        drop(result_rx);
        if producer.join().is_err() && outcome.is_ok() {
            outcome = Err(ScanError::Io {
                path: ctx.root_path.to_path_buf(),
                message: "scanner I/O worker panicked".to_string(),
            });
        }
        if outcome.is_ok() && (ctx.cancel.is_cancelled() || acc.receiver_closed) {
            outcome = Err(ScanError::Cancelled);
        }
        outcome
    });

    consume_result?;
    acc.flush_batch();
    Ok(())
}

fn traverse_into(
    tree: &mut ScanTree,
    start_node: NodeId,
    start_path: PathBuf,
    ctx: &TraversalContext<'_>,
    acc: &mut SubtreeAccumulator<'_>,
) -> Result<(), ScanError> {
    if ctx.cancel.is_cancelled() {
        return Err(ScanError::Cancelled);
    }

    if ScanScheduler::is_sequential_media(ctx.media_type) {
        traverse_hdd(tree, start_node, start_path, ctx, acc)
    } else {
        traverse_parallel_work_stealing(tree, start_node, start_path, ctx, acc)
    }
}

fn attach_hidden_space(
    tree: &mut ScanTree,
    stats: VolumeStats,
    opts: &ScanOptions,
) -> HiddenSpaceBreakdown {
    let real_scanned = tree.scanned_unique_bytes;
    tree.volume_used_bytes = stats.used_bytes;
    tree.volume_total_bytes = stats.total_bytes;

    let hidden = HiddenSpaceBreakdown::compute(
        stats.used_bytes,
        real_scanned,
        stats.purgeable_bytes,
        stats.other_volumes_bytes,
    );
    tree.hidden_space = hidden;

    if opts.include_hidden_space && !hidden.is_empty() {
        let total_hidden = hidden.total();
        let _ = tree.add_child(
            NodeId::ROOT,
            &opts.hidden_space_label,
            NodeFlags::HIDDEN_SPACE,
            total_hidden,
            total_hidden,
        );
        if let Some(root) = tree.node_mut(NodeId::ROOT) {
            root.allocated_bytes = real_scanned.saturating_add(total_hidden);
            root.logical_bytes = root.logical_bytes.saturating_add(total_hidden);
        }
        tree.scanned_unique_bytes = real_scanned;
    }

    hidden
}

pub fn scan(
    root: &Path,
    backend: &dyn FsBackend,
    probe: &dyn DeviceProbe,
    opts: &ScanOptions,
    cancel: &CancellationToken,
    events: Option<&Sender<ScanStreamEvent>>,
) -> Result<ScanResult, ScanError> {
    if cancel.is_cancelled() {
        if let Some(tx) = events {
            let _ = tx.send(ScanStreamEvent::Cancelled {
                request_id: opts.request_id,
            });
        }
        return Err(ScanError::Cancelled);
    }

    let root_meta = backend.stat_root_ctx(root, Some(cancel))?;
    if !root_meta.is_dir {
        return Err(ScanError::InvalidPath {
            path: root.to_path_buf(),
        });
    }
    let vol_stats = backend.volume_stats(root).unwrap_or_default();
    let media_type = probe.probe_media_type(root);

    let mut tree = ScanTree::new(root, opts.source_kind);
    tree.is_admin = opts.is_admin;

    let mut acc = SubtreeAccumulator::new(root_meta.dev_id, opts, cancel, events);
    acc.emit(ScanStreamEvent::Started {
        request_id: opts.request_id,
        root_path: root.to_path_buf(),
        is_admin: opts.is_admin,
    });

    let mut read_options = if opts.stay_on_one_fs {
        backend.read_options(&root_meta, media_type)
    } else {
        DirReadOptions::default()
    };
    if media_type == DriveMediaType::Network {
        read_options.is_network = true;
    }

    let same_fs_matcher = if opts.stay_on_one_fs {
        backend.same_fs_matcher(root, root_meta.dev_id)
    } else {
        None
    };

    let ctx = TraversalContext {
        root_path: root,
        root_dev_id: root_meta.dev_id,
        same_fs_matcher,
        read_options,
        media_type,
        backend,
        opts,
        cancel,
    };
    if let Err(err) = traverse_into(&mut tree, NodeId::ROOT, root.to_path_buf(), &ctx, &mut acc) {
        if err == ScanError::Cancelled {
            acc.emit(ScanStreamEvent::Cancelled {
                request_id: opts.request_id,
            });
        }
        return Err(err);
    }

    acc.maybe_emit_progress(root, tree.node_cap_reached, true);
    let is_partial = cancel.is_partial_stop() || acc.device_disconnected;
    tree.is_partial = is_partial;
    tree.volume_used_bytes = vol_stats.used_bytes;
    tree.volume_total_bytes = vol_stats.total_bytes;
    tree.recompute_aggregates();
    let hidden = if is_partial {
        tree.hidden_space = HiddenSpaceBreakdown::default();
        HiddenSpaceBreakdown::default()
    } else {
        attach_hidden_space(&mut tree, vol_stats, opts)
    };

    let total_allocated = tree
        .node(NodeId::ROOT)
        .map_or(tree.scanned_unique_bytes, |n| n.allocated_bytes);
    acc.emit(ScanStreamEvent::Completed {
        request_id: opts.request_id,
        total_files: acc.scanned_files,
        total_dirs: acc.scanned_dirs,
        total_allocated_bytes: total_allocated,
        volume_used_bytes: vol_stats.used_bytes,
        volume_total_bytes: vol_stats.total_bytes,
        hidden_space: hidden,
    });

    Ok(ScanResult {
        tree,
        access_denied_count: acc.access_denied_count,
        scanned_files: acc.scanned_files,
        scanned_dirs: acc.scanned_dirs,
        is_partial,
        diagnostics: acc.diagnostics,
    })
}

struct UnknownDeviceProbe;

impl DeviceProbe for UnknownDeviceProbe {
    fn probe_media_type(&self, _path: &Path) -> DriveMediaType {
        DriveMediaType::Unknown
    }

    fn physical_disk_id(&self, _path: &Path) -> String {
        "unknown".to_string()
    }
}

pub fn rescan_node(
    tree: &mut ScanTree,
    node_id: NodeId,
    backend: &dyn FsBackend,
    opts: &ScanOptions,
) -> Result<u32, ScanError> {
    let cancel = CancellationToken::new();
    let probe = UnknownDeviceProbe;
    rescan_node_with_options(tree, node_id, backend, &probe, opts, &cancel)
}

pub fn rescan_node_with_options(
    tree: &mut ScanTree,
    node_id: NodeId,
    backend: &dyn FsBackend,
    probe: &dyn DeviceProbe,
    opts: &ScanOptions,
    cancel: &CancellationToken,
) -> Result<u32, ScanError> {
    if cancel.is_cancelled() {
        return Err(ScanError::Cancelled);
    }
    if tree.node(node_id).is_none() {
        return Err(ScanError::InvalidNode(node_id.0));
    }

    let target_path = tree.full_path(node_id);
    let root_meta = backend.stat_root_ctx(&target_path, Some(cancel))?;
    if !root_meta.is_dir {
        return Err(ScanError::InvalidPath { path: target_path });
    }
    let media_type = probe.probe_media_type(&target_path);
    let mut read_options = if opts.stay_on_one_fs {
        backend.read_options(&root_meta, media_type)
    } else {
        DirReadOptions::default()
    };
    if media_type == DriveMediaType::Network {
        read_options.is_network = true;
    }

    let mut acc = SubtreeAccumulator::new(root_meta.dev_id, opts, cancel, None);

    tree.replace_children(node_id, Vec::<NewNodeSpec>::new())
        .map_err(|_| ScanError::InvalidNode(node_id.0))?;

    if let Some(node) = tree.node_mut(node_id) {
        node.flags.remove(NodeFlags::RESTRICTED);
        node.flags.remove(NodeFlags::IO_ERROR);
    }

    let same_fs_matcher = if opts.stay_on_one_fs {
        backend.same_fs_matcher(&target_path, root_meta.dev_id)
    } else {
        None
    };

    let ctx = TraversalContext {
        root_path: &target_path,
        root_dev_id: root_meta.dev_id,
        same_fs_matcher,
        read_options,
        media_type,
        backend,
        opts,
        cancel,
    };
    traverse_into(tree, node_id, target_path.clone(), &ctx, &mut acc)?;

    tree.recompute_aggregates();
    if node_id == NodeId::ROOT && !acc.device_disconnected && !cancel.is_partial_stop() {
        let stats = backend.volume_stats(&target_path).unwrap_or_default();
        let _ = attach_hidden_space(tree, stats, opts);
    }

    Ok(acc.access_denied_count)
}

#[cfg(test)]
mod tests {
    use crossbeam_channel::unbounded;

    use super::*;
    use crate::mock::{MockDeviceProbe, MockFs};
    use crate::traits::DirEntryMeta;

    #[test]
    fn hdd_windows_use_record_numbers_and_start_near_the_last_record() {
        let mut queue = HddQueue::default();
        let mut enqueue = |id, ino| {
            queue.push(
                NodeId(id),
                PathBuf::new(),
                Some(FileIdentity::new(1, ino)),
                MetadataOrder::NtfsMft,
                false,
            );
        };
        enqueue(1, (2 << 48) | 90);
        enqueue(2, (7 << 48) | 10);
        enqueue(3, (1 << 48) | 50);
        assert_eq!(queue.pop().unwrap().0, NodeId(2));
        for id in [4, 85] {
            queue.push(
                NodeId(id),
                PathBuf::new(),
                Some(FileIdentity::new(1, id.into())),
                MetadataOrder::Inode,
                false,
            );
        }
        let remaining: Vec<_> = std::iter::from_fn(|| queue.pop().map(|(id, _, _)| id.0)).collect();
        assert_eq!(remaining, [3, 1, 85, 4]);
    }

    #[test]
    fn hdd_keeps_fifo_without_a_layout_or_complete_ids() {
        for order in [MetadataOrder::Native, MetadataOrder::Inode] {
            let mut queue = HddQueue::default();
            for id in [3, 1, 2] {
                let fid = (id != 2).then(|| FileIdentity::new(1, id.into()));
                queue.push(NodeId(id), PathBuf::new(), fid, order, false);
            }
            let ids: Vec<_> = std::iter::from_fn(|| queue.pop().map(|(id, _, _)| id.0)).collect();
            assert_eq!(ids, [3, 1, 2]);
        }
    }

    #[test]
    fn adaptive_soft_node_cap_respects_override_and_bounds() {
        assert_eq!(adaptive_soft_node_cap(Some(1234)), 1234);
        let auto = adaptive_soft_node_cap(None);
        assert!(auto >= MIN_ADAPTIVE_SOFT_NODE_CAP);
        assert!(auto <= DEFAULT_ENGINE_SOFT_NODE_CAP);
    }

    #[test]
    fn engine_soft_node_cap_folds_deep_and_flat_tails_with_exact_bytes() {
        let fs = MockFs::new();
        fs.set_default_dev_id(1);
        let root = PathBuf::from("/capped");
        fs.set_root(DirEntryMeta::dir("capped", &root));

        let mut expected_alloc = 0u64;
        let mut expected_logical = 0u64;
        for d in 0..4u64 {
            let sub = fs.add_dir(&root, format!("d_{d}"));
            let deep = fs.add_dir(&sub, "deep");
            for f in 0..10u64 {
                let alloc = 100 + d * 10 + f;
                let logical = 90 + d * 10 + f;
                fs.add_file(&deep, format!("f_{f}.bin"), alloc, logical);
                expected_alloc += alloc;
                expected_logical += logical;
            }
        }

        let probe = MockDeviceProbe::new();
        probe.insert(&root, DriveMediaType::Hdd, "sda");
        let opts = ScanOptions {
            include_hidden_space: false,
            soft_node_cap: Some(8),
            ..ScanOptions::default()
        };
        let denied_over_cap = fs.add_access_denied_dir(&root, "z_locked_over_cap");
        let _ = denied_over_cap;
        let res = scan(&root, &fs, &probe, &opts, &CancellationToken::new(), None).unwrap();
        assert!(res.tree.node_cap_reached);
        assert!(res.access_denied_count >= 1);
        assert_eq!(res.scanned_files, 40);
        assert_eq!(res.tree.scanned_unique_bytes, expected_alloc);
        assert_eq!(
            res.tree.node(NodeId::ROOT).unwrap().allocated_bytes,
            expected_alloc
        );
        assert_eq!(
            res.tree.node(NodeId::ROOT).unwrap().logical_bytes,
            expected_logical
        );
        assert_eq!(res.tree.node(NodeId::ROOT).unwrap().file_count, 40);
        assert!(res.tree.aggregated_tail_files > 0);
        assert!(res.tree.aggregated_tail_bytes > 0);

        struct MidPartialHddFs {
            token: CancellationToken,
        }
        impl FsBackend for MidPartialHddFs {
            fn read_dir(&self, _path: &Path) -> Result<Vec<DirEntryMeta>, ScanError> {
                Ok(Vec::new())
            }
            fn read_dir_chunked_ctx(
                &self,
                path: &Path,
                _options: DirReadOptions,
                _cancel: Option<&CancellationToken>,
                _on_retry: Option<&dyn Fn()>,
                _on_chunk: &mut dyn FnMut(DirListingBatch) -> Result<(), ScanError>,
            ) -> Result<DirListingBatch, ScanError> {
                self.token.stop_and_show_partial();
                Ok(DirListingBatch::from_entries(&[DirEntryMeta::file(
                    "partial_last.bin",
                    path.join("partial_last.bin"),
                    256,
                    256,
                )]))
            }
            fn stat_root(&self, path: &Path) -> Result<DirEntryMeta, ScanError> {
                Ok(DirEntryMeta::dir("p", path))
            }
            fn volume_stats(&self, _path: &Path) -> Result<VolumeStats, ScanError> {
                Ok(VolumeStats::default())
            }
            fn is_virtual_fs_path(&self, _path: &Path) -> bool {
                false
            }
        }
        let mid_tok = CancellationToken::new();
        let mid_fs = MidPartialHddFs {
            token: mid_tok.clone(),
        };
        probe.insert("/p", DriveMediaType::Hdd, "sda");
        let mid_res = scan(
            Path::new("/p"),
            &mid_fs,
            &probe,
            &ScanOptions {
                include_hidden_space: false,
                ..ScanOptions::default()
            },
            &mid_tok,
            None,
        )
        .unwrap();
        assert!(mid_res.is_partial);
        assert_eq!(mid_res.scanned_files, 1);
    }

    #[test]
    fn circuit_breaker_on_device_disconnect_forbids_fake_hidden_space() {
        let fs = MockFs::new();
        fs.set_default_dev_id(1);
        let root = PathBuf::from("E:\\");
        fs.set_root(DirEntryMeta::dir("E:\\", &root));
        fs.add_file(&root, "ok.bin", 1000, 1000);
        let dead = fs.add_dir(&root, "unplugged_dir");
        fs.inject_error(
            &dead,
            ScanError::DeviceDisconnected {
                path: dead.clone(),
                message: "ERROR_DEVICE_NOT_CONNECTED (1167)".to_string(),
            },
        );
        fs.set_volume_stats(
            &root,
            VolumeStats {
                total_bytes: 1_000_000,
                free_bytes: 100_000,
                used_bytes: 900_000,
                purgeable_bytes: 0,
                other_volumes_bytes: 0,
            },
        );

        let probe = MockDeviceProbe::new();
        probe.insert(&root, DriveMediaType::Hdd, "PhysicalDrive2");
        let (tx, rx) = unbounded();
        let res = scan(
            &root,
            &fs,
            &probe,
            &ScanOptions::default(),
            &CancellationToken::new(),
            Some(&tx),
        )
        .unwrap();

        assert!(res.is_partial);
        assert!(res.tree.is_partial);
        assert_eq!(
            res.tree.degraded_reason,
            Some(RichErrorCode::DevicePhysicallyDisconnected)
        );
        assert!(res.tree.hidden_space.is_empty());
        assert!(!res.diagnostics.is_empty());
        assert!(rx.try_iter().any(|e| matches!(
            e,
            ScanStreamEvent::Error {
                kind: ScanErrorKind::DeviceDisconnected,
                ..
            }
        )));
    }

    #[test]
    fn circuit_breaker_trips_after_eio_streak_when_root_disappears() {
        let fs = MockFs::new();
        fs.set_default_dev_id(1);
        let root = PathBuf::from("/usb");
        fs.set_root(DirEntryMeta::dir("usb", &root));
        for i in 0..10 {
            let d = fs.add_dir(&root, format!("bad_{i}"));
            fs.inject_error(
                &d,
                ScanError::Io {
                    path: d.clone(),
                    message: "EIO".to_string(),
                },
            );
        }
        fs.set_volume_stats(
            &root,
            VolumeStats {
                total_bytes: 100_000,
                free_bytes: 10_000,
                used_bytes: 90_000,
                ..VolumeStats::default()
            },
        );

        struct DisappearingRootFs {
            inner: MockFs,
            stat_calls: AtomicU32,
        }
        impl FsBackend for DisappearingRootFs {
            fn read_dir(&self, path: &Path) -> Result<Vec<DirEntryMeta>, ScanError> {
                self.inner.read_dir(path)
            }
            fn stat_root(&self, path: &Path) -> Result<DirEntryMeta, ScanError> {
                if self.stat_calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    self.inner.stat_root(path)
                } else {
                    Err(ScanError::DeviceDisconnected {
                        path: path.to_path_buf(),
                        message: "ENODEV".to_string(),
                    })
                }
            }
            fn volume_stats(&self, path: &Path) -> Result<VolumeStats, ScanError> {
                self.inner.volume_stats(path)
            }
            fn is_virtual_fs_path(&self, path: &Path) -> bool {
                self.inner.is_virtual_fs_path(path)
            }
        }

        let backend = DisappearingRootFs {
            inner: fs,
            stat_calls: AtomicU32::new(0),
        };
        let probe = MockDeviceProbe::new();
        probe.insert(&root, DriveMediaType::Hdd, "sdb");
        let res = scan(
            &root,
            &backend,
            &probe,
            &ScanOptions::default(),
            &CancellationToken::new(),
            None,
        )
        .unwrap();
        assert!(res.is_partial);
        assert_eq!(
            res.tree.degraded_reason,
            Some(RichErrorCode::DevicePhysicallyDisconnected)
        );
        assert!(res.tree.hidden_space.is_empty());
    }

    #[test]
    fn scan_exits_early_when_event_receiver_is_closed() {
        let fs = MockFs::new();
        fs.set_default_dev_id(1);
        let root = PathBuf::from("/vol");
        fs.set_root(DirEntryMeta::dir("vol", &root));
        for i in 0..20 {
            let sub = fs.add_dir(&root, format!("d{i}"));
            fs.add_file(&sub, "f.bin", 100, 100);
        }
        let probe = MockDeviceProbe::new();
        probe.insert(&root, DriveMediaType::Hdd, "sda");
        let (tx, rx) = unbounded();
        drop(rx);
        let cancel = CancellationToken::new();
        let err = scan(
            &root,
            &fs,
            &probe,
            &ScanOptions::default(),
            &cancel,
            Some(&tx),
        )
        .unwrap_err();
        assert_eq!(err, ScanError::Cancelled);
        assert!(cancel.is_cancelled());
    }

    #[test]
    fn hardlink_tracker_bloom_spill_deduplicates_without_unbounded_map() {
        let mut tracker = HardlinkTracker::with_cap(Some(1), 1024);
        for i in 1..=1100u128 {
            let fid = FileIdentity::new(1, i);
            assert!(tracker.record(fid, NodeId(i as u32)).is_none());
        }
        let spilled = FileIdentity::new(1, 1050);
        assert_eq!(
            tracker.record(spilled, NodeId(9999)),
            Some(PRIMARY_ALREADY_MARKED)
        );
    }

    #[test]
    fn scan_deduplicates_hardlinks_and_preserves_logical_size() {
        let fs = MockFs::new();
        fs.set_default_dev_id(1);
        let root = PathBuf::from("/vol");
        fs.set_root(DirEntryMeta::dir("vol", &root));

        let id = FileIdentity::new(1, 500);
        fs.add_hardlink(&root, "a.bin", 4096, 3000, id, 3);
        let sub = fs.add_dir(&root, "sub");
        fs.add_hardlink(&sub, "b.bin", 4096, 3000, id, 3);
        fs.add_hardlink(&sub, "c.bin", 4096, 3000, id, 3);

        let probe = MockDeviceProbe::new();
        probe.insert(&root, DriveMediaType::Ssd, "nvme0n1");
        let opts = ScanOptions {
            include_hidden_space: false,
            ..ScanOptions::default()
        };
        let res = scan(&root, &fs, &probe, &opts, &CancellationToken::new(), None).unwrap();

        assert_eq!(res.tree.scanned_unique_bytes, 4096);
        assert_eq!(res.tree.node(NodeId::ROOT).unwrap().logical_bytes, 9000);
        assert!(!res.tree.hardlink_groups().is_empty());

        let mut primary = 0usize;
        let mut secondary = 0usize;
        for nid in [
            res.tree.children(NodeId::ROOT).collect::<Vec<_>>(),
            res.tree
                .children(NodeId::ROOT)
                .flat_map(|c| res.tree.children(c).collect::<Vec<_>>())
                .collect::<Vec<_>>(),
        ]
        .concat()
        {
            let node = res.tree.node(nid).unwrap();
            if node.flags.is_hardlink_primary() {
                primary += 1;
                assert_eq!(node.allocated_bytes, 4096);
            } else if node.flags.is_hardlink_secondary() {
                secondary += 1;
                assert_eq!(node.allocated_bytes, 0);
                assert_eq!(node.logical_bytes, 3000);
            }
        }
        assert_eq!(primary, 1);
        assert_eq!(secondary, 2);
    }

    #[test]
    fn scan_skips_symlinks_reparse_virtual_fs_and_mount_boundaries() {
        let fs = MockFs::new();
        fs.set_default_dev_id(1);
        let root = PathBuf::from("/");
        let mut root_meta = DirEntryMeta::dir("/", &root);
        root_meta.dev_id = Some(1);
        fs.set_root(root_meta);

        let docs = fs.add_dir(&root, "docs");
        fs.add_file(&docs, "readme.txt", 1024, 900);
        fs.add_symlink(&root, "loop_link");
        let junc = fs.add_reparse_dir(&root, "junction");
        fs.add_file(&junc, "inside_reparse.bin", 99_999, 99_999);
        let mnt = fs.add_mount_point(&root, "external", 99);
        fs.add_file(&mnt, "other_disk.bin", 88_888, 88_888);
        let proc_dir = fs.add_dir(&root, "proc");
        fs.add_file(&proc_dir, "meminfo", 77_777, 77_777);
        fs.mark_virtual_fs(&proc_dir);
        fs.add_cloud_only_file(&root, "remote.iso", 50_000);

        let probe = MockDeviceProbe::new();
        probe.insert(&root, DriveMediaType::Hdd, "sda");
        let opts = ScanOptions {
            include_hidden_space: false,
            ..ScanOptions::default()
        };
        let res = scan(&root, &fs, &probe, &opts, &CancellationToken::new(), None).unwrap();

        assert_eq!(res.tree.scanned_unique_bytes, 1024);
        assert_eq!(fs.read_dir_call_count(&junc), 0);
        assert_eq!(fs.read_dir_call_count(&mnt), 0);
        assert_eq!(fs.read_dir_call_count(&proc_dir), 0);

        let root_children: Vec<_> = res.tree.children(NodeId::ROOT).collect();
        assert!(root_children
            .iter()
            .any(|&id| res.tree.node(id).unwrap().flags.is_symlink()));
        assert!(root_children
            .iter()
            .any(|&id| res.tree.node(id).unwrap().flags.is_reparse()));
        assert!(root_children.iter().any(|&id| {
            let n = res.tree.node(id).unwrap();
            n.flags.is_cloud_only() && n.allocated_bytes == 0 && n.logical_bytes == 50_000
        }));
    }

    #[test]
    fn scan_handles_access_denied_hidden_space_and_stream_events() {
        let fs = MockFs::new();
        fs.set_default_dev_id(1);
        let root = PathBuf::from("C:\\");
        let mut root_meta = DirEntryMeta::dir("C:\\", &root);
        root_meta.dev_id = Some(1);
        fs.set_root(root_meta);

        fs.add_file(&root, "file.dat", 1000, 1000);
        fs.add_access_denied_dir(&root, "System Volume Information");
        let broken = fs.add_dir(&root, "broken");
        fs.inject_error(
            &broken,
            ScanError::Io {
                path: broken.clone(),
                message: "crc error".into(),
            },
        );
        fs.set_volume_stats(
            &root,
            VolumeStats {
                total_bytes: 10_000,
                free_bytes: 5_000,
                used_bytes: 5_000,
                purgeable_bytes: 1_000,
                other_volumes_bytes: 500,
            },
        );

        let (tx, rx) = unbounded();
        let probe = MockDeviceProbe::new();
        probe.insert(&root, DriveMediaType::Ssd, "PhysicalDrive0");
        let opts = ScanOptions {
            progress_interval: Duration::ZERO,
            stream_batch_nodes: true,
            node_batch_size: 1,
            ..ScanOptions::default()
        };
        let res = scan(&root, &fs, &probe, &opts, &CancellationToken::new(), Some(&tx)).unwrap();
        drop(tx);

        assert_eq!(res.access_denied_count, 1);
        assert_eq!(res.tree.scanned_unique_bytes, 1000);
        assert_eq!(res.tree.hidden_space.purgeable_bytes, 1000);
        assert_eq!(res.tree.hidden_space.other_volumes_bytes, 500);
        assert_eq!(res.tree.hidden_space.still_hidden_bytes, 2500);
        assert_eq!(res.tree.hidden_space.total(), 4000);
        assert_eq!(res.tree.node(NodeId::ROOT).unwrap().allocated_bytes, 5000);

        let has_hidden = res
            .tree
            .children(NodeId::ROOT)
            .any(|id| res.tree.node(id).unwrap().flags.is_hidden_space());
        assert!(has_hidden);

        let broken_id = res
            .tree
            .children(NodeId::ROOT)
            .find(|&id| res.tree.name(id) == "broken")
            .unwrap();
        assert!(res.tree.node(broken_id).unwrap().flags.is_io_error());

        let events: Vec<_> = rx.iter().collect();
        assert!(events.iter().any(|e| matches!(e, ScanStreamEvent::Started { .. })));
        assert!(events.iter().any(|e| matches!(e, ScanStreamEvent::Progress { .. })));
        assert!(events.iter().any(|e| matches!(e, ScanStreamEvent::BatchNodes { .. })));
        assert!(events.iter().any(|e| matches!(e, ScanStreamEvent::AccessDenied { .. })));
        assert!(events.iter().any(|e| matches!(e, ScanStreamEvent::Error { .. })));
        assert!(events.iter().any(|e| matches!(e, ScanStreamEvent::Completed { .. })));
    }

    #[test]
    fn cancellation_token_stops_scan_early() {
        let fs = MockFs::new();
        let root = PathBuf::from("/vol");
        fs.set_root(DirEntryMeta::dir("vol", &root));
        let token = CancellationToken::new();
        token.cancel();
        assert!(token.is_cancelled());

        let (tx, rx) = unbounded();
        let probe = MockDeviceProbe::new();
        let err = scan(&root, &fs, &probe, &ScanOptions::default(), &token, Some(&tx)).unwrap_err();
        assert_eq!(err, ScanError::Cancelled);
        assert!(matches!(rx.try_recv(), Ok(ScanStreamEvent::Cancelled { .. })));

        token.reset();
        assert!(!token.is_cancelled());
    }

    #[test]
    fn scan_handles_read_dir_access_denied_not_found_invalid_path_and_throttling() {
        let fs = MockFs::new();
        fs.set_default_dev_id(1);
        let root = PathBuf::from("/vol");
        let mut root_meta = DirEntryMeta::dir("vol", &root);
        root_meta.dev_id = Some(1);
        fs.set_root(root_meta);

        let locked = fs.add_dir(&root, "locked");
        fs.inject_error(
            &locked,
            ScanError::AccessDenied {
                path: locked.clone(),
            },
        );
        let missing = fs.add_dir(&root, "missing");
        fs.inject_error(
            &missing,
            ScanError::NotFound {
                path: missing.clone(),
            },
        );
        let bad = fs.add_dir(&root, "bad");
        fs.inject_error(&bad, ScanError::InvalidPath { path: bad.clone() });
        fs.add_file(&root, "normal.bin", 100, 100);

        let vfile = root.join("virtual_file");
        fs.add_file(&root, "virtual_file", 9999, 9999);
        fs.mark_virtual_fs(&vfile);

        let (tx, rx) = unbounded();
        let probe = MockDeviceProbe::new();
        let opts = ScanOptions {
            progress_interval: Duration::from_secs(60),
            include_hidden_space: false,
            ..ScanOptions::default()
        };
        let res = scan(&root, &fs, &probe, &opts, &CancellationToken::new(), Some(&tx)).unwrap();
        drop(tx);

        assert_eq!(res.access_denied_count, 1);
        assert_eq!(res.tree.scanned_unique_bytes, 100);
        let events: Vec<_> = rx.iter().collect();
        assert!(events
            .iter()
            .any(|e| matches!(e, ScanStreamEvent::AccessDenied { .. })));
        assert!(events
            .iter()
            .any(|e| matches!(e, ScanStreamEvent::Error { kind: ScanErrorKind::NotFound, .. })));
        assert!(events
            .iter()
            .any(|e| matches!(e, ScanStreamEvent::Error { kind: ScanErrorKind::InvalidPath, .. })));
    }

    #[test]
    fn rescan_node_updates_only_target_subtree_and_supports_cancellation() {
        let fs = MockFs::new();
        fs.set_default_dev_id(1);
        let root = PathBuf::from("/root");
        let mut root_meta = DirEntryMeta::dir("root", &root);
        root_meta.dev_id = Some(1);
        fs.set_root(root_meta);

        let sub = fs.add_dir(&root, "sub");
        fs.add_file(&sub, "old.bin", 1000, 1000);
        fs.add_file(&root, "keep.bin", 500, 500);

        let probe = MockDeviceProbe::new();
        let opts = ScanOptions {
            include_hidden_space: false,
            ..ScanOptions::default()
        };
        let mut result = scan(&root, &fs, &probe, &opts, &CancellationToken::new(), None).unwrap();
        assert_eq!(result.tree.scanned_unique_bytes, 1500);

        let sub_id = result
            .tree
            .children(NodeId::ROOT)
            .find(|&id| result.tree.name(id) == "sub")
            .unwrap();

        let cancelled = CancellationToken::new();
        cancelled.cancel();
        assert_eq!(
            rescan_node_with_options(&mut result.tree, sub_id, &fs, &probe, &opts, &cancelled),
            Err(ScanError::Cancelled)
        );

        let new_file = DirEntryMeta::file("new.bin", sub.join("new.bin"), 4000, 4000);
        fs.replace_dir_entries(&sub, vec![new_file]);

        let denied = rescan_node(&mut result.tree, sub_id, &fs, &opts).unwrap();
        assert_eq!(denied, 0);
        assert_eq!(result.tree.node(sub_id).unwrap().allocated_bytes, 4000);
        assert_eq!(result.tree.node(NodeId::ROOT).unwrap().allocated_bytes, 4500);
        assert_eq!(result.tree.scanned_unique_bytes, 4500);

        assert!(matches!(
            rescan_node(&mut result.tree, NodeId(999), &fs, &opts),
            Err(ScanError::InvalidNode(999))
        ));

        fs.set_volume_stats(
            &root,
            VolumeStats {
                total_bytes: 10_000,
                free_bytes: 4_000,
                used_bytes: 6_000,
                purgeable_bytes: 200,
                other_volumes_bytes: 0,
            },
        );
        let root_opts = ScanOptions {
            include_hidden_space: true,
            ..ScanOptions::default()
        };
        rescan_node(&mut result.tree, NodeId::ROOT, &fs, &root_opts).unwrap();
        assert_eq!(result.tree.hidden_space.total(), 1500);
    }

    #[test]
    fn lazy_hardlink_dedup_promotes_first_occurrence_to_primary() {
        let fs = MockFs::new();
        fs.set_default_dev_id(7);
        let root = PathBuf::from("/ntfs");
        let mut root_meta = DirEntryMeta::dir("ntfs", &root);
        root_meta.dev_id = Some(7);
        fs.set_root(root_meta);

        let shared_id = FileIdentity::new(7, 42_000);
        let unique_id = FileIdentity::new(7, 42_001);
        let mut e1 = DirEntryMeta::file("first.bin", root.join("first.bin"), 4096, 3500);
        e1.file_id = Some(shared_id);
        e1.dev_id = Some(7);
        e1.nlink = 0;
        fs.add_entry(&root, e1);

        let sub = fs.add_dir(&root, "sub");
        let mut e2 = DirEntryMeta::file("second.bin", sub.join("second.bin"), 4096, 3500);
        e2.file_id = Some(shared_id);
        e2.dev_id = Some(7);
        e2.nlink = 0;
        fs.add_entry(&sub, e2);

        let mut e3 = DirEntryMeta::file("third.bin", sub.join("third.bin"), 4096, 3500);
        e3.file_id = Some(shared_id);
        e3.dev_id = Some(7);
        e3.nlink = 0;
        fs.add_entry(&sub, e3);

        let mut uniq = DirEntryMeta::file("unique.bin", root.join("unique.bin"), 2048, 2000);
        uniq.file_id = Some(unique_id);
        uniq.dev_id = Some(7);
        uniq.nlink = 0;
        fs.add_entry(&root, uniq);

        let probe = MockDeviceProbe::new();
        probe.insert(&root, DriveMediaType::Ssd, "nvme0n1");
        let opts = ScanOptions {
            include_hidden_space: false,
            ..ScanOptions::default()
        };
        let res = scan(&root, &fs, &probe, &opts, &CancellationToken::new(), None).unwrap();

        assert_eq!(res.scanned_files, 4);
        assert_eq!(res.tree.scanned_unique_bytes, 4096 + 2048);
        assert_eq!(
            res.tree.node(NodeId::ROOT).unwrap().logical_bytes,
            3500 * 3 + 2000
        );

        let mut primary = 0usize;
        let mut secondary = 0usize;
        let mut plain_unique = 0usize;
        for idx in 1..res.tree.len() {
            let nid = NodeId(idx as u32);
            let node = res.tree.node(nid).unwrap();
            if node.flags.is_dir() {
                continue;
            }
            if node.flags.is_hardlink_primary() {
                primary += 1;
                assert_eq!(node.allocated_bytes, 4096);
            } else if node.flags.is_hardlink_secondary() {
                secondary += 1;
                assert_eq!(node.allocated_bytes, 0);
                assert_eq!(node.logical_bytes, 3500);
            } else if res.tree.name(nid) == "unique.bin" {
                plain_unique += 1;
                assert_eq!(node.allocated_bytes, 2048);
            }
        }
        assert_eq!(primary, 1);
        assert_eq!(secondary, 2);
        assert_eq!(plain_unique, 1);
    }

    #[test]
    fn parallel_work_stealing_handles_deep_and_wide_trees_with_valid_batch_order() {
        let fs = MockFs::new();
        fs.set_default_dev_id(1);
        let root = PathBuf::from("/wide_deep");
        let mut root_meta = DirEntryMeta::dir("wide_deep", &root);
        root_meta.dev_id = Some(1);
        fs.set_root(root_meta);

        let mut cur = root.clone();
        for depth in 0..80 {
            cur = fs.add_dir(&cur, format!("lvl_{depth:02}"));
            fs.add_file(&cur, "leaf.dat", 100, 100);
        }
        for b in 0..24 {
            let branch = fs.add_dir(&root, format!("branch_{b:02}"));
            for s in 0..4 {
                let sub = fs.add_dir(&branch, format!("sub_{s}"));
                for f in 0..3 {
                    fs.add_file(&sub, format!("f_{f}.bin"), 256, 200);
                }
            }
        }

        let probe = MockDeviceProbe::new();
        probe.insert(&root, DriveMediaType::Ssd, "nvme0n1");
        let (tx, rx) = unbounded();
        let opts = ScanOptions {
            include_hidden_space: false,
            stream_batch_nodes: true,
            node_batch_size: 32,
            ..ScanOptions::default()
        };
        let res = scan(&root, &fs, &probe, &opts, &CancellationToken::new(), Some(&tx)).unwrap();
        drop(tx);

        let expected_dirs = 80 + 24 + 24 * 4;
        let expected_files = 80 + 24 * 4 * 3;
        let expected_alloc = 80 * 100 + 24 * 4 * 3 * 256;
        assert_eq!(res.scanned_dirs, expected_dirs);
        assert_eq!(res.scanned_files, expected_files);
        assert_eq!(res.tree.scanned_unique_bytes, expected_alloc);

        let mut emitted_nodes = 1u32;
        for ev in rx {
            if let ScanStreamEvent::BatchNodes { nodes, .. } = ev {
                for item in nodes {
                    assert!(
                        item.parent_index < emitted_nodes,
                        "parent_index {} must precede node {}",
                        item.parent_index,
                        emitted_nodes
                    );
                    emitted_nodes += 1;
                }
            }
        }
        assert_eq!(emitted_nodes as usize, res.tree.len());
    }

    #[test]
    fn scan_rejects_regular_file_root_with_invalid_path() {
        let fs = MockFs::new();
        let file_root = PathBuf::from("/vol/single.bin");
        fs.set_root(DirEntryMeta::file("single.bin", &file_root, 1024, 1024));
        let probe = MockDeviceProbe::new();
        let err = scan(
            &file_root,
            &fs,
            &probe,
            &ScanOptions::default(),
            &CancellationToken::new(),
            None,
        )
        .unwrap_err();
        assert_eq!(err, ScanError::InvalidPath { path: file_root });
    }

    #[test]
    fn network_media_scan_uses_bounded_network_pool() {
        let fs = MockFs::new();
        let root = fs.add_dir("/net", "share");
        for i in 0..8 {
            let sub = fs.add_dir(&root, format!("folder_{i}"));
            fs.add_file(&sub, "blob.bin", 4096, 4096);
        }
        let probe = MockDeviceProbe::new();
        probe.insert(&root, DriveMediaType::Network, r"\\nas\share\");
        let opts = ScanOptions {
            include_hidden_space: false,
            ..ScanOptions::default()
        };
        let res = scan(&root, &fs, &probe, &opts, &CancellationToken::new(), None).unwrap();
        assert_eq!(res.scanned_dirs, 8);
        assert_eq!(res.scanned_files, 8);
        assert_eq!(res.tree.scanned_unique_bytes, 8 * 4096);
        assert!(!res.is_partial);
    }

    #[test]
    fn network_scan_disables_hardlink_dedup_when_file_id_is_zero() {
        let fs = MockFs::new();
        let root = fs.add_dir("/net", "samba_share");
        let zero_id = FileIdentity::new(7, 0);
        fs.add_hardlink(&root, "alpha.bin", 4096, 4096, zero_id, 0);
        fs.add_hardlink(&root, "beta.bin", 8192, 8192, zero_id, 0);
        fs.add_hardlink(&root, "gamma.bin", 2048, 2048, zero_id, 2);
        let real_id = FileIdentity::new(7, 999);
        fs.add_hardlink(&root, "hl1.bin", 1024, 1024, real_id, 2);
        fs.add_hardlink(&root, "hl2.bin", 1024, 1024, real_id, 2);

        let probe = MockDeviceProbe::new();
        probe.insert(&root, DriveMediaType::Network, r"\\samba\share\");
        let opts = ScanOptions {
            include_hidden_space: false,
            ..ScanOptions::default()
        };
        let res = scan(&root, &fs, &probe, &opts, &CancellationToken::new(), None).unwrap();
        assert_eq!(res.scanned_files, 5);
        assert_eq!(res.tree.scanned_unique_bytes, 4096 + 8192 + 2048 + 1024);
    }

    #[test]
    fn partial_stop_returns_collected_tree_instead_of_cancelled_error() {
        let fs = MockFs::new();
        let root = fs.add_dir("/vol", "data");
        fs.add_file(&root, "already_seen.bin", 2048, 2048);
        let probe = MockDeviceProbe::new();
        probe.insert(&root, DriveMediaType::Hdd, "disk0");
        let token = CancellationToken::new();
        token.stop_and_show_partial();
        assert!(token.is_partial_stop());
        assert!(token.is_stopping());
        assert!(!token.is_cancelled());

        let opts = ScanOptions {
            include_hidden_space: false,
            ..ScanOptions::default()
        };
        let res = scan(&root, &fs, &probe, &opts, &token, None).unwrap();
        assert!(res.is_partial);
        assert!(res.tree.is_partial);
        token.reset();
        assert!(!token.is_stopping());
    }

    #[test]
    fn parallel_soft_node_cap_and_special_entries_preserve_exact_bytes() {
        let fs = MockFs::new();
        fs.set_default_dev_id(1);
        let root = PathBuf::from("/par_cap");
        fs.set_root(DirEntryMeta::dir("par_cap", &root));
        for d in 0..4u64 {
            let sub = fs.add_dir(&root, format!("d{d}"));
            for f in 0..8u64 {
                fs.add_file(&sub, format!("f{f}.dat"), 200, 150);
            }
        }
        let probe = MockDeviceProbe::new();
        probe.insert(&root, DriveMediaType::Ssd, "nvme0n1");
        let opts = ScanOptions {
            include_hidden_space: false,
            soft_node_cap: Some(6),
            ..ScanOptions::default()
        };
        let res = scan(&root, &fs, &probe, &opts, &CancellationToken::new(), None).unwrap();
        assert!(res.tree.node_cap_reached);
        assert_eq!(res.scanned_files, 32);
        assert_eq!(res.tree.scanned_unique_bytes, 32 * 200);
        assert_eq!(res.tree.node(NodeId::ROOT).unwrap().logical_bytes, 32 * 150);

        struct SpecialBatchFs;
        impl FsBackend for SpecialBatchFs {
            fn read_dir(&self, _path: &Path) -> Result<Vec<DirEntryMeta>, ScanError> {
                Ok(Vec::new())
            }
            fn read_dir_batch(&self, _path: &Path) -> Result<DirListingBatch, ScanError> {
                let mut batch = DirListingBatch::new();
                let (o1, l1) = batch.push_name("my_fifo");
                batch.entries.push(CompactDirEntry {
                    name_offset: o1,
                    name_len: l1,
                    is_dir: false,
                    is_symlink: false,
                    is_reparse_point: false,
                    is_cloud_only: false,
                    is_special: true,
                    io_error: true,
                    access_denied: true,
                    allocated_bytes: 4096,
                    logical_bytes: 4096,
                    file_id: None,
                    dev_id: Some(1),
                    nlink: 1,
                });
                let (o2, l2) = batch.push_name("bad_utf8");
                batch.record_raw_os_name(1, troy_model::RawOsName::UnixBytes(vec![0xFF, b'x']));
                batch.entries.push(CompactDirEntry {
                    name_offset: o2,
                    name_len: l2,
                    is_dir: false,
                    is_symlink: false,
                    is_reparse_point: false,
                    is_cloud_only: false,
                    is_special: false,
                    io_error: true,
                    access_denied: false,
                    allocated_bytes: 512,
                    logical_bytes: 512,
                    file_id: None,
                    dev_id: Some(1),
                    nlink: 1,
                });
                Ok(batch)
            }
            fn stat_root(&self, path: &Path) -> Result<DirEntryMeta, ScanError> {
                let mut m = DirEntryMeta::dir("spec", path);
                m.dev_id = Some(1);
                Ok(m)
            }
            fn volume_stats(&self, _path: &Path) -> Result<VolumeStats, ScanError> {
                Ok(VolumeStats::default())
            }
            fn is_virtual_fs_path(&self, _path: &Path) -> bool {
                false
            }
        }
        let spec_res = scan(
            Path::new("/spec"),
            &SpecialBatchFs,
            &probe,
            &ScanOptions {
                include_hidden_space: false,
                ..ScanOptions::default()
            },
            &CancellationToken::new(),
            None,
        )
        .unwrap();
        assert_eq!(spec_res.scanned_files, 1);
        assert_eq!(spec_res.tree.scanned_unique_bytes, 512);
        let fifo_id = spec_res
            .tree
            .children(NodeId::ROOT)
            .find(|&id| spec_res.tree.name(id) == "my_fifo")
            .unwrap();
        let fifo = spec_res.tree.node(fifo_id).unwrap();
        assert!(fifo.flags.is_protected());
        assert!(fifo.flags.is_io_error());
        assert_eq!(fifo.allocated_bytes, 0);
        let non_utf8_id = spec_res
            .tree
            .children(NodeId::ROOT)
            .find(|&id| spec_res.tree.name(id) == "bad_utf8")
            .unwrap();
        assert!(spec_res.tree.node(non_utf8_id).unwrap().flags.is_non_utf8_name());
        assert!(spec_res.tree.raw_os_name(non_utf8_id).is_some());

        let mut other_hl = HardlinkTracker::with_cap(Some(1), 1024);
        for i in 1..=1050u128 {
            assert!(other_hl.record(FileIdentity::new(2, i), NodeId(i as u32)).is_none());
        }
        assert_eq!(
            other_hl.record(FileIdentity::new(2, 1030), NodeId(9999)),
            Some(PRIMARY_ALREADY_MARKED)
        );
        assert_eq!(
            other_hl.record(FileIdentity::new(2, 10), NodeId(9999)),
            Some(NodeId(10))
        );

        let net_probe = MockDeviceProbe::new();
        net_probe.insert(&root, DriveMediaType::Network, r"\\nas\share");
        let mut net_res = scan(
            &root,
            &fs,
            &net_probe,
            &ScanOptions {
                include_hidden_space: false,
                stay_on_one_fs: false,
                ..ScanOptions::default()
            },
            &CancellationToken::new(),
            None,
        )
        .unwrap();
        let d0_id = net_res
            .tree
            .children(NodeId::ROOT)
            .find(|&id| net_res.tree.name(id) == "d0")
            .unwrap();
        assert_eq!(
            rescan_node_with_options(
                &mut net_res.tree,
                d0_id,
                &fs,
                &net_probe,
                &ScanOptions {
                    include_hidden_space: false,
                    stay_on_one_fs: false,
                    ..ScanOptions::default()
                },
                &CancellationToken::new()
            )
            .unwrap(),
            0
        );
    }

    #[test]
    fn stay_on_one_fs_descends_into_same_fs_subvolume_and_skips_foreign_mount() {
        let fs = MockFs::new();
        fs.set_default_dev_id(30);
        let root = PathBuf::from("/");
        let mut root_meta = DirEntryMeta::dir("/", &root);
        root_meta.dev_id = Some(30);
        fs.set_root(root_meta);

        let usr = fs.add_dir(&root, "usr");
        fs.add_file(&usr, "bin.elf", 4096, 4096);

        let home = fs.add_mount_point(&root, "home", 33);
        fs.mark_same_fs_path(&home);
        fs.mark_same_fs_dev(33);
        let mut user_dir = DirEntryMeta::dir("alice", home.join("alice"));
        user_dir.dev_id = Some(33);
        fs.add_entry(&home, user_dir);
        let user_path = home.join("alice");
        let mut user_file = DirEntryMeta::file("big.iso", user_path.join("big.iso"), 10_000, 10_000);
        user_file.dev_id = Some(33);
        fs.add_entry(&user_path, user_file);
        let mut nested_foreign = DirEntryMeta::dir("usb", user_path.join("usb"));
        nested_foreign.dev_id = Some(88);
        fs.add_entry(&user_path, nested_foreign);
        let usb_path = user_path.join("usb");
        let mut usb_file = DirEntryMeta::file("ext.bin", usb_path.join("ext.bin"), 99_999, 99_999);
        usb_file.dev_id = Some(88);
        fs.add_entry(&usb_path, usb_file);

        let boot = fs.add_mount_point(&root, "boot", 99);
        let mut boot_file = DirEntryMeta::file("vmlinuz", boot.join("vmlinuz"), 8192, 8192);
        boot_file.dev_id = Some(99);
        fs.add_entry(&boot, boot_file);

        for media in [DriveMediaType::Ssd, DriveMediaType::Hdd] {
            let probe = MockDeviceProbe::new();
            probe.insert(&root, media, "nvme0n1");
            let res = scan(
                &root,
                &fs,
                &probe,
                &ScanOptions {
                    stay_on_one_fs: true,
                    include_hidden_space: false,
                    ..ScanOptions::default()
                },
                &CancellationToken::new(),
                None,
            )
            .unwrap();
            assert_eq!(res.scanned_files, 2);
            assert_eq!(res.tree.scanned_unique_bytes, 14_096);
        }
    }
}
