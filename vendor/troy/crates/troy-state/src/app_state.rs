use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use troy_model::{
    format_size, CollectorRejectReason, DiskInfo, MotionPreset, NewNodeSpec, NodeFlags, NodeId,
    Rgba8, RichError, ScanStreamEvent, ScanTree, SizeUnit, ThemeMode,
};
use troy_platform::{
    DeleteBatchReport, DeleteMode, DeletionService, MotionPreferencesProvider, PreviewContent,
    PreviewProvider, SystemPathsPolicy, TrashProvider, VolumeMonitor,
};
use troy_sunburst::Point2;

use crate::clock::{AnimationClock, RepaintSchedule};
use crate::collector::{
    canonical_lock_path, paths_equal_with_style, resolve_node_in_tree, CollectorState,
};
use crate::screen::{
    ActiveScanSession, BreadcrumbSegment, OperationFailureItem, OperationFailureReport,
    ToastMessage, UiStateKind,
};
use crate::shortcuts::ShortcutAction;

pub const SIDEBAR_SMALLER_RATIO: f64 = 0.005;

pub const SIDEBAR_SMALLER_MIN_COUNT: usize = 3;

const POST_DELETE_DT_CLAMP_SECS: f32 = 0.1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TickOutcome {
    pub schedule: RepaintSchedule,
    pub delete_countdown_fired: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SidebarMarker {
    Folder,
    File,
    HardLinkPrimary,
    HardLinkSecondary,
    Symlink,
    HiddenSpace,
    Restricted,
    SmallerObjectsGroup,
}

impl SidebarMarker {
    #[must_use]
    pub const fn from_flags(flags: NodeFlags) -> Self {
        if flags.is_hidden_space() {
            Self::HiddenSpace
        } else if flags.is_restricted() {
            Self::Restricted
        } else if flags.is_symlink() || flags.is_reparse() {
            Self::Symlink
        } else if flags.is_hardlink_secondary() {
            Self::HardLinkSecondary
        } else if flags.is_hardlink_primary() {
            Self::HardLinkPrimary
        } else if flags.is_dir() {
            Self::Folder
        } else {
            Self::File
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SidebarItem {
    pub node_id: Option<NodeId>,
    pub name: String,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub fraction_of_root: f32,
    pub flags: NodeFlags,
    pub marker: SidebarMarker,
    pub is_smaller_group: bool,
    pub smaller_count: usize,
    pub is_staged: bool,
    pub is_hovered: bool,
    pub is_selected: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutEffect {
    None,
    Handled,
    NeedsQuickPreview,
    NeedsReveal,
    NeedsStageSelected,
    NeedsRescanCurrent,
    NeedsRescanAll,
}

pub struct AppState {
    pub volumes: Vec<DiskInfo>,
    pub starred_folders: Vec<PathBuf>,
    pub active_scans: Vec<ActiveScanSession>,
    pub tree: Option<ScanTree>,
    pub tree_revision: u64,
    pub current_root: NodeId,
    pub history_back: Vec<NodeId>,
    pub history_forward: Vec<NodeId>,
    pub hovered_node: Option<NodeId>,
    pub selected_node: Option<NodeId>,
    pub smaller_objects_parent: Option<NodeId>,
    pub collector: CollectorState,
    pub preview: Option<PreviewContent>,
    pub theme_mode: ThemeMode,
    pub size_unit: SizeUnit,
    pub alt_purgeable_held: bool,
    pub clock: AnimationClock,
    pub toast: Option<ToastMessage>,
    pub error_toast: Option<ToastMessage>,
    pub last_error: Option<String>,
    pub last_rich_error: Option<RichError>,
    pub failure_history: Vec<OperationFailureReport>,
    pub pending_subtree_rescans: Vec<PathBuf>,
    pub selected_owners: BTreeSet<u16>,
    pub filtered_bytes: Option<Vec<u64>>,
    pub owner_totals: Vec<(u16, String, u64)>,
    pub owner_indexing: bool,

    blossom_active_flag: bool,
    deleting_in_progress: bool,
    post_delete_refresh_remaining_sec: f32,
    next_scan_id: u64,
    next_failure_report_id: u64,
}

impl Default for AppState {
    fn default() -> Self {
        Self::new(MotionPreset::FullMotion)
    }
}

impl AppState {
    #[must_use]
    pub fn new(preset: MotionPreset) -> Self {
        Self {
            volumes: Vec::new(),
            starred_folders: Vec::new(),
            active_scans: Vec::new(),
            tree: None,
            tree_revision: 0,
            current_root: NodeId::ROOT,
            history_back: Vec::new(),
            history_forward: Vec::new(),
            hovered_node: None,
            selected_node: None,
            smaller_objects_parent: None,
            collector: CollectorState::new(),
            preview: None,
            theme_mode: ThemeMode::System,
            size_unit: SizeUnit::Si,
            alt_purgeable_held: false,
            clock: AnimationClock::new(preset),
            toast: None,
            error_toast: None,
            last_error: None,
            last_rich_error: None,
            failure_history: Vec::new(),
            pending_subtree_rescans: Vec::new(),
            selected_owners: BTreeSet::new(),
            filtered_bytes: None,
            owner_totals: Vec::new(),
            owner_indexing: false,
            blossom_active_flag: false,
            deleting_in_progress: false,
            post_delete_refresh_remaining_sec: 0.0,
            next_scan_id: 1,
            next_failure_report_id: 1,
        }
    }

    pub fn sync_motion_preferences(&mut self, provider: &dyn MotionPreferencesProvider) {
        self.clock.set_preset(provider.detect_preset());
    }

    #[must_use]
    pub fn active_ui_state(&self) -> UiStateKind {
        if self.last_error.is_some() {
            return UiStateKind::ErrorBanner;
        }
        if self.deleting_in_progress {
            return UiStateKind::DeletingInProgress;
        }
        if self.collector.is_countdown_active() {
            return UiStateKind::DeletingCountdown;
        }
        if self.collector.delete_cancelled_flash() {
            return UiStateKind::DeleteCancelled;
        }
        if self.post_delete_refresh_remaining_sec > 0.0 {
            return UiStateKind::PostDeleteRefresh;
        }
        if self.preview.is_some() {
            return UiStateKind::QuickPreviewOpen;
        }
        if self.collector.last_rejected_reason().is_some() {
            return UiStateKind::CollectorRejectedDrop;
        }
        if self.collector.is_expanded() {
            return UiStateKind::CollectorExpanded;
        }
        if !self.collector.is_empty() {
            return UiStateKind::CollectorStaged;
        }
        if !self.active_scans.is_empty() {
            return UiStateKind::Scanning;
        }
        if let Some(tree) = &self.tree {
            if self.blossom_active_flag {
                return UiStateKind::BlossomTransition;
            }
            if self.smaller_objects_parent == Some(self.current_root) {
                return UiStateKind::SmallerObjectsExpanded;
            }
            if let Some(node) = tree.node(self.current_root) {
                if node.flags.is_hidden_space() {
                    return UiStateKind::HiddenSpaceView;
                }
                if node.flags.is_restricted() {
                    return UiStateKind::PermissionDeniedRestricted;
                }
                if node.flags.is_dir()
                    && node.allocated_bytes == 0
                    && tree.children(self.current_root).next().is_none()
                {
                    return UiStateKind::EmptyFolder;
                }
            }
            if tree.is_admin {
                return UiStateKind::DiskMapAdmin;
            }
            return UiStateKind::DiskMapNormal;
        }
        UiStateKind::OverviewIdle
    }

    pub fn refresh_volumes(&mut self, monitor: &dyn VolumeMonitor) {
        self.volumes = monitor.list_volumes();
    }

    pub fn star_folder(&mut self, path: PathBuf) {
        if !self.starred_folders.contains(&path) {
            self.starred_folders.push(path);
        }
    }

    pub fn unstar_folder(&mut self, path: &PathBuf) -> bool {
        let before = self.starred_folders.len();
        self.starred_folders.retain(|p| p != path);
        self.starred_folders.len() != before
    }

    pub fn start_scan(
        &mut self,
        target_path: impl Into<PathBuf>,
        label: impl Into<String>,
        is_admin: bool,
        started_at_sec: f64,
        is_hdd_queued: bool,
    ) -> u64 {
        let path = target_path.into();
        let posix = is_posix_like_path(&path);
        if let Some(existing) = self
            .active_scans
            .iter()
            .find(|s| paths_equal_with_style(&s.target_path, &path, posix))
        {
            return existing.id;
        }

        let id = self.next_scan_id;
        self.next_scan_id += 1;
        let session = ActiveScanSession::new(
            id,
            path,
            label,
            is_admin,
            started_at_sec,
            is_hdd_queued,
        );
        self.active_scans.push(session);
        self.clock.motion.start_scan();
        id
    }

    pub fn on_scan_event(&mut self, event: ScanStreamEvent) {
        match event {
            ScanStreamEvent::Started {
                request_id,
                root_path,
                is_admin,
            } => {
                if let Some(session) = self.active_scans.iter_mut().find(|s| s.id == request_id) {
                    session.target_path = root_path;
                    session.is_admin = is_admin;
                } else {
                    let label = root_path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Volume")
                        .to_string();
                    self.active_scans.push(ActiveScanSession::new(
                        request_id, root_path, label, is_admin, 0.0, false,
                    ));
                }
                self.clock.motion.start_scan();
            }
            ScanStreamEvent::Progress {
                request_id,
                progress,
            } => {
                let rate = progress.files_per_sec as f32;
                if let Some(session) = self.active_scans.iter_mut().find(|s| s.id == request_id) {
                    session.progress = progress;
                }
                self.clock.motion.set_rolling_rate(rate);
            }
            ScanStreamEvent::AccessDenied { request_id, .. } => {
                if let Some(session) = self.active_scans.iter_mut().find(|s| s.id == request_id) {
                    session.progress.restricted_count =
                        session.progress.restricted_count.saturating_add(1);
                }
            }
            ScanStreamEvent::Completed { request_id, .. } => {
                self.active_scans.retain(|s| s.id != request_id);
                if self.active_scans.is_empty() {
                    self.clock.motion.stop_scan();
                }
                self.trigger_blossom_transition();
            }
            ScanStreamEvent::Error {
                request_id,
                message,
                ..
            } => {
                self.active_scans.retain(|s| s.id != request_id);
                if self.active_scans.is_empty() {
                    self.clock.motion.stop_scan();
                }
                self.last_error = Some(message.clone());
                self.set_toast(ToastMessage::error(message));
            }
            ScanStreamEvent::Cancelled { request_id } => {
                self.active_scans.retain(|s| s.id != request_id);
                if self.active_scans.is_empty() {
                    self.clock.motion.stop_scan();
                }
                self.set_toast(ToastMessage::info("Scan cancelled"));
            }
            ScanStreamEvent::BatchNodes { .. } => {}
        }
    }

    pub fn complete_scan_with_tree(&mut self, session_id: u64, tree: ScanTree) {
        self.active_scans.retain(|s| s.id != session_id);
        if self.active_scans.is_empty() {
            self.clock.motion.stop_scan();
        }
        self.collector.rebind(&tree);
        let totals = tree.owner_byte_totals();
        self.selected_owners.clear();
        self.owner_totals = totals;
        self.filtered_bytes = None;
        self.owner_indexing = false;
        self.tree = Some(tree);
        self.tree_revision = self.tree_revision.wrapping_add(1);
        self.current_root = NodeId::ROOT;
        self.history_back.clear();
        self.history_forward.clear();
        self.hover_node(None);
        self.selected_node = None;
        self.smaller_objects_parent = None;
        self.preview = None;
        self.last_error = None;
        self.last_rich_error = None;
        self.dismiss_error_toast();
        self.trigger_blossom_transition();
    }

    pub fn apply_subtree_rescan(
        &mut self,
        expected_generation_id: u64,
        target_node_id: NodeId,
        new_children: Vec<NewNodeSpec>,
    ) -> bool {
        let Some(tree) = &mut self.tree else {
            return false;
        };
        if tree.generation_id() != expected_generation_id {
            return false;
        }
        let Some(target) = tree.node(target_node_id) else {
            return false;
        };
        if target.flags.is_removed() || (!target.flags.is_dir() && target_node_id != NodeId::ROOT) {
            return false;
        }
        if tree.replace_children(target_node_id, new_children).is_err() {
            return false;
        }
        self.finalize_subtree_rescan(target_node_id);
        true
    }

    pub fn apply_subtree_rescan_from_tree(
        &mut self,
        expected_generation_id: u64,
        target_node_id: NodeId,
        new_subtree: &ScanTree,
    ) -> bool {
        let Some(tree) = &mut self.tree else {
            return false;
        };
        if tree.generation_id() != expected_generation_id {
            return false;
        }
        let Some(target) = tree.node(target_node_id) else {
            return false;
        };
        if target.flags.is_removed() || (!target.flags.is_dir() && target_node_id != NodeId::ROOT) {
            return false;
        }

        let top_children: Vec<NodeId> = new_subtree.children(NodeId::ROOT).collect();
        let top_specs: Vec<NewNodeSpec> = top_children
            .iter()
            .filter_map(|&cid| {
                let n = new_subtree.node(cid)?;
                Some(NewNodeSpec {
                    name: new_subtree.name(cid).to_string(),
                    flags: n.flags,
                    allocated_bytes: n.allocated_bytes,
                    logical_bytes: n.logical_bytes,
                })
            })
            .collect();

        let Ok(inserted_top) = tree.replace_children(target_node_id, top_specs) else {
            return false;
        };

        let mut stack: Vec<(NodeId, NodeId)> = top_children
            .into_iter()
            .zip(inserted_top)
            .collect();
        while let Some((src_id, dst_id)) = stack.pop() {
            for src_child in new_subtree.children(src_id) {
                let Some(cn) = new_subtree.node(src_child) else {
                    continue;
                };
                if let Ok(dst_child) = tree.add_child(
                    dst_id,
                    new_subtree.name(src_child),
                    cn.flags,
                    cn.allocated_bytes,
                    cn.logical_bytes,
                ) {
                    stack.push((src_child, dst_child));
                }
            }
        }

        self.finalize_subtree_rescan(target_node_id);
        true
    }

    fn finalize_subtree_rescan(&mut self, target_node_id: NodeId) {
        if let Some(tree) = &mut self.tree {
            tree.recompute_aggregates();
        }
        if let Some(tree) = &self.tree {
            self.collector.rebind_subtree(tree, target_node_id);
            self.owner_totals = tree.owner_byte_totals();
            let valid_owners: BTreeSet<u16> =
                self.owner_totals.iter().map(|(idx, _, _)| *idx).collect();
            self.selected_owners.retain(|idx| valid_owners.contains(idx));
        }
        self.recompute_owner_filter();
        if let Some(tree) = &self.tree {
            let present = |id: &NodeId| tree.node(*id).is_some_and(|n| !n.flags.is_removed());
            self.history_back.retain(present);
            self.history_forward.retain(present);
            self.selected_node = self.selected_node.filter(present);
            while !present(&self.current_root) {
                self.current_root = tree
                    .node(self.current_root)
                    .and_then(|n| n.parent)
                    .unwrap_or(NodeId::ROOT);
            }
        }
        self.hover_node(None);
    }

    pub fn queue_subtree_rescan(&mut self, path: PathBuf) {
        let posix = self
            .tree
            .as_ref()
            .map_or_else(|| is_posix_like_path(&path), ScanTree::uses_posix_separators);
        let normalized = canonical_lock_path(&path, posix);
        if !self
            .pending_subtree_rescans
            .iter()
            .any(|p| paths_equal_with_style(p, &normalized, posix))
        {
            self.pending_subtree_rescans.push(normalized);
        }
    }

    pub fn take_pending_subtree_rescans(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.pending_subtree_rescans)
    }

    pub fn cancel_scan(&mut self, session_id: u64) -> bool {
        let before = self.active_scans.len();
        self.active_scans.retain(|s| s.id != session_id);
        if self.active_scans.is_empty() {
            self.clock.motion.stop_scan();
        }
        self.active_scans.len() != before
    }

    pub fn cancel_all_scans(&mut self) -> bool {
        if self.active_scans.is_empty() {
            return false;
        }
        self.active_scans.clear();
        self.clock.motion.stop_scan();
        true
    }

    pub fn drill_down(&mut self, node_id: NodeId, from_arc: Option<(f32, f32, f32, f32)>) -> bool {
        let Some(tree) = &self.tree else {
            return false;
        };
        let Some(node) = tree.node(node_id) else {
            return false;
        };
        if node.flags.is_removed() || node_id == self.current_root {
            return false;
        }
        if !(node.flags.is_dir() || node.flags.is_hidden_space() || node.flags.is_restricted()) {
            return false;
        }
        self.history_back.push(self.current_root);
        self.history_forward.clear();
        self.current_root = node_id;
        self.hover_node(None);
        self.selected_node = None;
        self.smaller_objects_parent = None;
        self.blossom_active_flag = false;

        let (s, e, r0, r1) = from_arc.unwrap_or((0.0, std::f32::consts::FRAC_PI_2, 60.0, 110.0));
        self.clock.motion.trigger_zoom_morph(s, e, r0, r1);
        true
    }

    pub fn step_up(&mut self) -> bool {
        let Some(parent) = self
            .tree
            .as_ref()
            .and_then(|t| t.node(self.current_root))
            .and_then(|n| n.parent)
        else {
            return false;
        };
        self.history_back.push(self.current_root);
        self.history_forward.clear();
        self.current_root = parent;
        self.hover_node(None);
        self.selected_node = None;
        self.smaller_objects_parent = None;
        self.clock.motion.trigger_zoom_morph(
            -std::f32::consts::FRAC_PI_2,
            std::f32::consts::TAU - std::f32::consts::FRAC_PI_2,
            90.0,
            140.0,
        );
        true
    }

    fn is_valid_history_target(&self, id: NodeId) -> bool {
        if id == self.current_root {
            return false;
        }
        let Some(tree) = &self.tree else {
            return false;
        };
        let Some(node) = tree.node(id) else {
            return false;
        };
        if node.flags.is_removed() {
            return false;
        }
        if self.filtered_bytes.is_some() && self.effective_node_bytes(id) == 0 {
            return false;
        }
        true
    }

    pub fn go_back(&mut self) -> bool {
        while let Some(prev) = self.history_back.pop() {
            if self.is_valid_history_target(prev) {
                self.history_forward.push(self.current_root);
                self.current_root = prev;
                self.hover_node(None);
                self.selected_node = None;
                self.smaller_objects_parent = None;
                self.clock.motion.trigger_blossom();
                return true;
            }
        }
        false
    }

    pub fn go_forward(&mut self) -> bool {
        while let Some(next) = self.history_forward.pop() {
            if self.is_valid_history_target(next) {
                self.history_back.push(self.current_root);
                self.current_root = next;
                self.hover_node(None);
                self.selected_node = None;
                self.smaller_objects_parent = None;
                self.clock.motion.trigger_blossom();
                return true;
            }
        }
        false
    }

    pub fn jump_to_breadcrumb(&mut self, node_id: NodeId) -> bool {
        let Some(tree) = &self.tree else {
            return false;
        };
        let Some(node) = tree.node(node_id) else {
            return false;
        };
        if node.flags.is_removed() || node_id == self.current_root {
            return false;
        }
        self.history_back.push(self.current_root);
        self.history_forward.clear();
        self.current_root = node_id;
        self.hover_node(None);
        self.selected_node = None;
        self.smaller_objects_parent = None;
        self.clock.motion.trigger_blossom();
        true
    }

    pub fn return_to_overview(&mut self) {
        self.collector.cancel_delete();
        self.collector.detach_tree_ids();
        self.cancel_all_scans();
        self.tree = None;
        self.current_root = NodeId::ROOT;
        self.history_back.clear();
        self.history_forward.clear();
        self.hover_node(None);
        self.selected_node = None;
        self.smaller_objects_parent = None;
        self.preview = None;
        self.blossom_active_flag = false;
        self.last_error = None;
        self.last_rich_error = None;
        self.selected_owners.clear();
        self.filtered_bytes = None;
        self.owner_totals.clear();
        self.owner_indexing = false;
    }

    pub fn install_tree_owners(&mut self, owners: Vec<String>, node_owners: Vec<u16>) {
        if let Some(tree) = &mut self.tree {
            tree.set_owner_table(owners, node_owners);
            let totals = tree.owner_byte_totals();
            self.selected_owners.clear();
            self.owner_totals = totals;
            self.filtered_bytes = None;
            self.owner_indexing = false;
            self.tree_revision = self.tree_revision.wrapping_add(1);
        }
    }

    #[must_use]
    pub fn is_owner_filter_active(&self) -> bool {
        self.filtered_bytes.is_some()
    }

    pub fn toggle_owner(&mut self, owner_idx: u16) {
        if !self.selected_owners.remove(&owner_idx) {
            self.selected_owners.insert(owner_idx);
        }
        self.recompute_owner_filter();
    }

    pub fn select_all_owners(&mut self) {
        self.selected_owners.clear();
        self.recompute_owner_filter();
    }

    pub fn clear_all_owners(&mut self) {
        self.selected_owners.clear();
        self.recompute_owner_filter();
    }

    pub fn recompute_owner_filter(&mut self) {
        let Some(tree) = &self.tree else {
            self.filtered_bytes = None;
            return;
        };
        if self.owner_totals.is_empty() || self.selected_owners.is_empty() {
            self.filtered_bytes = None;
        } else {
            let fb = tree.compute_filtered_bytes(&self.selected_owners);
            let root_has_bytes = fb.get(NodeId::ROOT.index()).copied().unwrap_or(0) > 0;
            if root_has_bytes {
                let mut target_root = self.current_root;
                while fb.get(target_root.index()).copied().unwrap_or(0) == 0
                    && target_root != NodeId::ROOT
                {
                    target_root = tree
                        .node(target_root)
                        .and_then(|n| n.parent)
                        .unwrap_or(NodeId::ROOT);
                }
                if target_root != self.current_root {
                    self.current_root = target_root;
                    self.history_forward.clear();
                    self.smaller_objects_parent = None;
                }
            }
            if let Some(sel) = self.selected_node {
                if fb.get(sel.index()).copied().unwrap_or(0) == 0 {
                    self.selected_node = None;
                }
            }
            if let Some(hov) = self.hovered_node {
                if fb.get(hov.index()).copied().unwrap_or(0) == 0 {
                    self.hover_node(None);
                }
            }
            self.smaller_objects_parent = None;
            self.filtered_bytes = Some(fb);
        }
        self.tree_revision = self.tree_revision.wrapping_add(1);
    }

    #[must_use]
    pub fn has_visible_children(&self, node_id: NodeId) -> bool {
        let Some(tree) = &self.tree else {
            return false;
        };
        let filtering = self.filtered_bytes.is_some();
        tree.children(node_id).any(|cid| {
            tree.node(cid).is_some_and(|n| !n.flags.is_removed())
                && (!filtering || self.effective_node_bytes(cid) > 0)
        })
    }

    #[must_use]
    pub fn effective_node_bytes(&self, id: NodeId) -> u64 {
        if let Some(fb) = &self.filtered_bytes {
            fb.get(id.index()).copied().unwrap_or(0)
        } else {
            self.tree
                .as_ref()
                .and_then(|t| t.node(id))
                .map_or(0, |n| n.allocated_bytes)
        }
    }

    pub fn hover_node(&mut self, node_id: Option<NodeId>) {
        self.hovered_node = node_id;
        self.clock
            .motion
            .set_hovered_sector(node_id.map(|id| id.index()));
    }

    pub fn inspected_node(&self) -> NodeId {
        self.hovered_node
            .or(self.selected_node)
            .filter(|&id| {
                self.tree
                    .as_ref()
                    .and_then(|t| t.node(id))
                    .is_some_and(|n| !n.flags.is_removed())
            })
            .unwrap_or(self.current_root)
    }

    pub fn select_node(&mut self, node_id: Option<NodeId>) {
        self.selected_node = node_id;
    }

    pub fn expand_smaller_objects(&mut self) {
        if self.tree.is_some() {
            self.smaller_objects_parent = Some(self.current_root);
        }
    }

    pub fn close_smaller_objects(&mut self) {
        self.smaller_objects_parent = None;
    }

    pub fn stage_node_to_collector(
        &mut self,
        node_id: NodeId,
        policy: &dyn SystemPathsPolicy,
        arc_points: Option<(Point2, Point2, Point2)>,
    ) -> Result<(), CollectorRejectReason> {
        let Some(tree) = &self.tree else {
            return Err(CollectorRejectReason::NotFound);
        };
        match self.collector.stage(tree, node_id, policy) {
            Ok(_) => {
                if let Some((start, control, end)) = arc_points {
                    self.clock.motion.spawn_ghost_petal(
                        start,
                        control,
                        end,
                        Rgba8::rgb(255, 148, 51),
                    );
                }
                self.clock.motion.trigger_pill_bounce();
                self.clock
                    .motion
                    .set_rolling_bytes(self.collector.summary().total_allocated_bytes as f64);
                Ok(())
            }
            Err(reason) => {
                self.set_toast(ToastMessage::error(reason.description()));
                Err(reason)
            }
        }
    }

    pub fn execute_staged_deletion(
        &mut self,
        mode: DeleteMode,
        policy: &dyn SystemPathsPolicy,
        trash: &dyn TrashProvider,
        deletion_service: &DeletionService,
    ) -> DeleteBatchReport {
        self.deleting_in_progress = true;
        let items = self.collector.staged_paths_with_sizes();
        let report = deletion_service.delete_paths(&items, mode, policy, trash);
        self.apply_delete_report(&report);
        report
    }

    pub fn apply_delete_report(&mut self, report: &DeleteBatchReport) {
        self.apply_delete_report_for_task(None, None, report, &[]);
    }

    pub fn apply_delete_report_for_task(
        &mut self,
        task_id: Option<u64>,
        expected_generation_id: Option<u64>,
        report: &DeleteBatchReport,
        partially_modified_dirs: &[PathBuf],
    ) {
        let effective_expected_gen = expected_generation_id
            .or_else(|| task_id.and_then(|tid| self.collector.in_flight_task_generation(tid)));

        let mut entry_ids: Vec<(PathBuf, Option<NodeId>)> = self
            .collector
            .entries()
            .iter()
            .map(|e| (e.path.clone(), e.node_id))
            .collect();
        entry_ids.extend(self.collector.in_flight_entries());

        let mut tree_mutated = false;
        let mut dirs_to_rescan: Vec<PathBuf> = partially_modified_dirs.to_vec();

        if let Some(tree) = &mut self.tree {
            let gen_matches = effective_expected_gen.is_none_or(|exp| exp == tree.generation_id());
            if gen_matches {
                let posix = tree.uses_posix_separators();
                for succeeded_path in &report.succeeded {
                    let candidate_id = entry_ids
                        .iter()
                        .find(|(p, _)| paths_equal_with_style(p, succeeded_path, posix))
                        .and_then(|(_, id)| *id)
                        .or_else(|| resolve_node_in_tree(tree, succeeded_path));

                    if let Some(node_id) = candidate_id {
                        if node_id != NodeId::ROOT
                            && paths_equal_with_style(
                                &tree.full_path(node_id),
                                succeeded_path,
                                posix,
                            )
                        {
                            if let Some((start_angle, span, ring)) =
                                compute_collapse_arc(tree, self.current_root, node_id)
                            {
                                self.clock
                                    .motion
                                    .spawn_collapse(node_id, start_angle, span, ring);
                            }
                            if tree.subtract_removed_subtree(node_id).is_ok() {
                                tree_mutated = true;
                            }
                        }
                    }
                }

                for (failed_path, _) in &report.failed {
                    if let Some(node_id) = resolve_node_in_tree(tree, failed_path) {
                        if tree.node(node_id).is_some_and(|n| n.flags.is_dir()) {
                            dirs_to_rescan.push(failed_path.clone());
                        }
                    }
                }

                if tree_mutated && tree.volume_total_bytes > 0 && report.total_freed_bytes > 0 {
                    tree.volume_used_bytes = tree
                        .volume_used_bytes
                        .saturating_sub(report.total_freed_bytes);
                }
            }
        }

        for dir_path in dirs_to_rescan {
            self.queue_subtree_rescan(dir_path);
        }

        if tree_mutated {
            if let Some(tree) = &self.tree {
                self.owner_totals = tree.owner_byte_totals();
                let valid_owners: BTreeSet<u16> =
                    self.owner_totals.iter().map(|(idx, _, _)| *idx).collect();
                self.selected_owners.retain(|idx| valid_owners.contains(idx));
            }
            self.recompute_owner_filter();
            if let Some(tree) = &self.tree {
                let present = |id: &NodeId| tree.node(*id).is_some_and(|n| !n.flags.is_removed());
                self.history_back.retain(present);
                self.history_forward.retain(present);
                self.selected_node = self.selected_node.filter(present);
                while !present(&self.current_root) {
                    self.current_root = tree
                        .node(self.current_root)
                        .and_then(|n| n.parent)
                        .unwrap_or(NodeId::ROOT);
                }
            }
            self.hover_node(None);
        }

        if let Some(tid) = task_id {
            let failed_tuples: Vec<(PathBuf, String, Option<RichError>)> = report
                .failed
                .iter()
                .map(|(p, msg)| (p.clone(), msg.clone(), None))
                .collect();
            let _ = self.collector.release_in_flight_task(
                tid,
                &report.succeeded,
                &failed_tuples,
                self.tree.as_ref(),
            );
        } else {
            for ok_path in &report.succeeded {
                self.collector.unstage_path(ok_path);
            }
            for (failed_path, msg) in &report.failed {
                self.collector
                    .record_entry_failure(failed_path.clone(), msg.clone(), None);
            }
        }

        self.deleting_in_progress = false;
        self.post_delete_refresh_remaining_sec = if report.succeeded.is_empty() {
            0.0
        } else {
            0.35
        };

        if report.failed.is_empty() && !report.succeeded.is_empty() {
            let freed = format_size(report.total_freed_bytes, self.size_unit);
            self.set_toast(ToastMessage::info(format!("Freed {freed}")));
        } else if !report.failed.is_empty() {
            let failed_items: Vec<OperationFailureItem> = report
                .failed
                .iter()
                .map(|(p, msg)| OperationFailureItem::new(p.clone(), msg.clone(), None))
                .collect();
            self.record_failure_report(
                "delete",
                report.succeeded.len(),
                report.total_freed_bytes,
                failed_items,
                None,
            );
            let freed = format_size(report.total_freed_bytes, self.size_unit);
            let msg = format!("Freed {freed} ({} item(s) failed)", report.failed.len());
            self.set_toast(ToastMessage::error(msg));
        }
    }

    pub fn record_failure_report(
        &mut self,
        operation: impl Into<String>,
        succeeded_count: usize,
        freed_bytes: u64,
        failed_items: Vec<OperationFailureItem>,
        summary_error: Option<RichError>,
    ) -> u64 {
        let id = self.next_failure_report_id;
        self.next_failure_report_id += 1;
        if let Some(rich) = &summary_error {
            self.last_rich_error = Some(rich.clone());
        } else if let Some(first_rich) = failed_items.iter().find_map(|i| i.rich_error.clone()) {
            self.last_rich_error = Some(first_rich);
        }
        self.failure_history.push(OperationFailureReport {
            id,
            operation: operation.into(),
            succeeded_count,
            freed_bytes,
            failed_items,
            summary_error,
        });
        id
    }

    #[must_use]
    pub fn latest_failure_report(&self) -> Option<&OperationFailureReport> {
        self.failure_history.last()
    }

    pub fn clear_failure_history(&mut self) {
        self.failure_history.clear();
        self.last_rich_error = None;
    }

    pub fn retry_failed_items(&mut self) -> Vec<(PathBuf, u64)> {
        if self.collector.failed_entry_count() > 0 {
            self.collector.retain_only_failed_entries();
            self.collector.clear_failure_reasons();
        }
        self.dismiss_error_toast();
        self.collector.staged_paths_with_sizes()
    }

    pub fn open_quick_preview(
        &mut self,
        node_id: NodeId,
        provider: &dyn PreviewProvider,
    ) -> Result<(), String> {
        let Some(tree) = &self.tree else {
            return Err("No active scan tree".to_string());
        };
        let path = tree.full_path(node_id);
        match provider.load_preview(&path) {
            Ok(content) => {
                self.preview = Some(content);
                self.selected_node = Some(node_id);
                Ok(())
            }
            Err(err) => {
                self.set_toast(ToastMessage::error(err.clone()));
                Err(err)
            }
        }
    }

    pub fn close_quick_preview(&mut self) {
        self.preview = None;
    }

    pub fn clear_error(&mut self) {
        self.last_error = None;
        self.last_rich_error = None;
    }

    pub fn set_toast(&mut self, toast: ToastMessage) {
        if toast.is_error {
            self.error_toast = Some(toast.clone());
            self.toast = Some(toast);
        } else {
            self.toast = Some(toast);
        }
        self.sync_clock_toasts();
    }

    pub fn dismiss_error_toast(&mut self) {
        self.error_toast = None;
        if self.toast.as_ref().is_some_and(|t| t.is_error) {
            self.toast = None;
        }
        self.sync_clock_toasts();
    }

    #[must_use]
    pub fn active_error_toast(&self) -> Option<&ToastMessage> {
        self.error_toast.as_ref()
    }

    #[must_use]
    pub fn active_info_toast(&self) -> Option<&ToastMessage> {
        self.toast.as_ref().filter(|t| !t.is_error)
    }

    fn sync_clock_toasts(&mut self) {
        let info_rem = self.toast.as_ref().map(|t| t.remaining_sec);
        let err_rem = self.error_toast.as_ref().map(|t| t.remaining_sec);
        let min_rem = match (info_rem, err_rem) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        self.clock.sync_toast(min_rem);
    }

    pub fn apply_shortcut(&mut self, action: ShortcutAction) -> ShortcutEffect {
        let scanning = !self.active_scans.is_empty();
        if scanning {
            return match action {
                ShortcutAction::CancelAction => {
                    self.cancel_all_scans();
                    self.set_toast(ToastMessage::info("Scan cancelled"));
                    ShortcutEffect::Handled
                }
                ShortcutAction::ReturnToOverview => {
                    self.return_to_overview();
                    ShortcutEffect::Handled
                }
                ShortcutAction::ToggleAltPurgeable => {
                    self.alt_purgeable_held = !self.alt_purgeable_held;
                    ShortcutEffect::Handled
                }
                _ => ShortcutEffect::None,
            };
        }

        match action {
            ShortcutAction::DrillDown => {
                if let Some(id) = self.selected_node {
                    if self.drill_down(id, None) {
                        return ShortcutEffect::Handled;
                    }
                }
                ShortcutEffect::None
            }
            ShortcutAction::StepUp => {
                if self.step_up() {
                    ShortcutEffect::Handled
                } else {
                    ShortcutEffect::None
                }
            }
            ShortcutAction::HistoryBack => {
                if self.go_back() {
                    ShortcutEffect::Handled
                } else {
                    ShortcutEffect::None
                }
            }
            ShortcutAction::HistoryForward => {
                if self.go_forward() {
                    ShortcutEffect::Handled
                } else {
                    ShortcutEffect::None
                }
            }
            ShortcutAction::SidebarPrev => self.move_selection(-1),
            ShortcutAction::SidebarNext => self.move_selection(1),
            ShortcutAction::SidebarPageUp => self.move_selection(-10),
            ShortcutAction::SidebarPageDown => self.move_selection(10),
            ShortcutAction::SidebarHome => self.select_edge(true),
            ShortcutAction::SidebarEnd => self.select_edge(false),
            ShortcutAction::ToggleQuickPreview => {
                if self.preview.is_some() {
                    self.close_quick_preview();
                    ShortcutEffect::Handled
                } else if self.selected_node.is_some() {
                    ShortcutEffect::NeedsQuickPreview
                } else {
                    ShortcutEffect::None
                }
            }
            ShortcutAction::RevealInFileManager => ShortcutEffect::NeedsReveal,
            ShortcutAction::ToggleCollector => {
                self.collector.toggle_expanded();
                ShortcutEffect::Handled
            }
            ShortcutAction::StageSelected => {
                if self.selected_node.is_some() {
                    ShortcutEffect::NeedsStageSelected
                } else {
                    ShortcutEffect::None
                }
            }
            ShortcutAction::TriggerDelete => {
                if self.collector.start_delete_countdown() {
                    ShortcutEffect::Handled
                } else {
                    ShortcutEffect::None
                }
            }
            ShortcutAction::CancelAction => {
                if self.collector.cancel_delete() {
                    self.set_toast(ToastMessage::info("Deletion cancelled"));
                    ShortcutEffect::Handled
                } else if self.preview.is_some() {
                    self.close_quick_preview();
                    ShortcutEffect::Handled
                } else if self.smaller_objects_parent.is_some() {
                    self.close_smaller_objects();
                    ShortcutEffect::Handled
                } else if self.collector.last_rejected_reason().is_some() {
                    self.collector.clear_rejected_reason();
                    ShortcutEffect::Handled
                } else {
                    ShortcutEffect::None
                }
            }
            ShortcutAction::RescanCurrent => ShortcutEffect::NeedsRescanCurrent,
            ShortcutAction::RescanAll => ShortcutEffect::NeedsRescanAll,
            ShortcutAction::ReturnToOverview => {
                self.return_to_overview();
                ShortcutEffect::Handled
            }
            ShortcutAction::ToggleAltPurgeable => {
                self.alt_purgeable_held = !self.alt_purgeable_held;
                ShortcutEffect::Handled
            }
        }
    }

    pub fn tick_with_outcome(&mut self, dt_sec: f32) -> TickOutcome {
        let delete_countdown_fired = self.collector.tick_countdown(dt_sec);
        let _ = self.collector.tick_delete_cancelled_flash(dt_sec);

        if self.post_delete_refresh_remaining_sec > 0.0 && dt_sec.is_finite() && dt_sec > 0.0 {
            let clamped = dt_sec.min(POST_DELETE_DT_CLAMP_SECS);
            self.post_delete_refresh_remaining_sec =
                (self.post_delete_refresh_remaining_sec - clamped).max(0.0);
        }

        if let Some(toast) = &mut self.toast {
            if toast.tick(dt_sec) {
                self.toast = None;
            }
        }
        if let Some(err_toast) = &mut self.error_toast {
            if err_toast.tick(dt_sec) {
                self.error_toast = None;
            }
        }
        self.sync_clock_toasts();

        let has_scan = !self.active_scans.is_empty();
        let has_countdown = self.collector.is_countdown_active();
        let mut schedule = self.clock.tick(dt_sec, has_scan, has_countdown);

        if self.blossom_active_flag && !self.clock.motion.is_animating() {
            self.blossom_active_flag = false;
        }

        if self.post_delete_refresh_remaining_sec > 0.0 {
            schedule = schedule.merge(RepaintSchedule::AfterMs(33));
        }
        let flash_rem = self.collector.delete_cancelled_remaining_sec();
        if flash_rem > 0.0 {
            let ms = (flash_rem * 1000.0).ceil().clamp(16.0, 2_000.0) as u64;
            schedule = schedule.merge(RepaintSchedule::AfterMs(ms));
        }

        TickOutcome {
            schedule,
            delete_countdown_fired,
        }
    }

    pub fn tick(&mut self, dt_sec: f32) -> RepaintSchedule {
        self.tick_with_outcome(dt_sec).schedule
    }

    #[must_use]
    pub fn breadcrumbs(&self) -> Vec<BreadcrumbSegment> {
        let Some(tree) = &self.tree else {
            return Vec::new();
        };
        let mut chain = Vec::new();
        let mut cursor = Some(self.current_root);
        while let Some(id) = cursor {
            let Some(node) = tree.node(id) else {
                break;
            };
            chain.push(BreadcrumbSegment {
                node_id: id,
                label: tree.name(id).to_string(),
                bytes: self.effective_node_bytes(id),
            });
            cursor = node.parent;
        }
        chain.reverse();
        chain
    }

    #[must_use]
    pub fn sidebar_items(&self) -> Vec<SidebarItem> {
        let Some(tree) = &self.tree else {
            return Vec::new();
        };
        let filtering = self.filtered_bytes.is_some();
        let root_bytes = self.effective_node_bytes(self.current_root);
        let mut children: Vec<NodeId> = tree.children(self.current_root).collect();
        if filtering {
            children.retain(|&id| self.effective_node_bytes(id) > 0);
        }
        children.sort_by(|&a, &b| {
            self.effective_node_bytes(b)
                .cmp(&self.effective_node_bytes(a))
                .then_with(|| tree.name(a).cmp(tree.name(b)))
        });
        let expanded_small = self.smaller_objects_parent == Some(self.current_root);

        let mut items = Vec::with_capacity(children.len());
        let mut small_alloc = 0u64;
        let mut small_logical = 0u64;
        let mut small_count = 0usize;
        let mut deferred_small = Vec::new();

        for id in children {
            let Some(node) = tree.node(id) else {
                continue;
            };
            let alloc_bytes = self.effective_node_bytes(id);
            let fraction = if root_bytes > 0 {
                (alloc_bytes as f64 / root_bytes as f64) as f32
            } else {
                0.0
            };
            let row = SidebarItem {
                node_id: Some(id),
                name: tree.name(id).to_string(),
                allocated_bytes: alloc_bytes,
                logical_bytes: if filtering {
                    alloc_bytes
                } else {
                    node.logical_bytes
                },
                fraction_of_root: fraction,
                flags: node.flags,
                marker: SidebarMarker::from_flags(node.flags),
                is_smaller_group: false,
                smaller_count: 0,
                is_staged: self.collector.contains_node(id),
                is_hovered: self.hovered_node == Some(id),
                is_selected: self.selected_node == Some(id),
            };

            let is_tiny = !expanded_small
                && !node.flags.is_hidden_space()
                && !node.flags.is_restricted()
                && root_bytes > 0
                && f64::from(fraction) < SIDEBAR_SMALLER_RATIO;
            if is_tiny {
                small_alloc = small_alloc.saturating_add(alloc_bytes);
                small_logical = small_logical.saturating_add(row.logical_bytes);
                small_count += 1;
                deferred_small.push(row);
            } else {
                items.push(row);
            }
        }

        if small_count >= SIDEBAR_SMALLER_MIN_COUNT {
            let frac = if root_bytes > 0 {
                (small_alloc as f64 / root_bytes as f64) as f32
            } else {
                0.0
            };
            items.push(SidebarItem {
                node_id: None,
                name: "…smaller objects…".to_string(),
                allocated_bytes: small_alloc,
                logical_bytes: small_logical,
                fraction_of_root: frac,
                flags: NodeFlags::NONE,
                marker: SidebarMarker::SmallerObjectsGroup,
                is_smaller_group: true,
                smaller_count: small_count,
                is_staged: false,
                is_hovered: false,
                is_selected: false,
            });
        } else {
            items.extend(deferred_small);
        }

        items
    }

    #[must_use]
    pub fn navigable_sidebar_node_ids(&self) -> Vec<NodeId> {
        self.sidebar_items()
            .into_iter()
            .filter_map(|item| item.node_id)
            .collect()
    }

    fn trigger_blossom_transition(&mut self) {
        self.clock.motion.trigger_blossom();
        self.blossom_active_flag = self.clock.preset() != MotionPreset::Reduced;
    }

    fn move_selection(&mut self, delta: isize) -> ShortcutEffect {
        let children = self.navigable_sidebar_node_ids();
        if children.is_empty() {
            return ShortcutEffect::None;
        }
        let next_idx = match self
            .selected_node
            .and_then(|sel| children.iter().position(|&id| id == sel))
        {
            Some(idx) => {
                let target = (idx as isize + delta).clamp(0, (children.len() - 1) as isize);
                target as usize
            }
            None => 0,
        };
        self.selected_node = Some(children[next_idx]);
        ShortcutEffect::Handled
    }

    fn select_edge(&mut self, first: bool) -> ShortcutEffect {
        let children = self.navigable_sidebar_node_ids();
        let picked = if first {
            children.first().copied()
        } else {
            children.last().copied()
        };
        if let Some(id) = picked {
            self.selected_node = Some(id);
            ShortcutEffect::Handled
        } else {
            ShortcutEffect::None
        }
    }
}

fn is_posix_like_path(path: &Path) -> bool {
    let raw = path.to_string_lossy();
    let bytes = raw.as_bytes();
    bytes.first() == Some(&b'/') && bytes.get(1) != Some(&b'/')
}

fn compute_collapse_arc(
    tree: &ScanTree,
    current_root: NodeId,
    target: NodeId,
) -> Option<(f32, f32, u8)> {
    if target == current_root {
        return None;
    }
    let mut chain = Vec::new();
    let mut cursor = target;
    let mut steps = 0usize;
    while cursor != current_root {
        if steps >= tree.len() {
            return None;
        }
        steps += 1;
        chain.push(cursor);
        cursor = tree.node(cursor)?.parent?;
    }
    chain.reverse();
    let ring = u8::try_from(chain.len().saturating_sub(1)).unwrap_or(u8::MAX);

    let mut parent = current_root;
    let mut arc_start = -std::f64::consts::FRAC_PI_2;
    let mut arc_span = std::f64::consts::TAU;

    for child_id in chain {
        let siblings = tree.sorted_children(parent);
        let total: u64 = siblings
            .iter()
            .filter_map(|&cid| tree.node(cid))
            .map(|n| n.allocated_bytes)
            .sum();
        if total == 0 {
            return None;
        }
        let mut offset = 0u64;
        let mut found_bytes = None;
        for sid in siblings {
            let bytes = tree.node(sid).map_or(0, |n| n.allocated_bytes);
            if sid == child_id {
                found_bytes = Some(bytes);
                break;
            }
            offset = offset.saturating_add(bytes);
        }
        let bytes = found_bytes?;
        if bytes == 0 {
            return None;
        }
        arc_start += arc_span * (offset as f64 / total as f64);
        arc_span *= bytes as f64 / total as f64;
        parent = child_id;
    }

    if arc_span <= 0.0 || !arc_start.is_finite() || !arc_span.is_finite() {
        return None;
    }
    Some((arc_start as f32, arc_span as f32, ring))
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::path::Path;
    use std::sync::Mutex;

    use troy_model::{
        DriveMediaType, ErrorSubsystem, FailureSide, HiddenSpaceBreakdown, OperationStage,
        RichErrorCode, ScanErrorKind, ScanProgress, SourceKind,
    };
    use troy_platform::PreviewKind;

    use super::*;

    struct MockPolicy {
        protected: HashSet<PathBuf>,
    }

    impl SystemPathsPolicy for MockPolicy {
        fn check(&self, path: &Path) -> Result<(), CollectorRejectReason> {
            if self.protected.contains(path) {
                Err(CollectorRejectReason::ProtectedSystemPath)
            } else {
                Ok(())
            }
        }
    }

    struct MockVolumes(Vec<DiskInfo>);
    impl VolumeMonitor for MockVolumes {
        fn list_volumes(&self) -> Vec<DiskInfo> {
            self.0.clone()
        }
    }

    struct MockTrash {
        moved: Mutex<Vec<PathBuf>>,
    }
    impl TrashProvider for MockTrash {
        fn move_to_trash(&self, path: &Path) -> Result<(), String> {
            self.moved.lock().unwrap().push(path.to_path_buf());
            Ok(())
        }
    }

    struct MockPreview {
        fail: bool,
    }
    impl PreviewProvider for MockPreview {
        fn load_preview(&self, path: &Path) -> Result<PreviewContent, String> {
            if self.fail {
                return Err("Cannot preview".to_string());
            }
            Ok(PreviewContent {
                path: path.to_path_buf(),
                title: "preview".to_string(),
                size_bytes: 123,
                mime_hint: "text/plain".to_string(),
                kind: PreviewKind::TextSnippet("hello".to_string()),
            })
        }
    }

    struct MockMotionPrefs(MotionPreset);
    impl MotionPreferencesProvider for MockMotionPrefs {
        fn prefers_reduced_motion(&self) -> bool {
            self.0 == MotionPreset::Reduced
        }
        fn is_on_battery(&self) -> bool {
            self.0 == MotionPreset::Eco
        }
        fn detect_preset(&self) -> MotionPreset {
            self.0
        }
    }

    fn build_rich_tree(is_admin: bool) -> (ScanTree, NodeId, NodeId, NodeId, NodeId, NodeId) {
        let mut tree = ScanTree::new("C:\\Root", SourceKind::LocalVolume);
        tree.is_admin = is_admin;
        let big_dir = tree
            .add_child(NodeId::ROOT, "Projects", NodeFlags::DIR, 0, 0)
            .unwrap();
        let file_a = tree
            .add_child(big_dir, "archive.zip", NodeFlags::FILE, 10_000, 10_000)
            .unwrap();
        let empty_dir = tree
            .add_child(NodeId::ROOT, "Empty", NodeFlags::DIR, 0, 0)
            .unwrap();
        let restricted = tree
            .add_child(NodeId::ROOT, "Restricted", NodeFlags::RESTRICTED, 500, 500)
            .unwrap();
        let hidden = tree
            .add_child(NodeId::ROOT, "Hidden", NodeFlags::HIDDEN_SPACE, 700, 700)
            .unwrap();
        tree.recompute_aggregates();
        (tree, big_dir, file_a, empty_dir, restricted, hidden)
    }

    #[test]
    fn covers_all_18_ui_states() {
        let mut seen = HashSet::new();
        let policy = MockPolicy {
            protected: HashSet::new(),
        };
        let preview = MockPreview { fail: false };

        let mut state = AppState::default();
        assert_eq!(state.active_ui_state(), UiStateKind::OverviewIdle);
        seen.insert(state.active_ui_state());

        let sid = state.start_scan("C:\\", "System", false, 0.0, false);
        assert_eq!(state.active_ui_state(), UiStateKind::Scanning);
        seen.insert(state.active_ui_state());

        let (tree, big_dir, file_a, empty_dir, restricted, hidden) = build_rich_tree(false);
        state.complete_scan_with_tree(sid, tree);
        assert_eq!(state.active_ui_state(), UiStateKind::BlossomTransition);
        seen.insert(state.active_ui_state());

        for _ in 0..200 {
            if state.tick(1.0 / 60.0) == RepaintSchedule::None {
                break;
            }
        }
        assert_eq!(state.active_ui_state(), UiStateKind::DiskMapNormal);
        seen.insert(state.active_ui_state());

        assert!(state.drill_down(empty_dir, None));
        assert_eq!(state.active_ui_state(), UiStateKind::EmptyFolder);
        seen.insert(state.active_ui_state());

        assert!(state.step_up());
        assert!(state.drill_down(restricted, None));
        assert_eq!(
            state.active_ui_state(),
            UiStateKind::PermissionDeniedRestricted
        );
        seen.insert(state.active_ui_state());

        assert!(state.go_back());
        assert!(state.drill_down(hidden, None));
        assert_eq!(state.active_ui_state(), UiStateKind::HiddenSpaceView);
        seen.insert(state.active_ui_state());

        assert!(state.step_up());
        state.expand_smaller_objects();
        assert_eq!(state.active_ui_state(), UiStateKind::SmallerObjectsExpanded);
        seen.insert(state.active_ui_state());
        state.close_smaller_objects();

        state.open_quick_preview(file_a, &preview).unwrap();
        assert_eq!(state.active_ui_state(), UiStateKind::QuickPreviewOpen);
        seen.insert(state.active_ui_state());
        state.close_quick_preview();

        assert!(state
            .stage_node_to_collector(hidden, &policy, None)
            .is_err());
        assert_eq!(state.active_ui_state(), UiStateKind::CollectorRejectedDrop);
        seen.insert(state.active_ui_state());
        assert_eq!(
            state.apply_shortcut(ShortcutAction::CancelAction),
            ShortcutEffect::Handled
        );

        state
            .stage_node_to_collector(file_a, &policy, None)
            .unwrap();
        assert_eq!(state.active_ui_state(), UiStateKind::CollectorStaged);
        seen.insert(state.active_ui_state());

        state.collector.toggle_expanded();
        assert_eq!(state.active_ui_state(), UiStateKind::CollectorExpanded);
        seen.insert(state.active_ui_state());

        assert!(state.collector.start_delete_countdown());
        assert_eq!(state.active_ui_state(), UiStateKind::DeletingCountdown);
        seen.insert(state.active_ui_state());

        assert_eq!(
            state.apply_shortcut(ShortcutAction::CancelAction),
            ShortcutEffect::Handled
        );
        assert_eq!(state.active_ui_state(), UiStateKind::DeleteCancelled);
        seen.insert(state.active_ui_state());
        state.collector.clear_delete_cancelled_flash();

        state.deleting_in_progress = true;
        assert_eq!(state.active_ui_state(), UiStateKind::DeletingInProgress);
        seen.insert(state.active_ui_state());
        state.deleting_in_progress = false;

        state.collector.clear();
        state.post_delete_refresh_remaining_sec = 0.25;
        assert_eq!(state.active_ui_state(), UiStateKind::PostDeleteRefresh);
        seen.insert(state.active_ui_state());
        for _ in 0..10 {
            state.tick(0.05);
        }

        let (admin_tree, _, _, _, _, _) = build_rich_tree(true);
        state.clock.set_preset(MotionPreset::Reduced);
        state.complete_scan_with_tree(99, admin_tree);
        assert_eq!(state.active_ui_state(), UiStateKind::DiskMapAdmin);
        seen.insert(state.active_ui_state());

        state.last_error = Some("Disk removed".to_string());
        assert_eq!(state.active_ui_state(), UiStateKind::ErrorBanner);
        seen.insert(state.active_ui_state());
        state.clear_error();

        let _ = big_dir;
        assert_eq!(seen.len(), 18, "Expected all 18 UI states to be hit");
    }

    #[test]
    fn volumes_starred_scans_and_events() {
        let mut state = AppState::default();
        state.sync_motion_preferences(&MockMotionPrefs(MotionPreset::Eco));
        assert_eq!(state.clock.preset(), MotionPreset::Eco);

        let disk = DiskInfo {
            id: "C:".to_string(),
            name: "System".to_string(),
            mount_path: PathBuf::from("C:\\"),
            source_kind: SourceKind::LocalVolume,
            media_type: DriveMediaType::Ssd,
            total_bytes: 500_000,
            used_bytes: 300_000,
            available_bytes: 200_000,
            purgeable_bytes: 5_000,
            is_system: true,
            is_removable: false,
            is_starred: false,
            filesystem: "NTFS".to_string(),
        };
        state.refresh_volumes(&MockVolumes(vec![disk]));
        assert_eq!(state.volumes.len(), 1);

        let p = PathBuf::from("C:\\Projects");
        state.star_folder(p.clone());
        state.star_folder(p.clone());
        assert_eq!(state.starred_folders.len(), 1);
        assert!(state.unstar_folder(&p));
        assert!(!state.unstar_folder(&p));

        state.on_scan_event(ScanStreamEvent::Started {
            request_id: 1,
            root_path: PathBuf::from("C:\\"),
            is_admin: true,
        });
        state.on_scan_event(ScanStreamEvent::Progress {
            request_id: 1,
            progress: ScanProgress {
                scanned_files: 50,
                files_per_sec: 1200.0,
                ..ScanProgress::default()
            },
        });
        state.on_scan_event(ScanStreamEvent::AccessDenied {
            request_id: 1,
            path: PathBuf::from("C:\\Secret"),
        });
        state.on_scan_event(ScanStreamEvent::BatchNodes {
            request_id: 1,
            nodes: Vec::new(),
        });
        assert_eq!(state.active_scans[0].progress.restricted_count, 1);

        state.on_scan_event(ScanStreamEvent::Completed {
            request_id: 1,
            total_files: 50,
            total_dirs: 5,
            total_allocated_bytes: 1000,
            volume_used_bytes: 3000,
            volume_total_bytes: 5000,
            hidden_space: HiddenSpaceBreakdown::default(),
        });
        assert!(state.active_scans.is_empty());

        let s2 = state.start_scan("D:\\", "Data", false, 1.0, true);
        let s2_dup = state.start_scan("d:/", "Data", false, 2.0, true);
        assert_eq!(s2, s2_dup);
        assert_eq!(state.active_scans.len(), 1);
        assert!(state.cancel_scan(s2));
        assert!(!state.cancel_scan(s2));

        state.on_scan_event(ScanStreamEvent::Error {
            request_id: 5,
            kind: ScanErrorKind::Io,
            message: "Read error".to_string(),
        });
        assert_eq!(state.last_error.as_deref(), Some("Read error"));
        assert!(state.active_error_toast().is_some());
        state.on_scan_event(ScanStreamEvent::Cancelled { request_id: 6 });
        assert!(state.active_info_toast().is_some());
        assert!(state.active_error_toast().is_some());
    }

    #[test]
    fn navigation_breadcrumbs_sidebar_and_shortcuts() {
        let mut state = AppState::default();
        assert!(state.breadcrumbs().is_empty());
        assert!(state.sidebar_items().is_empty());
        assert_eq!(
            state.apply_shortcut(ShortcutAction::SidebarNext),
            ShortcutEffect::None
        );

        let mut tree = ScanTree::new("C:\\Root", SourceKind::Folder);
        let dir = tree
            .add_child(NodeId::ROOT, "BigDir", NodeFlags::DIR, 0, 0)
            .unwrap();
        let _big = tree
            .add_child(dir, "video.mp4", NodeFlags::FILE, 100_000, 100_000)
            .unwrap();
        for i in 0..3 {
            tree.add_child(
                NodeId::ROOT,
                &format!("tiny_{i}.txt"),
                NodeFlags::FILE,
                10,
                10,
            )
            .unwrap();
        }
        tree.recompute_aggregates();
        state.complete_scan_with_tree(1, tree);

        let sidebar = state.sidebar_items();
        assert!(sidebar
            .iter()
            .any(|i| i.is_smaller_group && i.smaller_count == 3));
        assert_eq!(state.navigable_sidebar_node_ids(), vec![dir]);

        state.expand_smaller_objects();
        let expanded = state.sidebar_items();
        assert!(!expanded.iter().any(|i| i.is_smaller_group));
        assert_eq!(state.navigable_sidebar_node_ids().len(), 4);
        state.close_smaller_objects();

        assert_eq!(
            state.apply_shortcut(ShortcutAction::SidebarHome),
            ShortcutEffect::Handled
        );
        assert_eq!(state.selected_node, Some(dir));
        assert_eq!(
            state.apply_shortcut(ShortcutAction::SidebarEnd),
            ShortcutEffect::Handled
        );
        assert_eq!(state.selected_node, Some(dir));
        assert_eq!(
            state.apply_shortcut(ShortcutAction::SidebarNext),
            ShortcutEffect::Handled
        );
        assert_eq!(
            state.apply_shortcut(ShortcutAction::SidebarPrev),
            ShortcutEffect::Handled
        );
        assert_eq!(
            state.apply_shortcut(ShortcutAction::SidebarPageDown),
            ShortcutEffect::Handled
        );
        assert_eq!(
            state.apply_shortcut(ShortcutAction::SidebarPageUp),
            ShortcutEffect::Handled
        );
        assert_eq!(
            state.apply_shortcut(ShortcutAction::ToggleQuickPreview),
            ShortcutEffect::NeedsQuickPreview
        );
        assert_eq!(
            state.apply_shortcut(ShortcutAction::RevealInFileManager),
            ShortcutEffect::NeedsReveal
        );
        assert_eq!(
            state.apply_shortcut(ShortcutAction::StageSelected),
            ShortcutEffect::NeedsStageSelected
        );
        assert_eq!(
            state.apply_shortcut(ShortcutAction::RescanCurrent),
            ShortcutEffect::NeedsRescanCurrent
        );
        assert_eq!(
            state.apply_shortcut(ShortcutAction::RescanAll),
            ShortcutEffect::NeedsRescanAll
        );
        assert_eq!(
            state.apply_shortcut(ShortcutAction::ToggleAltPurgeable),
            ShortcutEffect::Handled
        );
        assert!(state.alt_purgeable_held);

        assert!(state.drill_down(dir, None));
        let crumbs = state.breadcrumbs();
        assert_eq!(crumbs.len(), 2);
        assert!(state.go_back());
        assert!(state.go_forward());
        assert!(state.jump_to_breadcrumb(NodeId::ROOT));
        state.hover_node(Some(dir));
        assert_eq!(state.hovered_node, Some(dir));
        state.select_node(Some(dir));
        assert_eq!(state.selected_node, Some(dir));
        assert_eq!(state.inspected_node(), dir);

        let fail_preview = MockPreview { fail: true };
        assert!(state.open_quick_preview(dir, &fail_preview).is_err());

        assert_eq!(
            state.apply_shortcut(ShortcutAction::ReturnToOverview),
            ShortcutEffect::Handled
        );
        assert!(state.tree.is_none());
    }

    #[test]
    fn scanning_priority_blocks_map_shortcuts_and_cancels_on_escape() {
        let mut state = AppState::default();
        let (tree, big_dir, _, _, _, _) = build_rich_tree(false);
        state.clock.set_preset(MotionPreset::Reduced);
        state.complete_scan_with_tree(1, tree);
        state.select_node(Some(big_dir));

        let sid = state.start_scan("C:\\Root", "Root", false, 0.0, false);
        assert_eq!(state.active_ui_state(), UiStateKind::Scanning);
        assert_eq!(
            state.apply_shortcut(ShortcutAction::StageSelected),
            ShortcutEffect::None
        );
        assert_eq!(
            state.apply_shortcut(ShortcutAction::ToggleQuickPreview),
            ShortcutEffect::None
        );
        assert_eq!(
            state.apply_shortcut(ShortcutAction::ToggleAltPurgeable),
            ShortcutEffect::Handled
        );
        assert_eq!(
            state.apply_shortcut(ShortcutAction::CancelAction),
            ShortcutEffect::Handled
        );
        assert!(state.active_scans.is_empty());
        assert_eq!(state.active_ui_state(), UiStateKind::DiskMapNormal);

        let _ = sid;
        state.start_scan("C:\\Root", "Root", false, 1.0, false);
        assert_eq!(
            state.apply_shortcut(ShortcutAction::ReturnToOverview),
            ShortcutEffect::Handled
        );
        assert!(state.active_scans.is_empty());
        assert!(state.tree.is_none());
    }

    #[test]
    fn owner_filter_restricts_keyboard_navigation_and_history() {
        let mut state = AppState::default();
        let mut tree = ScanTree::new("C:\\Root", SourceKind::Folder);
        let dir_a = tree
            .add_child(NodeId::ROOT, "AliceDir", NodeFlags::DIR, 0, 0)
            .unwrap();
        let file_a = tree
            .add_child(dir_a, "a.bin", NodeFlags::FILE, 5_000, 5_000)
            .unwrap();
        let dir_b = tree
            .add_child(NodeId::ROOT, "BobDir", NodeFlags::DIR, 0, 0)
            .unwrap();
        let file_b = tree
            .add_child(dir_b, "b.bin", NodeFlags::FILE, 9_000, 9_000)
            .unwrap();
        tree.recompute_aggregates();
        let node_count = tree.len();
        state.complete_scan_with_tree(1, tree);

        let mut node_owners = vec![0u16; node_count];
        node_owners[file_a.index()] = 1;
        node_owners[file_b.index()] = 2;
        state.install_tree_owners(
            vec!["Unknown".to_string(), "Alice".to_string(), "Bob".to_string()],
            node_owners,
        );
        assert!(!state.is_owner_filter_active());
        assert!(state.has_visible_children(NodeId::ROOT));

        assert!(state.drill_down(dir_b, None));
        assert!(state.step_up());
        state.toggle_owner(1);
        assert!(state.is_owner_filter_active());
        assert_eq!(state.navigable_sidebar_node_ids(), vec![dir_a]);

        assert_eq!(
            state.apply_shortcut(ShortcutAction::SidebarHome),
            ShortcutEffect::Handled
        );
        assert_eq!(state.selected_node, Some(dir_a));
        assert!(!state.go_back());
        assert!(!state.go_forward());

        state.select_all_owners();
        assert!(!state.is_owner_filter_active());
        state.toggle_owner(2);
        state.clear_all_owners();
        assert!(!state.is_owner_filter_active());
    }

    #[test]
    fn subtree_rescan_preserves_generation_history_and_sibling_collector_entries() {
        let mut state = AppState::default();
        let mut tree = ScanTree::new("C:\\Root", SourceKind::Folder);
        let dir_a = tree
            .add_child(NodeId::ROOT, "Keep", NodeFlags::DIR, 0, 0)
            .unwrap();
        let keep_file = tree
            .add_child(dir_a, "stay.bin", NodeFlags::FILE, 4_000, 4_000)
            .unwrap();
        let dir_b = tree
            .add_child(NodeId::ROOT, "RescanMe", NodeFlags::DIR, 0, 0)
            .unwrap();
        let old_file = tree
            .add_child(dir_b, "old.bin", NodeFlags::FILE, 8_000, 8_000)
            .unwrap();
        tree.recompute_aggregates();
        let gen_id = tree.generation_id();
        state.complete_scan_with_tree(1, tree);

        let policy = MockPolicy {
            protected: HashSet::new(),
        };
        state.stage_node_to_collector(keep_file, &policy, None).unwrap();
        state.stage_node_to_collector(old_file, &policy, None).unwrap();
        assert!(state.drill_down(dir_b, None));

        assert!(!state.apply_subtree_rescan(gen_id + 999, dir_b, Vec::new()));

        let mut new_sub = ScanTree::new("C:\\Root\\RescanMe", SourceKind::Folder);
        let sub_child = new_sub
            .add_child(NodeId::ROOT, "Nested", NodeFlags::DIR, 0, 0)
            .unwrap();
        new_sub
            .add_child(sub_child, "fresh.bin", NodeFlags::FILE, 2_000, 2_000)
            .unwrap();
        new_sub.recompute_aggregates();

        assert!(state.apply_subtree_rescan_from_tree(gen_id, dir_b, &new_sub));
        assert_eq!(state.tree.as_ref().unwrap().generation_id(), gen_id);
        assert_eq!(state.current_root, dir_b);
        assert_eq!(state.history_back, vec![NodeId::ROOT]);
        assert_eq!(state.collector.entries().len(), 1);
        assert!(state.collector.contains_node(keep_file));
        assert_eq!(state.effective_node_bytes(dir_b), 2_000);

        assert!(state.apply_subtree_rescan(
            gen_id,
            dir_b,
            vec![NewNodeSpec {
                name: "replaced.bin".to_string(),
                flags: NodeFlags::FILE,
                allocated_bytes: 1_500,
                logical_bytes: 1_500,
            }],
        ));
        assert_eq!(state.effective_node_bytes(dir_b), 1_500);
    }

    #[test]
    fn delete_report_checks_generation_returns_failed_items_and_queues_rescans() {
        let mut state = AppState::default();
        let mut tree = ScanTree::new("C:\\Root", SourceKind::Folder);
        let dir = tree
            .add_child(NodeId::ROOT, "BusyDir", NodeFlags::DIR, 0, 0)
            .unwrap();
        let f1 = tree
            .add_child(dir, "locked.bin", NodeFlags::FILE, 5_000, 5_000)
            .unwrap();
        let f2 = tree
            .add_child(NodeId::ROOT, "ok.bin", NodeFlags::FILE, 3_000, 3_000)
            .unwrap();
        tree.volume_total_bytes = 100_000;
        tree.volume_used_bytes = 50_000;
        tree.recompute_aggregates();
        let gen_id = tree.generation_id();
        let dir_path = tree.full_path(dir);
        let f2_path = tree.full_path(f2);
        let _ = f1;
        state.complete_scan_with_tree(1, tree);

        let policy = MockPolicy {
            protected: HashSet::new(),
        };
        state.stage_node_to_collector(dir, &policy, None).unwrap();
        state.stage_node_to_collector(f2, &policy, None).unwrap();
        state
            .collector
            .lock_entries_for_task_in_tree(10, state.tree.as_ref().unwrap());

        let stale_report = DeleteBatchReport {
            succeeded: vec![f2_path.clone()],
            failed: Vec::new(),
            total_freed_bytes: 3_000,
        };
        state.apply_delete_report_for_task(None, Some(gen_id + 1), &stale_report, &[]);
        assert!(!state.tree.as_ref().unwrap().node(f2).unwrap().flags.is_removed());

        let real_report = DeleteBatchReport {
            succeeded: vec![f2_path.clone()],
            failed: vec![(dir_path.clone(), "File in use".to_string())],
            total_freed_bytes: 3_000,
        };
        state.apply_delete_report_for_task(
            Some(10),
            Some(gen_id),
            &real_report,
            std::slice::from_ref(&dir_path),
        );
        assert!(state.tree.as_ref().unwrap().node(f2).unwrap().flags.is_removed());
        assert_eq!(state.tree.as_ref().unwrap().volume_used_bytes, 47_000);
        assert_eq!(state.collector.entries().len(), 1);
        assert_eq!(state.collector.entries()[0].path, dir_path);
        assert_eq!(state.failure_history.len(), 1);
        assert!(state.latest_failure_report().is_some());

        let rescans = state.take_pending_subtree_rescans();
        assert_eq!(rescans, vec![dir_path.clone()]);
        assert!(state.take_pending_subtree_rescans().is_empty());

        let retry = state.retry_failed_items();
        assert_eq!(retry.len(), 1);
        assert_eq!(retry[0].0, dir_path);
        assert!(state.active_error_toast().is_none());

        let rich = RichError::new(
            RichErrorCode::DiskFullEnospc,
            ErrorSubsystem::BackupCopy,
            OperationStage::WriteStagingStream,
            FailureSide::Destination,
            "err.full",
            "rem.free",
        );
        state.record_failure_report("backup", 0, 0, Vec::new(), Some(rich.clone()));
        assert_eq!(state.last_rich_error, Some(rich));
        state.clear_failure_history();
        assert!(state.failure_history.is_empty());
        assert!(state.last_rich_error.is_none());
    }

    #[test]
    fn tick_with_outcome_reports_countdown_fired() {
        let mut state = AppState::default();
        let (tree, _, file_a, _, _, _) = build_rich_tree(false);
        state.complete_scan_with_tree(1, tree);
        let policy = MockPolicy {
            protected: HashSet::new(),
        };
        state.stage_node_to_collector(file_a, &policy, None).unwrap();
        assert!(state.collector.start_delete_countdown());

        let mut fired = false;
        for _ in 0..105 {
            let outcome = state.tick_with_outcome(0.1);
            if outcome.delete_countdown_fired {
                fired = true;
                break;
            }
        }
        assert!(fired);
    }

    #[test]
    fn execute_staged_deletion_updates_tree_and_handles_partial_errors() {
        let dir = std::env::temp_dir().join(format!(
            "troy_state_del_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let real_file = dir.join("delete_me.bin");
        std::fs::write(&real_file, vec![0u8; 1024]).unwrap();

        let mut tree = ScanTree::new(&dir, SourceKind::Folder);
        let f_ok = tree
            .add_child(NodeId::ROOT, "delete_me.bin", NodeFlags::FILE, 1024, 1024)
            .unwrap();
        let f_missing = tree
            .add_child(NodeId::ROOT, "missing.bin", NodeFlags::FILE, 2048, 2048)
            .unwrap();
        tree.recompute_aggregates();

        let policy = MockPolicy {
            protected: HashSet::new(),
        };
        let trash = MockTrash {
            moved: Mutex::new(Vec::new()),
        };
        let deletion_service = DeletionService;

        let mut state = AppState::default();
        state.complete_scan_with_tree(1, tree);
        let rev_before = state.tree_revision;

        state.stage_node_to_collector(f_ok, &policy, None).unwrap();
        state
            .stage_node_to_collector(f_missing, &policy, None)
            .unwrap();

        let report = state.execute_staged_deletion(
            DeleteMode::SystemTrash,
            &policy,
            &trash,
            &deletion_service,
        );
        assert_eq!(report.succeeded.len(), 2);
        assert!(state.tree_revision > rev_before);
        assert_eq!(trash.moved.lock().unwrap().len(), 2);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sidebar_marker_variants() {
        assert_eq!(
            SidebarMarker::from_flags(NodeFlags::DIR),
            SidebarMarker::Folder
        );
        assert_eq!(
            SidebarMarker::from_flags(NodeFlags::FILE),
            SidebarMarker::File
        );
        assert_eq!(
            SidebarMarker::from_flags(NodeFlags::HARDLINK_PRIMARY),
            SidebarMarker::HardLinkPrimary
        );
        assert_eq!(
            SidebarMarker::from_flags(NodeFlags::HARDLINK_SECONDARY),
            SidebarMarker::HardLinkSecondary
        );
        assert_eq!(
            SidebarMarker::from_flags(NodeFlags::SYMLINK),
            SidebarMarker::Symlink
        );
        assert_eq!(
            SidebarMarker::from_flags(NodeFlags::HIDDEN_SPACE),
            SidebarMarker::HiddenSpace
        );
        assert_eq!(
            SidebarMarker::from_flags(NodeFlags::RESTRICTED),
            SidebarMarker::Restricted
        );
    }

    #[test]
    fn edge_case_navigation_and_shortcut_branches() {
        let mut state = AppState::default();
        assert!(!state.drill_down(NodeId::ROOT, None));
        assert!(!state.step_up());
        assert!(!state.go_back());
        assert!(!state.go_forward());
        assert!(!state.jump_to_breadcrumb(NodeId::ROOT));
        assert_eq!(
            state.apply_shortcut(ShortcutAction::DrillDown),
            ShortcutEffect::None
        );
        assert_eq!(
            state.apply_shortcut(ShortcutAction::StepUp),
            ShortcutEffect::None
        );
        assert_eq!(
            state.apply_shortcut(ShortcutAction::HistoryBack),
            ShortcutEffect::None
        );
        assert_eq!(
            state.apply_shortcut(ShortcutAction::HistoryForward),
            ShortcutEffect::None
        );
        assert_eq!(
            state.apply_shortcut(ShortcutAction::ToggleQuickPreview),
            ShortcutEffect::None
        );
        assert_eq!(
            state.apply_shortcut(ShortcutAction::StageSelected),
            ShortcutEffect::None
        );
        assert_eq!(
            state.apply_shortcut(ShortcutAction::TriggerDelete),
            ShortcutEffect::None
        );
        assert_eq!(
            state.apply_shortcut(ShortcutAction::CancelAction),
            ShortcutEffect::None
        );
        assert_eq!(
            state.apply_shortcut(ShortcutAction::ToggleCollector),
            ShortcutEffect::Handled
        );
        assert!(state.collector.is_expanded());
        assert!(state
            .stage_node_to_collector(
                NodeId::ROOT,
                &MockPolicy {
                    protected: HashSet::new(),
                },
                None
            )
            .is_err());
        assert!(state
            .open_quick_preview(NodeId::ROOT, &MockPreview { fail: false })
            .is_err());

        let sid = state.start_scan("C:\\Old", "Old", false, 0.0, false);
        state.on_scan_event(ScanStreamEvent::Started {
            request_id: sid,
            root_path: PathBuf::from("C:\\New"),
            is_admin: true,
        });
        assert_eq!(state.active_scans[0].target_path, PathBuf::from("C:\\New"));
        assert!(state.active_scans[0].is_admin);

        let mut tree = ScanTree::new("C:\\Root", SourceKind::Folder);
        let dir = tree
            .add_child(NodeId::ROOT, "Docs", NodeFlags::DIR, 0, 0)
            .unwrap();
        tree.add_child(dir, "doc.pdf", NodeFlags::FILE, 50_000, 50_000)
            .unwrap();
        let file = tree
            .add_child(NodeId::ROOT, "big.bin", NodeFlags::FILE, 100_000, 100_000)
            .unwrap();
        tree.add_child(NodeId::ROOT, "t1", NodeFlags::FILE, 10, 10)
            .unwrap();
        tree.add_child(NodeId::ROOT, "t2", NodeFlags::FILE, 10, 10)
            .unwrap();
        tree.recompute_aggregates();
        state.complete_scan_with_tree(sid, tree);

        let items = state.sidebar_items();
        assert!(!items.iter().any(|i| i.is_smaller_group));
        assert_eq!(items.len(), 4);

        assert!(!state.drill_down(NodeId(999), None));
        assert!(!state.drill_down(NodeId::ROOT, None));
        assert!(!state.drill_down(file, None));
        assert!(!state.jump_to_breadcrumb(NodeId::ROOT));
        state.select_node(Some(dir));
        assert_eq!(
            state.apply_shortcut(ShortcutAction::DrillDown),
            ShortcutEffect::Handled
        );
        assert_eq!(state.current_root, dir);
        assert_eq!(
            state.apply_shortcut(ShortcutAction::StepUp),
            ShortcutEffect::Handled
        );
        assert_eq!(
            state.apply_shortcut(ShortcutAction::HistoryBack),
            ShortcutEffect::Handled
        );
        assert_eq!(
            state.apply_shortcut(ShortcutAction::HistoryForward),
            ShortcutEffect::Handled
        );

        state
            .open_quick_preview(file, &MockPreview { fail: false })
            .unwrap();
        assert_eq!(
            state.apply_shortcut(ShortcutAction::ToggleQuickPreview),
            ShortcutEffect::Handled
        );
        assert!(state.preview.is_none());
        state
            .open_quick_preview(file, &MockPreview { fail: false })
            .unwrap();
        assert_eq!(
            state.apply_shortcut(ShortcutAction::CancelAction),
            ShortcutEffect::Handled
        );
        state.expand_smaller_objects();
        assert_eq!(
            state.apply_shortcut(ShortcutAction::CancelAction),
            ShortcutEffect::Handled
        );
        assert!(state.smaller_objects_parent.is_none());

        state
            .stage_node_to_collector(
                file,
                &MockPolicy {
                    protected: HashSet::new(),
                },
                None,
            )
            .unwrap();
        assert_eq!(
            state.apply_shortcut(ShortcutAction::TriggerDelete),
            ShortcutEffect::Handled
        );
        assert!(state.collector.is_countdown_active());

        struct FailTrash;
        impl TrashProvider for FailTrash {
            fn move_to_trash(&self, _path: &Path) -> Result<(), String> {
                Err("File is locked".to_string())
            }
        }
        let report = state.execute_staged_deletion(
            DeleteMode::SystemTrash,
            &MockPolicy {
                protected: HashSet::new(),
            },
            &FailTrash,
            &DeletionService,
        );
        assert_eq!(report.failed.len(), 1);
        assert!(state.toast.as_ref().unwrap().is_error);
        assert!(state.active_error_toast().is_some());
    }

    #[test]
    fn owner_filter_root_fallback_collapse_arc_and_toast_expiration() {
        let mut state = AppState::default();
        assert!(!state.apply_subtree_rescan(1, NodeId::ROOT, Vec::new()));
        assert!(!state.apply_subtree_rescan_from_tree(
            1,
            NodeId::ROOT,
            &ScanTree::new("C:\\Empty", SourceKind::Folder)
        ));
        assert!(!state.has_visible_children(NodeId::ROOT));
        assert!(!state.cancel_all_scans());

        let mut tree = ScanTree::new("C:\\Root", SourceKind::Folder);
        let dir_a = tree
            .add_child(NodeId::ROOT, "Alpha", NodeFlags::DIR, 0, 0)
            .unwrap();
        let file_a = tree
            .add_child(dir_a, "a.bin", NodeFlags::FILE, 4_000, 4_000)
            .unwrap();
        let dir_b = tree
            .add_child(NodeId::ROOT, "Beta", NodeFlags::DIR, 0, 0)
            .unwrap();
        let file_b = tree
            .add_child(dir_b, "b.bin", NodeFlags::FILE, 6_000, 6_000)
            .unwrap();
        tree.recompute_aggregates();
        let gen_id = tree.generation_id();
        let node_count = tree.len();
        let dir_b_path = tree.full_path(dir_b);
        state.complete_scan_with_tree(1, tree);

        assert!(!state.apply_subtree_rescan(gen_id, NodeId(999), Vec::new()));
        assert!(!state.apply_subtree_rescan(gen_id, file_a, Vec::new()));
        assert!(!state.apply_subtree_rescan_from_tree(
            gen_id + 1,
            dir_a,
            &ScanTree::new("C:\\Root\\Alpha", SourceKind::Folder)
        ));
        assert!(!state.apply_subtree_rescan_from_tree(
            gen_id,
            file_a,
            &ScanTree::new("C:\\Root\\Alpha", SourceKind::Folder)
        ));

        let mut node_owners = vec![0u16; node_count];
        node_owners[file_a.index()] = 1;
        node_owners[file_b.index()] = 2;
        state.install_tree_owners(
            vec!["Unknown".to_string(), "Alice".to_string(), "Bob".to_string()],
            node_owners,
        );

        assert!(state.drill_down(dir_b, None));
        state.select_node(Some(file_b));
        state.hover_node(Some(file_b));
        state.toggle_owner(1);
        assert_eq!(state.current_root, NodeId::ROOT);
        assert_eq!(state.selected_node, None);
        assert_eq!(state.hovered_node, None);
        state.clear_all_owners();

        let policy = MockPolicy {
            protected: HashSet::new(),
        };
        state
            .stage_node_to_collector(
                file_a,
                &policy,
                Some((
                    Point2 { x: 0.0, y: 0.0 },
                    Point2 { x: 10.0, y: 10.0 },
                    Point2 { x: 20.0, y: 0.0 },
                )),
            )
            .unwrap();
        assert!(state.collector.start_delete_countdown());
        assert!(state.collector.cancel_delete());
        let outcome = state.tick_with_outcome(0.05);
        assert!(!outcome.delete_countdown_fired);

        assert!(state.drill_down(dir_b, None));
        let del_report = DeleteBatchReport {
            succeeded: vec![dir_b_path],
            failed: Vec::new(),
            total_freed_bytes: 6_000,
        };
        state.apply_delete_report(&del_report);
        assert_eq!(state.current_root, NodeId::ROOT);

        let rich = RichError::new(
            RichErrorCode::AccessDenied,
            ErrorSubsystem::DeletionEngine,
            OperationStage::UnlinkPermanent,
            FailureSide::Source,
            "err.denied",
            "rem.admin",
        );
        state.record_failure_report(
            "delete",
            0,
            0,
            vec![OperationFailureItem::new(
                "C:\\Root\\x",
                "Denied",
                Some(rich.clone()),
            )],
            None,
        );
        assert_eq!(state.last_rich_error, Some(rich));

        state.set_toast(ToastMessage::error("Err"));
        state.set_toast(ToastMessage::info("Info"));
        for _ in 0..60 {
            state.tick_with_outcome(0.1);
        }
        assert!(state.toast.is_none());
        assert!(state.error_toast.is_none());
    }
}
