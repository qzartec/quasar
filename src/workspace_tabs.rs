use crate::{session::Session, text_codec::TextEncoding};
use anyhow::{bail, Context, Result};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    time::{Duration, Instant},
};

const FILE_NAME: &str = "workspace-tabs.json";
const PINNED_FILE_NAME: &str = "pinned-tabs.json";
pub const WORKSPACE_SETS_FILE: &str = "workspaces.json";
pub const MAX_CONCURRENT_WAVE: usize = 4;
pub use crate::ui_widgets::{
    MAX_SPLIT_PANES, MIN_PANE_HEIGHT_PT, MIN_PANE_WIDTH_PT, SPLIT_RATIO_DEFAULT, SPLIT_RATIO_MAX,
    SPLIT_RATIO_MIN, SplitLayout,
};
#[allow(dead_code)]
pub const SPLIT_RESIZE_THROTTLE_MS: u64 = 60;
#[allow(dead_code)]
pub const PANE_LABEL_MAX_CHARS: usize = 32;
#[allow(dead_code)]
pub const INACTIVE_PANE_DIM_ALPHA: u8 = 38;
#[allow(dead_code)]
pub const PROD_STRIPE_WIDTH_PT: f32 = 2.0;
const LIMIT: usize = 128;
const MAX_WORKSPACE_SETS: usize = 64;


#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseGate {
    Ready,
    ReviewRequired,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShutdownDecision {
    Stay,
    Retry,
    CloseWithoutState,
}
struct ShutdownReview {
    snapshot: Snapshot,
    active: bool,
    error: String,
}
struct UnsavedShutdown {
    snapshot: Snapshot,
    generation: u64,
}
fn normalize_split(split: Option<Split>, tab_count: usize) -> Option<Split> {
    let mut split = split?;
    if let Some(mut multi) = split.multi.take() {
        if multi.normalize(tab_count) {
            return Split::from_multi_split(multi);
        }
        return None;
    }
    split.valid(tab_count).then_some(split)
}

fn normalize(mut snapshot: Snapshot) -> Snapshot {
    snapshot.tabs.truncate(LIMIT);
    snapshot.tab_meta.truncate(snapshot.tabs.len());
    snapshot.selected = snapshot
        .selected
        .filter(|index| *index < snapshot.tabs.len());
    snapshot.split = normalize_split(snapshot.split, snapshot.tabs.len());
    if snapshot.tabs.is_empty() || !snapshot.tab_meta.iter().any(|meta| meta.pinned) {
        snapshot.sessions_collapsed = false;
    }
    snapshot
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub enum Tab {
    Local(TextEncoding),
    Ssh(Session),
    Port(crate::ports::Profile),
    Launcher(crate::launchers::Profile),
}

#[allow(dead_code)]
impl Tab {
    pub fn environment(&self) -> &str {
        match self {
            Self::Ssh(session) => &session.environment,
            Self::Port(profile) => &profile.environment,
            Self::Local(_) | Self::Launcher(_) => "",
        }
    }

    pub fn is_prod(&self, registry: Option<&crate::env_labels::Registry>) -> bool {
        is_prod_environment_with_registry(self.environment(), registry)
    }
}

pub(crate) struct Restoration {
    pub pending: std::collections::VecDeque<(usize, Tab)>,
    pub opened: Vec<Option<u64>>,
    pub selected: Option<usize>,
    pub split: Option<Split>,
    pub multi_split: Option<MultiSplit>,
    pub tab_meta: Vec<TabMeta>,
    pub waiting: Option<usize>,
    pub failures: Vec<String>,
}

impl Restoration {
    pub fn new(snapshot: Snapshot) -> Self {
        let multi_split = snapshot.multi_split();
        Self {
            opened: vec![None; snapshot.tabs.len()],
            pending: snapshot.tabs.into_iter().enumerate().collect(),
            selected: snapshot.selected,
            split: snapshot.split,
            multi_split,
            tab_meta: snapshot.tab_meta,
            waiting: None,
            failures: Vec::new(),
        }
    }

    pub fn resolve_restored_split(&self, alive_tab_ids: &[u64]) -> Option<(MultiSplit, Option<u64>)> {
        let source = self
            .multi_split
            .clone()
            .or_else(|| self.split.as_ref().map(Split::to_multi_split))?;
        let selected_tab_id = self
            .selected
            .and_then(|idx| self.opened.get(idx).copied().flatten())
            .filter(|id| alive_tab_ids.contains(id));

        if !source.slot_tabs.is_empty() {
            let slot_count = source.slot_tabs.len().clamp(2, MAX_SPLIT_PANES);
            let mut slot_tab_ids = vec![None; slot_count];
            let mut tab_ids = Vec::with_capacity(slot_count);
            let mut pane_labels = vec![None; slot_count];
            let mut next_active = None;
            for (slot, slot_idx) in source.slot_tabs.iter().take(slot_count).enumerate() {
                let Some(tab_idx) = slot_idx else {
                    continue;
                };
                let Some(tab_id) = self.opened.get(*tab_idx).copied().flatten() else {
                    continue;
                };
                if !alive_tab_ids.contains(&tab_id) || tab_ids.contains(&tab_id) {
                    continue;
                }
                slot_tab_ids[slot] = Some(tab_id);
                tab_ids.push(tab_id);
                pane_labels[slot] = source
                    .pane_labels
                    .get(slot)
                    .and_then(|value| sanitize_pane_label(value.as_deref()));
                if source.active_pane == Some(slot) {
                    next_active = Some(slot);
                }
            }
            if tab_ids.is_empty() {
                return None;
            }
            let chosen_tab_id = if let Some(sel_id) = selected_tab_id {
                if let Some(pos) = slot_tab_ids.iter().position(|&item| item == Some(sel_id)) {
                    next_active = Some(pos);
                    Some(sel_id)
                } else {
                    next_active
                        .and_then(|pane| slot_tab_ids.get(pane).copied().flatten())
                        .or_else(|| tab_ids.first().copied())
                }
            } else {
                next_active
                    .and_then(|pane| slot_tab_ids.get(pane).copied().flatten())
                    .or_else(|| tab_ids.first().copied())
            };
            if next_active.is_none() {
                next_active = slot_tab_ids.iter().position(|item| item.is_some());
            }
            let restored = MultiSplit {
                tabs: Vec::new(),
                tab_ids,
                slot_tab_ids,
                slot_tabs: Vec::new(),
                layout: source.layout,
                ratio: clamp_split_ratio(source.ratio),
                secondary_ratio: clamp_split_ratio(source.secondary_ratio),
                zoomed_pane: None,
                active_pane: next_active,
                pane_labels,
            };
            return Some((restored, chosen_tab_id));
        }

        let mut tab_ids = Vec::with_capacity(source.tabs.len().min(MAX_SPLIT_PANES));
        let mut pane_labels = Vec::with_capacity(source.tabs.len().min(MAX_SPLIT_PANES));
        let mut next_zoomed = None;
        let mut next_active = None;
        for (slot, &tab_idx) in source.tabs.iter().enumerate() {
            let Some(tab_id) = self.opened.get(tab_idx).copied().flatten() else {
                continue;
            };
            if !alive_tab_ids.contains(&tab_id) || tab_ids.contains(&tab_id) {
                continue;
            }
            if tab_ids.len() >= MAX_SPLIT_PANES {
                break;
            }
            let new_pane_idx = tab_ids.len();
            if source.zoomed_pane == Some(slot) {
                next_zoomed = Some(new_pane_idx);
            }
            if source.active_pane == Some(slot) {
                next_active = Some(new_pane_idx);
            }
            tab_ids.push(tab_id);
            pane_labels.push(
                source
                    .pane_labels
                    .get(slot)
                    .and_then(|value| sanitize_pane_label(value.as_deref())),
            );
        }
        if tab_ids.len() < 2 {
            return None;
        }
        let chosen_tab_id = if let Some(sel_id) = selected_tab_id {
            if let Some(pos) = tab_ids.iter().position(|&id| id == sel_id) {
                next_active = Some(pos);
                Some(sel_id)
            } else {
                next_active
                    .and_then(|pane| tab_ids.get(pane).copied())
                    .or(Some(sel_id))
            }
        } else {
            next_active
                .and_then(|pane| tab_ids.get(pane).copied())
                .or_else(|| tab_ids.first().copied())
        };
        let mut restored = MultiSplit {
            tabs: Vec::new(),
            tab_ids,
            slot_tab_ids: Vec::new(),
            slot_tabs: Vec::new(),
            layout: source.layout,
            ratio: source.ratio,
            secondary_ratio: source.secondary_ratio,
            zoomed_pane: next_zoomed,
            active_pane: next_active,
            pane_labels,
        };
        if !restored.normalize_tab_ids() {
            return None;
        }
        Some((restored, chosen_tab_id))
    }

    #[allow(dead_code)]
    pub fn is_cold(&self, index: usize, is_prod: bool) -> bool {
        is_prod || self.tab_meta.get(index).is_some_and(|meta| meta.cold)
    }

    #[allow(dead_code)]
    pub fn enforce_cold_for_prod(&mut self, is_prod: impl Fn(&Tab) -> bool) {
        let needed = self.opened.len();
        if self.tab_meta.len() < needed {
            self.tab_meta.resize_with(needed, TabMeta::default);
        }
        for (index, tab) in &self.pending {
            if is_prod(tab) {
                if let Some(meta) = self.tab_meta.get_mut(*index) {
                    meta.cold = true;
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Split {
    pub tabs: [usize; 2],
    pub layout: SplitLayout,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multi: Option<MultiSplit>,
}

impl Split {
    pub fn new_pair(tabs: [usize; 2], layout: SplitLayout) -> Self {
        Self {
            tabs,
            layout,
            multi: None,
        }
    }

    pub fn from_multi_split(mut multi: MultiSplit) -> Option<Self> {
        if !multi.normalize_internal(None) {
            return None;
        }
        if !multi.slot_tabs.is_empty() {
            let first = *multi.tabs.first()?;
            let second = *multi.tabs.get(1).unwrap_or(&first);
            let layout = multi.layout;
            return Some(Self {
                tabs: [first, second],
                layout,
                multi: Some(multi),
            });
        }
        if multi.tabs.len() < 2 {
            return None;
        }
        let tabs = [multi.tabs[0], multi.tabs[1]];
        let layout = multi.layout;
        Some(Self {
            tabs,
            layout,
            multi: Some(multi),
        })
    }

    pub fn to_multi_split(&self) -> MultiSplit {
        if let Some(multi) = &self.multi {
            let mut cloned = multi.clone();
            cloned.normalize_internal(None);
            cloned
        } else {
            MultiSplit::from(self.clone())
        }
    }

    fn valid(&self, count: usize) -> bool {
        if let Some(multi) = &self.multi {
            return multi.valid(count);
        }
        self.tabs[0] != self.tabs[1] && self.tabs.into_iter().all(|index| index < count)
    }
}

#[allow(dead_code)]
fn default_split_ratio() -> f32 {
    SPLIT_RATIO_DEFAULT
}

fn clamp_split_ratio(ratio: f32) -> f32 {
    if ratio.is_finite() {
        ratio.clamp(SPLIT_RATIO_MIN, SPLIT_RATIO_MAX)
    } else {
        SPLIT_RATIO_DEFAULT
    }
}

fn sanitize_pane_label(label: Option<&str>) -> Option<String> {
    let trimmed = label?.trim();
    if trimmed.is_empty() {
        return None;
    }
    let truncated: String = trimmed.chars().take(PANE_LABEL_MAX_CHARS).collect();
    let truncated = truncated.trim_end().to_owned();
    (!truncated.is_empty()).then_some(truncated)
}

#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZoomBadge {
    pub text: String,
    pub amber_dot: bool,
}

#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MultiSplit {
    #[serde(default)]
    pub tabs: Vec<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tab_ids: Vec<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub slot_tab_ids: Vec<Option<u64>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub slot_tabs: Vec<Option<usize>>,
    #[serde(default)]
    pub layout: SplitLayout,
    #[serde(default = "default_split_ratio")]
    pub ratio: f32,
    #[serde(default = "default_split_ratio")]
    pub secondary_ratio: f32,
    #[serde(default)]
    pub zoomed_pane: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_pane: Option<usize>,
    #[serde(default)]
    pub pane_labels: Vec<Option<String>>,
}

impl Default for MultiSplit {
    fn default() -> Self {
        Self {
            tabs: Vec::new(),
            tab_ids: Vec::new(),
            slot_tab_ids: Vec::new(),
            slot_tabs: Vec::new(),
            layout: SplitLayout::Auto,
            ratio: SPLIT_RATIO_DEFAULT,
            secondary_ratio: SPLIT_RATIO_DEFAULT,
            zoomed_pane: None,
            active_pane: None,
            pane_labels: Vec::new(),
        }
    }
}

impl From<Split> for MultiSplit {
    fn from(split: Split) -> Self {
        if let Some(mut multi) = split.multi {
            multi.normalize_internal(None);
            return multi;
        }
        Self {
            tabs: vec![split.tabs[0], split.tabs[1]],
            tab_ids: Vec::new(),
            slot_tab_ids: Vec::new(),
            slot_tabs: Vec::new(),
            layout: split.layout,
            ratio: SPLIT_RATIO_DEFAULT,
            secondary_ratio: SPLIT_RATIO_DEFAULT,
            zoomed_pane: None,
            active_pane: None,
            pane_labels: vec![None, None],
        }
    }
}

#[allow(dead_code)]
impl MultiSplit {
    pub fn new(tabs: Vec<usize>, layout: SplitLayout) -> Self {
        let count = tabs.len();
        let mut split = Self {
            tabs,
            tab_ids: Vec::new(),
            slot_tab_ids: Vec::new(),
            slot_tabs: Vec::new(),
            layout,
            ratio: SPLIT_RATIO_DEFAULT,
            secondary_ratio: SPLIT_RATIO_DEFAULT,
            zoomed_pane: None,
            active_pane: None,
            pane_labels: vec![None; count],
        };
        split.normalize_internal(None);
        split
    }

    pub fn with_tab_ids(tab_ids: Vec<u64>, layout: SplitLayout) -> Self {
        let mut split = Self {
            tabs: Vec::new(),
            tab_ids,
            slot_tab_ids: Vec::new(),
            slot_tabs: Vec::new(),
            layout,
            ratio: SPLIT_RATIO_DEFAULT,
            secondary_ratio: SPLIT_RATIO_DEFAULT,
            zoomed_pane: None,
            active_pane: None,
            pane_labels: Vec::new(),
        };
        split.normalize_tab_ids();
        split
    }

    pub fn with_slot(layout: SplitLayout, ratio: f32, slot: usize, tab_id: u64) -> Self {
        let resolved_layout = match layout {
            SplitLayout::Auto => SplitLayout::SideBySide,
            other => other,
        };
        let total_slots = resolved_layout.max_panes().clamp(2, MAX_SPLIT_PANES);
        let target_slot = slot.min(total_slots - 1);
        let mut slot_tab_ids = vec![None; total_slots];
        slot_tab_ids[target_slot] = Some(tab_id);
        Self {
            tabs: Vec::new(),
            tab_ids: vec![tab_id],
            slot_tab_ids,
            slot_tabs: Vec::new(),
            layout: resolved_layout,
            ratio: clamp_split_ratio(ratio),
            secondary_ratio: SPLIT_RATIO_DEFAULT,
            zoomed_pane: None,
            active_pane: Some(target_slot),
            pane_labels: vec![None; total_slots],
        }
    }

    pub fn uses_slots(&self) -> bool {
        !self.slot_tab_ids.is_empty()
    }

    pub fn assign_tab_to_slot(&mut self, slot: usize, tab_id: u64) -> bool {
        if self.slot_tab_ids.is_empty() {
            let total_slots = self.layout.max_panes().clamp(2, MAX_SPLIT_PANES);
            self.slot_tab_ids = vec![None; total_slots];
            for (idx, &existing_id) in self.tab_ids.iter().take(total_slots).enumerate() {
                self.slot_tab_ids[idx] = Some(existing_id);
            }
        }
        if slot >= self.slot_tab_ids.len() {
            return false;
        }
        for item in &mut self.slot_tab_ids {
            if *item == Some(tab_id) {
                *item = None;
            }
        }
        self.slot_tab_ids[slot] = Some(tab_id);
        self.active_pane = Some(slot);
        self.zoomed_pane = None;
        self.tab_ids = self.slot_tab_ids.iter().copied().flatten().collect();
        if self.pane_labels.len() < self.slot_tab_ids.len() {
            self.pane_labels.resize(self.slot_tab_ids.len(), None);
        }
        true
    }

    pub fn active_pane_count(&self) -> usize {
        if !self.slot_tab_ids.is_empty() {
            self.slot_tab_ids.len()
        } else if !self.tab_ids.is_empty() {
            self.tab_ids.len()
        } else {
            self.tabs.len()
        }
    }

    pub fn uses_tab_ids(&self) -> bool {
        !self.tab_ids.is_empty() || !self.slot_tab_ids.is_empty()
    }

    fn normalize_tab_ids(&mut self) -> bool {
        let mut next_ids = Vec::with_capacity(self.tab_ids.len().min(MAX_SPLIT_PANES));
        let mut next_labels = Vec::with_capacity(self.tab_ids.len().min(MAX_SPLIT_PANES));
        for (slot, &tab_id) in self.tab_ids.iter().enumerate() {
            if next_ids.contains(&tab_id) {
                continue;
            }
            if next_ids.len() >= MAX_SPLIT_PANES {
                break;
            }
            next_ids.push(tab_id);
            let label = self
                .pane_labels
                .get(slot)
                .and_then(|value| sanitize_pane_label(value.as_deref()));
            next_labels.push(label);
        }
        self.tab_ids = next_ids;
        self.pane_labels = next_labels;
        self.ratio = clamp_split_ratio(self.ratio);
        self.secondary_ratio = clamp_split_ratio(self.secondary_ratio);
        self.layout = self.layout.for_pane_count(self.tab_ids.len());
        if self.tab_ids.len() < 2 {
            self.zoomed_pane = None;
            self.active_pane = None;
            return false;
        }
        if self
            .zoomed_pane
            .is_some_and(|pane| pane >= self.tab_ids.len())
        {
            self.zoomed_pane = None;
        }
        if self
            .active_pane
            .is_some_and(|pane| pane >= self.tab_ids.len())
        {
            self.active_pane = None;
        }
        true
    }

    pub fn add_pane(&mut self, tab_index: usize) -> bool {
        if self.tabs.len() >= MAX_SPLIT_PANES || self.tabs.contains(&tab_index) {
            return false;
        }
        self.tabs.push(tab_index);
        self.pane_labels.resize(self.tabs.len(), None);
        self.layout = self.layout.for_pane_count(self.tabs.len());
        true
    }

    pub fn add_pane_id(&mut self, tab_id: u64) -> bool {
        if self.tab_ids.len() >= MAX_SPLIT_PANES || self.tab_ids.contains(&tab_id) {
            return false;
        }
        self.tab_ids.push(tab_id);
        self.pane_labels.resize(self.tab_ids.len(), None);
        self.layout = self.layout.for_pane_count(self.tab_ids.len());
        true
    }

    pub fn remove_pane_id(&mut self, tab_id: u64) -> bool {
        if !self.slot_tab_ids.is_empty() {
            if let Some(pos) = self.slot_tab_ids.iter().position(|&item| item == Some(tab_id)) {
                self.slot_tab_ids[pos] = None;
                if self.zoomed_pane == Some(pos) {
                    self.zoomed_pane = None;
                }
                if self.active_pane == Some(pos) {
                    self.active_pane = self.slot_tab_ids.iter().position(|item| item.is_some());
                }
            }
            self.tab_ids = self.slot_tab_ids.iter().copied().flatten().collect();
            return !self.tab_ids.is_empty();
        }
        if let Some(pos) = self.tab_ids.iter().position(|&id| id == tab_id) {
            self.tab_ids.remove(pos);
            if pos < self.pane_labels.len() {
                self.pane_labels.remove(pos);
            }
            if let Some(zoomed) = self.zoomed_pane {
                if zoomed == pos {
                    self.zoomed_pane = None;
                } else if zoomed > pos {
                    self.zoomed_pane = Some(zoomed - 1);
                }
            }
            if let Some(active) = self.active_pane {
                if active == pos {
                    self.active_pane = None;
                } else if active > pos {
                    self.active_pane = Some(active - 1);
                }
            }
        }
        self.normalize_tab_ids()
    }

    pub fn remap_tab_id(&mut self, old_id: u64, new_id: u64) -> bool {
        if !self.slot_tab_ids.is_empty() {
            let mut changed = false;
            for item in &mut self.slot_tab_ids {
                if *item == Some(old_id) {
                    *item = Some(new_id);
                    changed = true;
                }
            }
            if changed {
                self.tab_ids = self.slot_tab_ids.iter().copied().flatten().collect();
            }
            return changed;
        }
        let mut changed = false;
        for id in &mut self.tab_ids {
            if *id == old_id {
                *id = new_id;
                changed = true;
            }
        }
        if changed {
            self.normalize_tab_ids();
        }
        changed
    }

    pub fn retain_valid_tab_ids(&mut self, is_alive: impl Fn(u64) -> bool) -> bool {
        if !self.slot_tab_ids.is_empty() {
            let mut seen = Vec::with_capacity(self.slot_tab_ids.len());
            for item in &mut self.slot_tab_ids {
                if let Some(id) = *item {
                    if !is_alive(id) || seen.contains(&id) {
                        *item = None;
                    } else {
                        seen.push(id);
                    }
                }
            }
            self.tab_ids = seen;
            self.ratio = clamp_split_ratio(self.ratio);
            self.secondary_ratio = clamp_split_ratio(self.secondary_ratio);
            if self
                .zoomed_pane
                .is_some_and(|pane| self.slot_tab_ids.get(pane).copied().flatten().is_none())
            {
                self.zoomed_pane = None;
            }
            if self
                .active_pane
                .is_some_and(|pane| self.slot_tab_ids.get(pane).copied().flatten().is_none())
            {
                self.active_pane = self.slot_tab_ids.iter().position(|item| item.is_some());
            }
            return !self.tab_ids.is_empty();
        }
        let mut next_ids = Vec::with_capacity(self.tab_ids.len());
        let mut next_labels = Vec::with_capacity(self.tab_ids.len());
        let old_zoomed_id = self
            .zoomed_pane
            .and_then(|pane| self.tab_ids.get(pane).copied());
        let old_active_id = self
            .active_pane
            .and_then(|pane| self.tab_ids.get(pane).copied());
        for (slot, &tab_id) in self.tab_ids.iter().enumerate() {
            if !is_alive(tab_id) || next_ids.contains(&tab_id) {
                continue;
            }
            next_ids.push(tab_id);
            next_labels.push(self.pane_labels.get(slot).cloned().flatten());
        }
        self.tab_ids = next_ids;
        self.pane_labels = next_labels;
        self.zoomed_pane = old_zoomed_id
            .and_then(|id| self.tab_ids.iter().position(|&candidate| candidate == id));
        self.active_pane = old_active_id
            .and_then(|id| self.tab_ids.iter().position(|&candidate| candidate == id));
        self.normalize_tab_ids()
    }

    pub fn pane_index_for_tab_id(&self, tab_id: u64) -> Option<usize> {
        if !self.slot_tab_ids.is_empty() {
            return self.slot_tab_ids.iter().position(|&item| item == Some(tab_id));
        }
        self.tab_ids.iter().position(|&id| id == tab_id)
    }

    pub fn contains_tab_id(&self, tab_id: u64) -> bool {
        if !self.slot_tab_ids.is_empty() {
            return self.slot_tab_ids.contains(&Some(tab_id));
        }
        self.tab_ids.contains(&tab_id)
    }

    pub fn visible_tab_id_rects(&self, area: egui::Rect, gap: f32) -> Vec<(u64, egui::Rect)> {
        self.visible_rects(area, gap)
            .into_iter()
            .filter_map(|(pane, rect)| self.tab_ids.get(pane).copied().map(|id| (id, rect)))
            .collect()
    }

    pub fn from_legacy(split: Split) -> Self {
        Self::from(split)
    }

    pub fn to_legacy(&self) -> Option<Split> {
        if self.tabs.len() < 2 {
            return None;
        }
        Some(Split::new_pair(
            [self.tabs[0], self.tabs[1]],
            self.layout.for_pane_count(2),
        ))
    }

    pub fn to_snapshot_with_indices(
        &self,
        index_for_tab_id: impl Fn(u64) -> Option<usize>,
        active_tab_id: Option<u64>,
    ) -> Option<MultiSplit> {
        if !self.slot_tab_ids.is_empty() {
            let slot_count = self.slot_tab_ids.len().clamp(2, MAX_SPLIT_PANES);
            let mut slot_tabs = vec![None; slot_count];
            let mut tabs = Vec::with_capacity(slot_count);
            let mut pane_labels = vec![None; slot_count];
            let mut next_active = None;
            for (slot, slot_id) in self.slot_tab_ids.iter().take(slot_count).enumerate() {
                let Some(tab_id) = slot_id else {
                    continue;
                };
                let Some(idx) = index_for_tab_id(*tab_id) else {
                    continue;
                };
                if tabs.contains(&idx) {
                    continue;
                }
                slot_tabs[slot] = Some(idx);
                tabs.push(idx);
                pane_labels[slot] = self
                    .pane_labels
                    .get(slot)
                    .and_then(|v| sanitize_pane_label(v.as_deref()));
                if active_tab_id == Some(*tab_id)
                    || (active_tab_id.is_none() && self.active_pane == Some(slot))
                {
                    next_active = Some(slot);
                }
            }
            if tabs.is_empty() {
                return None;
            }
            if next_active.is_none() {
                next_active = slot_tabs.iter().position(|item| item.is_some());
            }
            let mut out = MultiSplit {
                tabs,
                tab_ids: Vec::new(),
                slot_tab_ids: Vec::new(),
                slot_tabs,
                layout: self.layout,
                ratio: self.ratio,
                secondary_ratio: self.secondary_ratio,
                zoomed_pane: None,
                active_pane: next_active,
                pane_labels,
            };
            return out.normalize_internal(None).then_some(out);
        }
        let mut tabs = Vec::with_capacity(self.active_pane_count().min(MAX_SPLIT_PANES));
        let mut pane_labels = Vec::with_capacity(self.active_pane_count().min(MAX_SPLIT_PANES));
        let mut next_zoomed = None;
        let mut next_active = None;
        if self.uses_tab_ids() {
            for (slot, &tab_id) in self.tab_ids.iter().enumerate() {
                let Some(idx) = index_for_tab_id(tab_id) else {
                    continue;
                };
                if tabs.contains(&idx) {
                    continue;
                }
                if tabs.len() >= MAX_SPLIT_PANES {
                    break;
                }
                let pane_pos = tabs.len();
                if self.zoomed_pane == Some(slot) {
                    next_zoomed = Some(pane_pos);
                }
                if active_tab_id == Some(tab_id)
                    || (active_tab_id.is_none() && self.active_pane == Some(slot))
                {
                    next_active = Some(pane_pos);
                }
                tabs.push(idx);
                pane_labels.push(
                    self.pane_labels
                        .get(slot)
                        .and_then(|v| sanitize_pane_label(v.as_deref())),
                );
            }
        } else {
            for (slot, &idx) in self.tabs.iter().enumerate() {
                if tabs.contains(&idx) {
                    continue;
                }
                if tabs.len() >= MAX_SPLIT_PANES {
                    break;
                }
                let pane_pos = tabs.len();
                if self.zoomed_pane == Some(slot) {
                    next_zoomed = Some(pane_pos);
                }
                if self.active_pane == Some(slot) {
                    next_active = Some(pane_pos);
                }
                tabs.push(idx);
                pane_labels.push(
                    self.pane_labels
                        .get(slot)
                        .and_then(|v| sanitize_pane_label(v.as_deref())),
                );
            }
        }
        if tabs.len() < 2 {
            return None;
        }
        let mut out = MultiSplit {
            tabs,
            tab_ids: Vec::new(),
            slot_tab_ids: Vec::new(),
            slot_tabs: Vec::new(),
            layout: self.layout,
            ratio: self.ratio,
            secondary_ratio: self.secondary_ratio,
            zoomed_pane: next_zoomed,
            active_pane: next_active,
            pane_labels,
        };
        out.normalize_internal(None).then_some(out)
    }

    pub fn valid(&self, tab_count: usize) -> bool {
        if !self.slot_tabs.is_empty() {
            if self.slot_tabs.len() < 2 || self.slot_tabs.len() > MAX_SPLIT_PANES {
                return false;
            }
            let mut seen = Vec::with_capacity(self.slot_tabs.len());
            for &slot in &self.slot_tabs {
                if let Some(index) = slot {
                    if index >= tab_count || seen.contains(&index) {
                        return false;
                    }
                    seen.push(index);
                }
            }
            return !seen.is_empty();
        }
        if self.tabs.len() < 2 || self.tabs.len() > MAX_SPLIT_PANES {
            return false;
        }
        let mut seen = Vec::with_capacity(self.tabs.len());
        for &index in &self.tabs {
            if index >= tab_count || seen.contains(&index) {
                return false;
            }
            seen.push(index);
        }
        true
    }

    fn normalize_internal(&mut self, tab_count: Option<usize>) -> bool {
        if !self.slot_tabs.is_empty() {
            let slot_count = self.slot_tabs.len().min(MAX_SPLIT_PANES);
            if slot_count < 2 {
                self.slot_tabs.clear();
                self.tabs.clear();
                self.zoomed_pane = None;
                self.active_pane = None;
                return false;
            }
            self.slot_tabs.truncate(slot_count);
            let mut seen = Vec::with_capacity(slot_count);
            let mut next_labels = vec![None; slot_count];
            for slot in 0..slot_count {
                if let Some(tab_index) = self.slot_tabs[slot] {
                    if tab_count.is_some_and(|limit| tab_index >= limit) || seen.contains(&tab_index) {
                        self.slot_tabs[slot] = None;
                    } else {
                        seen.push(tab_index);
                        next_labels[slot] = self
                            .pane_labels
                            .get(slot)
                            .and_then(|value| sanitize_pane_label(value.as_deref()));
                    }
                }
            }
            self.tabs = seen;
            self.pane_labels = next_labels;
            self.ratio = clamp_split_ratio(self.ratio);
            self.secondary_ratio = clamp_split_ratio(self.secondary_ratio);
            self.zoomed_pane = None;
            if self.tabs.is_empty() {
                self.active_pane = None;
                return false;
            }
            self.active_pane = self
                .active_pane
                .filter(|&pane| self.slot_tabs.get(pane).copied().flatten().is_some())
                .or_else(|| self.slot_tabs.iter().position(|item| item.is_some()));
            return true;
        }
        let mut next_tabs = Vec::with_capacity(self.tabs.len().min(MAX_SPLIT_PANES));
        let mut next_labels = Vec::with_capacity(self.tabs.len().min(MAX_SPLIT_PANES));
        let mut next_zoomed = None;
        let mut next_active = None;
        for (slot, &tab_index) in self.tabs.iter().enumerate() {
            if tab_count.is_some_and(|limit| tab_index >= limit) {
                continue;
            }
            if next_tabs.contains(&tab_index) {
                continue;
            }
            if next_tabs.len() >= MAX_SPLIT_PANES {
                break;
            }
            let new_slot = next_tabs.len();
            if self.zoomed_pane == Some(slot) {
                next_zoomed = Some(new_slot);
            }
            if self.active_pane == Some(slot) {
                next_active = Some(new_slot);
            }
            next_tabs.push(tab_index);
            let label = self
                .pane_labels
                .get(slot)
                .and_then(|value| sanitize_pane_label(value.as_deref()));
            next_labels.push(label);
        }
        self.tabs = next_tabs;
        self.pane_labels = next_labels;
        self.ratio = clamp_split_ratio(self.ratio);
        self.secondary_ratio = clamp_split_ratio(self.secondary_ratio);
        self.layout = self.layout.for_pane_count(self.tabs.len());
        if self.tabs.len() < 2 {
            self.zoomed_pane = None;
            self.active_pane = None;
            return false;
        }
        self.zoomed_pane = next_zoomed.filter(|&pane| pane < self.tabs.len());
        self.active_pane = next_active.filter(|&pane| pane < self.tabs.len());
        true
    }

    pub fn normalize(&mut self, tab_count: usize) -> bool {
        self.normalize_internal(Some(tab_count))
    }

    pub fn close_or_tear_off_tab(&mut self, closed_tab_index: usize, new_tab_count: usize) -> bool {
        let mut next_tabs = Vec::with_capacity(self.tabs.len());
        let mut next_labels = Vec::with_capacity(self.tabs.len());
        for (slot, &tab_index) in self.tabs.iter().enumerate() {
            if tab_index == closed_tab_index {
                continue;
            }
            let adjusted = if tab_index > closed_tab_index {
                tab_index - 1
            } else {
                tab_index
            };
            next_tabs.push(adjusted);
            next_labels.push(self.pane_labels.get(slot).cloned().flatten());
        }
        self.tabs = next_tabs;
        self.pane_labels = next_labels;
        self.zoomed_pane = None;
        self.normalize(new_tab_count)
    }

    pub fn remove_pane(&mut self, pane_index: usize) -> bool {
        if !self.tab_ids.is_empty() {
            if pane_index < self.tab_ids.len() {
                self.tab_ids.remove(pane_index);
                if pane_index < self.pane_labels.len() {
                    self.pane_labels.remove(pane_index);
                }
            }
            self.zoomed_pane = None;
            return self.normalize_tab_ids();
        }
        if pane_index < self.tabs.len() {
            self.tabs.remove(pane_index);
            if pane_index < self.pane_labels.len() {
                self.pane_labels.remove(pane_index);
            }
        }
        self.zoomed_pane = None;
        self.normalize_internal(None)
    }

    pub fn set_ratio(&mut self, ratio: f32) {
        self.ratio = clamp_split_ratio(ratio);
    }

    pub fn reset_ratio(&mut self) {
        self.ratio = SPLIT_RATIO_DEFAULT;
    }

    pub fn set_secondary_ratio(&mut self, ratio: f32) {
        self.secondary_ratio = clamp_split_ratio(ratio);
    }

    pub fn reset_secondary_ratio(&mut self) {
        self.secondary_ratio = SPLIT_RATIO_DEFAULT;
    }

    pub fn toggle_zoom(&mut self, active_pane: usize) -> Option<usize> {
        let count = self.active_pane_count();
        if active_pane >= count || count < 2 {
            self.zoomed_pane = None;
            return None;
        }
        if self.zoomed_pane == Some(active_pane) {
            self.zoomed_pane = None;
        } else {
            self.zoomed_pane = Some(active_pane);
        }
        self.zoomed_pane
    }

    pub fn is_zoom_shortcut(key: egui::Key, mods: egui::Modifiers) -> bool {
        (mods.ctrl || mods.command) && mods.shift && !mods.alt && key == egui::Key::Z
    }

    pub fn zoom_badge(&self, hidden_needs_input: bool) -> Option<ZoomBadge> {
        let pane = self.zoomed_pane?;
        let count = self.active_pane_count();
        if pane >= count || count < 2 {
            return None;
        }
        Some(ZoomBadge {
            text: format!("[ZOOM · {}/{}]", pane + 1, count),
            amber_dot: hidden_needs_input,
        })
    }

    pub fn swap_panes(&mut self, a: usize, b: usize) -> bool {
        let count = self.active_pane_count();
        if a >= count || b >= count || a == b {
            return false;
        }
        if self.pane_labels.len() < count {
            self.pane_labels.resize(count, None);
        }
        if !self.tab_ids.is_empty() {
            self.tab_ids.swap(a, b);
        }
        if self.tabs.len() == count {
            self.tabs.swap(a, b);
        }
        self.pane_labels.swap(a, b);
        if let Some(zoomed) = self.zoomed_pane {
            if zoomed == a {
                self.zoomed_pane = Some(b);
            } else if zoomed == b {
                self.zoomed_pane = Some(a);
            }
        }
        if let Some(active) = self.active_pane {
            if active == a {
                self.active_pane = Some(b);
            } else if active == b {
                self.active_pane = Some(a);
            }
        }
        true
    }

    pub fn set_pane_label(&mut self, pane: usize, label: Option<&str>) -> bool {
        let count = self.active_pane_count();
        if pane >= count {
            return false;
        }
        if self.pane_labels.len() < count {
            self.pane_labels.resize(count, None);
        }
        self.pane_labels[pane] = sanitize_pane_label(label);
        true
    }

    pub fn pane_label(&self, pane: usize) -> Option<&str> {
        self.pane_labels.get(pane)?.as_deref()
    }

    pub fn visible_rects(&self, area: egui::Rect, gap: f32) -> Vec<(usize, egui::Rect)> {
        let count = self.active_pane_count();
        if count == 0 || area.width() <= 0.0 || area.height() <= 0.0 {
            return Vec::new();
        }
        if let Some(zoomed) = self.zoomed_pane {
            if zoomed < count {
                return vec![(zoomed, area)];
            }
        }
        let ratio = clamp_split_ratio(self.ratio);
        let secondary = clamp_split_ratio(self.secondary_ratio);
        match count {
            1 => vec![(0, area)],
            2 => {
                let stacked = self.layout == SplitLayout::Stacked
                    || (self.layout == SplitLayout::Auto && area.width() < 760.0);
                let [first, second] = if stacked {
                    split_rect_vertical(area, ratio, gap)
                } else {
                    split_rect_horizontal(area, ratio, gap)
                };
                vec![(0, first), (1, second)]
            }
            3 => {
                let [left, right] = split_rect_horizontal(area, ratio, gap);
                match self.layout {
                    SplitLayout::TwoPlusOne => {
                        let [top_left, bottom_left] = split_rect_vertical(left, secondary, gap);
                        vec![(0, top_left), (1, bottom_left), (2, right)]
                    }
                    _ => {
                        let [top_right, bottom_right] = split_rect_vertical(right, secondary, gap);
                        vec![(0, left), (1, top_right), (2, bottom_right)]
                    }
                }
            }
            _ => {
                let [left, right] = split_rect_horizontal(area, ratio, gap);
                let [top_left, bottom_left] = split_rect_vertical(left, secondary, gap);
                let [top_right, bottom_right] = split_rect_vertical(right, secondary, gap);
                vec![
                    (0, top_left),
                    (1, top_right),
                    (2, bottom_left),
                    (3, bottom_right),
                ]
            }
        }
    }
}

#[allow(dead_code)]
fn split_rect_horizontal(area: egui::Rect, ratio: f32, gap: f32) -> [egui::Rect; 2] {
    let width = area.width().max(2.0);
    let safe_gap = gap.max(0.0).min((width - 2.0).max(0.0));
    let usable = (width - safe_gap).max(2.0);
    let min_w = MIN_PANE_WIDTH_PT.min(usable * 0.45).max(1.0);
    let left_w = (usable * clamp_split_ratio(ratio)).clamp(min_w, (usable - min_w).max(min_w));
    let left = egui::Rect::from_min_max(area.min, egui::pos2(area.left() + left_w, area.bottom()));
    let right = egui::Rect::from_min_max(
        egui::pos2((area.left() + left_w + safe_gap).min(area.right() - 1.0), area.top()),
        area.max,
    );
    [left, right]
}

#[allow(dead_code)]
fn split_rect_vertical(area: egui::Rect, ratio: f32, gap: f32) -> [egui::Rect; 2] {
    let height = area.height().max(2.0);
    let safe_gap = gap.max(0.0).min((height - 2.0).max(0.0));
    let usable = (height - safe_gap).max(2.0);
    let min_h = MIN_PANE_HEIGHT_PT.min(usable * 0.45).max(1.0);
    let top_h = (usable * clamp_split_ratio(ratio)).clamp(min_h, (usable - min_h).max(min_h));
    let top = egui::Rect::from_min_max(area.min, egui::pos2(area.right(), area.top() + top_h));
    let bottom = egui::Rect::from_min_max(
        egui::pos2(area.left(), (area.top() + top_h + safe_gap).min(area.bottom() - 1.0)),
        area.max,
    );
    [top, bottom]
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct SplitResizeThrottle {
    interval: Duration,
    last_sent: Option<Instant>,
    pending: bool,
}

impl Default for SplitResizeThrottle {
    fn default() -> Self {
        Self::new()
    }
}

#[allow(dead_code)]
impl SplitResizeThrottle {
    pub fn new() -> Self {
        Self {
            interval: Duration::from_millis(SPLIT_RESIZE_THROTTLE_MS),
            last_sent: None,
            pending: false,
        }
    }

    pub fn on_drag(&mut self, now: Instant) -> bool {
        let should_send = self
            .last_sent
            .is_none_or(|last| now.saturating_duration_since(last) >= self.interval);
        if should_send {
            self.last_sent = Some(now);
            self.pending = false;
            true
        } else {
            self.pending = true;
            false
        }
    }

    pub fn on_release(&mut self, now: Instant) -> bool {
        if self.pending || self.last_sent.is_some() {
            self.last_sent = Some(now);
            self.pending = false;
            true
        } else {
            false
        }
    }

    pub fn has_pending(&self) -> bool {
        self.pending
    }
}

#[allow(dead_code)]
pub fn inactive_pane_dim_color(high_contrast: bool) -> Option<egui::Color32> {
    if high_contrast {
        None
    } else {
        Some(egui::Color32::from_rgba_unmultiplied(
            0,
            0,
            0,
            INACTIVE_PANE_DIM_ALPHA,
        ))
    }
}

#[allow(dead_code)]
pub fn inactive_pane_dim_rect(pane_rect: egui::Rect, is_prod: bool) -> egui::Rect {
    if !is_prod {
        return pane_rect;
    }
    let inset = PROD_STRIPE_WIDTH_PT.min(pane_rect.width().max(0.0));
    egui::Rect::from_min_max(
        egui::pos2(pane_rect.left() + inset, pane_rect.top()),
        pane_rect.max,
    )
}

#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BroadcastMember {
    pub tab_id: u64,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub receive_excluded: bool,
    #[serde(default)]
    pub is_prod: bool,
}

#[allow(dead_code)]
impl BroadcastMember {
    pub fn for_tab(tab_id: u64, is_prod: bool) -> Self {
        Self {
            tab_id,
            group: None,
            receive_excluded: is_prod,
            is_prod,
        }
    }
}

#[allow(dead_code)]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BroadcastGroups {
    #[serde(default)]
    members: Vec<BroadcastMember>,
}

#[allow(dead_code)]
impl BroadcastGroups {
    pub fn register_tab(&mut self, tab_id: u64, is_prod: bool) {
        if let Some(member) = self.members.iter_mut().find(|m| m.tab_id == tab_id) {
            if is_prod && !member.is_prod {
                member.is_prod = true;
                member.receive_excluded = true;
            }
            return;
        }
        self.members.push(BroadcastMember::for_tab(tab_id, is_prod));
    }

    pub fn remove_tab(&mut self, tab_id: u64) {
        self.members.retain(|m| m.tab_id != tab_id);
    }

    pub fn remap_tab_id(&mut self, old_id: u64, new_id: u64, is_prod: bool) -> bool {
        if old_id == new_id {
            if let Some(member) = self.members.iter_mut().find(|m| m.tab_id == old_id) {
                if is_prod {
                    member.is_prod = true;
                    member.receive_excluded = true;
                }
                return true;
            }
            self.register_tab(new_id, is_prod);
            return false;
        }
        let Some(pos) = self.members.iter().position(|m| m.tab_id == old_id) else {
            self.register_tab(new_id, is_prod);
            return false;
        };
        let mut moved = self.members.remove(pos);
        self.members.retain(|m| m.tab_id != new_id);
        moved.tab_id = new_id;
        moved.is_prod = is_prod;
        if is_prod {
            moved.receive_excluded = true;
        }
        self.members.push(moved);
        true
    }

    pub fn group_of(&self, tab_id: u64) -> Option<&str> {
        self.members
            .iter()
            .find(|m| m.tab_id == tab_id)
            .and_then(|m| m.group.as_deref())
    }

    pub fn all_groups(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for member in &self.members {
            if let Some(group) = &member.group {
                if !out.iter().any(|existing| existing.eq_ignore_ascii_case(group)) {
                    out.push(group.clone());
                }
            }
        }
        out.sort_by(|a, b| a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase()));
        out
    }

    pub fn set_group(&mut self, tab_id: u64, group: Option<&str>) {
        let normalized = group
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned);
        if let Some(member) = self.members.iter_mut().find(|m| m.tab_id == tab_id) {
            member.group = normalized;
        } else {
            self.members.push(BroadcastMember {
                tab_id,
                group: normalized,
                receive_excluded: false,
                is_prod: false,
            });
        }
    }

    pub fn set_receive_excluded(&mut self, tab_id: u64, excluded: bool) {
        if let Some(member) = self.members.iter_mut().find(|m| m.tab_id == tab_id) {
            member.receive_excluded = excluded;
        } else {
            self.members.push(BroadcastMember {
                tab_id,
                group: None,
                receive_excluded: excluded,
                is_prod: false,
            });
        }
    }

    pub fn is_receive_excluded(&self, tab_id: u64) -> bool {
        self.members
            .iter()
            .find(|m| m.tab_id == tab_id)
            .is_some_and(|m| m.receive_excluded)
    }

    pub fn targets_for_group(&self, group: &str) -> Vec<u64> {
        let needle = group.trim();
        if needle.is_empty() {
            return Vec::new();
        }
        self.members
            .iter()
            .filter(|m| {
                !m.receive_excluded
                    && m.group
                        .as_deref()
                        .is_some_and(|g| g.eq_ignore_ascii_case(needle))
            })
            .map(|m| m.tab_id)
            .collect()
    }

    pub fn targets_for_sender(&self, sender_tab_id: u64) -> Vec<u64> {
        let Some(group) = self
            .members
            .iter()
            .find(|m| m.tab_id == sender_tab_id)
            .and_then(|m| m.group.as_deref())
        else {
            return Vec::new();
        };
        self.members
            .iter()
            .filter(|m| {
                m.tab_id != sender_tab_id
                    && !m.receive_excluded
                    && m.group
                        .as_deref()
                        .is_some_and(|g| g.eq_ignore_ascii_case(group))
            })
            .map(|m| m.tab_id)
            .collect()
    }
}

fn is_io_not_json_error(error: &anyhow::Error) -> bool {
    let mut has_io = false;
    let mut has_json = false;
    for cause in error.chain() {
        if cause.downcast_ref::<serde_json::Error>().is_some() {
            has_json = true;
        }
        if cause.downcast_ref::<std::io::Error>().is_some() {
            has_io = true;
        }
    }
    has_io && !has_json
}

fn save_pinned_preserving_corrupt_at(
    path: &std::path::Path,
    snapshot: &Snapshot,
) -> Result<()> {
    let normalized = normalize(snapshot.clone());
    if let Some(name) = path.to_str() {
        let (mut existing, loaded) = crate::storage::JsonSnapshot::load::<Snapshot>(name);
        if let Err(error) = loaded {
            if is_io_not_json_error(&error) {
                return Err(error);
            }
            existing.replace_with_backup(name, &normalized)?;
            Ok(())
        } else if existing.is_blocked() {
            existing.replace_with_backup(name, &normalized)?;
            Ok(())
        } else {
            crate::storage::save(name, &normalized)
        }
    } else {
        let bytes = serde_json::to_vec_pretty(&normalized)?;
        crate::storage::write_atomic(path, &bytes, false, || Ok(()))
    }
}

fn save_pinned_preserving_corrupt(snapshot: &Snapshot) -> Result<()> {
    let path = crate::storage::path(PINNED_FILE_NAME)?;
    save_pinned_preserving_corrupt_at(&path, snapshot)
}

#[allow(dead_code)]
pub fn save_pinned(snapshot: &Snapshot) {
    let _ = save_pinned_preserving_corrupt(snapshot);
}

pub fn load_pinned_checked() -> Result<Option<Snapshot>> {
    let snapshot: Snapshot = crate::storage::load(PINNED_FILE_NAME)?;
    let snapshot = normalize(snapshot);
    Ok((!snapshot.tabs.is_empty()).then_some(snapshot))
}

#[allow(dead_code)]
pub fn load_pinned() -> Option<Snapshot> {
    load_pinned_checked().ok().flatten()
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabMeta {
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub custom_title: Option<String>,
    #[serde(default)]
    pub cold: bool,
}

#[allow(dead_code)]
impl TabMeta {
    pub fn new(pinned: bool, custom_title: Option<String>, cold: bool) -> Self {
        Self {
            pinned,
            custom_title,
            cold,
        }
    }
}

#[allow(dead_code)]
pub fn is_prod_environment(environment: &str) -> bool {
    crate::env_labels::is_prod_environment(environment, None)
}

#[allow(dead_code)]
pub fn is_prod_environment_with_registry(
    environment: &str,
    registry: Option<&crate::env_labels::Registry>,
) -> bool {
    crate::env_labels::is_prod_environment(environment, registry)
}

#[allow(dead_code)]
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceTab {
    pub tab: Tab,
    #[serde(default)]
    pub cold: bool,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub custom_title: Option<String>,
    #[serde(default)]
    pub environment: String,
    #[serde(default)]
    pub receive_excluded: bool,
    #[serde(default)]
    pub broadcast_group: Option<String>,
}

#[allow(dead_code)]
impl WorkspaceTab {
    pub fn new(tab: Tab, cold: bool) -> Self {
        let environment = tab.environment().to_owned();
        let receive_excluded = is_prod_environment(&environment);
        Self {
            tab,
            cold,
            pinned: false,
            custom_title: None,
            environment,
            receive_excluded,
            broadcast_group: None,
        }
    }

    pub fn is_prod_with_registry(
        &self,
        registry: Option<&crate::env_labels::Registry>,
    ) -> bool {
        if is_prod_environment_with_registry(&self.environment, registry) {
            return true;
        }
        self.tab.is_prod(registry)
    }

    pub fn is_prod(&self) -> bool {
        self.is_prod_with_registry(None)
    }

    pub fn for_startup_restore_with_registry(
        mut self,
        force_prod: bool,
        registry: Option<&crate::env_labels::Registry>,
    ) -> Self {
        if force_prod || self.is_prod_with_registry(registry) {
            self.cold = true;
            self.receive_excluded = true;
        }
        self
    }

    pub fn for_startup_restore(self, force_prod: bool) -> Self {
        self.for_startup_restore_with_registry(force_prod, None)
    }
}

#[allow(dead_code)]
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceSet {
    pub name: String,
    #[serde(default)]
    pub tabs: Vec<WorkspaceTab>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split: Option<Split>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected: Option<usize>,
}

#[allow(dead_code)]
impl WorkspaceSet {
    pub fn new(name: impl Into<String>, tabs: Vec<WorkspaceTab>) -> Self {
        Self {
            name: name.into().trim().to_owned(),
            tabs: tabs.into_iter().take(LIMIT).collect(),
            split: None,
            selected: None,
        }
    }

    pub fn from_snapshot(
        name: impl Into<String>,
        snapshot: &Snapshot,
        registry: Option<&crate::env_labels::Registry>,
    ) -> Self {
        Self::from_snapshot_with_layout(name, snapshot, registry, false)
    }

    pub fn from_snapshot_with_layout(
        name: impl Into<String>,
        snapshot: &Snapshot,
        registry: Option<&crate::env_labels::Registry>,
        include_layout: bool,
    ) -> Self {
        let tabs: Vec<WorkspaceTab> = snapshot
            .tabs
            .iter()
            .take(LIMIT)
            .enumerate()
            .map(|(index, tab)| {
                let meta = snapshot.tab_meta.get(index).cloned().unwrap_or_default();
                let mut entry = WorkspaceTab::new(tab.clone(), meta.cold);
                entry.pinned = meta.pinned;
                entry.custom_title = meta.custom_title;
                entry.for_startup_restore_with_registry(false, registry)
            })
            .collect();
        let tab_count = tabs.len();
        let split = if include_layout {
            normalize_split(snapshot.split.clone(), tab_count)
        } else {
            None
        };
        let selected = if include_layout {
            snapshot.selected.filter(|&index| index < tab_count)
        } else {
            None
        };
        let mut set = Self::new(name, tabs);
        set.split = split;
        set.selected = selected;
        set
    }

    pub fn has_layout(&self) -> bool {
        self.split.is_some()
    }

    pub fn prod_count(&self, registry: Option<&crate::env_labels::Registry>) -> usize {
        self.tabs
            .iter()
            .filter(|entry| entry.is_prod_with_registry(registry))
            .count()
    }

    pub fn to_restore_snapshot(
        &self,
        registry: Option<&crate::env_labels::Registry>,
    ) -> Snapshot {
        let mut tabs = Vec::with_capacity(self.tabs.len().min(LIMIT));
        let mut tab_meta = Vec::with_capacity(self.tabs.len().min(LIMIT));
        for entry in self.tabs.iter().take(LIMIT) {
            tabs.push(entry.tab.clone());
            tab_meta.push(TabMeta {
                pinned: entry.pinned,
                custom_title: entry.custom_title.clone(),
                cold: entry.cold || entry.is_prod_with_registry(registry),
            });
        }
        let selected = self
            .selected
            .filter(|&index| index < tabs.len())
            .or_else(|| (!tabs.is_empty()).then_some(0));
        let split = normalize_split(self.split.clone(), tabs.len());
        Snapshot {
            selected,
            tabs,
            split,
            tab_meta,
            sessions_collapsed: false,
        }
    }

    pub fn to_cold_snapshot(&self) -> Snapshot {
        let mut tabs = Vec::with_capacity(self.tabs.len().min(LIMIT));
        let mut tab_meta = Vec::with_capacity(self.tabs.len().min(LIMIT));
        for entry in self.tabs.iter().take(LIMIT) {
            tabs.push(entry.tab.clone());
            tab_meta.push(TabMeta {
                pinned: entry.pinned,
                custom_title: entry.custom_title.clone(),
                cold: true,
            });
        }
        let selected = self
            .selected
            .filter(|&index| index < tabs.len())
            .or_else(|| (!tabs.is_empty()).then_some(0));
        let split = normalize_split(self.split.clone(), tabs.len());
        Snapshot {
            selected,
            tabs,
            split,
            tab_meta,
            sessions_collapsed: false,
        }
    }
}

fn workspace_set_name_key(name: &str) -> String {
    name.trim().to_lowercase()
}

fn hash_optional_bytes(bytes: Option<&[u8]>) -> Option<[u8; 32]> {
    use sha2::{Digest, Sha256};
    bytes.map(|data| {
        let digest = Sha256::digest(data);
        let mut out = [0u8; 32];
        out.copy_from_slice(&digest);
        out
    })
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkspaceSetsStamp {
    pub bytes_sha256: Option<[u8; 32]>,
}

#[derive(Clone, PartialEq)]
pub enum WorkspaceSetsLoadOutcome {
    Loaded {
        sets: Vec<WorkspaceSet>,
        stamp: WorkspaceSetsStamp,
    },
    NotFound {
        stamp: WorkspaceSetsStamp,
    },
    CorruptOrReadError {
        error: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CollisionPolicy {
    AskOnCollision,
    ReplaceExisting,
}

#[derive(Clone, PartialEq)]
pub enum WorkspaceSetWriteOutcome {
    Saved {
        sets: Vec<WorkspaceSet>,
        stamp: WorkspaceSetsStamp,
    },
    NameCollision {
        requested_name: String,
        existing_name: String,
        exact_case_match: bool,
    },
    FileChangedConflict {
        error: String,
    },
    BlockedByCorruptFile {
        error: String,
    },
    Failed {
        error: String,
    },
}

#[allow(dead_code)]
fn normalize_workspace_sets(sets: Vec<WorkspaceSet>) -> Vec<WorkspaceSet> {
    let mut out: Vec<WorkspaceSet> = Vec::new();
    for mut set in sets {
        set.name = set.name.trim().to_owned();
        if set.name.is_empty() {
            continue;
        }
        set.tabs.truncate(LIMIT);
        set.split = normalize_split(set.split, set.tabs.len());
        set.selected = set.selected.filter(|&index| index < set.tabs.len());
        let key = workspace_set_name_key(&set.name);
        if let Some(existing) = out
            .iter_mut()
            .find(|item| workspace_set_name_key(&item.name) == key)
        {
            *existing = set;
        } else if out.len() < MAX_WORKSPACE_SETS {
            out.push(set);
        }
    }
    out
}

pub fn load_workspace_sets_checked_at(path: &std::path::Path) -> WorkspaceSetsLoadOutcome {
    match crate::storage::read_profile_bytes(path) {
        Ok(None) => WorkspaceSetsLoadOutcome::NotFound {
            stamp: WorkspaceSetsStamp { bytes_sha256: None },
        },
        Ok(Some(bytes)) => match serde_json::from_slice::<Vec<WorkspaceSet>>(&bytes) {
            Ok(sets) => WorkspaceSetsLoadOutcome::Loaded {
                sets: normalize_workspace_sets(sets),
                stamp: WorkspaceSetsStamp {
                    bytes_sha256: hash_optional_bytes(Some(&bytes)),
                },
            },
            Err(err) => WorkspaceSetsLoadOutcome::CorruptOrReadError {
                error: format!("{err}"),
            },
        },
        Err(err) => WorkspaceSetsLoadOutcome::CorruptOrReadError {
            error: format!("{err:#}"),
        },
    }
}

pub fn load_workspace_sets_checked() -> WorkspaceSetsLoadOutcome {
    match crate::storage::path(WORKSPACE_SETS_FILE) {
        Ok(path) => load_workspace_sets_checked_at(&path),
        Err(err) => WorkspaceSetsLoadOutcome::CorruptOrReadError {
            error: format!("{err:#}"),
        },
    }
}

fn lock_workspace_sets_file(path: &std::path::Path) -> Result<File> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let lock_path = path.with_extension("json.lock");
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)?;
    crate::storage::lock_exclusive_with_timeout(&lock, Duration::from_secs(2))?;
    Ok(lock)
}

pub fn upsert_workspace_set_checked_at(
    path: &std::path::Path,
    mut set: WorkspaceSet,
    expected_stamp: &WorkspaceSetsStamp,
    policy: CollisionPolicy,
) -> WorkspaceSetWriteOutcome {
    set.name = set.name.trim().to_owned();
    if set.name.is_empty() {
        return WorkspaceSetWriteOutcome::Failed {
            error: crate::i18n::text("msg.e87fcddc81308f12").to_owned(),
        };
    }
    set.tabs.truncate(LIMIT);
    set.split = normalize_split(set.split, set.tabs.len());
    set.selected = set.selected.filter(|&index| index < set.tabs.len());

    let _lock = match lock_workspace_sets_file(path) {
        Ok(lock) => lock,
        Err(err) => {
            return WorkspaceSetWriteOutcome::Failed {
                error: format!("{err:#}"),
            };
        }
    };

    let (mut sets, current_stamp) = match load_workspace_sets_checked_at(path) {
        WorkspaceSetsLoadOutcome::Loaded { sets, stamp } => (sets, stamp),
        WorkspaceSetsLoadOutcome::NotFound { stamp } => (Vec::new(), stamp),
        WorkspaceSetsLoadOutcome::CorruptOrReadError { error } => {
            return WorkspaceSetWriteOutcome::BlockedByCorruptFile {
                error: format!(
                    "{} ({error})",
                    crate::i18n::text("msg.3503f87d45f084b6")
                ),
            };
        }
    };

    if current_stamp != *expected_stamp {
        return WorkspaceSetWriteOutcome::FileChangedConflict {
            error: crate::i18n::text("msg.11e7602e445031bc").to_owned(),
        };
    }

    let key = workspace_set_name_key(&set.name);
    if let Some(pos) = sets
        .iter()
        .position(|item| workspace_set_name_key(&item.name) == key)
    {
        if policy == CollisionPolicy::AskOnCollision {
            let existing_name = sets[pos].name.clone();
            let exact_case_match = existing_name == set.name;
            return WorkspaceSetWriteOutcome::NameCollision {
                requested_name: set.name,
                existing_name,
                exact_case_match,
            };
        }
        sets[pos] = set;
    } else {
        if sets.len() >= MAX_WORKSPACE_SETS {
            return WorkspaceSetWriteOutcome::Failed {
                error: crate::i18n::text("msg.05a38de207b5df7b").to_owned(),
            };
        }
        sets.push(set);
    }

    let normalized = normalize_workspace_sets(sets);
    let bytes = match serde_json::to_vec_pretty(&normalized) {
        Ok(bytes) => bytes,
        Err(err) => {
            return WorkspaceSetWriteOutcome::Failed {
                error: format!("{err}"),
            };
        }
    };
    if let Err(err) = crate::storage::write_atomic(path, &bytes, false, || Ok(())) {
        return WorkspaceSetWriteOutcome::Failed {
            error: format!("{err:#}"),
        };
    }
    WorkspaceSetWriteOutcome::Saved {
        sets: normalized,
        stamp: WorkspaceSetsStamp {
            bytes_sha256: hash_optional_bytes(Some(&bytes)),
        },
    }
}

pub fn upsert_workspace_set_checked(
    set: WorkspaceSet,
    expected_stamp: &WorkspaceSetsStamp,
    policy: CollisionPolicy,
) -> WorkspaceSetWriteOutcome {
    match crate::storage::path(WORKSPACE_SETS_FILE) {
        Ok(path) => upsert_workspace_set_checked_at(&path, set, expected_stamp, policy),
        Err(err) => WorkspaceSetWriteOutcome::Failed {
            error: format!("{err:#}"),
        },
    }
}

pub fn delete_workspace_set_checked_at(
    path: &std::path::Path,
    name: &str,
    expected_stamp: &WorkspaceSetsStamp,
) -> WorkspaceSetWriteOutcome {
    let needle_key = workspace_set_name_key(name);
    let _lock = match lock_workspace_sets_file(path) {
        Ok(lock) => lock,
        Err(err) => {
            return WorkspaceSetWriteOutcome::Failed {
                error: format!("{err:#}"),
            };
        }
    };

    let (mut sets, current_stamp) = match load_workspace_sets_checked_at(path) {
        WorkspaceSetsLoadOutcome::Loaded { sets, stamp } => (sets, stamp),
        WorkspaceSetsLoadOutcome::NotFound { stamp } => (Vec::new(), stamp),
        WorkspaceSetsLoadOutcome::CorruptOrReadError { error } => {
            return WorkspaceSetWriteOutcome::BlockedByCorruptFile {
                error: format!(
                    "{} ({error})",
                    crate::i18n::text("msg.3503f87d45f084b6")
                ),
            };
        }
    };

    if current_stamp != *expected_stamp {
        return WorkspaceSetWriteOutcome::FileChangedConflict {
            error: crate::i18n::text("msg.11e7602e445031bc").to_owned(),
        };
    }

    sets.retain(|item| workspace_set_name_key(&item.name) != needle_key);
    let normalized = normalize_workspace_sets(sets);
    let bytes = match serde_json::to_vec_pretty(&normalized) {
        Ok(bytes) => bytes,
        Err(err) => {
            return WorkspaceSetWriteOutcome::Failed {
                error: format!("{err}"),
            };
        }
    };
    if let Err(err) = crate::storage::write_atomic(path, &bytes, false, || Ok(())) {
        return WorkspaceSetWriteOutcome::Failed {
            error: format!("{err:#}"),
        };
    }
    WorkspaceSetWriteOutcome::Saved {
        sets: normalized,
        stamp: WorkspaceSetsStamp {
            bytes_sha256: hash_optional_bytes(Some(&bytes)),
        },
    }
}

pub fn delete_workspace_set_checked(
    name: &str,
    expected_stamp: &WorkspaceSetsStamp,
) -> WorkspaceSetWriteOutcome {
    match crate::storage::path(WORKSPACE_SETS_FILE) {
        Ok(path) => delete_workspace_set_checked_at(&path, name, expected_stamp),
        Err(err) => WorkspaceSetWriteOutcome::Failed {
            error: format!("{err:#}"),
        },
    }
}

pub fn recover_corrupt_workspace_sets_with_backup_at(
    path: &std::path::Path,
) -> Result<(Option<std::path::PathBuf>, WorkspaceSetsStamp)> {
    use std::io::Write;
    let _lock = lock_workspace_sets_file(path)?;
    let directory = path
        .parent()
        .context(crate::i18n::text("msg.d15507d58d8a0ddf"))?;
    fs::create_dir_all(directory)?;
    let old = crate::storage::read_profile_bytes(path)?;
    let backup = if let Some(bytes) = old {
        let prefix = format!(
            "{}.recovery-",
            path.file_name().unwrap_or_default().to_string_lossy()
        );
        let mut file = tempfile::Builder::new()
            .prefix(&prefix)
            .suffix(".json")
            .tempfile_in(directory)?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        Some(file.keep().map_err(|error| error.error)?.1)
    } else {
        None
    };
    let empty: Vec<WorkspaceSet> = Vec::new();
    let bytes = serde_json::to_vec_pretty(&empty)?;
    crate::storage::write_atomic(path, &bytes, false, || Ok(()))?;
    Ok((
        backup,
        WorkspaceSetsStamp {
            bytes_sha256: hash_optional_bytes(Some(&bytes)),
        },
    ))
}

#[derive(Clone)]
pub enum WorkspaceSetsAsyncReply {
    Loaded(WorkspaceSetsLoadOutcome),
    Upserted(WorkspaceSetWriteOutcome),
    Deleted(WorkspaceSetWriteOutcome),
    Recovered(std::result::Result<(Option<std::path::PathBuf>, WorkspaceSetsStamp), String>),
}

#[derive(Default)]
pub struct WorkspaceSetsAsyncWorker {
    pending_rx: Option<std::sync::mpsc::Receiver<WorkspaceSetsAsyncReply>>,
}

impl WorkspaceSetsAsyncWorker {
    pub fn is_busy(&self) -> bool {
        self.pending_rx.is_some()
    }

    pub fn poll(&mut self) -> Option<WorkspaceSetsAsyncReply> {
        let rx = self.pending_rx.as_ref()?;
        match rx.try_recv() {
            Ok(reply) => {
                self.pending_rx = None;
                Some(reply)
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.pending_rx = None;
                None
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
        }
    }

    fn spawn_job(
        &mut self,
        ctx: Option<egui::Context>,
        job: impl FnOnce() -> WorkspaceSetsAsyncReply + Send + 'static,
    ) -> Result<()> {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("workspace-sets-io".into())
            .spawn(move || {
                let reply = job();
                let _ = tx.send(reply);
                if let Some(ctx) = ctx {
                    ctx.request_repaint();
                }
                crate::ui_widgets::wake_ui();
            })?;
        self.pending_rx = Some(rx);
        Ok(())
    }

    pub fn start_load(&mut self, ctx: Option<egui::Context>) -> Result<()> {
        let path = crate::storage::path(WORKSPACE_SETS_FILE)?;
        self.spawn_job(ctx, move || {
            WorkspaceSetsAsyncReply::Loaded(load_workspace_sets_checked_at(&path))
        })
    }

    pub fn start_upsert(
        &mut self,
        ctx: Option<egui::Context>,
        set: WorkspaceSet,
        expected_stamp: WorkspaceSetsStamp,
        policy: CollisionPolicy,
    ) -> Result<()> {
        let path = crate::storage::path(WORKSPACE_SETS_FILE)?;
        self.spawn_job(ctx, move || {
            WorkspaceSetsAsyncReply::Upserted(upsert_workspace_set_checked_at(
                &path,
                set,
                &expected_stamp,
                policy,
            ))
        })
    }

    pub fn start_force_replace(
        &mut self,
        ctx: Option<egui::Context>,
        set: WorkspaceSet,
    ) -> Result<()> {
        let path = crate::storage::path(WORKSPACE_SETS_FILE)?;
        self.spawn_job(ctx, move || match load_workspace_sets_checked_at(&path) {
            WorkspaceSetsLoadOutcome::Loaded { stamp, .. }
            | WorkspaceSetsLoadOutcome::NotFound { stamp } => {
                WorkspaceSetsAsyncReply::Upserted(upsert_workspace_set_checked_at(
                    &path,
                    set,
                    &stamp,
                    CollisionPolicy::ReplaceExisting,
                ))
            }
            WorkspaceSetsLoadOutcome::CorruptOrReadError { error } => {
                WorkspaceSetsAsyncReply::Loaded(WorkspaceSetsLoadOutcome::CorruptOrReadError {
                    error,
                })
            }
        })
    }

    pub fn start_delete(
        &mut self,
        ctx: Option<egui::Context>,
        name: String,
        expected_stamp: WorkspaceSetsStamp,
    ) -> Result<()> {
        let path = crate::storage::path(WORKSPACE_SETS_FILE)?;
        self.spawn_job(ctx, move || {
            WorkspaceSetsAsyncReply::Deleted(delete_workspace_set_checked_at(
                &path,
                &name,
                &expected_stamp,
            ))
        })
    }

    pub fn start_recover_with_backup(&mut self, ctx: Option<egui::Context>) -> Result<()> {
        let path = crate::storage::path(WORKSPACE_SETS_FILE)?;
        self.spawn_job(ctx, move || {
            WorkspaceSetsAsyncReply::Recovered(
                recover_corrupt_workspace_sets_with_backup_at(&path)
                    .map_err(|err| format!("{err:#}")),
            )
        })
    }
}

#[allow(dead_code)]
pub fn load_workspace_sets() -> Result<Vec<WorkspaceSet>> {
    match load_workspace_sets_checked() {
        WorkspaceSetsLoadOutcome::Loaded { sets, .. } => Ok(sets),
        WorkspaceSetsLoadOutcome::NotFound { .. } => Ok(Vec::new()),
        WorkspaceSetsLoadOutcome::CorruptOrReadError { error } => bail!("{error}"),
    }
}

#[allow(dead_code)]
pub fn save_workspace_sets(sets: &[WorkspaceSet]) -> Result<()> {
    let normalized = normalize_workspace_sets(sets.to_vec());
    crate::storage::save(WORKSPACE_SETS_FILE, &normalized)
}

#[allow(dead_code)]
pub fn upsert_workspace_set(set: WorkspaceSet) -> Result<Vec<WorkspaceSet>> {
    let stamp = match load_workspace_sets_checked() {
        WorkspaceSetsLoadOutcome::Loaded { stamp, .. }
        | WorkspaceSetsLoadOutcome::NotFound { stamp } => stamp,
        WorkspaceSetsLoadOutcome::CorruptOrReadError { error } => bail!("{error}"),
    };
    match upsert_workspace_set_checked(set, &stamp, CollisionPolicy::ReplaceExisting) {
        WorkspaceSetWriteOutcome::Saved { sets, .. } => Ok(sets),
        WorkspaceSetWriteOutcome::BlockedByCorruptFile { error }
        | WorkspaceSetWriteOutcome::FileChangedConflict { error }
        | WorkspaceSetWriteOutcome::Failed { error } => bail!("{error}"),
        WorkspaceSetWriteOutcome::NameCollision { existing_name, .. } => {
            bail!("{existing_name}")
        }
    }
}

#[allow(dead_code)]
pub fn delete_workspace_set(name: &str) -> Result<Vec<WorkspaceSet>> {
    let stamp = match load_workspace_sets_checked() {
        WorkspaceSetsLoadOutcome::Loaded { stamp, .. }
        | WorkspaceSetsLoadOutcome::NotFound { stamp } => stamp,
        WorkspaceSetsLoadOutcome::CorruptOrReadError { error } => bail!("{error}"),
    };
    match delete_workspace_set_checked(name, &stamp) {
        WorkspaceSetWriteOutcome::Saved { sets, .. } => Ok(sets),
        WorkspaceSetWriteOutcome::BlockedByCorruptFile { error }
        | WorkspaceSetWriteOutcome::FileChangedConflict { error }
        | WorkspaceSetWriteOutcome::Failed { error } => bail!("{error}"),
        WorkspaceSetWriteOutcome::NameCollision { existing_name, .. } => {
            bail!("{existing_name}")
        }
    }
}

#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaveItem {
    pub tab_id: u64,
    pub label: String,
    pub is_prod: bool,
    pub cold: bool,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct WaveLauncher {
    max_concurrent: usize,
    queued: std::collections::VecDeque<WaveItem>,
    in_flight: Vec<WaveItem>,
    held_prod: Vec<WaveItem>,
    completed: Vec<u64>,
    failed: Vec<(u64, String)>,
}

impl Default for WaveLauncher {
    fn default() -> Self {
        Self::new()
    }
}

#[allow(dead_code)]
impl WaveLauncher {
    pub fn new() -> Self {
        Self::with_limit(MAX_CONCURRENT_WAVE)
    }

    pub fn with_limit(limit: usize) -> Self {
        Self {
            max_concurrent: limit.clamp(1, MAX_CONCURRENT_WAVE),
            queued: std::collections::VecDeque::new(),
            in_flight: Vec::new(),
            held_prod: Vec::new(),
            completed: Vec::new(),
            failed: Vec::new(),
        }
    }

    pub fn max_concurrent(&self) -> usize {
        self.max_concurrent
    }

    pub fn enqueue(&mut self, mut item: WaveItem, allow_auto_connect_prod: bool) {
        if item.is_prod && !allow_auto_connect_prod {
            item.cold = true;
            if !self.held_prod.iter().any(|h| h.tab_id == item.tab_id) {
                self.held_prod.push(item);
            }
            return;
        }
        if !self.queued.iter().any(|q| q.tab_id == item.tab_id)
            && !self.in_flight.iter().any(|f| f.tab_id == item.tab_id)
        {
            self.queued.push_back(item);
        }
    }

    pub fn enqueue_batch(
        &mut self,
        items: impl IntoIterator<Item = WaveItem>,
        allow_auto_connect_prod: bool,
    ) {
        for item in items {
            self.enqueue(item, allow_auto_connect_prod);
        }
    }

    pub fn explicit_connect_prod(&mut self, tab_id: u64) -> bool {
        let Some(pos) = self.held_prod.iter().position(|item| item.tab_id == tab_id) else {
            return false;
        };
        let item = self.held_prod.remove(pos);
        self.queued.push_back(item);
        true
    }

    pub fn next_wave(&mut self) -> Vec<WaveItem> {
        let slots = self.available_slots();
        let mut batch = Vec::with_capacity(slots);
        for _ in 0..slots {
            let Some(mut item) = self.queued.pop_front() else {
                break;
            };
            item.cold = false;
            self.in_flight.push(item.clone());
            batch.push(item);
        }
        batch
    }

    pub fn mark_connected(&mut self, tab_id: u64) -> bool {
        let Some(pos) = self.in_flight.iter().position(|item| item.tab_id == tab_id) else {
            return false;
        };
        self.in_flight.remove(pos);
        self.completed.push(tab_id);
        true
    }

    pub fn mark_failed(&mut self, tab_id: u64, reason: String) -> bool {
        let Some(pos) = self.in_flight.iter().position(|item| item.tab_id == tab_id) else {
            return false;
        };
        self.in_flight.remove(pos);
        self.failed.push((tab_id, reason));
        true
    }

    pub fn available_slots(&self) -> usize {
        self.max_concurrent.saturating_sub(self.in_flight.len())
    }

    pub fn in_flight_count(&self) -> usize {
        self.in_flight.len()
    }

    pub fn queued_count(&self) -> usize {
        self.queued.len()
    }

    pub fn held_prod_tabs(&self) -> &[WaveItem] {
        &self.held_prod
    }

    pub fn completed(&self) -> &[u64] {
        &self.completed
    }

    pub fn failed(&self) -> &[(u64, String)] {
        &self.failed
    }

    pub fn is_idle(&self) -> bool {
        self.queued.is_empty() && self.in_flight.is_empty()
    }

    pub fn cancel_pending(&mut self) {
        self.queued.clear();
    }

    pub fn remap_tab_id(&mut self, old_id: u64, new_id: u64) -> bool {
        let mut changed = false;
        for item in &mut self.queued {
            if item.tab_id == old_id {
                item.tab_id = new_id;
                changed = true;
            }
        }
        for item in &mut self.in_flight {
            if item.tab_id == old_id {
                item.tab_id = new_id;
                changed = true;
            }
        }
        for item in &mut self.held_prod {
            if item.tab_id == old_id {
                item.tab_id = new_id;
                changed = true;
            }
        }
        for id in &mut self.completed {
            if *id == old_id {
                *id = new_id;
                changed = true;
            }
        }
        for (id, _) in &mut self.failed {
            if *id == old_id {
                *id = new_id;
                changed = true;
            }
        }
        changed
    }
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub tabs: Vec<Tab>,
    pub selected: Option<usize>,
    #[serde(default)]
    pub split: Option<Split>,
    #[serde(default)]
    pub tab_meta: Vec<TabMeta>,
    #[serde(default)]
    pub sessions_collapsed: bool,
}

impl Snapshot {
    pub fn multi_split(&self) -> Option<MultiSplit> {
        self.split.as_ref().map(Split::to_multi_split)
    }

    pub fn set_multi_split(&mut self, multi: Option<MultiSplit>) {
        self.split = multi.and_then(Split::from_multi_split);
    }
}

struct SnapshotWriter {
    send: std::sync::mpsc::Sender<Snapshot>,
    receive: std::sync::mpsc::Receiver<Result<Snapshot, String>>,
    worker: Option<std::thread::JoinHandle<()>>,
    pending: bool,
    dead: bool,
}
impl SnapshotWriter {
    fn start() -> Result<Self> {
        let target_path = crate::storage::path(FILE_NAME)?;
        Self::start_with(move |snapshot| {
            if let Some(name) = target_path.to_str() {
                crate::storage::save(name, snapshot).map_err(|error| format!("{error:#}"))
            } else {
                serde_json::to_vec_pretty(snapshot)
                    .map_err(anyhow::Error::from)
                    .and_then(|bytes| {
                        crate::storage::write_atomic(&target_path, &bytes, false, || Ok(()))
                    })
                    .map_err(|error| format!("{error:#}"))
            }
        })
    }
    fn start_with(save: impl Fn(&Snapshot) -> Result<(), String> + Send + 'static) -> Result<Self> {
        let (send, requests) = std::sync::mpsc::channel::<Snapshot>();
        let (results, receive) = std::sync::mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("workspace-save".into())
            .spawn(move || {
                while let Ok(snapshot) = requests.recv() {
                    let result = save(&snapshot).map(|()| snapshot);
                    if results.send(result).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self {
            send,
            receive,
            worker: Some(worker),
            pending: false,
            dead: false,
        })
    }
    fn poll(&mut self, wait: bool) -> Option<Result<Snapshot, String>> {
        if !self.pending {
            return None;
        }
        let result = if wait {
            match self.receive.recv_timeout(Duration::from_secs(3)) {
                Ok(value) => Ok(value),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    return Some(Err("workspace snapshot flush timed out".into()));
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    self.dead = true;
                    Err("workspace snapshot writer disconnected".into())
                }
            }
        } else {
            match self.receive.try_recv() {
                Ok(value) => Ok(value),
                Err(std::sync::mpsc::TryRecvError::Empty) => return None,
                Err(error) => {
                    self.dead = true;
                    Err(error.to_string())
                }
            }
        };
        self.pending = false;
        Some(result.unwrap_or_else(Err))
    }
}
impl Drop for SnapshotWriter {
    fn drop(&mut self) {
        let (replacement, _) = std::sync::mpsc::channel();
        drop(std::mem::replace(&mut self.send, replacement));
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct PinnedWriter {
    send: std::sync::mpsc::Sender<Snapshot>,
    receive: std::sync::mpsc::Receiver<Result<(), String>>,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl PinnedWriter {
    fn start() -> Result<Self> {
        let target_path = crate::storage::path(PINNED_FILE_NAME)?;
        Self::start_with(move |snapshot| {
            save_pinned_preserving_corrupt_at(&target_path, snapshot)
                .map_err(|error| format!("{error:#}"))
        })
    }
    fn start_with(save: impl Fn(&Snapshot) -> Result<(), String> + Send + 'static) -> Result<Self> {
        let (send, requests) = std::sync::mpsc::channel::<Snapshot>();
        let (results, receive) = std::sync::mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("pinned-tabs-save".into())
            .spawn(move || {
                while let Ok(mut snapshot) = requests.recv() {
                    while let Ok(newer) = requests.try_recv() {
                        snapshot = newer;
                    }
                    if results.send(save(&snapshot)).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self {
            send,
            receive,
            worker: Some(worker),
        })
    }
    fn poll_error(&mut self) -> Option<String> {
        let mut last_err = None;
        while let Ok(result) = self.receive.try_recv() {
            if let Err(err) = result {
                last_err = Some(err);
            }
        }
        last_err
    }
}
impl Drop for PinnedWriter {
    fn drop(&mut self) {
        let (replacement, _) = std::sync::mpsc::channel();
        drop(std::mem::replace(&mut self.send, replacement));
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[derive(Default)]
pub struct Manager {
    writer: Option<SnapshotWriter>,
    pinned_writer: Option<PinnedWriter>,
    pub visible: bool,
    lock: Option<File>,
    corrupt_on_disk: bool,
    secondary_instance: bool,
    previous: Option<Snapshot>,
    saved: Option<Snapshot>,
    staged: Option<(Snapshot, Instant)>,
    observed_open_tabs: bool,
    error: String,
    restoration_report: Vec<String>,
    shutdown_review: Option<ShutdownReview>,
    unsaved_shutdown: Option<UnsavedShutdown>,
    latest_observed: Option<Snapshot>,
    shutdown_serial: u64,
}

impl Manager {
    pub fn has_pending_restore(&self) -> bool {
        self.previous.is_some()
    }

    pub fn is_secondary_instance(&self) -> bool {
        self.secondary_instance
    }

    pub fn save_pinned_tabs(&mut self, snapshot: Snapshot) {
        let snapshot = normalize(snapshot);
        if self.pinned_writer.is_none() {
            match PinnedWriter::start() {
                Ok(writer) => self.pinned_writer = Some(writer),
                Err(error) => {
                    self.error = format!("{error:#}");
                    return;
                }
            }
        }
        if let Some(writer) = &self.pinned_writer {
            if let Err(error) = writer.send.send(snapshot) {
                self.error = error.to_string();
                self.pinned_writer = None;
            }
        }
    }

    pub fn poll_pinned_error(&mut self) -> Option<String> {
        let error = self.pinned_writer.as_mut()?.poll_error()?;
        self.error = error.clone();
        Some(error)
    }

    pub fn flush_pinned(&mut self) {
        if let Some(mut writer) = self.pinned_writer.take() {
            let (replacement, _) = std::sync::mpsc::channel();
            drop(std::mem::replace(&mut writer.send, replacement));
            if let Some(worker) = writer.worker.take() {
                let _ = worker.join();
            }
            if let Some(error) = writer.poll_error() {
                self.error = error;
            }
        }
    }

    
    
    fn track_shutdown_snapshot(&mut self, snapshot: &Snapshot) {
        if !snapshot.tabs.is_empty() {
            self.observed_open_tabs = true;
        }
        if self
            .unsaved_shutdown
            .as_ref()
            .is_some_and(|permit| permit.snapshot != *snapshot)
        {
            self.unsaved_shutdown = None;
        }
        self.latest_observed = Some(snapshot.clone());
    }
    pub fn guard_clean_exit(&mut self, generation: u64) -> CloseGate {
        if self.secondary_instance {
            return CloseGate::Ready;
        }
        self.observed_open_tabs |= self.lock.is_some();
        self.guard_shutdown(Snapshot::default(), generation)
    }

    pub fn guard_shutdown(&mut self, snapshot: Snapshot, generation: u64) -> CloseGate {
        if self.secondary_instance {
            return CloseGate::Ready;
        }
        let snapshot = normalize(snapshot);
        self.track_shutdown_snapshot(&snapshot);
        if self
            .unsaved_shutdown
            .as_ref()
            .is_some_and(|permit| permit.generation == generation && permit.snapshot == snapshot)
            && self.writer.as_ref().is_none_or(|writer| !writer.pending)
        {
            return CloseGate::Ready;
        }
        self.unsaved_shutdown = None;
        if self
            .shutdown_review
            .as_ref()
            .is_some_and(|review| review.active)
        {
            return CloseGate::ReviewRequired;
        }
        if !self.observed_open_tabs && snapshot.tabs.is_empty() {
            return CloseGate::Ready;
        }
        self.observe(snapshot.clone(), true);
        if self.saved.as_ref() == Some(&snapshot)
            && self.writer.as_ref().is_none_or(|writer| !writer.pending)
        {
            self.shutdown_review = None;
            return CloseGate::Ready;
        }
        if self.error.is_empty() {
            self.error = crate::i18n::text("msg.84ec8a5c3d7de003").into();
        }
        self.shutdown_serial = self.shutdown_serial.wrapping_add(1);
        self.shutdown_review = Some(ShutdownReview {
            snapshot,
            active: true,
            error: self.error.clone(),
        });
        CloseGate::ReviewRequired
    }
    pub fn allow_unsaved_shutdown(&mut self, generation: u64) -> Result<()> {
        let latest = self.latest_observed.clone();
        let valid = self
            .shutdown_review
            .as_ref()
            .is_some_and(|review| Some(&review.snapshot) == latest.as_ref())
            && self.writer.as_ref().is_none_or(|writer| !writer.pending);
        if !valid {
            self.unsaved_shutdown = None;
            let message = crate::i18n::text("msg.44195b4306ff327f").to_owned();
            if let Some(snapshot) = latest {
                self.shutdown_review = Some(ShutdownReview {
                    snapshot,
                    active: true,
                    error: message.clone(),
                });
            }
            bail!("{message}");
        }
        let Some(review) = self.shutdown_review.as_mut() else {
            bail!("{}", crate::i18n::text("msg.44195b4306ff327f"));
        };
        self.unsaved_shutdown = Some(UnsavedShutdown {
            snapshot: review.snapshot.clone(),
            generation,
        });
        review.active = false;
        Ok(())
    }
    pub fn show_shutdown_review(&mut self, ctx: &egui::Context) -> Option<ShutdownDecision> {
        let generation = crate::ui_dialogs::application_exit_generation(ctx);
        if self
            .unsaved_shutdown
            .as_ref()
            .is_some_and(|permit| permit.generation != generation)
        {
            self.unsaved_shutdown = None;
        }
        let review = self
            .shutdown_review
            .as_mut()
            .filter(|review| review.active)?;
        let mut open = true;
        let mut decision = None;
        crate::ui_dialogs::Window::new("msg.c9b0bd770ac34691")
            .id(egui::Id::unique((
                "workspace-shutdown-review",
                self.shutdown_serial,
            )))
            .open(&mut open)
            .modal(true)
            .collapsible(false)
            .default_width(560.)
            .show(ctx, |ui| {
                ui.label(crate::i18n::text("msg.3c6d1885b48242b0"));
                ui.label(crate::i18n::text("msg.eebb317335f5f1c5"));
                crate::ui_widgets::error_notification(ui, &review.error);
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    let mut action_button =
                        |ui: &mut egui::Ui, action: &'static str, label: &str, value| {
                            let response = if value == ShutdownDecision::Stay {
                                crate::ui_widgets::primary_action(ui, label)
                            } else {
                                ui.add(egui::Button::new(label).wrap())
                            };
                            
                            #[cfg(not(all(test, windows)))]
                            let _ = action;
                            if response.clicked() {
                                decision = Some(value);
                            }
                        };
                    ui.vertical(|ui| {
                        crate::ui_widgets::right_actions(ui, |ui| {
                            action_button(
                                ui,
                                "stay",
                                crate::i18n::text("msg.3a5acd0245fe70cb"),
                                ShutdownDecision::Stay,
                            );
                            action_button(
                                ui,
                                "retry",
                                crate::i18n::text("msg.5189135a6110bd31"),
                                ShutdownDecision::Retry,
                            );
                        });
                        crate::ui_widgets::right_actions(ui, |ui| {
                            action_button(
                                ui,
                                "without-state",
                                crate::i18n::text("msg.3cdcbe9959f0bdcf"),
                                ShutdownDecision::CloseWithoutState,
                            );
                        });
                    });
                });
                if decision.is_none()
                    && !ui.input(|i| i.key_pressed(egui::Key::Escape))
                    && crate::ui_widgets::modal_enter_pressed(ui)
                {
                    decision = Some(ShutdownDecision::Stay);
                }
            });
        if !open {
            decision = Some(ShutdownDecision::Stay);
        }
        if let Some(value) = decision {
            self.resolve_shutdown_decision(value);
        }
        decision
    }
    fn resolve_shutdown_decision(&mut self, value: ShutdownDecision) {
        if let Some(review) = &mut self.shutdown_review {
            review.active = false;
        }
        self.unsaved_shutdown = None;
        if value == ShutdownDecision::Retry && self.corrupt_on_disk {
            let _ = self.recover_corrupt_snapshot();
        }
        if value != ShutdownDecision::CloseWithoutState {
            self.staged = None;
        }
    }

    #[allow(dead_code)]
    pub fn is_corrupt_on_disk(&self) -> bool {
        self.corrupt_on_disk
    }

    pub fn recover_corrupt_snapshot(&mut self) -> Result<Option<std::path::PathBuf>> {
        let (mut existing, _) = crate::storage::JsonSnapshot::load::<Snapshot>(FILE_NAME);
        let backup = existing.replace_with_backup(FILE_NAME, &Snapshot::default())?;
        self.corrupt_on_disk = false;
        self.saved = Some(Snapshot::default());
        self.error.clear();
        Ok(backup)
    }
    
    pub(crate) fn report_restoration(&mut self, failures: Vec<String>) {
        self.restoration_report = failures;
        if !self.restoration_report.is_empty() {
            self.visible = true;
        }
    }
    pub fn open() -> Self {
        enum OpenOutcome {
            Primary(File, Snapshot),
            PrimaryCorrupt(File, anyhow::Error),
            Secondary,
        }
        let result = (|| -> Result<OpenOutcome> {
            let path = crate::storage::path("workspace-tabs.lock")?;
            fs::create_dir_all(
                path.parent()
                    .context(crate::i18n::text("msg.1ec41c5840057756"))?,
            )?;
            let lock = crate::storage::retry_fs_sharing(|| {
                OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create(true)
                    .truncate(false)
                    .open(&path)
            })?;
            match fs2::FileExt::try_lock_exclusive(&lock) {
                Ok(()) => {}
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        || error.raw_os_error() == fs2::lock_contended_error().raw_os_error() =>
                {
                    return Ok(OpenOutcome::Secondary);
                }
                Err(error) => {
                    return Err(error).context(crate::i18n::text("msg.14a38628ff978435"));
                }
            }
            let loaded = (|| -> Result<Snapshot> {
                let mut snapshot: Snapshot = crate::storage::load(FILE_NAME)?;
                if snapshot.tabs.len() > LIMIT
                    || snapshot
                        .selected
                        .is_some_and(|index| index >= snapshot.tabs.len())
                {
                    bail!(crate::i18n::text("msg.4fa8d9befa0f7f1a"));
                }
                snapshot.split = normalize_split(snapshot.split, snapshot.tabs.len());
                Ok(snapshot)
            })();
            match loaded {
                Ok(snapshot) => Ok(OpenOutcome::Primary(lock, snapshot)),
                Err(error) => Ok(OpenOutcome::PrimaryCorrupt(lock, error)),
            }
        })();
        match result {
            Ok(OpenOutcome::Primary(lock, snapshot)) => Self {
                previous: (!snapshot.tabs.is_empty()).then(|| snapshot.clone()),
                saved: Some(snapshot),
                lock: Some(lock),
                ..Self::default()
            },
            Ok(OpenOutcome::PrimaryCorrupt(lock, error)) => Self {
                lock: Some(lock),
                corrupt_on_disk: true,
                error: crate::tr_format!("msg.4c97a643748bdba2", error = format!("{error:#}")),
                ..Self::default()
            },
            Ok(OpenOutcome::Secondary) => Self {
                secondary_instance: true,
                ..Self::default()
            },
            Err(error) => Self {
                error: crate::tr_format!("msg.4c97a643748bdba2", error = format!("{error:#}")),
                ..Self::default()
            },
        }
    }

    pub fn observe_open_tabs(&mut self, snapshot: Snapshot) {
        if self.shutdown_review.is_none() && self.unsaved_shutdown.is_none() {
            self.observe(snapshot, false);
        }
    }

    pub fn observe(&mut self, snapshot: Snapshot, flush: bool) {
        let snapshot = normalize(snapshot);
        self.track_shutdown_snapshot(&snapshot);
        if self
            .shutdown_review
            .as_ref()
            .is_some_and(|review| review.active)
            || self.unsaved_shutdown.is_some()
        {
            return;
        }
        if let Some(writer) = &mut self.writer {
            if let Some(result) = writer.poll(flush) {
                match result {
                    Ok(saved) => {
                        self.saved = Some(saved);
                        self.error.clear();
                    }
                    Err(error) => {
                        self.error = crate::tr_format!("msg.bb601b773dc18e93", error = error)
                    }
                }
            }
            if writer.dead {
                self.writer = None;
            }
        }
        if self.lock.is_none() || self.corrupt_on_disk {
            return;
        }
        if !self.observed_open_tabs {
            return;
        }
        if self.saved.as_ref() == Some(&snapshot) {
            self.staged = None;
            return;
        }
        let now = Instant::now();
        if self
            .staged
            .as_ref()
            .is_none_or(|(previous, _)| *previous != snapshot)
        {
            self.staged = Some((snapshot, now + Duration::from_millis(450)));
        }
        let Some((snapshot, after)) = &mut self.staged else {
            return;
        };
        if !flush && now < *after {
            return;
        }
        let next = snapshot.clone();
        if self.writer.is_none() {
            match SnapshotWriter::start() {
                Ok(writer) => self.writer = Some(writer),
                Err(error) => {
                    self.error = crate::tr_format!("msg.8bc64668cbc17702", error = error);
                    return;
                }
            }
        }
        let mut writer_dead = false;
        let Some(writer) = self.writer.as_mut() else {
            return;
        };
        if let Some(result) = writer.poll(flush) {
            match result {
                Ok(saved) => {
                    self.saved = Some(saved);
                    self.error.clear();
                }
                Err(error) => {
                    self.error = crate::tr_format!("msg.bb601b773dc18e93", error = error);
                }
            }
            writer_dead = writer.dead;
        }
        if writer_dead {
            self.writer = None;
            return;
        }
        if writer.pending {
            return;
        }
        if self.saved.as_ref() == Some(&next) {
            self.staged = None;
            return;
        }
        if writer.send.send(next).is_err() {
            self.writer = None;
            self.error = crate::i18n::text("msg.789f940e8946b422").into();
            return;
        }
        writer.pending = true;
        self.staged = None;
        if flush {
            if let Some(result) = writer.poll(true) {
                match result {
                    Ok(saved) => {
                        self.saved = Some(saved);
                        self.error.clear();
                    }
                    Err(error) => {
                        self.error = crate::tr_format!("msg.bb601b773dc18e93", error = error)
                    }
                }
                if writer.dead {
                    self.writer = None;
                }
            }
        }
    }

    #[allow(dead_code)]
    pub fn available(&self) -> bool {
        self.previous.is_some()
    }

    pub fn show(&mut self, ctx: &egui::Context, can_restore: bool) -> Option<Snapshot> {
        if !self.visible {
            return None;
        }
        let mut visible = self.visible;
        let mut restore = false;
        let mut discard = false;
        crate::ui_dialogs::Window::new("msg.4bcb2b9785b87cd1")
            .open(&mut visible)
            .owner_modal(self.previous.is_some())
            .default_width(480.0)
            .show(ctx, |ui| {
                if let Some(previous) = &self.previous {
                    ui.label(crate::i18n::text("msg.28a9c9959f07bef6"));
                    if let Some(split) = &previous.split {
                        ui.small(crate::tr_format!(
                            "msg.3021a1f3269c1e13",
                            split.layout.label()
                        ));
                    }
                    egui::ScrollArea::vertical()
                        .id_salt("workspace-tabs-preview")
                        .max_height(220.0)
                        .show(ui, |ui| {
                            for (index, tab) in previous.tabs.iter().enumerate() {
                                let label = match tab {
                                    Tab::Local(_) => {
                                        crate::i18n::text("msg.25e6167fd50c87a3").to_owned()
                                    }
                                    Tab::Ssh(profile) => format!(
                                        "{} · {}:{}",
                                        profile.name, profile.host, profile.port
                                    ),
                                    Tab::Port(profile) => profile.preview(),
                                    Tab::Launcher(profile) => profile.preview(),
                                };
                                if previous.selected == Some(index) {
                                    ui.strong(label);
                                } else {
                                    ui.label(label);
                                }
                            }
                        });
                    crate::ui_widgets::right_actions(ui, |ui| {
                        restore = ui
                            .add_enabled(
                                can_restore,
                                egui::Button::new(crate::i18n::text("msg.96833aaab7b78b58")),
                            )
                            .clicked();
                        discard = ui
                            .button(crate::i18n::text("msg.b62baa0cf2d69bee"))
                            .clicked();
                    });
                    if can_restore
                        && !restore
                        && !discard
                        && !ui.input(|i| i.key_pressed(egui::Key::Escape))
                        && crate::ui_widgets::modal_enter_pressed(ui)
                    {
                        restore = true;
                    }
                } else {
                    ui.label(crate::i18n::text("msg.18fc781d751512d7"));
                }
                if !self.restoration_report.is_empty() {
                    ui.separator();
                    ui.strong(crate::i18n::text("msg.f2e70a980dc2aecc"));
                    egui::ScrollArea::vertical()
                        .id_salt("workspace-restoration-report")
                        .max_height(180.0)
                        .show(ui, |ui| {
                            for message in &self.restoration_report {
                                ui.label(message);
                            }
                        });
                    if ui
                        .button(crate::i18n::text("msg.8ec2c58498ceb04e"))
                        .clicked()
                    {
                        ui.ctx().copy_text(self.restoration_report.join("\n"));
                    }
                }
                crate::ui_widgets::error_notification(ui, &self.error);
            });
        self.visible = visible;
        if restore {
            self.visible = false;
            self.previous.take()
        } else {
            if discard {
                if self.observed_open_tabs {
                    self.previous = None;
                } else {
                    self.previous = None;
                    let empty = Snapshot::default();
                    self.staged = None;
                    if self.writer.is_none() {
                        match SnapshotWriter::start() {
                            Ok(writer) => self.writer = Some(writer),
                            Err(error) => {
                                self.error =
                                    crate::tr_format!("msg.33fb02f02234e2d0", error = error);
                                return None;
                            }
                        }
                    }
                    if let Some(writer) = self.writer.as_mut() {
                        if writer.send.send(empty).is_ok() {
                            writer.pending = true;
                        } else {
                            self.writer = None;
                            self.error = crate::i18n::text("msg.789f940e8946b422").into();
                        }
                    }
                }
            }
            None
        }
    }
}


