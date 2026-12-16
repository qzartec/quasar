#[path = "macros_editor.rs"]
mod editor;

#[path = "macros_sidebar.rs"]
mod sidebar;

use crate::storage;
use anyhow::{bail, Context, Result};

#[derive(Debug)]
struct MacroPhrase(&'static str);
impl std::fmt::Display for MacroPhrase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(crate::i18n::text(self.0))
    }
}
impl std::error::Error for MacroPhrase {}

#[derive(Debug)]
struct MacroSaveError(anyhow::Error);
impl std::fmt::Display for MacroSaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let error = &self.0;
        f.write_str(&crate::tr_format!("msg.b606b2513e3af1f0", error = error))
    }
}
impl std::error::Error for MacroSaveError {}
use eframe::egui;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

#[derive(Clone, PartialEq, Serialize, Deserialize)]
enum Action {
    Input(String),
    Wait(u64),
    Call(u64),
    Key {
        symbol: u32,
        down: bool,
    },
    Pointer {
        x: u16,
        y: u16,
        buttons: u8,
    },
    ScreenPointer {
        x: i32,
        y: i32,
        buttons: u8,
    },
    Text(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum RemoteProtocol {
    Vnc,
    Rdp,
}

impl RemoteProtocol {
    fn from_target(target: Target) -> Option<Self> {
        match target {
            Target::Vnc(_) => Some(Self::Vnc),
            Target::Rdp(_) => Some(Self::Rdp),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum Target {
    Terminal(u64),
    Vnc(u64),
    Rdp(u64),
    Window(u64),
    Desktop,
}

pub enum Step {
    Terminal(u64, Vec<u8>),
    Key(Target, u32, bool),
    Pointer(Target, u16, u16, u8),
    Text(Target, String),
    ScreenPointer(Target, i32, i32, u8),
}

impl Target {
    pub fn is_remote(self) -> bool {
        matches!(self, Self::Vnc(_) | Self::Rdp(_))
    }
    fn takes_remote(self) -> bool {
        matches!(
            self,
            Self::Vnc(_) | Self::Rdp(_) | Self::Window(_) | Self::Desktop
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RecordingTarget {
    Terminal,
    Remote,
    Window,
    Desktop,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Terminal,
    Remote,
    Window,
    Desktop,
}

#[derive(Clone, Serialize, Deserialize)]
struct Macro {
    id: u64,
    name: String,
    folder: String,
    actions: Vec<Action>,
    #[serde(default)]
    hotkey: Option<u8>,
    #[serde(default)]
    global: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    remote_protocol: Option<RemoteProtocol>,
}

const HOTKEYS: [egui::Key; 12] = [
    egui::Key::F1,
    egui::Key::F2,
    egui::Key::F3,
    egui::Key::F4,
    egui::Key::F5,
    egui::Key::F6,
    egui::Key::F7,
    egui::Key::F8,
    egui::Key::F9,
    egui::Key::F10,
    egui::Key::F11,
    egui::Key::F12,
];

fn hotkey_label(key: Option<u8>) -> String {
    key.filter(|key| (1..=12).contains(key))
        .map(|key| format!("Ctrl+Shift+F{key}"))
        .unwrap_or_else(|| crate::i18n::text("msg.ae6bef78e3c5ad94").into())
}

fn vk_label(symbol: u32) -> String {
    match symbol {
        0x08 => "Backspace".into(),
        0x09 => "Tab".into(),
        0x0d => "Enter".into(),
        0x10 | 0xa0 | 0xa1 => "Shift".into(),
        0x11 | 0xa2 | 0xa3 => "Ctrl".into(),
        0x12 | 0xa4 | 0xa5 => "Alt".into(),
        0x1b => "Esc".into(),
        0x20 => "Space".into(),
        0x21 => "Page Up".into(),
        0x22 => "Page Down".into(),
        0x23 => "End".into(),
        0x24 => "Home".into(),
        0x25 => "←".into(),
        0x26 => "↑".into(),
        0x27 => "→".into(),
        0x28 => "↓".into(),
        0x2d => "Insert".into(),
        0x2e => "Delete".into(),
        0x5b | 0x5c => "Win".into(),
        0x30..=0x39 | 0x41..=0x5a => format!("«{}»", char::from_u32(symbol).unwrap_or('?')),
        0x70..=0x87 => format!("F{}", symbol - 0x6f),
        _ => format!("VK 0x{symbol:02X}"),
    }
}

fn key_label(symbol: u32) -> String {
    match symbol {
        0xff08 => "Backspace".into(),
        0xff09 => "Tab".into(),
        0xff0d => "Enter".into(),
        0xff1b => "Esc".into(),
        0xffe1 => "Shift".into(),
        0xffe2 => "Shift".into(),
        0xffe3 => "Ctrl".into(),
        0xffe4 => "Ctrl".into(),
        0xffe9 => "Alt".into(),
        0xffea => "Alt".into(),
        0xff50 => "Home".into(),
        0xff57 => "End".into(),
        0xff55 => "Page Up".into(),
        0xff56 => "Page Down".into(),
        0xff51 => "←".into(),
        0xff52 => "↑".into(),
        0xff53 => "→".into(),
        0xff54 => "↓".into(),
        0xff63 => "Insert".into(),
        0xffff => "Delete".into(),
        0x20..=0x7e => format!("«{}»", char::from_u32(symbol).unwrap_or('?')),
        _ => format!("U+{symbol:04X}"),
    }
}

fn remote_action(action: &Action) -> bool {
    matches!(
        action,
        Action::Key { .. }
            | Action::Pointer { .. }
            | Action::ScreenPointer { .. }
            | Action::Text(_)
    )
}

fn target_allowed_by_policy(target: Target) -> bool {
    let policy = crate::enterprise_policy::current();
    match target {
        Target::Rdp(_) => policy.allow_rdp,
        Target::Vnc(_) => policy.allow_vnc,
        Target::Terminal(_) | Target::Window(_) | Target::Desktop => !policy.is_airgapped(),
    }
}

fn check_target(target: Target, actions: &VecDeque<Action>) -> Result<()> {
    if !target_allowed_by_policy(target) {
        bail!(MacroPhrase("msg.596ebff47c93b467"));
    }
    let terminal = actions
        .iter()
        .any(|action| matches!(action, Action::Input(_)));
    let remote = actions.iter().any(remote_action);
    match (target.takes_remote(), terminal, remote) {
        (false, _, true) => {
            bail!(MacroPhrase("msg.658e28996f8612fc"))
        }
        (true, true, _) => bail!(MacroPhrase("msg.e58275f61474c617")),
        _ => Ok(()),
    }
}

struct Playback {
    target: Target,
    actions: VecDeque<Action>,
    due: Instant,
    wait_hotkey_release_until: Option<Instant>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Startup {
    id: u64,
    digest: [u8; 32],
}

const MAX_FLATTEN_STEPS: usize = 100_000;
const MAX_FLATTEN_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone)]
struct PendingProdMacro {
    id: u64,
    binding: Option<Startup>,
    target: Target,
    macro_name: String,
    target_label: String,
}

pub struct Manager {
    pub visible: bool,
    sidebar: sidebar::State,
    library: Vec<Macro>,
    disk_snapshot: Option<Vec<u8>>,
    load_failed: bool,
    selected: Option<u64>,
    recording: Option<(Macro, Instant, Kind)>,
    pending_recording: Option<(Macro, Instant, Kind)>,
    recording_bytes: usize,
    recording_terminal_focus: Option<u64>,
    playback: Option<Playback>,
    prod_targets: std::collections::HashMap<Target, String>,
    pending_prod_run: Option<PendingProdMacro>,
    error: String,
    #[cfg_attr(not(test), allow(dead_code))]
    file: String,
    dirty: bool,
    full_backup: Option<Vec<Macro>>,
    editor: editor::State,
}

impl Drop for Manager {
    fn drop(&mut self) {
        self.clear_playback();
    }
}

impl Manager {
    pub fn new() -> Self {
        let loaded = (|| -> Result<(Vec<Macro>, Option<Vec<u8>>)> {
            match storage::read_profile_bytes(&storage::path("macros.json")?)? {
                Some(bytes) => Ok((serde_json::from_slice(&bytes)?, Some(bytes))),
                None => Ok((Vec::new(), None)),
            }
        })();
        let (library, disk_snapshot, error) = match loaded {
            Ok((items, bytes)) => (items, bytes, String::new()),
            Err(e) => (
                Vec::new(),
                None,
                crate::tr_format!("msg.b6bb59922740ed14", e = e),
            ),
        };
        let load_failed = !error.is_empty();
        Self {
            disk_snapshot,
            load_failed,
            visible: false,
            sidebar: Default::default(),
            library,
            selected: None,
            recording: None,
            pending_recording: None,
            recording_bytes: 0,
            recording_terminal_focus: None,
            playback: None,
            prod_targets: Default::default(),
            pending_prod_run: None,
            error,
            file: String::new(),
            dirty: false,
            full_backup: None,
            editor: Default::default(),
        }
    }

    fn next_id(&self) -> u64 {
        self.library
            .iter()
            .map(|m| m.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1)
    }

    fn append(&mut self, action: Action) {
        let Some((recording, previous, _)) = &mut self.recording else {
            return;
        };
        let now = Instant::now();
        let delay = now
            .duration_since(*previous)
            .as_millis()
            .min(u64::MAX as u128) as u64;
        let extra = 1 + usize::from(!recording.actions.is_empty() && delay > 0);
        let bytes = self.recording_bytes;
        let added = match &action {
            Action::Input(s) | Action::Text(s) => s.len(),
            _ => 32,
        };
        if recording.actions.len().saturating_add(extra) > 100_000
            || bytes.saturating_add(added).saturating_add(32) > 4 * 1024 * 1024
        {
            self.stop_recording(crate::i18n::text("msg.caedb767a65bfc49"));
            return;
        }
        if !recording.actions.is_empty() && delay > 0 {
            recording.actions.push(Action::Wait(delay));
        }
        recording.actions.push(action);
        self.recording_bytes =
            bytes
                .saturating_add(added)
                .saturating_add(if extra == 2 { 32 } else { 0 });
        *previous = now;
    }

    pub fn record(&mut self, bytes: &[u8]) {
        if bytes.is_empty()
            || !self
                .recording
                .as_ref()
                .is_some_and(|(_, _, kind)| *kind == Kind::Terminal)
        {
            return;
        }
        self.append(Action::Input(String::from_utf8_lossy(bytes).into_owned()));
    }

    pub fn record_key(&mut self, symbol: u32, down: bool) {
        if !self
            .recording
            .as_ref()
            .is_some_and(|(_, _, kind)| matches!(kind, Kind::Remote | Kind::Window | Kind::Desktop))
        {
            return;
        }
        self.append(Action::Key { symbol, down });
    }

    pub fn record_pointer(&mut self, x: u16, y: u16, buttons: u8) {
        if !self
            .recording
            .as_ref()
            .is_some_and(|(_, _, kind)| matches!(kind, Kind::Remote | Kind::Window | Kind::Desktop))
        {
            return;
        }
        self.append(Action::Pointer { x, y, buttons });
    }

    pub fn record_screen_pointer(&mut self, x: i32, y: i32, buttons: u8) {
        if self
            .recording
            .as_ref()
            .is_some_and(|(_, _, k)| matches!(k, Kind::Window | Kind::Desktop))
        {
            self.append(Action::ScreenPointer { x, y, buttons });
        }
    }

    pub fn record_text(&mut self, text: &str) {
        if !self
            .recording
            .as_ref()
            .is_some_and(|(_, _, kind)| matches!(kind, Kind::Remote | Kind::Window | Kind::Desktop))
        {
            return;
        }
        if text.is_empty() {
            return;
        }
        self.append(Action::Text(text.to_owned()));
    }

    pub fn recording_target(&self) -> Option<RecordingTarget> {
        self.recording.as_ref().map(|(_, _, kind)| match kind {
            Kind::Terminal => RecordingTarget::Terminal,
            Kind::Remote => RecordingTarget::Remote,
            Kind::Window => RecordingTarget::Window,
            Kind::Desktop => RecordingTarget::Desktop,
        })
    }

    fn begin_global(&mut self, name: &str, kind: Kind) {
        if crate::enterprise_policy::current().is_airgapped() {
            self.error = crate::i18n::text("msg.596ebff47c93b467").into();
            return;
        }
        if self.load_failed {
            self.error = crate::i18n::text("msg.78896e28e4115795").into();
            return;
        }
        let mut item = self.fresh(name);
        item.global = true;
        self.clear_playback();
        self.recording_bytes = 0;
        self.recording = Some((item, Instant::now(), kind));
    }

    pub fn start_window_recording(&mut self) {
        self.begin_global(crate::i18n::text("msg.05e48087f320f47b"), Kind::Window);
    }
    pub fn start_desktop_recording(&mut self) {
        self.begin_global(crate::i18n::text("msg.e3d2275f22bac14a"), Kind::Desktop);
    }

    
    pub fn is_recording(&self) -> bool {
        self.recording.is_some()
    }

    pub fn start_terminal_recording(&mut self) {
        if crate::enterprise_policy::current().is_airgapped() {
            self.error = crate::i18n::text("msg.596ebff47c93b467").into();
            return;
        }
        if self.load_failed {
            self.error = crate::i18n::text("msg.78896e28e4115795").into();
            return;
        }
        if !self.available_for_startup() {
            return;
        }
        self.recording_bytes = 0;
        self.recording = Some((
            self.fresh(crate::i18n::text("msg.75f4a500765ec819")),
            Instant::now(),
            Kind::Terminal,
        ));
    }

    pub fn finish_recording(&mut self) {
        if let Some((mut item, started, kind)) = self.recording.take() {
            if item.actions.is_empty() {
                self.error = crate::i18n::text("msg.a422a3efe1128c19").into();
                return;
            }
            item.id = self.next_id();
            let mut updated = self
                .full_backup
                .clone()
                .unwrap_or_else(|| self.library.clone());
            updated.push(item.clone());
            match self.save_library(&updated) {
                Ok(()) => {
                    let id = item.id;
                    if self.full_backup.is_some() {
                        self.full_backup = Some(updated);
                        self.library.push(item);
                    } else {
                        self.library = updated;
                    }
                    self.selected = Some(id);
                    self.dirty = false;
                    self.error.clear();
                }
                Err(error) => {
                    self.pending_recording = Some((item, started, kind));
                    self.sidebar.record_error(
                        &mut self.error,
                        anyhow::Error::new(MacroSaveError(error)),
                    );
                }
            }
        }
    }

    pub fn finish_recording_from_ui(&mut self, ctx: &egui::Context, rect: egui::Rect) {
        let scale = ctx.pixels_per_point();
        let origin = ctx
            .input(|i| i.viewport().inner_rect.map(|r| r.min.to_vec2()))
            .unwrap_or_default();
        let physical = rect.translate(origin) * scale;
        if let Some((item, _, kind)) = &mut self.recording {
            if matches!(kind, Kind::Window | Kind::Desktop) {
                loop {
                    match item.actions.last() {
                        Some(Action::Wait(_)) => {
                            item.actions.pop();
                        }
                        Some(Action::Pointer { x, y, .. })
                            if physical
                                .expand(3.)
                                .contains(egui::pos2(f32::from(*x), f32::from(*y))) =>
                        {
                            item.actions.pop();
                        }
                        Some(Action::ScreenPointer { x, y, .. })
                            if physical
                                .expand(3.)
                                .contains(egui::pos2(*x as f32, *y as f32)) =>
                        {
                            item.actions.pop();
                        }
                        _ => break,
                    }
                }
            }
        }
        if let Some(recording) = self.recording.take() {
            if recording.0.actions.is_empty() {
                self.error = crate::i18n::text("msg.a422a3efe1128c19").into();
            } else {
                self.pending_recording = Some(recording);
            }
            self.visible = true;
        }
    }

    pub fn fail_recording(&mut self, reason: String) {
        self.recording = None;
        self.error = reason;
    }

    pub fn take_surface_error(&mut self) -> Option<String> {
        if self.visible || self.sidebar.has_editor() || self.error.is_empty() {
            return None;
        }
        Some(std::mem::take(&mut self.error))
    }

    pub fn discard_pending_recording(&mut self) {
        self.pending_recording = None;
        self.error.clear();
    }

    pub(super) fn clear_playback(&mut self) {
        if let Some(playback) = self.playback.take() {
            if matches!(playback.target, Target::Desktop | Target::Window(_)) {
                crate::input_inject::release_all();
            }
        }
    }

    pub(crate) fn take_recording_terminal_focus(&mut self) -> Option<u64> {
        self.recording_terminal_focus.take()
    }

    fn recording_start_controls(
        &mut self,
        ui: &mut egui::Ui,
        terminal: Option<u64>,
        remote: Option<Target>,
    ) {
        use crate::ui_widgets::{icon_button, Icon};
        let idle =
            !self.load_failed && self.available_for_startup() && self.pending_recording.is_none();
        let airgapped = crate::enterprise_policy::current().is_airgapped();
        let response = icon_button(
            ui,
            Icon::Record,
            crate::i18n::text("msg.a746c856d916a65d"),
            false,
            idle && !airgapped && terminal.is_some(),
        );
        
        if response.clicked() {
            self.start_terminal_recording();
            self.recording_terminal_focus = terminal;
            self.error.clear();
            self.visible = false;
        }
        if icon_button(
            ui,
            Icon::Tabs,
            crate::i18n::text("msg.1d5d95067775ca80"),
            false,
            idle && !airgapped && crate::input_record::SUPPORTED,
        )
        .clicked()
        {
            self.start_window_recording();
        }
        if icon_button(
            ui,
            Icon::Connections,
            crate::i18n::text("msg.f183ba0bd9708f35"),
            false,
            idle && !airgapped && crate::input_record::SUPPORTED,
        )
        .clicked()
        {
            self.start_desktop_recording();
        }
        if icon_button(
            ui,
            Icon::Record,
            crate::i18n::text("msg.10d0b102e87f9ccb"),
            false,
            idle && remote.is_some_and(target_allowed_by_policy),
        )
        .clicked()
        {
            self.recording_bytes = 0;
            let mut item = self.fresh(crate::i18n::text("msg.6c4a1598951b63de"));
            item.remote_protocol = remote.and_then(RemoteProtocol::from_target);
            self.recording = Some((
                item,
                Instant::now(),
                Kind::Remote,
            ));
        }
    }

    pub fn recording_controls(&mut self, ui: &mut egui::Ui) {
        if self.pending_recording.is_some() {
            ui.horizontal(|ui| {
                ui.label(crate::i18n::text("msg.da5c0b0aad3dd160"));
                if crate::ui_widgets::save_button(
                    ui,
                    crate::i18n::text("msg.d547619e11d5c646"),
                    true,
                ) {
                    self.recording = self.pending_recording.take();
                    self.finish_recording();
                }
                if ui
                    .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                    .clicked()
                {
                    self.discard_pending_recording();
                }
            });
        }
        if let Some((item, _, kind)) = &self.recording {
            let message = match kind {
                Kind::Terminal => "msg.018c69582d350e97",
                Kind::Remote => "msg.910544f6dc421130",
                Kind::Window => "msg.de78ff6fed0f6a70",
                Kind::Desktop => "msg.a2a6e33aa8103dce",
            };
            ui.colored_label(
                egui::Color32::LIGHT_GREEN,
                crate::i18n::phrase(message, &[("count", item.actions.len().to_string())]),
            );
            let response = ui.button(crate::i18n::text("msg.84ab766663716efc"));
            
            if response.clicked() {
                self.finish_recording_from_ui(ui.ctx(), response.rect);
            }
        }
    }

    pub fn recording_remote(&self) -> bool {
        self.recording
            .as_ref()
            .is_some_and(|(_, _, kind)| matches!(kind, Kind::Remote))
    }

    pub(crate) fn recording_remote_for(&self, target: Target) -> bool {
        self.recording_remote() && self.recording.as_ref().is_some_and(|(item, _, _)| {
            item.remote_protocol == RemoteProtocol::from_target(target)
        })
    }

    pub fn stop_recording(&mut self, reason: &str) {
        if self.recording.is_some() {
            self.finish_recording();
            self.error = if self.error.is_empty() {
                crate::tr_format!("msg.235b497834d2075c", reason = reason)
            } else {
                format!("{reason}; {}", self.error)
            };
        } else {
            self.error = reason.to_owned();
        }
    }

    fn flatten_macro(&self, id: u64, target: Option<Target>) -> Result<VecDeque<Action>> {
        let mut actions = VecDeque::new();
        self.flatten(
            id,
            &mut Vec::new(),
            &mut actions,
            &mut MAX_FLATTEN_STEPS.clone(),
            &mut MAX_FLATTEN_BYTES.clone(),
            target,
            None,
        )?;
        Ok(actions)
    }

    #[allow(clippy::too_many_arguments)]
    fn flatten(
        &self,
        id: u64,
        stack: &mut Vec<u64>,
        result: &mut VecDeque<Action>,
        budget: &mut usize,
        byte_budget: &mut usize,
        target: Option<Target>,
        expected_global: Option<bool>,
    ) -> Result<()> {
        if stack.len() >= 32 || stack.contains(&id) {
            bail!(MacroPhrase("msg.9c9326371d41bd1d"));
        }
        let item = self
            .library
            .iter()
            .find(|m| m.id == id)
            .context(MacroPhrase("msg.65be1155caecc3aa"))?;
        if let Some(root_global) = expected_global {
            if item.global != root_global {
                bail!(MacroPhrase("msg.658e28996f8612fc"));
            }
        }
        if let (Some(target), Some(protocol)) = (target, item.remote_protocol) {
            if RemoteProtocol::from_target(target) != Some(protocol) {
                bail!(MacroPhrase("msg.658e28996f8612fc"));
            }
        }
        let next_expected_global = expected_global.unwrap_or(item.global);
        stack.push(id);
        for action in &item.actions {
            if *budget == 0 {
                bail!(MacroPhrase("msg.5164821930606a3a"));
            }
            *budget -= 1;
            match action {
                Action::Call(nested) => self.flatten(
                    *nested,
                    stack,
                    result,
                    budget,
                    byte_budget,
                    target,
                    Some(next_expected_global),
                )?,
                _ => {
                    let cost = match action {
                        Action::Input(text) | Action::Text(text) => text.len().max(1),
                        _ => 16,
                    };
                    if *byte_budget < cost {
                        bail!(MacroPhrase("msg.7d9bc7a710b9ab98"));
                    }
                    *byte_budget -= cost;
                    result.push_back(action.clone());
                }
            }
        }
        stack.pop();
        Ok(())
    }

    #[allow(dead_code)]
    pub(crate) fn set_prod_targets(
        &mut self,
        targets: impl IntoIterator<Item = (Target, String)>,
    ) {
        self.prod_targets.clear();
        self.prod_targets.extend(targets);
    }

    #[allow(dead_code)]
    pub(crate) fn has_pending_prod_confirmation(&self) -> bool {
        self.pending_prod_run.is_some()
    }

    #[allow(dead_code)]
    pub(crate) fn macro_name(&self, id: u64) -> Option<&str> {
        self.library
            .iter()
            .find(|item| item.id == id)
            .map(|item| item.name.as_str())
    }

    #[allow(dead_code)]
    pub(crate) fn startup_macro_name(&self, binding: Startup) -> Option<&str> {
        self.macro_name(binding.id)
    }

    #[allow(dead_code)]
    pub(crate) fn cancel_pending_prod_macro(&mut self) {
        self.pending_prod_run = None;
    }

    pub(crate) fn confirm_pending_prod_macro(&mut self) -> Result<()> {
        let Some(pending) = self.pending_prod_run.take() else {
            return Ok(());
        };
        match (pending.binding, pending.target) {
            (Some(binding), Target::Terminal(target)) => self.start_bound_unchecked(binding, target),
            _ => self.start_unchecked(pending.id, Some(pending.target)),
        }
    }

    fn start(&mut self, id: u64, target: Option<Target>) -> Result<()> {
        if !self.available_for_startup() {
            bail!(MacroPhrase("msg.7251e8f13b24452e"));
        }
        let target = target.context(MacroPhrase("msg.6d6d0e4f56d591eb"))?;
        let actions = self.flatten_macro(id, Some(target))?;
        check_target(target, &actions)?;
        if let Some(target_label) = self.prod_targets.get(&target) {
            let macro_name = self.macro_name(id).unwrap_or_default().to_owned();
            self.pending_prod_run = Some(PendingProdMacro {
                id,
                binding: None,
                target,
                macro_name,
                target_label: target_label.clone(),
            });
            return Ok(());
        }
        self.playback = Some(Playback {
            target,
            actions,
            due: Instant::now(),
            wait_hotkey_release_until: None,
        });
        Ok(())
    }

    fn start_unchecked(&mut self, id: u64, target: Option<Target>) -> Result<()> {
        if self.playback.is_some() || self.recording.is_some() {
            bail!(MacroPhrase("msg.7251e8f13b24452e"));
        }
        let target = target.context(MacroPhrase("msg.6d6d0e4f56d591eb"))?;
        let actions = self.flatten_macro(id, Some(target))?;
        check_target(target, &actions)?;
        self.playback = Some(Playback {
            target,
            actions,
            due: Instant::now(),
            wait_hotkey_release_until: None,
        });
        Ok(())
    }

    fn startup_actions(&self, id: u64) -> Result<(Startup, VecDeque<Action>)> {
        let actions = self.flatten_macro(id, None)?;
        let digest = Sha256::digest(serde_json::to_vec(&actions)?).into();
        Ok((Startup { id, digest }, actions))
    }

    pub fn start_bound(&mut self, binding: Startup, target: u64) -> Result<()> {
        if self.playback.is_some() || self.recording.is_some() || self.pending_prod_run.is_some() {
            bail!(MacroPhrase("msg.7251e8f13b24452e"));
        }
        let (current, actions) = self.startup_actions(binding.id)?;
        if current != binding {
            bail!(MacroPhrase("msg.ccb4843062aa2e3e"));
        }
        check_target(Target::Terminal(target), &actions)?;
        if let Some(target_label) = self.prod_targets.get(&Target::Terminal(target)) {
            let macro_name = self.macro_name(binding.id).unwrap_or_default().to_owned();
            self.pending_prod_run = Some(PendingProdMacro {
                id: binding.id,
                binding: Some(binding),
                target: Target::Terminal(target),
                macro_name,
                target_label: target_label.clone(),
            });
            return Ok(());
        }
        self.playback = Some(Playback {
            target: Target::Terminal(target),
            actions,
            due: Instant::now(),
            wait_hotkey_release_until: None,
        });
        Ok(())
    }

    fn start_bound_unchecked(&mut self, binding: Startup, target: u64) -> Result<()> {
        if self.playback.is_some() || self.recording.is_some() {
            bail!(MacroPhrase("msg.7251e8f13b24452e"));
        }
        let (current, actions) = self.startup_actions(binding.id)?;
        if current != binding {
            bail!(MacroPhrase("msg.ccb4843062aa2e3e"));
        }
        check_target(Target::Terminal(target), &actions)?;
        self.playback = Some(Playback {
            target: Target::Terminal(target),
            actions,
            due: Instant::now(),
            wait_hotkey_release_until: None,
        });
        Ok(())
    }

    pub fn has_remaining_steps(&self) -> bool {
        self.playback
            .as_ref()
            .is_some_and(|playback| !playback.actions.is_empty())
    }

    pub fn available_for_startup(&self) -> bool {
        self.playback.is_none() && self.recording.is_none() && self.pending_prod_run.is_none()
    }

    pub fn handle_hotkeys(
        &mut self,
        ctx: &egui::Context,
        terminal: Option<u64>,
        remote: Option<Target>,
    ) -> Result<()> {
        if crate::ui_dialogs::modal_is_open(ctx) {
            return Ok(());
        }
        let mut chosen = None;
        ctx.input_mut(|input| {
            input.events.retain(|event| {
                let egui::Event::Key {
                    key,
                    pressed: true,
                    repeat,
                    modifiers,
                    ..
                } = event
                else {
                    return true;
                };
                if !modifiers.ctrl || !modifiers.shift || modifiers.alt || modifiers.mac_cmd {
                    return true;
                }
                let Some(number) = HOTKEYS
                    .iter()
                    .position(|candidate| candidate == key)
                    .map(|index| index as u8 + 1)
                else {
                    return true;
                };
                if !self.library.iter().any(|item| item.hotkey == Some(number)) {
                    return true;
                }
                if !*repeat && chosen.is_none() {
                    chosen = Some(number);
                }
                false
            });
        });
        if let Some(number) = chosen {
            if !self.available_for_startup() {
                bail!(MacroPhrase("msg.ef537be4904aff56"));
            }
            let mut matches = self
                .library
                .iter()
                .filter(|item| item.hotkey == Some(number));
            let id = matches
                .next()
                .context(MacroPhrase("msg.36b068deb60cb36a"))?
                .id;
            if matches.next().is_some() {
                bail!(crate::tr_format!("msg.2b54ed58851b0ee0", number = number));
            }
            if self.has_modified_draft(id) {
                bail!(MacroPhrase("msg.f7cbe57ee5f53518"));
            }
            let target = self
                .target_for(id, terminal, remote)
                .context(MacroPhrase("msg.a090424072b7bae5"))?;
            self.start(id, Some(target))?;
            if matches!(target, Target::Desktop | Target::Window(_)) {
                if let Some(playback) = self.playback.as_mut() {
                    playback.wait_hotkey_release_until =
                        Some(Instant::now() + Duration::from_millis(1800));
                }
            }
        }
        Ok(())
    }

    fn target_for(&self, id: u64, terminal: Option<u64>, remote: Option<Target>) -> Option<Target> {
        let item = self.library.iter().find(|item| item.id == id)?;
        if item.global {
            return Some(Target::Desktop);
        }
        let actions = self.flatten_macro(id, None).ok()?;
        if actions.iter().any(remote_action) {
            remote.filter(|&target| {
                target.is_remote() && self.flatten_macro(id, Some(target)).is_ok()
            })
        } else {
            terminal.map(Target::Terminal)
        }
    }

    fn is_terminal_startup_eligible(&self, item: &Macro) -> bool {
        if item.global || item.remote_protocol.is_some() {
            return false;
        }
        let Ok(actions) = self.flatten_macro(item.id, None) else {
            return false;
        };
        check_target(Target::Terminal(0), &actions).is_ok()
    }

    pub fn startup_picker(&self, ui: &mut egui::Ui, binding: &mut Option<Startup>) -> Result<()> {
        let selected = binding.map(|item| item.id);
        let label = selected
            .and_then(|id| self.library.iter().find(|item| item.id == id))
            .map(|item| item.name.as_str())
            .unwrap_or(if selected.is_some() {
                crate::i18n::text("msg.36b068deb60cb36a")
            } else {
                crate::i18n::text("msg.b3405aef4b092ab7")
            });
        let mut chosen = None;
        egui::ComboBox::from_id_salt("ssh-startup-macro")
            .width(ui.available_width())
            .truncate()
            .selected_text(label)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(
                        selected.is_none(),
                        crate::i18n::text("msg.b3405aef4b092ab7"),
                    )
                    .clicked()
                {
                    chosen = Some(None);
                }
                for item in &self.library {
                    if !self.is_terminal_startup_eligible(item) {
                        continue;
                    }
                    let label = if item.folder.is_empty() {
                        item.name.clone()
                    } else {
                        format!("{} / {}", item.folder, item.name)
                    };
                    if ui
                        .selectable_label(selected == Some(item.id), label)
                        .clicked()
                    {
                        chosen = Some(Some(item.id));
                    }
                }
            });
        match chosen {
            Some(Some(id)) => {
                if self
                    .library
                    .iter()
                    .find(|item| item.id == id)
                    .is_some_and(|item| self.is_terminal_startup_eligible(item))
                {
                    *binding = Some(self.startup_actions(id)?.0);
                }
            }
            Some(None) => *binding = None,
            None => {}
        }
        Ok(())
    }

    pub fn cancel(&mut self, reason: String) {
        self.clear_playback();
        self.error = reason;
    }
    pub fn validate_target(&mut self, allowed: bool) {
        if !allowed {
            self.cancel(crate::i18n::text("msg.7a19a8ae56f479d4").into());
        }
    }
    pub fn dispatch_result(&mut self, sent: bool, error: &str) {
        if !sent {
            self.cancel(error.to_owned());
        }
    }
    

    pub fn target(&self) -> Option<Target> {
        self.playback.as_ref().map(|playback| playback.target)
    }

    pub fn tick(&mut self) -> Option<Step> {
        let now = Instant::now();
        let (target, action) = {
            let playback = self.playback.as_mut()?;
            if let Some(deadline) = playback.wait_hotkey_release_until {
                if now < deadline && crate::input_inject::any_modifier_physically_held() {
                    return None;
                }
                playback.wait_hotkey_release_until = None;
            }
            if now < playback.due {
                return None;
            }
            (playback.target, playback.actions.pop_front())
        };
        let Some(action) = action else {
            self.clear_playback();
            return None;
        };
        match action {
            Action::Input(text) => match target {
                Target::Terminal(id) => Some(Step::Terminal(id, text.into_bytes())),
                _ => {
                    self.stop(crate::i18n::text("msg.39e0d1dad944a61d"));
                    None
                }
            },
            Action::Key { symbol, down } => {
                if target.takes_remote() {
                    Some(Step::Key(target, symbol, down))
                } else {
                    self.stop(crate::i18n::text("msg.45e662c7979fed81"));
                    None
                }
            }
            Action::Pointer { x, y, buttons } => {
                if target.takes_remote() {
                    Some(Step::Pointer(target, x, y, buttons))
                } else {
                    self.stop(crate::i18n::text("msg.45e662c7979fed81"));
                    None
                }
            }
            Action::ScreenPointer { x, y, buttons } => {
                if matches!(target, Target::Window(_) | Target::Desktop) {
                    Some(Step::ScreenPointer(target, x, y, buttons))
                } else {
                    self.stop(crate::i18n::text("msg.f863cc5149db3e19"));
                    None
                }
            }
            Action::Text(text) => {
                if target.takes_remote() {
                    Some(Step::Text(target, text))
                } else {
                    self.stop(crate::i18n::text("msg.45e662c7979fed81"));
                    None
                }
            }
            Action::Wait(ms) => {
                let due = now.checked_add(Duration::from_millis(ms));
                match (due, self.playback.as_mut()) {
                    (Some(due), Some(playback)) => {
                        playback.due = due;
                        None
                    }
                    _ => {
                        self.stop(crate::i18n::text("msg.ead6cc483c9f772e"));
                        None
                    }
                }
            }
            Action::Call(_) => unreachable!("Nested calls are expanded before playback"),
        }
    }

    fn stop(&mut self, reason: &str) {
        self.clear_playback();
        self.error = reason.to_owned();
    }

    pub(crate) fn reload_external(&mut self) {
        if self.dirty || self.recording.is_some() || self.playback.is_some() {
            return;
        }
        let Ok(file) = storage::path("macros.json") else {
            return;
        };
        let Ok(actual) = storage::read_profile_bytes(&file) else {
            return;
        };
        if actual == self.disk_snapshot {
            return;
        }
        let parsed = match &actual {
            Some(bytes) => serde_json::from_slice::<Vec<Macro>>(bytes),
            None => Ok(Vec::new()),
        };
        if let Ok(library) = parsed {
            self.library = library;
            self.disk_snapshot = actual;
            self.load_failed = false;
            self.error.clear();
            if let Some(selected) = self.selected {
                if !self.library.iter().any(|item| item.id == selected) {
                    self.selected = None;
                }
            }
        }
    }

    fn save_library(&mut self, library: &[Macro]) -> Result<()> {
        if self.load_failed {
            bail!(MacroPhrase("msg.78896e28e4115795"));
        }
        let path = storage::path("macros.lock")?;
        std::fs::create_dir_all(path.parent().context(MacroPhrase("msg.f93799b782ae61f9"))?)?;
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        storage::lock_exclusive_with_timeout(&lock, Duration::from_secs(2))
            .context(MacroPhrase("msg.cb5ac62793970e69"))?;
        let file = storage::path("macros.json")?;
        let actual = storage::read_profile_bytes(&file)?;
        if actual != self.disk_snapshot {
            bail!(MacroPhrase("msg.243e6bd12a622d52"));
        }
        storage::save("macros.json", library)?;
        self.disk_snapshot = storage::read_profile_bytes(&file)?;
        Ok(())
    }

    fn persist(&mut self) {
        match self.save_library(&self.library.clone()) {
            Ok(()) => {
                self.error.clear();
                self.dirty = false;
                if self.full_backup.is_some() {
                    self.full_backup = Some(self.library.clone());
                }
            }
            Err(e) => {
                self.sidebar.record_error(&mut self.error, e);
                self.dirty = true;
            }
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    fn import(&mut self) -> Result<()> {
        if self.file.trim().is_empty() {
            bail!(MacroPhrase("msg.073f0445b63adb13"));
        }
        let bytes = std::fs::read(&self.file)?;
        let mut incoming: Macro =
            serde_json::from_slice(&bytes).context(MacroPhrase("msg.5b26bbcdd885d09f"))?;
        if incoming.actions.len() > 100_000 {
            bail!(MacroPhrase("msg.57a3019a36739a01"));
        }
        if incoming
            .actions
            .iter()
            .any(|a| matches!(a, Action::Call(_)))
        {
            bail!(MacroPhrase("msg.27c0d5355920451e"));
        }
        incoming.id = self.next_id();
        incoming.hotkey = None;
        self.selected = Some(incoming.id);
        self.library.push(incoming);
        self.persist();
        Ok(())
    }

    #[cfg_attr(not(test), allow(dead_code))]
    fn export(&self, id: u64) -> Result<()> {
        let mut item = self
            .library
            .iter()
            .find(|m| m.id == id)
            .context(MacroPhrase("msg.bf7be327600ac67c"))?
            .clone();
        let actions = self.flatten_macro(id, None)?;
        item.actions = actions.into();
        item.hotkey = None;
        let mut export = std::path::PathBuf::from(self.file.trim());
        if export.as_os_str().is_empty() {
            bail!(MacroPhrase("msg.073f0445b63adb13"));
        }
        if export.extension().is_none() {
            export.set_extension("mxtmacros");
        }
        let path = export.as_path();
        let directory = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."));
        let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
        use std::io::Write;
        temporary.write_all(&serde_json::to_vec_pretty(&item)?)?;
        temporary.as_file().sync_all()?;
        temporary.persist(path).map_err(|e| e.error)?;
        Ok(())
    }

    pub(crate) fn export_to_json(&self, id: u64) -> Result<String> {
        let mut item = self
            .library
            .iter()
            .find(|m| m.id == id)
            .context(MacroPhrase("msg.bf7be327600ac67c"))?
            .clone();
        let actions = self.flatten_macro(id, None)?;
        item.actions = actions.into();
        item.hotkey = None;
        Ok(serde_json::to_string_pretty(&item)?)
    }

    pub(crate) fn import_from_json(&mut self, json: &str) -> Result<usize> {
        let trimmed = json.trim();
        if trimmed.is_empty() || trimmed.len() > 4 * 1024 * 1024 || trimmed.contains('\0') {
            bail!(MacroPhrase("msg.0bde64041b4d4637"));
        }
        let mut incoming_list: Vec<Macro> = if let Ok(single) = serde_json::from_str::<Macro>(trimmed)
        {
            vec![single]
        } else if let Ok(many) = serde_json::from_str::<Vec<Macro>>(trimmed) {
            if many.is_empty() || many.len() > 1_000 {
                bail!(MacroPhrase("msg.0bde64041b4d4637"));
            }
            many
        } else {
            bail!(MacroPhrase("msg.0bde64041b4d4637"));
        };
        let mut total_actions = 0usize;
        for incoming in &mut incoming_list {
            if incoming.name.trim().is_empty() {
                incoming.name = crate::i18n::text("msg.29ae685bab4346fe").into();
            }
            total_actions = total_actions.saturating_add(incoming.actions.len());
            if incoming.actions.len() > 100_000 || total_actions > 100_000 {
                bail!(MacroPhrase("msg.57a3019a36739a01"));
            }
            if incoming
                .actions
                .iter()
                .any(|a| matches!(a, Action::Call(_)))
            {
                bail!(MacroPhrase("msg.27c0d5355920451e"));
            }
            if incoming.actions.iter().any(|a| match a {
                Action::Input(t) | Action::Text(t) => t.contains('\0'),
                _ => false,
            }) {
                bail!(MacroPhrase("msg.ecafe85de7863931"));
            }
            incoming.hotkey = None;
        }
        let count = incoming_list.len();
        let mut updated = self.library.clone();
        let mut next_id = self.next_id();
        let mut last_id = self.selected;
        for mut incoming in incoming_list {
            incoming.id = next_id;
            next_id = next_id.saturating_add(1);
            last_id = Some(incoming.id);
            updated.push(incoming);
        }
        self.sidebar_commit(updated)?;
        self.selected = last_id;
        Ok(count)
    }

    pub(crate) fn export_selected_to_clipboard(&self, ctx: &egui::Context) -> Result<()> {
        let id = self.selected.context(MacroPhrase("msg.bf7be327600ac67c"))?;
        let json = self.export_to_json(id)?;
        ctx.copy_text(json);
        Ok(())
    }

    pub(crate) fn import_from_clipboard(&mut self) -> Result<usize> {
        let text = read_clipboard_text().context(MacroPhrase("msg.b7ac90df32339164"))?;
        self.import_from_json(&text)
    }
}

#[cfg(windows)]
fn read_clipboard_text() -> Option<String> {
    use windows_sys::Win32::System::{
        DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard},
        Memory::{GlobalLock, GlobalSize, GlobalUnlock},
    };
    const CF_UNICODETEXT: u32 = 13;
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            unsafe {
                CloseClipboard();
            }
        }
    }
    if unsafe { OpenClipboard(std::ptr::null_mut()) } == 0 {
        return None;
    }
    let _guard = Guard;
    let handle = unsafe { GetClipboardData(CF_UNICODETEXT) };
    if handle.is_null() {
        return None;
    }
    let count = (unsafe { GlobalSize(handle) } / 2).min(2 * 1024 * 1024 + 1);
    let data = unsafe { GlobalLock(handle) }.cast::<u16>();
    if data.is_null() {
        return None;
    }
    let units = unsafe { std::slice::from_raw_parts(data, count) };
    let end = units.iter().position(|&unit| unit == 0).unwrap_or(units.len());
    let text = String::from_utf16(&units[..end]).ok();
    unsafe {
        GlobalUnlock(handle);
    }
    text
}

#[cfg(not(windows))]
fn read_clipboard_text() -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};

    fn run_read(program: &str, args: &[&str]) -> Option<String> {
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let stdout = child.stdout.take()?;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut buffer = Vec::new();
            let result = stdout
                .take((4 * 1024 * 1024 + 1) as u64)
                .read_to_end(&mut buffer)
                .map(|_| buffer);
            let _ = tx.send(result);
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
        };
        if !status.success() {
            return None;
        }
        let bytes = rx.recv_timeout(Duration::from_millis(500)).ok()?.ok()?;
        String::from_utf8(bytes).ok()
    }

    let has_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    let has_x11 = std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty());
    if has_wayland {
        if let Some(text) = run_read("wl-paste", &["--no-newline"]) {
            return Some(text);
        }
    }
    if has_x11 {
        if let Some(text) = run_read("xclip", &["-selection", "clipboard", "-out"]) {
            return Some(text);
        }
        if let Some(text) = run_read("xsel", &["--clipboard", "--output"]) {
            return Some(text);
        }
    }
    None
}

#[cfg_attr(not(test), allow(dead_code))]
impl Manager {

    pub fn show(&mut self, ctx: &egui::Context, terminal: Option<u64>, remote: Option<Target>) {
        self.show_prod_confirm_modal(ctx);
        self.sidebar_dialogs(ctx, terminal);
        self.full_editor(ctx, terminal, remote);
    }

    fn show_prod_confirm_modal(&mut self, ctx: &egui::Context) {
        let Some(pending) = self.pending_prod_run.clone() else {
            return;
        };
        let mut open = true;
        let mut confirm = false;
        let mut cancel = false;
        let mut escape = false;
        crate::ui_dialogs::Window::new("msg.60797fce4fdf5824")
            .id(egui::Id::new("macro-prod-run-confirm"))
            .collapsible(false)
            .modal(true)
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.ctx().input_mut(|input| {
                    input.events.retain(|event| {
                        !matches!(
                            event,
                            egui::Event::Key {
                                key: egui::Key::Enter,
                                ..
                            }
                        )
                    });
                });
                escape |= ui.ctx().input(|i| i.key_pressed(egui::Key::Escape));
                egui::Frame::none()
                    .fill(egui::Color32::from_rgb(86, 18, 18))
                    .stroke(egui::Stroke::new(
                        1.5_f32,
                        egui::Color32::from_rgb(220, 68, 68),
                    ))
                    .inner_margin(egui::Margin::symmetric(8.0_f32, 6.0_f32))
                    .rounding(egui::Rounding::same(4.0_f32))
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(format!("[PROD] {}", pending.target_label))
                                    .strong()
                                    .color(egui::Color32::from_rgb(255, 220, 220)),
                            )
                            .wrap(),
                        );
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(crate::i18n::text("msg.2d26db6f8b57eca4"))
                                    .color(egui::Color32::from_rgb(255, 220, 220)),
                            )
                            .wrap(),
                        );
                    });
                ui.add(
                    egui::Label::new(crate::tr_format!(
                        "msg.727fa47192da4ed2",
                        name = pending.macro_name,
                        title = pending.target_label
                    ))
                    .wrap(),
                );
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    cancel = ui
                        .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                        .clicked();
                    confirm = crate::ui_widgets::primary_action(
                        ui,
                        crate::i18n::text("msg.f363b98de730d47d"),
                    )
                    .clicked();
                });
            });
        if escape || ctx.input(|i| i.key_pressed(egui::Key::Escape)) || !open || cancel {
            self.pending_prod_run = None;
        } else if confirm {
            if let Err(error) = self.confirm_pending_prod_macro() {
                self.sidebar.record_error(&mut self.error, error);
            }
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    fn cancel_full_edits(&mut self) {
        if let Some(backup) = self.full_backup.take() {
            self.library = backup;
            self.dirty = false;
        }
        self.recording = None;
        self.visible = false;
        if !self
            .library
            .iter()
            .any(|item| Some(item.id) == self.selected)
        {
            self.selected = self.library.first().map(|item| item.id);
        }
    }

    fn fresh(&self, name: &str) -> Macro {
        Macro {
            id: self.next_id(),
            name: name.into(),
            folder: String::new(),
            actions: Vec::new(),
            hotkey: None,
            global: false,
            remote_protocol: None,
        }
    }
}

impl quasar_base::RemoteMacroRecorder for Manager {
    fn recording_remote(&self) -> bool {
        self.recording_remote()
    }

    fn stop_recording(&mut self, reason: &str) {
        self.stop_recording(reason);
    }

    fn record_key(&mut self, symbol: u32, down: bool) {
        self.record_key(symbol, down);
    }

    fn record_pointer(&mut self, x: u16, y: u16, buttons: u8) {
        self.record_pointer(x, y, buttons);
    }

    fn record_text(&mut self, text: &str) {
        self.record_text(text);
    }
}




