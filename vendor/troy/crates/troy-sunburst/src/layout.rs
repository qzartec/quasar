use std::collections::{HashMap, HashSet};
use std::f32::consts::TAU;
use std::f64::consts::{FRAC_PI_2 as FRAC_PI_2_F64, TAU as TAU_F64};

use troy_model::{
    child_hue, folder_color, top_level_hue, FileCategory, NodeFlags, NodeId, OklchColor, Rgba8,
    ScanTree, ThemePalette,
};

const RESTRICTED_HUE: f32 = 290.0;

fn sanitize_f32(val: f32, fallback: f32) -> f32 {
    if val.is_finite() {
        val
    } else {
        fallback
    }
}

fn canonical_f32_bits(val: f32) -> u32 {
    if val.is_nan() {
        0x7FC0_0000
    } else if val == 0.0 {
        0
    } else {
        val.to_bits()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Point2 {
    pub x: f32,
    pub y: f32,
}

impl Point2 {
    #[must_use]
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    #[must_use]
    pub fn distance_to(self, other: Self) -> f32 {
        (self.x - other.x).hypot(self.y - other.y)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SunburstConfig {
    pub max_rings: u8,
    pub inner_radius_ratio: f32,
    pub ring_width_decay: f32,
    pub min_arc_angle_rad: f32,
    pub min_arc_px: f32,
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

impl SunburstConfig {
    #[must_use]
    pub fn config_hash(&self) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let mix = |acc: &mut u64, bytes: &[u8]| {
            for &b in bytes {
                *acc ^= u64::from(b);
                *acc = acc.wrapping_mul(0x0000_0100_0000_01b3);
            }
        };
        mix(&mut h, &[self.max_rings]);
        mix(&mut h, &canonical_f32_bits(self.inner_radius_ratio).to_le_bytes());
        mix(&mut h, &canonical_f32_bits(self.ring_width_decay).to_le_bytes());
        mix(&mut h, &canonical_f32_bits(self.min_arc_angle_rad).to_le_bytes());
        mix(&mut h, &canonical_f32_bits(self.min_arc_px).to_le_bytes());
        mix(&mut h, &canonical_f32_bits(self.sector_gap_px).to_le_bytes());
        h
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SectorKind {
    Folder,
    File,
    SmallerObjects { count: u32, parent_id: NodeId },
    HiddenSpace,
}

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
    #[must_use]
    pub fn angular_span(&self) -> f32 {
        (self.end_angle - self.start_angle).max(0.0)
    }

    #[must_use]
    pub fn mid_angle(&self) -> f32 {
        0.5 * (self.start_angle + self.end_angle)
    }

    #[must_use]
    pub fn mid_radius(&self) -> f32 {
        0.5 * (self.inner_radius + self.outer_radius)
    }

    #[must_use]
    pub fn centroid(&self, center: Point2) -> Point2 {
        let r = self.mid_radius();
        let (sin_a, cos_a) = self.mid_angle().sin_cos();
        Point2::new(center.x + r * cos_a, center.y + r * sin_a)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitResult {
    CenterHub,
    Sector(usize),
    Outside,
}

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
    start_angle: f64,
    end_angle: f64,
    parent_hue: f32,
}

impl SunburstLayout {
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
        let center = Point2::new(
            sanitize_f32(center.x, 0.0),
            sanitize_f32(center.y, 0.0),
        );
        let default_cfg = SunburstConfig::default();
        let max_radius = sanitize_f32(max_radius, 0.0).max(0.0);
        let inner_ratio =
            sanitize_f32(config.inner_radius_ratio, default_cfg.inner_radius_ratio)
                .clamp(0.05, 0.8);
        let inner_radius = max_radius * inner_ratio;
        let total_bytes = node_bytes(root_id);

        if config.max_rings == 0
            || max_radius <= inner_radius
            || !inner_radius.is_finite()
            || !max_radius.is_finite()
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
        let min_arc_angle_rad = f64::from(sanitize_f32(config.min_arc_angle_rad, 0.0).max(0.0));
        let min_arc_px = f64::from(sanitize_f32(config.min_arc_px, 0.0).max(0.0));
        let mut sectors = Vec::new();
        let mut stack = vec![LayoutFrame {
            parent_id: root_id,
            ring: 0,
            start_angle: -FRAC_PI_2_F64,
            end_angle: -FRAC_PI_2_F64 + TAU_F64,
            parent_hue: root_hue,
        }];

        while let Some(frame) = stack.pop() {
            let ring_idx = frame.ring as usize;
            if ring_idx >= ring_radii.len() {
                continue;
            }
            let (r_inner, r_outer) = ring_radii[ring_idx];
            if !r_inner.is_finite() || !r_outer.is_finite() || r_outer <= r_inner {
                continue;
            }
            let mid_r = f64::from((0.5 * (r_inner + r_outer)).max(1.0));
            let parent_span = frame.end_angle - frame.start_angle;
            if !parent_span.is_finite() || parent_span <= 1e-5 {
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

            let folder_count = children
                .iter()
                .filter(|&&id| {
                    tree.node(id).is_some_and(|n| {
                        n.flags.is_dir() && !n.flags.is_hidden_space() && !n.flags.is_restricted()
                    })
                })
                .count();
            let mut folder_rank = 0;

            let angle_threshold = min_arc_angle_rad.max(min_arc_px / mid_r);

            let frame_start_f32 = frame.start_angle as f32;
            let frame_end_f32 = frame.end_angle as f32;
            let mut cum_bytes = 0u64;
            let mut small_bytes = 0u64;
            let mut small_count = 0u32;
            let mut small_start_angle = frame.start_angle;
            let mut child_frames_to_push = Vec::new();

            for (index, cid) in children.into_iter().enumerate() {
                let Some(node) = tree.node(cid) else {
                    continue;
                };
                let cid_bytes = node_bytes(cid);
                let start_f64 = (frame.start_angle
                    + parent_span * (cum_bytes as f64 / parent_total as f64))
                    .clamp(frame.start_angle, frame.end_angle);
                cum_bytes = cum_bytes.saturating_add(cid_bytes);
                let end_f64 = if cum_bytes >= parent_total {
                    frame.end_angle
                } else {
                    (frame.start_angle + parent_span * (cum_bytes as f64 / parent_total as f64))
                        .clamp(start_f64, frame.end_angle)
                };
                let span_f64 = (end_f64 - start_f64).max(0.0);

                if span_f64 < angle_threshold {
                    if small_count == 0 {
                        small_start_angle = start_f64;
                    }
                    small_bytes = small_bytes.saturating_add(cid_bytes);
                    small_count = small_count.saturating_add(1);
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
                let share_of_root = ((cid_bytes as f64 / total_bytes as f64) as f32).clamp(0.0, 1.0);
                let start_angle = (start_f64 as f32).clamp(frame_start_f32, frame_end_f32);
                let end_angle = (end_f64 as f32).clamp(start_angle, frame_end_f32);

                sectors.push(SunburstSector {
                    node_id: Some(cid),
                    parent_id: frame.parent_id,
                    ring: frame.ring,
                    start_angle,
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
                        start_angle: start_f64,
                        end_angle: end_f64,
                        parent_hue: hue,
                    });
                }
            }

            if small_count > 0 && small_bytes > 0 {
                let base_small = palette.grouped_color(frame.parent_hue);
                let (inner_color, outer_color, rim_color) = gradient_colors(base_small);
                let start_angle = (small_start_angle as f32).clamp(frame_start_f32, frame_end_f32);
                sectors.push(SunburstSector {
                    node_id: None,
                    parent_id: frame.parent_id,
                    ring: frame.ring,
                    start_angle,
                    end_angle: frame_end_f32,
                    inner_radius: r_inner,
                    outer_radius: r_outer,
                    bytes: small_bytes,
                    share_of_root: ((small_bytes as f64 / total_bytes as f64) as f32)
                        .clamp(0.0, 1.0),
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

    #[must_use]
    pub fn hit_test(&self, point: Point2) -> HitResult {
        if !point.x.is_finite() || !point.y.is_finite() {
            return HitResult::Outside;
        }
        let dx = point.x - self.center.x;
        let dy = point.y - self.center.y;
        let r = dx.hypot(dy);
        if !r.is_finite() {
            return HitResult::Outside;
        }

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

    #[must_use]
    pub fn lineage_mask(&self, sector_idx: usize) -> Vec<bool> {
        let mut mask = vec![false; self.sectors.len()];
        let Some(selected) = self.sectors.get(sector_idx) else {
            return mask;
        };
        mask[sector_idx] = true;

        let mut node_to_sector = HashMap::with_capacity(self.sectors.len());
        let mut by_parent: HashMap<NodeId, Vec<usize>> = HashMap::new();
        for (idx, sector) in self.sectors.iter().enumerate() {
            if let Some(nid) = sector.node_id {
                node_to_sector.insert(nid, idx);
            }
            by_parent.entry(sector.parent_id).or_default().push(idx);
        }

        let mut cur_parent = selected.parent_id;
        while cur_parent != self.root_id {
            let Some(&idx) = node_to_sector.get(&cur_parent) else {
                break;
            };
            if mask[idx] {
                break;
            }
            mask[idx] = true;
            let next_parent = self.sectors[idx].parent_id;
            if next_parent == cur_parent {
                break;
            }
            cur_parent = next_parent;
        }

        if let Some(root_node) = selected.node_id {
            let mut active_nodes = HashSet::new();
            active_nodes.insert(root_node);
            let mut stack = vec![root_node];
            while let Some(parent) = stack.pop() {
                if let Some(children) = by_parent.get(&parent) {
                    for &idx in children {
                        if !mask[idx] {
                            mask[idx] = true;
                            if let Some(nid) = self.sectors[idx].node_id {
                                if active_nodes.insert(nid) {
                                    stack.push(nid);
                                }
                            }
                        }
                    }
                }
            }
        }

        mask
    }
}

fn compute_ring_radii(
    inner_radius: f32,
    outer_radius: f32,
    max_rings: u8,
    decay: f32,
) -> Vec<(f32, f32)> {
    let default_decay = SunburstConfig::default().ring_width_decay;
    let decay = sanitize_f32(decay, default_decay).clamp(0.4, 1.0);
    let inner_radius = sanitize_f32(inner_radius, 0.0).max(0.0);
    let outer_radius = sanitize_f32(outer_radius, inner_radius).max(inner_radius);
    let total_span = (outer_radius - inner_radius).max(0.0);
    let count = usize::from(max_rings);
    if count == 0 || !total_span.is_finite() || total_span <= 0.0 {
        return Vec::new();
    }
    let mut weights = Vec::with_capacity(count);
    let mut weight_sum = 0.0f64;
    let mut w = 1.0f64;
    let decay_f64 = f64::from(decay);
    for _ in 0..count {
        weights.push(w);
        weight_sum += w;
        w *= decay_f64;
    }

    let mut radii = Vec::with_capacity(count);
    let mut cur = f64::from(inner_radius);
    let span_f64 = f64::from(total_span);
    for weight in weights {
        let thickness = span_f64 * (weight / weight_sum);
        let next = (cur + thickness).min(f64::from(outer_radius));
        radii.push((cur as f32, next as f32));
        cur = next;
    }
    radii
}

fn flat_sector_colors(base: OklchColor) -> (Rgba8, Rgba8, Rgba8) {
    let flat = base.to_srgba8();
    let rim = base
        .with_lightness((base.l + 0.16).min(0.96))
        .with_alpha((base.a + 0.25).min(1.0))
        .to_srgba8();
    (flat, flat, rim)
}

fn gradient_colors(base: OklchColor) -> (Rgba8, Rgba8, Rgba8) {
    let inner = base.with_hue_shift(-5.0).with_lightness(base.l + 0.055).to_srgba8();
    let outer = base.with_hue_shift(5.0).with_lightness(base.l - 0.035).to_srgba8();
    let rim = base
        .with_lightness(base.l + 0.14)
        .with_alpha((base.a + 0.25).min(1.0))
        .to_srgba8();
    (inner, outer, rim)
}

fn angle_in_arc(theta: f32, start_angle: f32, end_angle: f32) -> bool {
    if !theta.is_finite() || !start_angle.is_finite() || !end_angle.is_finite() {
        return false;
    }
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
    use std::f32::consts::FRAC_PI_2;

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

        assert!((ring0[0].start_angle - (-FRAC_PI_2)).abs() < 1e-5);
        assert!((ring0[0].angular_span() - TAU * 0.5).abs() < 1e-4);
        assert!((ring0[1].angular_span() - TAU * 0.3).abs() < 1e-4);
        assert!((ring0[2].angular_span() - TAU * 0.2).abs() < 1e-4);

        let sum_span: f32 = ring0.iter().map(|s| s.angular_span()).sum();
        assert!((sum_span - TAU).abs() < 1e-4);

        let r0_width = ring0[0].outer_radius - ring0[0].inner_radius;
        let ring1 = layout.sectors.iter().find(|s| s.ring == 1).unwrap();
        let r1_width = ring1.outer_radius - ring1.inner_radius;
        assert!(r1_width < r0_width);

        assert_eq!(ring0[0].inner_color, ring0[0].outer_color);
        assert!(ring0[0].rim_color.relative_luminance() >= ring0[0].outer_color.relative_luminance());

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

        let r = layout.sectors[0].mid_radius();
        assert_eq!(
            layout.hit_test(Point2::new(center.x + 1.0, center.y - r)),
            HitResult::Sector(0)
        );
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

        let mask = layout.lineage_mask(nested_idx);
        assert!(mask[big_idx]);
        assert!(mask[nested_idx]);
        assert!(mask[leaf_idx]);
        assert!(!mask[other_idx]);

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

    #[test]
    fn guards_against_nan_and_inf_inputs() {
        let (tree, ..) = sample_tree();
        let palette = ThemePalette::obsidian_dark();
        let bad_cfg = SunburstConfig {
            max_rings: 5,
            inner_radius_ratio: f32::NAN,
            ring_width_decay: f32::INFINITY,
            min_arc_angle_rad: f32::NAN,
            min_arc_px: f32::NEG_INFINITY,
            sector_gap_px: f32::NAN,
        };
        let layout = SunburstLayout::compute(
            &tree,
            NodeId::ROOT,
            Point2::new(f32::NAN, f32::INFINITY),
            200.0,
            &palette,
            false,
            bad_cfg,
        );
        assert_eq!(layout.center, Point2::new(0.0, 0.0));
        assert!(!layout.sectors.is_empty());
        for s in &layout.sectors {
            assert!(s.start_angle.is_finite());
            assert!(s.end_angle.is_finite());
            assert!(s.inner_radius.is_finite());
            assert!(s.outer_radius.is_finite());
            assert!(s.outer_radius > s.inner_radius);
            assert!((0.0..=1.0).contains(&s.share_of_root));
        }
        assert_eq!(
            layout.hit_test(Point2::new(f32::NAN, 0.0)),
            HitResult::Outside
        );
        assert_eq!(
            layout.hit_test(Point2::new(f32::INFINITY, 10.0)),
            HitResult::Outside
        );
        assert!(!angle_in_arc(f32::NAN, 0.0, 1.0));
        assert!(!angle_in_arc(0.5, f32::INFINITY, 1.0));

        let nan_radius = SunburstLayout::compute(
            &tree,
            NodeId::ROOT,
            Point2::default(),
            f32::NAN,
            &palette,
            false,
            SunburstConfig::default(),
        );
        assert!(nan_radius.sectors.is_empty());
        assert_eq!(nan_radius.outer_radius, 0.0);

        let inf_radius = SunburstLayout::compute(
            &tree,
            NodeId::ROOT,
            Point2::default(),
            f32::INFINITY,
            &palette,
            false,
            SunburstConfig::default(),
        );
        assert!(inf_radius.sectors.is_empty());
    }

    #[test]
    fn cumulative_f64_angles_never_overshoot_tau_and_clamp_share() {
        let mut tree = ScanTree::new("/many", SourceKind::Folder);
        for i in 0..240 {
            tree.add_child(NodeId::ROOT, &format!("f_{i:03}.bin"), NodeFlags::FILE, 100, 100)
                .unwrap();
        }
        tree.recompute_aggregates();
        let palette = ThemePalette::obsidian_dark();
        let cfg = SunburstConfig {
            min_arc_angle_rad: 0.0,
            min_arc_px: 0.0,
            ..SunburstConfig::default()
        };
        let layout = SunburstLayout::compute(
            &tree,
            NodeId::ROOT,
            Point2::default(),
            300.0,
            &palette,
            false,
            cfg,
        );
        assert_eq!(layout.sectors.len(), 240);
        let frame_start = -FRAC_PI_2;
        let frame_end = -FRAC_PI_2 + TAU;
        let mut prev_end = frame_start;
        for sec in &layout.sectors {
            assert!(sec.start_angle >= frame_start - 1e-6);
            assert!(sec.end_angle <= frame_end + 1e-6);
            assert!(sec.end_angle >= sec.start_angle);
            assert!((sec.start_angle - prev_end).abs() < 1e-5);
            assert!((0.0..=1.0).contains(&sec.share_of_root));
            prev_end = sec.end_angle;
        }
        assert!((prev_end - frame_end).abs() < 1e-5);

        let mut filtered = vec![0u64; tree.len()];
        filtered[NodeId::ROOT.index()] = 100;
        for cid in tree.children(NodeId::ROOT) {
            filtered[cid.index()] = 200;
        }
        let clamped = SunburstLayout::compute_filtered(
            &tree,
            NodeId::ROOT,
            Point2::default(),
            200.0,
            &palette,
            false,
            cfg,
            Some(&filtered),
        );
        assert!(clamped.sectors.iter().all(|s| (0.0..=1.0).contains(&s.share_of_root)));
    }

    #[test]
    fn config_hash_detects_changes_and_canonicalizes_special_floats() {
        let a = SunburstConfig::default();
        let mut b = a;
        assert_eq!(a.config_hash(), b.config_hash());
        b.max_rings = 7;
        assert_ne!(a.config_hash(), b.config_hash());

        let neg_zero = SunburstConfig {
            sector_gap_px: -0.0,
            ..a
        };
        let pos_zero = SunburstConfig {
            sector_gap_px: 0.0,
            ..a
        };
        assert_eq!(neg_zero.config_hash(), pos_zero.config_hash());

        let nan_cfg_1 = SunburstConfig {
            min_arc_px: f32::NAN,
            ..a
        };
        let nan_cfg_2 = SunburstConfig {
            min_arc_px: f32::from_bits(0x7FC0_1234),
            ..a
        };
        assert_eq!(nan_cfg_1.config_hash(), nan_cfg_2.config_hash());
    }
}
