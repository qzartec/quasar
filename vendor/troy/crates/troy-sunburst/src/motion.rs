use std::f32::consts::TAU;

use troy_model::{MotionPreset, NodeId, Rgba8};

use crate::layout::Point2;
use crate::spring::{SpringParams, SpringState};

pub const MAX_BLOSSOM_RINGS: usize = 8;
pub const BLOSSOM_STAGGER_SEC: f32 = 0.035;
pub const MAX_GHOST_PETALS: usize = 4;
pub const MAX_COLLAPSE_ANIMS: usize = 8;
pub const SCAN_THROTTLE_HZ: f32 = 30.0;
pub const ECO_SCAN_THROTTLE_HZ: f32 = 20.0;
pub const SPOTLIGHT_DIM_FACTOR: f32 = 0.72;
pub const HOVER_LIFT_PX: f32 = 5.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HoverTarget {
    Node(NodeId),
    SmallerGroup(NodeId),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GhostPetal {
    pub start: Point2,
    pub control: Point2,
    pub end: Point2,
    pub color: Rgba8,
    pub progress: SpringState,
}

impl GhostPetal {
    #[must_use]
    pub fn sample(&self, t: f32) -> Point2 {
        let t = if t.is_finite() {
            t.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let u = 1.0 - t;
        let uu = u * u;
        let tt = t * t;
        let two_ut = 2.0 * u * t;
        Point2::new(
            uu * self.start.x + two_ut * self.control.x + tt * self.end.x,
            uu * self.start.y + two_ut * self.control.y + tt * self.end.y,
        )
    }

    #[must_use]
    pub fn current_pos(&self) -> Point2 {
        self.sample(self.progress.value_f32())
    }

    #[must_use]
    pub fn current_scale(&self) -> f32 {
        let t = self.progress.value_f32().clamp(0.0, 1.0);
        1.0 - 0.55 * t
    }

    #[must_use]
    pub fn current_opacity(&self) -> f32 {
        let t = self.progress.value_f32().clamp(0.0, 1.0);
        1.0 - 0.85 * t * t
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CollapseAnim {
    pub node_id: NodeId,
    pub start_angle: f32,
    pub initial_span: f32,
    pub ring: u8,
    pub color: Option<Rgba8>,
    pub factor: SpringState,
}

impl CollapseAnim {
    #[must_use]
    pub fn current_span(&self) -> f32 {
        self.initial_span * self.factor.value_f32().clamp(0.0, 1.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PolarMorphState {
    pub active: bool,
    pub from_start_angle: f32,
    pub from_end_angle: f32,
    pub from_inner_radius: f32,
    pub from_outer_radius: f32,
    pub progress: SpringState,
}

impl Default for PolarMorphState {
    fn default() -> Self {
        Self {
            active: false,
            from_start_angle: 0.0,
            from_end_angle: TAU,
            from_inner_radius: 0.0,
            from_outer_radius: 0.0,
            progress: SpringState::new(1.0),
        }
    }
}

impl PolarMorphState {
    #[must_use]
    pub fn interpolated_arc(&self, target_inner: f32, target_outer: f32) -> (f32, f32, f32, f32) {
        let t = self.progress.value_f32().clamp(0.0, 1.0);
        let full_start = -std::f32::consts::FRAC_PI_2;
        let full_end = full_start + TAU;
        let start = lerp(self.from_start_angle, full_start, t);
        let end = lerp(self.from_end_angle, full_end, t);
        let inner = lerp(self.from_inner_radius, target_inner, t);
        let outer = lerp(self.from_outer_radius, target_outer, t);
        (start, end, inner, outer)
    }
}

#[derive(Debug, Clone)]
pub struct MotionController {
    preset: MotionPreset,

    scan_active: bool,
    scan_phase: f32,
    scan_accum_sec: f32,

    blossom_active: bool,
    blossom_elapsed_sec: f32,
    blossom_rings: [SpringState; MAX_BLOSSOM_RINGS],

    zoom_morph: PolarMorphState,

    hovered_sector: Option<usize>,
    hovered_target: Option<HoverTarget>,
    lifts: [Option<(usize, SpringState)>; 12],
    target_lifts: [Option<(HoverTarget, SpringState)>; 12],
    spotlight_dim: SpringState,
    hub_crossfade: SpringState,

    ghost_petals: [Option<GhostPetal>; MAX_GHOST_PETALS],

    collapses: [Option<CollapseAnim>; MAX_COLLAPSE_ANIMS],

    pill_bounce: SpringState,
    rolling_bytes: SpringState,
    rolling_rate: SpringState,

    has_active_springs: bool,
}

impl Default for MotionController {
    fn default() -> Self {
        Self::new(MotionPreset::FullMotion)
    }
}

impl MotionController {
    #[must_use]
    pub fn new(preset: MotionPreset) -> Self {
        Self {
            preset,
            scan_active: false,
            scan_phase: 0.0,
            scan_accum_sec: 0.0,
            blossom_active: false,
            blossom_elapsed_sec: 0.0,
            blossom_rings: [SpringState::new(1.0); MAX_BLOSSOM_RINGS],
            zoom_morph: PolarMorphState::default(),
            hovered_sector: None,
            hovered_target: None,
            lifts: [None; 12],
            target_lifts: [None; 12],
            spotlight_dim: SpringState::new(1.0),
            hub_crossfade: SpringState::new(0.0),
            ghost_petals: [None; MAX_GHOST_PETALS],
            collapses: [None; MAX_COLLAPSE_ANIMS],
            pill_bounce: SpringState::new(1.0),
            rolling_bytes: SpringState::new(0.0),
            rolling_rate: SpringState::new(0.0),
            has_active_springs: false,
        }
    }

    #[must_use]
    pub const fn preset(&self) -> MotionPreset {
        self.preset
    }

    pub fn set_preset(&mut self, preset: MotionPreset) {
        self.preset = preset;
        if preset == MotionPreset::Reduced {
            self.snap_all();
        }
    }

    pub fn start_scan(&mut self) {
        self.scan_active = true;
        self.scan_accum_sec = 0.0;
    }

    pub fn stop_scan(&mut self) {
        self.scan_active = false;
        self.scan_accum_sec = 0.0;
    }

    #[must_use]
    pub const fn is_scanning(&self) -> bool {
        self.scan_active
    }

    #[must_use]
    pub const fn scan_phase(&self) -> f32 {
        self.scan_phase
    }

    pub fn trigger_blossom(&mut self) {
        self.lifts.fill(None);
        self.target_lifts.fill(None);
        self.zoom_morph = PolarMorphState::default();
        if self.preset == MotionPreset::Reduced {
            for ring in &mut self.blossom_rings {
                ring.value = 1.0;
                ring.target = 1.0;
                ring.velocity = 0.0;
            }
            self.blossom_active = false;
            return;
        }
        self.blossom_active = true;
        self.blossom_elapsed_sec = 0.0;
        for ring in &mut self.blossom_rings {
            ring.value = 0.0;
            ring.target = 1.0;
            ring.velocity = 0.0;
        }
        self.has_active_springs = true;
    }

    #[must_use]
    pub fn blossom_ring_progress(&self, ring: usize) -> f32 {
        self.blossom_rings.get(ring).map_or(1.0, SpringState::value_f32)
    }

    pub fn trigger_zoom_morph(
        &mut self,
        from_start_angle: f32,
        from_end_angle: f32,
        from_inner_radius: f32,
        from_outer_radius: f32,
    ) {
        if !from_start_angle.is_finite()
            || !from_end_angle.is_finite()
            || !from_inner_radius.is_finite()
            || !from_outer_radius.is_finite()
        {
            return;
        }
        self.blossom_active = false;
        self.blossom_rings.fill(SpringState::new(1.0));
        self.lifts.fill(None);
        self.target_lifts.fill(None);
        self.zoom_morph.from_start_angle = from_start_angle;
        self.zoom_morph.from_end_angle = from_end_angle;
        self.zoom_morph.from_inner_radius = from_inner_radius;
        self.zoom_morph.from_outer_radius = from_outer_radius;

        if self.preset == MotionPreset::Reduced {
            self.zoom_morph.progress = SpringState::new(1.0);
            self.zoom_morph.active = false;
            return;
        }

        self.zoom_morph.progress.value = 0.0;
        self.zoom_morph.progress.target = 1.0;
        self.zoom_morph.progress.velocity = 0.0;
        self.zoom_morph.active = true;
        self.has_active_springs = true;
    }

    #[must_use]
    pub const fn zoom_morph(&self) -> &PolarMorphState {
        &self.zoom_morph
    }

    pub fn set_hovered_sector(&mut self, sector: Option<usize>) {
        if self.hovered_sector == sector && self.hovered_target.is_none() {
            return;
        }
        self.hovered_sector = sector;
        self.hovered_target = None;
        for (_, lift) in self.lifts.iter_mut().flatten() {
            lift.set_target(0.0);
        }
        for (_, lift) in self.target_lifts.iter_mut().flatten() {
            lift.set_target(0.0);
        }
        if let Some(id) = sector {
            upsert_lift(&mut self.lifts, id, f64::from(HOVER_LIFT_PX));
        }
        self.apply_hover_targets(sector.is_some());
    }

    pub fn set_hovered_target(&mut self, target: Option<HoverTarget>) {
        if self.hovered_target == target && self.hovered_sector.is_none() {
            return;
        }
        self.hovered_target = target;
        self.hovered_sector = None;
        for (_, lift) in self.lifts.iter_mut().flatten() {
            lift.set_target(0.0);
        }
        for (_, lift) in self.target_lifts.iter_mut().flatten() {
            lift.set_target(0.0);
        }
        if let Some(t) = target {
            upsert_lift(&mut self.target_lifts, t, f64::from(HOVER_LIFT_PX));
        }
        self.apply_hover_targets(target.is_some());
    }

    fn apply_hover_targets(&mut self, is_hovered: bool) {
        self.spotlight_dim.set_target(if is_hovered {
            f64::from(SPOTLIGHT_DIM_FACTOR)
        } else {
            1.0
        });
        self.hub_crossfade
            .set_target(if is_hovered { 1.0 } else { 0.0 });

        if self.preset == MotionPreset::Reduced {
            self.snap_lifts();
            self.spotlight_dim.snap_to_target();
            self.hub_crossfade.snap_to_target();
        } else {
            self.has_active_springs = true;
        }
    }

    #[must_use]
    pub const fn hovered_sector(&self) -> Option<usize> {
        self.hovered_sector
    }

    #[must_use]
    pub const fn hovered_target(&self) -> Option<HoverTarget> {
        self.hovered_target
    }

    #[must_use]
    pub fn hover_lift_px(&self) -> f32 {
        if let Some(target) = self.hovered_target {
            return self.target_lift_px(target);
        }
        self.sector_lifts()
            .find(|(id, _)| Some(*id) == self.hovered_sector)
            .map_or(0.0, |(_, v)| v)
    }

    #[must_use]
    pub fn target_lift_px(&self, target: HoverTarget) -> f32 {
        self.target_lifts()
            .find(|(t, _)| *t == target)
            .map_or(0.0, |(_, v)| v)
    }

    pub fn sector_lifts(&self) -> impl Iterator<Item = (usize, f32)> + '_ {
        self.lifts
            .iter()
            .flatten()
            .map(|(id, s)| (*id, s.value_f32().clamp(0.0, HOVER_LIFT_PX)))
    }

    pub fn target_lifts(&self) -> impl Iterator<Item = (HoverTarget, f32)> + '_ {
        self.target_lifts
            .iter()
            .flatten()
            .map(|(t, s)| (*t, s.value_f32().clamp(0.0, HOVER_LIFT_PX)))
    }

    fn snap_lifts(&mut self) {
        self.lifts.fill(None);
        self.target_lifts.fill(None);
        self.lifts[0] = self
            .hovered_sector
            .map(|id| (id, SpringState::new(f64::from(HOVER_LIFT_PX))));
        self.target_lifts[0] = self
            .hovered_target
            .map(|t| (t, SpringState::new(f64::from(HOVER_LIFT_PX))));
    }

    #[must_use]
    pub const fn spotlight_dim(&self) -> f32 {
        self.spotlight_dim.value_f32()
    }

    #[must_use]
    pub const fn hub_crossfade(&self) -> f32 {
        self.hub_crossfade.value_f32()
    }

    pub fn spawn_ghost_petal(
        &mut self,
        start: Point2,
        control: Point2,
        end: Point2,
        color: Rgba8,
    ) -> bool {
        if self.preset != MotionPreset::FullMotion {
            return false;
        }
        if !start.x.is_finite()
            || !start.y.is_finite()
            || !control.x.is_finite()
            || !control.y.is_finite()
            || !end.x.is_finite()
            || !end.y.is_finite()
        {
            return false;
        }
        let petal = GhostPetal {
            start,
            control,
            end,
            color,
            progress: SpringState {
                value: 0.0,
                target: 1.0,
                velocity: 0.0,
            },
        };
        if let Some(slot) = self.ghost_petals.iter_mut().find(|s| s.is_none()) {
            *slot = Some(petal);
        } else {
            let mut best_idx = 0;
            let mut best_val = -1.0f64;
            for (idx, existing) in self.ghost_petals.iter().enumerate() {
                if let Some(p) = existing {
                    if p.progress.value > best_val {
                        best_val = p.progress.value;
                        best_idx = idx;
                    }
                }
            }
            self.ghost_petals[best_idx] = Some(petal);
        }
        self.has_active_springs = true;
        true
    }

    #[must_use]
    pub const fn ghost_petals(&self) -> &[Option<GhostPetal>; MAX_GHOST_PETALS] {
        &self.ghost_petals
    }

    pub fn spawn_collapse(
        &mut self,
        node_id: NodeId,
        start_angle: f32,
        initial_span: f32,
        ring: u8,
    ) -> bool {
        if self.preset == MotionPreset::Reduced
            || !start_angle.is_finite()
            || !initial_span.is_finite()
        {
            return false;
        }
        self.push_collapse(CollapseAnim {
            node_id,
            start_angle,
            initial_span: initial_span.max(0.0),
            ring,
            color: None,
            factor: SpringState {
                value: 1.0,
                target: 0.0,
                velocity: 0.0,
            },
        });
        true
    }

    pub fn spawn_collapse_at(
        &mut self,
        angle_start: f32,
        angle_end: f32,
        ring: u8,
        color: Rgba8,
    ) -> bool {
        if self.preset == MotionPreset::Reduced
            || !angle_start.is_finite()
            || !angle_end.is_finite()
        {
            return false;
        }
        let span = (angle_end - angle_start).max(0.0);
        if span <= 0.0 {
            return false;
        }
        self.push_collapse(CollapseAnim {
            node_id: NodeId::ROOT,
            start_angle: angle_start,
            initial_span: span,
            ring,
            color: Some(color),
            factor: SpringState {
                value: 1.0,
                target: 0.0,
                velocity: 0.0,
            },
        });
        true
    }

    fn push_collapse(&mut self, anim: CollapseAnim) {
        if let Some(slot) = self.collapses.iter_mut().find(|s| s.is_none()) {
            *slot = Some(anim);
        } else {
            let mut best_idx = 0;
            let mut best_factor = f64::INFINITY;
            for (idx, existing) in self.collapses.iter().enumerate() {
                if let Some(c) = existing {
                    if c.factor.value < best_factor {
                        best_factor = c.factor.value;
                        best_idx = idx;
                    }
                }
            }
            self.collapses[best_idx] = Some(anim);
        }
        self.has_active_springs = true;
    }

    #[must_use]
    pub const fn collapses(&self) -> &[Option<CollapseAnim>; MAX_COLLAPSE_ANIMS] {
        &self.collapses
    }

    pub fn trigger_pill_bounce(&mut self) {
        if self.preset == MotionPreset::Reduced {
            self.pill_bounce = SpringState::new(1.0);
            return;
        }
        self.pill_bounce.value = 1.0;
        self.pill_bounce.target = 1.0;
        self.pill_bounce.velocity = 3.2;
        self.has_active_springs = true;
    }

    #[must_use]
    pub const fn pill_scale(&self) -> f32 {
        self.pill_bounce.value_f32()
    }

    pub fn set_rolling_bytes(&mut self, bytes: f64) {
        if !bytes.is_finite() {
            return;
        }
        let target_mb = bytes.max(0.0) / 1_000_000.0;
        self.rolling_bytes.set_target(target_mb);
        if self.preset == MotionPreset::Reduced {
            self.rolling_bytes.snap_to_target();
        } else {
            self.has_active_springs = true;
        }
    }

    #[must_use]
    pub fn rolling_bytes(&self) -> f64 {
        self.rolling_bytes.value.max(0.0) * 1_000_000.0
    }

    pub fn set_rolling_rate(&mut self, rate: f32) {
        if !rate.is_finite() {
            return;
        }
        self.rolling_rate
            .set_target(f64::from(rate.max(0.0)) / 1000.0);
        if self.preset == MotionPreset::Reduced {
            self.rolling_rate.snap_to_target();
        } else {
            self.has_active_springs = true;
        }
    }

    #[must_use]
    pub fn rolling_rate(&self) -> f32 {
        (self.rolling_rate.value.max(0.0) * 1000.0) as f32
    }

    #[must_use]
    pub fn next_repaint_delay(&self) -> Option<f32> {
        if self.has_active_springs {
            Some(0.0)
        } else if self.scan_active {
            let hz = self.effective_scan_hz();
            Some(1.0 / hz)
        } else {
            None
        }
    }

    pub fn tick(&mut self, dt_sec: f32) -> bool {
        if !dt_sec.is_finite() || dt_sec < 0.0 {
            return self.is_animating();
        }
        let dt_sec = dt_sec.clamp(0.0, 0.5);

        let eco = self.preset == MotionPreset::Eco;
        let blossom_p = scale_params(SpringParams::blossom(), eco);
        let zoom_p = scale_params(SpringParams::zoom(), eco);
        let hover_p = scale_params(SpringParams::hover_lift(), eco);
        let collapse_p = scale_params(SpringParams::collapse(), eco);
        let counter_p = scale_params(SpringParams::counter(), eco);

        let mut any_spring = false;

        if self.scan_active {
            let interval = 1.0 / self.effective_scan_hz();
            if !self.scan_accum_sec.is_finite() {
                self.scan_accum_sec = 0.0;
            }
            self.scan_accum_sec += dt_sec;
            if self.scan_accum_sec >= interval {
                let steps = (self.scan_accum_sec / interval).floor();
                let consumed = steps * interval;
                self.scan_accum_sec = (self.scan_accum_sec - consumed).max(0.0);
                let next_phase = (self.scan_phase + consumed / 1.6).rem_euclid(1.0);
                self.scan_phase = if next_phase.is_finite() {
                    next_phase
                } else {
                    0.0
                };
            }
        }

        if self.blossom_active {
            self.blossom_elapsed_sec += dt_sec;
            let mut blossom_running = false;
            for (idx, ring) in self.blossom_rings.iter_mut().enumerate() {
                let delay = idx as f32 * BLOSSOM_STAGGER_SEC;
                if self.blossom_elapsed_sec < delay || ring.step(dt_sec, blossom_p) {
                    blossom_running = true;
                }
            }
            self.blossom_active = blossom_running;
            any_spring |= blossom_running;
        }

        if self.zoom_morph.active {
            let running = self.zoom_morph.progress.step(dt_sec, zoom_p);
            self.zoom_morph.active = running;
            any_spring |= running;
        }

        let lift_params = scale_params(SpringParams::new(350.0, 34.0, 0.002), eco);
        for slot in &mut self.lifts {
            if let Some((_, spring)) = slot {
                if spring.step(dt_sec, lift_params) {
                    any_spring = true;
                } else if spring.target == 0.0 {
                    *slot = None;
                }
            }
        }
        for slot in &mut self.target_lifts {
            if let Some((_, spring)) = slot {
                if spring.step(dt_sec, lift_params) {
                    any_spring = true;
                } else if spring.target == 0.0 {
                    *slot = None;
                }
            }
        }
        any_spring |= self.spotlight_dim.step(dt_sec, hover_p);
        any_spring |= self.hub_crossfade.step(dt_sec, hover_p);

        for slot in &mut self.ghost_petals {
            if let Some(petal) = slot {
                if petal.progress.step(dt_sec, zoom_p) {
                    any_spring = true;
                } else {
                    *slot = None;
                }
            }
        }

        for slot in &mut self.collapses {
            if let Some(anim) = slot {
                if anim.factor.step(dt_sec, collapse_p) {
                    any_spring = true;
                } else {
                    *slot = None;
                }
            }
        }

        any_spring |= self.pill_bounce.step(dt_sec, hover_p);
        any_spring |= self.rolling_bytes.step(dt_sec, counter_p);
        any_spring |= self.rolling_rate.step(dt_sec, counter_p);

        self.has_active_springs = any_spring;
        self.is_animating()
    }

    #[must_use]
    pub const fn is_animating(&self) -> bool {
        self.has_active_springs || self.scan_active
    }

    #[must_use]
    pub const fn has_active_springs(&self) -> bool {
        self.has_active_springs
    }

    fn effective_scan_hz(&self) -> f32 {
        if self.preset == MotionPreset::Eco {
            ECO_SCAN_THROTTLE_HZ
        } else {
            SCAN_THROTTLE_HZ
        }
    }

    fn snap_all(&mut self) {
        self.blossom_active = false;
        for ring in &mut self.blossom_rings {
            ring.value = 1.0;
            ring.target = 1.0;
            ring.velocity = 0.0;
        }
        self.zoom_morph.active = false;
        self.zoom_morph.progress.snap_to_target();
        self.snap_lifts();
        self.spotlight_dim.snap_to_target();
        self.hub_crossfade.snap_to_target();
        self.ghost_petals = [None; MAX_GHOST_PETALS];
        self.collapses = [None; MAX_COLLAPSE_ANIMS];
        self.pill_bounce = SpringState::new(1.0);
        self.rolling_bytes.snap_to_target();
        self.rolling_rate.snap_to_target();
        self.has_active_springs = false;
    }
}

fn upsert_lift<K: Copy + PartialEq>(
    slots: &mut [Option<(K, SpringState)>; 12],
    key: K,
    target: f64,
) {
    if let Some((_, spring)) = slots
        .iter_mut()
        .flatten()
        .find(|(existing_key, _)| *existing_key == key)
    {
        spring.set_target(target);
        return;
    }

    if let Some(empty_slot) = slots.iter_mut().find(|slot| slot.is_none()) {
        let mut spring = SpringState::new(0.0);
        spring.set_target(target);
        *empty_slot = Some((key, spring));
        return;
    }

    let mut evict_idx = 0usize;
    let mut min_value = f64::INFINITY;
    for (idx, slot) in slots.iter().enumerate() {
        if let Some((_, spring)) = slot {
            if spring.value < min_value {
                min_value = spring.value;
                evict_idx = idx;
            }
        }
    }
    let mut spring = SpringState::new(0.0);
    spring.set_target(target);
    slots[evict_idx] = Some((key, spring));
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn scale_params(params: SpringParams, eco: bool) -> SpringParams {
    if eco {
        params.for_eco()
    } else {
        params
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motion_controller_size_under_64_kb() {
        let size = std::mem::size_of::<MotionController>();
        assert!(
            size < 65_536,
            "MotionController is {size} bytes, expected < 65_536"
        );
    }

    #[test]
    fn idle_controller_sleeps_with_none_delay() {
        let mut mc = MotionController::default();
        assert!(!mc.is_animating());
        assert!(!mc.has_active_springs());
        assert_eq!(mc.next_repaint_delay(), None);
        assert!(!mc.tick(0.016));
        assert!(!mc.is_animating());
    }

    #[test]
    fn scan_sweep_throttles_to_30hz_and_20hz_eco() {
        let mut mc = MotionController::new(MotionPreset::FullMotion);
        mc.start_scan();
        assert!(mc.is_scanning());
        assert!(mc.is_animating());
        let delay = mc.next_repaint_delay().unwrap();
        assert!((delay - 1.0 / 30.0).abs() < 1e-4);

        mc.tick(0.01);
        assert_eq!(mc.scan_phase(), 0.0);
        mc.tick(0.03);
        assert!(mc.scan_phase() > 0.0);

        mc.set_preset(MotionPreset::Eco);
        let eco_delay = mc.next_repaint_delay().unwrap();
        assert!((eco_delay - 1.0 / 20.0).abs() < 1e-4);

        mc.stop_scan();
        assert!(!mc.is_scanning());
        assert_eq!(mc.next_repaint_delay(), None);
    }

    #[test]
    fn blossom_unfurl_staggers_and_auto_sleeps() {
        let mut mc = MotionController::new(MotionPreset::FullMotion);
        mc.trigger_blossom();
        assert!(mc.is_animating());
        assert_eq!(mc.next_repaint_delay(), Some(0.0));

        mc.tick(0.02);
        assert!(mc.blossom_ring_progress(0) > 0.0);
        assert_eq!(mc.blossom_ring_progress(2), 0.0);
        assert_eq!(mc.blossom_ring_progress(99), 1.0);

        let mut ticks = 0;
        while mc.tick(1.0 / 60.0) && ticks < 200 {
            ticks += 1;
        }
        assert!(!mc.is_animating());
        assert_eq!(mc.blossom_ring_progress(0), 1.0);
        assert_eq!(mc.blossom_ring_progress(MAX_BLOSSOM_RINGS - 1), 1.0);
    }

    #[test]
    fn polar_morph_zoom_interpolates_to_full_circle() {
        let mut mc = MotionController::new(MotionPreset::FullMotion);
        mc.trigger_zoom_morph(0.2, 1.0, 60.0, 100.0);
        assert!(mc.zoom_morph().active);

        let (s0, e0, r0, r1) = mc.zoom_morph().interpolated_arc(50.0, 90.0);
        assert!((s0 - 0.2).abs() < 1e-4);
        assert!((e0 - 1.0).abs() < 1e-4);
        assert!((r0 - 60.0).abs() < 1e-4);
        assert!((r1 - 100.0).abs() < 1e-4);

        for _ in 0..120 {
            mc.tick(1.0 / 60.0);
        }
        assert!(!mc.is_animating());
        let (sf, ef, rf0, rf1) = mc.zoom_morph().interpolated_arc(50.0, 90.0);
        assert!((sf - (-std::f32::consts::FRAC_PI_2)).abs() < 1e-3);
        assert!((ef - (-std::f32::consts::FRAC_PI_2 + TAU)).abs() < 1e-3);
        assert!((rf0 - 50.0).abs() < 1e-3);
        assert!((rf1 - 90.0).abs() < 1e-3);
    }

    #[test]
    fn crossing_sectors_preserves_outgoing_motion_and_evicts_when_full() {
        let mut mc = MotionController::default();
        mc.set_hovered_sector(Some(3));
        mc.tick(0.35);
        let old = mc.hover_lift_px();
        mc.set_hovered_sector(Some(4));
        assert_eq!(mc.hover_lift_px(), 0.0);
        assert_eq!(mc.sector_lifts().find(|v| v.0 == 3).unwrap().1, old);
        mc.tick(0.05);
        let returning = mc.sector_lifts().find(|v| v.0 == 3).unwrap().1;
        assert!(returning < old && returning > 0.0);
        assert!(mc.hover_lift_px() > 0.0 && mc.hover_lift_px() < old);
        mc.set_hovered_sector(Some(3));
        assert_eq!(mc.hover_lift_px(), returning);

        for idx in 10..26 {
            mc.set_hovered_sector(Some(idx));
            mc.tick(0.005);
        }
        assert!(mc.sector_lifts().count() <= 12);

        mc.set_preset(MotionPreset::Reduced);
        assert_eq!(
            mc.sector_lifts().collect::<Vec<_>>(),
            vec![(25, HOVER_LIFT_PX)]
        );
    }

    #[test]
    fn typed_hover_target_supports_nodes_and_smaller_groups() {
        let mut mc = MotionController::new(MotionPreset::FullMotion);
        let node_target = HoverTarget::Node(NodeId(7));
        let group_target = HoverTarget::SmallerGroup(NodeId::ROOT);

        mc.set_hovered_target(Some(group_target));
        mc.set_hovered_target(Some(group_target));
        assert_eq!(mc.hovered_target(), Some(group_target));
        assert_eq!(mc.hovered_sector(), None);

        for _ in 0..90 {
            mc.tick(1.0 / 60.0);
        }
        assert!(!mc.is_animating());
        assert!((mc.hover_lift_px() - HOVER_LIFT_PX).abs() < 1e-2);
        assert!((mc.target_lift_px(group_target) - HOVER_LIFT_PX).abs() < 1e-2);
        assert!((mc.spotlight_dim() - SPOTLIGHT_DIM_FACTOR).abs() < 1e-2);

        mc.set_hovered_target(Some(node_target));
        mc.tick(0.02);
        assert!(mc.target_lift_px(group_target) > 0.0);
        assert!(mc.target_lift_px(node_target) > 0.0);

        mc.set_hovered_target(None);
        for _ in 0..90 {
            mc.tick(1.0 / 60.0);
        }
        assert!(!mc.is_animating());
        assert_eq!(mc.hover_lift_px(), 0.0);
        assert_eq!(mc.target_lifts().count(), 0);
    }

    #[test]
    fn hover_lift_spotlight_and_hub_crossfade() {
        let mut mc = MotionController::new(MotionPreset::FullMotion);
        mc.set_hovered_sector(Some(3));
        mc.set_hovered_sector(Some(3));
        assert_eq!(mc.hovered_sector(), Some(3));

        for _ in 0..90 {
            mc.tick(1.0 / 60.0);
        }
        assert!(!mc.is_animating());
        assert!((mc.hover_lift_px() - HOVER_LIFT_PX).abs() < 1e-2);
        assert!((mc.spotlight_dim() - SPOTLIGHT_DIM_FACTOR).abs() < 1e-2);
        assert!((mc.hub_crossfade() - 1.0).abs() < 1e-2);

        mc.set_hovered_sector(None);
        for _ in 0..90 {
            mc.tick(1.0 / 60.0);
        }
        assert!(!mc.is_animating());
        assert_eq!(mc.hover_lift_px(), 0.0);
        assert_eq!(mc.spotlight_dim(), 1.0);
        assert_eq!(mc.hub_crossfade(), 0.0);
    }

    #[test]
    fn ghost_petal_pool_bezier_and_collapse_pool() {
        let mut mc = MotionController::new(MotionPreset::FullMotion);
        let p0 = Point2::new(0.0, 0.0);
        let p1 = Point2::new(50.0, -50.0);
        let p2 = Point2::new(100.0, 0.0);

        for i in 0..(MAX_GHOST_PETALS + 1) {
            assert!(mc.spawn_ghost_petal(p0, p1, p2, Rgba8::rgb(i as u8, 128, 255)));
        }
        let sample = mc.ghost_petals()[0].unwrap();
        let mid = sample.sample(0.5);
        assert!((mid.x - 50.0).abs() < 1e-3);
        assert!((mid.y - (-25.0)).abs() < 1e-3);
        assert_eq!(sample.sample(f32::NAN), p0);
        assert!(sample.current_scale() <= 1.0);
        assert!(sample.current_opacity() <= 1.0);
        assert_eq!(sample.current_pos(), p0);

        for i in 0..(MAX_COLLAPSE_ANIMS + 1) {
            assert!(mc.spawn_collapse(NodeId(i as u32), 0.1, 0.5, 0));
        }
        assert!(mc.collapses()[0].unwrap().current_span() > 0.0);

        let collapse_color = Rgba8::rgb(220, 40, 60);
        assert!(mc.spawn_collapse_at(0.5, 1.25, 2, collapse_color));
        assert!(!mc.spawn_collapse_at(1.0, 1.0, 2, collapse_color));
        assert!(!mc.spawn_collapse_at(f32::NAN, 1.0, 2, collapse_color));
        assert!(mc.collapses().iter().flatten().any(|c| {
            c.color == Some(collapse_color)
                && c.ring == 2
                && (c.start_angle - 0.5).abs() < 1e-6
                && (c.initial_span - 0.75).abs() < 1e-6
        }));

        for _ in 0..120 {
            mc.tick(1.0 / 60.0);
        }
        assert!(!mc.is_animating());
        assert!(mc.ghost_petals().iter().all(Option::is_none));
        assert!(mc.collapses().iter().all(Option::is_none));
    }

    #[test]
    fn pill_bounce_and_rolling_counters() {
        let mut mc = MotionController::new(MotionPreset::FullMotion);
        mc.trigger_pill_bounce();
        mc.set_rolling_bytes(250_000_000.0);
        mc.set_rolling_rate(420_000.0);
        assert!(mc.is_animating());

        mc.tick(0.05);
        assert!(mc.pill_scale() > 1.0);
        assert!(mc.rolling_bytes() > 0.0);
        assert!(mc.rolling_rate() > 0.0);

        for _ in 0..150 {
            mc.tick(1.0 / 60.0);
        }
        assert!(!mc.is_animating());
        assert!((mc.pill_scale() - 1.0).abs() < 1e-2);
        assert!((mc.rolling_bytes() - 250_000_000.0).abs() < 20_000.0);
        assert!((mc.rolling_rate() - 420_000.0).abs() < 10.0);
    }

    #[test]
    fn test_spring_convergence_above_262gb_and_nan_immunity() {
        let targets_bytes = [
            262_144_000_000.0,
            400_000_000_000.0,
            20_000_000_000_000.0,
        ];
        for bytes in targets_bytes {
            for fps in [60.0f32, 240.0f32] {
                let mut mc = MotionController::new(MotionPreset::FullMotion);
                mc.set_rolling_bytes(bytes);
                assert!(mc.has_active_springs());
                let dt = 1.0 / fps;
                let max_frames = if fps <= 60.0 { 120 } else { 480 };
                let mut frames = 0;
                while mc.tick(dt) && frames < max_frames {
                    frames += 1;
                }
                assert!(
                    !mc.has_active_springs(),
                    "rolling_bytes={bytes} did not settle in {max_frames} frames at {fps}fps"
                );
                assert_eq!(mc.next_repaint_delay(), None);
                assert!((mc.rolling_bytes() - bytes).abs() < 1.0);
            }
        }

        let mut mc = MotionController::new(MotionPreset::FullMotion);
        mc.start_scan();
        mc.tick(f32::MAX);
        mc.tick(f32::INFINITY);
        mc.tick(f32::NEG_INFINITY);
        mc.tick(f32::NAN);
        mc.tick(30.0);
        assert!(mc.scan_phase().is_finite());
        assert!((0.0..1.0).contains(&mc.scan_phase()));

        mc.set_rolling_bytes(f64::NAN);
        mc.set_rolling_bytes(f64::INFINITY);
        mc.set_rolling_rate(f32::NAN);
        mc.set_rolling_rate(f32::INFINITY);
        mc.trigger_zoom_morph(f32::NAN, 1.0, 10.0, 20.0);
        assert!(!mc.spawn_ghost_petal(
            Point2::new(f32::NAN, 0.0),
            Point2::default(),
            Point2::default(),
            Rgba8::rgb(0, 0, 0)
        ));
        assert!(!mc.spawn_collapse(NodeId(1), f32::NAN, 0.5, 0));
        assert!(mc.rolling_bytes().is_finite());
        assert!(mc.rolling_rate().is_finite());
    }

    #[test]
    fn reduced_preset_snaps_instantly_and_skips_ghost_arcs() {
        let mut mc = MotionController::new(MotionPreset::Reduced);
        assert_eq!(mc.preset(), MotionPreset::Reduced);
        mc.trigger_blossom();
        assert_eq!(mc.blossom_ring_progress(0), 1.0);
        mc.trigger_zoom_morph(0.1, 0.5, 20.0, 60.0);
        assert!(!mc.zoom_morph().active);
        mc.set_hovered_sector(Some(1));
        assert_eq!(mc.hover_lift_px(), HOVER_LIFT_PX);
        assert_eq!(mc.spotlight_dim(), SPOTLIGHT_DIM_FACTOR);
        mc.set_hovered_target(Some(HoverTarget::SmallerGroup(NodeId::ROOT)));
        assert_eq!(mc.hover_lift_px(), HOVER_LIFT_PX);
        assert!(!mc.spawn_ghost_petal(
            Point2::default(),
            Point2::default(),
            Point2::default(),
            Rgba8::rgb(0, 0, 0)
        ));
        assert!(!mc.spawn_collapse(NodeId(1), 0.0, 0.4, 0));
        assert!(!mc.spawn_collapse_at(0.0, 0.4, 0, Rgba8::rgb(1, 2, 3)));
        mc.trigger_pill_bounce();
        assert_eq!(mc.pill_scale(), 1.0);
        mc.set_rolling_bytes(10_000_000.0);
        assert_eq!(mc.rolling_bytes(), 10_000_000.0);
        mc.set_rolling_rate(1234.0);
        assert_eq!(mc.rolling_rate(), 1234.0);
        assert!(!mc.is_animating());

        assert!(!mc.tick(-1.0));
    }

    #[test]
    fn eco_preset_skips_ghost_petals_and_keeps_core_motion() {
        let mut mc = MotionController::new(MotionPreset::Eco);
        assert!(!mc.spawn_ghost_petal(
            Point2::default(),
            Point2::default(),
            Point2::default(),
            Rgba8::rgb(1, 2, 3)
        ));
        mc.trigger_blossom();
        assert!(mc.is_animating());
        for _ in 0..90 {
            mc.tick(1.0 / 60.0);
        }
        assert!(!mc.is_animating());
    }
}
