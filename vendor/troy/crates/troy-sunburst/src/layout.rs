//! Pure polar sunburst geometry, OKLCH jewel-tone coloring, hit-testing,
//! and lineage spotlight calculation.

use std::f32::consts::{FRAC_PI_2, TAU};

use troy_model::{
    child_hue, folder_color, top_level_hue, FileCategory, NodeFlags, NodeId, OklchColor, Rgba8,
    ScanTree, ThemePalette,
};

const RESTRICTED_HUE: f32 = 290.0;

/// 2D screen-space point in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Point2 {
    pub x: f32,
    pub y: f32,
}

impl Point2 {
    /// Creates a new `Point2`.
    #[must_use]
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    /// Euclidean distance to `other`.
    #[must_use]
    pub fn distance_to(self, other: Self) -> f32 {
        (self.x - other.x).hypot(self.y - other.y)
    }
}

/// Geometry and culling configuration for [`SunburstLayout::compute`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SunburstConfig {
    /// Maximum number of concentric rings rendered around the center hub (typically 5–7).
    pub max_rings: u8,
    /// Center hub radius as a fraction of `max_radius`.
    pub inner_radius_ratio: f32,
    /// Multiplicative ring width decay for each subsequent outer ring (`< 1.0` tapers outward).
    pub ring_width_decay: f32,
    /// Minimum angular span (radians) before consolidating siblings into `SmallerObjects`.
    pub min_arc_angle_rad: f32,
    /// Minimum arc length (pixels) at the ring's mid-radius before consolidating siblings.
    pub min_arc_px: f32,
    /// Visual hairline gap hint (pixels) between adjacent sectors for the renderer.
    pub sector_gap_px: f32,
}

impl Default for SunburstConfig {
    fn default() -> Self {
        Self {
            max_rings: 6,
            inner_radius_ratio: 0.26,
            ring_width_decay: 0.86,
            min_arc_angle_rad: 1.5_f32.to_radians(),
            min_arc_px: 2.0,
            sector_gap_px: 0.9,
        }
    }
}

/// Semantic kind of a computed sunburst wedge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SectorKind {
    Folder,
    File,
    SmallerObjects { count: u32, parent_id: NodeId },
    HiddenSpace,
}

/// A single laid-out sunburst sector wedge with precomputed OKLCH vertex gradient colors.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SunburstSector {
    pub node_id: Option<NodeId>,
    pub parent_id: NodeId,
    pub ring: u8,
    pub start_angle: f32,
    pub end_angle: f32,
    pub inner_radius: f32,
    pub outer_radius: f32,
    pub bytes: u64,
    pub share_of_root: f32,
    pub kind: SectorKind,
    pub file_category: Option<FileCategory>,
    pub inner_color: Rgba8,
    pub outer_color: Rgba8,
    pub rim_color: Rgba8,
    pub flags: NodeFlags,
}

impl SunburstSector {
    /// Angular span of this sector in radians.
    #[must_use]
    pub fn angular_span(&self) -> f32 {
        (self.end_angle - self.start_angle).max(0.0)
    }

    /// Midpoint angle of this sector in radians.
    #[must_use]
    pub fn mid_angle(&self) -> f32 {
        0.5 * (self.start_angle + self.end_angle)
    }

    /// Midpoint radius of this sector in pixels.
    #[must_use]
    pub fn mid_radius(&self) -> f32 {
        0.5 * (self.inner_radius + self.outer_radius)
    }

    /// Cartesian midpoint of this wedge relative to `center`.
    #[must_use]
    pub fn centroid(&self, center: Point2) -> Point2 {
        let r = self.mid_radius();
        let (sin_a, cos_a) = self.mid_angle().sin_cos();
        Point2::new(center.x + r * cos_a, center.y + r * sin_a)
    }
}

/// Result of polar hit-testing a point against a [`SunburstLayout`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitResult {
    CenterHub,
    Sector(usize),
    Outside,
}

/// Complete geometry snapshot of the sunburst diagram for a given root node and viewport.
#[derive(Debug, Clone, PartialEq)]
pub struct SunburstLayout {
    pub root_id: NodeId,
    pub center: Point2,
    pub inner_radius: f32,
    pub outer_radius: f32,
    pub sectors: Vec<SunburstSector>,
    pub total_bytes: u64,
}

struct LayoutFrame {
    parent_id: NodeId,
    ring: u8,
    start_angle: f32,
    end_angle: f32,
    parent_hue: f32,
}

impl SunburstLayout {
    /// Computes the sunburst layout clockwise starting at 12:00 (`-FRAC_PI_2`).
    ///
    /// Sectors are sorted descending by `allocated_bytes` (tie-broken by name via
    /// [`ScanTree::sorted_children`]), strictly proportional in angle, with progressive
    /// outward ring tapering, small-neighbor consolidation into [`SectorKind::SmallerObjects`],
    /// inherited folder colors and extension-based file hues,
    /// soft inner→outer vertex gradient stops, and a luminescent outer `rim_color`.
    #[must_use]
    pub fn compute(
        tree: &ScanTree,
        root_id: NodeId,
        center: Point2,
        max_radius: f32,
        palette: &ThemePalette,
        is_admin: bool,
        config: SunburstConfig,
    ) -> Self {
        Self::compute_filtered(
            tree, root_id, center, max_radius, palette, is_admin, config, None,
        )
    }

    /// Computes the sunburst layout with optional per-node filtered byte weights
    /// (e.g. from the Owner multi-filter). When `filtered_bytes` is `None`, uses
    /// each node's full `allocated_bytes`.
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn compute_filtered(
        tree: &ScanTree,
        root_id: NodeId,
        center: Point2,
        max_radius: f32,
        palette: &ThemePalette,
        is_admin: bool,
        config: SunburstConfig,
        filtered_bytes: Option<&[u64]>,
    ) -> Self {
        let node_bytes = |id: NodeId| -> u64 {
            if let Some(fb) = filtered_bytes {
                fb.get(id.index()).copied().unwrap_or(0)
            } else {
                tree.node(id).map_or(0, |n| n.allocated_bytes)
            }
        };
        let max_radius = max_radius.max(0.0);
        let inner_radius = max_radius * config.inner_radius_ratio.clamp(0.05, 0.8);
        let total_bytes = node_bytes(root_id);

        if config.max_rings == 0
            || max_radius <= inner_radius
            || total_bytes == 0
            || tree.node(root_id).is_none()
        {
            return Self {
                root_id,
                center,
                inner_radius,
                outer_radius: max_radius,
                sectors: Vec::new(),
                total_bytes,
            };
        }

        let ring_radii = compute_ring_radii(
            inner_radius,
            max_radius,
            config.max_rings,
            config.ring_width_decay,
        );

        let root_hue = top_level_hue(0);
        let admin_mode = is_admin || palette.is_admin;
        let mut sectors = Vec::new();
        let mut stack = vec![LayoutFrame {
            parent_id: root_id,
            ring: 0,
            start_angle: -FRAC_PI_2,
            end_angle: -FRAC_PI_2 + TAU,
            parent_hue: root_hue,
        }];

        while let Some(frame) = stack.pop() {
            let ring_idx = frame.ring as usize;
            if ring_idx >= ring_radii.len() {
                continue;
            }
            let (r_inner, r_outer) = ring_radii[ring_idx];
            let mid_r = (0.5 * (r_inner + r_outer)).max(1.0);
            let parent_span = frame.end_angle - frame.start_angle;
            if parent_span <= 1e-5 {
                continue;
            }

            let mut children: Vec<NodeId> = tree
                .children(frame.parent_id)
                .filter(|&cid| node_bytes(cid) > 0)
                .collect();
            children.sort_by(|&a, &b| {
                node_bytes(b)
                    .cmp(&node_bytes(a))
                    .then_with(|| tree.name(a).cmp(tree.name(b)))
            });
            if children.is_empty() {
                continue;
            }

            let parent_total: u64 = children
                .iter()
                .map(|&cid| node_bytes(cid))
                .fold(0u64, u64::saturating_add);
            if parent_total == 0 {
                continue;
            }

            let folder_count = children.iter().filter(|&&id| tree.node(id).is_some_and(|n|
                n.flags.is_dir() && !n.flags.is_hidden_space() && !n.flags.is_restricted()
            )).count();
            let mut folder_rank = 0;

            let angle_threshold = config
                .min_arc_angle_rad
                .max(0.0)
                .max(config.min_arc_px.max(0.0) / mid_r);

            let mut cursor_angle = frame.start_angle;
            let mut small_bytes = 0u64;
            let mut small_count = 0u32;
            let mut small_start_angle = cursor_angle;
            let mut child_frames_to_push = Vec::new();

            for (index, cid) in children.into_iter().enumerate() {
                let Some(node) = tree.node(cid) else {
                    continue;
                };
                let cid_bytes = node_bytes(cid);
                let frac = cid_bytes as f64 / parent_total as f64;
                let span = (parent_span as f64 * frac) as f32;
                let end_angle = cursor_angle + span;

                if span < angle_threshold {
                    if small_count == 0 {
                        small_start_angle = cursor_angle;
                    }
                    small_bytes = small_bytes.saturating_add(cid_bytes);
                    small_count = small_count.saturating_add(1);
                    cursor_angle = end_angle;
                    continue;
                }

                let mut file_category = None;
                let (kind, hue, base_oklch) = if node.flags.is_hidden_space() {
                    let h = if admin_mode { 290.0 } else { 282.0 };
                    let l = if palette.is_dark { 0.44 } else { 0.62 };
                    let c = if admin_mode { 0.14 } else { 0.08 };
                    (SectorKind::HiddenSpace, h, OklchColor::new(l, c, h, 0.72))
                } else if node.flags.is_restricted() {
                    let l = if palette.is_dark { 0.48 } else { 0.56 };
                    let c = if admin_mode { 0.18 } else { 0.15 };
                    let kind = if node.flags.is_dir() {
                        SectorKind::Folder
                    } else {
                        SectorKind::File
                    };
                    (kind, RESTRICTED_HUE, OklchColor::new(l, c, RESTRICTED_HUE, 0.92))
                } else if node.flags.is_dir() {
                    let hue = if frame.ring == 0 {
                        top_level_hue(folder_rank)
                    } else if frame.parent_hue == RESTRICTED_HUE {
                        RESTRICTED_HUE
                    } else {
                        let shifted = child_hue(frame.parent_hue, folder_rank, folder_count);
                        if frame.parent_hue > 320.0 {
                            if shifted < 180.0 { 359.0 } else { shifted.max(326.0) }
                        } else {
                            shifted.clamp(115.0, 275.0)
                        }
                    };
                    folder_rank += 1;
                    (SectorKind::Folder, hue, folder_color(hue, ring_idx, palette.is_dark))
                } else {
                    let category = FileCategory::from_name(tree.name(cid));
                    file_category = Some(category);
                    let color = palette.map_file_color(category, ring_idx, index);
                    (SectorKind::File, color.h, color)
                };

                let (inner_color, outer_color, rim_color) = match kind {
                    SectorKind::Folder | SectorKind::File => flat_sector_colors(base_oklch),
                    SectorKind::HiddenSpace | SectorKind::SmallerObjects { .. } => {
                        gradient_colors(base_oklch)
                    }
                };
                let share_of_root = (cid_bytes as f64 / total_bytes as f64) as f32;

                sectors.push(SunburstSector {
                    node_id: Some(cid),
                    parent_id: frame.parent_id,
                    ring: frame.ring,
                    start_angle: cursor_angle,
                    end_angle,
                    inner_radius: r_inner,
                    outer_radius: r_outer,
                    bytes: cid_bytes,
                    share_of_root,
                    kind,
                    file_category,
                    inner_color,
                    outer_color,
                    rim_color,
                    flags: node.flags,
                });

                if kind == SectorKind::Folder && usize::from(frame.ring + 1) < ring_radii.len() {
                    child_frames_to_push.push(LayoutFrame {
                        parent_id: cid,
                        ring: frame.ring + 1,
                        start_angle: cursor_angle,
                        end_angle,
                        parent_hue: hue,
                    });
                }

                cursor_angle = end_angle;
            }

            if small_count > 0 && small_bytes > 0 {
                let base_small = palette.grouped_color(frame.parent_hue);
                let (inner_color, outer_color, rim_color) = gradient_colors(base_small);
                sectors.push(SunburstSector {
                    node_id: None,
                    parent_id: frame.parent_id,
                    ring: frame.ring,
                    start_angle: small_start_angle,
                    end_angle: frame.end_angle,
                    inner_radius: r_inner,
                    outer_radius: r_outer,
                    bytes: small_bytes,
                    share_of_root: (small_bytes as f64 / total_bytes as f64) as f32,
                    file_category: None,
                    kind: SectorKind::SmallerObjects {
                        count: small_count,
                        parent_id: frame.parent_id,
                    },
                    inner_color,
                    outer_color,
                    rim_color,
                    flags: NodeFlags::NONE,
                });
            }

            // Push in reverse so first-child subtrees expand first for deterministic ordering.
            for child_frame in child_frames_to_push.into_iter().rev() {
                stack.push(child_frame);
            }
        }

        Self {
            root_id,
            center,
            inner_radius,
            outer_radius: max_radius,
            sectors,
            total_bytes,
        }
    }

    /// Performs exact polar hit-testing, handling the `0 / 2π` seam cleanly.
    #[must_use]
    pub fn hit_test(&self, point: Point2) -> HitResult {
        let dx = point.x - self.center.x;
        let dy = point.y - self.center.y;
        let r = dx.hypot(dy);

        if r < self.inner_radius {
            return HitResult::CenterHub;
        }
        if r > self.outer_radius {
            return HitResult::Outside;
        }

        let theta = dy.atan2(dx);
        for (idx, sector) in self.sectors.iter().enumerate() {
            if r < sector.inner_radius || r > sector.outer_radius {
                continue;
            }
            if angle_in_arc(theta, sector.start_angle, sector.end_angle) {
                return HitResult::Sector(idx);
            }
        }

        HitResult::Outside
    }

    /// Computes a **Lineage Spotlight** mask of length `self.sectors.len()`.
    ///
    /// Returns `true` for `sector_idx`, all its ancestor folder sectors up to the root,
    /// and all its descendant sectors. Unrelated sectors are `false` and should be dimmed
    /// to `SPOTLIGHT_DIM_FACTOR` (`0.72`).
    #[must_use]
    pub fn lineage_mask(&self, sector_idx: usize) -> Vec<bool> {
        let mut mask = vec![false; self.sectors.len()];
        let Some(selected) = self.sectors.get(sector_idx) else {
            return mask;
        };
        mask[sector_idx] = true;

        // Walk ancestors upward via parent_id matching node_id.
        let mut cur_parent = selected.parent_id;
        while cur_parent != self.root_id {
            let mut found = None;
            for (idx, sector) in self.sectors.iter().enumerate() {
                if sector.node_id == Some(cur_parent) {
                    mask[idx] = true;
                    found = Some(sector.parent_id);
                    break;
                }
            }
            match found {
                Some(next_parent) if next_parent != cur_parent => cur_parent = next_parent,
                _ => break,
            }
        }

        // Propagate downward to all descendants if the selected sector represents a node.
        if let Some(root_node) = selected.node_id {
            let mut active_nodes = vec![root_node];
            let mut changed = true;
            while changed {
                changed = false;
                for (idx, sector) in self.sectors.iter().enumerate() {
                    if !mask[idx] && active_nodes.contains(&sector.parent_id) {
                        mask[idx] = true;
                        if let Some(nid) = sector.node_id {
                            active_nodes.push(nid);
                        }
                        changed = true;
                    }
                }
            }
        }

        mask
    }
}

/// Computes progressively tapering ring radius pairs `(inner, outer)`.
fn compute_ring_radii(
    inner_radius: f32,
    outer_radius: f32,
    max_rings: u8,
    decay: f32,
) -> Vec<(f32, f32)> {
    let decay = decay.clamp(0.4, 1.0);
    let total_span = (outer_radius - inner_radius).max(0.0);
    let count = usize::from(max_rings);
    let mut weights = Vec::with_capacity(count);
    let mut weight_sum = 0.0f32;
    let mut w = 1.0f32;
    for _ in 0..count {
        weights.push(w);
        weight_sum += w;
        w *= decay;
    }

    let mut radii = Vec::with_capacity(count);
    let mut cur = inner_radius;
    for weight in weights {
        let thickness = total_span * (weight / weight_sum);
        let next = cur + thickness;
        radii.push((cur, next));
        cur = next;
    }
    radii
}

/// Crisp uniform flat fill for folder and file wedges (folders are visually
/// distinguished by a fine 45° cross-hatch pattern in the renderer).
fn flat_sector_colors(base: OklchColor) -> (Rgba8, Rgba8, Rgba8) {
    let flat = base.to_srgba8();
    let rim = base
        .with_lightness((base.l + 0.16).min(0.96))
        .with_alpha((base.a + 0.25).min(1.0))
        .to_srgba8();
    (flat, flat, rim)
}

/// Produces soft inner/outer vertex gradient stops and a luminescent rim highlight
/// for special consolidated sectors (`SmallerObjects`, `HiddenSpace`).
fn gradient_colors(base: OklchColor) -> (Rgba8, Rgba8, Rgba8) {
    let inner = base.with_hue_shift(-5.0).with_lightness(base.l + 0.055).to_srgba8();
    let outer = base.with_hue_shift(5.0).with_lightness(base.l - 0.035).to_srgba8();
    let rim = base
        .with_lightness(base.l + 0.14)
        .with_alpha((base.a + 0.25).min(1.0))
        .to_srgba8();
    (inner, outer, rim)
}

/// Checks whether `theta` falls within the clockwise arc `[start_angle, end_angle]`,
/// robustly handling wrap-around across the `0 / 2π` seam.
fn angle_in_arc(theta: f32, start_angle: f32, end_angle: f32) -> bool {
    let span = end_angle - start_angle;
    if span <= 0.0 {
        return false;
    }
    if span >= TAU - 1e-4 {
        return true;
    }
    let delta = (theta - start_angle).rem_euclid(TAU);
    delta <= span + 1e-5
}

#[cfg(test)]
mod tests {
    use super::*;
    use troy_model::SourceKind;

    fn sample_tree() -> (ScanTree, NodeId, NodeId, NodeId, NodeId) {
        let mut tree = ScanTree::new("C:\\", SourceKind::LocalVolume);
        let big = tree
            .add_child(NodeId::ROOT, "BigDir", NodeFlags::DIR, 0, 0)
            .unwrap();
        let nested = tree
            .add_child(big, "Nested", NodeFlags::DIR, 0, 0)
            .unwrap();
        let leaf = tree
            .add_child(nested, "archive.tar", NodeFlags::FILE, 500, 500)
            .unwrap();
        let other = tree
            .add_child(NodeId::ROOT, "Media", NodeFlags::DIR, 0, 0)
            .unwrap();
        tree.add_child(other, "clip.mp4", NodeFlags::FILE, 300, 300)
            .unwrap();
        tree.add_child(NodeId::ROOT, "root.bin", NodeFlags::FILE, 200, 200)
            .unwrap();
        tree.recompute_aggregates();
        (tree, big, nested, leaf, other)
    }

    #[test]
    fn point2_distance_and_empty_layouts() {
        let a = Point2::new(0.0, 0.0);
        let b = Point2::new(3.0, 4.0);
        assert!((a.distance_to(b) - 5.0).abs() < 1e-5);

        let empty_tree = ScanTree::new("/empty", SourceKind::Folder);
        let palette = ThemePalette::obsidian_dark();
        let layout = SunburstLayout::compute(
            &empty_tree,
            NodeId::ROOT,
            Point2::new(100.0, 100.0),
            200.0,
            &palette,
            false,
            SunburstConfig::default(),
        );
        assert!(layout.sectors.is_empty());
        assert_eq!(layout.total_bytes, 0);
        assert_eq!(layout.hit_test(Point2::new(100.0, 100.0)), HitResult::CenterHub);
        assert_eq!(layout.hit_test(Point2::new(500.0, 500.0)), HitResult::Outside);

        // Zero rings & zero radius guard.
        let (tree, ..) = sample_tree();
        let zero_rings = SunburstLayout::compute(
            &tree,
            NodeId::ROOT,
            Point2::default(),
            200.0,
            &palette,
            false,
            SunburstConfig {
                max_rings: 0,
                ..SunburstConfig::default()
            },
        );
        assert!(zero_rings.sectors.is_empty());

        let zero_radius = SunburstLayout::compute(
            &tree,
            NodeId::ROOT,
            Point2::default(),
            0.0,
            &palette,
            false,
            SunburstConfig::default(),
        );
        assert!(zero_radius.sectors.is_empty());
    }

    #[test]
    fn files_keep_category_colors_when_drilling_down_in_both_themes() {
        let (tree, big, nested, leaf, _) = sample_tree();
        for palette in [ThemePalette::obsidian_dark(), ThemePalette::daylight_light()] {
            for root in [NodeId::ROOT, big, nested] {
                let layout = SunburstLayout::compute(
                    &tree,
                    root,
                    Point2::default(),
                    250.0,
                    &palette,
                    false,
                    SunburstConfig::default(),
                );
                let file = layout.sectors.iter().find(|s| s.node_id == Some(leaf)).unwrap();
                assert_eq!(file.file_category, Some(FileCategory::Archive));
                let archive = palette.map_file_color(FileCategory::Archive, file.ring as usize, 0);
                let (f_in, f_out, _) = flat_sector_colors(archive);
                assert_eq!(file.inner_color, f_in);
                assert_eq!(file.outer_color, f_out);
                assert_eq!(file.inner_color, file.outer_color);
                for (index, sec) in layout.sectors.iter().filter(|s| s.ring == 0).enumerate() {
                    let base = if let Some(category) = sec.file_category {
                        palette.map_file_color(category, 0, index)
                    } else {
                        assert_eq!(sec.kind, SectorKind::Folder);
                        folder_color(top_level_hue(index), 0, palette.is_dark)
                    };
                    let (exp_in, exp_out, _) = flat_sector_colors(base);
                    assert_eq!(sec.inner_color, exp_in);
                    assert_eq!(sec.outer_color, exp_out);
                    assert_eq!(sec.inner_color, sec.outer_color);
                }
            }
        }
    }

    #[test]
    fn layout_sorts_descending_clockwise_and_preserves_proportionality() {
        let (tree, big, _nested, _leaf, other) = sample_tree();
        let palette = ThemePalette::obsidian_dark();
        let cfg = SunburstConfig::default();
        let layout = SunburstLayout::compute(
            &tree,
            NodeId::ROOT,
            Point2::new(200.0, 200.0),
            180.0,
            &palette,
            false,
            cfg,
        );

        let ring0: Vec<&SunburstSector> = layout.sectors.iter().filter(|s| s.ring == 0).collect();
        assert_eq!(ring0.len(), 3);
        assert_eq!(ring0[0].node_id, Some(big));
        assert_eq!(ring0[1].node_id, Some(other));
        assert_eq!(ring0[2].kind, SectorKind::File);

        // Starts at 12:00 (-FRAC_PI_2) clockwise.
        assert!((ring0[0].start_angle - (-FRAC_PI_2)).abs() < 1e-5);
        assert!((ring0[0].angular_span() - TAU * 0.5).abs() < 1e-4);
        assert!((ring0[1].angular_span() - TAU * 0.3).abs() < 1e-4);
        assert!((ring0[2].angular_span() - TAU * 0.2).abs() < 1e-4);

        // Verify contiguous angles & full 2π coverage.
        let sum_span: f32 = ring0.iter().map(|s| s.angular_span()).sum();
        assert!((sum_span - TAU).abs() < 1e-4);

        // Verify outer rings progressively taper.
        let r0_width = ring0[0].outer_radius - ring0[0].inner_radius;
        let ring1 = layout.sectors.iter().find(|s| s.ring == 1).unwrap();
        let r1_width = ring1.outer_radius - ring1.inner_radius;
        assert!(r1_width < r0_width);

        // Verify flat folder fill & brighter rim highlight (folders use 45° cross-hatching).
        assert_eq!(ring0[0].inner_color, ring0[0].outer_color);
        assert!(ring0[0].rim_color.relative_luminance() >= ring0[0].outer_color.relative_luminance());

        // Verify centroid helper sits within sector bounds.
        let c = ring0[0].centroid(layout.center);
        assert_eq!(layout.hit_test(c), HitResult::Sector(0));
    }

    #[test]
    fn smaller_objects_consolidation_and_special_node_colors() {
        let mut tree = ScanTree::new("/vol", SourceKind::LocalVolume);
        tree.add_child(NodeId::ROOT, "Huge", NodeFlags::FILE, 900, 900)
            .unwrap();
        let hidden = tree
            .add_child(NodeId::ROOT, "Hidden", NodeFlags::HIDDEN_SPACE, 40, 40)
            .unwrap();
        let restricted = tree
            .add_child(
                NodeId::ROOT,
                "Secret",
                NodeFlags::from_bits_truncate(NodeFlags::DIR.bits() | NodeFlags::RESTRICTED.bits()),
                0,
                0,
            )
            .unwrap();
        tree.add_child(restricted, "locked.bin", NodeFlags::FILE, 50, 50)
            .unwrap();
        for i in 0..10 {
            tree.add_child(NodeId::ROOT, &format!("tiny_{i}.dat"), NodeFlags::FILE, 1, 1)
                .unwrap();
        }
        tree.recompute_aggregates();

        let dark = ThemePalette::obsidian_dark();
        let layout = SunburstLayout::compute(
            &tree,
            NodeId::ROOT,
            Point2::new(0.0, 0.0),
            200.0,
            &dark,
            true,
            SunburstConfig::default(),
        );

        assert!(layout.sectors.iter().any(|s| s.node_id == Some(hidden) && s.kind == SectorKind::HiddenSpace));
        assert!(layout.sectors.iter().any(|s| s.node_id == Some(restricted) && s.flags.is_restricted()));
        let small = layout
            .sectors
            .iter()
            .find(|s| matches!(s.kind, SectorKind::SmallerObjects { .. }))
            .expect("expected SmallerObjects consolidation sector");
        assert_eq!(
            small.kind,
            SectorKind::SmallerObjects {
                count: 10,
                parent_id: NodeId::ROOT
            }
        );
        assert_eq!(small.bytes, 10);
        assert!(small.node_id.is_none());
        assert!(small.inner_color.a < 255 && small.inner_color.b > small.inner_color.r);

        // Light theme + non-admin branch.
        let light = ThemePalette::daylight_light();
        let light_layout = SunburstLayout::compute(
            &tree,
            NodeId::ROOT,
            Point2::new(0.0, 0.0),
            200.0,
            &light,
            false,
            SunburstConfig::default(),
        );
        assert!(!light_layout.sectors.is_empty());
    }

    #[test]
    fn hit_test_handles_zero_two_pi_seam_and_boundaries() {
        let (tree, ..) = sample_tree();
        let palette = ThemePalette::obsidian_dark();
        let center = Point2::new(100.0, 100.0);
        let layout = SunburstLayout::compute(
            &tree,
            NodeId::ROOT,
            center,
            200.0,
            &palette,
            false,
            SunburstConfig::default(),
        );

        assert_eq!(layout.hit_test(center), HitResult::CenterHub);
        assert_eq!(layout.hit_test(Point2::new(100.0, 350.0)), HitResult::Outside);

        // Right at 12:00 (-FRAC_PI_2) slightly clockwise hits sector 0.
        let r = layout.sectors[0].mid_radius();
        assert_eq!(
            layout.hit_test(Point2::new(center.x + 1.0, center.y - r)),
            HitResult::Sector(0)
        );
        // Slightly counter-clockwise of 12:00 wraps around to the last ring-0 sector.
        let last_ring0_idx = layout
            .sectors
            .iter()
            .enumerate()
            .filter(|(_, s)| s.ring == 0)
            .map(|(i, _)| i)
            .next_back()
            .unwrap();
        assert_eq!(
            layout.hit_test(Point2::new(center.x - 1.0, center.y - r)),
            HitResult::Sector(last_ring0_idx)
        );

        // Full 2π single-sector arc matches every angle.
        assert!(angle_in_arc(0.0, -FRAC_PI_2, -FRAC_PI_2 + TAU));
        assert!(!angle_in_arc(0.0, 1.0, 1.0));
        assert!(angle_in_arc(0.1, TAU - 0.2, TAU + 0.3));
    }

    #[test]
    fn lineage_mask_highlights_ancestors_and_descendants() {
        let (tree, big, nested, leaf, other) = sample_tree();
        let palette = ThemePalette::obsidian_dark();
        let layout = SunburstLayout::compute(
            &tree,
            NodeId::ROOT,
            Point2::new(0.0, 0.0),
            200.0,
            &palette,
            false,
            SunburstConfig::default(),
        );

        let big_idx = layout.sectors.iter().position(|s| s.node_id == Some(big)).unwrap();
        let nested_idx = layout.sectors.iter().position(|s| s.node_id == Some(nested)).unwrap();
        let leaf_idx = layout.sectors.iter().position(|s| s.node_id == Some(leaf)).unwrap();
        let other_idx = layout.sectors.iter().position(|s| s.node_id == Some(other)).unwrap();

        // Selecting middle node highlights parent (big), self (nested), and child (leaf).
        let mask = layout.lineage_mask(nested_idx);
        assert!(mask[big_idx]);
        assert!(mask[nested_idx]);
        assert!(mask[leaf_idx]);
        assert!(!mask[other_idx]);

        // Out-of-bounds index yields all false.
        let empty_mask = layout.lineage_mask(999);
        assert!(empty_mask.iter().all(|&v| !v));
    }

    #[test]
    fn restricted_file_and_deep_hue_inheritance() {
        let mut tree = ScanTree::new("/", SourceKind::LocalVolume);
        let dir = tree
            .add_child(NodeId::ROOT, "Top", NodeFlags::DIR, 0, 0)
            .unwrap();
        let c1 = tree.add_child(dir, "A", NodeFlags::DIR, 0, 0).unwrap();
        let c2 = tree.add_child(dir, "B", NodeFlags::DIR, 0, 0).unwrap();
        tree.add_child(c1, "f1", NodeFlags::FILE, 500, 500).unwrap();
        tree.add_child(c2, "f2", NodeFlags::FILE, 400, 400).unwrap();
        tree.add_child(
            NodeId::ROOT,
            "locked.sys",
            NodeFlags::from_bits_truncate(NodeFlags::FILE.bits() | NodeFlags::RESTRICTED.bits()),
            100,
            100,
        )
        .unwrap();
        tree.recompute_aggregates();

        let palette = ThemePalette::obsidian_dark();
        let layout = SunburstLayout::compute(
            &tree,
            NodeId::ROOT,
            Point2::new(0.0, 0.0),
            200.0,
            &palette,
            false,
            SunburstConfig::default(),
        );
        assert!(layout.sectors.iter().any(|s| s.kind == SectorKind::File && s.flags.is_restricted()));
        assert!(layout.sectors.iter().any(|s| s.ring == 2));
    }
}
