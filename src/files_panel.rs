use super::*;
use crate::sftp::Entry;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

#[path = "files_endpoints.rs"]
mod endpoints;
pub(super) use endpoints::Commander;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Side {
    Local,
    Remote,
}
impl Default for Side {
    fn default() -> Self {
        Self::Local
    }
}
#[derive(Default, Clone)]
pub(super) struct Selection {
    pub paths: BTreeSet<String>,
    anchor: Option<String>,
}
impl Selection {
    fn select_one(&mut self, path: &str) {
        self.paths.clear();
        self.paths.insert(path.into());
        self.anchor = Some(path.into());
    }
    fn click(&mut self, path: &str, ordered: &[String], modifiers: egui::Modifiers) {
        if modifiers.shift {
            if let Some((start, end)) = self
                .anchor
                .as_ref()
                .and_then(|anchor| ordered.iter().position(|item| item == anchor))
                .zip(ordered.iter().position(|item| item == path))
            {
                if !modifiers.command && !modifiers.ctrl {
                    self.paths.clear();
                }
                self.paths
                    .extend(ordered[start.min(end)..=start.max(end)].iter().cloned());
                return;
            }
        }
        if modifiers.command || modifiers.ctrl {
            if !self.paths.remove(path) {
                self.paths.insert(path.into());
            }
        } else {
            self.paths.clear();
            self.paths.insert(path.into());
        }
        self.anchor = Some(path.into());
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum SortColumn {
    #[default]
    Name,
    Type,
    Size,
    Modified,
}

#[derive(Default, Clone)]
pub(super) struct PathHistory {
    back: Vec<String>,
    forward: Vec<String>,
    current: Option<String>,
    navigating: bool,
}

impl PathHistory {
    pub(super) fn record(&mut self, path: &str) {
        if path.is_empty() {
            return;
        }
        if self.navigating {
            self.navigating = false;
            self.current = Some(path.to_owned());
            return;
        }
        if self.current.as_deref() == Some(path) {
            return;
        }
        if let Some(prev) = self.current.replace(path.to_owned()) {
            if self.back.last().map(String::as_str) != Some(prev.as_str()) {
                self.back.push(prev);
                if self.back.len() > 64 {
                    self.back.remove(0);
                }
            }
            self.forward.clear();
        }
    }

    pub(super) fn go_back(&mut self) -> Option<String> {
        let prev = self.back.pop()?;
        if let Some(cur) = self.current.replace(prev.clone()) {
            self.forward.push(cur);
        }
        self.navigating = true;
        Some(prev)
    }

    pub(super) fn go_forward(&mut self) -> Option<String> {
        let next = self.forward.pop()?;
        if let Some(cur) = self.current.replace(next.clone()) {
            self.back.push(cur);
        }
        self.navigating = true;
        Some(next)
    }
}

#[derive(Default, Clone)]
pub(super) struct View {
    pub selection: Selection,
    expanded: HashSet<String>,
    inline: Option<Create>,
    pub pending: HashSet<String>,
    pub address: String,
    last_root: String,
    type_ahead: TypeAhead,
    cursor: crate::ui_widgets::ListCursorState,
    pub(super) history: PathHistory,
    focus_address: bool,
    pub(super) local_mount_root: Option<PathBuf>,
    pub(super) mount_label: Option<String>,
    keyboard_ids: HashMap<egui::ViewportId, egui::Id>,
    context: String,
    pending_selection: Option<String>,
    scroll_to: Option<String>,
    scroll_seen: HashSet<egui::Id>,
    focus_list: bool,
    can_paste: bool,
    hardlink_supported: bool,
    pub(super) compare_diffs: Option<Arc<HashMap<String, CompareDiffKind>>>,
    pub(super) compare_hide_identical: bool,
    sort_column: SortColumn,
    sort_descending: bool,
    type_col_width: f32,
    size_col_width: f32,
    modified_col_width: f32,
}
#[derive(Default, Clone)]
struct TypeAhead {
    prefix: String,
    time: f64,
    scope: Option<egui::Id>,
}
impl TypeAhead {
    fn clear(&mut self) {
        self.prefix.clear();
        self.scope = None;
    }
    fn expire(&mut self, now: f64, scope: Option<egui::Id>) {
        if self.prefix.is_empty() {
            return;
        }
        let scope_mismatch = scope.is_some_and(|expected| self.scope != Some(expected));
        if scope_mismatch || now - self.time > 1.0 || now < self.time {
            self.clear();
        }
    }
    fn text(
        &mut self,
        text: &str,
        now: f64,
        scope: egui::Id,
        rows: &[(Entry, usize)],
        selected: Option<&str>,
    ) -> Option<String> {
        let text: String = text
            .chars()
            .filter(|c| !c.is_control())
            .take(256)
            .collect::<String>()
            .to_lowercase();
        if text.is_empty() {
            return None;
        }
        self.expire(now, Some(scope));
        self.scope = Some(scope);
        self.time = now;
        let cycle = self.prefix.chars().count() == 1 && self.prefix == text;
        if !cycle {
            let remaining = 256usize.saturating_sub(self.prefix.chars().count());
            self.prefix.extend(text.chars().take(remaining));
        }
        self.find(rows, selected, cycle)
    }
    fn find(&self, rows: &[(Entry, usize)], selected: Option<&str>, cycle: bool) -> Option<String> {
        if self.prefix.is_empty() || rows.len() <= 1 {
            return None;
        }
        let entries = &rows[1..];
        let current = entries
            .iter()
            .position(|row| Some(row.0.path.as_str()) == selected);
        let start = current.map(|index| index + usize::from(cycle)).unwrap_or(0);
        (0..entries.len())
            .map(|offset| &entries[(start + offset) % entries.len()].0)
            .find(|entry| entry.name.to_lowercase().starts_with(&self.prefix))
            .map(|entry| entry.path.clone())
    }
}

fn text_edit_focused(ctx: &egui::Context) -> bool {
    ctx.memory(|memory| memory.focused())
        .is_some_and(|id| egui::TextEdit::load_state(ctx, id).is_some())
}

fn modifiers_match_exact(actual: egui::Modifiers, expected: egui::Modifiers) -> bool {
    let actual_cmd = actual.command || actual.ctrl || actual.mac_cmd;
    let expected_cmd = expected.command || expected.ctrl || expected.mac_cmd;
    actual.alt == expected.alt
        && actual.shift == expected.shift
        && actual_cmd == expected_cmd
}

fn consume_exact_key(ui: &egui::Ui, expected: egui::Modifiers, key: egui::Key) -> bool {
    ui.input_mut(|input| {
        if let Some(pos) = input.events.iter().position(|event| {
            matches!(
                event,
                egui::Event::Key {
                    key: ev_key,
                    pressed: true,
                    modifiers,
                    ..
                } if *ev_key == key && modifiers_match_exact(*modifiers, expected)
            )
        }) {
            input.events.remove(pos);
            true
        } else {
            false
        }
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClipboardShortcut {
    CopyPath,
    CopyFiles,
    CutFiles,
    PasteFiles,
}

fn consume_clipboard_shortcut(
    ui: &egui::Ui,
    has_selection: bool,
    can_paste: bool,
) -> Option<ClipboardShortcut> {
    if text_edit_focused(ui.ctx()) || egui::Popup::is_any_open(ui.ctx()) {
        return None;
    }
    ui.input_mut(|input| {
        let frame_shift = input.modifiers.shift;
        let frame_alt = input.modifiers.alt;
        if !frame_alt {
            if let Some(pos) = input
                .events
                .iter()
                .position(|event| matches!(event, egui::Event::Copy))
            {
                if frame_shift {
                    input.events.remove(pos);
                    return Some(ClipboardShortcut::CopyPath);
                }
                if has_selection {
                    input.events.remove(pos);
                    return Some(ClipboardShortcut::CopyFiles);
                }
            }
            if has_selection {
                if let Some(pos) = input
                    .events
                    .iter()
                    .position(|event| matches!(event, egui::Event::Cut))
                {
                    input.events.remove(pos);
                    return Some(ClipboardShortcut::CutFiles);
                }
            }
            if can_paste {
                if let Some(pos) = input
                    .events
                    .iter()
                    .position(|event| matches!(event, egui::Event::Paste(_)))
                {
                    input.events.remove(pos);
                    return Some(ClipboardShortcut::PasteFiles);
                }
            }
        }
        if let Some(pos) = input.events.iter().position(|event| {
            matches!(
                event,
                egui::Event::Key {
                    key: egui::Key::C,
                    pressed: true,
                    modifiers,
                    ..
                } if modifiers_match_exact(
                    *modifiers,
                    egui::Modifiers::COMMAND | egui::Modifiers::SHIFT
                )
            )
        }) {
            input.events.remove(pos);
            return Some(ClipboardShortcut::CopyPath);
        }
        if has_selection {
            if let Some(pos) = input.events.iter().position(|event| {
                matches!(
                    event,
                    egui::Event::Key {
                        key: egui::Key::C,
                        pressed: true,
                        modifiers,
                        ..
                    } if modifiers_match_exact(*modifiers, egui::Modifiers::COMMAND)
                )
            }) {
                input.events.remove(pos);
                return Some(ClipboardShortcut::CopyFiles);
            }
            if let Some(pos) = input.events.iter().position(|event| {
                matches!(
                    event,
                    egui::Event::Key {
                        key: egui::Key::X,
                        pressed: true,
                        modifiers,
                        ..
                    } if modifiers_match_exact(*modifiers, egui::Modifiers::COMMAND)
                )
            }) {
                input.events.remove(pos);
                return Some(ClipboardShortcut::CutFiles);
            }
        }
        if can_paste {
            if let Some(pos) = input.events.iter().position(|event| {
                matches!(
                    event,
                    egui::Event::Key {
                        key: egui::Key::V,
                        pressed: true,
                        modifiers,
                        ..
                    } if modifiers_match_exact(*modifiers, egui::Modifiers::COMMAND)
                )
            }) {
                input.events.remove(pos);
                return Some(ClipboardShortcut::PasteFiles);
            }
        }
        None
    })
}
impl View {
    fn has_keyboard_focus(&self, ctx: &egui::Context) -> bool {
        self.keyboard_ids
            .get(&ctx.viewport_id())
            .is_some_and(|id| ctx.memory(|memory| memory.has_focus(*id)))
    }
    fn bind(&mut self, context: String) {
        if !self.context.is_empty() && self.context != context {
            self.type_ahead = Default::default();
            self.pending_selection = None;
            self.scroll_to = None;
            self.scroll_seen.clear();
            self.selection = Default::default();
        }
        self.context = context;
    }
    fn created(&mut self, path: String, side: Side, root: &str) {
        let mut directory = parent(side, &path);
        for _ in 0..64 {
            self.expanded.insert(directory.clone());
            if directory == root {
                break;
            }
            let next = parent(side, &directory);
            if next == directory {
                break;
            }
            directory = next;
        }
        self.pending_selection = Some(path);
        self.type_ahead = Default::default();
    }
    fn reveal_selection(&mut self, path: String) {
        self.scroll_to = Some(path);
        self.scroll_seen.clear();
    }
}
fn type_ahead_input(ui: &egui::Ui, view: &mut View, rows: &[(Entry, usize)], focus: egui::Id) {
    let now = ui.input(|input| input.time);
    view.type_ahead.expire(now, Some(focus));
    if view.inline.is_some()
        || !ui.is_enabled()
        || text_edit_focused(ui.ctx())
        || egui::Popup::is_any_open(ui.ctx())
        || ui.input(|input| input.viewport().focused == Some(false))
    {
        view.type_ahead.clear();
        return;
    }
    if !view.type_ahead.prefix.is_empty()
        && view.type_ahead.scope == Some(focus)
        && consume_exact_key(ui, egui::Modifiers::NONE, egui::Key::Escape)
    {
        view.type_ahead.clear();
        ui.memory_mut(|memory| memory.request_focus(focus));
        return;
    }
    if !ui.memory(|memory| memory.has_focus(focus)) {
        view.type_ahead.clear();
        return;
    }
    ui.input_mut(|input| {
        let modifiers = input.modifiers;
        if modifiers.mac_cmd
            || (modifiers.ctrl && !modifiers.alt)
            || (modifiers.alt && !modifiers.ctrl)
        {
            return;
        }
        let now = input.time;
        input.events.retain(|event| {
            let found = match event {
                egui::Event::Text(text) | egui::Event::Ime(egui::ImeEvent::Commit(text)) => {
                    if text.chars().all(char::is_control) {
                        return true;
                    }
                    view.type_ahead
                        .text(text, now, focus, rows, view.selection.anchor.as_deref())
                }
                egui::Event::Key {
                    key: egui::Key::Backspace,
                    pressed: true,
                    modifiers,
                    ..
                } if modifiers_match_exact(*modifiers, egui::Modifiers::NONE)
                    && !view.type_ahead.prefix.is_empty() =>
                {
                    view.type_ahead.prefix.pop();
                    if view.type_ahead.prefix.is_empty() {
                        view.type_ahead.clear();
                        None
                    } else {
                        view.type_ahead.time = now;
                        view.type_ahead
                            .find(rows, view.selection.anchor.as_deref(), false)
                    }
                }
                _ => return true,
            };
            if let Some(path) = found {
                view.selection.select_one(&path);
                view.reveal_selection(path);
            }
            false
        });
    });
}
#[derive(Clone)]
struct Create {
    parent: String,
    after: String,
    text: String,
    focus: bool,
    file: bool,
}
pub(super) struct RemoteCreate {
    id: u64,
    path: String,
    root: String,
    endpoint: String,
}
struct LocalCreate {
    receive: mpsc::Receiver<std::result::Result<PathBuf, String>>,
    root: String,
    file: bool,
}
#[derive(Clone)]
struct Drag {
    side: Side,
    endpoint: String,
    items: Vec<Entry>,
    point: Option<egui::Pos2>,
    external: bool,
}
struct Zone {
    side: Side,
    path: String,
    rect: egui::Rect,
    endpoint: String,
    viewport: egui::ViewportId,
    ready: bool,
}
struct NativeExport {
    jobs: Vec<u64>,
    paths: Vec<PathBuf>,
    temporary: Option<tempfile::TempDir>,
    pending: VecDeque<(Operation, String)>,
    failed: bool,
    endpoint: String,
    ready: Option<mpsc::Sender<native_drag::PreparedFiles>>,
    result: mpsc::Receiver<Result<()>>,
    completed: bool,
    prepare_requested: Arc<AtomicBool>,
    wayland_outcome: Option<mpsc::Receiver<native_drag::WaylandOutcome>>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Edit,
    OpenExternal,
    CreateHardlink,
    Rename,
    Delete,
    Compress,
    Extract,
    Permissions,
    Transfer,
    Move,
    Import,
    Export,
    ClipboardCopy,
    ClipboardCut,
    ClipboardPaste,
}

const PHRASE_OPEN_TERMINAL_HERE: &str = "msg.85673ba73d2ecd4d";
const PHRASE_OPEN_EXTERNAL_EDITOR: &str = "msg.6b0c922b5f64cbce";
const PHRASE_CREATE_HARDLINK: &str = "msg.8f30d43c30efc392";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PanelToolbarCommand {
    Up,
    Refresh,
    Search,
    NewFolder,
    NewFile,
    Edit,
    Transfer,
    Move,
    Import,
    Export,
    Rename,
    Delete,
    Compress,
    Extract,
    Permissions,
    SelectAll,
    Compare,
    AuditDisk,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PanelCommandTarget {
    panel_label: String,
    path: String,
}

#[derive(Clone, Debug)]
struct PanelCommandSpec {
    command: PanelToolbarCommand,
    icon: Icon,
    tooltip: String,
    enabled: bool,
    separator_before: bool,
}

fn paint_toolbar_group_separator(ui: &mut egui::Ui) {
    if ui.cursor().left() <= ui.max_rect().left() + 2.0 {
        return;
    }
    let height = (crate::ui_widgets::CONTROL - 8.0).max(16.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(5.0, height), egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        let x = rect.center().x;
        let color = ui
            .visuals()
            .widgets
            .noninteractive
            .bg_stroke
            .color
            .gamma_multiply(0.65);
        ui.painter().line_segment(
            [
                egui::pos2(x, rect.top() + 2.0),
                egui::pos2(x, rect.bottom() - 2.0),
            ],
            egui::Stroke::new(1.0, color),
        );
    }
}

struct PanelCommandContext<'a> {
    side: Side,
    sidebar: bool,
    connected: bool,
    has_parent: bool,
    selected: &'a [Entry],
    other_panel_available: bool,
    extended_operations: bool,
    external_mode: bool,
    external_target: bool,
    audit_enabled: bool,
    destination: Option<PanelCommandTarget>,
}

impl PanelCommandContext<'_> {
    fn any_selected(&self) -> bool {
        !self.selected.is_empty()
    }

    fn single_selected(&self) -> bool {
        self.selected.len() == 1
    }

    fn single_regular(&self) -> bool {
        self.selected.len() == 1 && self.selected[0].regular
    }

    fn all_archives(&self) -> bool {
        !self.selected.is_empty()
            && self
                .selected
                .iter()
                .all(|entry| entry.regular && archive_file(&entry.name))
    }

    fn command_enabled(&self, command: PanelToolbarCommand) -> bool {
        match command {
            PanelToolbarCommand::Up => self.connected && self.has_parent,
            PanelToolbarCommand::Refresh => self.connected,
            PanelToolbarCommand::Search => self.connected,
            PanelToolbarCommand::NewFolder => self.connected,
            PanelToolbarCommand::NewFile => self.connected && self.extended_operations,
            PanelToolbarCommand::Edit => self.connected && self.single_regular(),
            PanelToolbarCommand::Transfer | PanelToolbarCommand::Move => {
                !self.sidebar && self.other_panel_available && self.any_selected()
            }
            PanelToolbarCommand::Import => self.sidebar && self.connected,
            PanelToolbarCommand::Export => self.sidebar && self.connected && self.any_selected(),
            PanelToolbarCommand::Rename => self.connected && self.single_selected(),
            PanelToolbarCommand::Delete => self.connected && self.any_selected(),
            PanelToolbarCommand::Compress => {
                self.connected && self.extended_operations && self.any_selected()
            }
            PanelToolbarCommand::Extract => {
                self.connected && self.extended_operations && self.all_archives()
            }
            PanelToolbarCommand::Permissions => {
                self.connected && self.extended_operations && self.any_selected()
            }
            PanelToolbarCommand::SelectAll => !self.sidebar && self.connected,
            PanelToolbarCommand::Compare => {
                !self.sidebar && self.external_mode && self.connected && self.external_target
            }
            PanelToolbarCommand::AuditDisk => self.audit_enabled,
        }
    }

    fn move_icon(&self) -> Icon {
        if self.external_mode {
            Icon::Transfer
        } else if self.side == Side::Local {
            Icon::ArrowRight
        } else {
            Icon::ArrowLeft
        }
    }

    fn transfer_tooltip(&self) -> String {
        if let Some(dest) = &self.destination {
            crate::tr_format!(
                "msg.b8855c95e761f017",
                panel = dest.panel_label.as_str(),
                path = dest.path.as_str()
            )
        } else {
            crate::i18n::text("msg.67e704f65cbd1e0a").to_owned()
        }
    }

    fn move_tooltip(&self) -> String {
        if let Some(dest) = &self.destination {
            crate::tr_format!(
                "msg.f10f0ba6baaafea8",
                panel = dest.panel_label.as_str(),
                path = dest.path.as_str()
            )
        } else {
            crate::i18n::text("msg.1ecee06dceb0039d").to_owned()
        }
    }

    fn toolbar_specs(&self) -> Vec<PanelCommandSpec> {
        let mut specs = Vec::with_capacity(16);
        let mut push =
            |command: PanelToolbarCommand, icon: Icon, tooltip: String, separator_before: bool| {
                specs.push(PanelCommandSpec {
                    command,
                    icon,
                    tooltip,
                    enabled: self.command_enabled(command),
                    separator_before,
                });
            };
        if self.sidebar {
            push(
                PanelToolbarCommand::Up,
                Icon::Up,
                crate::ui_widgets::tooltip_with_shortcut(
                    crate::i18n::text("msg.1a1f22d264470370"),
                    "Backspace / Alt+Up",
                ),
                false,
            );
            push(
                PanelToolbarCommand::Refresh,
                Icon::Refresh,
                crate::ui_widgets::tooltip_with_shortcut(
                    crate::i18n::text("msg.603e460bf59cac0f"),
                    "F5",
                ),
                false,
            );
            push(
                PanelToolbarCommand::Search,
                Icon::Search,
                crate::ui_widgets::tooltip_with_shortcut(
                    crate::i18n::text("msg.d665c8fabc160c7f"),
                    "Ctrl+F",
                ),
                false,
            );
            push(
                PanelToolbarCommand::NewFolder,
                Icon::NewFolder,
                crate::ui_widgets::tooltip_with_shortcut(
                    crate::i18n::text("msg.fcead30f269d035a"),
                    "Ctrl+Shift+N",
                ),
                true,
            );
            push(
                PanelToolbarCommand::NewFile,
                Icon::File,
                crate::i18n::text("msg.590f13962f91d170").to_owned(),
                false,
            );
            push(
                PanelToolbarCommand::Import,
                Icon::Upload,
                crate::i18n::text("msg.9ad00ed07130dbfe").to_owned(),
                true,
            );
            push(
                PanelToolbarCommand::Export,
                Icon::Download,
                crate::i18n::text("msg.5fada1cf782d881c").to_owned(),
                false,
            );
            push(
                PanelToolbarCommand::Edit,
                Icon::TextEditor,
                crate::ui_widgets::tooltip_with_shortcut(
                    crate::i18n::text("msg.59792556fd068248"),
                    "Enter / F4",
                ),
                true,
            );
            push(
                PanelToolbarCommand::Rename,
                Icon::Rename,
                crate::ui_widgets::tooltip_with_shortcut(
                    crate::i18n::text("msg.194306e20807e8a7"),
                    "F2",
                ),
                false,
            );
            push(
                PanelToolbarCommand::Delete,
                Icon::Delete,
                crate::ui_widgets::tooltip_with_shortcut(
                    crate::i18n::text("msg.be99b13612015a48"),
                    "Del",
                ),
                false,
            );
            push(
                PanelToolbarCommand::Compress,
                Icon::Archive,
                crate::i18n::text("msg.b07d354e8edcb1fc").to_owned(),
                true,
            );
            push(
                PanelToolbarCommand::Extract,
                Icon::Extract,
                crate::i18n::text("msg.fafc7570cb373067").to_owned(),
                false,
            );
            push(
                PanelToolbarCommand::Permissions,
                Icon::Permissions,
                crate::ui_widgets::tooltip_with_shortcut(
                    crate::i18n::text("msg.94cb2e28c3d22d94"),
                    "Alt+Enter",
                ),
                false,
            );
            push(
                PanelToolbarCommand::AuditDisk,
                Icon::DiskAuditor,
                crate::troy_audit::strings::toolbar_tooltip().to_owned(),
                true,
            );
        } else {
            push(
                PanelToolbarCommand::Up,
                Icon::Up,
                crate::ui_widgets::tooltip_with_shortcut(
                    crate::i18n::text("msg.1a1f22d264470370"),
                    "Backspace / Alt+Up",
                ),
                false,
            );
            push(
                PanelToolbarCommand::Refresh,
                Icon::Refresh,
                crate::ui_widgets::tooltip_with_shortcut(
                    crate::i18n::text("msg.603e460bf59cac0f"),
                    "Ctrl+R",
                ),
                false,
            );
            push(
                PanelToolbarCommand::Search,
                Icon::Search,
                crate::ui_widgets::tooltip_with_shortcut(
                    crate::i18n::text("msg.d665c8fabc160c7f"),
                    "Ctrl+F",
                ),
                false,
            );
            push(
                PanelToolbarCommand::NewFolder,
                Icon::NewFolder,
                crate::ui_widgets::tooltip_with_shortcut(
                    crate::i18n::text("msg.fcead30f269d035a"),
                    "F7 / Ctrl+Shift+N",
                ),
                true,
            );
            push(
                PanelToolbarCommand::NewFile,
                Icon::File,
                crate::i18n::text("msg.590f13962f91d170").to_owned(),
                false,
            );
            push(
                PanelToolbarCommand::Transfer,
                Icon::Copy,
                self.transfer_tooltip(),
                true,
            );
            push(
                PanelToolbarCommand::Move,
                self.move_icon(),
                self.move_tooltip(),
                false,
            );
            push(
                PanelToolbarCommand::Edit,
                Icon::TextEditor,
                crate::ui_widgets::tooltip_with_shortcut(
                    crate::i18n::text("msg.59792556fd068248"),
                    "F3 / F4",
                ),
                true,
            );
            push(
                PanelToolbarCommand::Rename,
                Icon::Rename,
                crate::ui_widgets::tooltip_with_shortcut(
                    crate::i18n::text("msg.194306e20807e8a7"),
                    "F2",
                ),
                false,
            );
            push(
                PanelToolbarCommand::Delete,
                Icon::Delete,
                crate::ui_widgets::tooltip_with_shortcut(
                    crate::i18n::text("msg.be99b13612015a48"),
                    "F8 / Del",
                ),
                false,
            );
            push(
                PanelToolbarCommand::Compress,
                Icon::Archive,
                crate::i18n::text("msg.b07d354e8edcb1fc").to_owned(),
                true,
            );
            push(
                PanelToolbarCommand::Extract,
                Icon::Extract,
                crate::i18n::text("msg.fafc7570cb373067").to_owned(),
                false,
            );
            push(
                PanelToolbarCommand::Permissions,
                Icon::Permissions,
                crate::ui_widgets::tooltip_with_shortcut(
                    crate::i18n::text("msg.94cb2e28c3d22d94"),
                    "Alt+Enter",
                ),
                false,
            );
            push(
                PanelToolbarCommand::SelectAll,
                Icon::SelectAll,
                crate::ui_widgets::tooltip_with_shortcut(
                    crate::i18n::text("msg.694df0097fdefe5a"),
                    "Ctrl+A",
                ),
                true,
            );
            if self.external_mode {
                push(
                    PanelToolbarCommand::Compare,
                    Icon::Compare,
                    crate::i18n::text("msg.6a49439ee3d844dc").to_owned(),
                    false,
                );
            }
            push(
                PanelToolbarCommand::AuditDisk,
                Icon::DiskAuditor,
                crate::troy_audit::strings::toolbar_tooltip().to_owned(),
                false,
            );
        }
        specs
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowMenuAction {
    Open,
    OpenTerminalHere,
    CopyPath,
    Copy,
    Backup,
    Operation(Action),
    CreateFolder,
    CreateFile,
    Refresh,
}

fn row_menu_entries(
    entry: &Entry,
    selected: &[Entry],
    single: bool,
    connected: bool,
    other_panel: bool,
    extended_operations: bool,
    sidebar: bool,
    can_paste: bool,
    remote_side: bool,
    hardlink_supported: bool,
) -> Vec<(bool, RowMenuAction, &'static str, &'static str, bool)> {
    use RowMenuAction::{
        CopyPath, CreateFile, CreateFolder, Open, OpenTerminalHere, Operation, Refresh,
    };
    let any = !selected.is_empty();
    let copy = if sidebar {
        ("msg.5fada1cf782d881c", "", any)
    } else {
        ("msg.78f3d551f326c32c", "F5", other_panel && any)
    };
    let refresh_shortcut = if sidebar { "F5" } else { "Ctrl+R" };
    let mut items = vec![
        (false, Open, "msg.ea1f40824607e0d1", "Enter", single && (entry.directory || entry.regular)),
        (false, Operation(Action::OpenExternal), PHRASE_OPEN_EXTERNAL_EDITOR, "", single && entry.regular && remote_side && extended_operations),
        (false, OpenTerminalHere, PHRASE_OPEN_TERMINAL_HERE, "", single && entry.directory && extended_operations),
        (true, Operation(Action::ClipboardCut), "msg.1ea87aea0a4f1c25", "Ctrl+X", any),
        (false, Operation(Action::ClipboardCopy), "msg.1ecddf40bfeb28ab", "Ctrl+C", any),
        (false, Operation(Action::ClipboardPaste), "msg.ec79f4d0c884351f", "Ctrl+V", can_paste),
        (false, CopyPath, "msg.6e87c17915379359", "Ctrl+Shift+C", any),
        (true, RowMenuAction::Copy, copy.0, copy.1, copy.2),
    ];
    if !sidebar {
        items.push((false, Operation(Action::Move), "msg.0a31c2682937b8f9", "F6", other_panel && any));
    }
    items.extend([
        (true, RowMenuAction::Backup, "msg.707833f6cebca33c", "", entry.regular || entry.directory),
        (false, Operation(Action::Compress), "msg.b892ef43f156a696", "", extended_operations && any),
        (false, Operation(Action::Extract), "msg.fafc7570cb373067", "",
            extended_operations && any && selected.iter().all(|item| item.regular && archive_file(&item.name))),
        (true, CreateFolder, "msg.fcead30f269d035a", "Ctrl+Shift+N", true),
        (false, CreateFile, "msg.590f13962f91d170", "", extended_operations),
        (false, Operation(Action::CreateHardlink), PHRASE_CREATE_HARDLINK, "", single && entry.regular && remote_side && extended_operations && hardlink_supported),
        (true, Refresh, "msg.9813c6370359aa62", refresh_shortcut, true),
        (true, Operation(Action::Rename), "msg.194306e20807e8a7", "F2", single),
        (false, Operation(Action::Delete), "msg.94a38117f5e59648", "Del", any),
        (true, Operation(Action::Permissions), "msg.94cb2e28c3d22d94", "Alt+Enter", extended_operations && any),
    ]);
    items
        .into_iter()
        .map(|(separator, action, key, shortcut, enabled)| {
            (separator, action, key, shortcut, connected && enabled)
        })
        .collect()
}

fn show_row_menu(
    ui: &mut egui::Ui,
    entries: &[(bool, RowMenuAction, &'static str, &'static str, bool)],
) -> Option<RowMenuAction> {
    let available = ui.ctx().content_rect().right() - ui.cursor().left() - 8.;
    ui.set_max_width(available.clamp(1., 340.));
    ui.spacing_mut().item_spacing.y = ui.spacing().item_spacing.y.min(2.0);
    ui.spacing_mut().button_padding.y = ui.spacing().button_padding.y.max(4.0);
    for &(separator, action, key, shortcut, enabled) in entries {
        if separator {
            ui.separator();
        }
        let mut button = egui::Button::new(crate::i18n::text(key)).wrap();
        if !shortcut.is_empty() {
            button = button.shortcut_text(shortcut);
        }
        let response = ui.add_enabled(enabled, button);
        
        
        if response.clicked() {
            ui.close();
            return Some(action);
        }
    }
    None
}

fn show_directory_background_menu(
    ui: &mut egui::Ui,
    connected: bool,
    extended_operations: bool,
    sidebar: bool,
    side: Side,
    root: &str,
    view: &mut View,
    cache: &HashMap<String, Vec<Entry>>,
    events: &mut Vec<Event>,
) {
    let available = ui.ctx().content_rect().right() - ui.cursor().left() - 8.;
    ui.set_max_width(available.clamp(1., 340.));
    ui.spacing_mut().button_padding.y = ui.spacing().button_padding.y.max(4.0);
    let refresh_shortcut = if sidebar { "F5" } else { "Ctrl+R" };
    if ui
        .add_enabled(
            connected && extended_operations,
            egui::Button::new(crate::i18n::text(PHRASE_OPEN_TERMINAL_HERE)).wrap(),
        )
        .clicked()
    {
        ui.close();
        events.push(Event::OpenTerminalHere(root.to_owned()));
    }
    ui.separator();
    if ui
        .add_enabled(
            connected && view.can_paste,
            egui::Button::new(crate::i18n::text("msg.ec79f4d0c884351f"))
                .shortcut_text("Ctrl+V")
                .wrap(),
        )
        .clicked()
    {
        ui.close();
        events.push(Event::Action(Action::ClipboardPaste));
    }
    ui.separator();
    if ui
        .add_enabled(
            connected,
            egui::Button::new(crate::i18n::text("msg.fcead30f269d035a"))
                .shortcut_text("Ctrl+Shift+N")
                .wrap(),
        )
        .clicked()
    {
        ui.close();
        start_create(view, side, root, cache);
    }
    if ui
        .add_enabled(
            connected && extended_operations,
            egui::Button::new(crate::i18n::text("msg.590f13962f91d170")).wrap(),
        )
        .clicked()
    {
        ui.close();
        start_create_kind(view, side, root, cache, true);
    }
    ui.separator();
    if ui
        .add_enabled(
            connected,
            egui::Button::new(crate::i18n::text("msg.694df0097fdefe5a"))
                .shortcut_text("Ctrl+A")
                .wrap(),
        )
        .clicked()
    {
        ui.close();
        if let Some(entries) = cache.get(root) {
            view.selection.paths = entries.iter().map(|entry| entry.path.clone()).collect();
            view.selection.anchor = entries.first().map(|entry| entry.path.clone());
        }
    }
    if ui
        .add_enabled(
            connected,
            egui::Button::new(crate::i18n::text("msg.d665c8fabc160c7f"))
                .shortcut_text("Ctrl+F")
                .wrap(),
        )
        .clicked()
    {
        ui.close();
        events.push(Event::Search);
    }
    if ui
        .add_enabled(
            connected && !root.is_empty(),
            egui::Button::new(crate::i18n::text("msg.f8134c706130b309"))
                .shortcut_text("Ctrl+Shift+C")
                .wrap(),
        )
        .clicked()
    {
        ui.close();
        crate::ui_widgets::copy_text_with_toast(ui.ctx(), root.to_owned());
    }
    ui.separator();
    if ui
        .add_enabled(
            connected,
            egui::Button::new(crate::i18n::text("msg.9813c6370359aa62"))
                .shortcut_text(refresh_shortcut)
                .wrap(),
        )
        .clicked()
    {
        ui.close();
        events.push(Event::Refresh);
    }
}

fn copy_progress(
    ui: &mut egui::Ui,
    total_done: u64,
    total_bytes: u64,
    file_done: u64,
    file_bytes: u64,
) {
    let label = crate::i18n::text("msg.cde00b19a4f7e08b");
    let width = ui.available_width().max(80.0);
    let height = 22.0;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let painter = ui.painter();
    let rounding = egui::CornerRadius::same(4);
    painter.rect(
        rect,
        rounding,
        egui::Color32::from_rgb(18, 22, 26),
        egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(54, 68, 76)), egui::StrokeKind::Inside,);
    let file_fraction = if file_bytes > 0 {
        (file_done as f64 / file_bytes as f64).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    let total_fraction = if total_bytes > 0 {
        (total_done as f64 / total_bytes as f64).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    if file_bytes > 0 {
        if file_fraction > 0.0 {
            let file_rect = egui::Rect::from_min_max(
                rect.min,
                egui::pos2(rect.left() + rect.width() * file_fraction, rect.bottom()),
            );
            painter.rect_filled(file_rect, rounding, egui::Color32::from_rgb(26, 86, 56));
        }
    } else if total_done > 0 {
        let phase = (ui.input(|i| i.time) * 0.9).fract() as f32;
        let seg_w = (rect.width() * 0.22).max(16.0);
        let left = rect.left() + (rect.width() - seg_w) * phase;
        let file_rect = egui::Rect::from_min_max(
            egui::pos2(left, rect.top()),
            egui::pos2((left + seg_w).min(rect.right()), rect.bottom()),
        );
        painter.rect_filled(file_rect, rounding, egui::Color32::from_rgb(26, 86, 56));
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(40));
    }
    let strip_h = 3.5;
    let strip_top = (rect.bottom() - strip_h).max(rect.top());
    if total_fraction > 0.0 {
        let total_rect = egui::Rect::from_min_max(
            egui::pos2(rect.left(), strip_top),
            egui::pos2(rect.left() + rect.width() * total_fraction, rect.bottom()),
        );
        painter.rect_filled(total_rect, 1.5, egui::Color32::from_rgb(98, 224, 146));
    }
    let text = if file_bytes > 0 {
        format!("{}%", (file_fraction * 100.0).round() as u32)
    } else if total_bytes > 0 {
        format!("{}%", (total_fraction * 100.0).round() as u32)
    } else if total_done > 0 {
        bytes(total_done)
    } else {
        label.to_owned()
    };
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        text,
        egui::FontId::proportional(12.0),
        egui::Color32::WHITE,
    );
}

fn backup_destination(home: &Path, name: &str) -> Result<PathBuf> {
    let suffix = format!("-{}-BAK", chrono::Local::now().format("%Y-%m-%d_%H-%M-%S-%9f"));
    let mut remaining = 254 - suffix.len();
    let mut filename = String::new();
    for ch in name.chars() {
        let ch = if ch.is_control() || matches!(ch, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*') {
            '_'
        } else {
            ch
        };
        let units = ch.len_utf16().max(ch.len_utf8());
        if units > remaining {
            break;
        }
        remaining -= units;
        filename.push(ch);
    }
    filename.push_str(&suffix);
    let directory = home.join("backups");
    local_child(&directory, &filename).or_else(|_| local_child(&directory, &format!("_{filename}")))
}

#[derive(Default)]
struct CopyOverlayState {
    saved_pos: Option<[f32; 2]>,
    dismissed_job_ids: HashSet<u64>,
    speed_samples: HashMap<u64, (u64, std::time::Instant, f64)>,
    completed_local_count: usize,
    completed_local_bytes: u64,
    completed_local_last_file: String,
    last_painted_frame: u64,
    last_painted_viewport: Option<egui::ViewportId>,
}

const LOCAL_COPY_OVERLAY_TASK_ID: u64 = u64::MAX - 1;
const BATCH_COPY_OVERLAY_TASK_ID_MASK: u64 = 1u64 << 62;

#[derive(Default)]
struct LocalCopy {
    progress: crate::file_ops::CopyProgress,
    expected_bytes: u64,
    file_name: String,
    cancel: AtomicBool,
    finished: AtomicBool,
}

enum Event {
    Search,
    Navigate(String),
    Refresh,
    Create(String, String, bool),
    Action(Action),
    Backup(Entry),
    OpenTerminalHere(String),
    #[allow(dead_code)]
    OpenPanels,
    AuditDisk,
    DropError(String),
}
pub(super) enum Dialog {
    Create {
        side: Side,
        parent: String,
        file: bool,
        name: String,
        focus: bool,
        endpoint: String,
    },
    Delete {
        side: Side,
        items: Vec<Entry>,
        endpoint: String,
    },
    Archive {
        side: Side,
        items: Vec<Entry>,
        directory: String,
        name: String,
        focus: bool,
        endpoint: String,
    },
    Rename {
        side: Side,
        path: String,
        name: String,
        focus: bool,
        endpoint: String,
    },
    Hardlink {
        side: Side,
        source: String,
        parent: String,
        name: String,
        focus: bool,
        endpoint: String,
    },
    Permissions {
        side: Side,
        items: Vec<Entry>,
        mode: String,
        readonly: bool,
        endpoint: String,
    },
    ConfirmFtpOverwrite {
        side: Side,
        endpoint: String,
        source: Side,
        entries: Vec<Entry>,
        target: Side,
        directory: String,
        source_endpoint: String,
    },
}
type SearchResult = std::result::Result<(Vec<Entry>, Vec<String>), String>;
pub(super) struct Search {
    side: Side,
    root: String,
    endpoint: String,
    query: String,
    focus: bool,
    entries: Vec<Entry>,
    selected: Option<usize>,
    warnings: Vec<String>,
    error: String,
    running: bool,
    request: Option<u64>,
    receive: Option<mpsc::Receiver<SearchResult>>,
    cancel: Arc<AtomicBool>,
}
impl Search {
    pub(super) fn accept_remote_results(
        &mut self,
        id: u64,
        entries: Vec<Entry>,
        warnings: Vec<String>,
    ) {
        if self.request == Some(id) && !self.cancel.load(Ordering::Relaxed) {
            self.entries = entries;
            self.selected = (!self.entries.is_empty()).then_some(0);
            self.warnings = warnings;
            self.running = false;
            self.request = None;
        }
    }
}
impl Drop for Search {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}
static NEXT_CLIPBOARD_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

#[derive(Clone)]
pub(super) struct FileClipboard {
    pub(super) epoch: u64,
    pub(super) side: Side,
    pub(super) endpoint: String,
    pub(super) cut: bool,
    pub(super) items: Vec<Entry>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CompareDiffKind {
    Identical,
    OnlyLeft,
    OnlyRight,
    TypeMismatch,
    SizeMismatch,
    LeftNewer,
    RightNewer,
}

fn compare_diff_color(
    colors: &crate::theme::ColorTheme,
    diff: CompareDiffKind,
) -> Option<egui::Color32> {
    match diff {
        CompareDiffKind::Identical => None,
        CompareDiffKind::OnlyLeft | CompareDiffKind::OnlyRight => {
            Some(crate::theme::rgb(colors.ansi[2]))
        }
        CompareDiffKind::LeftNewer | CompareDiffKind::RightNewer => {
            Some(crate::theme::rgb(colors.ansi[3]))
        }
        CompareDiffKind::SizeMismatch => Some(crate::theme::rgb(colors.ansi[4])),
        CompareDiffKind::TypeMismatch => Some(crate::theme::rgb(colors.ansi[1])),
    }
}

#[derive(Clone)]
pub(super) struct FolderCompareRow {
    pub name: String,
    #[allow(dead_code)]
    pub left: Option<Entry>,
    #[allow(dead_code)]
    pub right: Option<Entry>,
    pub diff: CompareDiffKind,
}

#[derive(Clone)]
pub(super) struct FolderCompareState {
    pub active: bool,
    pub hide_identical: bool,
    pub tolerance_secs: u64,
    pub rows: Vec<FolderCompareRow>,
}

impl Default for FolderCompareState {
    fn default() -> Self {
        Self {
            active: false,
            hide_identical: false,
            tolerance_secs: 2,
            rows: Vec::new(),
        }
    }
}

impl FolderCompareState {
    pub fn recompute(&mut self, left: &[Entry], right: &[Entry]) {
        self.rows = compare_folder_metadata(left, right, self.tolerance_secs);
    }

    #[allow(dead_code)]
    pub fn visible_rows(&self) -> Vec<&FolderCompareRow> {
        self.rows
            .iter()
            .filter(|row| !self.hide_identical || row.diff != CompareDiffKind::Identical)
            .collect()
    }

    pub fn diff_map(&self) -> HashMap<String, CompareDiffKind> {
        self.rows
            .iter()
            .map(|row| (row.name.clone(), row.diff))
            .collect()
    }
}

pub(super) fn compare_folder_metadata(
    left: &[Entry],
    right: &[Entry],
    tolerance_secs: u64,
) -> Vec<FolderCompareRow> {
    let mut left_map: HashMap<&str, &Entry> = HashMap::with_capacity(left.len());
    for entry in left {
        left_map.insert(entry.name.as_str(), entry);
    }
    let mut right_map: HashMap<&str, &Entry> = HashMap::with_capacity(right.len());
    for entry in right {
        right_map.insert(entry.name.as_str(), entry);
    }
    let mut all_names: Vec<&str> = Vec::with_capacity(left_map.len() + right_map.len());
    for name in left_map.keys() {
        all_names.push(*name);
    }
    for name in right_map.keys() {
        if !left_map.contains_key(name) {
            all_names.push(*name);
        }
    }
    all_names.sort_by(|a, b| {
        a.to_lowercase()
            .cmp(&b.to_lowercase())
            .then_with(|| a.cmp(b))
    });
    all_names
        .into_iter()
        .map(|name| {
            let l = left_map.get(name).copied();
            let r = right_map.get(name).copied();
            let diff = match (l, r) {
                (Some(_), None) => CompareDiffKind::OnlyLeft,
                (None, Some(_)) => CompareDiffKind::OnlyRight,
                (Some(le), Some(re)) => {
                    if le.directory != re.directory {
                        CompareDiffKind::TypeMismatch
                    } else if le.directory {
                        CompareDiffKind::Identical
                    } else {
                        match (le.modified, re.modified) {
                            (Some(lm), Some(rm)) if lm.abs_diff(rm) > tolerance_secs => {
                                if lm > rm {
                                    CompareDiffKind::LeftNewer
                                } else {
                                    CompareDiffKind::RightNewer
                                }
                            }
                            _ => {
                                if le.size != re.size {
                                    CompareDiffKind::SizeMismatch
                                } else {
                                    CompareDiffKind::Identical
                                }
                            }
                        }
                    }
                }
                (None, None) => CompareDiffKind::Identical,
            };
            FolderCompareRow {
                name: name.to_owned(),
                left: l.cloned(),
                right: r.cloned(),
                diff,
            }
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[allow(dead_code)]
pub(super) struct SavedSftpPair {
    pub id: String,
    pub label: String,
    pub left_endpoint: String,
    pub left_path: String,
    pub right_endpoint: String,
    pub right_path: String,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[allow(dead_code)]
pub(super) struct PathBookmark {
    pub scope: String,
    pub label: String,
    pub path: String,
}

#[allow(dead_code)]
pub(super) fn bookmark_scope(side: Side, remote_id: Option<&str>) -> String {
    match side {
        Side::Local => "local".to_owned(),
        Side::Remote => format!("remote:{}", remote_id.unwrap_or("default")),
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[allow(dead_code)]
pub(super) struct SyncBrowsingState {
    pub enabled: bool,
    pub left_root: String,
    pub right_root: String,
}

fn split_sync_segments(path: &str) -> Vec<&str> {
    path.split(|c| c == '/' || c == '\\')
        .filter(|seg| !seg.is_empty() && *seg != ".")
        .collect()
}

#[allow(dead_code)]
pub(super) fn compute_synced_target_path(
    source_root: &str,
    source_new_path: &str,
    target_root: &str,
    target_side: Side,
) -> Option<String> {
    if source_root.is_empty() || source_new_path.is_empty() || target_root.is_empty() {
        return None;
    }
    let root_segs = split_sync_segments(source_root);
    let new_segs = split_sync_segments(source_new_path);
    if new_segs.len() < root_segs.len() {
        return None;
    }
    for (i, (r, n)) in root_segs.iter().zip(new_segs.iter()).enumerate() {
        let same = if i == 0 && r.ends_with(':') && n.ends_with(':') {
            r.eq_ignore_ascii_case(n)
        } else {
            r == n
        };
        if !same {
            return None;
        }
    }
    let rel = &new_segs[root_segs.len()..];
    if rel.iter().any(|seg| *seg == "..") {
        return None;
    }
    match target_side {
        Side::Remote => {
            let base = target_root.trim_end_matches('/');
            if rel.is_empty() {
                if base.is_empty() {
                    Some("/".to_owned())
                } else {
                    Some(base.to_owned())
                }
            } else if base.is_empty() {
                Some(format!("/{}", rel.join("/")))
            } else {
                Some(format!("{base}/{}", rel.join("/")))
            }
        }
        Side::Local => {
            let sep = if target_root.contains('\\') { '\\' } else { '/' };
            let trimmed = target_root.trim_end_matches(|c| c == '/' || c == '\\');
            if rel.is_empty() {
                Some(target_root.to_owned())
            } else if trimmed.is_empty() {
                Some(format!("{sep}{}", rel.join(&sep.to_string())))
            } else {
                Some(format!("{trimmed}{sep}{}", rel.join(&sep.to_string())))
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub(super) struct SftpRelayRequest {
    pub source_endpoint: String,
    pub source_paths: Vec<String>,
    pub target_endpoint: String,
    pub target_dir: String,
    pub move_items: bool,
}

#[derive(Default)]
#[allow(dead_code)]
pub(super) struct DualPaneWorkflows {
    pub compare: FolderCompareState,
    pub saved_pairs: Vec<SavedSftpPair>,
    pub bookmarks: Vec<PathBookmark>,
    pub sync_browsing: SyncBrowsingState,
    pub pending_relay: VecDeque<SftpRelayRequest>,
}

#[allow(dead_code)]
impl DualPaneWorkflows {
    pub fn save_pair(&mut self, pair: SavedSftpPair) {
        self.saved_pairs.retain(|p| p.id != pair.id);
        self.saved_pairs.push(pair);
    }

    pub fn remove_pair(&mut self, id: &str) -> bool {
        let before = self.saved_pairs.len();
        self.saved_pairs.retain(|p| p.id != id);
        self.saved_pairs.len() != before
    }

    pub fn find_pair(&self, id: &str) -> Option<&SavedSftpPair> {
        self.saved_pairs.iter().find(|p| p.id == id)
    }

    pub fn add_bookmark(&mut self, scope: impl Into<String>, label: impl Into<String>, path: impl Into<String>) {
        let scope = scope.into();
        let path = path.into();
        self.bookmarks.retain(|b| !(b.scope == scope && b.path == path));
        self.bookmarks.push(PathBookmark {
            scope,
            label: label.into(),
            path,
        });
    }

    pub fn remove_bookmark(&mut self, scope: &str, path: &str) -> bool {
        let before = self.bookmarks.len();
        self.bookmarks.retain(|b| !(b.scope == scope && b.path == path));
        self.bookmarks.len() != before
    }

    pub fn bookmarks_for_scope(&self, scope: &str) -> Vec<&PathBookmark> {
        self.bookmarks.iter().filter(|b| b.scope == scope).collect()
    }

    pub fn queue_sftp_relay(&mut self, req: SftpRelayRequest) -> std::result::Result<(), &'static str> {
        if req.source_endpoint.trim().is_empty()
            || req.target_endpoint.trim().is_empty()
            || req.target_dir.trim().is_empty()
            || req.source_paths.is_empty()
        {
            return Err("invalid_sftp_relay_request");
        }
        self.pending_relay.push_back(req);
        Ok(())
    }

    pub fn take_sftp_relay(&mut self) -> Option<SftpRelayRequest> {
        self.pending_relay.pop_front()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct PersistedWorkflows {
    #[serde(default)]
    pub saved_pairs: Vec<SavedSftpPair>,
    #[serde(default)]
    pub bookmarks: Vec<PathBookmark>,
}

#[derive(Default)]
pub(super) struct State {
    pub remote: View,
    pub local: View,
    
    
    active: Side,
    created_local: Vec<LocalCreate>,
    pub(super) created_remote: Vec<RemoteCreate>,
    pub local_tree: HashMap<String, Vec<Entry>>,
    pub root_request: u64,
    drag: Option<Drag>,
    release: Option<egui::Pos2>,
    release_viewport: Option<egui::ViewportId>,
    zones: Vec<Zone>,
    seen_external: HashSet<egui::ViewportId>,
    windows: HashMap<egui::ViewportId, egui::Rect>,
    native_export: Option<NativeExport>,
    context: Option<egui::Context>,
    pub(super) dialog: Option<Dialog>,
    pub(super) dialog_owner: Option<egui::ViewportId>,
    pub(super) clipboard: Option<FileClipboard>,
    pub(super) pending_cross_paste: Option<(FileClipboard, String)>,
    pending_cut_clear: Option<(u64, Arc<AtomicBool>)>,
    pub(super) pending_remote_cut_clear: Option<(u64, Vec<u64>)>,
    pub(super) cleared_clipboard_epoch: Option<u64>,
    pub(super) search: Option<Search>,
    pub(super) pending_troy_audit: Option<crate::troy_audit::types::AuditTarget>,
    work: Option<mpsc::Receiver<Result<()>>>,
    queue: VecDeque<Box<dyn FnOnce() -> Result<()> + Send>>,
    local_copies: VecDeque<Arc<LocalCopy>>,
    local_copy_batch_done: u64,
    copy_overlay: CopyOverlayState,
    next_copy_batch: u64,
    picker_request: Option<PanelPickerRequest>,
    picker: Option<(
        crate::file_picker_broker::Ticket,
        crate::ui_dialogs::OwnerIdentity,
        PanelPickerRequest,
    )>,
    picker_entries: Option<(
        crate::ui_dialogs::OwnerIdentity,
        PanelPickerRequest,
        mpsc::Receiver<Vec<Entry>>,
    )>,
}

struct PanelPickerRequest {
    viewport: egui::ViewportId,
    side: Side,
    active: Side,
    root: String,
    endpoint: String,
    selected: Vec<Entry>,
    import: bool,
}

pub(in crate::files) fn error_banner(ui: &mut egui::Ui, message: &str) -> bool {
    let trimmed = message.trim();
    if trimmed.is_empty() {
        return false;
    }
    let mut dismissed = false;
    egui::Frame::NONE
        .fill(egui::Color32::from_rgba_unmultiplied(120, 26, 26, 95))
        .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(210, 82, 82)))
        .corner_radius(4.0)
        .inner_margin(egui::Margin::symmetric(8, 5))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                let close_label = crate::i18n::text("msg.a7a4033657e89fc9");
                let (close_rect, close_resp) =
                    ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::click());
                close_resp.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), close_label)
                });
                if close_resp.has_focus() {
                    crate::ui_widgets::paint_button_focus_ring(ui, close_rect, 4.0);
                }
                let stroke = if close_resp.hovered() {
                    egui::Stroke::new(1.5_f32, egui::Color32::WHITE)
                } else {
                    egui::Stroke::new(1.2_f32, egui::Color32::LIGHT_RED)
                };
                crate::ui_widgets::paint_icon(
                    ui,
                    close_rect.shrink(5.5),
                    Icon::Close,
                    stroke,
                );
                if close_resp.on_hover_text(close_label).clicked() {
                    dismissed = true;
                }
                ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(trimmed)
                                .small()
                                .color(egui::Color32::from_rgb(255, 196, 196)),
                        )
                        .wrap()
                        .selectable(true),
                    );
                });
            });
        });
    dismissed
}

fn format_symbolic_mode(mode: u32) -> String {
    let mut s = String::with_capacity(9);
    let specs = [
        (0o400, 0o200, 0o100, 0o4000, 's', 'S'),
        (0o040, 0o020, 0o010, 0o2000, 's', 'S'),
        (0o004, 0o002, 0o001, 0o1000, 't', 'T'),
    ];
    for (r, w, x, special, lower, upper) in specs {
        s.push(if mode & r != 0 { 'r' } else { '-' });
        s.push(if mode & w != 0 { 'w' } else { '-' });
        let ch = match (mode & x != 0, mode & special != 0) {
            (true, true) => lower,
            (false, true) => upper,
            (true, false) => 'x',
            (false, false) => '-',
        };
        s.push(ch);
    }
    s
}

fn archive_file(name: &str) -> bool {
    [
        ".tar", ".tar.gz", ".tgz", ".tar.xz", ".txz", ".tar.bz2", ".tbz2", ".zip",
    ]
    .iter()
    .any(|suffix| name.to_ascii_lowercase().ends_with(suffix))
}
impl State {
    pub(super) fn take_remote(&mut self) -> View {
        if self
            .search
            .as_ref()
            .is_some_and(|search| search.side == Side::Remote)
        {
            self.search = None;
        }
        self.drag = None;
        self.release = None;
        self.release_viewport = None;
        std::mem::take(&mut self.remote)
    }
}
fn parent(side: Side, path: &str) -> String {
    parent_clamped(side, path, None)
}
fn parent_clamped(side: Side, path: &str, mount_root: Option<&Path>) -> String {
    if side == Side::Remote {
        remote_parent(path)
    } else {
        if let Some(root) = mount_root {
            let current = Path::new(path);
            let same = current == root
                || current.to_string_lossy().trim_end_matches(['/', '\\'])
                    == root.to_string_lossy().trim_end_matches(['/', '\\']);
            if same {
                return path.into();
            }
            if current.starts_with(root) {
                if let Some(up) = current.parent() {
                    if !up.starts_with(root) {
                        return root.to_string_lossy().into_owned();
                    }
                    return up.to_string_lossy().into_owned();
                }
                return path.into();
            }
        }
        Path::new(path)
            .parent()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.into())
    }
}
pub(super) fn clipboard_can_paste(
    clip: &FileClipboard,
    side: Side,
    endpoint: &str,
    connected: bool,
    external_mode: bool,
    external_target: bool,
) -> bool {
    if clip.items.is_empty() {
        return false;
    }
    if clip.side == side && (side == Side::Local || clip.endpoint == endpoint) {
        return true;
    }
    if external_mode {
        external_target
    } else {
        (clip.side == Side::Local || connected) && (side == Side::Local || connected)
    }
}
fn child(side: Side, directory: &str, name: &str) -> Result<String> {
    if side == Side::Remote {
        remote_child(directory, name)
    } else {
        Ok(local_child(Path::new(directory), name)?
            .to_string_lossy()
            .into_owned())
    }
}
fn physical_rect(ui: &egui::Ui, rect: egui::Rect) -> egui::Rect {
    let origin = ui
        .input(|input| input.viewport().inner_rect.map(|rect| rect.min))
        .unwrap_or_default();
    let scale = ui.ctx().pixels_per_point();
    egui::Rect::from_min_max(
        ((origin.to_vec2() + rect.min.to_vec2()) * scale).to_pos2(),
        ((origin.to_vec2() + rect.max.to_vec2()) * scale).to_pos2(),
    )
}
fn event_point(ui: &egui::Ui) -> Option<egui::Pos2> {
    let position = ui.input(|input| {
        input.events.iter().rev().find_map(|event| match event {
            egui::Event::PointerMoved(point) | egui::Event::PointerButton { pos: point, .. } => {
                Some(*point)
            }
            _ => None,
        })
    })?;
    Some(physical_rect(ui, egui::Rect::from_min_size(position, egui::Vec2::ZERO)).min)
}
fn drop_point(ui: &egui::Ui) -> Option<egui::Pos2> {
    let has_global_rect = cfg!(test) || ui.input(|input| input.viewport().inner_rect).is_some();
    event_point(ui)
        .or_else(|| has_global_rect.then(native_drag::cursor_position).flatten())
        .or_else(|| {
            ui.input(|input| input.pointer.latest_pos()).map(|point| {
                physical_rect(ui, egui::Rect::from_min_size(point, egui::Vec2::ZERO)).min
            })
        })
}
fn remember_window(ui: &egui::Ui, windows: &mut HashMap<egui::ViewportId, egui::Rect>) {
    if let Some(rect) = ui.input(|input| input.viewport().inner_rect) {
        windows.insert(ui.ctx().viewport_id(), rect * ui.ctx().pixels_per_point());
    }
}
fn external_drop(
    ui: &egui::Ui,
    drag: &mut Option<Drag>,
    release: &mut Option<egui::Pos2>,
    release_viewport: &mut Option<egui::ViewportId>,
    seen: &mut HashSet<egui::ViewportId>,
    fallback_rect: Option<egui::Rect>,
) -> Option<String> {
    if !seen.insert(ui.ctx().viewport_id()) {
        return None;
    }
    let dropped_files = ui.input(|input| input.raw.dropped_files.clone());
    if dropped_files.is_empty() {
        return None;
    }
    let mut entries = Vec::new();
    let mut first_error: Option<String> = None;
    let mut saw_non_local = false;
    for file in dropped_files {
        let path = file.path().to_path_buf();
        if path.as_os_str().is_empty() {
            saw_non_local = true;
            continue;
        }
        let metadata = match std::fs::metadata(&path).or_else(|_| std::fs::symlink_metadata(&path))
        {
            Ok(meta) => meta,
            Err(error) => {
                if first_error.is_none() {
                    first_error = Some(crate::tr_format!(
                        "msg.90dd388c83631f7c",
                        error = format!("{}: {error}", path.display())
                    ));
                }
                continue;
            }
        };
        let Some(name) = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
        else {
            if first_error.is_none() {
                first_error = Some(crate::tr_format!(
                    "msg.c604d8b6d4fb97af",
                    name = path.display()
                ));
            }
            continue;
        };
        if !metadata.is_dir() && !metadata.is_file() {
            if first_error.is_none() {
                first_error = Some(crate::tr_format!("msg.c604d8b6d4fb97af", name = name));
            }
            continue;
        }
        entries.push(Entry {
            path: path.to_string_lossy().into_owned(),
            name,
            directory: metadata.is_dir(),
            regular: metadata.is_file(),
            size: Some(metadata.len()),
            mode: None,
            modified: None,
        });
    }
    if entries.is_empty() {
        return first_error.or_else(|| {
            saw_non_local.then(|| crate::i18n::text("msg.dcc2b22e320ed297").to_owned())
        });
    }
    let point = drop_point(ui)
        .or_else(|| fallback_rect.map(|rect| physical_rect(ui, rect).center()));
    *drag = Some(Drag {
        side: Side::Local,
        endpoint: String::new(),
        items: entries,
        point,
        external: true,
    });
    *release = point;
    *release_viewport = Some(ui.ctx().viewport_id());
    first_error
}
fn items(view: &View, cache: &HashMap<String, Vec<Entry>>, side: Side) -> Vec<Entry> {
    let selected: Vec<_> = view.selection.paths.iter().cloned().collect();
    crate::file_ops::reduced_paths(&selected, side == Side::Remote)
        .iter()
        .filter_map(|path| {
            cache
                .values()
                .flatten()
                .find(|entry| &entry.path == path)
                .cloned()
        })
        .collect()
}
fn file_type_label(entry: &Entry) -> String {
    if entry.directory {
        return crate::i18n::text("msg.73a0f69d548df647").to_owned();
    }
    if entry.mode.is_some_and(|m| (m & 0o170000) == 0o120000) {
        return crate::i18n::text("msg.cee03da240c61985").to_owned();
    }
    let Some(ext_raw) = Path::new(&entry.name)
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| !e.is_empty())
    else {
        return crate::i18n::text("msg.f242456b22736979").to_owned();
    };
    let lower = ext_raw.to_ascii_lowercase();
    let ext = ext_raw.to_ascii_uppercase();
    match lower.as_str() {
        "txt" | "log" => crate::i18n::text("msg.4300495fb5187139").to_owned(),
        "exe" | "msi" | "appimage" | "deb" | "rpm" | "apk" | "dmg" | "pkg" => {
            crate::i18n::text("msg.26b855cc1660a365").to_owned()
        }
        "dll" | "so" | "dylib" | "sys" => crate::i18n::text("msg.c7912e1a1bf426b5").to_owned(),
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "ico" | "svg" | "tif" | "tiff"
        | "heic" | "avif" => crate::tr_format!("msg.b1006c40932dd0a3", ext = ext),
        "mp3" | "wav" | "flac" | "ogg" | "aac" | "m4a" | "opus" | "wma" => {
            crate::tr_format!("msg.1b98b5a493528edd", ext = ext)
        }
        "mp4" | "mkv" | "avi" | "mov" | "webm" | "wmv" | "m4v" | "flv" => {
            crate::tr_format!("msg.fcfe1ae49d4c44a8", ext = ext)
        }
        "zip" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "7z" | "rar" | "zst" | "lz4" => {
            crate::tr_format!("msg.6c8197a6acdb47d7", ext = ext)
        }
        "pdf" | "doc" | "docx" | "odt" | "rtf" | "md" | "markdown" => {
            crate::tr_format!("msg.bc7eb4622fef859c", ext = ext)
        }
        "xls" | "xlsx" | "ods" | "csv" => crate::tr_format!("msg.a55c9286522ea1a4", ext = ext),
        "ppt" | "pptx" | "odp" => crate::tr_format!("msg.799d6044bb3a3ecd", ext = ext),
        "sh" | "bash" | "zsh" | "bat" | "cmd" | "ps1" | "py" | "rb" | "pl" | "lua" => {
            crate::tr_format!("msg.2f03f1ab3098f5e8", ext = ext)
        }
        "json" | "yaml" | "yml" | "toml" | "ini" | "cfg" | "conf" | "env" | "xml"
        | "properties" => crate::tr_format!("msg.ba836300cc64cb58", ext = ext),
        "html" | "htm" | "css" | "scss" | "js" | "mjs" | "cjs" | "ts" | "tsx" | "jsx" | "rs"
        | "c" | "h" | "cpp" | "hpp" | "cc" | "go" | "java" | "kt" | "cs" | "php" | "sql"
        | "swift" => crate::tr_format!("msg.7897399f873a192e", ext = ext),
        "pem" | "crt" | "cer" | "key" | "pub" | "p12" | "pfx" | "ppk" => {
            crate::tr_format!("msg.79acfb8a59668e04", ext = ext)
        }
        _ => crate::tr_format!("msg.45d90f99d0ad8437", ext = ext),
    }
}

fn compare_entries(a: &Entry, b: &Entry, col: SortColumn, desc: bool) -> std::cmp::Ordering {
    let dir_ord = b.directory.cmp(&a.directory);
    if dir_ord != std::cmp::Ordering::Equal {
        return dir_ord;
    }
    let name_ord = || {
        crate::file_picker::natural_cmp(&a.name, &b.name).then_with(|| a.path.cmp(&b.path))
    };
    let primary = match col {
        SortColumn::Name => {
            let ord = crate::file_picker::natural_cmp(&a.name, &b.name);
            if desc { ord.reverse() } else { ord }
        }
        SortColumn::Type => {
            let ord = crate::file_picker::natural_cmp(&file_type_label(a), &file_type_label(b));
            if desc { ord.reverse() } else { ord }
        }
        SortColumn::Size => crate::file_picker::cmp_known_first(a.size, b.size, desc),
        SortColumn::Modified => crate::file_picker::cmp_known_first(a.modified, b.modified, desc),
    };
    primary.then_with(name_ord)
}

fn flatten(
    root: &str,
    cache: &HashMap<String, Vec<Entry>>,
    expanded: &HashSet<String>,
    depth: usize,
    sort_column: SortColumn,
    sort_descending: bool,
    hide_identical: Option<&HashMap<String, CompareDiffKind>>,
    output: &mut Vec<(Entry, usize)>,
    requests: &mut Vec<String>,
) {
    if depth > 64 {
        return;
    }
    let Some(entries) = cache.get(root) else {
        requests.push(root.into());
        return;
    };
    let mut entries: Vec<_> = entries.iter().collect();
    entries.sort_by(|a, b| compare_entries(a, b, sort_column, sort_descending));
    for entry in entries {
        if depth == 1
            && hide_identical
                .is_some_and(|diffs| diffs.get(&entry.name) == Some(&CompareDiffKind::Identical))
        {
            continue;
        }
        output.push((entry.clone(), depth));
        if entry.directory && expanded.contains(&entry.path) {
            flatten(
                &entry.path,
                cache,
                expanded,
                depth + 1,
                sort_column,
                sort_descending,
                None,
                output,
                requests,
            );
        }
    }
}
fn start_create(view: &mut View, side: Side, root: &str, cache: &HashMap<String, Vec<Entry>>) {
    start_create_kind(view, side, root, cache, false);
}
fn start_create_kind(
    view: &mut View,
    side: Side,
    root: &str,
    cache: &HashMap<String, Vec<Entry>>,
    file: bool,
) {
    let anchor = view.selection.anchor.clone().unwrap_or_else(|| root.into());
    let entry = cache.values().flatten().find(|entry| entry.path == anchor);
    let directory = if entry.is_some_and(|entry| entry.directory) {
        anchor.clone()
    } else if anchor == root {
        root.into()
    } else {
        parent(side, &anchor)
    };
    view.expanded.insert(directory.clone());
    view.inline = Some(Create {
        parent: directory,
        after: anchor,
        text: String::new(),
        focus: true,
        file,
    });
}
fn explorer_name_tooltip(ui: &egui::Ui, row: &egui::Response, left: f32, name: &str) {
    if !row.hovered() || egui::Popup::is_any_open(ui.ctx()) {
        return;
    }
    let delay = ui.style().interaction.tooltip_delay;
    let idle = ui.input(|input| {
        input
            .pointer
            .time_since_last_movement()
            .min(input.time_since_last_scroll())
    });
    if idle < delay {
        ui.ctx().request_repaint_after_secs(delay - idle);
        return;
    }
    let screen = ui.ctx().content_rect();
    let width = (screen.right() - left - 16.0).min(480.0);
    if width < 24.0 {
        return;
    }
    let font = egui::TextStyle::Body.resolve(ui.style());
    let galley =
        ui.ctx().fonts_mut(|fonts| fonts.layout(name.to_owned(), font, ui.visuals().text_color(), width));
    let top = row
        .rect
        .top()
        .min(screen.bottom() - galley.size().y - 18.0)
        .max(screen.top());
    egui::Area::new(row.id.with("full-explorer-file-name"))
        .order(egui::Order::Tooltip)
        .interactable(false)
        .constrain(false)
        .fixed_pos(egui::pos2(left, top))
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.label(galley);
            });
        });
}

fn inline_create(ui: &mut egui::Ui, view: &mut View, events: &mut Vec<Event>, depth: usize) {
    let Some(create) = &mut view.inline else {
        return;
    };
    let mut submit = false;
    let mut cancel_key = false;
    let mut light_dismiss = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(
            (depth as f32 * ui.spacing().indent + 18.0).min((ui.available_width() - 40.0).max(0.0)),
        );
        let response = crate::ui_widgets::pasteable_singleline_with_id(
            ui,
            ui.make_persistent_id(("new-entry-name", &create.parent)),
            egui::TextEdit::singleline(&mut create.text)
                .margin(egui::vec2(2.0, 1.0))
                .desired_width(ui.available_width())
                .hint_text(if create.file {
                    crate::i18n::text("msg.b73a2bcb8c0b1373")
                } else {
                    crate::i18n::text("msg.aa546ca88e69a34e")
                }),
        );
        if create.focus {
            response.request_focus();
            create.focus = false;
        }
        submit = response.has_focus() || response.lost_focus();
        submit &= ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        cancel_key =
            ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        light_dismiss = response.lost_focus() && !submit;
    });
    if submit && !create.text.trim().is_empty() {
        events.push(Event::Create(
            create.parent.clone(),
            create.text.trim().into(),
            create.file,
        ));
        view.inline = None;
        view.focus_list = true;
    } else if cancel_key {
        view.inline = None;
        view.focus_list = true;
    } else if light_dismiss {
        view.inline = None;
    }
}

fn render(
    ui: &mut egui::Ui,
    id: &str,
    side: Side,
    root: &str,
    cache: &HashMap<String, Vec<Entry>>,
    view: &mut View,
    connected: bool,
    remote_available: bool,
    extended_operations: bool,
    endpoint: &str,
    current: Option<&str>,
    reveal: Option<&str>,
    follow: &mut bool,
    sidebar: bool,
    drag: &mut Option<Drag>,
    release: &mut Option<egui::Pos2>,
    release_viewport: &mut Option<egui::ViewportId>,
    zones: &mut Vec<Zone>,
    external_seen: &mut HashSet<egui::ViewportId>,
    recent_paths: &[String],
) -> (Vec<Event>, Vec<String>, bool) {
    let mut events = Vec::new();
    let mut requests = Vec::new();
    let mut revealed = false;
    let selected = items(view, cache, side);
    let mount_root = if side == Side::Local {
        view.local_mount_root.clone()
    } else {
        None
    };
    let up_target = parent_clamped(side, root, mount_root.as_deref());
    let audit_enabled = connected && {
        let policy = crate::enterprise_policy::current();
        policy.allow_ssh || policy.allow_sftp
    };
    let sidebar_commands = PanelCommandContext {
        side,
        sidebar,
        connected,
        has_parent: up_target != root,
        selected: &selected,
        other_panel_available: !sidebar && connected && remote_available,
        extended_operations,
        external_mode: false,
        external_target: false,
        audit_enabled,
        destination: None,
    };
    if connected && !root.is_empty() {
        view.history.record(root);
    }
    ui.push_id(id, |ui| {
        view.bind(format!("{endpoint}\0{root}"));
        if sidebar {
            ui.horizontal_wrapped(|ui| {
                for spec in sidebar_commands.toolbar_specs() {
                    if spec.separator_before {
                        paint_toolbar_group_separator(ui);
                    }
                    let response = icon_button(ui, spec.icon, &spec.tooltip, false, spec.enabled);
                    
                    if response.clicked() {
                        match spec.command {
                            PanelToolbarCommand::Up => events.push(Event::Navigate(up_target.clone())),
                            PanelToolbarCommand::Refresh => events.push(Event::Refresh),
                            PanelToolbarCommand::Search => events.push(Event::Search),
                            PanelToolbarCommand::NewFolder => start_create(view, side, root, cache),
                            PanelToolbarCommand::NewFile => {
                                start_create_kind(view, side, root, cache, true)
                            }
                            PanelToolbarCommand::Import => events.push(Event::Action(Action::Import)),
                            PanelToolbarCommand::Export => events.push(Event::Action(Action::Export)),
                            PanelToolbarCommand::Edit => events.push(Event::Action(Action::Edit)),
                            PanelToolbarCommand::Rename => events.push(Event::Action(Action::Rename)),
                            PanelToolbarCommand::Delete => events.push(Event::Action(Action::Delete)),
                            PanelToolbarCommand::Compress => {
                                events.push(Event::Action(Action::Compress))
                            }
                            PanelToolbarCommand::Extract => {
                                events.push(Event::Action(Action::Extract))
                            }
                            PanelToolbarCommand::Permissions => {
                                events.push(Event::Action(Action::Permissions))
                            }
                            PanelToolbarCommand::AuditDisk => events.push(Event::AuditDisk),
                            PanelToolbarCommand::Transfer
                            | PanelToolbarCommand::Move
                            | PanelToolbarCommand::SelectAll
                            | PanelToolbarCommand::Compare => {}
                        }
                    }
                }
            });
        }
        if view.address.is_empty() {
            view.address = root.into();
        }
        if sidebar && side == Side::Remote {
            let popup_id = ui.make_persistent_id("ssh-explorer-recent-addresses");
            let button_size = ui.spacing().interact_size.y.max(22.0);
            let row = ui
                .allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), button_size),
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        let toggle = crate::ui_widgets::sized_icon_button(
                            ui,
                            Icon::Down,
                            crate::i18n::text("msg.0c63726ee6f72ae3"),
                            egui::Popup::is_id_open(ui.ctx(), popup_id),
                            connected && !recent_paths.is_empty(),
                            button_size,
                            0.0,
                        );
                        if toggle.clicked() {
                            egui::Popup::toggle_id(ui.ctx(), popup_id);
                        }
                        let address = ui
                            .add_enabled_ui(connected, |ui| {
                                crate::ui_widgets::pasteable_singleline(
                                    ui,
                                    egui::TextEdit::singleline(&mut view.address),
                                )
                            })
                            .inner;
                        if std::mem::take(&mut view.focus_address) {
                            address.request_focus();
                        }
                        if address.lost_focus()
                            && ui.input(|input| input.key_pressed(egui::Key::Enter))
                        {
                            events.push(Event::Navigate(view.address.clone()));
                        }
                        toggle
                    },
                )
                .inner;
            let popup_width = ui
                .available_width()
                .min(ui.ctx().content_rect().width() - 16.0)
                .max(180.0);
            egui::Popup::from_response(&row)
                .id(popup_id)
                .open_memory(None)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| {
                    ui.set_width(popup_width);
                    let max_height = (ui.ctx().content_rect().height() * 0.5).clamp(80.0, 360.0);
                    egui::ScrollArea::vertical()
                        .id_salt("ssh-explorer-recent-addresses-scroll")
                        .max_height(max_height)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.spacing_mut().interact_size.y = 16.0;
                            for path in recent_paths.iter().take(crate::ssh_recent::MAX_RECENT) {
                                let label = ui.add(
                                    egui::Button::selectable(
                                        path == root,
                                        egui::RichText::new(path),
                                    )
                                    .small(),
                                );
                                let clicked = label.clone().on_hover_text(path).clicked();
                                if clicked {
                                    view.address = path.clone();
                                    events.push(Event::Navigate(path.clone()));
                                    egui::Popup::close_all(ui.ctx());
                                }
                            }
                        });
                });
        } else {
            let address = ui
                .add_enabled_ui(connected, |ui| {
                    crate::ui_widgets::pasteable_singleline(
                        ui,
                        egui::TextEdit::singleline(&mut view.address),
                    )
                })
                .inner;
            if std::mem::take(&mut view.focus_address) {
                address.request_focus();
            }
            if address.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                events.push(Event::Navigate(view.address.clone()));
            }
        }
        ui.separator();
        let total_col_width = ui.available_width().max(1.0);
        let show_size_col = total_col_width >= 210.0;
        let show_type_col = total_col_width >= 270.0;
        let show_mod_col = total_col_width >= 370.0;
        let div_w = 6.0_f32;
        if view.type_col_width <= 0.0 {
            view.type_col_width = 96.0;
        }
        if view.size_col_width <= 0.0 {
            view.size_col_width = 68.0;
        }
        if view.modified_col_width <= 0.0 {
            view.modified_col_width = 104.0;
        }
        let max_mod = (total_col_width - 180.0).clamp(72.0, 200.0);
        let mod_col_w = if show_mod_col {
            view.modified_col_width.clamp(72.0, max_mod)
        } else {
            0.0
        };
        let max_size = (total_col_width - mod_col_w - 130.0).clamp(44.0, 180.0);
        let size_col_w = if show_size_col {
            view.size_col_width.clamp(44.0, max_size)
        } else {
            0.0
        };
        let max_type = (total_col_width - mod_col_w - size_col_w - 84.0).clamp(56.0, 220.0);
        let type_col_w = if show_type_col {
            view.type_col_width.clamp(56.0, max_type)
        } else {
            0.0
        };
        let visible_dividers = usize::from(show_type_col)
            + usize::from(show_size_col)
            + usize::from(show_mod_col);
        let dividers_total = div_w * visible_dividers as f32;
        let name_col_w =
            (total_col_width - type_col_w - size_col_w - mod_col_w - dividers_total).max(1.0);
        let header_h = (ui.text_style_height(&egui::TextStyle::Small) + 6.0).max(20.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let mut header_cell =
                |ui: &mut egui::Ui, col: SortColumn, key: &str, w: f32, right_align: bool| {
                    let active = view.sort_column == col;
                    let arrow = if active {
                        if view.sort_descending { " ▼" } else { " ▲" }
                    } else {
                        ""
                    };
                    let text = format!("{}{}", crate::i18n::text(key), arrow);
                    let (rect, resp) = ui.allocate_exact_size(
                        egui::vec2(w, header_h),
                        egui::Sense::click(),
                    );
                    if resp.hovered() {
                        ui.painter().rect_filled(
                            rect,
                            2.0,
                            ui.visuals().widgets.hovered.weak_bg_fill,
                        );
                    }
                    let color = if active || resp.hovered() {
                        ui.visuals().strong_text_color()
                    } else {
                        ui.visuals().weak_text_color()
                    };
                    let font = egui::TextStyle::Small.resolve(ui.style());
                    let inner = rect.shrink2(egui::vec2(4.0, 0.0));
                    let (pos, align) = if right_align {
                        (egui::pos2(inner.right(), rect.center().y), egui::Align2::RIGHT_CENTER)
                    } else {
                        (egui::pos2(inner.left(), rect.center().y), egui::Align2::LEFT_CENTER)
                    };
                    ui.painter_at(rect).text(pos, align, text, font, color);
                    if resp.clicked() {
                        if view.sort_column == col {
                            view.sort_descending = !view.sort_descending;
                        } else {
                            view.sort_column = col;
                            view.sort_descending = false;
                        }
                    }
                };
            header_cell(ui, SortColumn::Name, "msg.1da7e9372e2f45a2", name_col_w, false);
            if show_type_col {
                let (d_rect, d_resp) = ui.allocate_exact_size(
                    egui::vec2(div_w, header_h),
                    egui::Sense::drag(),
                );
                if d_resp.hovered() || d_resp.dragged() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                }
                let line_color = if d_resp.hovered() || d_resp.dragged() {
                    ui.visuals().selection.stroke.color
                } else {
                    ui.visuals().widgets.noninteractive.bg_stroke.color
                };
                ui.painter().line_segment(
                    [
                        egui::pos2(d_rect.center().x, d_rect.top() + 2.0),
                        egui::pos2(d_rect.center().x, d_rect.bottom() - 2.0),
                    ],
                    egui::Stroke::new(1.0_f32, line_color),
                );
                if d_resp.dragged() {
                    let dx = d_resp.drag_delta().x;
                    view.type_col_width = (type_col_w - dx).clamp(56.0, max_type);
                }
                header_cell(ui, SortColumn::Type, "msg.d4a6795c199fb461", type_col_w, false);
            }
            if show_size_col {
                let (d_rect, d_resp) = ui.allocate_exact_size(
                    egui::vec2(div_w, header_h),
                    egui::Sense::drag(),
                );
                if d_resp.hovered() || d_resp.dragged() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                }
                let line_color = if d_resp.hovered() || d_resp.dragged() {
                    ui.visuals().selection.stroke.color
                } else {
                    ui.visuals().widgets.noninteractive.bg_stroke.color
                };
                ui.painter().line_segment(
                    [
                        egui::pos2(d_rect.center().x, d_rect.top() + 2.0),
                        egui::pos2(d_rect.center().x, d_rect.bottom() - 2.0),
                    ],
                    egui::Stroke::new(1.0_f32, line_color),
                );
                if d_resp.dragged() {
                    let dx = d_resp.drag_delta().x;
                    if show_type_col {
                        view.type_col_width = (type_col_w + dx).clamp(56.0, max_type);
                    }
                    view.size_col_width = (size_col_w - dx).clamp(44.0, max_size);
                }
                header_cell(ui, SortColumn::Size, "msg.572095d4a787920a", size_col_w, true);
            }
            if show_mod_col {
                let (d_rect, d_resp) = ui.allocate_exact_size(
                    egui::vec2(div_w, header_h),
                    egui::Sense::drag(),
                );
                if d_resp.hovered() || d_resp.dragged() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                }
                let line_color = if d_resp.hovered() || d_resp.dragged() {
                    ui.visuals().selection.stroke.color
                } else {
                    ui.visuals().widgets.noninteractive.bg_stroke.color
                };
                ui.painter().line_segment(
                    [
                        egui::pos2(d_rect.center().x, d_rect.top() + 2.0),
                        egui::pos2(d_rect.center().x, d_rect.bottom() - 2.0),
                    ],
                    egui::Stroke::new(1.0_f32, line_color),
                );
                if d_resp.dragged() {
                    let dx = d_resp.drag_delta().x;
                    view.size_col_width = (size_col_w + dx).clamp(44.0, max_size);
                    view.modified_col_width = (mod_col_w - dx).clamp(72.0, max_mod);
                }
                header_cell(
                    ui,
                    SortColumn::Modified,
                    "msg.4a215c69782c8292",
                    mod_col_w,
                    false,
                );
            }
        });
        let footer = ui
            .text_style_height(&egui::TextStyle::Button)
            .max(ui.spacing().interact_size.y)
            + 2. * ui.spacing().item_spacing.y
            + 8.;
        let usable_bottom = ui
            .max_rect()
            .bottom()
            .min(ui.clip_rect().bottom())
            .min(ui.ctx().content_rect().bottom() - 12.);
        let height = (usable_bottom - ui.next_widget_position().y - footer).max(0.0);
        let frame_rect = egui::Rect::from_min_size(
            ui.next_widget_position(),
            egui::vec2(ui.available_width(), height),
        );
        let focus_id = ui.scope_id().with("file-list-keyboard");
        view.keyboard_ids.insert(ui.ctx().viewport_id(), focus_id);
        let list_focus = ui.interact(frame_rect, focus_id, egui::Sense::click());
        zones.push(Zone {
            side,
            path: root.into(),
            rect: physical_rect(ui, frame_rect),
            endpoint: endpoint.into(),
            viewport: ui.ctx().viewport_id(),
            ready: connected,
        });
        if let Some(point) = event_point(ui) {
            if let Some(drag) = drag {
                drag.point = Some(point);
            }
        }
        if ui.input(|input| input.pointer.any_released()) && drag.is_some() {
            *release = event_point(ui).or_else(|| drag.as_ref().and_then(|drag| drag.point));
            *release_viewport = Some(ui.ctx().viewport_id());
        }
        if let Some(error) = external_drop(
            ui,
            drag,
            release,
            release_viewport,
            external_seen,
            Some(frame_rect),
        ) {
            events.push(Event::DropError(error));
        }
        let drag_hint_id = egui::Id::unique(("files-active-drag-point", ui.ctx().viewport_id()));
        let frame_nr = ui.ctx().cumulative_pass_nr();
        if let Some(point) = drag.as_ref().and_then(|drag| drag.point) {
            ui.ctx()
                .data_mut(|data| data.insert_temp(drag_hint_id, (frame_nr, point)));
        }
        let external_hover = ui.input(|input| !input.raw.hovered_files.is_empty());
        let hover_drop_point = drag
            .as_ref()
            .and_then(|drag| drag.point)
            .or_else(|| external_hover.then(|| drop_point(ui)).flatten())
            .or_else(|| {
                ui.ctx()
                    .data(|data| data.get_temp::<(u64, egui::Pos2)>(drag_hint_id))
                    .filter(|(nr, _)| frame_nr.saturating_sub(*nr) <= 1)
                    .map(|(_, point)| point)
            });
        let mut highlighted_row = false;
        if let Some(path) = reveal {
            let mut directory = path.to_owned();
            for _ in 0..64 {
                view.expanded.insert(directory.clone());
                if directory == root {
                    break;
                }
                let next = parent(side, &directory);
                if next == directory {
                    break;
                }
                directory = next;
            }
        }
        let mut rows = vec![(
            Entry {
                path: root.into(),
                name: root.into(),
                directory: true,
                regular: false,
                size: None,
                mode: None,
                modified: None,
            },
            0,
        )];
        if connected {
            let hide_identical = (!sidebar && view.compare_hide_identical)
                .then_some(view.compare_diffs.as_deref())
                .flatten();
            flatten(
                root,
                cache,
                &view.expanded,
                1,
                view.sort_column,
                view.sort_descending,
                hide_identical,
                &mut rows,
                &mut requests,
            );
        }
        let ordered: Vec<_> = rows.iter().skip(1).map(|row| row.0.path.clone()).collect();
        if view.inline.is_none()
            && view
                .pending_selection
                .as_ref()
                .is_some_and(|path| rows.iter().skip(1).any(|row| &row.0.path == path))
        {
            let path = view.pending_selection.take().unwrap();
            view.selection.select_one(&path);
            view.reveal_selection(path);
        }
        if view.last_root != root {
            view.last_root = root.to_owned();
            view.type_ahead.clear();
        }
        if connected {
            type_ahead_input(ui, view, &rows, focus_id);
        } else {
            view.type_ahead.clear();
        }
        let row_height = ui.text_style_height(&egui::TextStyle::Body).max(16.0) + 2.0;
        let page_size = (height / row_height).floor().max(1.0) as usize;
        if connected
            && view.inline.is_none()
            && !text_edit_focused(ui.ctx())
            && !egui::Popup::is_any_open(ui.ctx())
            && !crate::ui_dialogs::modal_is_open(ui.ctx())
            && ui.memory(|m| m.has_focus(focus_id))
        {
            if consume_exact_key(ui, egui::Modifiers::ALT, egui::Key::Enter) {
                if !selected.is_empty() && extended_operations {
                    events.push(Event::Action(Action::Permissions));
                }
            } else {
                let _ = consume_exact_key(ui, egui::Modifiers::SHIFT, egui::Key::Enter);
            }
            if rows.len() > 1 {
                let entry_rows = &rows[1..];
                view.cursor.index = view
                    .selection
                    .anchor
                    .as_deref()
                    .and_then(|anchor| entry_rows.iter().position(|row| row.0.path == anchor));
                match view.cursor.handle_keys(ui, entry_rows.len(), page_size, |i| {
                    entry_rows[i].0.name.clone()
                }) {
                    crate::ui_widgets::ListKeyAction::Moved(idx) => {
                        let path = entry_rows[idx].0.path.clone();
                        view.selection.select_one(&path);
                        view.reveal_selection(path);
                    }
                    crate::ui_widgets::ListKeyAction::Activate(idx) => {
                        let item = &entry_rows[idx].0;
                        view.selection.select_one(&item.path);
                        if item.directory {
                            events.push(Event::Navigate(item.path.clone()));
                        } else if item.regular {
                            events.push(Event::Action(Action::Edit));
                        }
                    }
                    crate::ui_widgets::ListKeyAction::None => {
                        if let Some(idx) = view.cursor.index {
                            let item = &entry_rows[idx].0;
                            if consume_exact_key(ui, egui::Modifiers::NONE, egui::Key::ArrowRight) {
                                if item.directory {
                                    view.expanded.insert(item.path.clone());
                                }
                            } else if consume_exact_key(
                                ui,
                                egui::Modifiers::NONE,
                                egui::Key::ArrowLeft,
                            ) {
                                if item.directory && view.expanded.remove(&item.path) {
                                } else {
                                    let up = parent_clamped(side, root, mount_root.as_deref());
                                    if up != root {
                                        events.push(Event::Navigate(up));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        let insert = view
            .inline
            .as_ref()
            .and_then(|create| rows.iter().position(|row| row.0.path == create.after))
            .map(|index| index + 1);
        let count = rows.len() + usize::from(insert.is_some());
        let spacing = ui.spacing().item_spacing.y;
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("file-tree")
            .auto_shrink([false, false])
            .max_height(height)
            .min_scrolled_height(height)
            .min_scrolled_width(0.0);
        if view.inline.as_ref().is_some_and(|create| create.focus) {
            if let Some(index) = insert {
                scroll = scroll
                    .vertical_scroll_offset((index as f32 * row_height - height * 0.5).max(0.0));
            }
        }
        if let Some(index) = view
            .scroll_to
            .as_ref()
            .filter(|_| view.inline.is_none() && !view.scroll_seen.contains(&focus_id))
            .and_then(|path| rows.iter().position(|row| &row.0.path == path))
        {
            scroll =
                scroll.vertical_scroll_offset((index as f32 * row_height - height * 0.5).max(0.0));
        }
        let compare_colors = (!sidebar && view.compare_diffs.is_some())
            .then(|| crate::theme::active_colors(ui.ctx()));
        let tooltip_x = ui.max_rect().right() + 12.0;
        scroll.show_rows(ui, row_height, count, |ui, range| {
            ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
            ui.spacing_mut().interact_size.y = row_height;
            ui.spacing_mut().button_padding.y = 0.0;
            for visible_index in range {
                if insert == Some(visible_index) {
                    let depth = rows[visible_index - 1].1
                        + usize::from(rows[visible_index - 1].0.directory);
                    inline_create(ui, view, &mut events, depth);
                    continue;
                }
                let index = visible_index
                    - usize::from(insert.is_some_and(|insert| visible_index > insert));
                let (entry, depth) = &rows[index];
                ui.push_id(&entry.path, |ui| {
                    let background = ui.painter().add(egui::Shape::Noop);
                    let row = ui.horizontal(|ui| {
                        let toggle_w = 24.0;
                        let indent = (*depth as f32 * ui.spacing().indent)
                            .min((name_col_w - toggle_w - 34.0).max(0.0));
                        ui.add_space(indent);
                        if index == 0 {
                            let up = parent_clamped(side, root, mount_root.as_deref());
                            let can_go_up = connected && up != root && !up.is_empty();
                            let up_label = crate::i18n::text("msg.1a1f22d264470370");
                            let (toggle_rect, toggle) = ui.allocate_exact_size(
                                egui::vec2(toggle_w, row_height),
                                egui::Sense::click(),
                            );
                            toggle.widget_info(|| {
                                egui::WidgetInfo::labeled(
                                    egui::Role::Button,
                                    can_go_up,
                                    up_label,
                                )
                            });
                            if toggle.has_focus() {
                                crate::ui_widgets::paint_button_focus_ring(ui, toggle_rect, 3.0);
                            }
                            let up_resp = toggle.on_hover_text(up_label);
                            let stroke = if can_go_up {
                                if up_resp.hovered() {
                                    ui.visuals().widgets.hovered.fg_stroke
                                } else {
                                    ui.visuals().widgets.inactive.fg_stroke
                                }
                            } else {
                                egui::Stroke::new(
                                    1.2_f32,
                                    ui.visuals().weak_text_color().gamma_multiply(0.4),
                                )
                            };
                            crate::ui_widgets::paint_icon(
                                ui,
                                toggle_rect.shrink2(egui::vec2((toggle_w - 11.0) * 0.5, 2.0)),
                                Icon::Up,
                                stroke,
                            );
                            if can_go_up && up_resp.clicked() {
                                list_focus.request_focus();
                                view.type_ahead = Default::default();
                                events.push(Event::Navigate(up));
                            }
                        } else if entry.directory {
                            let expanded = view.expanded.contains(&entry.path);
                            let (toggle_rect, toggle) = ui.allocate_exact_size(
                                egui::vec2(toggle_w, row_height),
                                egui::Sense::click(),
                            );
                            toggle.widget_info(|| {
                                egui::WidgetInfo::selected(
                                    egui::Role::Button,
                                    connected,
                                    expanded,
                                    &entry.name,
                                )
                            });
                            if toggle.has_focus() {
                                crate::ui_widgets::paint_button_focus_ring(ui, toggle_rect, 3.0);
                            }
                            crate::ui_widgets::paint_icon(
                                ui,
                                toggle_rect.shrink2(egui::vec2((toggle_w - 10.0) * 0.5, 2.0)),
                                if expanded {
                                    Icon::Down
                                } else {
                                    Icon::ChevronRight
                                },
                                ui.visuals().widgets.noninteractive.fg_stroke,
                            );
                            if toggle.clicked() {
                                list_focus.request_focus();
                                view.type_ahead = Default::default();
                                if !view.expanded.remove(&entry.path) {
                                    view.expanded.insert(entry.path.clone());
                                }
                            }
                        } else {
                            let _ = ui.allocate_exact_size(
                                egui::vec2(toggle_w, row_height),
                                egui::Sense::hover(),
                            );
                        }
                        if show_size_col {
                            let remaining_name_w = (name_col_w - indent - toggle_w).max(24.0);
                            let (name, elided) = ui
                                .allocate_ui_with_layout(
                                    egui::vec2(remaining_name_w, row_height),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        super::directory_row_elided(
                                            ui,
                                            if entry.directory {
                                                Icon::Folder
                                            } else {
                                                Icon::File
                                            },
                                            &entry.name,
                                            view.selection.paths.contains(&entry.path),
                                            current == Some(entry.path.as_str()),
                                        )
                                    },
                                )
                                .inner;
                            if sidebar && index > 0 && elided {
                                explorer_name_tooltip(ui, &name, tooltip_x, &entry.name);
                            }
                            if show_type_col {
                                ui.add_space(div_w);
                                ui.allocate_ui_with_layout(
                                    egui::vec2(type_col_w, row_height),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        ui.add_space(4.0);
                                        ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(file_type_label(entry)).weak(),
                                            )
                                            .truncate(),
                                        );
                                    },
                                );
                            }
                            ui.add_space(div_w);
                            ui.allocate_ui_with_layout(
                                egui::vec2(size_col_w, row_height),
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.add_space(4.0);
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(if entry.directory {
                                                "<DIR>".into()
                                            } else {
                                                entry.size.map(bytes).unwrap_or_default()
                                            })
                                            .weak(),
                                        )
                                        .truncate(),
                                    );
                                },
                            );
                            if show_mod_col {
                                ui.add_space(div_w);
                                let modified = entry
                                    .modified
                                    .and_then(|stamp| {
                                        chrono::DateTime::from_timestamp(stamp as i64, 0)
                                    })
                                    .map(|date| date.format("%d.%m.%y %H:%M").to_string())
                                    .unwrap_or_default();
                                ui.allocate_ui_with_layout(
                                    egui::vec2(mod_col_w, row_height),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        ui.add_space(4.0);
                                        ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(modified).weak(),
                                            )
                                            .truncate(),
                                        );
                                    },
                                );
                            }
                            name
                        } else {
                            let (response, elided) = super::directory_row_elided(
                                ui,
                                if entry.directory {
                                    Icon::Folder
                                } else {
                                    Icon::File
                                },
                                &entry.name,
                                view.selection.paths.contains(&entry.path),
                                current == Some(entry.path.as_str()),
                            );
                            if sidebar && index > 0 && elided {
                                explorer_name_tooltip(ui, &response, tooltip_x, &entry.name);
                            }
                            response
                        }
                    });
                    let response = if !sidebar && index > 0 {
                        let diff_accent = (*depth == 1)
                            .then(|| {
                                compare_colors.as_ref().zip(
                                    view.compare_diffs
                                        .as_deref()
                                        .and_then(|diffs| diffs.get(&entry.name).copied()),
                                )
                            })
                            .flatten()
                            .and_then(|(colors, diff)| compare_diff_color(colors, diff));
                        if view.selection.paths.contains(&entry.path) {
                            ui.painter().set(
                                background,
                                egui::Shape::rect_filled(
                                    row.response.rect,
                                    2.0,
                                    ui.visuals().selection.bg_fill,
                                ),
                            );
                        } else if let Some(accent) = diff_accent {
                            ui.painter().set(
                                background,
                                egui::Shape::rect_filled(
                                    row.response.rect,
                                    2.0,
                                    accent.gamma_multiply(0.18),
                                ),
                            );
                        }
                        if let Some(accent) = diff_accent {
                            let bar = egui::Rect::from_min_max(
                                row.response.rect.min,
                                egui::pos2(row.response.rect.left() + 3.0, row.response.rect.bottom()),
                            );
                            ui.painter().rect_filled(bar, 1.0, accent);
                        }
                        let hit_rect =
                            egui::Rect::from_min_max(row.inner.rect.min, row.response.rect.max);
                        row.inner.union(ui.interact(
                            hit_rect,
                            ui.scope_id().with("full-file-row"),
                            egui::Sense::click_and_drag(),
                        ))
                    } else {
                        row.inner
                    };
                    let response = if index == 0 {
                        response.on_hover_text(crate::i18n::text("msg.4a8060ab2517d915"))
                    } else {
                        response
                    };
                    let row_selected = index > 0 && view.selection.paths.contains(&entry.path);
                    let row_enabled = connected;
                    response.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::Role::Button,
                            row_enabled,
                            row_selected,
                            &entry.name,
                        )
                    });
                    let side_key = if sidebar {
                        "explorer"
                    } else if side == Side::Remote {
                        "remote"
                    } else {
                        "local"
                    };
                    let row_auto_id = format!("files.{side_key}.row.{index}");
                    let row_role = if entry.directory {
                        crate::ui_automation::UiRole::TreeItem
                    } else {
                        crate::ui_automation::UiRole::ListItem
                    };
                    let row_reg_id = crate::ui_automation::register_node(
                        ui.ctx(),
                        Some(&row_auto_id),
                        None,
                        row_role,
                        &entry.name,
                        &response,
                        row_selected,
                        None,
                        crate::ui_automation::UiNodeSecurityClass::Public,
                    );
                    if !row_reg_id.is_empty()
                        && crate::ui_automation::take_invoke_for(
                            ui.ctx(),
                            &row_reg_id,
                            crate::ui_automation::UiNodeSecurityClass::Public,
                            row_enabled,
                        )
                    {
                        if index == 0 {
                            let destination = parent_clamped(side, root, mount_root.as_deref());
                            if destination != root {
                                events.push(Event::Navigate(destination));
                            }
                        } else {
                            view.selection.select_one(&entry.path);
                            if entry.directory {
                                events.push(Event::Navigate(entry.path.clone()));
                            } else if entry.regular {
                                events.push(Event::Action(Action::Edit));
                            }
                        }
                    }
                    if connected && index == 0 && response.clicked() {
                        let destination = parent_clamped(side, root, mount_root.as_deref());
                        if destination != root {
                            events.push(Event::Navigate(destination));
                        }
                    }
                    
                    let row_drop_rect = egui::Rect::from_min_max(
                        egui::pos2(row.response.rect.left(), row.response.rect.top()),
                        egui::pos2(
                            ui.max_rect().right().max(response.rect.right()),
                            row.response.rect.bottom(),
                        ),
                    );
                    if connected && entry.directory {
                        zones.push(Zone {
                            side,
                            path: entry.path.clone(),
                            rect: physical_rect(ui, row_drop_rect.intersect(ui.clip_rect())),
                            endpoint: endpoint.into(),
                            viewport: ui.ctx().viewport_id(),
                            ready: true,
                        });
                    }
                    if response.clicked() && index > 0 {
                        view.selection.click(
                            &entry.path,
                            &ordered,
                            ui.input(|input| input.modifiers),
                        );
                    }
                    if response.clicked() {
                        list_focus.request_focus();
                        view.type_ahead = Default::default();
                        view.scroll_to = None;
                        view.scroll_seen.clear();
                    }
                    if response.double_clicked() && index > 0 {
                        if entry.directory {
                            events.push(Event::Navigate(entry.path.clone()));
                        } else if entry.regular {
                            events.push(Event::Action(Action::Edit));
                        }
                    }
                    if response.drag_started() && index > 0 {
                        if !view.selection.paths.contains(&entry.path) {
                            view.selection
                                .click(&entry.path, &ordered, egui::Modifiers::NONE);
                        }
                        *drag = Some(Drag {
                            side,
                            endpoint: endpoint.into(),
                            items: items(view, cache, side),
                            point: event_point(ui),
                            external: false,
                        });
                    }
                    if let Some(point) = hover_drop_point {
                        if connected
                            && entry.directory
                            && physical_rect(ui, row_drop_rect.intersect(ui.clip_rect()))
                                .contains(point)
                        {
                            highlighted_row = true;
                            ui.painter().rect_stroke(
                                row_drop_rect.shrink(0.5),
                                3.0,
                                ui.visuals().selection.stroke, egui::StrokeKind::Inside,);
                        }
                    }
                    if reveal == Some(entry.path.as_str()) {
                        response.scroll_to_me(Some(egui::Align::Center));
                        revealed = true;
                    }
                    if view.scroll_to.as_deref() == Some(entry.path.as_str())
                        && !view.scroll_seen.contains(&focus_id)
                    {
                        response.scroll_to_me(Some(egui::Align::Center));
                        view.scroll_seen.insert(focus_id);
                    }
                    if index > 0 {
                        response.context_menu(|ui| {
                            crate::ui_widgets::configure_singleline_menu(ui);
                            if !view.selection.paths.contains(&entry.path) {
                                view.selection
                                    .click(&entry.path, &ordered, egui::Modifiers::NONE);
                            }
                            let items = items(view, cache, side);
                            let entries = row_menu_entries(
                                entry,
                                &items,
                                view.selection.paths.len() == 1,
                                connected,
                                remote_available,
                                extended_operations,
                                sidebar,
                                view.can_paste,
                                side == Side::Remote,
                                view.hardlink_supported,
                            );
                            match show_row_menu(ui, &entries) {
                                Some(RowMenuAction::Open) if entry.directory => {
                                    events.push(Event::Navigate(entry.path.clone()));
                                }
                                Some(RowMenuAction::Open) => events.push(Event::Action(Action::Edit)),
                                Some(RowMenuAction::OpenTerminalHere) => {
                                    events.push(Event::OpenTerminalHere(entry.path.clone()));
                                }
                                Some(RowMenuAction::CopyPath) => {
                                    let copied = if items.len() > 1 {
                                        items
                                            .iter()
                                            .map(|item| item.path.as_str())
                                            .collect::<Vec<_>>()
                                            .join("\n")
                                    } else {
                                        entry.path.clone()
                                    };
                                    crate::ui_widgets::copy_text_with_toast(ui.ctx(), copied);
                                }
                                Some(RowMenuAction::Copy) => events.push(Event::Action(
                                    if sidebar { Action::Export } else { Action::Transfer }
                                )),
                                Some(RowMenuAction::Backup) => events.push(Event::Backup(entry.clone())),
                                Some(RowMenuAction::Operation(action)) => events.push(Event::Action(action)),
                                Some(RowMenuAction::CreateFolder) => start_create(view, side, root, cache),
                                Some(RowMenuAction::CreateFile) => start_create_kind(view, side, root, cache, true),
                                Some(RowMenuAction::Refresh) => events.push(Event::Refresh),
                                None => {}
                            }
                        });
                    } else {
                        response.context_menu(|ui| {
                            crate::ui_widgets::configure_singleline_menu(ui);
                            show_directory_background_menu(
                                ui,
                                connected,
                                extended_operations,
                                sidebar,
                                side,
                                root,
                                view,
                                cache,
                                &mut events,
                            );
                        });
                    }
                });
            }
        });
        list_focus.context_menu(|ui| {
            crate::ui_widgets::configure_singleline_menu(ui);
            show_directory_background_menu(
                ui,
                connected,
                extended_operations,
                sidebar,
                side,
                root,
                view,
                cache,
                &mut events,
            );
        });
        if view.inline.is_none() && (list_focus.clicked() || view.focus_list) {
            list_focus.request_focus();
            view.focus_list = false;
            if list_focus.clicked() {
                view.type_ahead = Default::default();
            }
        }
        let panel_hovered = ui.input(|i| {
            i.pointer
                .hover_pos()
                .is_some_and(|p| list_focus.rect.contains(p))
        });
        if connected
            && view.inline.is_none()
            && !crate::ui_dialogs::modal_is_open(ui.ctx())
            && (list_focus.has_focus() || panel_hovered)
        {
            let back_mouse = ui.input(|i| i.pointer.button_clicked(egui::PointerButton::Extra1));
            let forward_mouse = ui.input(|i| i.pointer.button_clicked(egui::PointerButton::Extra2));
            if back_mouse {
                if let Some(prev) = view.history.go_back() {
                    events.push(Event::Navigate(prev));
                }
            } else if forward_mouse {
                if let Some(next) = view.history.go_forward() {
                    events.push(Event::Navigate(next));
                }
            }
        }
        if connected
            && view.inline.is_none()
            && list_focus.has_focus()
            && !text_edit_focused(ui.ctx())
            && !egui::Popup::is_any_open(ui.ctx())
            && !crate::ui_dialogs::modal_is_open(ui.ctx())
        {
            if view.can_paste {
                egui_winit::set_remote_clipboard_capture(ui.ctx(), true);
            }
            if let Some(shortcut) =
                consume_clipboard_shortcut(ui, !selected.is_empty(), view.can_paste)
            {
                match shortcut {
                    ClipboardShortcut::CopyPath => {
                        let copied = if selected.is_empty() {
                            root.to_owned()
                        } else {
                            selected
                                .iter()
                                .map(|entry| entry.path.as_str())
                                .collect::<Vec<_>>()
                                .join("\n")
                        };
                        crate::ui_widgets::copy_text_with_toast(ui.ctx(), copied);
                    }
                    ClipboardShortcut::CopyFiles => {
                        events.push(Event::Action(Action::ClipboardCopy));
                    }
                    ClipboardShortcut::CutFiles => {
                        events.push(Event::Action(Action::ClipboardCut));
                    }
                    ClipboardShortcut::PasteFiles => {
                        events.push(Event::Action(Action::ClipboardPaste));
                    }
                }
            } else if consume_exact_key(ui, egui::Modifiers::ALT, egui::Key::ArrowLeft) {
                if let Some(prev) = view.history.go_back() {
                    events.push(Event::Navigate(prev));
                }
            } else if consume_exact_key(ui, egui::Modifiers::ALT, egui::Key::ArrowRight) {
                if let Some(next) = view.history.go_forward() {
                    events.push(Event::Navigate(next));
                }
            } else if consume_exact_key(ui, egui::Modifiers::ALT, egui::Key::ArrowUp) {
                let up = parent_clamped(side, root, mount_root.as_deref());
                if up != root {
                    events.push(Event::Navigate(up));
                }
            } else if consume_exact_key(ui, egui::Modifiers::COMMAND, egui::Key::L)
                || consume_exact_key(ui, egui::Modifiers::ALT, egui::Key::D)
            {
                view.focus_address = true;
            }
        }
        if sidebar
            && connected
            && view.inline.is_none()
            && list_focus.has_focus()
            && !text_edit_focused(ui.ctx())
            && !egui::Popup::is_any_open(ui.ctx())
            && !crate::ui_dialogs::modal_is_open(ui.ctx())
        {
            if sidebar_commands.command_enabled(PanelToolbarCommand::Delete)
                && (consume_exact_key(ui, egui::Modifiers::NONE, egui::Key::Delete)
                    || consume_exact_key(ui, egui::Modifiers::NONE, egui::Key::F8))
            {
                events.push(Event::Action(Action::Delete));
            } else if sidebar_commands.command_enabled(PanelToolbarCommand::Rename)
                && consume_exact_key(ui, egui::Modifiers::NONE, egui::Key::F2)
            {
                events.push(Event::Action(Action::Rename));
            } else if sidebar_commands.command_enabled(PanelToolbarCommand::Edit)
                && (consume_exact_key(ui, egui::Modifiers::NONE, egui::Key::F3)
                    || consume_exact_key(ui, egui::Modifiers::NONE, egui::Key::F4))
            {
                events.push(Event::Action(Action::Edit));
            } else if sidebar_commands.command_enabled(PanelToolbarCommand::Permissions)
                && consume_exact_key(ui, egui::Modifiers::ALT, egui::Key::Enter)
            {
                events.push(Event::Action(Action::Permissions));
            } else if selected.len() == 1
                && consume_exact_key(ui, egui::Modifiers::NONE, egui::Key::Enter)
            {
                if selected[0].directory {
                    events.push(Event::Navigate(selected[0].path.clone()));
                } else if selected[0].regular {
                    events.push(Event::Action(Action::Edit));
                }
            } else if consume_exact_key(ui, egui::Modifiers::COMMAND, egui::Key::A) {
                if let Some(entries) = cache.get(root) {
                    view.selection.paths =
                        entries.iter().map(|entry| entry.path.clone()).collect();
                    view.selection.anchor = entries.first().map(|entry| entry.path.clone());
                }
            } else if sidebar_commands.command_enabled(PanelToolbarCommand::Search)
                && consume_exact_key(ui, egui::Modifiers::COMMAND, egui::Key::F)
            {
                events.push(Event::Search);
            } else if sidebar_commands.command_enabled(PanelToolbarCommand::Refresh)
                && (consume_exact_key(ui, egui::Modifiers::NONE, egui::Key::F5)
                    || consume_exact_key(ui, egui::Modifiers::COMMAND, egui::Key::R))
            {
                events.push(Event::Refresh);
            } else if sidebar_commands.command_enabled(PanelToolbarCommand::NewFolder)
                && (consume_exact_key(ui, egui::Modifiers::NONE, egui::Key::F7)
                    || consume_exact_key(
                        ui,
                        egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                        egui::Key::N,
                    ))
            {
                start_create(view, side, root, cache);
            } else if sidebar_commands.command_enabled(PanelToolbarCommand::Up)
                && view.type_ahead.prefix.is_empty()
                && consume_exact_key(ui, egui::Modifiers::NONE, egui::Key::Backspace)
            {
                events.push(Event::Navigate(up_target.clone()));
            }
        }
        ui.spacing_mut().item_spacing.y = spacing;
        if !highlighted_row {
            if let Some(point) = hover_drop_point {
                if physical_rect(ui, frame_rect).contains(point) {
                    let stroke = if connected {
                        ui.visuals().selection.stroke
                    } else {
                        egui::Stroke::new(1.5_f32, egui::Color32::LIGHT_RED)
                    };
                    ui.painter().rect_stroke(frame_rect.shrink(1.0), 3.0, stroke, egui::StrokeKind::Inside);
                }
            }
        }
        if ui.input(|input| input.pointer.any_released()) && drag.is_some() {
            *release = event_point(ui).or_else(|| drag.as_ref().and_then(|drag| drag.point));
            *release_viewport = Some(ui.ctx().viewport_id());
        }
        ui.add_space((usable_bottom - ui.next_widget_position().y - footer).max(0.0));
        ui.separator();
        ui.horizontal(|ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !view.selection.paths.is_empty() {
                    ui.small(view.selection.paths.len().to_string());
                }
                if !view.type_ahead.prefix.is_empty() {
                    let badge_text = crate::tr_format!(
                        "msg.7a9fb6903ef0a689",
                        prefix = &view.type_ahead.prefix
                    );
                    egui::Frame::NONE
                        .fill(ui.visuals().selection.bg_fill.gamma_multiply(0.35))
                        .stroke(egui::Stroke::new(1.0_f32, ui.visuals().selection.stroke.color))
                        .corner_radius(3.0)
                        .inner_margin(egui::Margin::symmetric(4, 1))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 3.0;
                                if crate::ui_widgets::sized_icon_button(
                                    ui,
                                    Icon::Close,
                                    crate::i18n::text("msg.8fbe9b75cbdfbfa6"),
                                    false,
                                    true,
                                    16.0,
                                    0.0,
                                )
                                .clicked()
                                {
                                    view.type_ahead.clear();
                                }
                                ui.small(badge_text);
                            });
                        });
                }
                let response = ui
                    .allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), ui.spacing().interact_size.y),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            if side == Side::Remote {
                                ui.checkbox(follow, crate::i18n::text("msg.de4fc58f972b2d38"))
                            } else {
                                let mut disabled = false;
                                ui.add_enabled(
                                    false,
                                    egui::Checkbox::new(
                                        &mut disabled,
                                        crate::i18n::text("msg.de4fc58f972b2d38"),
                                    ),
                                )
                            }
                        },
                    )
                    .inner;
                response.on_hover_text(crate::i18n::text("msg.de4fc58f972b2d38"));
            });
        });
    });
    (events, requests, revealed)
}

fn sanitize_snapshot_path(raw: &str) -> String {
    if let Some(scheme_end) = raw.find("://") {
        let after_scheme = &raw[scheme_end + 3..];
        let authority_end = after_scheme
            .find(['/', '?', '#'])
            .unwrap_or(after_scheme.len());
        let authority = &after_scheme[..authority_end];
        if let Some((userinfo, host)) = authority.rsplit_once('@') {
            if let Some((user, _)) = userinfo.split_once(':') {
                return format!(
                    "{}{user}@{host}{}",
                    &raw[..scheme_end + 3],
                    &after_scheme[authority_end..]
                );
            }
        }
    }
    raw.to_owned()
}

impl Manager {
    pub fn export_panel_snapshot(
        &self,
        side: &str,
        limit: usize,
    ) -> crate::agent_protocol::FilesPanelSnapshot {
        let normalized = side.trim().to_ascii_lowercase();
        let parsed_side = match normalized.as_str() {
            "local" | "left" => Some(Side::Local),
            "remote" | "right" | "ssh" | "explorer" => Some(Side::Remote),
            _ => None,
        };
        let Some(side_enum) = parsed_side else {
            return crate::agent_protocol::FilesPanelSnapshot {
                side: normalized,
                path: String::new(),
                active: false,
                has_active_transfer: self.has_active_transfer(),
                total_entries: 0,
                truncated: false,
                entries: Vec::new(),
                selected_paths: Vec::new(),
            };
        };
        let (side_name, raw_path, view, mut collected) = match side_enum {
            Side::Local => {
                let path = self.local_cwd.to_string_lossy().into_owned();
                let collected: Vec<Entry> = if let Some(cached) = self.panels.local_tree.get(&path)
                {
                    cached.clone()
                } else {
                    self.local_entries
                        .iter()
                        .map(|entry| Entry {
                            path: entry.path.to_string_lossy().into_owned(),
                            name: entry.name.clone(),
                            directory: entry.directory,
                            regular: entry.regular,
                            size: Some(entry.size),
                            mode: None,
                            modified: entry.modified,
                        })
                        .collect()
                };
                ("local", path, &self.panels.local, collected)
            }
            Side::Remote => {
                let path = self.explorer_root.clone();
                let collected: Vec<Entry> = if let Some(cached) = self.tree.get(&path) {
                    cached.clone()
                } else {
                    self.remote_entries.clone()
                };
                (
                    if normalized == "explorer" {
                        "explorer"
                    } else {
                        "remote"
                    },
                    path,
                    &self.panels.remote,
                    collected,
                )
            }
        };
        collected.sort_by(|a, b| compare_entries(a, b, view.sort_column, view.sort_descending));
        let total_entries = collected.len();
        let truncated = limit < total_entries;
        let entries = collected
            .into_iter()
            .take(limit)
            .map(|entry| crate::agent_protocol::FileEntrySnapshot {
                name: entry.name,
                selected: view.selection.paths.contains(&entry.path),
                path: sanitize_snapshot_path(&entry.path),
                is_dir: entry.directory,
                size: entry.size.unwrap_or(0),
                modified_unix_secs: entry.modified,
            })
            .collect();
        let selected_paths = view
            .selection
            .paths
            .iter()
            .map(|path| sanitize_snapshot_path(path))
            .collect();
        crate::agent_protocol::FilesPanelSnapshot {
            side: side_name.to_owned(),
            path: sanitize_snapshot_path(&raw_path),
            active: self.panels.active == side_enum,
            has_active_transfer: self.has_active_transfer(),
            total_entries,
            truncated,
            entries,
            selected_paths,
        }
    }

    fn panel_picker_valid(
        &self,
        ctx: &egui::Context,
        owner: crate::ui_dialogs::OwnerIdentity,
        request: &PanelPickerRequest,
    ) -> bool {
        crate::ui_dialogs::owner_identity_live(ctx, owner)
            && self.panels.active == request.active
            && self.endpoint() == request.endpoint
            && (if request.side == Side::Local {
                self.local_cwd.to_string_lossy().into_owned()
            } else {
                self.explorer_root.clone()
            }) == request.root
    }

    pub(super) fn process_panel_picker(
        &mut self,
        ctx: &egui::Context,
        broker: &mut crate::file_picker_broker::Broker,
    ) {
        if let Some((ticket, owner, request)) = self.panels.picker.take() {
            if self.panel_picker_valid(ctx, owner, &request) {
                match ticket.try_take() {
                    None => self.panels.picker = Some((ticket, owner, request)),
                    Some(crate::file_picker_broker::Reply::Selected(selection))
                        if request.import =>
                    {
                        let (send, receive) = mpsc::channel();
                        self.local_job(move || {
                            let entries = selection
                                .paths
                                .into_iter()
                                .filter_map(|path| {
                                    let metadata = std::fs::symlink_metadata(&path).ok()?;
                                    Some(Entry {
                                        name: path.file_name()?.to_string_lossy().into_owned(),
                                        path: path.to_string_lossy().into_owned(),
                                        directory: metadata.is_dir(),
                                        regular: metadata.is_file(),
                                        size: Some(metadata.len()),
                                        mode: None,
                                        modified: None,
                                    })
                                })
                                .collect();
                            let _ = send.send(entries);
                            Ok(())
                        });
                        self.panels.picker_entries = Some((owner, request, receive));
                    }
                    Some(crate::file_picker_broker::Reply::Selected(selection)) => {
                        if let Some(path) = selection.paths.first() {
                            self.copy_items(
                                request.side,
                                request.selected,
                                Side::Local,
                                &path.to_string_lossy(),
                                &request.endpoint,
                            );
                        }
                    }
                    Some(crate::file_picker_broker::Reply::Failed(error)) => {
                        self.error = crate::i18n::phrase(
                            "msg.c6b9df78c0d73c03",
                            &[("error", error.to_string())],
                        )
                    }
                    Some(crate::file_picker_broker::Reply::Cancelled) => {}
                }
            }
        }
        if let Some((owner, request, receive)) = self.panels.picker_entries.take() {
            if self.panel_picker_valid(ctx, owner, &request) {
                match receive.try_recv() {
                    Ok(entries) => self.copy_items(
                        Side::Local,
                        entries,
                        request.side,
                        &request.root,
                        &request.endpoint,
                    ),
                    Err(mpsc::TryRecvError::Empty) => {
                        self.panels.picker_entries = Some((owner, request, receive));
                        ctx.request_repaint_after(std::time::Duration::from_millis(100));
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        self.set_file_error_phrase("msg.095fce619e13b91d");
                    }
                }
            }
        }
        if let Some(request) = self.panels.picker_request.take() {
            if let Some(owner) = crate::ui_dialogs::owner_identity(ctx, request.viewport) {
                if self.panel_picker_valid(ctx, owner, &request) {
                    broker.activate_owner(owner);
                    let picker_request = crate::file_picker::Request {
                        id: egui::Id::unique(("files-panel-picker", self.ui_namespace)),
                        owner: request.viewport,
                        title: None,
                        mode: if request.import {
                            crate::file_picker::Mode::OpenFiles
                        } else {
                            crate::file_picker::Mode::Folder
                        },
                        directory: self.local_cwd.clone(),
                        suggested_name: Default::default(),
                        filters: Vec::new(),
                    };
                    match broker.client().submit(picker_request, owner) {
                        Ok(ticket) => self.panels.picker = Some((ticket, owner, request)),
                        Err(_) => self.error = crate::i18n::text("msg.cc993a7d4be5ccd4").into(),
                    }
                }
            }
        }
    }

    pub fn process_file_pickers(
        &mut self,
        ctx: &egui::Context,
        broker: &mut crate::file_picker_broker::Broker,
    ) {
        self.local_editor.process_file_picker(ctx, broker);
        if let Some(mut commander) = self.commander.take() {
            commander.process_panel_pickers(self, ctx, broker);
            self.commander = Some(commander);
        } else {
            self.process_panel_picker(ctx, broker);
        }
    }

    pub(super) fn has_panel_focus(&self, ctx: &egui::Context) -> bool {
        self.panels.local.has_keyboard_focus(ctx) || self.panels.remote.has_keyboard_focus(ctx)
    }
    pub(super) fn focus_panel(&self, ctx: &egui::Context, side: Side) {
        let view = if side == Side::Local {
            &self.panels.local
        } else {
            &self.panels.remote
        };
        if let Some(id) = view.keyboard_ids.get(&ctx.viewport_id()) {
            ctx.memory_mut(|memory| memory.request_focus(*id));
        }
    }
    #[allow(dead_code)]
    pub(super) fn commander_header(&mut self, ui: &mut egui::Ui, side: Side) {
        let active = self.panels.active == side;
        let title = if side == Side::Local {
            crate::i18n::text("msg.9329c3a242fdaae8")
        } else {
            crate::i18n::text("msg.1174187602ab20d1")
        };
        let response = ui.add_sized(
            [ui.available_width(), 28.0],
            egui::Button::selectable(active, title),
        );
        if response.clicked() {
            self.panels.active = side;
        }
        if active {
            ui.painter().line_segment(
                [response.rect.left_bottom(), response.rect.right_bottom()],
                ui.visuals().selection.stroke,
            );
        }
    }
    fn commander_destination(&self, side: Side) -> Option<PanelCommandTarget> {
        if self.external_mode {
            return None;
        }
        if side == Side::Local {
            (self.connected && !self.explorer_root.is_empty()).then(|| PanelCommandTarget {
                panel_label: crate::i18n::text("msg.1174187602ab20d1").to_owned(),
                path: self.explorer_root.clone(),
            })
        } else {
            let path = self.local_cwd.to_string_lossy().into_owned();
            (!path.is_empty()).then(|| PanelCommandTarget {
                panel_label: crate::i18n::text("msg.9329c3a242fdaae8").to_owned(),
                path,
            })
        }
    }

    pub(super) fn commander_toolbar(&mut self, ui: &mut egui::Ui) {
        if (!ui.ctx().egui_wants_keyboard_input() || self.has_panel_focus(ui.ctx()))
            && !crate::ui_dialogs::modal_is_open(ui.ctx())
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Tab))
        {
            self.panels.active = if self.panels.active == Side::Local {
                Side::Remote
            } else {
                Side::Local
            };
            self.focus_panel(ui.ctx(), self.panels.active);
        }
        let side = self.panels.active;
        let connected = side == Side::Local || self.connected;
        let root = if side == Side::Local {
            self.local_cwd.to_string_lossy().into_owned()
        } else {
            self.explorer_root.clone()
        };
        let selected = self.selected_items(side);
        
        
        let mut action = None;
        let mut search = false;
        let mut create = false;
        let mut create_file = false;
        let mut refresh = false;
        let mut up = false;
        let mut select_all = false;
        let mut navigate_to: Option<String> = None;
        let mount_root = if side == Side::Local {
            self.panels.local.local_mount_root.clone()
        } else {
            None
        };
        let up_target = parent_clamped(side, &root, mount_root.as_deref());
        let other_panel_available = if self.external_mode {
            self.external_target && connected
        } else {
            self.connected
        };
        let cmd_ctx = PanelCommandContext {
            side,
            sidebar: false,
            connected,
            has_parent: up_target != root,
            selected: &selected,
            other_panel_available,
            extended_operations: !self.ftp_mode || side == Side::Local,
            external_mode: self.external_mode,
            external_target: self.external_target,
            audit_enabled: self.can_audit_active_panel(side),
            destination: self.commander_destination(side),
        };
        let specs = cmd_ctx.toolbar_specs();
        
        let mut request_compare = false;
        let mut request_audit = false;
        ui.horizontal_wrapped(|ui| {
            for spec in &specs {
                if spec.separator_before {
                    paint_toolbar_group_separator(ui);
                }
                let response = icon_button(ui, spec.icon, &spec.tooltip, false, spec.enabled);
                
                if response.clicked() {
                    match spec.command {
                        PanelToolbarCommand::Up => up = true,
                        PanelToolbarCommand::Refresh => refresh = true,
                        PanelToolbarCommand::Search => search = true,
                        PanelToolbarCommand::Edit => action = Some(Action::Edit),
                        PanelToolbarCommand::Transfer => action = Some(Action::Transfer),
                        PanelToolbarCommand::Move => action = Some(Action::Move),
                        PanelToolbarCommand::Rename => action = Some(Action::Rename),
                        PanelToolbarCommand::Delete => action = Some(Action::Delete),
                        PanelToolbarCommand::Compress => action = Some(Action::Compress),
                        PanelToolbarCommand::Extract => action = Some(Action::Extract),
                        PanelToolbarCommand::Permissions => action = Some(Action::Permissions),
                        PanelToolbarCommand::NewFolder => create = true,
                        PanelToolbarCommand::NewFile => create_file = true,
                        PanelToolbarCommand::SelectAll => select_all = true,
                        PanelToolbarCommand::Compare => request_compare = true,
                        PanelToolbarCommand::AuditDisk => request_audit = true,
                        PanelToolbarCommand::Import | PanelToolbarCommand::Export => {}
                    }
                }
            }
        });
        if request_compare {
            ui.ctx().data_mut(|d| {
                d.insert_temp(egui::Id::unique("commander-compare-request"), true);
            });
        }
        if request_audit {
            self.request_troy_audit_for_side(ui.ctx(), side);
        }
        let active_inline = if side == Side::Local {
            self.panels.local.inline.is_some()
        } else {
            self.panels.remote.inline.is_some()
        };
        let endpoint = self.endpoint();
        let can_paste = self.panels.clipboard.as_ref().is_some_and(|clip| {
            clipboard_can_paste(
                clip,
                side,
                &endpoint,
                self.connected,
                self.external_mode,
                self.external_target,
            )
        });
        let can_handle_keys = !active_inline
            && !text_edit_focused(ui.ctx())
            && !egui::Popup::is_any_open(ui.ctx())
            && (!ui.ctx().egui_wants_keyboard_input() || self.has_panel_focus(ui.ctx()))
            && !crate::ui_dialogs::modal_is_open(ui.ctx());
        egui_winit::set_remote_clipboard_capture(ui.ctx(), connected && can_handle_keys && can_paste);
        if can_handle_keys {
            for (key, command, enabled) in [
                (
                    egui::Key::F2,
                    Action::Rename,
                    cmd_ctx.command_enabled(PanelToolbarCommand::Rename),
                ),
                (
                    egui::Key::F3,
                    Action::Edit,
                    cmd_ctx.command_enabled(PanelToolbarCommand::Edit),
                ),
                (
                    egui::Key::F4,
                    Action::Edit,
                    cmd_ctx.command_enabled(PanelToolbarCommand::Edit),
                ),
                (
                    egui::Key::F5,
                    Action::Transfer,
                    cmd_ctx.command_enabled(PanelToolbarCommand::Transfer),
                ),
                (
                    egui::Key::F6,
                    Action::Move,
                    cmd_ctx.command_enabled(PanelToolbarCommand::Move),
                ),
                (
                    egui::Key::F8,
                    Action::Delete,
                    cmd_ctx.command_enabled(PanelToolbarCommand::Delete),
                ),
                (
                    egui::Key::Delete,
                    Action::Delete,
                    cmd_ctx.command_enabled(PanelToolbarCommand::Delete),
                ),
            ] {
                if enabled && consume_exact_key(ui, egui::Modifiers::NONE, key) {
                    action = Some(command);
                }
            }
            if connected {
                let now = ui.input(|input| input.time);
                let viewport_id = ui.ctx().viewport_id();
                let active_type_ahead = {
                    let view = if side == Side::Local {
                        &mut self.panels.local
                    } else {
                        &mut self.panels.remote
                    };
                    if view.last_root != root {
                        view.type_ahead.clear();
                    }
                    let scope = view.keyboard_ids.get(&viewport_id).copied();
                    view.type_ahead.expire(now, scope);
                    if !view.has_keyboard_focus(ui.ctx()) {
                        view.type_ahead.clear();
                    }
                    !view.type_ahead.prefix.is_empty()
                };
                if active_type_ahead
                    && consume_exact_key(ui, egui::Modifiers::NONE, egui::Key::Escape)
                {
                    let view = if side == Side::Local {
                        &mut self.panels.local
                    } else {
                        &mut self.panels.remote
                    };
                    view.type_ahead.clear();
                    self.focus_panel(ui.ctx(), side);
                } else if consume_exact_key(ui, egui::Modifiers::ALT, egui::Key::Enter) {
                    if cmd_ctx.command_enabled(PanelToolbarCommand::Permissions) {
                        action = Some(Action::Permissions);
                    }
                } else if consume_exact_key(ui, egui::Modifiers::SHIFT, egui::Key::Enter) {
                } else if let Some(shortcut) =
                    consume_clipboard_shortcut(ui, !selected.is_empty(), can_paste)
                {
                    match shortcut {
                        ClipboardShortcut::CopyPath => {
                            let copied = if selected.is_empty() {
                                root.clone()
                            } else {
                                selected
                                    .iter()
                                    .map(|entry| entry.path.as_str())
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            };
                            crate::ui_widgets::copy_text_with_toast(ui.ctx(), copied);
                        }
                        ClipboardShortcut::CopyFiles => {
                            action = Some(Action::ClipboardCopy);
                        }
                        ClipboardShortcut::CutFiles => {
                            action = Some(Action::ClipboardCut);
                        }
                        ClipboardShortcut::PasteFiles => {
                            action = Some(Action::ClipboardPaste);
                        }
                    }
                } else if selected.len() == 1
                    && consume_exact_key(ui, egui::Modifiers::NONE, egui::Key::Enter)
                {
                    if selected[0].directory {
                        navigate_to = Some(selected[0].path.clone());
                    } else if selected[0].regular {
                        action = Some(Action::Edit);
                    }
                }
                if consume_exact_key(ui, egui::Modifiers::ALT, egui::Key::ArrowLeft) {
                    let view = if side == Side::Local {
                        &mut self.panels.local
                    } else {
                        &mut self.panels.remote
                    };
                    if let Some(prev) = view.history.go_back() {
                        navigate_to = Some(prev);
                    }
                } else if consume_exact_key(ui, egui::Modifiers::ALT, egui::Key::ArrowRight) {
                    let view = if side == Side::Local {
                        &mut self.panels.local
                    } else {
                        &mut self.panels.remote
                    };
                    if let Some(next) = view.history.go_forward() {
                        navigate_to = Some(next);
                    }
                } else if cmd_ctx.command_enabled(PanelToolbarCommand::Up)
                    && consume_exact_key(ui, egui::Modifiers::ALT, egui::Key::ArrowUp)
                {
                    up = true;
                } else if consume_exact_key(ui, egui::Modifiers::COMMAND, egui::Key::L)
                    || consume_exact_key(ui, egui::Modifiers::ALT, egui::Key::D)
                {
                    let view = if side == Side::Local {
                        &mut self.panels.local
                    } else {
                        &mut self.panels.remote
                    };
                    view.focus_address = true;
                }
                search |= cmd_ctx.command_enabled(PanelToolbarCommand::Search)
                    && consume_exact_key(ui, egui::Modifiers::COMMAND, egui::Key::F);
                create |= cmd_ctx.command_enabled(PanelToolbarCommand::NewFolder)
                    && (consume_exact_key(ui, egui::Modifiers::NONE, egui::Key::F7)
                        || consume_exact_key(
                            ui,
                            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                            egui::Key::N,
                        ));
                if !active_type_ahead && cmd_ctx.command_enabled(PanelToolbarCommand::Up) {
                    up |= consume_exact_key(ui, egui::Modifiers::NONE, egui::Key::Backspace);
                }
                refresh |= cmd_ctx.command_enabled(PanelToolbarCommand::Refresh)
                    && consume_exact_key(ui, egui::Modifiers::COMMAND, egui::Key::R);
                select_all |= cmd_ctx.command_enabled(PanelToolbarCommand::SelectAll)
                    && consume_exact_key(ui, egui::Modifiers::COMMAND, egui::Key::A);
            }
        }
        if search {
            self.open_name_search(side, &root);
        }
        if create {
            if side == Side::Local {
                start_create(&mut self.panels.local, side, &root, &self.panels.local_tree);
            } else {
                start_create(&mut self.panels.remote, side, &root, &self.tree);
            }
        }
        if create_file {
            if side == Side::Local {
                start_create_kind(
                    &mut self.panels.local,
                    side,
                    &root,
                    &self.panels.local_tree,
                    true,
                );
            } else {
                start_create_kind(&mut self.panels.remote, side, &root, &self.tree, true);
            }
        }
        if select_all {
            let cache = if side == Side::Local {
                &self.panels.local_tree
            } else {
                &self.tree
            };
            let paths = cache
                .get(&root)
                .into_iter()
                .flatten()
                .map(|entry| entry.path.clone())
                .collect();
            let view = if side == Side::Local {
                &mut self.panels.local
            } else {
                &mut self.panels.remote
            };
            view.selection.paths = paths;
        }
        if refresh {
            if side == Side::Local {
                self.panels.local_tree.clear();
                self.local_list(self.local_cwd.clone());
            } else {
                self.tree.clear();
                self.remote_list(root.clone());
            }
        }
        if let Some(path) = navigate_to {
            if side == Side::Local {
                self.panels.local.address = path.clone();
                self.panels.local.selection = Default::default();
                self.local_list(PathBuf::from(path));
            } else {
                self.explorer_root = path.clone();
                self.panels.remote.address = path.clone();
                self.remote_list(path);
            }
        }
        if up && up_target != root {
            if side == Side::Local {
                self.panels.local.address = up_target.clone();
                self.local_list(PathBuf::from(up_target));
            } else {
                self.explorer_root = up_target.clone();
                self.panels.remote.address = up_target.clone();
                self.remote_list(up_target);
            }
        }
        if let Some(action) = action {
            self.panel_action(side, action, &root, ui.ctx().viewport_id());
        }
    }
    pub fn begin_file_frame(&mut self, ctx: &egui::Context) {
        self.panels.context = Some(ctx.clone());
        self.panels.zones.clear();
        self.panels.seen_external.clear();
        self.panels.windows.clear();
        if ctx.input(|input| input.pointer.any_pressed()) && self.panels.native_export.is_none() {
            self.panels.drag = None;
            self.panels.release = None;
            self.panels.release_viewport = None;
        }
        if crate::ui_dialogs::modal_is_open(ctx) {
            self.panels.drag = None;
            self.panels.release = None;
            self.panels.release_viewport = None;
        }
        self.poll_local_work();
        self.poll_native_export(ctx);
        if let Some(commander) = &mut self.commander {
            commander.poll_native_exports(ctx);
        }
        let mut waiting_creates = Vec::new();
        for create in std::mem::take(&mut self.panels.created_local) {
            match create.receive.try_recv() {
                Ok(Ok(path)) => {
                    if create.root == self.local_cwd.to_string_lossy() {
                        let target = path.to_string_lossy().into_owned();
                        self.panels
                            .local
                            .created(target.clone(), Side::Local, &create.root);
                        let directory = parent(Side::Local, &target);
                        self.panels.local_tree.remove(&directory);
                        self.local_request(PathBuf::from(directory), false);
                        if create.file {
                            self.local_editor.open_path(path);
                        }
                    }
                }
                Ok(Err(error)) => self.error = error,
                Err(mpsc::TryRecvError::Empty) => waiting_creates.push(create),
                Err(_) => self.error = crate::i18n::text("msg.35459931dce41d78").into(),
            }
        }
        self.panels.created_local = waiting_creates;
        self.poll_remote_creates();
    }

    pub(super) fn poll_remote_creates(&mut self) {
        let endpoint = self.endpoint();
        let mut waiting_remote = Vec::new();
        for create in std::mem::take(&mut self.panels.created_remote) {
            if create.endpoint != endpoint || create.root != self.explorer_root {
                continue;
            }
            match self.jobs.iter().find(|job| job.id == create.id) {
                Some(job) if !job.finished => waiting_remote.push(create),
                Some(job) if job.succeeded && !job.cancel.load(Ordering::Relaxed) => {
                    self.panels
                        .remote
                        .created(create.path.clone(), Side::Remote, &create.root);
                    let directory = parent(Side::Remote, &create.path);
                    self.tree.remove(&directory);
                    if let Some(id) = self.queue(
                        Operation::List(directory.clone()),
                        crate::i18n::text("msg.f5219cdd35a06958").into(),
                        false,
                    ) {
                        self.tree_requests.insert(id, directory.clone());
                        self.tree_loading.insert(directory);
                    }
                }
                _ => {}
            }
        }
        self.panels.created_remote = waiting_remote;
    }
    pub fn terminal_drop_zone(&mut self, ui: &egui::Ui, rect: egui::Rect, terminal: u64) {
        remember_window(ui, &mut self.panels.windows);
        if !self.connected || self.active_terminal != Some(terminal) {
            return;
        }
        let path = self
            .terminal_path
            .clone()
            .filter(|path| !path.is_empty())
            .unwrap_or_else(|| self.remote_cwd.clone());
        if path.is_empty() {
            return;
        }
        self.panels.zones.push(Zone {
            side: Side::Remote,
            path,
            rect: physical_rect(ui, rect),
            endpoint: self.endpoint(),
            viewport: ui.ctx().viewport_id(),
            ready: true,
        });
        if let Some(error) = external_drop(
            ui,
            &mut self.panels.drag,
            &mut self.panels.release,
            &mut self.panels.release_viewport,
            &mut self.panels.seen_external,
            Some(rect),
        ) {
            self.clear_file_error();
            self.error = error;
        }
        if let Some(point) = event_point(ui) {
            if let Some(drag) = &mut self.panels.drag {
                drag.point = Some(point);
            }
        }
        if ui.input(|input| input.pointer.any_released()) && self.panels.drag.is_some() {
            self.panels.release =
                drop_point(ui).or_else(|| self.panels.drag.as_ref().and_then(|drag| drag.point));
            self.panels.release_viewport = Some(ui.ctx().viewport_id());
        }
        let external_hover = ui.input(|input| !input.raw.hovered_files.is_empty());
        if self.panels.drag.is_some() || external_hover {
            let pointer_hover = ui.input(|input| {
                input
                    .pointer
                    .hover_pos()
                    .or_else(|| input.pointer.latest_pos())
                    .is_some_and(|pos| rect.contains(pos))
            });
            if pointer_hover {
                let accent = ui.visuals().selection.stroke.color;
                ui.painter().rect(
                    rect.shrink(1.0),
                    4.0,
                    accent.gamma_multiply(0.08),
                    egui::Stroke::new(2.0, accent.gamma_multiply(0.85)),
                    egui::StrokeKind::Inside,
                );
            }
        }
    }
    pub(super) fn active_endpoint(&self) -> Option<Endpoint> {
        self.transport_endpoint
            .clone()
            .or_else(|| self.active_profile.as_ref().map(Endpoint::from_profile))
    }
    pub(crate) fn has_active_connection(&self) -> bool {
        self.connection.is_some()
            || self.commander.as_ref().is_some_and(Commander::has_active_connection)
    }
    pub(crate) fn has_active_transfer(&self) -> bool {
        self.connecting
            || self.jobs.iter().any(|job| !job.finished)
            || !self.panels.queue.is_empty()
            || !self.panels.local_copies.is_empty()
            || self.panels.drag.is_some()
            || self.panels.native_export.is_some()
            || self
                .commander
                .as_ref()
                .is_some_and(Commander::has_active_transfer)
    }
    fn endpoint(&self) -> String {
        self.active_endpoint()
            .map(|endpoint| {
                format!(
                    "{}:{}:{}",
                    serde_json::to_string(&endpoint).unwrap_or_default(),
                    self.active_terminal.unwrap_or(0),
                    self.connection_epoch
                )
            })
            .unwrap_or_default()
    }
    pub(super) fn has_active_local_work(&self) -> bool {
        self.panels.work.is_some()
            || !self.panels.queue.is_empty()
            || !self.panels.local_copies.is_empty()
    }
    
    pub(super) fn local_job(&mut self, work: impl FnOnce() -> Result<()> + Send + 'static) {
        self.panels.queue.push_back(Box::new(work));
    }
    fn local_copy(
        &mut self,
        expected_bytes: u64,
        file_name: String,
        work: impl FnOnce(&LocalCopy) -> Result<()> + Send + 'static,
    ) {
        let mut copy = LocalCopy::default();
        copy.expected_bytes = expected_bytes;
        copy.file_name = file_name;
        let copy = Arc::new(copy);
        self.panels.local_copies.push_back(copy.clone());
        self.local_job(move || {
            let result = work(&copy);
            copy.finished.store(true, Ordering::Release);
            result
        });
    }
    fn poll_local_work(&mut self) {
        self.panels.local_copies.retain(|copy| {
            if copy.finished.load(Ordering::Acquire) {
                let (done, total) = copy.progress.amounts();
                let chunk = done.max(total).max(copy.expected_bytes);
                self.panels.local_copy_batch_done =
                    self.panels.local_copy_batch_done.saturating_add(chunk);
                if !copy.cancel.load(Ordering::Acquire) {
                    self.panels.copy_overlay.completed_local_count = self
                        .panels
                        .copy_overlay
                        .completed_local_count
                        .saturating_add(1);
                    self.panels.copy_overlay.completed_local_bytes = self
                        .panels
                        .copy_overlay
                        .completed_local_bytes
                        .saturating_add(chunk);
                    if !copy.file_name.trim().is_empty() {
                        self.panels.copy_overlay.completed_local_last_file =
                            copy.file_name.clone();
                    }
                }
                false
            } else {
                true
            }
        });
        if self.panels.local_copies.is_empty() {
            self.panels.local_copy_batch_done = 0;
        }
        if let Some(receiver) = &self.panels.work {
            let result = match receiver.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(_) => Some(Err(anyhow::anyhow!(crate::i18n::text(
                    "msg.095fce619e13b91d"
                )))),
            };
            if let Some(result) = result {
                self.panels.work = None;
                match result {
                    Ok(()) => {
                        if let Some((epoch, done)) = self.panels.pending_cut_clear.as_ref() {
                            if done.load(Ordering::Acquire) {
                                let epoch = *epoch;
                                self.panels.pending_cut_clear = None;
                                if self
                                    .panels
                                    .clipboard
                                    .as_ref()
                                    .is_some_and(|clip| clip.epoch == epoch)
                                {
                                    self.panels.clipboard = None;
                                    self.panels.cleared_clipboard_epoch = Some(epoch);
                                }
                            }
                        }
                    }
                    Err(error) => {
                        if let Some((_, done)) = self.panels.pending_cut_clear.as_ref() {
                            if !done.load(Ordering::Acquire) {
                                self.panels.pending_cut_clear = None;
                            }
                        }
                        self.set_file_error_detail(FileError::LocalOperation(error));
                    }
                }
                self.refresh_local_in_place();
            }
        }
        if self.panels.work.is_none() {
            if let Some(work) = self.panels.queue.pop_front() {
                let (send, receive) = mpsc::channel();
                thread::spawn(move || {
                    let _ = send.send(work());
                });
                self.panels.work = Some(receive);
            }
        }
    }
    pub(super) fn refresh_local_in_place(&mut self) {
        let expanded: Vec<String> = self.panels.local.expanded.iter().cloned().collect();
        self.local_list(self.local_cwd.clone());
        for path in expanded {
            if self.panels.local.pending.insert(path.clone()) {
                self.local_request(PathBuf::from(path), false);
            }
        }
    }

    pub(super) fn refresh_remote_in_place(&mut self) {
        let root = if self.explorer_root.is_empty() {
            self.remote_cwd.clone()
        } else {
            self.explorer_root.clone()
        };
        let mut paths = Vec::with_capacity(self.panels.remote.expanded.len() + 1);
        if !root.is_empty() {
            paths.push(root.clone());
        }
        for path in &self.panels.remote.expanded {
            if !paths.contains(path) {
                paths.push(path.clone());
            }
        }
        for path in paths {
            if !self.tree_loading.contains(&path) {
                if let Some(id) = self.queue(
                    Operation::List(path.clone()),
                    crate::i18n::text("msg.662a6c19acdfe36c").into(),
                    false,
                ) {
                    self.tree_requests.insert(id, path.clone());
                    self.tree_loading.insert(path);
                }
            }
        }
    }

    pub(crate) fn explorer_has_focus(&self, ctx: &egui::Context) -> bool {
        self.panels.remote.has_keyboard_focus(ctx)
    }

    pub(super) fn panel_has_focus(&self, ctx: &egui::Context, side: Side) -> bool {
        match side {
            Side::Remote => self.panels.remote.has_keyboard_focus(ctx),
            Side::Local => self.panels.local.has_keyboard_focus(ctx),
        }
    }

    pub fn wants_clipboard_paste_capture(&self, ctx: &egui::Context) -> bool {
        if crate::ui_dialogs::modal_is_open(ctx)
            || text_edit_focused(ctx)
            || egui::Popup::is_any_open(ctx)
        {
            return false;
        }
        let side_ready = |view: &View, connected: bool| {
            connected
                && view.inline.is_none()
                && view.can_paste
                && view.has_keyboard_focus(ctx)
        };
        side_ready(&self.panels.remote, self.connected) || side_ready(&self.panels.local, true)
    }

    fn sample_copy_speed(&mut self, task_id: u64, completed_bytes: u64, running: bool) -> f64 {
        let now = std::time::Instant::now();
        if !running {
            self.panels.copy_overlay.speed_samples.remove(&task_id);
            return 0.0;
        }
        let entry = self
            .panels
            .copy_overlay
            .speed_samples
            .entry(task_id)
            .or_insert((completed_bytes, now, 0.0));
        let dt = now.saturating_duration_since(entry.1).as_secs_f64();
        if dt >= 0.25 {
            let delta = completed_bytes.saturating_sub(entry.0) as f64;
            let inst = delta / dt;
            entry.2 = if entry.2 <= 0.1 {
                inst
            } else {
                entry.2 * 0.65 + inst * 0.35
            };
            entry.0 = completed_bytes;
            entry.1 = now;
        }
        entry.2
    }

    fn copy_connection_name(&self) -> String {
        if let Some(profile) = self.active_profile.as_ref() {
            let name = profile.name.trim();
            if !name.is_empty() {
                return name.to_owned();
            }
            let host = profile.host.trim();
            if !host.is_empty() {
                return host.to_owned();
            }
        }
        if let Some(label) = self.panels.local.mount_label.as_deref() {
            let trimmed = label.trim();
            if !trimmed.is_empty() {
                return trimmed.to_owned();
            }
        }
        String::new()
    }

    fn format_copy_file_label(connection_name: &str, file_name: &str) -> String {
        let conn = connection_name.trim();
        let file = file_name.trim();
        if !conn.is_empty() && !file.is_empty() {
            if file.starts_with(conn) {
                file.to_owned()
            } else {
                format!("{conn} · {file}")
            }
        } else if !file.is_empty() {
            file.to_owned()
        } else {
            conn.to_owned()
        }
    }

    fn show_copy_tasks_overlay(&mut self, ctx: &egui::Context) {
        if self.external_transfer_active {
            return;
        }
        let frame_nr = ctx.cumulative_frame_nr();
        let vp_id = ctx.viewport_id();
        if self.panels.copy_overlay.last_painted_frame == frame_nr
            && self.panels.copy_overlay.last_painted_viewport == Some(vp_id)
        {
            return;
        }
        self.panels.copy_overlay.last_painted_frame = frame_nr;
        self.panels.copy_overlay.last_painted_viewport = Some(vp_id);

        let connection_name = self.copy_connection_name();
        let mut tasks: Vec<troy_platform::TaskProgressSnapshot> = Vec::new();

        // 1. Remote copy jobs (uploads, downloads, remote-to-remote copies), grouped by batch_id
        struct CopyJobSnap {
            id: u64,
            batch_id: Option<u64>,
            label: String,
            item: String,
            done: u64,
            expected_total: u64,
            fdone: u64,
            ftotal: u64,
            finished: bool,
            succeeded: bool,
        }

        let copy_jobs: Vec<CopyJobSnap> = self
            .jobs
            .iter()
            .filter(|j| {
                j.copying && !self.panels.copy_overlay.dismissed_job_ids.contains(&j.id)
            })
            .map(|j| {
                let (done, total) = j.copy_amounts();
                let (fdone, ftotal) = j.file_amounts();
                CopyJobSnap {
                    id: j.id,
                    batch_id: j.batch_id,
                    label: j.label.clone(),
                    item: j.item.clone().unwrap_or_default(),
                    done,
                    expected_total: total.max(j.expected_bytes),
                    fdone,
                    ftotal,
                    finished: j.finished,
                    succeeded: j.succeeded,
                }
            })
            .collect();

        let mut grouped: Vec<(Option<u64>, Vec<CopyJobSnap>)> = Vec::new();
        for snap in copy_jobs {
            if let Some(bid) = snap.batch_id {
                if let Some((_, bucket)) = grouped.iter_mut().find(|(k, _)| *k == Some(bid)) {
                    bucket.push(snap);
                    continue;
                }
                grouped.push((Some(bid), vec![snap]));
            } else {
                grouped.push((None, vec![snap]));
            }
        }

        for (batch_id, group) in grouped {
            let Some(first) = group.first() else {
                continue;
            };
            let task_id = match batch_id {
                Some(bid) => BATCH_COPY_OVERLAY_TASK_ID_MASK | bid,
                None => first.id,
            };
            let running = group.iter().any(|g| !g.finished);
            let all_succeeded = group.iter().all(|g| g.finished && g.succeeded);
            let status = if running {
                troy_platform::TaskStatus::Running
            } else if all_succeeded {
                troy_platform::TaskStatus::Completed
            } else {
                troy_platform::TaskStatus::Cancelled
            };
            let mut total_bytes = 0u64;
            let mut completed_bytes = 0u64;
            let mut completed_files = 0usize;
            for g in &group {
                let item_total = if g.finished && g.succeeded {
                    g.done.max(g.expected_total)
                } else {
                    g.expected_total.max(g.done)
                };
                let item_done = if g.finished && g.succeeded {
                    completed_files += 1;
                    item_total
                } else {
                    g.done.min(item_total)
                };
                total_bytes = total_bytes.saturating_add(item_total);
                completed_bytes = completed_bytes.saturating_add(item_done);
            }
            let speed = self.sample_copy_speed(task_id, completed_bytes, running);
            let eta_secs = if running && speed > 1.0 && total_bytes > completed_bytes {
                Some((total_bytes - completed_bytes) as f64 / speed)
            } else {
                None
            };
            let active = group
                .iter()
                .find(|g| !g.finished)
                .or_else(|| group.last())
                .unwrap_or(first);
            let raw_file = if !active.item.trim().is_empty() {
                active.item.trim().to_owned()
            } else {
                active.label.trim().to_owned()
            };
            let current_file_name = Self::format_copy_file_label(&connection_name, &raw_file);
            let title = if group.len() > 1 {
                let action_title = crate::i18n::text("msg.cde00b19a4f7e08b");
                if !connection_name.is_empty() {
                    format!("{connection_name} · {action_title}")
                } else {
                    action_title.to_owned()
                }
            } else if first.label.trim().is_empty() {
                connection_name.clone()
            } else if !connection_name.is_empty() && !first.label.contains(&connection_name) {
                format!("{connection_name} · {}", first.label)
            } else {
                first.label.clone()
            };
            let (current_file_bytes, current_file_total) = if !running && all_succeeded {
                (completed_bytes, total_bytes)
            } else {
                (active.fdone, active.ftotal)
            };
            tasks.push(troy_platform::TaskProgressSnapshot {
                id: task_id,
                title,
                source_scope: (!connection_name.is_empty()).then(|| connection_name.clone()),
                kind: troy_platform::TaskKindSummary::BackupCopy {
                    target_path: PathBuf::from(&self.remote_cwd),
                },
                status,
                total_bytes,
                completed_bytes,
                buffered_bytes: 0,
                ram_batch_active: false,
                total_files: group.len(),
                completed_files,
                skipped_files: 0,
                current_file_name,
                current_file_bytes,
                current_file_total,
                speed_bytes_per_sec: speed,
                eta_secs,
            });
        }

        // 2. Local panel copies
        let local_conn_label = self
            .panels
            .local
            .mount_label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| crate::troy_audit::strings::protocol_mode_local().to_owned());
        if let Some(current) = self.panels.local_copies.front() {
            let (fdone, ftotal) = current.progress.file_amounts();
            let current_raw = if !current.file_name.trim().is_empty() {
                current.file_name.clone()
            } else {
                self.local_cwd.display().to_string()
            };
            let current_file_name = Self::format_copy_file_label(&local_conn_label, &current_raw);
            let mut total_done = self.panels.local_copy_batch_done;
            let mut total_bytes = self.panels.local_copy_batch_done;
            for copy in &self.panels.local_copies {
                let (d, t) = copy.progress.amounts();
                let exp = if t > 0 { t } else { copy.expected_bytes };
                total_done = total_done.saturating_add(d);
                total_bytes = total_bytes.saturating_add(exp);
            }
            total_bytes = total_bytes.max(total_done);
            let speed = self.sample_copy_speed(LOCAL_COPY_OVERLAY_TASK_ID, total_done, true);
            let eta_secs = if speed > 1.0 && total_bytes > total_done {
                Some((total_bytes - total_done) as f64 / speed)
            } else {
                None
            };
            tasks.push(troy_platform::TaskProgressSnapshot {
                id: LOCAL_COPY_OVERLAY_TASK_ID,
                title: crate::i18n::text("msg.cde00b19a4f7e08b").to_string(),
                source_scope: Some(local_conn_label),
                kind: troy_platform::TaskKindSummary::BackupCopy {
                    target_path: self.local_cwd.clone(),
                },
                status: troy_platform::TaskStatus::Running,
                total_bytes,
                completed_bytes: total_done,
                buffered_bytes: 0,
                ram_batch_active: false,
                total_files: self.panels.local_copies.len(),
                completed_files: 0,
                skipped_files: 0,
                current_file_name,
                current_file_bytes: fdone,
                current_file_total: ftotal,
                speed_bytes_per_sec: speed,
                eta_secs,
            });
        } else if self.panels.copy_overlay.completed_local_count > 0 {
            let bytes_done = self.panels.copy_overlay.completed_local_bytes;
            let last_raw = if !self.panels.copy_overlay.completed_local_last_file.trim().is_empty() {
                self.panels.copy_overlay.completed_local_last_file.clone()
            } else {
                self.local_cwd.display().to_string()
            };
            let current_file_name = Self::format_copy_file_label(&local_conn_label, &last_raw);
            tasks.push(troy_platform::TaskProgressSnapshot {
                id: LOCAL_COPY_OVERLAY_TASK_ID,
                title: crate::i18n::text("msg.cde00b19a4f7e08b").to_string(),
                source_scope: Some(local_conn_label),
                kind: troy_platform::TaskKindSummary::BackupCopy {
                    target_path: self.local_cwd.clone(),
                },
                status: troy_platform::TaskStatus::Completed,
                total_bytes: bytes_done,
                completed_bytes: bytes_done,
                buffered_bytes: 0,
                ram_batch_active: false,
                total_files: self.panels.copy_overlay.completed_local_count,
                completed_files: self.panels.copy_overlay.completed_local_count,
                skipped_files: 0,
                current_file_name,
                current_file_bytes: bytes_done,
                current_file_total: bytes_done,
                speed_bytes_per_sec: 0.0,
                eta_secs: None,
            });
        }

        if tasks.is_empty() {
            return;
        }

        let mut agg = troy_platform::AggregateTaskProgress::default();
        for t in &tasks {
            if t.status.is_active_or_queued() {
                agg.active_count += 1;
                agg.speed_bytes_per_sec += t.speed_bytes_per_sec;
            }
            agg.total_bytes = agg.total_bytes.saturating_add(t.total_bytes);
            agg.completed_bytes = agg.completed_bytes.saturating_add(t.completed_bytes);
        }
        agg.remaining_bytes = agg.total_bytes.saturating_sub(agg.completed_bytes);
        if agg.speed_bytes_per_sec > 1.0 && agg.remaining_bytes > 0 {
            agg.eta_secs = Some(agg.remaining_bytes as f64 / agg.speed_bytes_per_sec);
        }

        let snapshot = troy_platform::TaskQueueSnapshot { tasks, aggregate: agg };
        let palette = crate::troy_audit::window::quasar_troy_palette(ctx, false);
        let mut pos_changed = false;
        let overlay_ctx = troy_ui::TaskOverlayContext {
            streamer_mode: false,
            skipped_items: None,
            hide_pause: true,
            hide_restore: true,
        };
        let actions = troy_ui::show_task_queue_overlay_with_context(
            ctx,
            &snapshot,
            troy_model::SizeUnit::Iec,
            &palette,
            &mut self.panels.copy_overlay.saved_pos,
            &mut pos_changed,
            &crate::troy_audit::strings::QuasarTroyStrings,
            &overlay_ctx,
        );

        for action in actions {
            match action {
                troy_ui::TaskQueueAction::Cancel(id) => {
                    if id == LOCAL_COPY_OVERLAY_TASK_ID {
                        for copy in &self.panels.local_copies {
                            copy.cancel.store(true, Ordering::Relaxed);
                        }
                    } else if (id & BATCH_COPY_OVERLAY_TASK_ID_MASK) != 0 {
                        let bid = id & !BATCH_COPY_OVERLAY_TASK_ID_MASK;
                        for job in &self.jobs {
                            if job.batch_id == Some(bid) && !job.finished {
                                job.cancel.store(true, Ordering::Relaxed);
                            }
                        }
                    } else if let Some(job) = self.jobs.iter().find(|j| j.id == id) {
                        job.cancel.store(true, Ordering::Relaxed);
                    }
                }
                troy_ui::TaskQueueAction::RequestCancelAll => {
                    for job in &self.jobs {
                        if job.copying && !job.finished {
                            job.cancel.store(true, Ordering::Relaxed);
                        }
                    }
                    for copy in &self.panels.local_copies {
                        copy.cancel.store(true, Ordering::Relaxed);
                    }
                }
                troy_ui::TaskQueueAction::Dismiss(id) => {
                    if id == LOCAL_COPY_OVERLAY_TASK_ID {
                        self.panels.copy_overlay.completed_local_count = 0;
                        self.panels.copy_overlay.completed_local_bytes = 0;
                        self.panels.copy_overlay.completed_local_last_file.clear();
                    } else if (id & BATCH_COPY_OVERLAY_TASK_ID_MASK) != 0 {
                        let bid = id & !BATCH_COPY_OVERLAY_TASK_ID_MASK;
                        for job in &self.jobs {
                            if job.batch_id == Some(bid) {
                                self.panels.copy_overlay.dismissed_job_ids.insert(job.id);
                            }
                        }
                    } else {
                        self.panels.copy_overlay.dismissed_job_ids.insert(id);
                    }
                }
                troy_ui::TaskQueueAction::DismissCompleted => {
                    for job in &self.jobs {
                        if job.copying && job.finished {
                            self.panels.copy_overlay.dismissed_job_ids.insert(job.id);
                        }
                    }
                    self.panels.copy_overlay.completed_local_count = 0;
                    self.panels.copy_overlay.completed_local_bytes = 0;
                    self.panels.copy_overlay.completed_local_last_file.clear();
                }
                _ => {}
            }
        }

        if snapshot.has_running() {
            ctx.request_repaint_after(std::time::Duration::from_millis(66));
        }
    }

    pub(super) fn panel_body(&mut self, ui: &mut egui::Ui, side: Side, sidebar: bool) {
        remember_window(ui, &mut self.panels.windows);
        self.show_copy_tasks_overlay(ui.ctx());
        let active_remote_batch = (!self.external_transfer_active && side == Side::Remote)
            .then(|| {
                let active = self.jobs.iter().find(|job| job.copying && !job.finished)?;
                let batch_id = active.batch_id?;
                let action = self.conflict_policies.get(&batch_id)?.remembered_action()?;
                Some((batch_id, action))
            })
            .flatten();
        let mut reset_batch_id: Option<u64> = None;
        if let Some((batch_id, action)) = active_remote_batch {
            egui::Panel::bottom(ui.scope_id().with("file-copy-progress"))
                .show(ui, |ui| {
                    let status_key = match action {
                        crate::transfer_stage::ConflictAction::Skip => "msg.aaad0ccf0ddfc1b5",
                        crate::transfer_stage::ConflictAction::Overwrite => {
                            "msg.82760624a963dca2"
                        }
                        crate::transfer_stage::ConflictAction::RenameNew => {
                            "msg.b667d7f74dfe1aa2"
                        }
                        crate::transfer_stage::ConflictAction::OnlyIfNewer => {
                            "msg.f514c82a849a0e99"
                        }
                    };
                    ui.horizontal_wrapped(|ui| {
                        ui.small(crate::i18n::text(status_key));
                        if ui
                            .small_button(crate::i18n::text("msg.4db9a7e53c67efba"))
                            .clicked()
                        {
                            reset_batch_id = Some(batch_id);
                        }
                    });
                });
        }
        if let Some(batch_id) = reset_batch_id {
            self.reset_conflict_batch_policy(batch_id);
        }
        let endpoint = self.endpoint();
        let remote = side == Side::Remote;
        let root = if remote {
            self.explorer_root.clone()
        } else {
            self.local_cwd.to_string_lossy().into_owned()
        };
        let current = if remote {
            self.terminal_path.clone()
        } else {
            None
        };
        let reveal = if remote {
            self.reveal_path.clone()
        } else {
            None
        };
        let mut follow = remote && self.follow_terminal;
        if sidebar && remote {
            self.recent_directories.load();
        }
        let recent_paths: Vec<String> = if sidebar && remote {
            self.recent_endpoint()
                .map(|ep| self.recent_directories.get(&ep).to_vec())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let cache = if remote {
            &self.tree
        } else {
            &self.panels.local_tree
        };
        let can_paste = self.panels.clipboard.as_ref().is_some_and(|clip| {
            clipboard_can_paste(
                clip,
                side,
                &endpoint,
                self.connected,
                self.external_mode,
                self.external_target,
            )
        });
        let hardlink_supported = remote && !self.ftp_mode && self.supports_remote_hardlink();
        let view = if remote {
            &mut self.panels.remote
        } else {
            &mut self.panels.local
        };
        view.can_paste = can_paste;
        view.hardlink_supported = hardlink_supported;
        let panel_start = ui.next_widget_position();
        let (events, requests, revealed) = render(
            ui,
            if sidebar {
                "explorer"
            } else if remote {
                "remote-panel"
            } else {
                "local-panel"
            },
            side,
            &root,
            cache,
            view,
            !remote || self.connected,
            if self.external_mode {
                self.external_target
            } else {
                self.connected
            },
            !remote || !self.ftp_mode,
            &endpoint,
            current.as_deref(),
            reveal.as_deref(),
            &mut follow,
            sidebar,
            &mut self.panels.drag,
            &mut self.panels.release,
            &mut self.panels.release_viewport,
            &mut self.panels.zones,
            &mut self.panels.seen_external,
            &recent_paths,
        );
        if !sidebar
            && ui.input(|input| {
                input.pointer.any_pressed()
                    && input.pointer.interact_pos().is_some_and(|point| {
                        egui::Rect::from_min_max(panel_start, ui.min_rect().max).contains(point)
                    })
            })
        {
            self.panels.active = side;
        }
        if remote {
            if revealed {
                self.reveal_path = None;
            }
            if self.follow_terminal != follow {
                self.follow_terminal = follow;
                self.followed = None;
            }
        }
        let inline_create = if remote {
            self.panels.remote.inline.take()
        } else {
            self.panels.local.inline.take()
        };
        if let Some(create) = inline_create {
            self.error.clear();
            self.panels.dialog_owner = Some(ui.ctx().viewport_id());
            self.panels.dialog = Some(Dialog::Create {
                side,
                parent: create.parent,
                file: create.file,
                name: create.text,
                focus: true,
                endpoint: endpoint.clone(),
            });
        }
        for path in requests {
            if remote {
                if !self.tree_loading.contains(&path) {
                    if let Some(id) = self.queue(
                        Operation::List(path.clone()),
                        crate::i18n::text("msg.662a6c19acdfe36c").into(),
                        false,
                    ) {
                        self.tree_requests.insert(id, path.clone());
                        self.tree_loading.insert(path);
                    }
                }
            } else if self.panels.local.pending.insert(path.clone()) {
                self.local_request(PathBuf::from(path), false);
            }
        }
        for event in events {
            match event {
                Event::Search => self.open_name_search(side, &root),
                Event::Navigate(path) => {
                    if remote {
                        self.navigate_explorer(path, sidebar);
                    } else {
                        self.panels.local.address = path.clone();
                        self.panels.local.selection = Default::default();
                        self.local_list(PathBuf::from(path));
                    }
                }
                Event::Refresh => {
                    if remote {
                        self.refresh_remote_in_place();
                    } else {
                        self.refresh_local_in_place();
                    }
                }
                Event::Create(parent, name, file) => match child(side, &parent, &name) {
                    Ok(path) => {
                        if file {
                            self.create_panel_file(side, path);
                        } else {
                            self.create_panel_directory(side, path);
                        }
                    }
                    Err(error) => self.error = error.to_string(),
                },
                Event::Action(action) => {
                    self.panel_action(side, action, &root, ui.ctx().viewport_id())
                }
                Event::Backup(entry) => self.backup_entry(side, entry),
                Event::OpenTerminalHere(path) => self.request_open_terminal_here(side, path),
                Event::OpenPanels => self.visible = true,
                Event::AuditDisk => self.request_troy_audit_for_side(ui.ctx(), side),
                Event::DropError(error) => {
                    self.clear_file_error();
                    self.error = error;
                }
            }
        }
    }
    fn selected_items(&self, side: Side) -> Vec<Entry> {
        if side == Side::Remote {
            items(&self.panels.remote, &self.tree, side)
        } else {
            items(&self.panels.local, &self.panels.local_tree, side)
        }
    }
    fn create_panel_file(&mut self, side: Side, path: String) {
        if side == Side::Remote {
            if self.editor.saving.is_some()
                || self.editor.opening.is_some()
                || self.editor.text != self.editor.original
            {
                self.error = crate::i18n::text("msg.f9a1592fdf7a9e5c").into();
                return;
            }
            self.editor.opening = self.queue(
                Operation::CreateFile(path.clone()),
                crate::i18n::text("msg.26b52bccbfc8d3ef").into(),
                true,
            );
            if let Some(id) = self.editor.opening {
                self.editor.owner_tab = self.active_terminal;
                self.track_remote_create(id, path);
            }
        } else {
            self.create_local_entry(path, true);
        }
    }
    fn track_remote_create(&mut self, id: u64, path: String) {
        let endpoint = self.endpoint();
        self.panels.created_remote.push(RemoteCreate {
            id,
            path,
            root: self.explorer_root.clone(),
            endpoint,
        });
    }
    fn create_panel_directory(&mut self, side: Side, path: String) {
        if side == Side::Remote {
            if let Some(id) = self.queue(
                Operation::Mkdir(path.clone()),
                crate::i18n::text("msg.02559e22fe3a6474").into(),
                true,
            ) {
                self.track_remote_create(id, path);
            }
        } else {
            self.create_local_entry(path, false);
        }
    }
    fn create_local_entry(&mut self, path: String, file: bool) {
        let (send, receive) = mpsc::channel();
        self.panels.created_local.push(LocalCreate {
            receive,
            root: self.local_cwd.to_string_lossy().into_owned(),
            file,
        });
        self.local_job(move || {
            let path = PathBuf::from(path);
            let result = if file {
                std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&path)
                    .map(|_| ())
            } else {
                std::fs::create_dir(&path)
            };
            let _ = send.send(result.map(|_| path).map_err(|error| error.to_string()));
            Ok(())
        });
    }
    fn panel_action(&mut self, side: Side, action: Action, root: &str, viewport: egui::ViewportId) {
        let selected = self.selected_items(side);
        if self.external_mode && matches!(action, Action::Transfer | Action::Move) {
            self.external_action = Some((matches!(action, Action::Move), selected));
            return;
        }
        let endpoint = self.endpoint();
        match action {
            Action::Edit => {
                if let Some(entry) = selected.first().filter(|entry| entry.regular) {
                    if side == Side::Remote {
                        self.file_action(entry.path.clone(), 0);
                    } else if super::is_image_file(&entry.path) {
                        self.pending_image_open = Some(PathBuf::from(&entry.path));
                    } else {
                        self.local_editor.open_path(PathBuf::from(&entry.path));
                    }
                }
            }
            Action::OpenExternal => {
                if side == Side::Remote {
                    if let Some(entry) = selected.first().filter(|entry| entry.regular) {
                        self.request_remote_external_edit(entry.clone());
                    }
                }
            }
            Action::CreateHardlink => {
                if side == Side::Remote && self.supports_remote_hardlink() {
                    if let Some(entry) = selected.first().filter(|entry| entry.regular) {
                        self.panels.dialog_owner = Some(viewport);
                        self.panels.dialog = Some(Dialog::Hardlink {
                            side,
                            source: entry.path.clone(),
                            parent: parent(Side::Remote, &entry.path),
                            name: format!("{}.link", entry.name),
                            focus: true,
                            endpoint,
                        });
                    }
                }
            }
            Action::Rename => {
                if let Some(entry) = selected.first() {
                    self.panels.dialog_owner = Some(viewport);
                    self.panels.dialog = Some(Dialog::Rename {
                        side,
                        path: entry.path.clone(),
                        name: entry.name.clone(),
                        focus: true,
                        endpoint,
                    });
                }
            }
            Action::Delete => {
                if !selected.is_empty() {
                    self.panels.dialog_owner = Some(viewport);
                    self.panels.dialog = Some(Dialog::Delete {
                        side,
                        items: selected,
                        endpoint,
                    });
                }
            }
            Action::Compress => {
                if !selected.is_empty() {
                    let name = format!("{}.tar.gz", selected[0].name);
                    self.panels.dialog_owner = Some(viewport);
                    self.panels.dialog = Some(Dialog::Archive {
                        side,
                        items: selected,
                        directory: root.into(),
                        name,
                        focus: true,
                        endpoint,
                    });
                }
            }
            Action::Extract => {
                for entry in selected {
                    if side == Side::Remote {
                        self.queue(
                            Operation::Archive {
                                path: entry.path,
                                extract: true,
                            },
                            crate::i18n::text("msg.9c3d4d800c11b1ce").into(),
                            true,
                        );
                    } else {
                        self.local_job(move || {
                            crate::file_ops::extract_local(Path::new(&entry.path))
                        });
                    }
                }
            }
            Action::Permissions => {
                if !selected.is_empty() {
                    let mode = format!("{:o}", selected[0].mode.unwrap_or(0o644) & 0o7777);
                    self.panels.dialog_owner = Some(viewport);
                    self.panels.dialog = Some(Dialog::Permissions {
                        side,
                        items: selected,
                        mode,
                        readonly: false,
                        endpoint,
                    });
                }
            }
            Action::Transfer => {
                let target = if side == Side::Remote {
                    self.local_cwd.to_string_lossy().into_owned()
                } else {
                    self.explorer_root.clone()
                };
                self.copy_items(
                    side,
                    selected,
                    if side == Side::Remote {
                        Side::Local
                    } else {
                        Side::Remote
                    },
                    &target,
                    &endpoint,
                );
            }
            Action::Move => {
                if !self.connected {
                    self.set_file_error_phrase("msg.eb004ffc691a631f");
                    return;
                }
                let directory = if side == Side::Remote {
                    self.local_cwd.to_string_lossy().into_owned()
                } else {
                    self.explorer_root.clone()
                };
                let mut moves = self.explorer_moves.take().unwrap_or_else(Commander::new);
                moves.enqueue_explorer_move(self, side, selected, directory);
                self.explorer_moves = Some(moves);
            }
            Action::Import => {
                self.panels.picker = None;
                self.panels.picker_entries = None;
                self.panels.picker_request = Some(PanelPickerRequest {
                    viewport,
                    side,
                    active: self.panels.active,
                    root: root.into(),
                    endpoint,
                    selected: Vec::new(),
                    import: true,
                });
            }
            Action::Export => {
                self.panels.picker = None;
                self.panels.picker_entries = None;
                self.panels.picker_request = Some(PanelPickerRequest {
                    viewport,
                    side,
                    active: self.panels.active,
                    root: root.into(),
                    endpoint,
                    selected,
                    import: false,
                });
            }
            Action::ClipboardCopy => {
                if !selected.is_empty() {
                    self.panels.clipboard = Some(FileClipboard {
                        epoch: NEXT_CLIPBOARD_EPOCH.fetch_add(1, Ordering::Relaxed),
                        side,
                        endpoint,
                        cut: false,
                        items: selected,
                    });
                }
            }
            Action::ClipboardCut => {
                if !selected.is_empty() {
                    self.panels.clipboard = Some(FileClipboard {
                        epoch: NEXT_CLIPBOARD_EPOCH.fetch_add(1, Ordering::Relaxed),
                        side,
                        endpoint,
                        cut: true,
                        items: selected,
                    });
                }
            }
            Action::ClipboardPaste => {
                let Some(clip) = self.panels.clipboard.clone() else {
                    return;
                };
                if clip.items.is_empty() {
                    return;
                }
                let same_endpoint =
                    clip.side == side && (side == Side::Local || clip.endpoint == endpoint);
                if !same_endpoint {
                    if self.external_mode {
                        self.panels.pending_cross_paste = Some((clip, root.to_owned()));
                    } else if !clip.cut {
                        self.copy_items(clip.side, clip.items, side, root, &clip.endpoint);
                    } else {
                        let mut moves = self.explorer_moves.take().unwrap_or_else(Commander::new);
                        moves.enqueue_explorer_move(self, clip.side, clip.items, root.to_owned());
                        self.explorer_moves = Some(moves);
                    }
                    return;
                }
                if !clip.cut {
                    self.copy_items(clip.side, clip.items, side, root, &clip.endpoint);
                } else if side == Side::Remote {
                    let mut rename_ids = Vec::new();
                    for entry in clip.items {
                        let destination = match child(side, root, &entry.name) {
                            Ok(path) => path,
                            Err(error) => {
                                self.error = error.to_string();
                                continue;
                            }
                        };
                        if destination == entry.path {
                            continue;
                        }
                        if entry.directory
                            && (root == entry.path
                                || root.starts_with(&format!(
                                    "{}/",
                                    entry.path.trim_end_matches('/')
                                )))
                        {
                            continue;
                        }
                        if let Some(id) = self.queue(
                            Operation::Rename {
                                from: entry.path,
                                to: destination,
                            },
                            crate::i18n::text("msg.194306e20807e8a7").into(),
                            true,
                        ) {
                            rename_ids.push(id);
                        }
                    }
                    if !rename_ids.is_empty() {
                        self.panels.pending_remote_cut_clear = Some((clip.epoch, rename_ids));
                    }
                } else {
                    let mut moves = Vec::new();
                    for entry in clip.items {
                        let destination = match child(side, root, &entry.name) {
                            Ok(path) => path,
                            Err(error) => {
                                self.error = error.to_string();
                                continue;
                            }
                        };
                        if destination == entry.path {
                            continue;
                        }
                        let from = PathBuf::from(&entry.path);
                        let to = PathBuf::from(&destination);
                        if entry.directory && to.starts_with(&from) {
                            continue;
                        }
                        moves.push((from, to));
                    }
                    if !moves.is_empty() {
                        let overwrite = self.transfer_options.overwrite;
                        let done = Arc::new(AtomicBool::new(false));
                        let done_flag = Arc::clone(&done);
                        self.panels.pending_cut_clear = Some((clip.epoch, done));
                        self.local_job(move || {
                            for (from, to) in moves {
                                move_local_entry(&from, &to, overwrite)?;
                            }
                            done_flag.store(true, Ordering::Release);
                            Ok(())
                        });
                    }
                }
            }
        }
    }
    pub(super) fn request_open_terminal_here(&mut self, side: Side, path: String) {
        match side {
            Side::Local => {
                self.pending_terminal_open = Some(OpenTerminalRequest::Local {
                    cwd: PathBuf::from(path),
                });
            }
            Side::Remote => {
                if self.ftp_mode {
                    return;
                }
                let Some(profile) = self.active_profile.clone() else {
                    return;
                };
                match encode_remote_cd_command(&path) {
                    Ok(cd_command) => {
                        self.pending_terminal_open = Some(OpenTerminalRequest::RemoteSsh {
                            tab_id: self.active_terminal,
                            profile,
                            remote_dir: path,
                            cd_command,
                        });
                    }
                    Err(error) => {
                        self.error = format!("{error:#}");
                    }
                }
            }
        }
    }

    fn can_audit_active_panel(&self, side: Side) -> bool {
        let policy = crate::enterprise_policy::current();
        match side {
            Side::Local => {
                let is_smb = self.panels.local.local_mount_root.is_some()
                    || crate::troy_audit::local_smb::extract_smb_share_root(&self.local_cwd)
                        .is_some();
                if is_smb {
                    policy.allow_smb
                } else {
                    true
                }
            }
            Side::Remote => {
                if !self.connected || self.active_profile.is_none() {
                    return false;
                }
                if self.ftp_mode {
                    policy.allow_ftp
                } else {
                    policy.allow_ssh || policy.allow_sftp
                }
            }
        }
    }

    /// Builds a [`crate::troy_audit::types::AuditTarget`] targeting the currently active panel
    /// (`Local`, `SMB`, `SSH`, `SFTP`, or `FTP`), enforcing Enterprise Policy.
    

    fn build_troy_audit_target(&self, side: Side) -> Option<crate::troy_audit::types::AuditTarget> {
        use crate::troy_audit::types::{AuditAuthInput, AuditTarget, QuasarEndpoint};

        if !self.can_audit_active_panel(side) {
            return None;
        }
        let policy = crate::enterprise_policy::current();
        match side {
            Side::Local => {
                let cwd = self.local_cwd.clone();
                let target_path = cwd.to_string_lossy().into_owned();
                let smb_root = self
                    .panels
                    .local
                    .local_mount_root
                    .clone()
                    .or_else(|| crate::troy_audit::local_smb::extract_smb_share_root(&cwd));
                let endpoint = if let Some(share_root) = smb_root {
                    let (host, share) = parse_smb_host_share(&share_root);
                    let profile_name = self
                        .panels
                        .local
                        .mount_label
                        .clone()
                        .unwrap_or_else(|| format!("{host}/{share}"));
                    QuasarEndpoint::Smb {
                        profile_name,
                        share_root,
                        mount_path: cwd,
                        host,
                        share,
                        domain: None,
                        username: None,
                        is_active_lease: true,
                    }
                } else {
                    QuasarEndpoint::Local { root_path: cwd }
                };
                Some(AuditTarget::new(endpoint, target_path, false))
            }
            Side::Remote => {
                let profile = self.active_profile.as_ref()?;
                let explorer_trimmed = self.explorer_root.trim();
                let cwd_trimmed = self.remote_cwd.trim();
                let remote_root = if !explorer_trimmed.is_empty()
                    && !matches!(explorer_trimmed, "~" | ".")
                {
                    explorer_trimmed.to_owned()
                } else if !cwd_trimmed.is_empty() && !matches!(cwd_trimmed, "~" | ".") {
                    cwd_trimmed.to_owned()
                } else if !explorer_trimmed.is_empty() {
                    explorer_trimmed.to_owned()
                } else if !cwd_trimmed.is_empty() {
                    cwd_trimmed.to_owned()
                } else {
                    "/".to_owned()
                };
                let (endpoint, auth) = if self.ftp_mode {
                    let security = if self.ftp_security != crate::ftp::Security::Plain {
                        self.ftp_security
                    } else if self.ftp_encrypted {
                        crate::ftp::Security::Explicit
                    } else {
                        crate::ftp::Security::Plain
                    };
                    let ep = QuasarEndpoint::Ftp {
                        profile_name: profile.name.clone(),
                        host: profile.host.clone(),
                        port: profile.port,
                        username: profile.user.clone(),
                        security,
                        root_path: remote_root.clone(),
                    };
                    let named_key = profile
                        .credential_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|cid| !cid.is_empty())
                        .map(vault::named_credential_key);
                    let cached_pw = self
                        .login_secret
                        .as_ref()
                        .and_then(|(stored, pw)| {
                            let scope_matches = self.credential_scope.as_deref()
                                == Some(stored.as_str())
                                || self.legacy_credential_scope.as_deref() == Some(stored.as_str())
                                || stored == &vault::profile_key(profile)
                                || named_key.as_deref() == Some(stored.as_str());
                            (scope_matches && !pw.is_empty()).then(|| pw.clone())
                        })
                        .or_else(|| {
                            (!self.password.is_empty())
                                .then(|| Zeroizing::new(self.password.clone()))
                        });
                    let auth = match cached_pw {
                        Some(pw) => AuditAuthInput::Password(pw),
                        None => AuditAuthInput::None,
                    };
                    (ep, auth)
                } else {
                    let key_path = (!profile.key.trim().is_empty())
                        .then(|| PathBuf::from(profile.key.trim()));
                    let ep = if policy.allow_ssh {
                        QuasarEndpoint::Ssh {
                            profile_name: profile.name.clone(),
                            host: profile.host.clone(),
                            port: profile.port,
                            username: profile.user.clone(),
                            root_path: remote_root.clone(),
                            key_path: key_path.clone(),
                            allow_exec: true,
                        }
                    } else {
                        QuasarEndpoint::Sftp {
                            profile_name: profile.name.clone(),
                            host: profile.host.clone(),
                            port: profile.port,
                            username: profile.user.clone(),
                            root_path: remote_root.clone(),
                            key_path: key_path.clone(),
                        }
                    };
                    let login_pw = self.login_password(profile);
                    let password = self
                        .active_terminal
                        .and_then(|id| self.terminal_passwords.get(&id))
                        .filter(|p| !p.is_empty())
                        .cloned()
                        .or_else(|| (!login_pw.is_empty()).then_some(login_pw))
                        .or_else(|| {
                            (!self.password.is_empty())
                                .then(|| Zeroizing::new(self.password.clone()))
                        });
                    let passphrase = (!self.passphrase.is_empty())
                        .then(|| Zeroizing::new(self.passphrase.clone()));
                    let auth = if password.is_some() || passphrase.is_some() {
                        AuditAuthInput::SshSecrets {
                            password,
                            passphrase,
                        }
                    } else {
                        AuditAuthInput::None
                    };
                    (ep, auth)
                };
                let mut target = AuditTarget::new(endpoint, remote_root, false);
                if matches!(
                    &target.endpoint,
                    QuasarEndpoint::Ssh { .. } | QuasarEndpoint::Sftp { .. }
                ) {
                    target.live_ssh = self.connection.as_ref().and_then(|c| c.scan_client(profile));
                }
                target.auth = auth;
                Some(target)
            }
        }
    }

    fn request_troy_audit_for_side(&mut self, ctx: &egui::Context, side: Side) {
        if let Some(target) = self.build_troy_audit_target(side) {
            self.panels.pending_troy_audit = Some(target.clone());
            ctx.data_mut(|data| {
                data.insert_temp(
                    egui::Id::unique("quasar-troy-audit-request"),
                    Some(target),
                );
            });
        }
    }

    /// Drains any pending Troy Disk Auditor launch request emitted from SSH Explorer or
    /// any active pane of the dual-pane File Manager.
    pub fn take_pending_troy_audit(
        &mut self,
        ctx: &egui::Context,
    ) -> Option<crate::troy_audit::types::AuditTarget> {
        let direct = self.panels.pending_troy_audit.take();
        let from_ctx = ctx.data_mut(|data| {
            data.remove_temp::<Option<crate::troy_audit::types::AuditTarget>>(egui::Id::unique(
                "quasar-troy-audit-request",
            ))
            .flatten()
        });
        direct.or(from_ctx)
    }

    /// Reveals a path requested by embedded Troy inside the File Manager or SSH Explorer.
    pub fn reveal_troy_path(&mut self, req: &crate::troy_audit::types::RevealRequest) -> bool {
        use crate::troy_audit::types::AuditProtocol;

        match req.protocol {
            AuditProtocol::Local => {
                let raw = req.path.to_string_lossy();
                let is_network = raw.starts_with("\\\\")
                    || raw.starts_with("//")
                    || raw.contains("/gvfs/")
                    || raw.starts_with("/mnt/")
                    || raw.starts_with("/media/");
                let dir = if !is_network && req.path.is_dir() {
                    req.path.clone()
                } else {
                    req.path
                        .parent()
                        .filter(|p| !p.as_os_str().is_empty())
                        .map(Path::to_path_buf)
                        .unwrap_or_else(|| req.path.clone())
                };
                self.visible = true;
                self.panels.active = Side::Local;
                self.panels.local.pending_selection =
                    Some(req.path.to_string_lossy().into_owned());
                self.open_local_folder(dir);
                true
            }
            AuditProtocol::Smb => {
                // Avoid blocking synchronous SMB `is_dir()` stat on the UI thread; open the
                // parent folder (or share root itself) asynchronously and select `req.path`.
                let share_root = crate::troy_audit::local_smb::extract_smb_share_root(&req.path);
                let is_share_root = share_root.as_deref().is_some_and(|root| {
                    crate::troy_audit::types::paths_eq_case_aware(&req.path, root)
                });
                let dir = if is_share_root {
                    req.path.clone()
                } else {
                    req.path
                        .parent()
                        .filter(|p| !p.as_os_str().is_empty())
                        .map(Path::to_path_buf)
                        .unwrap_or_else(|| req.path.clone())
                };
                self.visible = true;
                self.panels.active = Side::Local;
                self.panels.local.pending_selection =
                    Some(req.path.to_string_lossy().into_owned());
                self.open_local_folder(dir);
                true
            }
            AuditProtocol::Ssh | AuditProtocol::Sftp | AuditProtocol::Ftp => {
                let remote = req.remote_path.trim();
                if remote.is_empty() {
                    return false;
                }
                let parent = remote
                    .trim_end_matches('/')
                    .rsplit_once('/')
                    .map(|(dir, _)| if dir.is_empty() { "/" } else { dir })
                    .unwrap_or("/");
                self.visible = true;
                self.panels.active = Side::Remote;
                self.panels.remote.pending_selection = Some(remote.to_owned());
                self.reveal_path = Some(remote.to_owned());
                if self.connected {
                    self.explorer_root = parent.to_owned();
                    self.remote_edit = parent.to_owned();
                }
                true
            }
            AuditProtocol::S3 => false,
        }
    }
}

fn parse_smb_host_share(share_root: &Path) -> (String, String) {
    let raw = share_root.to_string_lossy().replace('/', "\\");
    if let Some(rest) = raw.strip_prefix("\\\\") {
        let mut parts = rest.split('\\').filter(|s| !s.is_empty());
        let host = parts.next().unwrap_or("smb").to_owned();
        let share = parts.next().unwrap_or("share").to_owned();
        return (host, share);
    }
    // Linux GVFS smb-share:server=HOST,share=SHARE
    if let Some(idx) = raw.find("smb-share:") {
        let meta = &raw[idx + "smb-share:".len()..];
        let mut host = "smb".to_owned();
        let mut share = "share".to_owned();
        for kv in meta.split(',') {
            if let Some(v) = kv.strip_prefix("server=") {
                host = v.to_owned();
            } else if let Some(v) = kv.strip_prefix("share=") {
                share = v.to_owned();
            }
        }
        return (host, share);
    }
    (
        "smb".to_owned(),
        share_root
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("share")
            .to_owned(),
    )
}

impl Manager {

    pub(crate) fn show_conflict_card(&mut self, ui: &mut egui::Ui) {
        let Some(pending) = self.conflict_queue.front_mut() else {
            return;
        };
        let mut chosen_action: Option<crate::transfer_stage::ConflictAction> = None;
        let mut cancelled = false;
        let is_prod = pending.prompt.is_prod;
        let border = if is_prod {
            egui::Color32::from_rgb(220, 74, 74)
        } else {
            egui::Color32::from_rgb(66, 134, 96)
        };
        let fill = if is_prod {
            egui::Color32::from_rgba_unmultiplied(92, 22, 22, 110)
        } else {
            egui::Color32::from_rgb(20, 26, 30)
        };
        egui::Frame::NONE
            .fill(fill)
            .stroke(egui::Stroke::new(1.0_f32, border))
            .corner_radius(5.0)
            .inner_margin(egui::Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.strong(crate::i18n::text("msg.e0dc01b8bd93570f"));
                    if is_prod {
                        ui.label(
                            egui::RichText::new("[PROD]")
                                .strong()
                                .color(egui::Color32::from_rgb(255, 116, 116)),
                        );
                    }
                });
                let format_meta = |label: &str, meta: &crate::transfer_stage::ConflictSideMeta| {
                    let size_str = meta
                        .size
                        .map(bytes)
                        .unwrap_or_else(|| "—".to_owned());
                    let mtime_str = meta
                        .mtime
                        .and_then(|ts| chrono::DateTime::from_timestamp(ts as i64, 0))
                        .map(|dt| dt.format("%Y-%m-%d %H:%M:%S UTC").to_string())
                        .unwrap_or_else(|| "—".to_owned());
                    format!("{label}: {} · {} ({size_str}, {mtime_str})", meta.host, meta.path)
                };
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(format_meta(
                            crate::i18n::text("msg.56e46960c10438ad"),
                            &pending.prompt.source,
                        ))
                        .small(),
                    )
                    .wrap(),
                );
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(format_meta(
                            crate::i18n::text("msg.2c0beec938f3f7f5"),
                            &pending.prompt.target,
                        ))
                        .small(),
                    )
                    .wrap(),
                );
                ui.checkbox(
                    &mut pending.apply_to_all_checked,
                    crate::i18n::text("msg.682ae0102e99a909"),
                );
                let overwrite_blocked = is_prod && pending.apply_to_all_checked;
                if overwrite_blocked {
                    ui.label(
                        egui::RichText::new(crate::i18n::text(
                            "msg.f3d2c63b2b9f9a2f",
                        ))
                        .small()
                        .color(egui::Color32::from_rgb(255, 168, 168)),
                    );
                }
                if !pending.error.is_empty() {
                    crate::ui_widgets::error_notification(ui, &pending.error);
                }
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    if ui
                        .add(egui::Button::new(crate::i18n::text("msg.8fbe9b75cbdfbfa6")).wrap())
                        .clicked()
                    {
                        cancelled = true;
                    }
                    if crate::ui_widgets::primary_action(
                        ui,
                        crate::i18n::text("msg.35716d53aa28fdc2"),
                    )
                    .clicked()
                    {
                        chosen_action = Some(crate::transfer_stage::ConflictAction::Skip);
                    }
                    if ui
                        .add(egui::Button::new(crate::i18n::text("msg.2f23dc4131b6e286")).wrap())
                        .clicked()
                    {
                        chosen_action = Some(crate::transfer_stage::ConflictAction::OnlyIfNewer);
                    }
                    if ui
                        .add(egui::Button::new(crate::i18n::text("msg.ecaff955a07895e5")).wrap())
                        .clicked()
                    {
                        chosen_action = Some(crate::transfer_stage::ConflictAction::RenameNew);
                    }
                    let overwrite_btn = ui.add_enabled(
                        !overwrite_blocked,
                        egui::Button::new(crate::i18n::text("msg.3a988f18a490dccb")).wrap(),
                    );
                    if overwrite_btn.clicked() {
                        chosen_action = Some(crate::transfer_stage::ConflictAction::Overwrite);
                    }
                });
            });
        if cancelled {
            self.cancel_active_conflict();
        } else if let Some(action) = chosen_action {
            let apply_to_all = self
                .conflict_queue
                .front()
                .is_some_and(|pending| pending.apply_to_all_checked);
            let _ = self.resolve_active_conflict(crate::transfer_stage::ConflictDecision {
                action,
                apply_to_all,
            });
        }
    }

    pub(crate) fn show_unsynced_external_edits_bar(&mut self, ui: &mut egui::Ui) {
        let unsynced = self.unsynced_external_edits();
        if unsynced.is_empty() {
            return;
        }
        let mut recheck_id = None;
        let mut reopen_id = None;
        let mut save_copy_id = None;
        let mut discard_id = None;
        egui::Frame::NONE
            .fill(egui::Color32::from_rgb(24, 30, 34))
            .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(184, 138, 60)))
            .corner_radius(5.0)
            .inner_margin(egui::Margin::symmetric(8, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.strong(crate::tr_format!(
                    "msg.b92f11fc7f467ff5",
                    count = unsynced.len()
                ));
                for item in &unsynced {
                    ui.horizontal_wrapped(|ui| {
                        let state_text = match item.status {
                            ExternalEditUnsyncedStatus::Deferred => {
                                crate::i18n::text("msg.5c47a3132778c79e")
                            }
                            ExternalEditUnsyncedStatus::Failed => {
                                if item.error_detail.is_empty() {
                                    crate::i18n::text("msg.d304d015392ff505")
                                } else {
                                    item.error_detail.as_str()
                                }
                            }
                            ExternalEditUnsyncedStatus::Conflict
                            | ExternalEditUnsyncedStatus::MissingOnServer
                            | ExternalEditUnsyncedStatus::AwaitingConfirmation => {
                                crate::i18n::text("msg.e0dc01b8bd93570f")
                            }
                            ExternalEditUnsyncedStatus::Checking
                            | ExternalEditUnsyncedStatus::Uploading
                            | ExternalEditUnsyncedStatus::Reloading => {
                                crate::i18n::text("msg.662a6c19acdfe36c")
                            }
                        };
                        ui.small(format!("{} · {} ({state_text})", item.remote_path, item.host_label));
                        let busy = matches!(
                            item.status,
                            ExternalEditUnsyncedStatus::Checking
                                | ExternalEditUnsyncedStatus::Uploading
                                | ExternalEditUnsyncedStatus::Reloading
                        );
                        if ui
                            .add_enabled(
                                !busy && item.endpoint_active,
                                egui::Button::new(crate::i18n::text("msg.a6d3aac8eb14f480")).small(),
                            )
                            .clicked()
                        {
                            recheck_id = Some(item.edit_id);
                        }
                        if matches!(item.status, ExternalEditUnsyncedStatus::Deferred)
                            && ui
                                .add_enabled(
                                    item.endpoint_active,
                                    egui::Button::new(crate::i18n::text("msg.83f95066c36e2157"))
                                        .small(),
                                )
                                .clicked()
                        {
                            reopen_id = Some(item.edit_id);
                        }
                        if ui
                            .small_button(crate::i18n::text("msg.6bce19179e86db4f"))
                            .clicked()
                        {
                            save_copy_id = Some(item.edit_id);
                        }
                        if ui
                            .small_button(crate::i18n::text("msg.0c0d6a9c50521f19"))
                            .clicked()
                        {
                            discard_id = Some(item.edit_id);
                        }
                    });
                }
            });
        if let Some(id) = recheck_id {
            let _ = self.recheck_external_edit(id);
        }
        if let Some(id) = reopen_id {
            let _ = self.reopen_external_edit_dialog(id);
        }
        if let Some(id) = save_copy_id {
            if let Err(err) = self.save_external_edit_local_copy(id, None) {
                self.error = crate::tr_format!("msg.1b398bdc49dad8c4", error = format!("{err:#}"));
            }
        }
        if let Some(id) = discard_id {
            self.discard_external_edit(id);
        }
    }

    fn backup_entry(&mut self, side: Side, entry: Entry) {
        let destination = (|| -> Result<PathBuf> {
            
            let home = directories::BaseDirs::new()
                .context(crate::file_ops::LocalizedFileError("msg.19d11a1a74494250"))?;
            backup_destination(home.home_dir(), &entry.name)
        })();
        let destination = match destination {
            Ok(path) => path,
            Err(error) => {
                self.set_file_error_detail(FileError::LocalOperation(error));
                return;
            }
        };
        match side {
            Side::Local => self.local_copy(
                entry.size.filter(|_| !entry.directory).unwrap_or(0),
                entry.name.clone(),
                move |copy| {
                crate::file_ops::write_backup(&destination, |staged| {
                    crate::file_ops::copy_local_with_progress(
                        Path::new(&entry.path), staged, false, true, &copy.cancel, Some(&copy.progress),
                    )?;
                    if copy.cancel.load(Ordering::Relaxed) {
                        bail!(crate::file_ops::LocalizedFileError("msg.3ec9783cba7c1d4b"));
                    }
                    Ok(())
                })
            }),
            Side::Remote => {
                self.queue(
                    Operation::BackupDownload {
                        remote: entry.path,
                        local: destination,
                        directory: entry.directory,
                        protocol: self.file_protocol,
                    },
                    crate::tr_format!("msg.49d15c5fbda0a372", entry.name),
                    false,
                );
            }
        }
    }
    fn copy_items(
        &mut self,
        source: Side,
        entries: Vec<Entry>,
        target: Side,
        directory: &str,
        endpoint: &str,
    ) {
        if source == Side::Remote && endpoint != self.endpoint() {
            self.set_file_error_phrase("msg.bca925b7dbe3fe92");
            return;
        }
        if target == Side::Remote && !self.connected {
            self.set_file_error_phrase("msg.eb004ffc691a631f");
            return;
        }
        self.clear_file_error();
        if target == Side::Remote && self.ftp_mode && !self.transfer_options.overwrite {
            self.panels.dialog = Some(Dialog::ConfirmFtpOverwrite {
                side: target,
                endpoint: self.endpoint(),
                source,
                entries,
                target,
                directory: directory.into(),
                source_endpoint: endpoint.into(),
            });
            return;
        }
        self.copy_items_with_overwrite(
            source,
            entries,
            target,
            directory,
            endpoint,
            self.transfer_options.overwrite,
        );
    }
    fn copy_items_with_overwrite(
        &mut self,
        source: Side,
        entries: Vec<Entry>,
        target: Side,
        directory: &str,
        endpoint: &str,
        overwrite: bool,
    ) {
        if source == Side::Remote && endpoint != self.endpoint() {
            self.set_file_error_phrase("msg.bca925b7dbe3fe92");
            return;
        }
        if target == Side::Remote && !self.connected {
            self.set_file_error_phrase("msg.eb004ffc691a631f");
            return;
        }
        self.clear_file_error();
        if source == Side::Remote && target == Side::Remote {
            self.queue(
                Operation::CopyRemote {
                    paths: entries.into_iter().map(|entry| entry.path).collect(),
                    directory: directory.into(),
                    overwrite,
                },
                crate::i18n::text("msg.f84f84f6966067e4").into(),
                true,
            );
            return;
        }
        self.panels.next_copy_batch = self.panels.next_copy_batch.wrapping_add(1).max(1);
        let batch_id = self.alloc_conflict_batch_id();
        for entry in entries {
            if !entry.regular && !entry.directory {
                self.set_file_error_phrase("msg.af6f902e0515b407");
                continue;
            }
            let expected_bytes = entry.size.filter(|_| !entry.directory).unwrap_or(0);
            let destination = match child(target, directory, &entry.name) {
                Ok(path) => path,
                Err(error) => {
                    self.error = error.to_string();
                    continue;
                }
            };
            if source == Side::Local && target == Side::Local {
                let directory_owned = directory.to_owned();
                let overwrite = self.transfer_options.overwrite;
                let conflict_tx = self.worker_conflict_tx.clone();
                let next_conflict_id = Arc::clone(&self.next_conflict_id);
                self.local_copy(expected_bytes, entry.name.clone(), move |copy| {
                    let mut destination = destination;
                    let same_path = destination == entry.path
                        || (Path::new(&destination).exists()
                            && Path::new(&entry.path).exists()
                            && Path::new(&destination)
                                .canonicalize()
                                .ok()
                                .zip(Path::new(&entry.path).canonicalize().ok())
                                .is_some_and(|(a, b)| a == b));
                    if same_path {
                        let (stem, ext) = if entry.directory {
                            (entry.name.as_str(), None)
                        } else {
                            match entry.name.rsplit_once('.') {
                                Some((s, e)) if !s.is_empty() => (s, Some(e)),
                                _ => (entry.name.as_str(), None),
                            }
                        };
                        for index in 1..=999usize {
                            let candidate_name = match (index, ext) {
                                (1, Some(e)) => format!("{stem} - Copy.{e}"),
                                (1, None) => format!("{stem} - Copy"),
                                (n, Some(e)) => format!("{stem} - Copy ({n}).{e}"),
                                (n, None) => format!("{stem} - Copy ({n})"),
                            };
                            if let Ok(candidate) = child(target, &directory_owned, &candidate_name)
                            {
                                if !Path::new(&candidate).exists() {
                                    destination = candidate;
                                    break;
                                }
                            }
                        }
                    }
                    copy_local_with_conflicts(
                        Path::new(&entry.path),
                        Path::new(&destination),
                        overwrite,
                        true,
                        batch_id,
                        "local",
                        &conflict_tx,
                        &next_conflict_id,
                        &copy.cancel,
                        &copy.cancel,
                        Some(&copy.progress),
                        None,
                    )
                });
            } else {
                if !self.is_openssh_sftp && !self.ftp_mode && !overwrite && !entry.directory {
                    let remote_host = self
                        .active_profile
                        .as_ref()
                        .map(|p| p.host.clone())
                        .unwrap_or_else(|| "sftp".to_owned());
                    if target == Side::Remote {
                        if let Some(existing) = self.remote_entry_in_tree(&destination) {
                            let prompt = crate::transfer_stage::ConflictPrompt {
                                id: self.next_conflict_prompt_id(),
                                batch_id,
                                source: crate::transfer_stage::ConflictSideMeta {
                                    host: "local".to_owned(),
                                    path: entry.path.clone(),
                                    size: entry.size,
                                    mtime: entry.modified,
                                },
                                target: crate::transfer_stage::ConflictSideMeta {
                                    host: remote_host,
                                    path: destination.clone(),
                                    size: existing.size,
                                    mtime: existing.modified,
                                },
                                is_prod: self.is_remote_prod(),
                            };
                            let owner_tab = self.active_terminal;
                            let dispatch_endpoint = self.active_endpoint();
                            let rx = self.push_conflict_prompt_scoped(
                                prompt.clone(),
                                owner_tab,
                                dispatch_endpoint.clone(),
                            );
                            self.pending_conflict_dispatches.push(
                                PendingConflictDispatch::Upload {
                                    prompt,
                                    rx,
                                    owner_tab,
                                    endpoint: dispatch_endpoint,
                                    local: PathBuf::from(entry.path),
                                    directory: false,
                                    options: Options {
                                        overwrite: false,
                                        ..self.transfer_options
                                    },
                                    protocol: self.file_protocol,
                                    batch_id,
                                    expected_bytes,
                                    label: crate::tr_format!("msg.49d15c5fbda0a372", entry.name),
                                },
                            );
                            continue;
                        }
                    } else if let Some(existing) = self.local_entry_in_tree(&destination) {
                        if existing.regular && !existing.directory {
                            let prompt = crate::transfer_stage::ConflictPrompt {
                                id: self.next_conflict_prompt_id(),
                                batch_id,
                                source: crate::transfer_stage::ConflictSideMeta {
                                    host: remote_host,
                                    path: entry.path.clone(),
                                    size: entry.size,
                                    mtime: entry.modified,
                                },
                                target: crate::transfer_stage::ConflictSideMeta {
                                    host: "local".to_owned(),
                                    path: destination.clone(),
                                    size: existing.size,
                                    mtime: existing.modified,
                                },
                                is_prod: false,
                            };
                            let owner_tab = self.active_terminal;
                            let dispatch_endpoint = self.active_endpoint();
                            let rx = self.push_conflict_prompt_scoped(
                                prompt.clone(),
                                owner_tab,
                                dispatch_endpoint.clone(),
                            );
                            self.pending_conflict_dispatches.push(
                                PendingConflictDispatch::Download {
                                    prompt,
                                    rx,
                                    owner_tab,
                                    endpoint: dispatch_endpoint,
                                    remote: entry.path,
                                    directory: false,
                                    options: Options {
                                        overwrite: false,
                                        ..self.transfer_options
                                    },
                                    protocol: self.file_protocol,
                                    batch_id,
                                    expected_bytes,
                                    label: crate::tr_format!("msg.49d15c5fbda0a372", entry.name),
                                },
                            );
                            continue;
                        }
                    }
                }
                let operation = if target == Side::Remote {
                    Operation::Upload {
                        local: PathBuf::from(entry.path),
                        remote: destination,
                        directory: entry.directory,
                        options: Options {
                            overwrite,
                            ..self.transfer_options
                        },
                        protocol: self.file_protocol,
                    }
                } else {
                    Operation::Download {
                        remote: entry.path,
                        local: PathBuf::from(destination),
                        directory: entry.directory,
                        options: Options {
                            overwrite,
                            ..self.transfer_options
                        },
                        protocol: self.file_protocol,
                    }
                };
                if let Some(job_id) = self.queue_with_batch(
                    operation,
                    crate::tr_format!("msg.49d15c5fbda0a372", entry.name),
                    true,
                    Some(batch_id),
                ) {
                    if let Some(job) = self.jobs.iter_mut().find(|j| j.id == job_id) {
                        job.expected_bytes = expected_bytes;
                    }
                }
            }
        }
    }
    pub(super) fn finish_file_drag(&mut self) {
        if native_drag::wayland_active()
            && self.panels.native_export.is_none()
            && self.panels.release.is_none()
        {
            if let Some(drag) = self.panels.drag.as_ref().filter(|drag| !drag.external).cloned() {
                self.begin_wayland_export(drag);
            }
        }
        if self.panels.native_export.is_none() && native_drag::left_pressed() {
            let point = native_drag::cursor_position()
                .or_else(|| self.panels.drag.as_ref().and_then(|drag| drag.point));
            if point.is_some_and(|point| {
                !self.panels.windows.is_empty()
                    && (!self
                        .panels
                        .windows
                        .values()
                        .any(|rect| rect.contains(point))
                        || native_drag::foreign_window_at(point))
            }) {
                if let Some(drag) = self.panels.drag.take() {
                    self.panels.release = None;
                    self.panels.release_viewport = None;
                    self.begin_native_export(drag);
                    return;
                }
            }
        }
        let release_vp = self.panels.release_viewport.take();
        if let Some(point) = self.panels.release.take() {
            if let Some(drag) = self.panels.drag.take() {
                let restrict_vp = drag.external || self.panels.windows.is_empty();
                let pick_zone = |enforce_vp: bool| {
                    self.panels
                        .zones
                        .iter()
                        .filter(|zone| {
                            (!enforce_vp || release_vp.is_none_or(|vp| zone.viewport == vp))
                                && zone.rect.contains(point)
                        })
                        .min_by(|a, b| a.rect.area().total_cmp(&b.rect.area()))
                        .map(|zone| (zone.side, zone.path.clone(), zone.endpoint.clone(), zone.ready))
                };
                let zone = pick_zone(true).or_else(|| (!restrict_vp).then(|| pick_zone(false)).flatten());
                if let Some((target, directory, endpoint, ready)) = zone {
                    if !ready {
                        self.set_file_error_phrase("msg.eb004ffc691a631f");
                        return;
                    }
                    if drag.side == Side::Remote && target == Side::Remote && drag.endpoint != endpoint {
                        self.set_file_error_phrase("msg.bca925b7dbe3fe92");
                        return;
                    }
                    let remote_ep = if target == Side::Remote {
                        Some(endpoint.as_str())
                    } else if drag.side == Side::Remote {
                        Some(drag.endpoint.as_str())
                    } else {
                        None
                    };
                    if let Some(rep) = remote_ep.filter(|ep| *ep != self.endpoint()) {
                        if let Some(parked_tab) = self.parked_tab_for_panel_endpoint(rep) {
                            self.with_parked_explorer_slot(parked_tab, |mgr| {
                                mgr.copy_items(
                                    drag.side,
                                    drag.items,
                                    target,
                                    &directory,
                                    &drag.endpoint,
                                );
                            });
                            return;
                        }
                    }
                    self.copy_items(drag.side, drag.items, target, &directory, &drag.endpoint);
                } else if drag.external && !self.connected {
                    self.set_file_error_phrase("msg.eb004ffc691a631f");
                }
            }
        }
    }
    fn prepare_export_staging(
        &self,
        drag: &Drag,
    ) -> Result<(VecDeque<(Operation, String)>, Vec<PathBuf>, Option<tempfile::TempDir>)> {
        if drag.side == Side::Local {
            return Ok((
                VecDeque::new(),
                drag.items.iter().map(|entry| PathBuf::from(&entry.path)).collect(),
                None,
            ));
        }
        if !self.connected || drag.endpoint != self.endpoint() {
            bail!(crate::i18n::text("msg.2a5e8f777bd6c3ea"));
        }
        let temporary = tempfile::Builder::new().prefix("quartz-file-drag-").tempdir()?;
        let mut paths = Vec::new();
        let mut pending = VecDeque::new();
        for entry in &drag.items {
            let local = local_child(temporary.path(), &entry.name)?;
            let mut options = self.transfer_options;
            options.resume = false;
            let operation = Operation::Download {
                remote: entry.path.clone(),
                local: local.clone(),
                directory: entry.directory,
                options,
                protocol: self.file_protocol,
            };
            if paths.contains(&local) {
                bail!(crate::tr_format!("msg.b3d6d95b0e39dfed", entry.name));
            }
            pending.push_back((operation, crate::tr_format!("msg.bc162716ca7bf3ae", entry.name)));
            paths.push(local);
        }
        Ok((pending, paths, Some(temporary)))
    }
    fn begin_wayland_export(&mut self, drag: Drag) {
        if drag.items.is_empty() {
            return;
        }
        self.clear_file_error();
        let endpoint = drag.endpoint.clone();
        match self.prepare_export_staging(&drag) {
            Ok((pending, paths, temporary)) => {
                let (ready, receive) = mpsc::channel();
                let ctx = self.panels.context.clone().unwrap_or_default();
                let Some(handle) = native_drag::start_wayland(receive, ctx.clone()) else {
                    return;
                };
                let (_unused_tx, result) = mpsc::channel();
                self.panels.native_export = Some(NativeExport {
                    jobs: Vec::new(),
                    pending,
                    failed: false,
                    endpoint,
                    paths,
                    temporary,
                    ready: Some(ready),
                    result,
                    completed: false,
                    prepare_requested: handle.prepare_requested,
                    wayland_outcome: Some(handle.outcome),
                });
                self.poll_native_export(&ctx);
            }
            Err(error) => self.error = format!("{error:#}"),
        }
    }
    fn begin_native_export(&mut self, drag: Drag) {
        if drag.items.is_empty() {
            return;
        }
        self.clear_file_error();
        let endpoint = drag.endpoint.clone();
        match self.prepare_export_staging(&drag) {
            Ok((pending, paths, temporary)) => {
                let (ready, receive) = mpsc::channel();
                let ctx = self.panels.context.clone().unwrap_or_default();
                let result = native_drag::start(receive, ctx.clone());
                self.panels.native_export = Some(NativeExport {
                    jobs: Vec::new(),
                    pending,
                    failed: false,
                    endpoint,
                    paths,
                    temporary,
                    ready: Some(ready),
                    result,
                    completed: false,
                    prepare_requested: Arc::new(AtomicBool::new(true)),
                    wayland_outcome: None,
                });
                self.poll_native_export(&ctx);
            }
            Err(error) => self.error = format!("{error:#}"),
        }
    }
    fn poll_native_export(&mut self, ctx: &egui::Context) {
        let Some(mut export) = self.panels.native_export.take() else {
            return;
        };
        let mut wayland_disconnected = false;
        if let Some(outcome_rx) = &export.wayland_outcome {
            loop {
                match outcome_rx.try_recv() {
                    Ok(native_drag::WaylandOutcome::InternalDrop) => {
                        export.completed = true;
                        export.failed = true;
                        export.pending.clear();
                        export.ready.take();
                        for id in &export.jobs {
                            if let Some(job) = self.jobs.iter().find(|job| job.id == *id) {
                                if !job.finished {
                                    job.cancel.store(true, Ordering::Relaxed);
                                }
                            }
                        }
                        return;
                    }
                    Ok(native_drag::WaylandOutcome::ExternalDropStarted) => {
                        self.panels.drag = None;
                        self.panels.release = None;
                        self.panels.release_viewport = None;
                    }
                    Ok(native_drag::WaylandOutcome::ExternalDropped) => {
                        export.completed = true;
                        self.panels.drag = None;
                        self.panels.release = None;
                        self.panels.release_viewport = None;
                        break;
                    }
                    Ok(native_drag::WaylandOutcome::Cancelled) => {
                        export.completed = true;
                        export.failed = true;
                        self.panels.drag = None;
                        self.panels.release = None;
                        self.panels.release_viewport = None;
                        break;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        wayland_disconnected = true;
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
        }
        if wayland_disconnected {
            export.completed = true;
        }
        match export.result.try_recv() {
            Ok(result) => {
                export.completed = true;
                if let Err(error) = result {
                    self.error = format!("{error:#}");
                }
            }
            Err(mpsc::TryRecvError::Disconnected) if export.wayland_outcome.is_none() => {
                export.completed = true;
            }
            Err(mpsc::TryRecvError::Empty) | Err(mpsc::TryRecvError::Disconnected) => {}
        }
        let failed_job = export.jobs.iter().any(|id| {
            self.jobs
                .iter()
                .find(|job| job.id == *id)
                .is_none_or(|job| job.finished && !job.succeeded)
        });
        if failed_job && self.error.is_empty() {
            if let Some(detail) = export.jobs.iter().find_map(|id| {
                self.jobs
                    .iter()
                    .find(|job| job.id == *id && job.finished && !job.succeeded)
                    .map(|job| job.state.display())
                    .filter(|text| !text.is_empty())
            }) {
                self.error = detail;
            }
        }
        let changed_endpoint =
            !export.jobs.is_empty() && (!self.connected || export.endpoint != self.endpoint());
        if failed_job || changed_endpoint || export.completed {
            export.failed = true;
            export.pending.clear();
            export.ready.take();
            for id in &export.jobs {
                if let Some(job) = self.jobs.iter().find(|job| job.id == *id) {
                    if !job.finished {
                        job.cancel.store(true, Ordering::Relaxed);
                    }
                }
            }
        }
        if export.completed
            || !export.pending.is_empty() && (!self.connected || export.endpoint != self.endpoint())
        {
            export.pending.clear();
            export.failed = true;
        }
        let prepare_requested = export.prepare_requested.load(Ordering::Acquire);
        let export_batch_id = if prepare_requested && !export.pending.is_empty() {
            Some(
                export
                    .jobs
                    .first()
                    .and_then(|first_id| self.jobs.iter().find(|j| j.id == *first_id))
                    .and_then(|j| j.batch_id)
                    .unwrap_or_else(|| self.alloc_conflict_batch_id()),
            )
        } else {
            None
        };
        while prepare_requested {
            let Some((operation, label)) = export.pending.pop_front() else {
                break;
            };
            let id = self.next_job;
            let mut job = Job::new(id, label.clone(), false, None);
            job.batch_id = export_batch_id;
            let Some(connection) = &self.connection else {
                export.failed = true;
                export.pending.clear();
                break;
            };
            match connection.requests.try_send(Request {
                id,
                operation,
                cancel: job.cancel.clone(),
                completion: None,
            }) {
                Ok(()) => {
                    self.next_job += 1;
                    self.jobs.push(job);
                    export.jobs.push(id);
                }
                Err(mpsc::TrySendError::Full(request)) => {
                    export
                        .pending
                        .push_front((request.operation.clone(), label));
                    break;
                }
                Err(mpsc::TrySendError::Disconnected(_)) => {
                    export.failed = true;
                    export.pending.clear();
                    break;
                }
            }
        }
        let finished = export.pending.is_empty()
            && export.jobs.iter().all(|id| {
                self.jobs
                    .iter()
                    .find(|job| job.id == *id)
                    .is_none_or(|job| job.finished)
            });
        let success = !export.failed
            && export.jobs.iter().all(|id| {
                self.jobs
                    .iter()
                    .find(|job| job.id == *id)
                    .is_some_and(|job| job.finished && job.succeeded)
            });
        if finished {
            if let Some(send) = export.ready.take() {
                if success && !export.completed {
                    let _ = send.send(native_drag::PreparedFiles {
                        paths: std::mem::take(&mut export.paths),
                        temporary: export.temporary.take(),
                    });
                }
            }
        }
        if !finished || !export.completed {
            ctx.request_repaint_after(std::time::Duration::from_millis(25));
            self.panels.native_export = Some(export);
        }
    }
    fn open_name_search(&mut self, side: Side, root: &str) {
        self.panels.search = Some(Search {
            side,
            root: root.into(),
            endpoint: self.endpoint(),
            query: String::new(),
            focus: true,
            entries: Vec::new(),
            selected: None,
            warnings: Vec::new(),
            error: String::new(),
            running: false,
            request: None,
            receive: None,
            cancel: Arc::new(AtomicBool::new(false)),
        });
    }
    pub(super) fn accept_name_search(
        &mut self,
        id: u64,
        entries: Vec<Entry>,
        warnings: Vec<String>,
    ) {
        let endpoint = self.endpoint();
        if let Some(search) = &mut self.panels.search {
            if search.request == Some(id)
                && search.endpoint == endpoint
                && !search.cancel.load(Ordering::Relaxed)
            {
                search.entries = entries;
                search.selected = (!search.entries.is_empty()).then_some(0);
                search.warnings = warnings;
                search.running = false;
                search.request = None;
            }
        }
    }
    fn name_search_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut search) = self.panels.search.take() else {
            return;
        };
        if search.side == Side::Remote && (!self.connected || search.endpoint != self.endpoint()) {
            return;
        }
        if let Some(receiver) = &search.receive {
            match receiver.try_recv() {
                Ok(result) => {
                    search.running = false;
                    search.receive = None;
                    match result {
                        Ok((entries, warnings)) => {
                            search.entries = entries;
                            search.selected = (!search.entries.is_empty()).then_some(0);
                            search.warnings = warnings;
                        }
                        Err(error) => search.error = error,
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    search.running = false;
                    search.receive = None;
                    search.error = crate::i18n::text("msg.f9d1adebb78a906d").into();
                }
                _ => {}
            }
        }
        if let Some(id) = search.request {
            if let Some(job) = self.jobs.iter().find(|job| job.id == id && job.finished) {
                search.running = false;
                search.request = None;
                if !job.succeeded {
                    search.error = job.state.display();
                } else if search.cancel.load(Ordering::Relaxed) {
                    search.error = crate::i18n::text("msg.e5a74991d2807f9c").into();
                }
            }
        }
        let mut open = true;
        let mut close = false;
        let mut submit = false;
        let mut selected = None;
        crate::ui_dialogs::Window::new("msg.75b54c0607478fbf")
            .id(egui::Id::unique(("file-name-search", self.ui_namespace)))
            .open(&mut open)
            .collapsible(false)
            .default_size([700.0, 500.0])
            .resizable(true)
            .body_scroll(false)
            .show(ctx, |ui| {
                ui.add(
                    egui::Label::new(crate::tr_format!("msg.2f02db298bfc8e3d", search.root)).wrap(),
                );
                ui.small(crate::i18n::text("msg.b87fc302ea79f521"));
                ui.horizontal_wrapped(|ui| {
                    let action = crate::i18n::text(if search.running {
                        "msg.3396400da0c46e24"
                    } else {
                        "msg.200f5bb9e4e65ab3"
                    });
                    let button_width = ui
                        .ctx()
                        .fonts_mut(|fonts| {
                            fonts.layout_no_wrap(
                                action.into(),
                                egui::TextStyle::Button.resolve(ui.style()),
                                egui::Color32::WHITE,
                            )
                        })
                        .size()
                        .x
                        + 2.0 * ui.spacing().button_padding.x;
                    let margin = egui::Margin::symmetric(4, 2);
                    let full_width = ui.available_width() - margin.sum().x;
                    let inline_width = full_width - button_width - ui.spacing().item_spacing.x;
                    let query_width = if inline_width >= 80.0 {
                        inline_width
                    } else {
                        full_width
                    };
                    let response = ui
                        .add_enabled_ui(!search.running, |ui| {
                            crate::ui_widgets::pasteable_singleline_with_id(
                                ui,
                                ui.make_persistent_id("file-name-search-query"),
                                egui::TextEdit::singleline(&mut search.query)
                                    .hint_text(crate::i18n::text("msg.9bb4e67c1d853cbc"))
                                    .margin(margin)
                                    .desired_width(query_width),
                            )
                        })
                        .inner;
                    
                    if search.focus {
                        response.request_focus();
                        search.focus = false;
                    }
                    submit = !search.running
                        && (response.has_focus() || response.lost_focus())
                        && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    if search.running {
                        if ui.button(action).clicked() {
                            search.cancel.store(true, Ordering::Relaxed);
                        }
                    } else {
                        let button = ui.add_enabled(
                            !search.query.trim().is_empty(),
                            crate::ui_widgets::primary_button(ui, action),
                        );
                        submit |= button.clicked();
                        
                    }
                });
                if search.running {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(crate::i18n::text("msg.cf30e3d134934d1a"));
                    });
                    ctx.request_repaint_after(std::time::Duration::from_millis(50));
                }
                ui.label(crate::tr_format!(
                    "msg.065287e716b13582",
                    search.entries.len()
                ));
                crate::ui_widgets::error_notification(ui, &search.error);
                if !search.warnings.is_empty() {
                    ui.collapsing(
                        crate::tr_format!("msg.9835350f8b32b9cd", search.warnings.len()),
                        |ui| {
                            egui::ScrollArea::vertical()
                                .max_height(100.0)
                                .show(ui, |ui| {
                                    for warning in &search.warnings {
                                        ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(warning)
                                                    .color(ui.visuals().warn_fg_color),
                                            )
                                            .wrap(),
                                        );
                                    }
                                });
                        },
                    );
                }
                let row_height = (ui.text_style_height(&egui::TextStyle::Button)
                    + 2.0 * ui.spacing().button_padding.y)
                    .max(ui.spacing().interact_size.y);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .max_height((ui.available_height() - 50.0).max(60.0))
                    .show_rows(
                        ui,
                        row_height,
                        search.entries.len(),
                        |ui, range| {
                            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                            
                            for index in range {
                                let entry = &search.entries[index];
                                let response = ui
                                    .selectable_label(
                                        search.selected == Some(index),
                                        format!(
                                            "{} {}   {}",
                                            if entry.directory { "▸" } else { "·" },
                                            entry.name,
                                            parent(search.side, &entry.path),
                                        ),
                                    )
                                    .on_hover_ui(|ui| {
                                        ui.add(egui::Label::new(&entry.path).wrap());
                                        ui.small(crate::i18n::text("msg.6cbfa803fb6be66a"));
                                    });
                                
                                if response.clicked() {
                                    search.selected = Some(index);
                                }
                                if response.double_clicked() {
                                    selected = Some(entry.clone());
                                }
                            }
                            
                        },
                    );
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    if ui
                        .button(crate::i18n::text("msg.a7a4033657e89fc9"))
                        .clicked()
                    {
                        close = true;
                    }
                    if ui
                        .add_enabled(
                            search
                                .selected
                                .is_some_and(|index| index < search.entries.len()),
                            crate::ui_widgets::primary_button(
                                ui,
                                crate::i18n::text("msg.91f7bab0648aa213"),
                            ),
                        )
                        .clicked()
                    {
                        selected = search
                            .selected
                            .and_then(|index| search.entries.get(index))
                            .cloned();
                    }
                });
            });
        if let Some(entry) = selected {
            self.navigate_search_result(search.side, entry);
            return;
        }
        if !open || close {
            return;
        }
        if submit && !search.query.trim().is_empty() {
            search.cancel.store(true, Ordering::Relaxed);
            search.cancel = Arc::new(AtomicBool::new(false));
            search.entries.clear();
            search.selected = None;
            search.warnings.clear();
            search.error.clear();
            if search.side == Side::Local {
                let (send, receive) = mpsc::channel();
                let root = search.root.clone();
                let query = search.query.clone();
                let cancel = search.cancel.clone();
                let context = ctx.clone();
                thread::spawn(move || {
                    let result = crate::file_ops::search_local(&root, &query, &cancel)
                        .map_err(|error| error.to_string());
                    let _ = send.send(result);
                    context.request_repaint();
                });
                search.receive = Some(receive);
                search.running = true;
            } else if let Some(id) = self.queue(
                Operation::SearchNames {
                    root: search.root.clone(),
                    query: search.query.clone(),
                },
                crate::i18n::text("msg.f4b6f6420f69a4ef").into(),
                false,
            ) {
                search.request = Some(id);
                search.running = true;
                if let Some(job) = self.jobs.iter().find(|job| job.id == id) {
                    search.cancel = job.cancel.clone();
                }
            } else {
                search.error = crate::i18n::text("msg.cab03599612f5636").into();
            }
        }
        self.panels.search = Some(search);
    }
    fn navigate_search_result(&mut self, side: Side, entry: Entry) {
        let directory = if entry.directory {
            entry.path.clone()
        } else {
            parent(side, &entry.path)
        };
        self.panels.active = side;
        if side == Side::Remote {
            self.follow_terminal = false;
            self.explorer_root = directory.clone();
            self.panels.remote.address = directory.clone();
            self.panels.remote.selection.paths.clear();
            self.panels
                .remote
                .selection
                .paths
                .insert(entry.path.clone());
            self.reveal_path = Some(entry.path);
            self.remote_list(directory);
        } else {
            self.panels.local.address = directory.clone();
            self.panels.local.selection.paths.clear();
            self.panels.local.selection.paths.insert(entry.path);
            self.local_list(PathBuf::from(directory));
        }
    }
    pub(super) fn panel_dialogs(&mut self, ctx: &egui::Context) {
        self.name_search_dialog(ctx);
        let Some(mut dialog) = self.panels.dialog.take() else {
            return;
        };
        let mut submit = false;
        let mut cancel = false;
        let (side, endpoint) = match &dialog {
            Dialog::Create { side, endpoint, .. }
            | Dialog::Delete { side, endpoint, .. }
            | Dialog::Archive { side, endpoint, .. }
            | Dialog::Rename { side, endpoint, .. }
            | Dialog::Hardlink { side, endpoint, .. }
            | Dialog::Permissions { side, endpoint, .. }
            | Dialog::ConfirmFtpOverwrite { side, endpoint, .. } => (*side, endpoint.clone()),
        };
        let valid = (side == Side::Local || self.connected && endpoint == self.endpoint())
            && match &dialog {
                Dialog::Create { parent, name, .. } => child(side, parent, name).is_ok(),
                Dialog::Archive { name, .. } => crate::file_ops::archive_name(name).is_ok(),
                Dialog::Rename { path, name, .. } => child(side, &parent(side, path), name).is_ok(),
                Dialog::Hardlink { parent, name, .. } => {
                    self.supports_remote_hardlink() && child(Side::Remote, parent, name).is_ok()
                }
                Dialog::Permissions { mode, .. } if side == Side::Remote => {
                    u32::from_str_radix(mode.trim(), 8).is_ok_and(|mode| mode <= 0o7777)
                }
                _ => true,
            };
        let title = match dialog {
            Dialog::Create { file: true, .. } => crate::i18n::text("msg.590f13962f91d170"),
            Dialog::Create { file: false, .. } => crate::i18n::text("msg.fcead30f269d035a"),
            Dialog::Delete { .. } => crate::i18n::text("msg.3dcf283647dce679"),
            Dialog::Archive { .. } => crate::i18n::text("msg.496db7ede2f81e13"),
            Dialog::Rename { .. } => crate::i18n::text("msg.194306e20807e8a7"),
            Dialog::Hardlink { .. } => crate::i18n::text(PHRASE_CREATE_HARDLINK),
            Dialog::Permissions { .. } => crate::i18n::text("msg.94cb2e28c3d22d94"),
            Dialog::ConfirmFtpOverwrite { .. } => crate::i18n::text("msg.190e2d85be75a4a4"),
        };
        let delete_prod_header = if side == Side::Remote && matches!(dialog, Dialog::Delete { .. })
        {
            self.remote_prod_header()
        } else {
            None
        };
        let mut dialog_open = true;
        let owner = self.panels.dialog_owner.unwrap_or(egui::ViewportId::ROOT);
        crate::ui_dialogs::Window::new_display(title)
            .open(&mut dialog_open)
            .id(egui::Id::unique(("file-operation-dialog", self.ui_namespace)))
            .owner(owner)
            .collapsible(false)
            .modal(true)
            .resizable(true)
            .show(ctx, |ui| {
                if let Some(header) = &delete_prod_header {
                    strip_enter_keys(ui);
                    render_prod_warning_banner(ui, header);
                }
                match &mut dialog {
                    Dialog::Create { name, focus, .. } => {
                        ui.horizontal(|ui| {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.121601ce3f85ea70"),
                            );
                            let response = crate::ui_widgets::pasteable_singleline(
                                ui,
                                egui::TextEdit::singleline(name).desired_width(f32::INFINITY),
                            );
                            if *focus {
                                response.request_focus();
                                *focus = false;
                            }
                        });
                    }
                    Dialog::Delete { items, .. } => {
                        ui.label(crate::tr_format!("msg.f8470a052a09b2c3", items.len()));
                        for entry in items.iter().take(6) {
                            ui.label(&entry.name);
                        }
                        if items.len() > 6 {
                            ui.label(
                                egui::RichText::new(crate::tr_format!(
                                    "msg.a1575e90e8e50e3b",
                                    items.len() - 6
                                ))
                                .weak(),
                            );
                        }
                        if items.iter().any(|entry| entry.directory) {
                            ui.label(crate::i18n::text("msg.df8276b49fdde352"));
                        }
                    }
                    Dialog::Archive { name, focus, .. } => {
                        ui.horizontal(|ui| {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.fe729f261ce49311"),
                            );
                            let response = crate::ui_widgets::pasteable_singleline(
                                ui,
                                egui::TextEdit::singleline(name).desired_width(f32::INFINITY),
                            );
                            if *focus {
                                response.request_focus();
                                *focus = false;
                            }
                        });
                    }
                    Dialog::Rename { name, focus, .. } => {
                        ui.horizontal(|ui| {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.121601ce3f85ea70"),
                            );
                            let response = crate::ui_widgets::pasteable_singleline(
                                ui,
                                egui::TextEdit::singleline(name).desired_width(f32::INFINITY),
                            );
                            if *focus {
                                response.request_focus();
                                *focus = false;
                            }
                        });
                    }
                    Dialog::Hardlink { name, focus, .. } => {
                        ui.horizontal(|ui| {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.121601ce3f85ea70"),
                            );
                            let response = crate::ui_widgets::pasteable_singleline(
                                ui,
                                egui::TextEdit::singleline(name).desired_width(f32::INFINITY),
                            );
                            if *focus {
                                response.request_focus();
                                *focus = false;
                            }
                        });
                    }
                    Dialog::Permissions { mode, readonly, .. } => {
                        if side == Side::Remote {
                            let parsed = u32::from_str_radix(mode.trim(), 8)
                                .ok()
                                .filter(|&m| m <= 0o7777);
                            let mut bits = parsed.unwrap_or(0o644);
                            let enabled = parsed.is_some();
                            let mut changed = false;

                            egui::Grid::new("remote-permissions-grid")
                                .num_columns(4)
                                .spacing([12.0, 6.0])
                                .show(ui, |ui| {
                                    ui.label("");
                                    ui.strong(crate::i18n::text("msg.1919a311997d1242"));
                                    ui.strong(crate::i18n::text("msg.1d80e1757a7a8273"));
                                    ui.strong(crate::i18n::text("msg.2a5190c6f8aaa8d3"));
                                    ui.end_row();

                                    for (row_label, shift) in [
                                        ("msg.e26fad28538283b7", 6u32),
                                        ("msg.907efbd4ce48253b", 3u32),
                                        ("msg.5f075a761f87fcb3", 0u32),
                                    ] {
                                        ui.label(crate::i18n::text(row_label));
                                        for bit in [4u32, 2u32, 1u32] {
                                            let mask = bit << shift;
                                            let mut checked = (bits & mask) != 0;
                                            if ui
                                                .add_enabled(enabled, egui::Checkbox::new(&mut checked, ""))
                                                .changed()
                                            {
                                                if checked {
                                                    bits |= mask;
                                                } else {
                                                    bits &= !mask;
                                                }
                                                changed = true;
                                            }
                                        }
                                        ui.end_row();
                                    }
                                });

                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.label(crate::i18n::text("msg.a7e58964c1a43077"));
                                for (label, mask) in [
                                    ("SetUID", 0o4000u32),
                                    ("SetGID", 0o2000u32),
                                    ("Sticky", 0o1000u32),
                                ] {
                                    let mut checked = (bits & mask) != 0;
                                    if ui
                                        .add_enabled(enabled, egui::Checkbox::new(&mut checked, label))
                                        .changed()
                                    {
                                        if checked {
                                            bits |= mask;
                                        } else {
                                            bits &= !mask;
                                        }
                                        changed = true;
                                    }
                                }
                            });

                            if changed {
                                *mode = if bits > 0o777 {
                                    format!("{bits:04o}")
                                } else {
                                    format!("{bits:03o}")
                                };
                            }

                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                crate::ui_widgets::field_label(
                                    ui,
                                    crate::i18n::text("msg.ee8810da1a894589"),
                                );
                                crate::ui_widgets::pasteable_singleline(
                                    ui,
                                    egui::TextEdit::singleline(mode).desired_width(72.0),
                                );
                                if let Some(m) = u32::from_str_radix(mode.trim(), 8)
                                    .ok()
                                    .filter(|&m| m <= 0o7777)
                                {
                                    ui.add_space(8.0);
                                    ui.label(crate::i18n::text("msg.2e6bea15019bacfd"));
                                    ui.monospace(format_symbolic_mode(m));
                                } else {
                                    ui.colored_label(
                                        egui::Color32::from_rgb(248, 113, 113),
                                        crate::i18n::text("msg.6373ca481714831f"),
                                    );
                                }
                            });
                        } else {
                            ui.checkbox(readonly, crate::i18n::text("msg.50cee3d628b17475"));
                        }
                    }
                    Dialog::ConfirmFtpOverwrite { entries, .. } => {
                        ui.label(crate::i18n::text("msg.bc2865e70abb3352"));
                        ui.label(
                            egui::RichText::new(crate::tr_format!(
                                "msg.6e698153260426b5",
                                count = entries.len()
                            ))
                            .weak(),
                        );
                        for entry in entries.iter().take(6) {
                            ui.label(&entry.name);
                        }
                        if entries.len() > 6 {
                            ui.label(
                                egui::RichText::new(crate::tr_format!(
                                    "msg.a1575e90e8e50e3b",
                                    entries.len() - 6
                                ))
                                .weak(),
                            );
                        }
                    }
                }
                crate::ui_widgets::error_notification(ui, &self.error);
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    cancel = ui
                        .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                        .clicked();

                    submit = match dialog {
                        Dialog::Delete { .. } => crate::ui_widgets::destructive_enabled(
                            ui,
                            valid,
                            crate::i18n::text("msg.be99b13612015a48"),
                        ),
                        Dialog::ConfirmFtpOverwrite { .. } => {
                            crate::ui_widgets::destructive_enabled(
                                ui,
                                valid,
                                crate::i18n::text("msg.c20163fda1931290"),
                            )
                        }
                        _ => crate::ui_widgets::primary_enabled(
                            ui,
                            crate::i18n::text("msg.e15f960d93eb4ee8"),
                            valid,
                        ),
                    }
                    .clicked();
                });
                let allow_enter = match dialog {
                    Dialog::Delete { .. }
                    | Dialog::ConfirmFtpOverwrite { .. }
                    | Dialog::Permissions { .. } => false,
                    Dialog::Create { .. }
                    | Dialog::Rename { .. }
                    | Dialog::Hardlink { .. }
                    | Dialog::Archive { .. } => true,
                };
                if allow_enter
                    && valid
                    && !cancel
                    && ui.input_mut(|input| {
                        input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                    })
                {
                    submit = true;
                }
                if !submit
                    && ui.input_mut(|input| {
                        input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                    })
                {
                    cancel = true;
                }
            });
        if !dialog_open {
            cancel = true;
        }
        if submit {
            let result = (|| -> Result<()> {
                match &dialog {
                    Dialog::Create {
                        parent,
                        file,
                        name,
                        ..
                    } => {
                        let path = child(side, parent, name)?;
                        if *file {
                            self.create_panel_file(side, path);
                        } else {
                            self.create_panel_directory(side, path);
                        }
                    }
                    Dialog::Delete { items, .. } => {
                        for entry in items.clone() {
                            if side == Side::Remote {
                                self.queue(
                                    Operation::Remove {
                                        path: entry.path,
                                        directory: entry.directory,
                                        recursive: entry.directory,
                                    },
                                    crate::i18n::text("msg.303c2b490a512178").into(),
                                    true,
                                );
                            } else {
                                self.local_job(move || {
                                    crate::file_ops::remove_local(Path::new(&entry.path))
                                });
                            }
                        }
                    }
                    Dialog::Archive {
                        items,
                        directory,
                        name,
                        ..
                    } => {
                        let destination =
                            child(side, directory, &crate::file_ops::archive_name(name)?)?;
                        let paths = items
                            .iter()
                            .map(|entry| entry.path.clone())
                            .collect::<Vec<_>>();
                        if side == Side::Remote {
                            self.queue(
                                Operation::Compress { paths, destination },
                                crate::i18n::text("msg.813b17a9db48d4f6").into(),
                                true,
                            );
                        } else {
                            self.local_job(move || {
                                crate::file_ops::compress_local(&paths, Path::new(&destination))
                            });
                        }
                    }
                    Dialog::Rename { path, name, .. } => {
                        let destination = child(side, &parent(side, path), name)?;
                        if side == Side::Remote {
                            self.queue(
                                Operation::Rename {
                                    from: path.clone(),
                                    to: destination,
                                },
                                crate::i18n::text("msg.eaf79a738652944c").into(),
                                true,
                            );
                        } else {
                            let path = path.clone();
                            self.local_job(move || {
                                rename_local_entry(Path::new(&path), Path::new(&destination))
                            });
                        }
                    }
                    Dialog::Hardlink {
                        source,
                        parent,
                        name,
                        ..
                    } => {
                        let destination = child(Side::Remote, parent, name)?;
                        self.request_remote_hardlink(source.clone(), destination);
                    }
                    Dialog::ConfirmFtpOverwrite {
                        source,
                        entries,
                        target,
                        directory,
                        source_endpoint,
                        ..
                    } => {
                        self.copy_items_with_overwrite(
                            *source,
                            entries.clone(),
                            *target,
                            directory,
                            source_endpoint,
                            true,
                        );
                    }
                    Dialog::Permissions {
                        items,
                        mode,
                        readonly,
                        ..
                    } => {
                        for entry in items.clone() {
                            if side == Side::Remote {
                                let mode = u32::from_str_radix(mode.trim(), 8)?;
                                if mode > 0o7777 {
                                    bail!(crate::i18n::text("msg.6373ca481714831f"));
                                }
                                self.queue(
                                    Operation::Chmod {
                                        path: entry.path,
                                        mode,
                                    },
                                    crate::i18n::text("msg.7e7c9cd9d45c8cc3").into(),
                                    true,
                                );
                            } else {
                                let readonly = *readonly;
                                self.local_job(move || {
                                    apply_local_readonly(Path::new(&entry.path), readonly)
                                });
                            }
                        }
                    }
                }
                Ok(())
            })();
            if let Err(error) = result {
                self.error = error.to_string();
                self.panels.dialog = Some(dialog);
            }
        } else if !cancel {
            self.panels.dialog = Some(dialog);
        }
    }
}







fn is_cross_device_error(err: &std::io::Error) -> bool {
    if err.kind() == std::io::ErrorKind::CrossesDevices {
        return true;
    }
    #[cfg(unix)]
    if err.raw_os_error() == Some(libc::EXDEV) {
        return true;
    }
    #[cfg(windows)]
    if err.raw_os_error() == Some(17) {
        return true;
    }
    false
}

fn rename_local_noclobber(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::MoveFileW;
        let wide = |p: &Path| p.as_os_str().encode_wide().chain(Some(0)).collect::<Vec<_>>();
        // SAFETY: Both `wide(from)` and `wide(to)` are NUL-terminated UTF-16 buffers alive across the call.
        if unsafe { MoveFileW(wide(from).as_ptr(), wide(to).as_ptr()) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(target_os = "linux")]
    {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let from_c = CString::new(from.as_os_str().as_bytes())
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid path"))?;
        let to_c = CString::new(to.as_os_str().as_bytes())
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid path"))?;
        // SAFETY: `from_c` and `to_c` are valid NUL-terminated C strings and `AT_FDCWD` is valid.
        if unsafe {
            libc::renameat2(
                libc::AT_FDCWD,
                from_c.as_ptr(),
                libc::AT_FDCWD,
                to_c.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        } != 0
        {
            let err = std::io::Error::last_os_error();
            let unsupported = matches!(
                err.raw_os_error(),
                Some(libc::EINVAL | libc::ENOSYS | libc::EOPNOTSUPP | libc::ENOTSUP)
            );
            if !unsupported {
                return Err(err);
            }
            match std::fs::symlink_metadata(to) {
                Ok(_) => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::AlreadyExists,
                        "destination exists",
                    ));
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
            if from.is_dir() {
                return std::fs::rename(from, to);
            }
            match std::fs::hard_link(from, to) {
                Ok(()) => {
                    let _ = std::fs::remove_file(from);
                    return Ok(());
                }
                Err(link_err)
                    if matches!(
                        link_err.raw_os_error(),
                        Some(
                            libc::EOPNOTSUPP
                                | libc::ENOTSUP
                                | libc::ENOSYS
                                | libc::EXDEV
                                | libc::EPERM
                                | libc::EINVAL
                        )
                    ) => {}
                Err(link_err) => return Err(link_err),
            }
            use std::os::unix::fs::OpenOptionsExt;
            let marker = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW)
                .open(to)?;
            drop(marker);
            if let Err(rename_err) = std::fs::rename(from, to) {
                let _ = std::fs::remove_file(to);
                return Err(rename_err);
            }
        }
        Ok(())
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        std::fs::rename(from, to)
    }
}

fn move_local_entry_inner(
    from: &Path,
    to: &Path,
    overwrite: bool,
    force_cross_device: bool,
) -> Result<()> {
    if from == to {
        return Ok(());
    }
    let src_meta = std::fs::symlink_metadata(from)?;
    if crate::sftp::local_link(&src_meta) {
        bail!(crate::file_ops::LocalizedFileError("msg.af6f902e0515b407"));
    }
    match std::fs::symlink_metadata(to) {
        Ok(meta) if crate::sftp::local_link(&meta) => {
            bail!(crate::tr_format!("msg.02c99a8b76f9b39b", to.display()));
        }
        Ok(_) if !overwrite => {
            bail!(crate::file_ops::LocalizedFileError("msg.b4be0c8928aa4f2f"));
        }
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err.into()),
    }
    let parent = to
        .parent()
        .context(crate::file_ops::LocalizedFileError("msg.19d11a1a74494250"))?;
    let _guards = crate::file_ops::guard_destination(parent)?;

    let rename_result = if force_cross_device {
        Err(std::io::Error::from(std::io::ErrorKind::CrossesDevices))
    } else if overwrite {
        std::fs::rename(from, to)
    } else {
        rename_local_noclobber(from, to)
    };
    match rename_result {
        Ok(()) => Ok(()),
        Err(err) if is_cross_device_error(&err) => {
            drop(_guards);
            let cancel = AtomicBool::new(false);
            crate::file_ops::copy_local_cancellable(from, to, overwrite, true, &cancel)?;
            crate::file_ops::remove_verified_local(from, to, &cancel)?;
            Ok(())
        }
        Err(err) => Err(err.into()),
    }
}

fn move_local_entry(from: &Path, to: &Path, overwrite: bool) -> Result<()> {
    move_local_entry_inner(from, to, overwrite, false)
}

fn rename_local_entry(source: &Path, destination: &Path) -> Result<()> {
    if source == destination {
        return Ok(());
    }
    let case_only_same_file = {
        #[cfg(windows)]
        {
            let same_parent = source.parent() == destination.parent();
            let same_name_ci = source
                .file_name()
                .zip(destination.file_name())
                .is_some_and(|(a, b)| {
                    let a = a.to_string_lossy();
                    let b = b.to_string_lossy();
                    a.eq_ignore_ascii_case(&b) || a.to_lowercase() == b.to_lowercase()
                });
            same_parent
                && same_name_ci
                && same_file::is_same_file(source, destination).unwrap_or(false)
        }
        #[cfg(not(windows))]
        {
            false
        }
    };
    if !case_only_same_file && std::fs::symlink_metadata(destination).is_ok() {
        bail!(crate::i18n::text("msg.b4be0c8928aa4f2f"));
    }
    std::fs::rename(source, destination)?;
    Ok(())
}

fn apply_local_readonly(path: &Path, readonly: bool) -> Result<()> {
    let metadata = std::fs::symlink_metadata(path)?;
    if crate::sftp::local_link(&metadata) {
        bail!(crate::tr_format!("msg.02c99a8b76f9b39b", path.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let current = metadata.permissions().mode() & 0o7777;
        let updated = if readonly {
            current & !0o222
        } else {
            current | 0o200
        };
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(updated))?;
    }
    #[cfg(not(unix))]
    {
        let mut permissions = metadata.permissions();
        permissions.set_readonly(readonly);
        std::fs::set_permissions(path, permissions)?;
    }
    Ok(())
}




