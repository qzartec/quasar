use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use troy_model::path_norm::split_relative_path_segments;
use troy_model::{
    HiddenSpaceBreakdown, NodeFlags, NodeId, ScanProgress, ScanStreamEvent, ScanTree, SourceKind,
};

use crate::engine::{
    CancellationToken, FxHashMap, HardlinkTracker, ScanResult, PRIMARY_ALREADY_MARKED,
};
use crate::traits::{FileIdentity, ScanError, VolumeStats};

pub const DEFAULT_SOFT_NODE_CAP: usize = 2_000_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamScanEntry {
    pub relative_path: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub is_cloud_only: bool,
    pub is_restricted: bool,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub file_id: Option<FileIdentity>,
    pub nlink: u32,
    pub owner: Option<String>,
}

impl StreamScanEntry {
    #[must_use]
    pub fn file(relative_path: impl Into<String>, allocated_bytes: u64, logical_bytes: u64) -> Self {
        Self {
            relative_path: relative_path.into(),
            is_dir: false,
            is_symlink: false,
            is_cloud_only: false,
            is_restricted: false,
            allocated_bytes,
            logical_bytes,
            file_id: None,
            nlink: 1,
            owner: None,
        }
    }

    #[must_use]
    pub fn dir(relative_path: impl Into<String>) -> Self {
        Self {
            relative_path: relative_path.into(),
            is_dir: true,
            is_symlink: false,
            is_cloud_only: false,
            is_restricted: false,
            allocated_bytes: 0,
            logical_bytes: 0,
            file_id: None,
            nlink: 1,
            owner: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StreamScanMetadata {
    pub protocol_mode: String,
    pub volume_stats: Option<VolumeStats>,
    pub is_admin: bool,
    pub logical_size_only: bool,
}

#[derive(Debug, Clone)]
pub struct StreamScanConfig {
    pub request_id: u64,
    pub root_path: PathBuf,
    pub source_kind: SourceKind,
    pub soft_node_cap: usize,
    pub tail_label: String,
    pub progress_interval: Duration,
    pub snapshot_interval: Duration,
}

impl Default for StreamScanConfig {
    fn default() -> Self {
        Self {
            request_id: 1,
            root_path: PathBuf::from("/"),
            source_kind: SourceKind::CloudRemote,
            soft_node_cap: DEFAULT_SOFT_NODE_CAP,
            tail_label: "(other small files)".to_string(),
            progress_interval: Duration::from_millis(33),
            snapshot_interval: Duration::from_millis(250),
        }
    }
}

pub trait ScanSink: Send {
    fn set_metadata(&mut self, meta: StreamScanMetadata);

    fn push_entry(&mut self, entry: StreamScanEntry) -> Result<(), ScanError>;

    fn push_batch(&mut self, entries: &[StreamScanEntry]) -> Result<(), ScanError> {
        for entry in entries {
            self.push_entry(entry.clone())?;
        }
        Ok(())
    }

    fn report_access_denied(&mut self, path: PathBuf);

    fn report_current_path(&mut self, path: &str);

    fn is_cancelled(&self) -> bool;

    fn is_partial_stop(&self) -> bool;

    fn is_stopping(&self) -> bool {
        self.is_cancelled() || self.is_partial_stop()
    }

    fn node_count(&self) -> usize;

    fn node_cap_reached(&self) -> bool;
}

pub trait ScanDriver: Send + Sync {
    fn driver_name(&self) -> &str;

    fn scan_stream(
        &self,
        root: &Path,
        cancel: &CancellationToken,
        sink: &mut dyn ScanSink,
    ) -> Result<(), ScanError>;
}

pub type LiveSnapshotCallback<'a> = &'a mut (dyn FnMut(&ScanTree) + Send);

pub struct TreeStreamSink<'a> {
    config: StreamScanConfig,
    tree: ScanTree,
    dir_index: FxHashMap<String, NodeId>,
    tail_nodes: FxHashMap<NodeId, NodeId>,
    hardlinks: HardlinkTracker,
    cancel: &'a CancellationToken,
    events: Option<&'a Sender<ScanStreamEvent>>,
    on_live_snapshot: Option<LiveSnapshotCallback<'a>>,
    volume_stats: VolumeStats,
    protocol_mode: Option<String>,
    started_emitted: bool,
    receiver_closed: bool,
    access_denied_count: u32,
    scanned_files: u64,
    scanned_dirs: u64,
    allocated_bytes: u64,
    logical_bytes: u64,
    current_path: String,
    started_at: Instant,
    last_progress: Instant,
    last_snapshot: Instant,
}

impl<'a> TreeStreamSink<'a> {
    #[must_use]
    pub fn new(
        config: StreamScanConfig,
        cancel: &'a CancellationToken,
        events: Option<&'a Sender<ScanStreamEvent>>,
        on_live_snapshot: Option<LiveSnapshotCallback<'a>>,
    ) -> Self {
        let now = Instant::now();
        let tree = ScanTree::new(&config.root_path, config.source_kind);
        let mut dir_index = FxHashMap::default();
        dir_index.insert(String::new(), NodeId::ROOT);
        let hardlinks = HardlinkTracker::with_cap(None, config.soft_node_cap);
        Self {
            config,
            tree,
            dir_index,
            tail_nodes: FxHashMap::default(),
            hardlinks,
            cancel,
            events,
            on_live_snapshot,
            volume_stats: VolumeStats::default(),
            protocol_mode: None,
            started_emitted: false,
            receiver_closed: false,
            access_denied_count: 0,
            scanned_files: 0,
            scanned_dirs: 0,
            allocated_bytes: 0,
            logical_bytes: 0,
            current_path: String::new(),
            started_at: now,
            last_progress: now,
            last_snapshot: now,
        }
    }

    fn emit(&mut self, ev: ScanStreamEvent) {
        if self.receiver_closed {
            return;
        }
        if let Some(tx) = self.events {
            if tx.send(ev).is_err() {
                self.receiver_closed = true;
                self.cancel.cancel();
            }
        }
    }

    fn ensure_started_emitted(&mut self) {
        if self.started_emitted {
            return;
        }
        self.started_emitted = true;
        self.emit(ScanStreamEvent::Started {
            request_id: self.config.request_id,
            root_path: self.config.root_path.clone(),
            is_admin: self.tree.is_admin,
        });
    }

    fn maybe_emit_progress(&mut self, force: bool) {
        let now = Instant::now();
        if self.events.is_some()
            && !self.receiver_closed
            && (force || now.duration_since(self.last_progress) >= self.config.progress_interval)
        {
            self.ensure_started_emitted();
            self.last_progress = now;
            let secs = self.started_at.elapsed().as_secs_f64().max(1e-6);
            self.emit(ScanStreamEvent::Progress {
                request_id: self.config.request_id,
                progress: ScanProgress {
                    scanned_files: self.scanned_files,
                    scanned_dirs: self.scanned_dirs,
                    allocated_bytes: self.allocated_bytes,
                    logical_bytes: self.logical_bytes,
                    files_per_sec: self.scanned_files as f64 / secs,
                    current_path: self.current_path.clone(),
                    restricted_count: u64::from(self.access_denied_count),
                    protocol_mode: self.protocol_mode.clone(),
                    node_cap_reached: self.tree.node_cap_reached,
                },
            });
        }
        if let Some(cb) = self.on_live_snapshot.as_mut() {
            if force || now.duration_since(self.last_snapshot) >= self.config.snapshot_interval {
                self.last_snapshot = now;
                self.tree.recompute_aggregates();
                cb(&self.tree);
            }
        }
    }

    fn split_relative_segments(&self, raw: &str) -> Vec<String> {
        split_relative_path_segments(raw, self.tree.uses_posix_separators())
    }

    fn resolve_or_create_dir(&mut self, segments: &[String], allow_create: bool) -> NodeId {
        if segments.is_empty() {
            return NodeId::ROOT;
        }
        let mut key = String::new();
        let mut parent = NodeId::ROOT;
        for seg in segments {
            if !key.is_empty() {
                key.push('/');
            }
            key.push_str(seg);
            if let Some(&existing) = self.dir_index.get(&key) {
                parent = existing;
                continue;
            }
            if !allow_create || self.tree.len() >= self.config.soft_node_cap {
                self.tree.node_cap_reached = true;
                return parent;
            }
            match self.tree.add_child(parent, seg, NodeFlags::DIR, 0, 0) {
                Ok(cid) => {
                    self.scanned_dirs = self.scanned_dirs.saturating_add(1);
                    self.dir_index.insert(key.clone(), cid);
                    parent = cid;
                }
                Err(_) => return parent,
            }
        }
        parent
    }

    fn fold_file_into_parent_tail(
        &mut self,
        parent: NodeId,
        alloc: u64,
        logical: u64,
        owner: Option<&str>,
    ) {
        self.tree.node_cap_reached = true;
        let tail_id = if let Some(&existing) = self.tail_nodes.get(&parent) {
            existing
        } else {
            let tail_flags = NodeFlags::from_bits_truncate(
                NodeFlags::FILE.bits() | NodeFlags::AGGREGATED_TAIL.bits(),
            );
            let label = self.config.tail_label.clone();
            match self.tree.add_child(parent, &label, tail_flags, 0, 0) {
                Ok(tid) => {
                    if let Some(node) = self.tree.node_mut(tid) {
                        node.file_count = 0;
                    }
                    self.tail_nodes.insert(parent, tid);
                    tid
                }
                Err(_) => return,
            }
        };
        let _ = self
            .tree
            .fold_into_tail_node_with_owner(tail_id, alloc, logical, 1, owner);
    }

    fn classify_stream_entry(
        &mut self,
        entry: &StreamScanEntry,
        materialize_node: bool,
    ) -> (NodeFlags, u64, u64, Option<(u64, Option<NodeId>)>) {
        let mut flags = if entry.is_dir {
            NodeFlags::DIR
        } else {
            NodeFlags::FILE
        };
        if entry.is_symlink {
            flags.insert(NodeFlags::SYMLINK);
        }
        if entry.is_restricted {
            flags.insert(NodeFlags::RESTRICTED);
        }
        if entry.is_cloud_only {
            flags.insert(NodeFlags::CLOUD_ONLY);
            return (flags, 0, entry.logical_bytes, None);
        }
        if !entry.is_dir && entry.nlink != 1 {
            if let Some(fid) = entry.file_id.filter(|f| f.is_valid_for_hardlink_dedup()) {
                let next_node_id = if materialize_node {
                    u32::try_from(self.tree.len())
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
                        if let Some(node) = self.tree.node_mut(prev) {
                            node.flags.insert(NodeFlags::HARDLINK_PRIMARY);
                        }
                        self.tree.register_hardlink(group_id, prev);
                    }
                    flags.insert(NodeFlags::HARDLINK_SECONDARY);
                    return (flags, 0, entry.logical_bytes, Some((group_id, None)));
                }
                if entry.nlink > 1 {
                    flags.insert(NodeFlags::HARDLINK_PRIMARY);
                    return (
                        flags,
                        entry.allocated_bytes,
                        entry.logical_bytes,
                        Some((group_id, next_node_id)),
                    );
                }
            }
        }
        (flags, entry.allocated_bytes, entry.logical_bytes, None)
    }

    #[must_use]
    pub fn finish(mut self, partial: bool) -> ScanResult {
        self.ensure_started_emitted();
        self.tree.is_partial = partial;
        self.tree.protocol_badge = self.protocol_mode.clone();
        self.tree.volume_used_bytes = self.volume_stats.used_bytes;
        self.tree.volume_total_bytes = self.volume_stats.total_bytes;
        self.tree.recompute_aggregates();

        let hidden = if !partial && self.volume_stats.used_bytes > 0 {
            let computed = HiddenSpaceBreakdown::compute(
                self.volume_stats.used_bytes,
                self.tree.scanned_unique_bytes,
                self.volume_stats.purgeable_bytes,
                self.volume_stats.other_volumes_bytes,
            );
            self.tree.hidden_space = computed;
            computed
        } else {
            HiddenSpaceBreakdown::default()
        };

        self.maybe_emit_progress(true);

        let total_allocated = self
            .tree
            .node(NodeId::ROOT)
            .map_or(self.tree.scanned_unique_bytes, |n| n.allocated_bytes);
        self.emit(ScanStreamEvent::Completed {
            request_id: self.config.request_id,
            total_files: self.scanned_files,
            total_dirs: self.scanned_dirs,
            total_allocated_bytes: total_allocated,
            volume_used_bytes: self.volume_stats.used_bytes,
            volume_total_bytes: self.volume_stats.total_bytes,
            hidden_space: hidden,
        });

        ScanResult {
            tree: self.tree,
            access_denied_count: self.access_denied_count,
            scanned_files: self.scanned_files,
            scanned_dirs: self.scanned_dirs,
            is_partial: partial,
            diagnostics: Vec::new(),
        }
    }
}

impl ScanSink for TreeStreamSink<'_> {
    fn set_metadata(&mut self, meta: StreamScanMetadata) {
        if !meta.protocol_mode.is_empty() {
            self.protocol_mode = Some(meta.protocol_mode.clone());
            self.tree.protocol_badge = Some(meta.protocol_mode);
        }
        if let Some(stats) = meta.volume_stats {
            self.volume_stats = stats;
        }
        self.tree.is_admin = meta.is_admin;
        self.ensure_started_emitted();
    }

    fn push_entry(&mut self, entry: StreamScanEntry) -> Result<(), ScanError> {
        if self.cancel.is_stopping() || self.receiver_closed {
            return Err(ScanError::Cancelled);
        }
        self.ensure_started_emitted();

        let segments = self.split_relative_segments(&entry.relative_path);
        if segments.is_empty() {
            if entry.is_restricted {
                if let Some(root) = self.tree.node_mut(NodeId::ROOT) {
                    root.flags.insert(NodeFlags::RESTRICTED);
                }
            }
            return Ok(());
        }

        self.current_path.clear();
        self.current_path.push_str(&entry.relative_path);

        if entry.is_dir {
            let under_cap = self.tree.len() < self.config.soft_node_cap;
            let dir_id = self.resolve_or_create_dir(&segments, under_cap);
            if entry.is_restricted {
                self.access_denied_count = self.access_denied_count.saturating_add(1);
                if let Some(node) = self.tree.node_mut(dir_id) {
                    node.flags.insert(NodeFlags::RESTRICTED);
                }
            }
            self.maybe_emit_progress(false);
            return Ok(());
        }

        let (parent_segs, file_name) = (&segments[..segments.len() - 1], &segments[segments.len() - 1]);
        let under_cap = self.tree.len() < self.config.soft_node_cap;
        let parent_id = self.resolve_or_create_dir(parent_segs, under_cap);
        let will_fold = self.tree.len() >= self.config.soft_node_cap;
        let (flags, alloc, logical, hardlink_info) =
            self.classify_stream_entry(&entry, !will_fold);

        if will_fold {
            self.fold_file_into_parent_tail(
                parent_id,
                alloc,
                logical,
                entry.owner.as_deref().filter(|s| !s.is_empty()),
            );
        } else {
            let child_id = self
                .tree
                .add_child(parent_id, file_name, flags, alloc, logical)
                .map_err(|_| ScanError::CapacityExceeded)?;
            if let Some((group_id, _)) = hardlink_info {
                self.tree.register_hardlink(group_id, child_id);
            }
            if let Some(ref owner) = entry.owner {
                if !owner.is_empty() {
                    self.tree.set_node_owner(child_id, owner);
                }
            }
        }

        if entry.is_restricted {
            self.access_denied_count = self.access_denied_count.saturating_add(1);
        }
        self.scanned_files = self.scanned_files.saturating_add(1);
        self.allocated_bytes = self.allocated_bytes.saturating_add(alloc);
        self.logical_bytes = self.logical_bytes.saturating_add(logical);
        self.maybe_emit_progress(false);
        Ok(())
    }

    fn report_access_denied(&mut self, path: PathBuf) {
        self.ensure_started_emitted();
        self.access_denied_count = self.access_denied_count.saturating_add(1);
        self.emit(ScanStreamEvent::AccessDenied {
            request_id: self.config.request_id,
            path,
        });
    }

    fn report_current_path(&mut self, path: &str) {
        self.current_path.clear();
        self.current_path.push_str(path);
        self.maybe_emit_progress(false);
    }

    fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled() || self.receiver_closed
    }

    fn is_partial_stop(&self) -> bool {
        self.cancel.is_partial_stop()
    }

    fn node_count(&self) -> usize {
        self.tree.len()
    }

    fn node_cap_reached(&self) -> bool {
        self.tree.node_cap_reached
    }
}

pub fn run_scan_driver<'a>(
    driver: &dyn ScanDriver,
    config: StreamScanConfig,
    cancel: &'a CancellationToken,
    events: Option<&'a Sender<ScanStreamEvent>>,
    on_live_snapshot: Option<LiveSnapshotCallback<'a>>,
) -> Result<ScanResult, ScanError> {
    if cancel.is_cancelled() {
        if let Some(tx) = events {
            let _ = tx.send(ScanStreamEvent::Cancelled {
                request_id: config.request_id,
            });
        }
        return Err(ScanError::Cancelled);
    }

    let root = config.root_path.clone();
    let req_id = config.request_id;
    let mut sink = TreeStreamSink::new(config, cancel, events, on_live_snapshot);
    sink.protocol_mode = Some(driver.driver_name().to_string());

    match driver.scan_stream(&root, cancel, &mut sink) {
        Ok(()) => Ok(sink.finish(cancel.is_partial_stop())),
        Err(ScanError::Cancelled) if cancel.is_partial_stop() && !cancel.is_cancelled() => {
            Ok(sink.finish(true))
        }
        Err(ScanError::Cancelled) => {
            sink.emit(ScanStreamEvent::Cancelled { request_id: req_id });
            Err(ScanError::Cancelled)
        }
        Err(err) => {
            sink.emit(ScanStreamEvent::Error {
                request_id: req_id,
                kind: match err {
                    ScanError::AccessDenied { .. } => troy_model::ScanErrorKind::AccessDenied,
                    ScanError::NotFound { .. } => troy_model::ScanErrorKind::NotFound,
                    ScanError::InvalidPath { .. } => troy_model::ScanErrorKind::InvalidPath,
                    ScanError::DeviceDisconnected { .. } => {
                        troy_model::ScanErrorKind::DeviceDisconnected
                    }
                    ScanError::CapacityExceeded => troy_model::ScanErrorKind::CapacityCapReached,
                    _ => troy_model::ScanErrorKind::Io,
                },
                message: err.to_string(),
            });
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use crossbeam_channel::unbounded;

    use super::*;

    struct MockStreamDriver {
        name: &'static str,
        entries: Vec<StreamScanEntry>,
        partial_after: Option<usize>,
        fail_after: Option<usize>,
        is_admin: bool,
    }

    impl ScanDriver for MockStreamDriver {
        fn driver_name(&self) -> &str {
            self.name
        }

        fn scan_stream(
            &self,
            _root: &Path,
            cancel: &CancellationToken,
            sink: &mut dyn ScanSink,
        ) -> Result<(), ScanError> {
            sink.set_metadata(StreamScanMetadata {
                protocol_mode: self.name.to_string(),
                volume_stats: Some(VolumeStats {
                    total_bytes: 1_000_000,
                    free_bytes: 500_000,
                    used_bytes: 500_000,
                    ..VolumeStats::default()
                }),
                is_admin: self.is_admin,
                logical_size_only: true,
            });
            sink.report_current_path("init");
            sink.report_access_denied(PathBuf::from("/restricted"));
            for (idx, entry) in self.entries.iter().enumerate() {
                if self.partial_after == Some(idx) {
                    cancel.stop_and_show_partial();
                }
                if self.fail_after == Some(idx) {
                    return Err(ScanError::Io {
                        path: PathBuf::from("/remote"),
                        message: "connection reset".to_string(),
                    });
                }
                sink.push_batch(std::slice::from_ref(entry))?;
            }
            Ok(())
        }
    }

    #[test]
    fn stream_driver_synthesizes_virtual_dirs_records_owners_and_fixes_hardlink_primary_on_file() {
        let mut f1 = StreamScanEntry::file("logs/2026/a.log", 1000, 1000);
        f1.owner = Some("www-data".to_string());
        f1.file_id = Some(FileIdentity::new(1, 0));
        f1.nlink = 0;

        let mut f2 = StreamScanEntry::file("logs/2026/b.log", 2000, 2000);
        f2.owner = Some("root".to_string());
        f2.file_id = Some(FileIdentity::new(1, 0));
        f2.nlink = 0;

        let mut hl1 = StreamScanEntry::file("new_dir/hl1.bin", 4096, 4096);
        hl1.file_id = Some(FileIdentity::new(1, 42));
        hl1.nlink = 0;
        let mut hl2 = StreamScanEntry::file("other_dir/hl2.bin", 4096, 4096);
        hl2.file_id = Some(FileIdentity::new(1, 42));
        hl2.nlink = 0;

        let mut cloud = StreamScanEntry::file("archive/glacier.tar", 50_000, 50_000);
        cloud.is_cloud_only = true;

        let mut restricted_dir = StreamScanEntry::dir("secret");
        restricted_dir.is_restricted = true;

        let driver = MockStreamDriver {
            name: "SSH-exec",
            entries: vec![
                StreamScanEntry::dir(""),
                f1,
                f2,
                hl1,
                hl2,
                cloud,
                restricted_dir,
            ],
            partial_after: None,
            fail_after: None,
            is_admin: true,
        };

        let (tx, rx) = unbounded();
        let cancel = CancellationToken::new();
        let mut snapshots = 0usize;
        let mut snap_cb = |_tree: &ScanTree| {
            snapshots += 1;
        };
        let cfg = StreamScanConfig {
            root_path: PathBuf::from("/var"),
            progress_interval: Duration::ZERO,
            snapshot_interval: Duration::ZERO,
            ..StreamScanConfig::default()
        };

        let res = run_scan_driver(&driver, cfg, &cancel, Some(&tx), Some(&mut snap_cb)).unwrap();
        assert!(!res.is_partial);
        assert!(!res.tree.node_cap_reached);
        assert_eq!(res.tree.protocol_badge.as_deref(), Some("SSH-exec"));
        assert_eq!(res.tree.scanned_unique_bytes, 7096);
        assert_eq!(res.scanned_files, 5);
        assert_eq!(res.tree.owners().len(), 2);
        assert!(snapshots >= 1);
        assert!(res.access_denied_count >= 2);
        assert_eq!(res.tree.hidden_space.still_hidden_bytes, 500_000 - 7096);

        for idx in 1..res.tree.len() {
            let nid = NodeId(idx as u32);
            let node = res.tree.node(nid).unwrap();
            if node.flags.is_dir() {
                assert!(
                    !node.flags.is_hardlink_primary(),
                    "directory {} must not receive HARDLINK_PRIMARY",
                    res.tree.name(nid)
                );
            }
            if res.tree.name(nid) == "hl1.bin" {
                assert!(node.flags.is_hardlink_primary());
            }
            if res.tree.name(nid) == "hl2.bin" {
                assert!(node.flags.is_hardlink_secondary());
            }
        }

        let events: Vec<_> = rx.try_iter().collect();
        assert!(events
            .iter()
            .any(|e| matches!(e, ScanStreamEvent::Started { is_admin: true, .. })));
        assert!(events.iter().any(|e| matches!(
            e,
            ScanStreamEvent::Completed { hidden_space, .. } if hidden_space.total() > 0
        )));
    }

    #[test]
    fn stream_driver_exits_early_when_receiver_is_dropped() {
        let entries: Vec<_> = (0..100)
            .map(|i| StreamScanEntry::file(format!("dir/f{i}.bin"), 500, 500))
            .collect();
        let driver = MockStreamDriver {
            name: "SFTP",
            entries,
            partial_after: None,
            fail_after: None,
            is_admin: false,
        };
        let (tx, rx) = unbounded();
        drop(rx);
        let cancel = CancellationToken::new();
        let err = run_scan_driver(
            &driver,
            StreamScanConfig::default(),
            &cancel,
            Some(&tx),
            None,
        )
        .unwrap_err();
        assert_eq!(err, ScanError::Cancelled);
        assert!(cancel.is_cancelled());
    }

    #[test]
    fn soft_node_cap_folds_tail_with_exact_byte_and_file_accounting() {
        let mut entries = Vec::new();
        for i in 0..40u64 {
            let folder = if i < 20 { "alpha" } else { "beta/deep" };
            entries.push(StreamScanEntry::file(
                format!("{folder}/file_{i:03}.txt"),
                100 + i,
                90 + i,
            ));
        }
        let expected_alloc: u64 = (0..40u64).map(|i| 100 + i).sum();
        let expected_logical: u64 = (0..40u64).map(|i| 90 + i).sum();

        let driver = MockStreamDriver {
            name: "S3-parallel",
            entries,
            partial_after: None,
            fail_after: None,
            is_admin: false,
        };
        let cfg = StreamScanConfig {
            root_path: PathBuf::from("s3://my-bucket"),
            soft_node_cap: 12,
            tail_label: "(other small files)".to_string(),
            ..StreamScanConfig::default()
        };
        let cancel = CancellationToken::new();
        let res = run_scan_driver(&driver, cfg, &cancel, None, None).unwrap();

        assert!(res.tree.node_cap_reached);
        assert!(res.tree.len() <= 20, "tree len was {}", res.tree.len());
        assert_eq!(res.tree.scanned_unique_bytes, expected_alloc);
        assert_eq!(res.tree.node(NodeId::ROOT).unwrap().allocated_bytes, expected_alloc);
        assert_eq!(res.tree.node(NodeId::ROOT).unwrap().logical_bytes, expected_logical);
        assert_eq!(res.tree.node(NodeId::ROOT).unwrap().file_count, 40);
        assert!(res.tree.aggregated_tail_files > 0);
        assert!(res.tree.aggregated_tail_bytes > 0);
    }

    #[test]
    fn partial_stop_hard_cancel_and_error_paths_work_cleanly() {
        let entries: Vec<_> = (0..10)
            .map(|i| StreamScanEntry::file(format!("dir/f{i}.bin"), 500, 500))
            .collect();

        let partial_driver = MockStreamDriver {
            name: "SFTP",
            entries: entries.clone(),
            partial_after: Some(4),
            fail_after: None,
            is_admin: false,
        };
        let cancel = CancellationToken::new();
        let res = run_scan_driver(
            &partial_driver,
            StreamScanConfig::default(),
            &cancel,
            None,
            None,
        )
        .unwrap();
        assert!(res.is_partial);
        assert!(res.tree.is_partial);
        assert_eq!(res.scanned_files, 4);
        assert_eq!(res.tree.scanned_unique_bytes, 2000);

        let hard_cancel = CancellationToken::new();
        hard_cancel.cancel();
        let (tx, rx) = unbounded();
        let err = run_scan_driver(
            &partial_driver,
            StreamScanConfig::default(),
            &hard_cancel,
            Some(&tx),
            None,
        )
        .unwrap_err();
        assert_eq!(err, ScanError::Cancelled);
        assert!(rx.try_iter().any(|e| matches!(e, ScanStreamEvent::Cancelled { .. })));

        let err_driver = MockStreamDriver {
            name: "FTP-MLSD",
            entries,
            partial_after: None,
            fail_after: Some(2),
            is_admin: false,
        };
        let err = run_scan_driver(
            &err_driver,
            StreamScanConfig::default(),
            &CancellationToken::new(),
            Some(&tx),
            None,
        )
        .unwrap_err();
        assert!(matches!(err, ScanError::Io { .. }));
        assert!(rx.try_iter().any(|e| matches!(e, ScanStreamEvent::Error { .. })));

        let cancel = CancellationToken::new();
        let mut sink = TreeStreamSink::new(StreamScanConfig::default(), &cancel, None, None);
        assert!(!sink.is_cancelled());
        assert!(!sink.is_partial_stop());
        assert!(!sink.is_stopping());
        assert_eq!(sink.node_count(), 1);
        assert!(!sink.node_cap_reached());
        let mut root_restricted = StreamScanEntry::dir("");
        root_restricted.is_restricted = true;
        sink.push_entry(root_restricted).unwrap();
        let mut sym = StreamScanEntry::file("a/link", 0, 0);
        sym.is_symlink = true;
        sym.is_restricted = true;
        sink.push_entry(sym).unwrap();
        assert!(sink.node_count() >= 3);

        struct ErrorKindDriver(ScanError);
        impl ScanDriver for ErrorKindDriver {
            fn driver_name(&self) -> &str {
                "err"
            }
            fn scan_stream(
                &self,
                _root: &Path,
                _cancel: &CancellationToken,
                _sink: &mut dyn ScanSink,
            ) -> Result<(), ScanError> {
                Err(self.0.clone())
            }
        }
        for sample_err in [
            ScanError::AccessDenied {
                path: PathBuf::from("/a"),
            },
            ScanError::NotFound {
                path: PathBuf::from("/b"),
            },
            ScanError::InvalidPath {
                path: PathBuf::from("/c"),
            },
            ScanError::DeviceDisconnected {
                path: PathBuf::from("/d"),
                message: "gone".to_string(),
            },
            ScanError::CapacityExceeded,
        ] {
            let d = ErrorKindDriver(sample_err);
            assert!(run_scan_driver(
                &d,
                StreamScanConfig::default(),
                &CancellationToken::new(),
                Some(&tx),
                None
            )
            .is_err());
        }
    }
}
