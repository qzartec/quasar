use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;

const ACTIVE_FLAG_KEY: &str = "quasar-ui-automation-active";
const REGISTRY_KEY: &str = "quasar-ui-automation-registry";
const ACTION_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_PENDING_ACTIONS: usize = 64;
const MAX_OUTCOMES: usize = 256;
const MAX_NODES_PER_FRAME: usize = 2048;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiRole {
    Window,
    Panel,
    Toolbar,
    Button,
    IconButton,
    MenuButton,
    MenuItem,
    Tab,
    TabClose,
    TabPin,
    SplitSector,
    Checkbox,
    Radio,
    ComboBox,
    TextInput,
    SecretInput,
    List,
    ListItem,
    TreeItem,
    Terminal,
    ServerCard,
    Label,
    Modal,
    StatusBadge,
}

impl UiRole {
    fn as_str(self) -> &'static str {
        match self {
            Self::Window => "window",
            Self::Panel => "panel",
            Self::Toolbar => "toolbar",
            Self::Button => "button",
            Self::IconButton => "icon_button",
            Self::MenuButton => "menu_button",
            Self::MenuItem => "menu_item",
            Self::Tab => "tab",
            Self::TabClose => "tab_close",
            Self::TabPin => "tab_pin",
            Self::SplitSector => "split_sector",
            Self::Checkbox => "checkbox",
            Self::Radio => "radio",
            Self::ComboBox => "combo_box",
            Self::TextInput => "text_input",
            Self::SecretInput => "secret_input",
            Self::List => "list",
            Self::ListItem => "list_item",
            Self::TreeItem => "tree_item",
            Self::Terminal => "terminal",
            Self::ServerCard => "server_card",
            Self::Label => "label",
            Self::Modal => "modal",
            Self::StatusBadge => "status_badge",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiNodeSecurityClass {
    Public,
    MaskedSecret,
    ForbiddenVault,
    ProtectedModal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowSecurityClass {
    #[default]
    Normal,
    SecretVault,
    AuthChallenge,
    ProtectedConfirm,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct UiRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct UiNode {
    pub automation_id: String,
    pub viewport_key: String,
    pub role: UiRole,
    pub label: String,
    pub enabled: bool,
    pub selected: bool,
    pub focused: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    pub rect: UiRect,
    pub security_class: UiNodeSecurityClass,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PendingUiAction {
    Invoke {
        request_id: String,
        automation_id: String,
    },
    SetValue {
        request_id: String,
        automation_id: String,
        value: String,
    },
    Focus {
        request_id: String,
        automation_id: String,
    },
}

impl PendingUiAction {
    fn request_id(&self) -> &str {
        match self {
            Self::Invoke { request_id, .. }
            | Self::SetValue { request_id, .. }
            | Self::Focus { request_id, .. } => request_id,
        }
    }

    fn automation_id(&self) -> &str {
        match self {
            Self::Invoke { automation_id, .. }
            | Self::SetValue { automation_id, .. }
            | Self::Focus { automation_id, .. } => automation_id,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct UiActionOutcome {
    pub request_id: String,
    pub ok: bool,
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

struct ActiveFrame {
    viewport_key: String,
    window_security: WindowSecurityClass,
    nodes: Vec<UiNode>,
    ordinals: BTreeMap<String, usize>,
    secret_rects: Vec<egui::Rect>,
    frame_seq: u64,
    has_children: bool,
}

#[derive(Default)]
struct ViewportSnapshot {
    nodes: Vec<UiNode>,
    standalone_pass_nr: Option<u64>,
    standalone_ordinals: BTreeMap<String, usize>,
}

#[derive(Default)]
struct SecretRectBuffer {
    rects: Vec<egui::Rect>,
    standalone_pass_nr: Option<u64>,
}

struct QueuedAction {
    action: PendingUiAction,
    enqueued_at: Instant,
    enqueued_frame_seq: u64,
}

#[derive(Default)]
struct RegistryState {
    frame_seq: u64,
    frame_stacks: HashMap<egui::ViewportId, Vec<ActiveFrame>>,
    snapshots_by_key: BTreeMap<String, ViewportSnapshot>,
    secret_rects_by_viewport: HashMap<egui::ViewportId, SecretRectBuffer>,
    pending: Vec<QueuedAction>,
    outcomes: Vec<UiActionOutcome>,
}

impl RegistryState {
    fn push_outcome(&mut self, outcome: UiActionOutcome) {
        if self.outcomes.len() >= MAX_OUTCOMES {
            self.outcomes.remove(0);
        }
        self.outcomes.push(outcome);
    }

    fn current_window_security(&self, viewport_id: egui::ViewportId) -> WindowSecurityClass {
        self.frame_stacks
            .get(&viewport_id)
            .and_then(|stack| stack.last())
            .map(|frame| frame.window_security)
            .unwrap_or(WindowSecurityClass::Normal)
    }

    fn clear_on_deactivate(&mut self) {
        self.frame_stacks.clear();
        self.snapshots_by_key.clear();
        self.secret_rects_by_viewport.clear();
        let pending = std::mem::take(&mut self.pending);
        for item in pending {
            self.push_outcome(UiActionOutcome {
                request_id: item.action.request_id().to_owned(),
                ok: false,
                code: "disabled_by_user".to_owned(),
                message: None,
            });
        }
    }
}

#[derive(Clone, Default)]
struct RegistryHandle(Arc<Mutex<RegistryState>>);

fn collection_mode(ctx: &egui::Context) -> Option<bool> {
    ctx.data(|data| data.get_temp::<bool>(egui::Id::unique(ACTIVE_FLAG_KEY)))
}

fn should_collect(ctx: &egui::Context) -> bool {
    collection_mode(ctx).unwrap_or(cfg!(test))
}

fn get_registry_if_present(ctx: &egui::Context) -> Option<RegistryHandle> {
    ctx.data(|data| data.get_temp::<RegistryHandle>(egui::Id::unique(REGISTRY_KEY)))
}

fn get_or_init_registry(ctx: &egui::Context) -> RegistryHandle {
    if let Some(handle) = get_registry_if_present(ctx) {
        return handle;
    }
    let id = egui::Id::unique(REGISTRY_KEY);
    ctx.data_mut(|data| {
        if let Some(existing) = data.get_temp::<RegistryHandle>(id) {
            existing
        } else {
            let created = RegistryHandle::default();
            data.insert_temp(id, created.clone());
            created
        }
    })
}

fn promote_node_security(
    window_security: WindowSecurityClass,
    role: UiRole,
    node_security: UiNodeSecurityClass,
) -> UiNodeSecurityClass {
    let role_adjusted =
        if role == UiRole::SecretInput && node_security == UiNodeSecurityClass::Public {
            UiNodeSecurityClass::MaskedSecret
        } else {
            node_security
        };
    match window_security {
        WindowSecurityClass::Normal => role_adjusted,
        WindowSecurityClass::ProtectedConfirm => {
            if role_adjusted == UiNodeSecurityClass::Public {
                UiNodeSecurityClass::ProtectedModal
            } else {
                role_adjusted
            }
        }
        WindowSecurityClass::AuthChallenge => match role_adjusted {
            UiNodeSecurityClass::ForbiddenVault => UiNodeSecurityClass::ForbiddenVault,
            _ => UiNodeSecurityClass::MaskedSecret,
        },
        WindowSecurityClass::SecretVault => UiNodeSecurityClass::ForbiddenVault,
    }
}

fn denial_code(
    window_security: WindowSecurityClass,
    node_security: UiNodeSecurityClass,
) -> Option<&'static str> {
    match window_security {
        WindowSecurityClass::SecretVault | WindowSecurityClass::AuthChallenge => {
            return Some("secret_window_blocked");
        }
        WindowSecurityClass::ProtectedConfirm => {
            return Some("protected_modal_blocked");
        }
        WindowSecurityClass::Normal => {}
    }
    match node_security {
        UiNodeSecurityClass::Public => None,
        UiNodeSecurityClass::MaskedSecret | UiNodeSecurityClass::ForbiddenVault => {
            Some("secret_control_blocked")
        }
        UiNodeSecurityClass::ProtectedModal => Some("protected_modal_blocked"),
    }
}

fn is_valid_rect(rect: egui::Rect) -> bool {
    rect.is_finite() && rect.width() > 0.0 && rect.height() > 0.0
}

fn rect_to_ui_rect(rect: egui::Rect) -> UiRect {
    let finite = |value: f32| if value.is_finite() { value } else { 0.0 };
    UiRect {
        x: finite(rect.min.x),
        y: finite(rect.min.y),
        width: finite(rect.width()).max(0.0),
        height: finite(rect.height()).max(0.0),
    }
}

fn standalone_viewport_key(viewport_id: egui::ViewportId) -> &'static str {
    if viewport_id == egui::ViewportId::ROOT {
        "root"
    } else {
        "viewport"
    }
}

fn make_automation_id(
    viewport_key: &str,
    explicit_id: Option<&str>,
    i18n_key: Option<&str>,
    role: UiRole,
    ordinals: &mut BTreeMap<String, usize>,
) -> String {
    if let Some(raw) = explicit_id.map(str::trim).filter(|value| !value.is_empty()) {
        return raw.to_owned();
    }
    let stem = i18n_key
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| role.as_str());
    let ordinal = ordinals.entry(stem.to_owned()).or_insert(0);
    let current = *ordinal;
    *ordinal = ordinal.saturating_add(1);
    format!("{viewport_key}.{stem}.{current}")
}

pub fn set_collection_active(ctx: &egui::Context, active: bool) {
    ctx.data_mut(|data| {
        data.insert_temp(egui::Id::unique(ACTIVE_FLAG_KEY), active);
    });
    if active {
        let _ = get_or_init_registry(ctx);
    } else if let Some(handle) = get_registry_if_present(ctx) {
        let mut state = handle.0.lock().unwrap_or_else(|e| e.into_inner());
        state.clear_on_deactivate();
    }
}

pub fn is_collection_active(ctx: &egui::Context) -> bool {
    collection_mode(ctx).unwrap_or(false)
}

pub fn begin_frame(
    ctx: &egui::Context,
    viewport_key: &str,
    window_security: WindowSecurityClass,
) {
    if !should_collect(ctx) {
        return;
    }
    let viewport_id = ctx.viewport_id();
    let normalized_key = {
        let trimmed = viewport_key.trim();
        if trimmed.is_empty() {
            standalone_viewport_key(viewport_id).to_owned()
        } else {
            trimmed.to_owned()
        }
    };
    let handle = get_or_init_registry(ctx);
    let mut state = handle.0.lock().unwrap_or_else(|e| e.into_inner());
    let is_root = state
        .frame_stacks
        .get(&viewport_id)
        .map(Vec::is_empty)
        .unwrap_or(true);
    if is_root {
        state.frame_seq = state.frame_seq.saturating_add(1);
    } else if let Some(parent) = state
        .frame_stacks
        .get_mut(&viewport_id)
        .and_then(|stack| stack.last_mut())
    {
        parent.has_children = true;
    }
    let frame_seq = state.frame_seq;
    state
        .frame_stacks
        .entry(viewport_id)
        .or_default()
        .push(ActiveFrame {
            viewport_key: normalized_key,
            window_security,
            nodes: Vec::new(),
            ordinals: BTreeMap::new(),
            secret_rects: Vec::new(),
            frame_seq,
            has_children: false,
        });
}

pub fn end_frame(ctx: &egui::Context) {
    if !should_collect(ctx) {
        return;
    }
    let Some(handle) = get_registry_if_present(ctx) else {
        return;
    };
    let viewport_id = ctx.viewport_id();
    let now = Instant::now();
    let mut state = handle.0.lock().unwrap_or_else(|e| e.into_inner());
    let Some(finished) = state
        .frame_stacks
        .get_mut(&viewport_id)
        .and_then(Vec::pop)
    else {
        return;
    };
    let is_root_end = state
        .frame_stacks
        .get(&viewport_id)
        .map(Vec::is_empty)
        .unwrap_or(true);
    if is_root_end {
        state.frame_stacks.remove(&viewport_id);
        state.secret_rects_by_viewport.insert(
            viewport_id,
            SecretRectBuffer {
                rects: finished.secret_rects.clone(),
                standalone_pass_nr: None,
            },
        );
    } else if let Some(parent) = state
        .frame_stacks
        .get_mut(&viewport_id)
        .and_then(|stack| stack.last_mut())
    {
        parent.secret_rects.extend_from_slice(&finished.secret_rects);
    }

    let snapshot = ViewportSnapshot {
        nodes: finished.nodes,
        standalone_pass_nr: None,
        standalone_ordinals: BTreeMap::new(),
    };
    let viewport_key = finished.viewport_key;
    let key_prefix = format!("{viewport_key}.");
    let finished_window_security = finished.window_security;
    let finished_frame_seq = finished.frame_seq;
    let finished_has_children = finished.has_children;
    state
        .snapshots_by_key
        .insert(viewport_key.clone(), snapshot);
    let single_viewport = state.snapshots_by_key.len() == 1;

    let mut remaining = Vec::with_capacity(state.pending.len());
    let mut outcomes = Vec::new();
    let node_match_map: Option<BTreeMap<String, UiNodeSecurityClass>> = if state.pending.is_empty()
    {
        None
    } else {
        state.snapshots_by_key.get(&viewport_key).map(|snap| {
            snap.nodes
                .iter()
                .map(|node| (node.automation_id.clone(), node.security_class))
                .collect()
        })
    };

    for queued in std::mem::take(&mut state.pending) {
        if now.duration_since(queued.enqueued_at) >= ACTION_TIMEOUT {
            outcomes.push(UiActionOutcome {
                request_id: queued.action.request_id().to_owned(),
                ok: false,
                code: "timeout".to_owned(),
                message: None,
            });
            continue;
        }
        let target_id = queued.action.automation_id();
        if let Some(node_sec) = node_match_map
            .as_ref()
            .and_then(|map| map.get(target_id).copied())
        {
            if let Some(code) = denial_code(finished_window_security, node_sec) {
                outcomes.push(UiActionOutcome {
                    request_id: queued.action.request_id().to_owned(),
                    ok: false,
                    code: code.to_owned(),
                    message: None,
                });
                continue;
            }
            remaining.push(queued);
            continue;
        }
        let targets_this_viewport = target_id.starts_with(&key_prefix)
            || (is_root_end && single_viewport && !finished_has_children);
        if queued.enqueued_frame_seq < finished_frame_seq && targets_this_viewport {
            outcomes.push(UiActionOutcome {
                request_id: queued.action.request_id().to_owned(),
                ok: false,
                code: "not_found".to_owned(),
                message: None,
            });
        } else {
            remaining.push(queued);
        }
    }

    state.pending = remaining;
    for outcome in outcomes {
        state.push_outcome(outcome);
    }
}

#[allow(clippy::too_many_arguments)]
pub fn register_node(
    ctx: &egui::Context,
    explicit_id: Option<&str>,
    i18n_key: Option<&str>,
    role: UiRole,
    label: &str,
    response: &egui::Response,
    selected: bool,
    value: Option<&str>,
    security_class: UiNodeSecurityClass,
) -> String {
    if !should_collect(ctx) {
        return String::new();
    }
    let viewport_id = ctx.viewport_id();
    let pass_nr = ctx.cumulative_pass_nr();
    let enabled = response.enabled();
    let focused = response.has_focus();
    let rect = response.rect;
    let ui_rect = rect_to_ui_rect(rect);
    let handle = get_or_init_registry(ctx);
    let mut should_request_focus = false;
    let automation_id = {
        let mut state = handle.0.lock().unwrap_or_else(|e| e.into_inner());
        let (viewport_key, window_security, id) = if let Some(frame) = state
            .frame_stacks
            .get_mut(&viewport_id)
            .and_then(|stack| stack.last_mut())
        {
            let id = make_automation_id(
                &frame.viewport_key,
                explicit_id,
                i18n_key,
                role,
                &mut frame.ordinals,
            );
            (frame.viewport_key.clone(), frame.window_security, id)
        } else {
            let key = standalone_viewport_key(viewport_id).to_owned();
            let entry = state.snapshots_by_key.entry(key.clone()).or_default();
            if entry.standalone_pass_nr != Some(pass_nr) {
                entry.nodes.clear();
                entry.standalone_ordinals.clear();
                entry.standalone_pass_nr = Some(pass_nr);
            }
            let id = make_automation_id(
                &key,
                explicit_id,
                i18n_key,
                role,
                &mut entry.standalone_ordinals,
            );
            (key, WindowSecurityClass::Normal, id)
        };

        let effective_security = promote_node_security(window_security, role, security_class);
        let sanitized_value = if effective_security == UiNodeSecurityClass::Public {
            value.map(str::to_owned)
        } else {
            None
        };
        let node = UiNode {
            automation_id: id.clone(),
            viewport_key: viewport_key.clone(),
            role,
            label: label.to_owned(),
            enabled,
            selected,
            focused,
            value: sanitized_value,
            rect: ui_rect,
            security_class: effective_security,
        };

        let records_secret_rect = matches!(
            effective_security,
            UiNodeSecurityClass::MaskedSecret | UiNodeSecurityClass::ForbiddenVault
        ) && is_valid_rect(rect);

        if let Some(frame) = state
            .frame_stacks
            .get_mut(&viewport_id)
            .and_then(|stack| stack.last_mut())
        {
            if frame.nodes.len() < MAX_NODES_PER_FRAME {
                frame.nodes.push(node);
            }
            if records_secret_rect {
                frame.secret_rects.push(rect);
            }
        } else {
            if let Some(entry) = state.snapshots_by_key.get_mut(&viewport_key) {
                if entry.nodes.len() < MAX_NODES_PER_FRAME {
                    entry.nodes.push(node);
                }
            }
            if records_secret_rect {
                let buf = state
                    .secret_rects_by_viewport
                    .entry(viewport_id)
                    .or_default();
                if buf.standalone_pass_nr != Some(pass_nr) {
                    buf.rects.clear();
                    buf.standalone_pass_nr = Some(pass_nr);
                }
                buf.rects.push(rect);
            }
        }

        if let Some(pos) = state.pending.iter().position(|queued| {
            matches!(&queued.action, PendingUiAction::Focus { automation_id, .. } if automation_id == &id)
        }) {
            let queued = state.pending.remove(pos);
            let request_id = queued.action.request_id().to_owned();
            if let Some(code) = denial_code(window_security, effective_security) {
                state.push_outcome(UiActionOutcome {
                    request_id,
                    ok: false,
                    code: code.to_owned(),
                    message: None,
                });
            } else if !enabled {
                state.push_outcome(UiActionOutcome {
                    request_id,
                    ok: false,
                    code: "disabled".to_owned(),
                    message: Some("control is disabled".to_owned()),
                });
            } else {
                should_request_focus = true;
                state.push_outcome(UiActionOutcome {
                    request_id,
                    ok: true,
                    code: "ok".to_owned(),
                    message: None,
                });
            }
        }

        id
    };

    if should_request_focus {
        response.request_focus();
    }
    automation_id
}

pub fn register_secret_rect(
    ctx: &egui::Context,
    rect: egui::Rect,
    _role: UiRole,
    _explicit_id: Option<&str>,
) {
    if !should_collect(ctx) || !is_valid_rect(rect) {
        return;
    }
    let viewport_id = ctx.viewport_id();
    let pass_nr = ctx.cumulative_pass_nr();
    let handle = get_or_init_registry(ctx);
    let mut state = handle.0.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(frame) = state
        .frame_stacks
        .get_mut(&viewport_id)
        .and_then(|stack| stack.last_mut())
    {
        frame.secret_rects.push(rect);
    } else {
        let buf = state
            .secret_rects_by_viewport
            .entry(viewport_id)
            .or_default();
        if buf.standalone_pass_nr != Some(pass_nr) {
            buf.rects.clear();
            buf.standalone_pass_nr = Some(pass_nr);
        }
        buf.rects.push(rect);
    }
}

pub fn secret_rects_for_viewport(
    ctx: &egui::Context,
    viewport_id: egui::ViewportId,
) -> Vec<egui::Rect> {
    if !should_collect(ctx) {
        return Vec::new();
    }
    let Some(handle) = get_registry_if_present(ctx) else {
        return Vec::new();
    };
    let state = handle.0.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(stack) = state.frame_stacks.get(&viewport_id) {
        let mut active = Vec::new();
        for frame in stack {
            active.extend_from_slice(&frame.secret_rects);
        }
        if !active.is_empty() {
            return active;
        }
    }
    state
        .secret_rects_by_viewport
        .get(&viewport_id)
        .map(|buf| buf.rects.clone())
        .unwrap_or_default()
}

pub fn snapshot_nodes_for_viewport(
    ctx: &egui::Context,
    viewport_key: Option<&str>,
) -> Vec<UiNode> {
    if !should_collect(ctx) {
        return Vec::new();
    }
    let Some(handle) = get_registry_if_present(ctx) else {
        return Vec::new();
    };
    let state = handle.0.lock().unwrap_or_else(|e| e.into_inner());
    match viewport_key {
        Some(key) => state
            .snapshots_by_key
            .get(key)
            .map(|snap| snap.nodes.clone())
            .unwrap_or_default(),
        None => {
            let mut result = Vec::new();
            for snap in state.snapshots_by_key.values() {
                for node in &snap.nodes {
                    if result.len() >= MAX_NODES_PER_FRAME {
                        return result;
                    }
                    result.push(node.clone());
                }
            }
            result
        }
    }
}

pub fn enqueue_action(ctx: &egui::Context, action: PendingUiAction) -> Result<(), String> {
    if !should_collect(ctx) {
        return Err("ui automation collection is inactive".to_owned());
    }
    if action.request_id().trim().is_empty() {
        return Err("request_id must not be empty".to_owned());
    }
    if action.automation_id().trim().is_empty() {
        return Err("automation_id must not be empty".to_owned());
    }
    let handle = get_or_init_registry(ctx);
    {
        let mut state = handle.0.lock().unwrap_or_else(|e| e.into_inner());
        if state.pending.len() >= MAX_PENDING_ACTIONS {
            return Err("pending action queue is full".to_owned());
        }
        let enqueued_frame_seq = state.frame_seq;
        state.pending.push(QueuedAction {
            action,
            enqueued_at: Instant::now(),
            enqueued_frame_seq,
        });
    }
    ctx.request_repaint();
    Ok(())
}

pub fn take_invoke_for(
    ctx: &egui::Context,
    automation_id: &str,
    security_class: UiNodeSecurityClass,
    enabled: bool,
) -> bool {
    if !should_collect(ctx) {
        return false;
    }
    let Some(handle) = get_registry_if_present(ctx) else {
        return false;
    };
    let viewport_id = ctx.viewport_id();
    let mut state = handle.0.lock().unwrap_or_else(|e| e.into_inner());
    let Some(pos) = state.pending.iter().position(|queued| {
        matches!(&queued.action, PendingUiAction::Invoke { automation_id: target, .. } if target == automation_id)
    }) else {
        return false;
    };
    let queued = state.pending.remove(pos);
    let request_id = queued.action.request_id().to_owned();
    let window_security = state.current_window_security(viewport_id);
    if let Some(code) = denial_code(window_security, security_class) {
        state.push_outcome(UiActionOutcome {
            request_id,
            ok: false,
            code: code.to_owned(),
            message: None,
        });
        return false;
    }
    if !enabled {
        state.push_outcome(UiActionOutcome {
            request_id,
            ok: false,
            code: "disabled".to_owned(),
            message: Some("control is disabled".to_owned()),
        });
        return false;
    }
    state.push_outcome(UiActionOutcome {
        request_id,
        ok: true,
        code: "ok".to_owned(),
        message: None,
    });
    true
}

pub fn take_set_value_for(
    ctx: &egui::Context,
    automation_id: &str,
    security_class: UiNodeSecurityClass,
    enabled: bool,
) -> Option<String> {
    if !should_collect(ctx) {
        return None;
    }
    let Some(handle) = get_registry_if_present(ctx) else {
        return None;
    };
    let viewport_id = ctx.viewport_id();
    let mut state = handle.0.lock().unwrap_or_else(|e| e.into_inner());
    let Some(pos) = state.pending.iter().position(|queued| {
        matches!(&queued.action, PendingUiAction::SetValue { automation_id: target, .. } if target == automation_id)
    }) else {
        return None;
    };
    let queued = state.pending.remove(pos);
    let (request_id, value) = match queued.action {
        PendingUiAction::SetValue {
            request_id, value, ..
        } => (request_id, value),
        _ => return None,
    };
    let window_security = state.current_window_security(viewport_id);
    if let Some(code) = denial_code(window_security, security_class) {
        state.push_outcome(UiActionOutcome {
            request_id,
            ok: false,
            code: code.to_owned(),
            message: None,
        });
        return None;
    }
    if !enabled {
        state.push_outcome(UiActionOutcome {
            request_id,
            ok: false,
            code: "disabled".to_owned(),
            message: Some("control is disabled".to_owned()),
        });
        return None;
    }
    state.push_outcome(UiActionOutcome {
        request_id,
        ok: true,
        code: "ok".to_owned(),
        message: None,
    });
    Some(value)
}

pub fn drain_outcomes(ctx: &egui::Context) -> Vec<UiActionOutcome> {
    let Some(handle) = get_registry_if_present(ctx) else {
        return Vec::new();
    };
    let mut state = handle.0.lock().unwrap_or_else(|e| e.into_inner());
    std::mem::take(&mut state.outcomes)
}


