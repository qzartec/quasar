//! Compact arena-backed scan tree designed for ≤ 120 MB RAM at 1,000,000 nodes.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::disk::{HiddenSpaceBreakdown, SourceKind};

/// Typed index into `ScanTree::nodes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct NodeId(pub u32);

impl NodeId {
    /// Index of the tree's root node.
    pub const ROOT: Self = Self(0);

    /// Raw index as `usize`.
    #[must_use]
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

/// Byte slice reference inside [`StringArena`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct NameSpan {
    pub offset: u32,
    pub len: u16,
}

/// Flat contiguous UTF-8 buffer storing node names without per-node heap allocations.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StringArena {
    bytes: Vec<u8>,
}

impl StringArena {
    /// Creates an empty arena.
    #[must_use]
    pub fn new() -> Self {
        Self { bytes: Vec::new() }
    }

    /// Creates an arena pre-allocated for `capacity` bytes.
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            bytes: Vec::with_capacity(capacity),
        }
    }

    /// Interns a UTF-8 name and returns its compact [`NameSpan`].
    ///
    /// Names longer than `u16::MAX` bytes are safely truncated on a UTF-8
    /// character boundary.
    pub fn intern(&mut self, name: &str) -> NameSpan {
        let mut end = name.len().min(u16::MAX as usize);
        while end > 0 && !name.is_char_boundary(end) {
            end -= 1;
        }
        let slice = &name.as_bytes()[..end];
        let offset = u32::try_from(self.bytes.len()).expect("StringArena exceeded u32 offset");
        let len = slice.len() as u16;
        self.bytes.extend_from_slice(slice);
        NameSpan { offset, len }
    }

    /// Resolves a [`NameSpan`] back to a `&str`.
    #[must_use]
    pub fn get(&self, span: NameSpan) -> &str {
        let start = span.offset as usize;
        let end = start + span.len as usize;
        let slice = self.bytes.get(start..end).unwrap_or(&[]);
        std::str::from_utf8(slice).unwrap_or("")
    }

    /// Total used bytes in the arena.
    #[must_use]
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// Returns `true` if no bytes are stored.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// Allocated heap capacity of the backing buffer in bytes.
    #[must_use]
    pub fn byte_capacity(&self) -> usize {
        self.bytes.capacity()
    }
}

/// Compact bitflags describing a tree node's filesystem kind and metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct NodeFlags(pub u16);

impl NodeFlags {
    pub const NONE: Self = Self(0);
    pub const DIR: Self = Self(1 << 0);
    pub const FILE: Self = Self(1 << 1);
    pub const HARDLINK_PRIMARY: Self = Self(1 << 2);
    pub const HARDLINK_SECONDARY: Self = Self(1 << 3);
    pub const SYMLINK: Self = Self(1 << 4);
    pub const REPARSE: Self = Self(1 << 5);
    pub const CLOUD_ONLY: Self = Self(1 << 6);
    pub const HIDDEN_SPACE: Self = Self(1 << 7);
    pub const RESTRICTED: Self = Self(1 << 8);
    pub const PROTECTED: Self = Self(1 << 9);
    pub const PURGEABLE: Self = Self(1 << 10);
    pub const REMOVED: Self = Self(1 << 11);
    /// Synthetic leaf node folding many tiny files after the soft node cap is reached.
    pub const AGGREGATED_TAIL: Self = Self(1 << 12);

    /// Empty flag set.
    #[must_use]
    pub const fn empty() -> Self {
        Self::NONE
    }

    /// Raw bit representation.
    #[must_use]
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// Constructs flags from raw bits.
    #[must_use]
    pub const fn from_bits_truncate(bits: u16) -> Self {
        Self(bits)
    }

    /// Returns `true` if all bits in `other` are set in `self`.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Sets all bits in `other`.
    pub fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }

    /// Clears all bits in `other`.
    pub fn remove(&mut self, other: Self) {
        self.0 &= !other.0;
    }

    #[must_use]
    pub const fn is_dir(self) -> bool {
        self.contains(Self::DIR)
    }

    #[must_use]
    pub const fn is_file(self) -> bool {
        self.contains(Self::FILE)
    }

    #[must_use]
    pub const fn is_hardlink_primary(self) -> bool {
        self.contains(Self::HARDLINK_PRIMARY)
    }

    #[must_use]
    pub const fn is_hardlink_secondary(self) -> bool {
        self.contains(Self::HARDLINK_SECONDARY)
    }

    #[must_use]
    pub const fn is_symlink(self) -> bool {
        self.contains(Self::SYMLINK)
    }

    #[must_use]
    pub const fn is_reparse(self) -> bool {
        self.contains(Self::REPARSE)
    }

    #[must_use]
    pub const fn is_cloud_only(self) -> bool {
        self.contains(Self::CLOUD_ONLY)
    }

    #[must_use]
    pub const fn is_hidden_space(self) -> bool {
        self.contains(Self::HIDDEN_SPACE)
    }

    #[must_use]
    pub const fn is_restricted(self) -> bool {
        self.contains(Self::RESTRICTED)
    }

    #[must_use]
    pub const fn is_protected(self) -> bool {
        self.contains(Self::PROTECTED)
    }

    #[must_use]
    pub const fn is_purgeable(self) -> bool {
        self.contains(Self::PURGEABLE)
    }

    #[must_use]
    pub const fn is_removed(self) -> bool {
        self.contains(Self::REMOVED)
    }

    #[must_use]
    pub const fn is_aggregated_tail(self) -> bool {
        self.contains(Self::AGGREGATED_TAIL)
    }
}

/// Compact arena node (guaranteed `<= 64` bytes).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub parent: Option<NodeId>,
    pub first_child: Option<NodeId>,
    pub next_sibling: Option<NodeId>,
    pub file_count: u32,
    pub dir_count: u32,
    pub hue_deg: f32,
    pub name: NameSpan,
    pub flags: NodeFlags,
}

/// Specification for inserting replacement children via [`ScanTree::replace_children`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewNodeSpec {
    pub name: String,
    pub flags: NodeFlags,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
}

/// Errors returned by [`ScanTree`] structural operations.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum TreeError {
    #[error("parent node {0:?} does not exist")]
    InvalidParent(NodeId),
    #[error("node {0:?} does not exist")]
    InvalidNode(NodeId),
    #[error("cannot remove root node")]
    CannotRemoveRoot,
}

/// Zero-allocation iterator over a node's direct non-removed children.
pub struct ChildIter<'a> {
    nodes: &'a [Node],
    current: Option<NodeId>,
}

impl<'a> Iterator for ChildIter<'a> {
    type Item = NodeId;

    fn next(&mut self) -> Option<Self::Item> {
        while let Some(id) = self.current {
            let node = self.nodes.get(id.index())?;
            self.current = node.next_sibling;
            if !node.flags.is_removed() {
                return Some(id);
            }
        }
        None
    }
}

/// Arena-backed filesystem scan tree.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanTree {
    pub root_path: PathBuf,
    pub source_kind: SourceKind,
    pub is_admin: bool,
    pub hidden_space: HiddenSpaceBreakdown,
    pub scanned_unique_bytes: u64,
    pub volume_used_bytes: u64,
    pub volume_total_bytes: u64,
    nodes: Vec<Node>,
    names: StringArena,
    #[serde(default)]
    owners: Vec<String>,
    #[serde(default)]
    node_owners: Vec<u16>,
    /// `true` when the scan was stopped early via "Stop & Show Collected".
    #[serde(default)]
    pub is_partial: bool,
    /// Optional human-readable protocol mode badge (e.g. `"SSH-exec"`, `"SFTP"`, `"S3-parallel"`).
    #[serde(default)]
    pub protocol_badge: Option<String>,
    /// `true` when the soft node memory cap was reached and trailing small files were folded.
    #[serde(default)]
    pub node_cap_reached: bool,
    /// Number of individual files folded into [`NodeFlags::AGGREGATED_TAIL`] nodes.
    #[serde(default)]
    pub aggregated_tail_files: u64,
    /// Total allocated bytes accounted via [`NodeFlags::AGGREGATED_TAIL`] nodes.
    #[serde(default)]
    pub aggregated_tail_bytes: u64,
}

/// Sentinel value in `node_owners` indicating an unassigned/unknown owner.
pub const OWNER_UNKNOWN: u16 = u16::MAX;

/// Returns `true` when `raw` uses POSIX or URI forward-slash path semantics
/// (`/home/user`, `/`, `~/dir`, `s3://bucket/prefix`, or `SourceKind::CloudRemote`
/// without a Windows drive letter or UNC prefix) and therefore must always join with `/`.
#[must_use]
pub fn is_posix_path_str(raw: &str, source_kind: SourceKind) -> bool {
    let bytes = raw.as_bytes();
    let is_windows_drive =
        bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    let is_windows_unc = raw.starts_with("\\\\");
    if is_windows_drive || is_windows_unc {
        return false;
    }
    if raw.contains("://")
        || raw.starts_with('/')
        || raw == "~"
        || raw.starts_with("~/")
        || source_kind == SourceKind::CloudRemote
    {
        return true;
    }
    raw.contains('/') && !raw.contains('\\')
}

/// Joins path `segments` onto `base`, preserving POSIX `/` separators for POSIX/URI/remote
/// paths even on Windows while keeping native separators for Windows local and UNC paths.
#[must_use]
pub fn join_path_segments_preserving_style<'a>(
    base: &Path,
    segments: impl IntoIterator<Item = &'a str>,
    source_kind: SourceKind,
) -> PathBuf {
    if let Some(raw) = base.to_str() {
        if is_posix_path_str(raw, source_kind) {
            let mut out = raw.replace('\\', "/");
            for seg in segments {
                let clean = seg.trim_matches('/');
                if clean.is_empty() {
                    continue;
                }
                if !out.is_empty() && !out.ends_with('/') {
                    out.push('/');
                }
                out.push_str(clean);
            }
            return PathBuf::from(out);
        }
    }
    let mut path = base.to_path_buf();
    for seg in segments {
        if !seg.is_empty() {
            path.push(seg);
        }
    }
    path
}

/// Joins a single `segment` onto `base`, preserving POSIX `/` separators for POSIX/URI/remote
/// paths even on Windows while keeping native separators for Windows local and UNC paths.
#[must_use]
pub fn join_path_preserving_style(
    base: &Path,
    segment: &str,
    source_kind: SourceKind,
) -> PathBuf {
    join_path_segments_preserving_style(base, std::iter::once(segment), source_kind)
}

impl ScanTree {
    /// Creates a new tree with a single root directory node at [`NodeId::ROOT`].
    #[must_use]
    pub fn new(root_path: impl Into<PathBuf>, source_kind: SourceKind) -> Self {
        let raw_root = root_path.into();
        let root_path = match raw_root.to_str() {
            Some(s) if is_posix_path_str(s, source_kind) && s.contains('\\') => {
                PathBuf::from(s.replace('\\', "/"))
            }
            _ => raw_root,
        };
        let mut names = StringArena::new();
        let root_label = root_path
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| root_path.to_str().unwrap_or("/"));
        let name = names.intern(root_label);
        let root = Node {
            allocated_bytes: 0,
            logical_bytes: 0,
            parent: None,
            first_child: None,
            next_sibling: None,
            file_count: 0,
            dir_count: 0,
            hue_deg: 205.0,
            name,
            flags: NodeFlags::DIR,
        };
        Self {
            root_path,
            source_kind,
            is_admin: false,
            hidden_space: HiddenSpaceBreakdown::default(),
            scanned_unique_bytes: 0,
            volume_used_bytes: 0,
            volume_total_bytes: 0,
            nodes: vec![root],
            names,
            owners: Vec::new(),
            node_owners: Vec::new(),
            is_partial: false,
            protocol_badge: None,
            node_cap_reached: false,
            aggregated_tail_files: 0,
            aggregated_tail_bytes: 0,
        }
    }

    /// Total number of allocated node slots in the arena (including removed tombstones).
    #[must_use]
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Returns `true` if the tree contains no nodes.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Returns a shared reference to a node by ID.
    #[must_use]
    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(id.index())
    }

    /// Returns a mutable reference to a node by ID.
    #[must_use]
    pub fn node_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        self.nodes.get_mut(id.index())
    }

    /// Returns the interned UTF-8 name of `id`, or `""` if invalid.
    #[must_use]
    pub fn name(&self, id: NodeId) -> &str {
        self.nodes
            .get(id.index())
            .map_or("", |n| self.names.get(n.name))
    }

    /// Adds a child node under `parent` and returns its [`NodeId`].
    pub fn add_child(
        &mut self,
        parent: NodeId,
        name: &str,
        flags: NodeFlags,
        allocated_bytes: u64,
        logical_bytes: u64,
    ) -> Result<NodeId, TreeError> {
        if parent.index() >= self.nodes.len() {
            return Err(TreeError::InvalidParent(parent));
        }
        let id = NodeId(u32::try_from(self.nodes.len()).expect("ScanTree exceeded u32 nodes"));
        let name_span = self.names.intern(name);
        let old_first = self.nodes[parent.index()].first_child;
        let file_count = if flags.is_file() { 1 } else { 0 };
        let dir_count = if flags.is_dir() { 1 } else { 0 };

        let node = Node {
            allocated_bytes,
            logical_bytes,
            parent: Some(parent),
            first_child: None,
            next_sibling: old_first,
            file_count,
            dir_count,
            hue_deg: 0.0,
            name: name_span,
            flags,
        };
        self.nodes.push(node);
        if !self.node_owners.is_empty() {
            self.node_owners.push(OWNER_UNKNOWN);
        }
        self.nodes[parent.index()].first_child = Some(id);
        Ok(id)
    }

    /// Accumulates an additional file's bytes and count into an existing
    /// [`NodeFlags::AGGREGATED_TAIL`] leaf node while keeping total tree accounting exact.
    pub fn fold_into_tail_node(
        &mut self,
        tail_id: NodeId,
        allocated_bytes: u64,
        logical_bytes: u64,
        file_count_delta: u32,
    ) -> Result<(), TreeError> {
        let node = self
            .nodes
            .get_mut(tail_id.index())
            .ok_or(TreeError::InvalidNode(tail_id))?;
        node.flags.insert(NodeFlags::FILE);
        node.flags.insert(NodeFlags::AGGREGATED_TAIL);
        node.allocated_bytes = node.allocated_bytes.saturating_add(allocated_bytes);
        node.logical_bytes = node.logical_bytes.saturating_add(logical_bytes);
        node.file_count = node.file_count.saturating_add(file_count_delta);
        self.aggregated_tail_files = self
            .aggregated_tail_files
            .saturating_add(u64::from(file_count_delta));
        self.aggregated_tail_bytes = self.aggregated_tail_bytes.saturating_add(allocated_bytes);
        Ok(())
    }

    /// Returns `true` when this tree uses POSIX `/` path separators (e.g. SSH/SFTP/FTP/S3
    /// or Unix root paths) regardless of host OS.
    #[must_use]
    pub fn uses_posix_separators(&self) -> bool {
        self.root_path
            .to_str()
            .is_some_and(|s| is_posix_path_str(s, self.source_kind))
    }

    /// Reconstructs the full filesystem path for `id` by walking parent links.
    ///
    /// Uses `/` separators for POSIX, URI (`s3://...`), and [`SourceKind::CloudRemote`]
    /// trees even on Windows, while keeping native separators for Windows local/UNC paths.
    #[must_use]
    pub fn full_path(&self, id: NodeId) -> PathBuf {
        if id == NodeId::ROOT || id.index() >= self.nodes.len() {
            return join_path_segments_preserving_style(
                &self.root_path,
                std::iter::empty::<&str>(),
                self.source_kind,
            );
        }
        let mut segments = Vec::new();
        let mut cursor = Some(id);
        while let Some(cur) = cursor {
            if cur == NodeId::ROOT {
                break;
            }
            let node = &self.nodes[cur.index()];
            segments.push(self.names.get(node.name));
            cursor = node.parent;
        }
        join_path_segments_preserving_style(
            &self.root_path,
            segments.into_iter().rev(),
            self.source_kind,
        )
    }

    /// Iterates over the direct non-removed children of `parent`.
    #[must_use]
    pub fn children(&self, parent: NodeId) -> ChildIter<'_> {
        let first = self.nodes.get(parent.index()).and_then(|n| n.first_child);
        ChildIter {
            nodes: &self.nodes,
            current: first,
        }
    }

    /// Returns direct non-removed children sorted descending by `allocated_bytes`,
    /// breaking ties ascending by UTF-8 name.
    #[must_use]
    pub fn sorted_children(&self, parent: NodeId) -> Vec<NodeId> {
        let mut out: Vec<NodeId> = self.children(parent).collect();
        out.sort_by(|&a, &b| {
            let na = &self.nodes[a.index()];
            let nb = &self.nodes[b.index()];
            nb.allocated_bytes
                .cmp(&na.allocated_bytes)
                .then_with(|| self.names.get(na.name).cmp(self.names.get(nb.name)))
        });
        out
    }

    /// Iteratively recomputes `allocated_bytes`, `logical_bytes`, `file_count`,
    /// and `dir_count` bottom-up from leaves to [`NodeId::ROOT`].
    ///
    /// Nodes are appended after their parent, including during subtree
    /// replacement. Reverse arena order is therefore bottom-up without a
    /// second traversal or a temporary stack proportional to the scan size.
    pub fn recompute_aggregates(&mut self) {
        if self.nodes.is_empty() {
            return;
        }
        for idx in (0..self.nodes.len()).rev() {
            let flags = self.nodes[idx].flags;
            if flags.is_removed() {
                continue;
            }
            if !flags.is_dir() {
                if flags.is_aggregated_tail() {
                    self.nodes[idx].file_count = self.nodes[idx].file_count.max(1);
                } else {
                    self.nodes[idx].file_count = u32::from(flags.is_file());
                }
                self.nodes[idx].dir_count = 0;
                continue;
            }

            let mut alloc = 0u64;
            let mut logical = 0u64;
            let mut files = 0u32;
            let mut dirs = 0u32;
            let mut child = self.nodes[idx].first_child;
            while let Some(cid) = child {
                let cn = &self.nodes[cid.index()];
                if !cn.flags.is_removed() {
                    alloc = alloc.saturating_add(cn.allocated_bytes);
                    logical = logical.saturating_add(cn.logical_bytes);
                    files = files.saturating_add(cn.file_count);
                    dirs = dirs
                        .saturating_add(cn.dir_count)
                        .saturating_add(u32::from(cn.flags.is_dir()));
                }
                child = cn.next_sibling;
            }
            let node = &mut self.nodes[idx];
            node.allocated_bytes = alloc;
            node.logical_bytes = logical;
            node.file_count = files;
            node.dir_count = dirs;
        }

        self.scanned_unique_bytes = self.nodes[NodeId::ROOT.index()].allocated_bytes;
    }

    /// Marks `id` as removed without adjusting ancestor totals.
    pub fn mark_removed(&mut self, id: NodeId) -> Result<(), TreeError> {
        if id == NodeId::ROOT {
            return Err(TreeError::CannotRemoveRoot);
        }
        let node = self
            .nodes
            .get_mut(id.index())
            .ok_or(TreeError::InvalidNode(id))?;
        node.flags.insert(NodeFlags::REMOVED);
        Ok(())
    }

    /// Marks `id` (and its subtree) as removed, unlinks it from its parent's
    /// sibling list, subtracts its totals up the ancestor chain, and updates
    /// `scanned_unique_bytes`.
    ///
    /// Returns the removed subtree's `allocated_bytes`.
    pub fn subtract_removed_subtree(&mut self, id: NodeId) -> Result<u64, TreeError> {
        if id == NodeId::ROOT {
            return Err(TreeError::CannotRemoveRoot);
        }
        let target = *self
            .nodes
            .get(id.index())
            .ok_or(TreeError::InvalidNode(id))?;
        if target.flags.is_removed() {
            return Ok(0);
        }

        let removed_alloc = target.allocated_bytes;
        let removed_logical = target.logical_bytes;
        let removed_files = target.file_count;
        let removed_dirs = target
            .dir_count
            .saturating_add(u32::from(target.flags.is_dir()));

        // Mark entire subtree removed iteratively.
        let mut stack = vec![id];
        while let Some(cur) = stack.pop() {
            let n = &mut self.nodes[cur.index()];
            n.flags.insert(NodeFlags::REMOVED);
            let mut child = n.first_child;
            while let Some(cid) = child {
                if !self.nodes[cid.index()].flags.is_removed() {
                    stack.push(cid);
                }
                child = self.nodes[cid.index()].next_sibling;
            }
        }

        // Unlink from parent's singly-linked child list.
        if let Some(parent_id) = target.parent {
            if self.nodes[parent_id.index()].first_child == Some(id) {
                self.nodes[parent_id.index()].first_child = target.next_sibling;
            } else {
                let mut cursor = self.nodes[parent_id.index()].first_child;
                while let Some(cid) = cursor {
                    let next = self.nodes[cid.index()].next_sibling;
                    if next == Some(id) {
                        self.nodes[cid.index()].next_sibling = target.next_sibling;
                        break;
                    }
                    cursor = next;
                }
            }
        }

        // Subtract aggregates up the ancestor chain.
        let mut cursor = target.parent;
        while let Some(pid) = cursor {
            let p = &mut self.nodes[pid.index()];
            p.allocated_bytes = p.allocated_bytes.saturating_sub(removed_alloc);
            p.logical_bytes = p.logical_bytes.saturating_sub(removed_logical);
            p.file_count = p.file_count.saturating_sub(removed_files);
            p.dir_count = p.dir_count.saturating_sub(removed_dirs);
            cursor = p.parent;
        }

        self.scanned_unique_bytes = self.scanned_unique_bytes.saturating_sub(removed_alloc);
        Ok(removed_alloc)
    }

    /// Replaces the direct children of `parent` by marking existing children
    /// removed and inserting `new_children`. Returns the newly created IDs.
    pub fn replace_children(
        &mut self,
        parent: NodeId,
        new_children: Vec<NewNodeSpec>,
    ) -> Result<Vec<NodeId>, TreeError> {
        if parent.index() >= self.nodes.len() {
            return Err(TreeError::InvalidParent(parent));
        }

        // Detach and mark old children (and their subtrees) as removed.
        let old_first = self.nodes[parent.index()].first_child.take();
        let mut stack = Vec::new();
        let mut cur = old_first;
        while let Some(cid) = cur {
            stack.push(cid);
            cur = self.nodes[cid.index()].next_sibling;
        }
        while let Some(id) = stack.pop() {
            let n = &mut self.nodes[id.index()];
            n.flags.insert(NodeFlags::REMOVED);
            let mut child = n.first_child;
            while let Some(cid) = child {
                if !self.nodes[cid.index()].flags.is_removed() {
                    stack.push(cid);
                }
                child = self.nodes[cid.index()].next_sibling;
            }
        }

        let mut inserted = Vec::with_capacity(new_children.len());
        for spec in new_children {
            let id = self.add_child(
                parent,
                &spec.name,
                spec.flags,
                spec.allocated_bytes,
                spec.logical_bytes,
            )?;
            inserted.push(id);
        }
        Ok(inserted)
    }

    /// Returns the list of distinct owner display names recorded in this tree.
    #[must_use]
    pub fn owners(&self) -> &[String] {
        &self.owners
    }

    /// Returns the owner index for `id`, if assigned.
    #[must_use]
    pub fn node_owner_index(&self, id: NodeId) -> Option<u16> {
        let &idx = self.node_owners.get(id.index())?;
        if idx == OWNER_UNKNOWN || usize::from(idx) >= self.owners.len() {
            None
        } else {
            Some(idx)
        }
    }

    /// Returns the owner display name for `id`, if assigned.
    #[must_use]
    pub fn node_owner(&self, id: NodeId) -> Option<&str> {
        let idx = self.node_owner_index(id)?;
        self.owners.get(usize::from(idx)).map(String::as_str)
    }

    /// Assigns an owner name to `id`, interning it in the tree's owner table.
    pub fn set_node_owner(&mut self, id: NodeId, owner: &str) {
        if id.index() >= self.nodes.len() {
            return;
        }
        if self.node_owners.len() < self.nodes.len() {
            self.node_owners.resize(self.nodes.len(), OWNER_UNKNOWN);
        }
        let owner_idx = if let Some(pos) = self.owners.iter().position(|o| o == owner) {
            pos as u16
        } else if self.owners.len() < usize::from(OWNER_UNKNOWN) {
            let pos = self.owners.len() as u16;
            self.owners.push(owner.to_string());
            pos
        } else {
            return;
        };
        self.node_owners[id.index()] = owner_idx;
    }

    /// Bulk-installs a precomputed owner table and per-node owner index array.
    pub fn set_owner_table(&mut self, owners: Vec<String>, mut node_owners: Vec<u16>) {
        node_owners.resize(self.nodes.len(), OWNER_UNKNOWN);
        self.owners = owners;
        self.node_owners = node_owners;
    }

    /// Computes per-node filtered `allocated_bytes` bottom-up, retaining only leaf items
    /// whose owner index is in `selected_owners`.
    #[must_use]
    pub fn compute_filtered_bytes(&self, selected_owners: &std::collections::BTreeSet<u16>) -> Vec<u64> {
        let mut filtered = vec![0u64; self.nodes.len()];
        if self.nodes.is_empty() || selected_owners.is_empty() {
            return filtered;
        }
        let mut order = Vec::with_capacity(self.nodes.len());
        let mut stack = vec![NodeId::ROOT];
        while let Some(id) = stack.pop() {
            let node = &self.nodes[id.index()];
            if node.flags.is_removed() {
                continue;
            }
            order.push(id);
            let mut child = node.first_child;
            while let Some(cid) = child {
                let cn = &self.nodes[cid.index()];
                if !cn.flags.is_removed() {
                    stack.push(cid);
                }
                child = cn.next_sibling;
            }
        }

        for id in order.into_iter().rev() {
            let node = &self.nodes[id.index()];
            if !node.flags.is_dir() {
                let owner_ok = self
                    .node_owner_index(id)
                    .is_some_and(|idx| selected_owners.contains(&idx));
                if owner_ok {
                    filtered[id.index()] = node.allocated_bytes;
                }
            } else {
                let mut sum = 0u64;
                let mut has_children = false;
                let mut child = node.first_child;
                while let Some(cid) = child {
                    let cn = &self.nodes[cid.index()];
                    if !cn.flags.is_removed() {
                        has_children = true;
                        sum = sum.saturating_add(filtered[cid.index()]);
                    }
                    child = cn.next_sibling;
                }
                if !has_children && node.allocated_bytes > 0 {
                    let owner_ok = self
                        .node_owner_index(id)
                        .is_some_and(|idx| selected_owners.contains(&idx));
                    if owner_ok {
                        sum = node.allocated_bytes;
                    }
                }
                filtered[id.index()] = sum;
            }
        }
        filtered
    }

    /// Computes total allocated bytes owned by each owner index across all reachable
    /// non-removed leaf nodes (matching [`ScanTree::compute_filtered_bytes`] identically).
    #[must_use]
    pub fn owner_byte_totals(&self) -> Vec<(u16, String, u64)> {
        if self.owners.is_empty() || self.nodes.is_empty() {
            return Vec::new();
        }
        let mut totals = vec![0u64; self.owners.len()];
        let mut owned_counts = vec![0u64; self.owners.len()];
        let mut stack = vec![NodeId::ROOT];
        while let Some(id) = stack.pop() {
            let node = &self.nodes[id.index()];
            if node.flags.is_removed() || node.flags.is_hidden_space() {
                continue;
            }
            if !node.flags.is_dir() {
                if let Some(owner_idx) = self.node_owner_index(id) {
                    let i = usize::from(owner_idx);
                    if let Some(slot) = totals.get_mut(i) {
                        *slot = slot.saturating_add(node.allocated_bytes);
                        owned_counts[i] = owned_counts[i].saturating_add(1);
                    }
                }
            } else {
                let mut has_children = false;
                let mut child = node.first_child;
                while let Some(cid) = child {
                    let cn = &self.nodes[cid.index()];
                    if !cn.flags.is_removed() {
                        has_children = true;
                        stack.push(cid);
                    }
                    child = cn.next_sibling;
                }
                if !has_children && node.allocated_bytes > 0 {
                    if let Some(owner_idx) = self.node_owner_index(id) {
                        let i = usize::from(owner_idx);
                        if let Some(slot) = totals.get_mut(i) {
                            *slot = slot.saturating_add(node.allocated_bytes);
                            owned_counts[i] = owned_counts[i].saturating_add(1);
                        }
                    }
                }
            }
        }
        let any_nonzero = totals.iter().any(|&b| b > 0);
        let mut out: Vec<(u16, String, u64)> = self
            .owners
            .iter()
            .enumerate()
            .filter(|(i, _)| {
                owned_counts[*i] > 0 && (!any_nonzero || totals[*i] > 0)
            })
            .map(|(i, name)| (i as u16, name.clone(), totals[i]))
            .collect();
        out.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.cmp(&b.1)));
        out
    }

    /// Estimated heap memory footprint of this tree in bytes.
    #[must_use]
    pub fn memory_usage_bytes(&self) -> usize {
        self.nodes.capacity() * std::mem::size_of::<Node>()
            + self.names.byte_capacity()
            + self.node_owners.capacity() * std::mem::size_of::<u16>()
            + std::mem::size_of::<Self>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_size_is_within_64_bytes() {
        let size = std::mem::size_of::<Node>();
        assert!(size <= 64, "Node is {size} bytes, expected <= 64");
    }

    #[test]
    fn one_million_nodes_memory_projection_under_120_mb() {
        let avg_name_bytes = 20usize;
        let per_node = std::mem::size_of::<Node>() + avg_name_bytes;
        let projected = 1_000_000usize * per_node;
        assert!(
            projected <= 120 * 1024 * 1024,
            "projected 1M nodes = {projected} bytes (> 120 MiB)"
        );
    }

    #[test]
    fn string_arena_intern_and_truncation() {
        let mut arena = StringArena::with_capacity(32);
        assert!(arena.is_empty());
        let s1 = arena.intern("Downloads");
        let s2 = arena.intern("Документы");
        assert_eq!(arena.get(s1), "Downloads");
        assert_eq!(arena.get(s2), "Документы");
        assert!(!arena.is_empty());
        assert!(arena.len() > 9);
        assert!(arena.byte_capacity() >= 32);

        // Out-of-bounds span returns empty string cleanly.
        assert_eq!(
            arena.get(NameSpan {
                offset: 9999,
                len: 5
            }),
            ""
        );

        // Multi-byte UTF-8 name exceeding u16::MAX truncates on char boundary.
        let huge = "é".repeat(40_000);
        let span = arena.intern(&huge);
        assert!((span.len as usize) <= u16::MAX as usize);
        assert!(arena.get(span).ends_with('é'));
    }

    #[test]
    fn node_flags_helpers() {
        let mut f = NodeFlags::empty();
        assert_eq!(f.bits(), 0);
        f.insert(NodeFlags::DIR);
        f.insert(NodeFlags::RESTRICTED);
        f.insert(NodeFlags::PROTECTED);
        f.insert(NodeFlags::PURGEABLE);
        assert!(f.is_dir());
        assert!(!f.is_file());
        assert!(f.is_restricted());
        assert!(f.is_protected());
        assert!(f.is_purgeable());
        f.remove(NodeFlags::RESTRICTED);
        assert!(!f.is_restricted());

        let file_flags = NodeFlags::from_bits_truncate(
            NodeFlags::FILE.bits()
                | NodeFlags::HARDLINK_PRIMARY.bits()
                | NodeFlags::HARDLINK_SECONDARY.bits()
                | NodeFlags::SYMLINK.bits()
                | NodeFlags::REPARSE.bits()
                | NodeFlags::CLOUD_ONLY.bits()
                | NodeFlags::HIDDEN_SPACE.bits()
                | NodeFlags::REMOVED.bits(),
        );
        assert!(file_flags.is_file());
        assert!(file_flags.is_hardlink_primary());
        assert!(file_flags.is_hardlink_secondary());
        assert!(file_flags.is_symlink());
        assert!(file_flags.is_reparse());
        assert!(file_flags.is_cloud_only());
        assert!(file_flags.is_hidden_space());
        assert!(file_flags.is_removed());
    }

    #[test]
    fn scan_tree_build_sort_and_full_path() {
        let mut tree = ScanTree::new("C:\\Users", SourceKind::Folder);
        assert_eq!(tree.len(), 1);
        assert!(!tree.is_empty());
        assert_eq!(tree.full_path(NodeId::ROOT), PathBuf::from("C:\\Users"));

        let docs = tree
            .add_child(NodeId::ROOT, "Docs", NodeFlags::DIR, 0, 0)
            .unwrap();
        let a = tree
            .add_child(docs, "alpha.bin", NodeFlags::FILE, 500, 450)
            .unwrap();
        let b = tree
            .add_child(docs, "beta.bin", NodeFlags::FILE, 500, 500)
            .unwrap();
        let big = tree
            .add_child(NodeId::ROOT, "movie.mkv", NodeFlags::FILE, 2000, 2000)
            .unwrap();

        tree.recompute_aggregates();
        assert_eq!(tree.node(docs).unwrap().allocated_bytes, 1000);
        assert_eq!(tree.node(docs).unwrap().logical_bytes, 950);
        assert_eq!(tree.node(docs).unwrap().file_count, 2);
        assert_eq!(tree.node(NodeId::ROOT).unwrap().allocated_bytes, 3000);
        assert_eq!(tree.node(NodeId::ROOT).unwrap().file_count, 3);
        assert_eq!(tree.node(NodeId::ROOT).unwrap().dir_count, 1);
        assert_eq!(tree.scanned_unique_bytes, 3000);

        // Sorting: descending allocated_bytes, then ascending name.
        assert_eq!(tree.sorted_children(NodeId::ROOT), vec![big, docs]);
        assert_eq!(tree.sorted_children(docs), vec![a, b]);

        assert_eq!(
            tree.full_path(a),
            PathBuf::from("C:\\Users").join("Docs").join("alpha.bin")
        );
        assert_eq!(tree.name(a), "alpha.bin");
        assert_eq!(tree.name(NodeId(999)), "");
        assert!(tree.node(NodeId(999)).is_none());
        assert!(tree.node_mut(NodeId::ROOT).is_some());
        assert!(tree.memory_usage_bytes() > 0);
    }

    #[test]
    fn recompute_aggregates_handles_depth_1200_iteratively() {
        let mut tree = ScanTree::new("/root", SourceKind::LocalVolume);
        let mut parent = NodeId::ROOT;
        for i in 0..1200 {
            parent = tree
                .add_child(parent, &format!("d{i}"), NodeFlags::DIR, 0, 0)
                .unwrap();
        }
        tree.add_child(parent, "leaf.dat", NodeFlags::FILE, 4096, 3000)
            .unwrap();

        tree.recompute_aggregates();
        let root = tree.node(NodeId::ROOT).unwrap();
        assert_eq!(root.allocated_bytes, 4096);
        assert_eq!(root.logical_bytes, 3000);
        assert_eq!(root.file_count, 1);
        assert_eq!(root.dir_count, 1200);
    }

    #[test]
    fn subtract_mark_and_replace_children() {
        let mut tree = ScanTree::new("/data", SourceKind::LocalVolume);
        let sub = tree
            .add_child(NodeId::ROOT, "sub", NodeFlags::DIR, 0, 0)
            .unwrap();
        let f1 = tree
            .add_child(sub, "f1", NodeFlags::FILE, 100, 90)
            .unwrap();
        let f2 = tree
            .add_child(sub, "f2", NodeFlags::FILE, 200, 200)
            .unwrap();
        let other = tree
            .add_child(NodeId::ROOT, "other", NodeFlags::FILE, 50, 50)
            .unwrap();
        tree.recompute_aggregates();

        // Removing f2 updates sub and ROOT cleanly.
        assert_eq!(tree.subtract_removed_subtree(f2).unwrap(), 200);
        assert_eq!(tree.subtract_removed_subtree(f2).unwrap(), 0); // idempotent
        assert_eq!(tree.node(sub).unwrap().allocated_bytes, 100);
        assert_eq!(tree.node(NodeId::ROOT).unwrap().allocated_bytes, 150);
        assert_eq!(tree.scanned_unique_bytes, 150);

        // Removing remaining directory subtree updates ROOT.
        assert_eq!(tree.subtract_removed_subtree(sub).unwrap(), 100);
        assert_eq!(tree.node(NodeId::ROOT).unwrap().allocated_bytes, 50);
        assert_eq!(tree.node(NodeId::ROOT).unwrap().dir_count, 0);
        assert!(tree.node(f1).unwrap().flags.is_removed());

        // mark_removed on non-root.
        tree.mark_removed(other).unwrap();
        assert!(tree.node(other).unwrap().flags.is_removed());
        assert_eq!(tree.sorted_children(NodeId::ROOT), vec![]);

        // replace_children attaches fresh entries.
        let inserted = tree
            .replace_children(
                NodeId::ROOT,
                vec![
                    NewNodeSpec {
                        name: "new_a".to_string(),
                        flags: NodeFlags::FILE,
                        allocated_bytes: 300,
                        logical_bytes: 300,
                    },
                    NewNodeSpec {
                        name: "new_b".to_string(),
                        flags: NodeFlags::DIR,
                        allocated_bytes: 0,
                        logical_bytes: 0,
                    },
                ],
            )
            .unwrap();
        assert_eq!(inserted.len(), 2);
        tree.recompute_aggregates();
        assert_eq!(tree.node(NodeId::ROOT).unwrap().allocated_bytes, 300);

        // Error branches.
        assert_eq!(
            tree.add_child(NodeId(999), "x", NodeFlags::FILE, 0, 0),
            Err(TreeError::InvalidParent(NodeId(999)))
        );
        assert_eq!(
            tree.mark_removed(NodeId::ROOT),
            Err(TreeError::CannotRemoveRoot)
        );
        assert_eq!(
            tree.mark_removed(NodeId(999)),
            Err(TreeError::InvalidNode(NodeId(999)))
        );
        assert_eq!(
            tree.subtract_removed_subtree(NodeId::ROOT),
            Err(TreeError::CannotRemoveRoot)
        );
        assert_eq!(
            tree.subtract_removed_subtree(NodeId(999)),
            Err(TreeError::InvalidNode(NodeId(999)))
        );
        assert_eq!(
            tree.replace_children(NodeId(999), vec![]),
            Err(TreeError::InvalidParent(NodeId(999)))
        );
    }

    #[test]
    fn owner_byte_totals_matches_compute_filtered_bytes_across_leaf_dirs_and_deletions() {
        let mut tree = ScanTree::new("E:\\", SourceKind::Folder);
        let dir_a = tree
            .add_child(NodeId::ROOT, "DirA", NodeFlags::DIR, 0, 0)
            .unwrap();
        let file_a = tree
            .add_child(dir_a, "movie.mkv", NodeFlags::FILE, 1_000, 1_000)
            .unwrap();
        let dir_b = tree
            .add_child(NodeId::ROOT, "Vault", NodeFlags::DIR, 0, 0)
            .unwrap();
        let file_b = tree
            .add_child(dir_b, "vault.iso", NodeFlags::FILE, 4_000, 4_000)
            .unwrap();
        tree.recompute_aggregates();
        tree.set_node_owner(file_a, "Alice");
        tree.set_node_owner(file_b, "Bob");

        let totals = tree.owner_byte_totals();
        assert_eq!(totals.len(), 2);
        for (owner_idx, _, total_bytes) in &totals {
            let set = std::collections::BTreeSet::from([*owner_idx]);
            let fb = tree.compute_filtered_bytes(&set);
            assert_eq!(fb[NodeId::ROOT.index()], *total_bytes);
        }

        // Removing DirA removes Alice from reachable owner_byte_totals so no phantom total remains.
        tree.subtract_removed_subtree(dir_a).unwrap();
        let after = tree.owner_byte_totals();
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].1, "Bob");
        assert_eq!(after[0].2, 4_000);
    }

    #[test]
    fn aggregated_tail_preserves_exact_bytes_and_file_counts() {
        let mut tree = ScanTree::new("/bucket", SourceKind::CloudRemote);
        tree.protocol_badge = Some("S3-parallel".to_string());
        tree.is_partial = true;
        tree.node_cap_reached = true;
        let dir = tree
            .add_child(NodeId::ROOT, "logs", NodeFlags::DIR, 0, 0)
            .unwrap();
        let big = tree
            .add_child(dir, "big.log", NodeFlags::FILE, 10_000, 10_000)
            .unwrap();
        let tail_flags = NodeFlags::from_bits_truncate(
            NodeFlags::FILE.bits() | NodeFlags::AGGREGATED_TAIL.bits(),
        );
        let tail = tree
            .add_child(dir, "(other small files)", tail_flags, 0, 0)
            .unwrap();
        tree.node_mut(tail).unwrap().file_count = 0;
        tree.fold_into_tail_node(tail, 128, 100, 1).unwrap();
        tree.fold_into_tail_node(tail, 256, 200, 2).unwrap();
        assert_eq!(
            tree.fold_into_tail_node(NodeId(999), 1, 1, 1),
            Err(TreeError::InvalidNode(NodeId(999)))
        );

        tree.recompute_aggregates();
        assert!(tree.node(tail).unwrap().flags.is_aggregated_tail());
        assert_eq!(tree.node(big).unwrap().file_count, 1);
        assert_eq!(tree.node(tail).unwrap().file_count, 3);
        assert_eq!(tree.node(tail).unwrap().allocated_bytes, 384);
        assert_eq!(tree.node(NodeId::ROOT).unwrap().allocated_bytes, 10_384);
        assert_eq!(tree.node(NodeId::ROOT).unwrap().logical_bytes, 10_300);
        assert_eq!(tree.node(NodeId::ROOT).unwrap().file_count, 4);
        assert_eq!(tree.aggregated_tail_files, 3);
        assert_eq!(tree.aggregated_tail_bytes, 384);
    }

    #[test]
    fn full_path_preserves_posix_and_windows_separators() {
        // SSH / POSIX home path must never contain '\' on Windows.
        let mut ssh_tree = ScanTree::new("/home/bandit0", SourceKind::CloudRemote);
        assert!(ssh_tree.uses_posix_separators());
        let readme = ssh_tree
            .add_child(NodeId::ROOT, "readme", NodeFlags::FILE, 128, 128)
            .unwrap();
        let sub = ssh_tree
            .add_child(NodeId::ROOT, "logs", NodeFlags::DIR, 0, 0)
            .unwrap();
        let nested = ssh_tree
            .add_child(sub, "app.log", NodeFlags::FILE, 256, 256)
            .unwrap();
        assert_eq!(ssh_tree.full_path(NodeId::ROOT).to_string_lossy(), "/home/bandit0");
        assert_eq!(ssh_tree.full_path(readme).to_string_lossy(), "/home/bandit0/readme");
        assert_eq!(ssh_tree.full_path(nested).to_string_lossy(), "/home/bandit0/logs/app.log");
        assert!(!ssh_tree.full_path(readme).to_string_lossy().contains('\\'));

        // Root "/" must produce "/etc/hosts", never "//etc/hosts" or "/\etc\hosts".
        let mut root_tree = ScanTree::new("/", SourceKind::Folder);
        let etc = root_tree
            .add_child(NodeId::ROOT, "etc", NodeFlags::DIR, 0, 0)
            .unwrap();
        let hosts = root_tree
            .add_child(etc, "hosts", NodeFlags::FILE, 64, 64)
            .unwrap();
        assert_eq!(root_tree.full_path(NodeId::ROOT).to_string_lossy(), "/");
        assert_eq!(root_tree.full_path(etc).to_string_lossy(), "/etc");
        assert_eq!(root_tree.full_path(hosts).to_string_lossy(), "/etc/hosts");
        assert!(!root_tree.full_path(hosts).to_string_lossy().contains('\\'));

        // Trailing slash & URI roots (S3/FTP/cloud) must stay pure '/'.
        let mut s3_tree = ScanTree::new("s3://archive-bucket/", SourceKind::CloudRemote);
        let daily = s3_tree
            .add_child(NodeId::ROOT, "daily", NodeFlags::DIR, 0, 0)
            .unwrap();
        let obj = s3_tree
            .add_child(daily, "dump.tar.gz", NodeFlags::FILE, 512, 512)
            .unwrap();
        assert_eq!(
            s3_tree.full_path(obj).to_string_lossy(),
            "s3://archive-bucket/daily/dump.tar.gz"
        );
        assert!(!s3_tree.full_path(obj).to_string_lossy().contains('\\'));

        // Windows local and UNC paths keep native separators.
        let mut win_tree = ScanTree::new(r"C:\Users", SourceKind::Folder);
        assert!(!win_tree.uses_posix_separators());
        let alice = win_tree
            .add_child(NodeId::ROOT, "alice", NodeFlags::DIR, 0, 0)
            .unwrap();
        assert_eq!(
            win_tree.full_path(alice),
            PathBuf::from(r"C:\Users").join("alice")
        );

        let mut unc_tree = ScanTree::new(r"\\nas\share", SourceKind::Folder);
        assert!(!unc_tree.uses_posix_separators());
        let clip = unc_tree
            .add_child(NodeId::ROOT, "clip.mp4", NodeFlags::FILE, 1024, 1024)
            .unwrap();
        assert_eq!(
            unc_tree.full_path(clip),
            PathBuf::from(r"\\nas\share").join("clip.mp4")
        );
    }
}
