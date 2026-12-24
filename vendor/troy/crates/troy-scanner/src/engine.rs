//! Core multi-threaded filesystem scan engine and targeted subtree rescanning.

use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasherDefault, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use crossbeam_channel::{bounded, Sender};
use troy_model::{
    DriveMediaType, HelperNodeBatchItem, HiddenSpaceBreakdown, NewNodeSpec, NodeFlags, NodeId,
    ScanErrorKind, ScanProgress, ScanStreamEvent, ScanTree, SourceKind,
};

use crate::scheduler::{NetworkThrottleController, ScanScheduler};
use crate::traits::{
    CompactDirEntry, DeviceProbe, DirListingBatch, DirReadOptions, FileIdentity, FsBackend,
    MetadataOrder, ScanError, VolumeStats,
};

/// Fast non-cryptographic FxHash implementation for internal scanner lookup tables.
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

/// Sentinel stored in [`HardlinkTracker`] once a file ID has already been promoted
/// to `NodeFlags::HARDLINK_PRIMARY`.
pub(crate) const PRIMARY_ALREADY_MARKED: NodeId = NodeId(u32::MAX);

/// Capacity of the bounded channel between I/O workers and the tree-builder consumer.
const IO_RESULT_CHANNEL_CAPACITY: usize = 128;

/// Dedicated work-stealing I/O pool for parallel local directory enumeration.
///
/// Kept isolated from rayon's global pool so concurrent multi-volume scans driven
/// via [`ScanScheduler::execute`] can never starve worker threads.
fn scan_io_pool() -> &'static rayon::ThreadPool {
    static POOL: OnceLock<rayon::ThreadPool> = OnceLock::new();
    POOL.get_or_init(|| {
        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(4, 16);
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|i| format!("troy-scan-io-{i}"))
            .build()
            .expect("failed to build scanner I/O thread pool")
    })
}

/// Bounded I/O pool tuned for SMB / network folders (6 concurrent workers):
/// enough pipelining to hide LAN/Wi-Fi/VPN round-trip latency while avoiding
/// SMB credit exhaustion and server throttling on NAS devices.
fn network_scan_io_pool() -> &'static rayon::ThreadPool {
    static POOL: OnceLock<rayon::ThreadPool> = OnceLock::new();
    POOL.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(6)
            .thread_name(|i| format!("troy-net-io-{i}"))
            .build()
            .expect("failed to build network scanner I/O thread pool")
    })
}

/// Configuration controlling a single scan or subtree rescan operation.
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
            progress_interval: Duration::from_millis(33), // <= 30 Hz
            stream_batch_nodes: false,
            node_batch_size: 256,
            hidden_space_label: "(hidden space)".to_string(),
        }
    }
}

/// Cooperative cancellation and partial-stop token shared between UI/caller and the scan engine.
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
    /// Creates an uncancelled token.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Signals the scanner to abort as soon as possible and discard partial results.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    /// Signals the scanner to stop collecting new entries and return the partial
    /// [`ScanTree`] gathered so far ("Stop & Show Collected").
    pub fn stop_and_show_partial(&self) {
        self.partial_stop.store(true, Ordering::Release);
    }

    /// Returns `true` if hard cancellation has been requested.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// Returns `true` if "Stop & Show Collected" partial stop has been requested.
    #[must_use]
    pub fn is_partial_stop(&self) -> bool {
        self.partial_stop.load(Ordering::Acquire)
    }

    /// Returns `true` if either hard cancellation or partial stop has been requested.
    #[must_use]
    pub fn is_stopping(&self) -> bool {
        self.is_cancelled() || self.is_partial_stop()
    }

    /// Resets both cancellation and partial-stop flags back to `false`.
    pub fn reset(&self) {
        self.cancelled.store(false, Ordering::Release);
        self.partial_stop.store(false, Ordering::Release);
    }
}

/// Completed (or partial-stopped) result returned by [`scan`] or [`crate::run_scan_driver`].
#[derive(Debug, Clone)]
pub struct ScanResult {
    pub tree: ScanTree,
    pub access_denied_count: u32,
    pub scanned_files: u64,
    pub scanned_dirs: u64,
    /// `true` when the scan stopped early via [`CancellationToken::stop_and_show_partial`].
    pub is_partial: bool,
}

/// Deduplicates hard links both when `nlink > 1` is known upfront (Unix / mocks)
/// and lazily when only `FileIdentity` is cheaply available (Windows `NtQueryDirectoryFile`).
pub(crate) struct HardlinkTracker {
    root_dev: Option<u64>,
    same_dev_u64: FxHashMap<u64, NodeId>,
    other: FxHashMap<FileIdentity, NodeId>,
}

impl HardlinkTracker {
    pub(crate) fn new(root_dev: Option<u64>) -> Self {
        Self {
            root_dev,
            same_dev_u64: FxHashMap::default(),
            other: FxHashMap::default(),
        }
    }

    #[inline]
    pub(crate) fn record(&mut self, fid: FileIdentity, first: NodeId) -> Option<NodeId> {
        // Replace an existing ID with the sentinel on the first duplicate.
        // Use a single table probe even when every file ID is unique.
        fn remember<K>(
            entry: std::collections::hash_map::Entry<'_, K, NodeId>,
            first: NodeId,
        ) -> Option<NodeId> {
            use std::collections::hash_map::Entry;
            match entry {
                Entry::Vacant(slot) => {
                    slot.insert(first);
                    None
                }
                Entry::Occupied(mut slot) => Some(slot.insert(PRIMARY_ALREADY_MARKED)),
            }
        }

        if self.root_dev == Some(fid.dev) && fid.ino <= u64::MAX as u128 {
            remember(self.same_dev_u64.entry(fid.ino as u64), first)
        } else {
            remember(self.other.entry(fid), first)
        }
    }
}

struct SubtreeAccumulator<'a> {
    hardlinks: HardlinkTracker,
    access_denied_count: u32,
    scanned_files: u64,
    scanned_dirs: u64,
    allocated_bytes: u64,
    logical_bytes: u64,
    batch_buf: Vec<HelperNodeBatchItem>,
    last_progress: Instant,
    started_at: Instant,
    events: Option<&'a Sender<ScanStreamEvent>>,
    opts: &'a ScanOptions,
}

impl<'a> SubtreeAccumulator<'a> {
    fn new(
        root_dev_id: Option<u64>,
        opts: &'a ScanOptions,
        events: Option<&'a Sender<ScanStreamEvent>>,
    ) -> Self {
        let now = Instant::now();
        Self {
            hardlinks: HardlinkTracker::new(root_dev_id),
            access_denied_count: 0,
            scanned_files: 0,
            scanned_dirs: 0,
            allocated_bytes: 0,
            logical_bytes: 0,
            batch_buf: Vec::new(),
            last_progress: now,
            started_at: now,
            events,
            opts,
        }
    }

    fn emit(&self, event: ScanStreamEvent) {
        if let Some(tx) = self.events {
            let _ = tx.send(event);
        }
    }

    fn maybe_emit_progress(&mut self, current_path: &Path, force: bool) {
        if self.events.is_none() {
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
            node_cap_reached: false,
        };
        self.emit(ScanStreamEvent::Progress {
            request_id: self.opts.request_id,
            progress,
        });
    }

    fn push_batch_item(&mut self, item: HelperNodeBatchItem) {
        if !self.opts.stream_batch_nodes || self.events.is_none() {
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

    /// Classify the next node before appending it. For an unknown link count,
    /// remember its arena index until a second occurrence proves it is shared.
    #[inline]
    fn classify_entry(
        &mut self,
        tree: &mut ScanTree,
        entry: &CompactDirEntry,
    ) -> (NodeFlags, u64, u64) {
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
        if entry.is_cloud_only {
            flags.insert(NodeFlags::CLOUD_ONLY);
            return (flags, 0, entry.logical_bytes);
        }

        if !entry.is_dir && entry.nlink != 1 {
            if let Some(fid) = entry.file_id.filter(|f| f.is_valid_for_hardlink_dedup()) {
                let first = if entry.nlink == 0 {
                    NodeId(tree.len() as u32)
                } else {
                    PRIMARY_ALREADY_MARKED
                };
                if let Some(prev) = self.hardlinks.record(fid, first) {
                    if prev != PRIMARY_ALREADY_MARKED {
                        if let Some(node) = tree.node_mut(prev) {
                            node.flags.insert(NodeFlags::HARDLINK_PRIMARY);
                        }
                    }
                    flags.insert(NodeFlags::HARDLINK_SECONDARY);
                    return (flags, 0, entry.logical_bytes);
                }
                if entry.nlink > 1 {
                    flags.insert(NodeFlags::HARDLINK_PRIMARY);
                }
            }
        }

        (flags, entry.allocated_bytes, entry.logical_bytes)
    }
}

#[inline]
fn should_skip_dir_descent(
    entry: &CompactDirEntry,
    root_dev_id: Option<u64>,
    opts: &ScanOptions,
) -> bool {
    if !entry.is_dir || entry.is_symlink || entry.is_reparse_point || entry.access_denied {
        return true;
    }
    if opts.stay_on_one_fs {
        if let (Some(root_dev), Some(entry_dev)) = (root_dev_id, entry.dev_id) {
            if root_dev != entry_dev {
                return true;
            }
        }
    }
    false
}

struct TraversalContext<'a> {
    root_dev_id: Option<u64>,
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
    /// Sorted `(entry_index, child_dir_token)` pairs for subdirectories that were scheduled.
    child_dir_tokens: Vec<(u32, u32)>,
}

/// Each window is consumed before sorting the next one. This bounds sorting
/// cost, preserves forward progress and keeps scans on a spindle serialized.
#[derive(Default)]
struct HddQueue {
    pending: VecDeque<(NodeId, PathBuf, Option<u64>)>,
    window: Vec<(NodeId, PathBuf, Option<u64>)>,
    last_key: Option<u64>,
}

impl HddQueue {
    fn push(&mut self, id: NodeId, path: PathBuf, fid: Option<FileIdentity>, order: MetadataOrder) {
        let key = fid.and_then(|fid| match order {
            // NTFS stores the sequence number above the 48-bit MFT record index.
            MetadataOrder::NtfsMft => Some(fid.ino as u64 & 0x0000_ffff_ffff_ffff),
            MetadataOrder::Inode => u64::try_from(fid.ino).ok(),
            MetadataOrder::Native => None,
        });
        self.pending.push_back((id, path, key));
    }

    fn pop(&mut self) -> Option<(NodeId, PathBuf)> {
        if self.window.is_empty() {
            let n = self.pending.len().min(2048);
            if n < 2 || self.pending.front()?.2.is_none() {
                return self.pending.pop_front().map(|(id, path, _)| (id, path));
            }
            self.window.extend(self.pending.drain(..n));
            if self.window.iter().all(|entry| entry.2.is_some()) {
                self.window.sort_unstable_by_key(|entry| entry.2);
                let low = self.window[0].2.unwrap();
                let high = self.window[n - 1].2.unwrap();
                // Start at the end nearest the previous window's last record.
                if self
                    .last_key
                    .is_none_or(|k| k.abs_diff(low) <= k.abs_diff(high))
                {
                    self.window.reverse();
                }
            } else {
                self.window.reverse();
            }
        }
        let (id, path, key) = self.window.pop()?;
        self.last_key = key;
        Some((id, path))
    }
}

enum DescentHandler<'a> {
    Sequential(&'a mut HddQueue),
    Parallel {
        tokens: &'a [(u32, u32)],
        token_to_node: &'a mut Vec<Option<NodeId>>,
    },
}

/// Ingests a single directory's listing into `tree` and `acc`.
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
        Ok(batch) => batch,
        Err(err @ (ScanError::Cancelled | ScanError::InvalidNode(_))) => return Err(err),
        Err(ScanError::AccessDenied { path }) => {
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
            acc.emit(ScanStreamEvent::Error {
                request_id: ctx.opts.request_id,
                kind: match err {
                    ScanError::NotFound { .. } => ScanErrorKind::NotFound,
                    ScanError::InvalidPath { .. } => ScanErrorKind::InvalidPath,
                    _ => ScanErrorKind::Io,
                },
                message: err.to_string(),
            });
            return Ok(());
        }
    };

    let check_vfs = ctx.opts.skip_virtual_fs && ctx.backend.may_have_virtual_children(parent_path);
    let stream_batch = ctx.opts.stream_batch_nodes && acc.events.is_some();
    let mut tok_cursor = 0usize;

    for (idx, entry) in batch.entries.iter().enumerate() {
        let name = batch.name(entry);
        let idx_u32 = idx as u32;

        // Advance token cursor past any matching entry index (O(1) since tokens are sorted by idx).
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
            let child_path = parent_path.join(name);
            if ctx.backend.is_virtual_fs_path(&child_path) {
                continue;
            }
            lazy_child_path = Some(child_path);
        }

        let (flags, alloc, logical) = acc.classify_entry(tree, entry);
        let child_id = tree
            .add_child(parent_id, name, flags, alloc, logical)
            .map_err(|_| ScanError::InvalidNode(parent_id.0))?;

        if entry.access_denied {
            acc.access_denied_count = acc.access_denied_count.saturating_add(1);
            let denied_path = lazy_child_path
                .take()
                .unwrap_or_else(|| parent_path.join(name));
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
                    if !should_skip_dir_descent(entry, ctx.root_dev_id, ctx.opts) {
                        let child_path = lazy_child_path
                            .take()
                            .unwrap_or_else(|| parent_path.join(name));
                        queue.push(child_id, child_path, entry.file_id, ctx.read_options.order);
                    }
                }
            }
        } else {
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

    acc.maybe_emit_progress(parent_path, false);
    Ok(())
}

/// Sequential directory traversal with filesystem-specific HDD ordering.
fn traverse_hdd(
    tree: &mut ScanTree,
    start_node: NodeId,
    start_path: PathBuf,
    ctx: &TraversalContext<'_>,
    acc: &mut SubtreeAccumulator<'_>,
) -> Result<(), ScanError> {
    let mut queue = HddQueue::default();
    queue.push(start_node, start_path, None, MetadataOrder::Native);

    while let Some((parent_id, parent_path)) = queue.pop() {
        if ctx.cancel.is_cancelled() {
            return Err(ScanError::Cancelled);
        }
        if ctx.cancel.is_partial_stop() {
            break;
        }

        let res = ctx
            .backend
            .read_dir_chunked(&parent_path, ctx.read_options, &mut |batch| {
                if ctx.cancel.is_stopping() {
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
            });
        if ctx.cancel.is_cancelled() {
            return Err(ScanError::Cancelled);
        }
        if ctx.cancel.is_partial_stop() {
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

/// Recursive work-stealing I/O worker running inside `scan_io_pool()`.
///
/// Uses tail-looping on the first child subdirectory (avoiding deep call stacks
/// and extra spawn overhead on linear directory chains) while spawning sibling
/// subdirectories into the work-stealing pool. Always sends the parent directory's
/// `ScannedDirMessage` before spawning children, making channel deadlock impossible.
#[allow(clippy::too_many_arguments)]
fn scan_dir_worker<'scope>(
    io_scope: &rayon::Scope<'scope>,
    mut dir_token: u32,
    mut path: PathBuf,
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
                    if should_skip_dir_descent(entry, ctx.root_dev_id, ctx.opts) {
                        continue;
                    }
                    let child_path = parent_path.join(batch.name(entry));
                    if has_vfs && ctx.backend.is_virtual_fs_path(&child_path) {
                        continue;
                    }
                    let sub_tok = next_token.fetch_add(1, Ordering::Relaxed);
                    child_dir_tokens.push((idx as u32, sub_tok));
                    subdirs.push((sub_tok, child_path));
                }
            }

            // The channel is FIFO. Publish the chunk defining a child's token
            // before any worker can send messages for that child.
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
                    scan_dir_worker(s, tok, child, ctx, has_vfs, next_token, net_throttle, tx);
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
        let last = ctx
            .backend
            .read_dir_chunked(&path, ctx.read_options, &mut |batch| {
                publish(path.clone(), Ok(batch))
            });
        if let Some(p) = permit {
            let had_net_err = matches!(last, Err(ScanError::Io { .. }));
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
    }
}

/// Parallel work-stealing traversal overlapping directory I/O and tree construction.
fn traverse_parallel_work_stealing(
    tree: &mut ScanTree,
    start_node: NodeId,
    start_path: PathBuf,
    ctx: &TraversalContext<'_>,
    acc: &mut SubtreeAccumulator<'_>,
) -> Result<(), ScanError> {
    let (result_tx, result_rx) = bounded::<ScannedDirMessage>(IO_RESULT_CHANNEL_CAPACITY);
    let next_token = AtomicU32::new(1);
    let has_vfs = ctx.opts.skip_virtual_fs && ctx.backend.has_virtual_fs_paths();
    let net_throttle = ScanScheduler::is_network_media(ctx.media_type)
        .then(NetworkThrottleController::default);

    let consume_result: Result<(), ScanError> = std::thread::scope(|thread_scope| {
        let next_token_ref = &next_token;
        let net_throttle_ref = net_throttle.as_ref();
        let pool = if ScanScheduler::is_network_media(ctx.media_type) {
            network_scan_io_pool()
        } else {
            scan_io_pool()
        };
        let producer = thread_scope.spawn(move || {
            pool.scope(|io_scope| {
                io_scope.spawn(move |s| {
                    scan_dir_worker(
                        s,
                        0,
                        start_path,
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
            if ctx.cancel.is_cancelled() {
                outcome = Err(ScanError::Cancelled);
                break;
            }
            if ctx.cancel.is_partial_stop() {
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
            if outcome.is_err() {
                break;
            }
        }

        // Drop receiver before joining producer so any blocked worker unblocks immediately
        // if we exited early due to cancellation.
        drop(result_rx);
        producer.join().expect("scanner I/O worker panicked");
        // Catch cancellation that raced with workers before they emitted any batch.
        if outcome.is_ok() && ctx.cancel.is_cancelled() {
            outcome = Err(ScanError::Cancelled);
        }
        outcome
    });

    consume_result?;
    acc.flush_batch();
    Ok(())
}

/// Traverses directories into `tree` starting at `start_node`.
///
/// Uses a continuous work-stealing I/O pool overlapped with streaming tree
/// construction on SSD/non-HDD media, and locality-aware sequential traversal on
/// rotational HDD media.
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

/// Scans `root` using `backend` and `probe`, returning the completed [`ScanTree`].
///
/// Emits optional [`ScanStreamEvent`] updates through `events` (throttled by
/// `opts.progress_interval`).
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

    let root_meta = backend.stat_root(root)?;
    if !root_meta.is_dir {
        return Err(ScanError::InvalidPath {
            path: root.to_path_buf(),
        });
    }
    let vol_stats = backend.volume_stats(root).unwrap_or_default();
    let media_type = probe.probe_media_type(root);

    let mut tree = ScanTree::new(root, opts.source_kind);
    tree.is_admin = opts.is_admin;

    let mut acc = SubtreeAccumulator::new(root_meta.dev_id, opts, events);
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

    let ctx = TraversalContext {
        root_dev_id: root_meta.dev_id,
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

    acc.maybe_emit_progress(root, true);
    let is_partial = cancel.is_partial_stop();
    tree.is_partial = is_partial;
    tree.volume_used_bytes = vol_stats.used_bytes;
    tree.volume_total_bytes = vol_stats.total_bytes;
    tree.recompute_aggregates();
    let hidden = if is_partial {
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
    })
}

/// Rescans a single directory node inside `tree` and recomputes ancestor aggregates
/// without re-scanning the entire volume.
///
/// Returns the number of access-denied directories encountered inside the rescanned subtree.
pub fn rescan_node(
    tree: &mut ScanTree,
    node_id: NodeId,
    backend: &dyn FsBackend,
    opts: &ScanOptions,
) -> Result<u32, ScanError> {
    if tree.node(node_id).is_none() {
        return Err(ScanError::InvalidNode(node_id.0));
    }

    let target_path = tree.full_path(node_id);
    let root_meta = backend.stat_root(&target_path)?;
    if !root_meta.is_dir {
        return Err(ScanError::InvalidPath { path: target_path });
    }
    let cancel = CancellationToken::new();
    let mut acc = SubtreeAccumulator::new(root_meta.dev_id, opts, None);

    // Clear existing children of `node_id` cleanly using `replace_children`.
    tree.replace_children(node_id, Vec::<NewNodeSpec>::new())
        .map_err(|_| ScanError::InvalidNode(node_id.0))?;

    if let Some(node) = tree.node_mut(node_id) {
        node.flags.remove(NodeFlags::RESTRICTED);
    }

    let ctx = TraversalContext {
        root_dev_id: root_meta.dev_id,
        read_options: DirReadOptions::default(),
        media_type: DriveMediaType::Unknown,
        backend,
        opts,
        cancel: &cancel,
    };
    traverse_into(tree, node_id, target_path.clone(), &ctx, &mut acc)?;

    tree.recompute_aggregates();
    if node_id == NodeId::ROOT {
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
            );
        }
        let remaining: Vec<_> = std::iter::from_fn(|| queue.pop().map(|(id, _)| id.0)).collect();
        assert_eq!(remaining, [3, 1, 85, 4]);
    }

    #[test]
    fn hdd_keeps_fifo_without_a_layout_or_complete_ids() {
        for order in [MetadataOrder::Native, MetadataOrder::Inode] {
            let mut queue = HddQueue::default();
            for id in [3, 1, 2] {
                let fid = (id != 2).then(|| FileIdentity::new(1, id.into()));
                queue.push(NodeId(id), PathBuf::new(), fid, order);
            }
            let ids: Vec<_> = std::iter::from_fn(|| queue.pop().map(|(id, _)| id.0)).collect();
            assert_eq!(ids, [3, 1, 2]);
        }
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

        // Regular dir whose read_dir returns AccessDenied dynamically (not pre-flagged on entry).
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

        // Virtual file directly under root is skipped cleanly.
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
    fn rescan_node_updates_only_target_subtree_and_root_aggregates() {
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

        // Root rescan also refreshes hidden space when enabled.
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

        // nlink == 0 simulates NtQueryDirectoryFile where FileId is available without nlink.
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

        // Deep chain (80 levels) testing tail-loop worker + out-of-order parent linking.
        let mut cur = root.clone();
        for depth in 0..80 {
            cur = fs.add_dir(&cur, format!("lvl_{depth:02}"));
            fs.add_file(&cur, "leaf.dat", 100, 100);
        }
        // Wide fan-out (24 branches x 4 subdirs x 3 files).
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

        // Every streamed BatchNodes item must reference an already-inserted parent index.
        let mut emitted_nodes = 1u32; // root is 0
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
        // Simulate a Samba/NAS share returning FileId == 0 with nlink == 0 (unknown) and nlink == 2.
        let zero_id = FileIdentity::new(7, 0);
        fs.add_hardlink(&root, "alpha.bin", 4096, 4096, zero_id, 0);
        fs.add_hardlink(&root, "beta.bin", 8192, 8192, zero_id, 0);
        fs.add_hardlink(&root, "gamma.bin", 2048, 2048, zero_id, 2);
        // A real non-zero FileId must still deduplicate properly.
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
        // 4096 + 8192 + 2048 (all preserved!) + 1024 (deduplicated real hardlink) = 15360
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
}
