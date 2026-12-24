//! Collector staging state, ancestor/descendant deduplication, path safety checks,
//! and the 5-second Orbital Fuse deletion countdown timer.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use troy_model::{CollectorEntry, CollectorRejectReason, CollectorSummary, NodeId, ScanTree};
use troy_platform::SystemPathsPolicy;

/// Duration of the cancellable Orbital Fuse countdown before deletion executes.
pub const DELETE_COUNTDOWN_SECS: f32 = 10.0;

/// Sortable column in the expanded Collector table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CollectorSortColumn {
    FullPath,
    Created,
    Modified,
    #[default]
    Size,
}

type InFlightTaskItems = (u64, Vec<(Option<NodeId>, PathBuf)>);

/// State of the Collector staging dock and its deletion countdown.
#[derive(Debug, Clone, Default)]
pub struct CollectorState {
    entries: Vec<CollectorEntry>,
    staged_ids: HashSet<NodeId>,
    in_flight: Vec<InFlightTaskItems>,
    in_flight_ids: HashSet<NodeId>,
    revision: u64,
    expanded: bool,
    countdown_remaining_sec: Option<f32>,
    last_rejected_reason: Option<CollectorRejectReason>,
    delete_cancelled_flash: bool,
    pub search_query: String,
    pub sort_column: CollectorSortColumn,
    pub sort_ascending: bool,
}

impl CollectorState {
    /// Creates an empty, collapsed Collector.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Toggles sort on `column` (reversing direction if already active, otherwise
    /// defaulting to descending for size/dates and ascending for full path).
    pub fn toggle_sort(&mut self, column: CollectorSortColumn) {
        if self.sort_column == column {
            self.sort_ascending = !self.sort_ascending;
        } else {
            self.sort_column = column;
            self.sort_ascending = matches!(column, CollectorSortColumn::FullPath);
        }
    }

    /// Returns entries filtered by `search_query` and sorted by `(sort_column, sort_ascending)`.
    #[must_use]
    pub fn filtered_sorted_entries(&self) -> Vec<&CollectorEntry> {
        let query = self.search_query.trim().to_lowercase();
        let mut list: Vec<&CollectorEntry> = self
            .entries
            .iter()
            .filter(|e| {
                if query.is_empty() {
                    return true;
                }
                e.path.to_string_lossy().to_lowercase().contains(&query)
                    || e.name.to_lowercase().contains(&query)
            })
            .collect();

        list.sort_by(|a, b| {
            let ord = match self.sort_column {
                CollectorSortColumn::FullPath => a
                    .path
                    .to_string_lossy()
                    .to_lowercase()
                    .cmp(&b.path.to_string_lossy().to_lowercase()),
                CollectorSortColumn::Created => a.created_unix_secs.cmp(&b.created_unix_secs),
                CollectorSortColumn::Modified => a.modified_unix_secs.cmp(&b.modified_unix_secs),
                CollectorSortColumn::Size => a.allocated_bytes.cmp(&b.allocated_bytes),
            };
            let ord = if self.sort_ascending {
                ord
            } else {
                ord.reverse()
            };
            ord.then_with(|| a.path.cmp(&b.path))
        });

        list
    }

    /// Returns the currently staged entries.
    #[must_use]
    pub fn entries(&self) -> &[CollectorEntry] {
        &self.entries
    }

    /// Returns `true` if no entries are staged.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns `true` if the Collector drawer is expanded.
    #[must_use]
    pub const fn is_expanded(&self) -> bool {
        self.expanded
    }

    /// Toggles the expanded/collapsed state of the Collector drawer.
    pub fn toggle_expanded(&mut self) {
        self.expanded = !self.expanded;
    }

    /// Explicitly sets the expanded state of the Collector drawer.
    pub fn set_expanded(&mut self, expanded: bool) {
        self.expanded = expanded;
    }

    /// Returns the remaining countdown seconds when Orbital Fuse is active.
    #[must_use]
    pub const fn countdown_remaining_sec(&self) -> Option<f32> {
        self.countdown_remaining_sec
    }

    /// Returns `true` while the 5-second deletion countdown is running.
    #[must_use]
    pub const fn is_countdown_active(&self) -> bool {
        self.countdown_remaining_sec.is_some()
    }

    /// Returns the countdown progress in `[0.0, 1.0]` (`0.0` at start, `1.0` when expired).
    #[must_use]
    pub fn countdown_progress(&self) -> f32 {
        match self.countdown_remaining_sec {
            Some(rem) => (1.0 - rem / DELETE_COUNTDOWN_SECS).clamp(0.0, 1.0),
            None => 0.0,
        }
    }

    /// Returns the most recent rejection reason, if any.
    #[must_use]
    pub const fn last_rejected_reason(&self) -> Option<CollectorRejectReason> {
        self.last_rejected_reason
    }

    /// Clears the last rejection indicator.
    pub fn clear_rejected_reason(&mut self) {
        self.last_rejected_reason = None;
    }

    /// Returns `true` immediately after a countdown was cancelled by the user.
    #[must_use]
    pub const fn delete_cancelled_flash(&self) -> bool {
        self.delete_cancelled_flash
    }

    /// Clears the `DeleteCancelled` UI flash flag.
    pub fn clear_delete_cancelled_flash(&mut self) {
        self.delete_cancelled_flash = false;
    }

    /// Computes aggregate item count, directory/file counts, and byte totals.
    #[must_use]
    pub fn summary(&self) -> CollectorSummary {
        CollectorSummary::from_entries(&self.entries)
    }

    /// Monotonic revision bumped whenever staged or in-flight items change (O(1) change detection).
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }

    /// Checks whether a node ID is currently staged (O(1)).
    #[must_use]
    pub fn contains_node(&self, node_id: NodeId) -> bool {
        self.staged_ids.contains(&node_id)
    }

    /// Return the staged item responsible for this node, including a queued parent.
    #[must_use]
    pub fn covering_node(&self, tree: &ScanTree, mut id: NodeId) -> Option<NodeId> {
        if self.staged_ids.is_empty() {
            return None;
        }
        loop {
            if self.staged_ids.contains(&id) {
                return Some(id);
            }
            id = tree.node(id)?.parent?;
        }
    }

    fn rebuild_staged_ids(&mut self) {
        self.staged_ids.clear();
        for e in &self.entries {
            if let Some(id) = e.node_id {
                self.staged_ids.insert(id);
            }
        }
        self.revision = self.revision.wrapping_add(1);
    }

    fn rebuild_in_flight_ids(&mut self) {
        self.in_flight_ids.clear();
        for (_, items) in &self.in_flight {
            for (id, _) in items {
                if let Some(id) = id {
                    self.in_flight_ids.insert(*id);
                }
            }
        }
        self.revision = self.revision.wrapping_add(1);
    }

    /// Moves all currently staged entries out of the active Collector and locks them
    /// as in-flight under `task_id` (rendered in pale orange and non-clickable until finished).
    pub fn lock_entries_for_task(&mut self, task_id: u64) {
        if self.entries.is_empty() {
            return;
        }
        let locked: Vec<(Option<NodeId>, PathBuf)> = self
            .entries
            .drain(..)
            .map(|e| (e.node_id, e.path))
            .collect();
        self.staged_ids.clear();
        for (id, _) in &locked {
            if let Some(id) = id {
                self.in_flight_ids.insert(*id);
            }
        }
        self.in_flight.push((task_id, locked));
        self.revision = self.revision.wrapping_add(1);
        self.expanded = false;
        self.countdown_remaining_sec = None;
        self.last_rejected_reason = None;
        self.delete_cancelled_flash = false;
    }

    /// Retains in-flight locks only for tasks whose IDs are still active (non-terminal).
    pub fn retain_in_flight_tasks(&mut self, active_task_ids: &[u64]) {
        let before = self.in_flight.len();
        self.in_flight
            .retain(|(id, _)| active_task_ids.contains(id));
        if self.in_flight.len() != before {
            self.rebuild_in_flight_ids();
        }
    }

    /// Checks whether `node_id` is directly locked in an active background task (O(1)).
    #[must_use]
    pub fn is_node_in_flight(&self, node_id: NodeId) -> bool {
        self.in_flight_ids.contains(&node_id)
    }

    /// Returns the in-flight item covering `id` (itself or an ancestor), if any.
    #[must_use]
    pub fn covering_in_flight_node(&self, tree: &ScanTree, mut id: NodeId) -> Option<NodeId> {
        if self.in_flight_ids.is_empty() {
            return None;
        }
        loop {
            if self.in_flight_ids.contains(&id) {
                return Some(id);
            }
            id = tree.node(id)?.parent?;
        }
    }

    /// Returns all `NodeId`s currently locked in active background tasks.
    #[must_use]
    pub fn in_flight_node_ids(&self) -> Vec<NodeId> {
        self.in_flight
            .iter()
            .flat_map(|(_, items)| items.iter().filter_map(|(id, _)| *id))
            .collect()
    }

    /// Returns `(path, node_id)` pairs for all items currently locked in active background tasks.
    #[must_use]
    pub fn in_flight_entries(&self) -> Vec<(PathBuf, Option<NodeId>)> {
        self.in_flight
            .iter()
            .flat_map(|(_, items)| items.iter().map(|(id, p)| (p.clone(), *id)))
            .collect()
    }

    /// IDs are local to a scan. Retain only matching paths and refresh their sizes.
    pub(crate) fn rebind(&mut self, tree: &ScanTree) {
        self.cancel_delete();
        self.last_rejected_reason = None;
        self.entries.retain_mut(|entry| {
            let Ok(relative) = entry.path.strip_prefix(&tree.root_path) else {
                return false;
            };
            let mut id = NodeId::ROOT;
            for part in relative {
                let Some(child) = tree.children(id).find(|&child| part == tree.name(child)) else {
                    return false;
                };
                id = child;
            }
            let Some(node) = tree.node(id) else {
                return false;
            };
            if id == NodeId::ROOT
                || node.flags.is_dir() != entry.is_dir
                || node.flags.is_hidden_space()
                || node.flags.is_hardlink_secondary()
                || node.flags.is_protected()
                || node.flags.is_removed()
            {
                return false;
            }
            entry.node_id = Some(id);
            entry.flags = node.flags;
            entry.allocated_bytes = node.allocated_bytes;
            entry.logical_bytes = node.logical_bytes;
            true
        });
        if self.is_empty() {
            self.expanded = false;
        }
        self.rebuild_staged_ids();
    }

    /// Checks whether a filesystem path is currently staged.
    #[must_use]
    pub fn contains_path(&self, path: &Path) -> bool {
        self.entries.iter().any(|e| e.path == path)
    }

    /// Stages a node from `tree` into the Collector after validating safety rules.
    ///
    /// - Rejects missing/removed nodes (`NotFound`).
    /// - Rejects `HIDDEN_SPACE` virtual nodes (`HiddenSpaceVirtual`).
    /// - Rejects `HARDLINK_SECONDARY` nodes (`SecondaryHardLink`).
    /// - Rejects protected paths reported by `policy` or `NodeFlags::PROTECTED` (`ProtectedSystemPath`).
    /// - Rejects duplicates and descendants of an already staged ancestor (`AlreadyCoveredByAncestor`).
    /// - Automatically absorbs (deduplicates) already staged descendants when staging their ancestor.
    pub fn stage(
        &mut self,
        tree: &ScanTree,
        node_id: NodeId,
        policy: &dyn SystemPathsPolicy,
    ) -> Result<&CollectorEntry, CollectorRejectReason> {
        if self.covering_in_flight_node(tree, node_id).is_some() {
            self.last_rejected_reason = Some(CollectorRejectReason::AlreadyCoveredByAncestor);
            return Err(CollectorRejectReason::AlreadyCoveredByAncestor);
        }
        let Some(node) = tree.node(node_id) else {
            self.last_rejected_reason = Some(CollectorRejectReason::NotFound);
            return Err(CollectorRejectReason::NotFound);
        };
        if node.flags.is_removed() {
            self.last_rejected_reason = Some(CollectorRejectReason::NotFound);
            return Err(CollectorRejectReason::NotFound);
        }
        if node.flags.is_hidden_space() {
            self.last_rejected_reason = Some(CollectorRejectReason::HiddenSpaceVirtual);
            return Err(CollectorRejectReason::HiddenSpaceVirtual);
        }
        if node.flags.is_hardlink_secondary() {
            self.last_rejected_reason = Some(CollectorRejectReason::SecondaryHardLink);
            return Err(CollectorRejectReason::SecondaryHardLink);
        }
        if node.flags.is_protected() {
            self.last_rejected_reason = Some(CollectorRejectReason::ProtectedSystemPath);
            return Err(CollectorRejectReason::ProtectedSystemPath);
        }

        let path = tree.full_path(node_id);
        if let Err(reason) = policy.check(&path) {
            self.last_rejected_reason = Some(reason);
            return Err(reason);
        }

        // Fast O(depth) rejection for duplicate or descendant of any already staged ancestor.
        if self.covering_node(tree, node_id).is_some() {
            self.last_rejected_reason = Some(CollectorRejectReason::AlreadyCoveredByAncestor);
            return Err(CollectorRejectReason::AlreadyCoveredByAncestor);
        }

        // Absorb already staged descendants when adding an ancestor folder.
        let mut absorbed = false;
        if node.flags.is_dir() && !self.entries.is_empty() {
            let before = self.entries.len();
            self.entries
                .retain(|existing| !is_strict_descendant(&existing.path, &path));
            absorbed = self.entries.len() != before;
        }

        let (created_unix_secs, modified_unix_secs) = query_timestamps(&path);
        let entry = CollectorEntry {
            node_id: Some(node_id),
            path,
            name: tree.name(node_id).to_string(),
            allocated_bytes: node.allocated_bytes,
            logical_bytes: node.logical_bytes,
            is_dir: node.flags.is_dir(),
            flags: node.flags,
            created_unix_secs,
            modified_unix_secs,
        };

        self.last_rejected_reason = None;
        self.delete_cancelled_flash = false;
        self.entries.push(entry);
        if absorbed {
            self.rebuild_staged_ids();
        } else {
            self.staged_ids.insert(node_id);
            self.revision = self.revision.wrapping_add(1);
        }
        Ok(self.entries.last().expect("just pushed"))
    }

    /// Explicitly records rejection when the user attempts to drag the whole
    /// `…smaller objects…` virtual group into the Collector.
    pub fn reject_smaller_objects_group(&mut self) -> CollectorRejectReason {
        self.last_rejected_reason = Some(CollectorRejectReason::SmallerObjectsGroup);
        CollectorRejectReason::SmallerObjectsGroup
    }

    /// Removes the entry matching `node_id`. Returns `true` if an item was removed.
    pub fn unstage(&mut self, node_id: NodeId) -> bool {
        if !self.staged_ids.remove(&node_id) {
            return false;
        }
        self.entries.retain(|e| e.node_id != Some(node_id));
        self.revision = self.revision.wrapping_add(1);
        self.last_rejected_reason = None;
        if self.entries.is_empty() {
            self.countdown_remaining_sec = None;
            self.expanded = false;
        }
        true
    }

    /// Removes the entry matching `path`. Returns `true` if an item was removed.
    pub fn unstage_path(&mut self, path: &Path) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.path != path);
        let changed = self.entries.len() != before;
        if changed {
            self.rebuild_staged_ids();
        }
        if self.entries.is_empty() {
            self.countdown_remaining_sec = None;
            self.expanded = false;
        }
        changed
    }

    /// Clears all staged items and cancels any active countdown.
    pub fn clear(&mut self) {
        if !self.entries.is_empty() {
            self.entries.clear();
            self.staged_ids.clear();
            self.revision = self.revision.wrapping_add(1);
        }
        self.expanded = false;
        self.countdown_remaining_sec = None;
        self.last_rejected_reason = None;
        self.delete_cancelled_flash = false;
    }

    /// Starts the 5-second Orbital Fuse countdown.
    ///
    /// Guards against double-triggering: returns `false` if the Collector is empty
    /// or if a countdown is already running.
    pub fn start_delete_countdown(&mut self) -> bool {
        if self.entries.is_empty() || self.countdown_remaining_sec.is_some() {
            return false;
        }
        self.delete_cancelled_flash = false;
        self.last_rejected_reason = None;
        self.countdown_remaining_sec = Some(DELETE_COUNTDOWN_SECS);
        true
    }

    /// Cancels an active Orbital Fuse countdown without touching staged entries.
    ///
    /// Returns `true` if a countdown was active and cancelled.
    pub fn cancel_delete(&mut self) -> bool {
        if self.countdown_remaining_sec.take().is_some() {
            self.delete_cancelled_flash = true;
            true
        } else {
            false
        }
    }

    /// Advances the countdown timer by `dt_sec`.
    ///
    /// Returns `true` exactly once when the timer reaches `0.0` and real deletion
    /// should begin.
    pub fn tick_countdown(&mut self, dt_sec: f32) -> bool {
        let Some(rem) = self.countdown_remaining_sec.as_mut() else {
            return false;
        };
        if !dt_sec.is_finite() || dt_sec <= 0.0 {
            return false;
        }
        *rem = (*rem - dt_sec).max(0.0);
        if *rem <= 0.0 {
            self.countdown_remaining_sec = None;
            return true;
        }
        false
    }

    /// Extracts all `(path, allocated_bytes)` pairs staged for deletion.
    #[must_use]
    pub fn staged_paths_with_sizes(&self) -> Vec<(PathBuf, u64)> {
        self.entries
            .iter()
            .map(|e| (e.path.clone(), e.allocated_bytes))
            .collect()
    }
}

fn query_timestamps(path: &Path) -> (Option<i64>, Option<i64>) {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return (None, None);
    };
    let to_secs = |res: std::io::Result<std::time::SystemTime>| -> Option<i64> {
        let t = res.ok()?;
        match t.duration_since(UNIX_EPOCH) {
            Ok(d) => i64::try_from(d.as_secs()).ok(),
            Err(e) => i64::try_from(e.duration().as_secs()).ok().map(|s| -s),
        }
    };
    (to_secs(meta.created()), to_secs(meta.modified()))
}

/// Returns `true` if `candidate` is strictly beneath `ancestor`.
fn is_strict_descendant(candidate: &Path, ancestor: &Path) -> bool {
    let mut anc_comps = ancestor.components();
    let mut cand_comps = candidate.components();
    loop {
        match (anc_comps.next(), cand_comps.next()) {
            (None, Some(_)) => return true,
            (None, None) => return false,
            (Some(a), Some(c)) if components_eq(a, c) => continue,
            _ => return false,
        }
    }
}

fn components_eq(a: Component<'_>, b: Component<'_>) -> bool {
    #[cfg(windows)]
    {
        a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use troy_model::{NodeFlags, SourceKind};

    use super::*;

    struct TestPolicy {
        protected: HashSet<PathBuf>,
    }

    impl SystemPathsPolicy for TestPolicy {
        fn check(&self, path: &Path) -> Result<(), CollectorRejectReason> {
            if self.protected.contains(path) {
                Err(CollectorRejectReason::ProtectedSystemPath)
            } else {
                Ok(())
            }
        }
    }

    fn sample_tree() -> (ScanTree, NodeId, NodeId, NodeId, NodeId, NodeId, NodeId) {
        let mut tree = ScanTree::new("C:\\Data", SourceKind::Folder);
        let dir = tree
            .add_child(NodeId::ROOT, "Projects", NodeFlags::DIR, 0, 0)
            .unwrap();
        let child_file = tree
            .add_child(dir, "build.log", NodeFlags::FILE, 1000, 1000)
            .unwrap();
        let other = tree
            .add_child(NodeId::ROOT, "temp.iso", NodeFlags::FILE, 5000, 5000)
            .unwrap();
        let hidden = tree
            .add_child(
                NodeId::ROOT,
                "Hidden Space",
                NodeFlags::HIDDEN_SPACE,
                2000,
                2000,
            )
            .unwrap();
        let secondary = tree
            .add_child(NodeId::ROOT, "hardlink_2", NodeFlags::FILE, 0, 0)
            .unwrap();
        tree.node_mut(secondary)
            .unwrap()
            .flags
            .insert(NodeFlags::HARDLINK_SECONDARY);
        let protected = tree
            .add_child(NodeId::ROOT, "sys", NodeFlags::DIR, 500, 500)
            .unwrap();
        tree.node_mut(protected)
            .unwrap()
            .flags
            .insert(NodeFlags::PROTECTED);
        tree.recompute_aggregates();
        (tree, dir, child_file, other, hidden, secondary, protected)
    }

    #[test]
    fn marked_subtrees_follow_paths_across_scans() {
        let (tree, dir, child, _, _, _, _) = sample_tree();
        let mut collector = CollectorState::new();
        let policy = TestPolicy {
            protected: HashSet::new(),
        };
        collector.stage(&tree, dir, &policy).unwrap();
        assert_eq!(collector.covering_node(&tree, child), Some(dir));
        let mut next = ScanTree::new(&tree.root_path, SourceKind::Folder);
        let other = next
            .add_child(NodeId::ROOT, "Unrelated", NodeFlags::DIR, 0, 0)
            .unwrap();
        assert_eq!(other, dir);
        let new_id = next
            .add_child(NodeId::ROOT, "Projects", NodeFlags::DIR, 100, 100)
            .unwrap();
        collector.rebind(&next);
        assert_eq!(collector.covering_node(&next, other), None);
        assert_eq!(collector.covering_node(&next, new_id), Some(new_id));
        assert_eq!(collector.summary().total_allocated_bytes, 100);
        collector.rebind(&ScanTree::new("Elsewhere", SourceKind::Folder));
        assert!(collector.is_empty());
    }

    #[test]
    fn stage_rejects_invalid_and_protected_items() {
        let (tree, _dir, _child, other, hidden, secondary, protected) = sample_tree();
        let mut protected_set = HashSet::new();
        protected_set.insert(tree.full_path(other));
        let policy = TestPolicy {
            protected: protected_set,
        };
        let mut collector = CollectorState::new();

        assert_eq!(
            collector.stage(&tree, NodeId(999), &policy),
            Err(CollectorRejectReason::NotFound)
        );
        assert_eq!(
            collector.stage(&tree, hidden, &policy),
            Err(CollectorRejectReason::HiddenSpaceVirtual)
        );
        assert_eq!(
            collector.stage(&tree, secondary, &policy),
            Err(CollectorRejectReason::SecondaryHardLink)
        );
        assert_eq!(
            collector.stage(&tree, protected, &policy),
            Err(CollectorRejectReason::ProtectedSystemPath)
        );
        assert_eq!(
            collector.stage(&tree, other, &policy),
            Err(CollectorRejectReason::ProtectedSystemPath)
        );
        assert_eq!(
            collector.reject_smaller_objects_group(),
            CollectorRejectReason::SmallerObjectsGroup
        );
        assert_eq!(
            collector.last_rejected_reason(),
            Some(CollectorRejectReason::SmallerObjectsGroup)
        );
        collector.clear_rejected_reason();
        assert_eq!(collector.last_rejected_reason(), None);
        assert!(collector.is_empty());
    }

    #[test]
    fn deduplicates_descendants_and_blocks_under_ancestor() {
        let (tree, dir, child_file, other, _, _, _) = sample_tree();
        let policy = TestPolicy {
            protected: HashSet::new(),
        };
        let mut collector = CollectorState::new();

        // Stage child first, then ancestor -> child is absorbed.
        collector.stage(&tree, child_file, &policy).unwrap();
        assert_eq!(collector.entries().len(), 1);
        assert!(collector.contains_node(child_file));

        collector.stage(&tree, dir, &policy).unwrap();
        assert_eq!(collector.entries().len(), 1);
        assert!(collector.contains_node(dir));
        assert!(!collector.contains_node(child_file));

        // Duplicate dir and descendant under dir are both rejected.
        assert_eq!(
            collector.stage(&tree, dir, &policy),
            Err(CollectorRejectReason::AlreadyCoveredByAncestor)
        );
        assert_eq!(
            collector.stage(&tree, child_file, &policy),
            Err(CollectorRejectReason::AlreadyCoveredByAncestor)
        );

        collector.stage(&tree, other, &policy).unwrap();
        assert_eq!(collector.summary().item_count, 2);
        assert_eq!(collector.summary().dir_count, 1);
        assert_eq!(collector.summary().file_count, 1);
        assert_eq!(collector.summary().total_allocated_bytes, 6000);
        assert_eq!(collector.staged_paths_with_sizes().len(), 2);

        let other_path = tree.full_path(other);
        assert!(collector.contains_path(&other_path));
        assert!(collector.unstage_path(&other_path));
        assert!(!collector.unstage_path(&other_path));
        assert!(collector.unstage(dir));
        assert!(collector.is_empty());
    }

    #[test]
    fn countdown_double_press_guard_cancel_and_fire() {
        let (tree, _, child_file, _, _, _, _) = sample_tree();
        let policy = TestPolicy {
            protected: HashSet::new(),
        };
        let mut collector = CollectorState::new();

        // Cannot start on empty collector.
        assert!(!collector.start_delete_countdown());
        assert!(!collector.cancel_delete());

        collector.stage(&tree, child_file, &policy).unwrap();
        collector.toggle_expanded();
        assert!(collector.is_expanded());

        assert!(collector.start_delete_countdown());
        assert!(collector.is_countdown_active());
        // Double press is ignored.
        assert!(!collector.start_delete_countdown());

        assert!(!collector.tick_countdown(0.0));
        assert!(!collector.tick_countdown(-1.0));
        assert!(!collector.tick_countdown(2.0));
        assert!((collector.countdown_remaining_sec().unwrap() - 8.0).abs() < 1e-4);
        assert!((collector.countdown_progress() - 0.2).abs() < 1e-4);

        // Cancel preserves entries and sets flash.
        assert!(collector.cancel_delete());
        assert!(!collector.is_countdown_active());
        assert!(collector.delete_cancelled_flash());
        assert_eq!(collector.entries().len(), 1);
        collector.clear_delete_cancelled_flash();
        assert!(!collector.delete_cancelled_flash());

        // Start again and let it expire.
        assert!(collector.start_delete_countdown());
        assert!(collector.tick_countdown(DELETE_COUNTDOWN_SECS));
        assert!(!collector.is_countdown_active());
        assert!(!collector.tick_countdown(1.0));

        collector.clear();
        assert!(collector.is_empty());
        assert!(!collector.is_expanded());
    }
}
