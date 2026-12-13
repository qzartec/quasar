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
    Size,
    Modified,
}

#[derive(Default, Clone)]
pub(super) struct View {
    pub selection: Selection,
    expanded: HashSet<String>,
    inline: Option<Create>,
    pub pending: HashSet<String>,
    pub address: String,
    type_ahead: TypeAhead,
    keyboard_ids: HashMap<egui::ViewportId, egui::Id>,
    context: String,
    pending_selection: Option<String>,
    scroll_to: Option<String>,
    scroll_seen: HashSet<egui::Id>,
    focus_list: bool,
    can_paste: bool,
    sort_column: SortColumn,
    sort_descending: bool,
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
        if self.scope != Some(scope) || now - self.time > 1.0 || now < self.time {
            self.prefix.clear();
        }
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
    if view.inline.is_some()
        || !ui.is_enabled()
        || !ui.memory(|memory| memory.has_focus(focus))
        || ui.memory(|memory| memory.any_popup_open())
        || ui.input(|input| input.viewport().focused == Some(false))
    {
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
                    ..
                } if !view.type_ahead.prefix.is_empty() => {
                    view.type_ahead.prefix.pop();
                    view.type_ahead.time = now;
                    view.type_ahead
                        .find(rows, view.selection.anchor.as_deref(), false)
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
struct RemoteCreate {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowMenuAction {
    Open,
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
) -> [(bool, RowMenuAction, &'static str, &'static str, bool); 15] {
    use RowMenuAction::{CreateFile, CreateFolder, Open, Operation, Refresh};
    let any = !selected.is_empty();
    let copy = if sidebar {
        ("msg.5fada1cf782d881c", "", any)
    } else {
        ("msg.78f3d551f326c32c", "F5", other_panel && any)
    };
    let move_shortcut = if sidebar { "" } else { "F6" };
    let refresh_shortcut = if sidebar { "F5" } else { "Ctrl+R" };
    [
        (false, Open, "msg.ea1f40824607e0d1", "Enter", single && (entry.directory || entry.regular)),
        (false, Operation(Action::ClipboardCut), "msg.1ea87aea0a4f1c25", "Ctrl+X", any),
        (false, Operation(Action::ClipboardCopy), "msg.1ecddf40bfeb28ab", "Ctrl+C", any),
        (false, Operation(Action::ClipboardPaste), "msg.ec79f4d0c884351f", "Ctrl+V", can_paste),
        (false, Operation(Action::Delete), "msg.94a38117f5e59648", "Del", any),
        (true, RowMenuAction::Copy, copy.0, copy.1, copy.2),
        (false, Operation(Action::Move), "msg.0a31c2682937b8f9", move_shortcut, !sidebar && other_panel && any),
        (false, RowMenuAction::Backup, "msg.707833f6cebca33c", "", entry.regular || entry.directory),
        (false, Operation(Action::Compress), "msg.b892ef43f156a696", "", extended_operations && any),
        (false, Operation(Action::Extract), "msg.fafc7570cb373067", "",
            extended_operations && any && selected.iter().all(|item| item.regular && archive_file(&item.name))),
        (true, CreateFolder, "msg.fcead30f269d035a", "Ctrl+Shift+N", true),
        (false, CreateFile, "msg.590f13962f91d170", "", extended_operations),
        (false, Refresh, "msg.9813c6370359aa62", refresh_shortcut, true),
        (true, Operation(Action::Rename), "msg.194306e20807e8a7", "F2", single),
        (true, Operation(Action::Permissions), "msg.94cb2e28c3d22d94", "Alt+Enter", extended_operations && any),
    ].map(|(separator, action, key, shortcut, enabled)| (separator, action, key, shortcut, connected && enabled))
}

fn show_row_menu(
    ui: &mut egui::Ui,
    entries: [(bool, RowMenuAction, &'static str, &'static str, bool); 15],
) -> Option<RowMenuAction> {
    let available = ui.ctx().screen_rect().right() - ui.cursor().left() - 8.;
    ui.set_max_width(available.clamp(1., 340.));
    for (separator, action, key, shortcut, enabled) in entries {
        if separator {
            ui.separator();
        }
        let mut button = egui::Button::new(crate::i18n::text(key)).wrap();
        if !shortcut.is_empty() {
            button = button.shortcut_text(shortcut);
        }
        let response = ui.add_enabled(enabled, button);
        
        
        if response.clicked() {
            ui.close_menu();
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
    let available = ui.ctx().screen_rect().right() - ui.cursor().left() - 8.;
    ui.set_max_width(available.clamp(1., 340.));
    let refresh_shortcut = if sidebar { "F5" } else { "Ctrl+R" };
    if ui
        .add_enabled(
            connected && view.can_paste,
            egui::Button::new(crate::i18n::text("msg.ec79f4d0c884351f"))
                .shortcut_text("Ctrl+V")
                .wrap(),
        )
        .clicked()
    {
        ui.close_menu();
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
        ui.close_menu();
        start_create(view, side, root, cache);
    }
    if ui
        .add_enabled(
            connected && extended_operations,
            egui::Button::new(crate::i18n::text("msg.590f13962f91d170")).wrap(),
        )
        .clicked()
    {
        ui.close_menu();
        start_create_kind(view, side, root, cache, true);
    }
    if ui
        .add_enabled(
            connected,
            egui::Button::new(crate::i18n::text("msg.9813c6370359aa62"))
                .shortcut_text(refresh_shortcut)
                .wrap(),
        )
        .clicked()
    {
        ui.close_menu();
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
    let rounding = egui::Rounding::same(4.0);
    painter.rect(
        rect,
        rounding,
        egui::Color32::from_rgb(18, 22, 26),
        egui::Stroke::new(1.0, egui::Color32::from_rgb(54, 68, 76)),
    );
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
struct LocalCopy {
    progress: crate::file_ops::CopyProgress,
    expected_bytes: u64,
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
    OpenPanels,
    DropError(String),
}
enum Dialog {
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
struct Search {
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

#[derive(Default)]
pub(super) struct State {
    pub remote: View,
    pub local: View,
    
    
    active: Side,
    created_local: Vec<LocalCreate>,
    created_remote: Vec<RemoteCreate>,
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
    dialog: Option<Dialog>,
    dialog_owner: Option<egui::ViewportId>,
    pub(super) clipboard: Option<FileClipboard>,
    pending_cut_clear: Option<(u64, Arc<AtomicBool>)>,
    pub(super) pending_remote_cut_clear: Option<(u64, Vec<u64>)>,
    pub(super) cleared_clipboard_epoch: Option<u64>,
    search: Option<Search>,
    work: Option<mpsc::Receiver<Result<()>>>,
    queue: VecDeque<Box<dyn FnOnce() -> Result<()> + Send>>,
    local_copies: VecDeque<Arc<LocalCopy>>,
    local_copy_batch_done: u64,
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
    egui::Frame::none()
        .fill(egui::Color32::from_rgba_unmultiplied(120, 26, 26, 95))
        .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(210, 82, 82)))
        .rounding(4.0)
        .inner_margin(egui::Margin::symmetric(8.0, 5.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                let (close_rect, close_resp) =
                    ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::click());
                let stroke = if close_resp.hovered() {
                    egui::Stroke::new(1.5_f32, egui::Color32::WHITE)
                } else {
                    egui::Stroke::new(1.2_f32, egui::Color32::LIGHT_RED)
                };
                crate::ui_widgets::paint_icon(
                    ui,
                    close_rect.shrink(3.5),
                    Icon::Close,
                    stroke,
                );
                if close_resp
                    .on_hover_text(crate::i18n::text("msg.a7a4033657e89fc9"))
                    .clicked()
                {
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
    if side == Side::Remote {
        remote_parent(path)
    } else {
        Path::new(path)
            .parent()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.into())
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
        let Some(path) = file.path else {
            saw_non_local = true;
            continue;
        };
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
fn compare_entries(a: &Entry, b: &Entry, col: SortColumn, desc: bool) -> std::cmp::Ordering {
    let dir_ord = b.directory.cmp(&a.directory);
    if dir_ord != std::cmp::Ordering::Equal {
        return dir_ord;
    }
    let name_ord = || {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    };
    let primary = match col {
        SortColumn::Name => name_ord(),
        SortColumn::Size => a
            .size
            .unwrap_or(0)
            .cmp(&b.size.unwrap_or(0))
            .then_with(name_ord),
        SortColumn::Modified => a
            .modified
            .unwrap_or(0)
            .cmp(&b.modified.unwrap_or(0))
            .then_with(name_ord),
    };
    if desc {
        primary.reverse()
    } else {
        primary
    }
}

fn flatten(
    root: &str,
    cache: &HashMap<String, Vec<Entry>>,
    expanded: &HashSet<String>,
    depth: usize,
    sort_column: SortColumn,
    sort_descending: bool,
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
        output.push((entry.clone(), depth));
        if entry.directory && expanded.contains(&entry.path) {
            flatten(
                &entry.path,
                cache,
                expanded,
                depth + 1,
                sort_column,
                sort_descending,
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
    if !row.hovered() || ui.memory(|memory| memory.any_popup_open()) {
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
    let screen = ui.ctx().screen_rect();
    let width = (screen.right() - left - 16.0).min(480.0);
    if width < 24.0 {
        return;
    }
    let font = egui::TextStyle::Body.resolve(ui.style());
    let galley =
        ui.fonts(|fonts| fonts.layout(name.to_owned(), font, ui.visuals().text_color(), width));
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
    let mut cancel = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(
            (depth as f32 * ui.spacing().indent + 18.0).min((ui.available_width() - 40.0).max(0.0)),
        );
        let response = ui.add(
            egui::TextEdit::singleline(&mut create.text)
                .id_salt(("new-entry-name", &create.parent))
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
        cancel = ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    });
    if submit && !create.text.trim().is_empty() {
        events.push(Event::Create(
            create.parent.clone(),
            create.text.trim().into(),
            create.file,
        ));
        view.inline = None;
        view.focus_list = true;
    }
    if cancel {
        view.inline = None;
        view.focus_list = true;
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
    let single = selected.len() == 1;
    ui.push_id(id, |ui| {
        view.bind(format!("{endpoint}\0{root}"));
        if sidebar {
            ui.horizontal_wrapped(|ui| {
                if icon_button(
                    ui,
                    Icon::Up,
                    crate::i18n::text("msg.1a1f22d264470370"),
                    false,
                    connected && parent(side, root) != root,
                )
                .clicked()
                {
                    events.push(Event::Navigate(parent(side, root)));
                }
                if icon_button(
                    ui,
                    Icon::Refresh,
                    crate::i18n::text("msg.603e460bf59cac0f"),
                    false,
                    connected,
                )
                .clicked()
                {
                    events.push(Event::Refresh);
                }
                if icon_button(
                    ui,
                    Icon::Search,
                    crate::i18n::text("msg.d665c8fabc160c7f"),
                    false,
                    connected,
                )
                .clicked()
                {
                    events.push(Event::Search);
                }
                if icon_button(
                    ui,
                    Icon::NewFolder,
                    crate::i18n::text("msg.fcead30f269d035a"),
                    false,
                    connected,
                )
                .clicked()
                {
                    start_create(view, side, root, cache);
                }
                if icon_button(
                    ui,
                    Icon::File,
                    crate::i18n::text("msg.590f13962f91d170"),
                    false,
                    connected && extended_operations,
                )
                .clicked()
                {
                    start_create_kind(view, side, root, cache, true);
                }
                if icon_button(
                    ui,
                    Icon::Transfer,
                    if sidebar {
                        crate::i18n::text("msg.f4bfba424cabc11e")
                    } else {
                        crate::i18n::text("msg.78f3d551f326c32c")
                    },
                    false,
                    sidebar || connected && remote_available && !selected.is_empty(),
                )
                .clicked()
                {
                    events.push(if sidebar {
                        Event::OpenPanels
                    } else {
                        Event::Action(Action::Transfer)
                    });
                }
                for (icon, tip, action, enabled) in [
                    (
                        Icon::Upload,
                        crate::i18n::text("msg.9ad00ed07130dbfe"),
                        Action::Import,
                        connected,
                    ),
                    (
                        Icon::Download,
                        crate::i18n::text("msg.5fada1cf782d881c"),
                        Action::Export,
                        connected && !selected.is_empty(),
                    ),
                    (
                        Icon::Edit,
                        crate::i18n::text("msg.59792556fd068248"),
                        Action::Edit,
                        connected && single && selected[0].regular,
                    ),
                    (
                        Icon::Rename,
                        crate::i18n::text("msg.194306e20807e8a7"),
                        Action::Rename,
                        connected && single,
                    ),
                    (
                        Icon::Delete,
                        crate::i18n::text("msg.be99b13612015a48"),
                        Action::Delete,
                        connected && !selected.is_empty(),
                    ),
                    (
                        Icon::Archive,
                        crate::i18n::text("msg.b07d354e8edcb1fc"),
                        Action::Compress,
                        connected && !selected.is_empty(),
                    ),
                    (
                        Icon::Extract,
                        crate::i18n::text("msg.fafc7570cb373067"),
                        Action::Extract,
                        connected
                            && !selected.is_empty()
                            && selected
                                .iter()
                                .all(|entry| entry.regular && archive_file(&entry.name)),
                    ),
                    (
                        Icon::Power,
                        crate::i18n::text("msg.94cb2e28c3d22d94"),
                        Action::Permissions,
                        connected && !selected.is_empty(),
                    ),
                ] {
                    let enabled = enabled
                        && (extended_operations
                            || !matches!(
                                action,
                                Action::Compress | Action::Extract | Action::Permissions
                            ));
                    if icon_button(ui, icon, tip, false, enabled).clicked() {
                        events.push(Event::Action(action));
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
                            ui.memory(|m| m.is_popup_open(popup_id)),
                            connected && !recent_paths.is_empty(),
                            button_size,
                            0.0,
                        );
                        if toggle.clicked() {
                            ui.memory_mut(|m| m.toggle_popup(popup_id));
                        }
                        let address = ui.add_enabled(
                            connected,
                            egui::TextEdit::singleline(&mut view.address)
                                .desired_width(f32::INFINITY),
                        );
                        crate::ui_widgets::text_edit_context_menu(&address, connected);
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
                .min(ui.ctx().screen_rect().width() - 16.0)
                .max(180.0);
            egui::popup_below_widget(
                ui,
                popup_id,
                &row,
                egui::popup::PopupCloseBehavior::CloseOnClickOutside,
                |ui| {
                    ui.set_width(popup_width);
                    let max_height = (ui.ctx().screen_rect().height() * 0.5).clamp(80.0, 360.0);
                    egui::ScrollArea::vertical()
                        .id_salt("ssh-explorer-recent-addresses-scroll")
                        .max_height(max_height)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            for path in recent_paths.iter().take(crate::ssh_recent::MAX_RECENT) {
                                let label = ui.add(
                                    egui::SelectableLabel::new(
                                        path == root,
                                        egui::RichText::new(path),
                                    ),
                                );
                                let clicked = label.clone().on_hover_text(path).clicked();
                                if clicked {
                                    view.address = path.clone();
                                    events.push(Event::Navigate(path.clone()));
                                    ui.memory_mut(|m| m.close_popup());
                                }
                            }
                        });
                },
            );
        } else {
            let address = ui.add_enabled(
                connected,
                egui::TextEdit::singleline(&mut view.address).desired_width(f32::INFINITY),
            );
            crate::ui_widgets::text_edit_context_menu(&address, connected);
            if address.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                events.push(Event::Navigate(view.address.clone()));
            }
        }
        ui.separator();
        let total_col_width = ui.available_width().max(1.0);
        let show_size_col = total_col_width >= 210.0;
        let show_mod_col = total_col_width >= 290.0;
        let div_w = 6.0_f32;
        if view.size_col_width <= 0.0 {
            view.size_col_width = 68.0;
        }
        if view.modified_col_width <= 0.0 {
            view.modified_col_width = 104.0;
        }
        let max_mod = (total_col_width - 120.0).clamp(72.0, 200.0);
        let mod_col_w = if show_mod_col {
            view.modified_col_width.clamp(72.0, max_mod)
        } else {
            0.0
        };
        let max_size = (total_col_width - mod_col_w - 84.0).clamp(44.0, 180.0);
        let size_col_w = if show_size_col {
            view.size_col_width.clamp(44.0, max_size)
        } else {
            0.0
        };
        let dividers_total =
            if show_mod_col { div_w * 2.0 } else if show_size_col { div_w } else { 0.0 };
        let name_col_w = (total_col_width - size_col_w - mod_col_w - dividers_total).max(1.0);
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
                    egui::Stroke::new(1.0, line_color),
                );
                if d_resp.dragged() {
                    let dx = d_resp.drag_delta().x;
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
                    egui::Stroke::new(1.0, line_color),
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
            .min(ui.ctx().screen_rect().bottom() - 12.);
        let height = (usable_bottom - ui.next_widget_position().y - footer).max(0.0);
        let frame_rect = egui::Rect::from_min_size(
            ui.next_widget_position(),
            egui::vec2(ui.available_width(), height),
        );
        let focus_id = ui.id().with("file-list-keyboard");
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
        let drag_hint_id = egui::Id::new(("files-active-drag-point", ui.ctx().viewport_id()));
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
            flatten(
                root,
                cache,
                &view.expanded,
                1,
                view.sort_column,
                view.sort_descending,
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
        if connected {
            type_ahead_input(ui, view, &rows, focus_id);
        }
        let row_height = ui.text_style_height(&egui::TextStyle::Body).max(16.0) + 2.0;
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
                        let indent = (*depth as f32 * ui.spacing().indent)
                            .min((name_col_w - 50.0).max(0.0));
                        ui.add_space(indent);
                        let (toggle_rect, toggle) = ui.allocate_exact_size(
                            egui::vec2(16.0, row_height),
                            egui::Sense::click(),
                        );
                        if index == 0 {
                            let up = parent(side, root);
                            let can_go_up = connected && up != root && !up.is_empty();
                            let up_resp =
                                toggle.on_hover_text(crate::i18n::text("msg.1a1f22d264470370"));
                            let stroke = if can_go_up {
                                if up_resp.hovered() {
                                    ui.visuals().widgets.hovered.fg_stroke
                                } else {
                                    ui.visuals().widgets.inactive.fg_stroke
                                }
                            } else {
                                egui::Stroke::new(
                                    1.2,
                                    ui.visuals().weak_text_color().gamma_multiply(0.4),
                                )
                            };
                            crate::ui_widgets::paint_icon(
                                ui,
                                toggle_rect.shrink2(egui::vec2(2.5, 2.0)),
                                Icon::Up,
                                stroke,
                            );
                            if can_go_up && up_resp.clicked() {
                                list_focus.request_focus();
                                view.type_ahead = Default::default();
                                events.push(Event::Navigate(up));
                            }
                        } else if entry.directory {
                            crate::ui_widgets::paint_icon(
                                ui,
                                toggle_rect.shrink2(egui::vec2(3.0, 2.0)),
                                if view.expanded.contains(&entry.path) {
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
                        }
                        if show_size_col {
                            let remaining_name_w = (name_col_w - indent - 16.0).max(24.0);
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
                        if view.selection.paths.contains(&entry.path) {
                            ui.painter().set(
                                background,
                                egui::Shape::rect_filled(
                                    row.response.rect,
                                    2.0,
                                    ui.visuals().selection.bg_fill,
                                ),
                            );
                        }
                        let hit_rect =
                            egui::Rect::from_min_max(row.inner.rect.min, row.response.rect.max);
                        row.inner.union(ui.interact(
                            hit_rect,
                            ui.id().with("full-file-row"),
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
                    if connected && index == 0 && response.clicked() {
                        let destination = parent(side, root);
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
                                ui.visuals().selection.stroke,
                            );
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
                            if !view.selection.paths.contains(&entry.path) {
                                view.selection
                                    .click(&entry.path, &ordered, egui::Modifiers::NONE);
                            }
                            let items = items(view, cache, side);
                            let entries = row_menu_entries(
                                entry, &items, view.selection.paths.len() == 1, connected,
                                remote_available, extended_operations, sidebar, view.can_paste,
                            );
                            match show_row_menu(ui, entries) {
                                Some(RowMenuAction::Open) if entry.directory => {
                                    events.push(Event::Navigate(entry.path.clone()));
                                }
                                Some(RowMenuAction::Open) => events.push(Event::Action(Action::Edit)),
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
        if sidebar
            && connected
            && view.inline.is_none()
            && list_focus.has_focus()
            && !crate::ui_dialogs::modal_is_open(ui.ctx())
        {
            let any = !selected.is_empty();
            let single_file = selected.len() == 1 && selected[0].regular;
            if any
                && (ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Delete))
                    || ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F8)))
            {
                events.push(Event::Action(Action::Delete));
            } else if selected.len() == 1
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F2))
            {
                events.push(Event::Action(Action::Rename));
            } else if single_file
                && (ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F3))
                    || ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F4)))
            {
                events.push(Event::Action(Action::Edit));
            } else if selected.len() == 1
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
            {
                if selected[0].directory {
                    events.push(Event::Navigate(selected[0].path.clone()));
                } else if selected[0].regular {
                    events.push(Event::Action(Action::Edit));
                }
            } else if any
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::C))
            {
                events.push(Event::Action(Action::ClipboardCopy));
            } else if any
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::X))
            {
                events.push(Event::Action(Action::ClipboardCut));
            } else if view.can_paste
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::V))
            {
                events.push(Event::Action(Action::ClipboardPaste));
            } else if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::A)) {
                if let Some(entries) = cache.get(root) {
                    view.selection.paths =
                        entries.iter().map(|entry| entry.path.clone()).collect();
                    view.selection.anchor = entries.first().map(|entry| entry.path.clone());
                }
            } else if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F)) {
                events.push(Event::Search);
            } else if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F5))
                || ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::R))
            {
                events.push(Event::Refresh);
            } else if any
                && extended_operations
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::ALT, egui::Key::Enter))
            {
                events.push(Event::Action(Action::Permissions));
            } else if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F7))
                || ui.input_mut(|i| {
                    i.consume_key(
                        egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                        egui::Key::N,
                    )
                })
            {
                start_create(view, side, root, cache);
            } else if view.type_ahead.prefix.is_empty()
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Backspace))
            {
                let up = parent(side, root);
                if up != root {
                    events.push(Event::Navigate(up));
                }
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
                    ui.painter().rect_stroke(frame_rect.shrink(1.0), 3.0, stroke);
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

impl Manager {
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
                        id: egui::Id::new(("files-panel-picker", self.ui_namespace)),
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
    pub(super) fn commander_header(&mut self, ui: &mut egui::Ui, side: Side) {
        let active = self.panels.active == side;
        let title = if side == Side::Local {
            crate::i18n::text("msg.9329c3a242fdaae8")
        } else {
            crate::i18n::text("msg.1174187602ab20d1")
        };
        let response = ui.add_sized(
            [ui.available_width(), 28.0],
            egui::SelectableLabel::new(active, title),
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
    pub(super) fn commander_toolbar(&mut self, ui: &mut egui::Ui) {
        if (!ui.ctx().wants_keyboard_input() || self.has_panel_focus(ui.ctx()))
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
        let single_file = selected.len() == 1 && selected[0].regular;
        
        let mut action = None;
        let mut search = false;
        let mut create = false;
        let mut create_file = false;
        let mut refresh = false;
        let mut up = false;
        let mut select_all = false;
        ui.horizontal_wrapped(|ui| {
            let up_button = icon_button(
                ui,
                Icon::Up,
                crate::i18n::text("msg.10a33903dcebeafa"),
                false,
                connected && parent(side, &root) != root,
            );
            
            if up_button.clicked() {
                up = true;
            }
            if icon_button(
                ui,
                Icon::Refresh,
                crate::i18n::text("msg.c6fd868c9d5594cb"),
                false,
                connected,
            )
            .clicked()
            {
                refresh = true;
            }
            if icon_button(
                ui,
                Icon::Search,
                crate::i18n::text("msg.3d38665994db0412"),
                false,
                connected,
            )
            .clicked()
            {
                search = true;
            }
            let commands = [
                (
                    Icon::Edit,
                    crate::i18n::text("msg.21f9283d12c2b222"),
                    Action::Edit,
                    connected && single_file,
                ),
                (
                    Icon::Transfer,
                    crate::i18n::text("msg.67e704f65cbd1e0a"),
                    Action::Transfer,
                    (if self.external_mode {
                        self.external_target && connected
                    } else {
                        self.connected
                    }) && !selected.is_empty(),
                ),
                (
                    Icon::Cut,
                    crate::i18n::text("msg.1ecee06dceb0039d"),
                    Action::Move,
                    (if self.external_mode {
                        self.external_target && connected
                    } else {
                        self.connected
                    }) && !selected.is_empty(),
                ),
                (
                    Icon::Rename,
                    crate::i18n::text("msg.cdeba1059e6387e5"),
                    Action::Rename,
                    connected && selected.len() == 1,
                ),
                (
                    Icon::Delete,
                    crate::i18n::text("msg.9c1904dffc4bc0cd"),
                    Action::Delete,
                    connected && !selected.is_empty(),
                ),
                (
                    Icon::Archive,
                    crate::i18n::text("msg.b07d354e8edcb1fc"),
                    Action::Compress,
                    connected && !selected.is_empty(),
                ),
                (
                    Icon::Extract,
                    crate::i18n::text("msg.f4d3777d558b8f8b"),
                    Action::Extract,
                    connected
                        && !selected.is_empty()
                        && selected
                            .iter()
                            .all(|entry| entry.regular && archive_file(&entry.name)),
                ),
                (
                    Icon::Permissions,
                    crate::i18n::text("msg.94cb2e28c3d22d94"),
                    Action::Permissions,
                    connected && !selected.is_empty(),
                ),
            ];
            
            for (icon, label, command, enabled) in commands {
                let enabled = enabled
                    && (!self.ftp_mode
                        || side == Side::Local
                        || !matches!(
                            command,
                            Action::Compress | Action::Extract | Action::Permissions
                        ));
                let response = icon_button(ui, icon, label, false, enabled);
                
                if response.clicked() {
                    action = Some(command);
                }
            }
            if icon_button(
                ui,
                Icon::NewFolder,
                crate::i18n::text("msg.9d9ff3f6d16ec321"),
                false,
                connected,
            )
            .clicked()
            {
                create = true;
            }
            if icon_button(
                ui,
                Icon::File,
                crate::i18n::text("msg.590f13962f91d170"),
                false,
                connected && (!self.ftp_mode || side == Side::Local),
            )
            .clicked()
            {
                create_file = true;
            }
            if icon_button(
                ui,
                Icon::SelectAll,
                crate::i18n::text("msg.1879ac90e26cec1d"),
                false,
                connected,
            )
            .clicked()
            {
                select_all = true;
            }
            if self.external_mode {
                let compare = icon_button(
                    ui,
                    Icon::Compare,
                    crate::i18n::text("msg.6a49439ee3d844dc"),
                    false,
                    connected && self.external_target,
                );
                
                if compare.clicked() {
                    ui.ctx()
                        .data_mut(|d| d.insert_temp(egui::Id::new("commander-compare-request"), true));
                }
            }
        });
        if (!ui.ctx().wants_keyboard_input() || self.has_panel_focus(ui.ctx()))
            && !crate::ui_dialogs::modal_is_open(ui.ctx())
        {
            for (key, command, enabled) in [
                (
                    egui::Key::F2,
                    Action::Rename,
                    connected && selected.len() == 1,
                ),
                (egui::Key::F3, Action::Edit, connected && single_file),
                (egui::Key::F4, Action::Edit, connected && single_file),
                (
                    egui::Key::F5,
                    Action::Transfer,
                    (if self.external_mode {
                        self.external_target && connected
                    } else {
                        self.connected
                    }) && !selected.is_empty(),
                ),
                (
                    egui::Key::F6,
                    Action::Move,
                    (if self.external_mode {
                        self.external_target && connected
                    } else {
                        self.connected
                    }) && !selected.is_empty(),
                ),
                (
                    egui::Key::F8,
                    Action::Delete,
                    connected && !selected.is_empty(),
                ),
                (
                    egui::Key::Delete,
                    Action::Delete,
                    connected && !selected.is_empty(),
                ),
            ] {
                if enabled && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, key)) {
                    action = Some(command);
                }
            }
            if connected {
                if !selected.is_empty()
                    && ui.input_mut(|input| {
                        input.consume_key(egui::Modifiers::COMMAND, egui::Key::C)
                    })
                {
                    action = Some(Action::ClipboardCopy);
                } else if !selected.is_empty()
                    && ui.input_mut(|input| {
                        input.consume_key(egui::Modifiers::COMMAND, egui::Key::X)
                    })
                {
                    action = Some(Action::ClipboardCut);
                } else if ui.input_mut(|input| {
                    input.consume_key(egui::Modifiers::COMMAND, egui::Key::V)
                }) {
                    action = Some(Action::ClipboardPaste);
                }
                search |=
                    ui.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::F));
                create |=
                    ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::F7))
                        || ui.input_mut(|input| {
                            input.consume_key(
                                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                                egui::Key::N,
                            )
                        });
                if !selected.is_empty()
                    && (!self.ftp_mode || side == Side::Local)
                    && ui.input_mut(|input| input.consume_key(egui::Modifiers::ALT, egui::Key::Enter))
                {
                    action = Some(Action::Permissions);
                }
                up |= ui.input_mut(|input| {
                    input.consume_key(egui::Modifiers::NONE, egui::Key::Backspace)
                });
                refresh |=
                    ui.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::R));
                select_all |=
                    ui.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::A));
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
        if up {
            let path = parent(side, &root);
            if side == Side::Local {
                self.local_list(PathBuf::from(path));
            } else {
                self.explorer_root = path.clone();
                self.panels.remote.address = path.clone();
                self.remote_list(path);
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
    pub(super) fn local_job(&mut self, work: impl FnOnce() -> Result<()> + Send + 'static) {
        self.panels.queue.push_back(Box::new(work));
    }
    fn local_copy(
        &mut self,
        expected_bytes: u64,
        work: impl FnOnce(&LocalCopy) -> Result<()> + Send + 'static,
    ) {
        let mut copy = LocalCopy::default();
        copy.expected_bytes = expected_bytes;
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
                self.panels.local_copy_batch_done = self
                    .panels
                    .local_copy_batch_done
                    .saturating_add(done.max(total).max(copy.expected_bytes));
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

    pub(crate) fn panel_has_focus(&self, ctx: &egui::Context, side: Side) -> bool {
        match side {
            Side::Remote => self.panels.remote.has_keyboard_focus(ctx),
            Side::Local => self.panels.local.has_keyboard_focus(ctx),
        }
    }

    pub(super) fn panel_body(&mut self, ui: &mut egui::Ui, side: Side, sidebar: bool) {
        remember_window(ui, &mut self.panels.windows);
        let remote_progress = (!self.external_transfer_active && side == Side::Remote).then(|| {
            let active = self.jobs.iter().find(|job| job.copying && !job.finished)?;
            let file_amounts = active.file_amounts();
            let total_amounts = if let Some(batch) = active.batch_id {
                let mut total_done = 0_u64;
                let mut total_bytes = 0_u64;
                for job in self.jobs.iter().filter(|j| j.copying && j.batch_id == Some(batch)) {
                    let (done, total) = job.copy_amounts();
                    let expected = if total > 0 { total } else { job.expected_bytes };
                    if job.finished {
                        total_done = total_done.saturating_add(done.max(expected));
                    } else {
                        total_done = total_done.saturating_add(done);
                    }
                    total_bytes = total_bytes.saturating_add(expected);
                }
                (total_done, total_bytes)
            } else {
                active.copy_amounts()
            };
            Some((total_amounts, file_amounts, active.cancel.as_ref()))
        }).flatten();
        let local_progress = (!self.external_transfer_active && side == Side::Local)
            .then(|| {
                let current = self.panels.local_copies.front()?;
                let file_amounts = current.progress.file_amounts();
                let mut total_done = self.panels.local_copy_batch_done;
                let mut total_bytes = self.panels.local_copy_batch_done;
                for copy in &self.panels.local_copies {
                    let (done, total) = copy.progress.amounts();
                    let expected = if total > 0 { total } else { copy.expected_bytes };
                    total_done = total_done.saturating_add(done);
                    total_bytes = total_bytes.saturating_add(expected);
                }
                Some(((total_done, total_bytes), file_amounts, &current.cancel))
            })
            .flatten();
        if let Some((total_amounts, file_amounts, cancel)) = remote_progress.or(local_progress)
        {
            egui::TopBottomPanel::bottom(ui.id().with("file-copy-progress"))
                .show_inside(ui, |ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if icon_button(ui, Icon::Stop, crate::i18n::text("msg.178af1e3448b4721"), false,
                            !cancel.load(Ordering::Relaxed)).clicked()
                        {
                            cancel.store(true, Ordering::Relaxed);
                        }
                        copy_progress(
                            ui,
                            total_amounts.0,
                            total_amounts.1,
                            file_amounts.0,
                            file_amounts.1,
                        );
                    });
                });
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
            clip.side == side
                && !clip.items.is_empty()
                && (side == Side::Local || clip.endpoint == endpoint)
        });
        let view = if remote {
            &mut self.panels.remote
        } else {
            &mut self.panels.local
        };
        view.can_paste = can_paste;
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
                Event::OpenPanels => self.visible = true,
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
                    } else {
                        self.local_editor.open_path(PathBuf::from(&entry.path));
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
                if clip.side != side
                    || clip.items.is_empty()
                    || (side == Side::Remote && clip.endpoint != endpoint)
                {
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
        let batch_id = self.panels.next_copy_batch;
        for entry in entries {
            if !entry.regular && !entry.directory {
                self.set_file_error_phrase("msg.af6f902e0515b407");
                continue;
            }
            let expected_bytes = entry.size.filter(|_| !entry.directory).unwrap_or(0);
            let mut destination = match child(target, directory, &entry.name) {
                Ok(path) => path,
                Err(error) => {
                    self.error = error.to_string();
                    continue;
                }
            };
            if source == Side::Local && target == Side::Local {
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
                    let mut picked = None;
                    for index in 1..=999usize {
                        let candidate_name = match (index, ext) {
                            (1, Some(e)) => format!("{stem} - Copy.{e}"),
                            (1, None) => format!("{stem} - Copy"),
                            (n, Some(e)) => format!("{stem} - Copy ({n}).{e}"),
                            (n, None) => format!("{stem} - Copy ({n})"),
                        };
                        if let Ok(candidate) = child(target, directory, &candidate_name) {
                            if !Path::new(&candidate).exists() {
                                picked = Some(candidate);
                                break;
                            }
                        }
                    }
                    if let Some(unique) = picked {
                        destination = unique;
                    }
                }
                let overwrite = self.transfer_options.overwrite;
                self.local_copy(expected_bytes, move |copy| {
                    crate::file_ops::copy_local_with_progress(
                        Path::new(&entry.path),
                        Path::new(&destination),
                        overwrite,
                        true,
                        &copy.cancel,
                        Some(&copy.progress),
                    )
                });
            } else {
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
                if let Some(job_id) = self.queue(
                    operation,
                    crate::tr_format!("msg.49d15c5fbda0a372", entry.name),
                    true,
                ) {
                    if let Some(job) = self.jobs.iter_mut().find(|j| j.id == job_id) {
                        job.batch_id = Some(batch_id);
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
                    if drag.side == Side::Remote && drag.endpoint != endpoint {
                        self.set_file_error_phrase("msg.bca925b7dbe3fe92");
                        return;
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
        while prepare_requested {
            let Some((operation, label)) = export.pending.pop_front() else {
                break;
            };
            let id = self.next_job;
            let job = Job::new(id, label.clone(), false, None);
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
            .id(egui::Id::new(("file-name-search", self.ui_namespace)))
            .open(&mut open)
            .collapsible(false)
            .default_size([700.0, 500.0])
            .resizable(true)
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
                        .fonts(|fonts| {
                            fonts.layout_no_wrap(
                                action.into(),
                                egui::TextStyle::Button.resolve(ui.style()),
                                egui::Color32::WHITE,
                            )
                        })
                        .size()
                        .x
                        + 2.0 * ui.spacing().button_padding.x;
                    let margin = egui::Margin::symmetric(4.0, 2.0);
                    let full_width = ui.available_width() - margin.sum().x;
                    let inline_width = full_width - button_width - ui.spacing().item_spacing.x;
                    let response = ui.add_enabled(
                        !search.running,
                        egui::TextEdit::singleline(&mut search.query)
                            .hint_text(crate::i18n::text("msg.9bb4e67c1d853cbc"))
                            .margin(margin)
                            .desired_width(if inline_width >= 80.0 {
                                inline_width
                            } else {
                                full_width
                            }),
                    );
                    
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
                                                    .color(egui::Color32::YELLOW),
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
            | Dialog::Permissions { side, endpoint, .. }
            | Dialog::ConfirmFtpOverwrite { side, endpoint, .. } => (*side, endpoint.clone()),
        };
        let valid = (side == Side::Local || self.connected && endpoint == self.endpoint())
            && match &dialog {
                Dialog::Create { parent, name, .. } => child(side, parent, name).is_ok(),
                Dialog::Archive { name, .. } => crate::file_ops::archive_name(name).is_ok(),
                Dialog::Rename { path, name, .. } => child(side, &parent(side, path), name).is_ok(),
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
            Dialog::Permissions { .. } => crate::i18n::text("msg.94cb2e28c3d22d94"),
            Dialog::ConfirmFtpOverwrite { .. } => crate::i18n::text("msg.190e2d85be75a4a4"),
        };
        let mut dialog_open = true;
        let owner = self.panels.dialog_owner.unwrap_or(egui::ViewportId::ROOT);
        crate::ui_dialogs::Window::new_display(title)
            .open(&mut dialog_open)
            .id(egui::Id::new(("file-operation-dialog", self.ui_namespace)))
            .owner(owner)
            .collapsible(false)
            .modal(true)
            .resizable(true)
            .show(ctx, |ui| {
                match &mut dialog {
                    Dialog::Create { name, focus, .. } => {
                        crate::ui_widgets::field_label(
                            ui,
                            crate::i18n::text("msg.121601ce3f85ea70"),
                        );
                        let response = crate::ui_widgets::pasteable_singleline(
                            ui,
                            egui::TextEdit::singleline(name),
                        );
                        if *focus {
                            response.request_focus();
                            *focus = false;
                        }
                    }
                    Dialog::Delete { items, .. } => {
                        ui.label(crate::tr_format!("msg.f8470a052a09b2c3", items.len()));
                        for entry in items.iter().take(6) {
                            ui.label(&entry.name);
                        }
                        if items.iter().any(|entry| entry.directory) {
                            ui.label(crate::i18n::text("msg.df8276b49fdde352"));
                        }
                    }
                    Dialog::Archive { name, focus, .. } => {
                        ui.label(crate::i18n::text("msg.fe729f261ce49311"));
                        let response = ui.text_edit_singleline(name);
                        if *focus {
                            response.request_focus();
                            *focus = false;
                        }
                    }
                    Dialog::Rename { name, .. } => {
                        crate::ui_widgets::field_label(
                            ui,
                            crate::i18n::text("msg.121601ce3f85ea70"),
                        );
                        ui.text_edit_singleline(name);
                    }
                    Dialog::Permissions { mode, readonly, .. } => {
                        if side == Side::Remote {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.ee8810da1a894589"),
                            );
                            ui.text_edit_singleline(mode);
                        } else {
                            ui.checkbox(readonly, crate::i18n::text("msg.50cee3d628b17475"));
                        }
                    }
                    Dialog::ConfirmFtpOverwrite { entries, .. } => {
                        ui.label(crate::i18n::text("msg.bc2865e70abb3352"));
                        for entry in entries.iter().take(6) {
                            ui.label(&entry.name);
                        }
                    }
                }
                crate::ui_widgets::error_notification(ui, &self.error);
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    cancel = ui
                        .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                        .clicked();

                    submit = ui
                        .add_enabled(
                            valid,
                            crate::ui_widgets::primary_button(
                                ui,
                                match dialog {
                                    Dialog::Delete { .. } => {
                                        crate::i18n::text("msg.be99b13612015a48")
                                    }
                                    Dialog::ConfirmFtpOverwrite { .. } => {
                                        crate::i18n::text("msg.c20163fda1931290")
                                    }
                                    _ => crate::i18n::text("msg.e15f960d93eb4ee8"),
                                },
                            ),
                        )
                        .clicked();
                });
                if matches!(
                    dialog,
                    Dialog::Delete { .. }
                        | Dialog::Create { .. }
                        | Dialog::Rename { .. }
                        | Dialog::Archive { .. }
                        | Dialog::ConfirmFtpOverwrite { .. }
                ) && valid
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
            return Err(std::io::Error::last_os_error());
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




