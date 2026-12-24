use anyhow::{bail, Context, Result};
use eframe::egui;
use similar::{ChangeTag, TextDiff};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver, TryRecvError},
        Arc,
    },
    thread,
    time::Duration,
};

const TEXT_LIMIT: u64 = 4 * 1024 * 1024;

static WORKERS: AtomicUsize = AtomicUsize::new(0);
thread_local! { static CANCEL: std::cell::RefCell<Option<Arc<AtomicBool>>> = const { std::cell::RefCell::new(None) }; }
struct WorkerPermit;
impl WorkerPermit {
    fn acquire() -> Option<Self> {
        let mut current = WORKERS.load(Ordering::Acquire);
        while current < 2 {
            match WORKERS.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Some(Self),
                Err(actual) => current = actual,
            }
        }
        None
    }
}
impl Drop for WorkerPermit {
    fn drop(&mut self) {
        WORKERS.fetch_sub(1, Ordering::AcqRel);
    }
}
fn check_cancel() -> Result<()> {
    if CANCEL.with(|token| {
        token
            .borrow()
            .as_ref()
            .is_some_and(|token| token.load(Ordering::Acquire))
    }) {
        bail!(crate::i18n::text("msg.6d19a4cf38193c71"));
    }
    Ok(())
}
fn read_text(input: &mut File) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut block = [0; 64 * 1024];
    while bytes.len() as u64 <= TEXT_LIMIT {
        check_cancel()?;
        let count = input.read(&mut block)?;
        if count == 0 {
            break;
        }
        bytes.extend_from_slice(&block[..count]);
    }
    check_cancel()?;
    Ok(bytes)
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Mode {
    #[default]
    Files,
    Folders,
}

struct Line {
    tag: ChangeTag,
    old: Option<usize>,
    new: Option<usize>,
    text: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    File,
    Directory,
    Other,
}

#[derive(Clone, Copy)]
enum Status {
    Same,
    LeftOnly,
    RightOnly,
    Different,
    DifferentType,
    Skipped,
}

impl Status {
    fn label(self) -> &'static str {
        match self {
            Self::Same => crate::i18n::text("msg.8afa2241fd345fdb"),
            Self::LeftOnly => crate::i18n::text("msg.e337cf6ad4e9db6f"),
            Self::RightOnly => crate::i18n::text("msg.c793986b7c3bfbbf"),
            Self::Different => crate::i18n::text("msg.21fb04e2473474b5"),
            Self::DifferentType => crate::i18n::text("msg.84ef9920cda047fc"),
            Self::Skipped => crate::i18n::text("msg.6662621fbab6cd1a"),
        }
    }
}

struct Item {
    path: PathBuf,
    status: Status,
    openable: bool,
}

enum Report {
    Files(String, Vec<Line>),
    Folders {
        left: PathBuf,
        right: PathBuf,
        items: Vec<Item>,
    },
}

enum Outcome {
    Compared(Report),
}

#[derive(Default)]
pub struct Manager {
    pub visible: bool,
    mode: Mode,
    paths: [Option<PathBuf>; 2],
    pending: Option<Receiver<Result<Outcome>>>,
    cancel: Option<Arc<AtomicBool>>,
    selected_line: Option<usize>,
    selected_folder_path: Option<PathBuf>,
    pending_scroll_row: Option<usize>,
    cursor: crate::ui_widgets::ListCursorState,
    report: Option<Report>,
    differences_only: bool,
    error: String,
    picker_request: Option<(egui::ViewportId, usize, Mode)>,
    picker: Option<(
        crate::file_picker_broker::Ticket,
        crate::ui_dialogs::OwnerIdentity,
        usize,
        Mode,
        [Option<PathBuf>; 2],
    )>,
}

impl Manager {
    #[allow(dead_code)]
    pub fn open_folders(&mut self, [left, right]: [PathBuf; 2]) {
        self.cancel_work();
        self.picker = None;
        self.picker_request = None;
        self.visible = true;
        self.mode = Mode::Folders;
        self.paths = [Some(left), Some(right)];
        self.compare();
    }

    fn cancel_work(&mut self) {
        if let Some(token) = self.cancel.take() {
            token.store(true, Ordering::Release);
        }
        self.pending = None;
    }
    fn background(&mut self, work: impl FnOnce() -> Result<Outcome> + Send + 'static) {
        if self.pending.is_some() {
            return;
        }
        let Some(permit) = WorkerPermit::acquire() else {
            self.error = crate::i18n::text("msg.2f355f9301ad7064").into();
            return;
        };
        self.error.clear();
        let token = Arc::new(AtomicBool::new(false));
        self.cancel = Some(token.clone());
        let (send, receive) = mpsc::channel();
        match thread::Builder::new()
            .name("codebase-compare".into())
            .spawn(move || {
                let _permit = permit;
                CANCEL.with(|slot| *slot.borrow_mut() = Some(token));
                let result = work();
                if check_cancel().is_ok() {
                    let _ = send.send(result);
                }
            }) {
            Ok(_) => self.pending = Some(receive),
            Err(error) => self.error = crate::tr_format!("msg.2957a2c687ffbf8c", error = error),
        }
    }

    pub fn poll(&mut self) {
        let Some(receiver) = &self.pending else {
            return;
        };
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                Err(anyhow::anyhow!(crate::i18n::text("msg.ac6138440bedda41")))
            }
        };
        self.pending = None;
        self.cancel = None;
        match result {
            Ok(Outcome::Compared(report)) => self.report = Some(report),
            Err(error) => self.error = format!("{error:#}"),
        }
    }

    fn compare(&mut self) {
        let [Some(left), Some(right)] = self.paths.clone() else {
            return;
        };
        self.report = None;
        self.selected_line = None;
        self.selected_folder_path = None;
        self.pending_scroll_row = None;
        self.cursor = Default::default();
        let mode = self.mode;
        self.background(move || {
            let report = match mode {
                Mode::Files => files(&left, &right)?,
                Mode::Folders => folders(left, right)?,
            };
            Ok(Outcome::Compared(report))
        });
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        self.show_with_broker(ctx, None);
    }

    pub fn show_with_broker(
        &mut self,
        ctx: &egui::Context,
        broker: Option<&mut crate::file_picker_broker::Broker>,
    ) {
        if !self.visible {
            self.cancel_work();
            self.picker = None;
            self.picker_request = None;
            return;
        }
        if let Some((ticket, owner, side, mode, paths)) = self.picker.take() {
            if crate::ui_dialogs::owner_identity_live(ctx, owner)
                && mode == self.mode
                && paths == self.paths
            {
                match ticket.try_take() {
                    None => self.picker = Some((ticket, owner, side, mode, paths)),
                    Some(crate::file_picker_broker::Reply::Selected(selection)) => {
                        if let Some(path) = selection.paths.into_iter().next() {
                            self.paths[side] = Some(path);
                            self.report = None;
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
        let mut visible = self.visible;
        let window = crate::ui_dialogs::Window::new("msg.b28808f8ef685044")
            .independent(true)
            .open(&mut visible);
        let window = if self.report.is_some() {
            window.default_size([820., 550.])
        } else {
            window.default_width(640.)
        };
        window.show(ctx, |ui| {
            ui.add_enabled_ui(self.pending.is_none() && self.picker.is_none(), |ui| {
                let previous = self.mode;
                ui.horizontal(|ui| {
                    ui.selectable_value(
                        &mut self.mode,
                        Mode::Files,
                        crate::i18n::text("msg.9088ca9c0de94ffd"),
                    );
                    ui.selectable_value(
                        &mut self.mode,
                        Mode::Folders,
                        crate::i18n::text("msg.3005c1bc505f2ead"),
                    );
                });
                if previous != self.mode {
                    self.paths = [None, None];
                    self.report = None;
                    self.selected_line = None;
                    self.selected_folder_path = None;
                    self.pending_scroll_row = None;
                    self.cursor = Default::default();
                    self.error.clear();
                }
                for index in 0..2 {
                    ui.horizontal(|ui| {
                        if ui
                            .button(crate::i18n::text(if index == 0 {
                                "msg.10df1dd6b637f093"
                            } else {
                                "msg.1cf34c7f2f1d82cc"
                            }))
                            .clicked()
                        {
                            self.picker_request = Some((ui.ctx().viewport_id(), index, self.mode));
                        }
                        if let Some(path) = &self.paths[index] {
                            let full = path.display().to_string();
                            crate::ui_widgets::copyable_table_cell(ui, &full, &full);
                        }
                    });
                }
                crate::ui_widgets::right_actions(ui, |ui| {
                    if ui
                        .add_enabled(
                            self.paths.iter().all(Option::is_some),
                            egui::Button::new(crate::i18n::text("msg.83b70468cd60636d")),
                        )
                        .clicked()
                    {
                        self.compare();
                    }
                });
            });
            if self.pending.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    if ui
                        .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                        .clicked()
                    {
                        self.cancel_work();
                    }
                });
            }
            crate::ui_widgets::error_notification(ui, &self.error);
            ui.checkbox(
                &mut self.differences_only,
                crate::i18n::text("msg.32573a2a8e724a33"),
            );
            ui.separator();
            let mut open = None;
            match &self.report {
                Some(Report::Files(summary, lines)) => {
                    ui.strong(summary);
                    let filtered: Vec<_> = lines
                        .iter()
                        .enumerate()
                        .filter(|(_, line)| !self.differences_only || line.tag != ChangeTag::Equal)
                        .collect();
                    let list_focus_id = ui.make_persistent_id("compare-lines-focus");
                    if let Some(selected_idx) = self.selected_line {
                        if let Some(pos) = filtered.iter().position(|(idx, _)| *idx == selected_idx)
                        {
                            self.cursor.index = Some(pos);
                        } else {
                            self.selected_line = None;
                            self.cursor.index = None;
                        }
                    } else if self.cursor.index.is_some_and(|pos| pos >= filtered.len()) {
                        self.cursor.index = None;
                    }
                    let row_height = ui.text_style_height(&egui::TextStyle::Body).max(20.0);
                    let list_height = ui.available_height().min(430.0).max(row_height);
                    let page_size = (list_height / row_height).floor().max(1.0) as usize;
                    let allow_keys = !egui::Popup::is_any_open(ui.ctx())
                        && ui
                            .ctx()
                            .memory(|m| m.focused().is_none_or(|id| id == list_focus_id));
                    if allow_keys {
                        match self.cursor.handle_keys(ui, filtered.len(), page_size, |i| {
                            filtered[i].1.text.clone()
                        }) {
                            crate::ui_widgets::ListKeyAction::Moved(pos)
                            | crate::ui_widgets::ListKeyAction::Activate(pos) => {
                                self.selected_line = Some(filtered[pos].0);
                                self.pending_scroll_row = Some(pos);
                            }
                            crate::ui_widgets::ListKeyAction::None => {}
                        }
                    }
                    let saved_spacing = ui.spacing().item_spacing.y;
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let mut scroll = egui::ScrollArea::vertical()
                        .id_salt("compare-lines")
                        .max_height(list_height);
                    if let Some(pos) = self.pending_scroll_row.take() {
                        let target_offset =
                            (pos as f32 * row_height - (list_height * 0.5 - row_height * 0.5))
                                .max(0.0);
                        scroll = scroll.vertical_scroll_offset(target_offset);
                    }
                    scroll.show_rows(ui, row_height, filtered.len(), |ui, range| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for (row_pos, (index, line)) in
                            filtered[range.clone()].iter().enumerate()
                        {
                            let pos = range.start + row_pos;
                            let (mark, color) = match line.tag {
                                ChangeTag::Insert => ('+', egui::Color32::LIGHT_GREEN),
                                ChangeTag::Delete => ('−', egui::Color32::LIGHT_RED),
                                ChangeTag::Equal => (' ', ui.visuals().text_color()),
                            };
                            let old = line
                                .old
                                .map(|number| (number + 1).to_string())
                                .unwrap_or_default();
                            let new = line
                                .new
                                .map(|number| (number + 1).to_string())
                                .unwrap_or_default();
                            let preview: String = line.text.chars().take(256).collect();
                            let text = format!("{old:>5} {new:>5} {mark} {preview}");
                            let is_selected = self.selected_line == Some(*index);
                            let resp = render_line_preview_row(ui, text, color, is_selected, row_height);
                            if resp.clicked() {
                                self.selected_line = Some(*index);
                                self.cursor.index = Some(pos);
                                ui.memory_mut(|m| m.request_focus(list_focus_id));
                            }
                            let full_line = line.text.clone();
                            resp.context_menu(|ui| {
                                crate::ui_widgets::configure_singleline_menu(ui);
                                if ui
                                    .button(crate::i18n::text("msg.db57a57f0e3139df"))
                                    .clicked()
                                {
                                    ui.close();
                                    crate::ui_widgets::copy_text_with_toast(
                                        ui.ctx(),
                                        full_line.clone(),
                                    );
                                }
                            });
                        }
                    });
                    ui.spacing_mut().item_spacing.y = saved_spacing;
                    if let Some(line) = self.selected_line.and_then(|i| lines.get(i)) {
                        render_full_line(ui, &line.text);
                    }
                }
                Some(Report::Folders { left, right, items }) => {
                    let filtered: Vec<_> = items
                        .iter()
                        .filter(|item| {
                            !self.differences_only || !matches!(item.status, Status::Same)
                        })
                        .collect();
                    let list_focus_id = ui.make_persistent_id("compare-folders-focus");
                    if let Some(selected_path) = &self.selected_folder_path {
                        if let Some(pos) = filtered
                            .iter()
                            .position(|item| &item.path == selected_path)
                        {
                            self.cursor.index = Some(pos);
                        } else {
                            self.selected_folder_path = None;
                            self.cursor.index = None;
                        }
                    } else if self.cursor.index.is_some_and(|pos| pos >= filtered.len()) {
                        self.cursor.index = None;
                    }
                    let row_height = ui.text_style_height(&egui::TextStyle::Body).max(20.0);
                    let list_height = ui.available_height().min(430.0).max(row_height);
                    let page_size = (list_height / row_height).floor().max(1.0) as usize;
                    let allow_keys = !egui::Popup::is_any_open(ui.ctx())
                        && ui
                            .ctx()
                            .memory(|m| m.focused().is_none_or(|id| id == list_focus_id));
                    if allow_keys {
                        match self.cursor.handle_keys(ui, filtered.len(), page_size, |i| {
                            filtered[i].path.to_string_lossy().into_owned()
                        }) {
                            crate::ui_widgets::ListKeyAction::Activate(pos) => {
                                let item = filtered[pos];
                                self.selected_folder_path = Some(item.path.clone());
                                self.pending_scroll_row = Some(pos);
                                if item.openable {
                                    open = Some([
                                        Some(left.join(&item.path)),
                                        Some(right.join(&item.path)),
                                    ]);
                                }
                            }
                            crate::ui_widgets::ListKeyAction::Moved(pos) => {
                                self.selected_folder_path = Some(filtered[pos].path.clone());
                                self.pending_scroll_row = Some(pos);
                            }
                            crate::ui_widgets::ListKeyAction::None => {}
                        }
                    }
                    ui.label(crate::tr_format!(
                        "msg.36a6c1422784be1e",
                        filtered.len(),
                        items.len()
                    ));
                    let saved_spacing = ui.spacing().item_spacing.y;
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let mut scroll = egui::ScrollArea::vertical()
                        .id_salt("compare-folders")
                        .max_height(list_height);
                    if let Some(pos) = self.pending_scroll_row.take() {
                        let target_offset =
                            (pos as f32 * row_height - (list_height * 0.5 - row_height * 0.5))
                                .max(0.0);
                        scroll = scroll.vertical_scroll_offset(target_offset);
                    }
                    scroll.show_rows(ui, row_height, filtered.len(), |ui, range| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.spacing_mut().interact_size.y = row_height;
                        for (offset, item) in filtered[range.clone()].iter().enumerate() {
                            let pos = range.start + offset;
                            let label =
                                format!("{} · {}", item.status.label(), item.path.display());
                            let selected = self.cursor.index == Some(pos);
                            let resp = ui.selectable_label(selected, label);
                            if resp.clicked() {
                                self.cursor.index = Some(pos);
                                self.selected_folder_path = Some(item.path.clone());
                                ui.memory_mut(|m| m.request_focus(list_focus_id));
                            }
                            if resp.double_clicked() && item.openable {
                                open = Some([
                                    Some(left.join(&item.path)),
                                    Some(right.join(&item.path)),
                                ]);
                            }
                            let rel_path = item.path.to_string_lossy().into_owned();
                            let openable = item.openable;
                            let left_p = left.join(&item.path);
                            let right_p = right.join(&item.path);
                            resp.context_menu(|ui| {
                                crate::ui_widgets::configure_singleline_menu(ui);
                                if ui
                                    .add_enabled(
                                        openable,
                                        egui::Button::new(crate::i18n::text(
                                            "msg.ea1f40824607e0d1",
                                        ))
                                        .shortcut_text("Enter"),
                                    )
                                    .clicked()
                                {
                                    ui.close();
                                    open = Some([Some(left_p.clone()), Some(right_p.clone())]);
                                }
                                ui.separator();
                                if ui
                                    .button(crate::i18n::text("msg.6e87c17915379359"))
                                    .clicked()
                                {
                                    ui.close();
                                    crate::ui_widgets::copy_text_with_toast(
                                        ui.ctx(),
                                        rel_path.clone(),
                                    );
                                }
                            });
                        }
                    });
                    ui.spacing_mut().item_spacing.y = saved_spacing;
                }
                None => {}
            }
            if let Some(paths) = open {
                self.picker = None;
                self.picker_request = None;
                self.mode = Mode::Files;
                self.paths = paths;
                self.compare();
            }
        });
        self.visible = visible;
        if !self.visible {
            self.cancel_work();
            self.picker = None;
            self.picker_request = None;
        }
        if let Some((viewport, side, mode)) = self.picker_request.take().filter(|_| self.visible) {
            if let (Some(owner), Some(broker)) =
                (crate::ui_dialogs::owner_identity(ctx, viewport), broker)
            {
                broker.activate_owner(owner);
                let directory = self.paths[side]
                    .as_ref()
                    .and_then(|path| path.parent())
                    .map(Path::to_path_buf)
                    .or_else(|| {
                        directories::BaseDirs::new().map(|dirs| dirs.home_dir().to_path_buf())
                    })
                    .unwrap_or_default();
                let request = crate::file_picker::Request {
                    id: egui::Id::unique("compare-picker"),
                    owner: viewport,
                    title: Some("msg.d1aa228df8cfe68f"),
                    mode: match mode {
                        Mode::Files => crate::file_picker::Mode::OpenFile,
                        Mode::Folders => crate::file_picker::Mode::Folder,
                    },
                    directory,
                    suggested_name: Default::default(),
                    filters: Vec::new(),
                };
                match broker.client().submit(request, owner) {
                    Ok(ticket) => {
                        self.picker = Some((ticket, owner, side, mode, self.paths.clone()))
                    }
                    Err(_) => self.error = crate::i18n::text("msg.cc993a7d4be5ccd4").into(),
                }
            } else {
                self.error = crate::i18n::text("msg.cc993a7d4be5ccd4").into();
            }
        }
    }
}

impl Drop for Manager {
    fn drop(&mut self) {
        self.cancel_work();
    }
}

fn line_chunks(text: &str) -> Vec<&str> {
    let mut chunks = Vec::new();
    let mut start = 0;
    for (n, (offset, _)) in text.char_indices().enumerate() {
        if n > 0 && n % 128 == 0 {
            chunks.push(&text[start..offset]);
            start = offset;
        }
    }
    chunks.push(&text[start..]);
    chunks
}
#[cfg(any(test, feature = "test-support"))]
pub fn qa_render_line_preview(
    ui: &mut egui::Ui,
    text: String,
    color: egui::Color32,
) -> egui::Response {
    ui.add(
        egui::Label::new(egui::RichText::new(text).monospace().color(color))
            .truncate()
            .selectable(false)
            .sense(egui::Sense::click()),
    )
}

fn render_line_preview_row(
    ui: &mut egui::Ui,
    text: String,
    color: egui::Color32,
    selected: bool,
    row_height: f32,
) -> egui::Response {
    let background = ui.painter().add(egui::Shape::Noop);
    let inner = ui.horizontal(|ui| {
        ui.set_min_height(row_height);
        ui.add(
            egui::Label::new(egui::RichText::new(text).monospace().color(color))
                .truncate()
                .selectable(false)
                .sense(egui::Sense::click()),
        )
    });
    if selected {
        ui.painter().set(
            background,
            egui::Shape::rect_filled(inner.response.rect, 2.0, ui.visuals().selection.bg_fill),
        );
    }
    inner.inner.union(inner.response)
}
fn render_full_line(ui: &mut egui::Ui, text: &str) {
    let chunks = line_chunks(text);
    egui::ScrollArea::both()
        .id_salt("compare-full-line")
        .max_height(180.)
        .show_rows(ui, 20., chunks.len(), |ui, range| {
            for chunk in &chunks[range] {
                ui.add(egui::Label::new(egui::RichText::new(*chunk).monospace()).extend());
            }
        });
}

#[cfg(any(test, feature = "test-support"))]
pub fn qa_render_full_line(ui: &mut egui::Ui, text: &str) {
    render_full_line(ui, text);
}

fn files(left: &Path, right: &Path) -> Result<Report> {
    check_cancel()?;
    let mut left = regular_file(left)?;
    let mut right = regular_file(right)?;
    let left_size = left.metadata()?.len();
    let right_size = right.metadata()?.len();
    if left_size <= TEXT_LIMIT && right_size <= TEXT_LIMIT {
        let a = read_text(&mut left)?;
        let b = read_text(&mut right)?;
        if a.len() as u64 != left_size || b.len() as u64 != right_size {
            bail!(crate::i18n::text("msg.d4857e9104eb328d"));
        }
        if a == b {
            return Ok(Report::Files(
                crate::i18n::text("msg.e5e54cf6b46ffabb").into(),
                Vec::new(),
            ));
        }
        if let (Ok(a), Ok(b)) = (std::str::from_utf8(&a), std::str::from_utf8(&b)) {
            if !a.contains('\0')
                && !b.contains('\0')
                && a.lines().count() + b.lines().count() <= 60_000
            {
                let diff = TextDiff::configure()
                    .timeout(Duration::from_secs(2))
                    .diff_lines(a, b);
                let lines = diff
                    .iter_all_changes()
                    .map(|change| {
                        let raw = change.value();
                        let text = raw
                            .strip_suffix("\r\n")
                            .or_else(|| raw.strip_suffix('\n'))
                            .unwrap_or(raw);
                        let ending = if raw.ends_with("\r\n") {
                            " ⟨CRLF⟩"
                        } else if raw.ends_with('\n') {
                            ""
                        } else {
                            crate::i18n::text("msg.0b146f2312f66482")
                        };
                        Line {
                            tag: change.tag(),
                            old: change.old_index(),
                            new: change.new_index(),
                            text: format!("{text}{ending}"),
                        }
                    })
                    .collect();
                return Ok(Report::Files(
                    crate::i18n::text("msg.9bf0083105d30425").into(),
                    lines,
                ));
            }
        }
        return Ok(Report::Files(
            crate::i18n::text("msg.cdc53c5687bd349a").into(),
            Vec::new(),
        ));
    }
    left.seek(SeekFrom::Start(0))?;
    right.seek(SeekFrom::Start(0))?;
    let same = equal_bytes(left, right)?;
    Ok(Report::Files(
        if same {
            crate::i18n::text("msg.e5e54cf6b46ffabb")
        } else {
            crate::i18n::text("msg.cdc53c5687bd349a")
        }
        .into(),
        Vec::new(),
    ))
}

fn open_nofollow_readonly(path: &Path) -> std::io::Result<File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000);
    }
    options.open(path)
}

fn regular_file(path: &Path) -> Result<File> {
    check_cancel()?;
    let file = match open_nofollow_readonly(path) {
        Ok(file) => file,
        Err(error) => {
            #[cfg(unix)]
            if error.raw_os_error() == Some(libc::ELOOP) {
                bail!(crate::tr_format!("msg.20be99af7857489b", path.display()));
            }
            if fs::symlink_metadata(path)
                .is_ok_and(|metadata| !metadata.is_file() || crate::storage::local_link(&metadata))
            {
                bail!(crate::tr_format!("msg.20be99af7857489b", path.display()));
            }
            return Err(error)
                .with_context(|| crate::tr_format!("msg.d46384f1b5917d1a", path.display()));
        }
    };
    let metadata = file
        .metadata()
        .with_context(|| crate::tr_format!("msg.d46384f1b5917d1a", path.display()))?;
    if !metadata.is_file() || crate::storage::local_link(&metadata) {
        bail!(crate::tr_format!("msg.20be99af7857489b", path.display()));
    }
    Ok(file)
}

fn equal_bytes(left: File, right: File) -> Result<bool> {
    let size = left.metadata()?.len();
    if size != right.metadata()?.len() {
        return Ok(false);
    }
    equal_readers(left, right, size)
}

fn equal_readers(mut left: impl Read, mut right: impl Read, size: u64) -> Result<bool> {
    let mut a = [0; 64 * 1024];
    let mut b = [0; 64 * 1024];
    let mut remaining = size;
    while remaining > 0 {
        check_cancel()?;
        let count = remaining.min(a.len() as u64) as usize;
        left.read_exact(&mut a[..count])?;
        check_cancel()?;
        right.read_exact(&mut b[..count])?;
        if a[..count] != b[..count] {
            return Ok(false);
        }
        remaining -= count as u64;
    }
    Ok(left.read(&mut a[..1])? == 0 && right.read(&mut b[..1])? == 0)
}

fn folders(left: PathBuf, right: PathBuf) -> Result<Report> {
    let mut a = BTreeMap::new();
    let mut b = BTreeMap::new();
    index(&left, Path::new(""), 0, &mut a)?;
    index(&right, Path::new(""), 0, &mut b)?;
    let paths: BTreeSet<_> = a.keys().chain(b.keys()).collect();
    let mut items = Vec::with_capacity(paths.len());
    for path in paths {
        check_cancel()?;
        let (status, openable) = match (a.get(path), b.get(path)) {
            (Some(Kind::Other), _) | (_, Some(Kind::Other)) => (Status::Skipped, false),
            (Some(_), None) => (Status::LeftOnly, false),
            (None, Some(_)) => (Status::RightOnly, false),
            (Some(Kind::Directory), Some(Kind::Directory)) => (Status::Same, false),
            (Some(Kind::File), Some(Kind::File)) => {
                let same = equal_bytes(
                    regular_file(&left.join(path))?,
                    regular_file(&right.join(path))?,
                )
                .with_context(|| crate::tr_format!("msg.ecc97cfbd60cd091", path.display()))?;
                (
                    if same {
                        Status::Same
                    } else {
                        Status::Different
                    },
                    !same,
                )
            }
            _ => (Status::DifferentType, false),
        };
        items.push(Item {
            path: path.to_path_buf(),
            status,
            openable,
        });
    }
    Ok(Report::Folders { left, right, items })
}

fn index(
    root: &Path,
    relative: &Path,
    depth: usize,
    entries: &mut BTreeMap<PathBuf, Kind>,
) -> Result<()> {
    check_cancel()?;
    if depth >= 128 {
        bail!(crate::i18n::text("msg.cc5dcb0d886d2ace"));
    }
    let folder = root.join(relative);
    let metadata = fs::symlink_metadata(&folder)?;
    if !metadata.is_dir() || crate::storage::local_link(&metadata) {
        bail!(crate::tr_format!("msg.a7380b3e8cd3b878", folder.display()));
    }
    for entry in fs::read_dir(&folder)
        .with_context(|| crate::tr_format!("msg.18bd8d36fdf68cf9", folder.display()))?
    {
        if entries.len() >= 100_000 {
            bail!(crate::i18n::text("msg.b5cb2e1784e6325e"));
        }
        check_cancel()?;
        let entry = entry?;
        let metadata = fs::symlink_metadata(entry.path())?;
        let kind = if crate::storage::local_link(&metadata) {
            Kind::Other
        } else if metadata.is_dir() {
            Kind::Directory
        } else if metadata.is_file() {
            Kind::File
        } else {
            Kind::Other
        };
        let child = relative.join(entry.file_name());
        entries.insert(child.clone(), kind);
        if kind == Kind::Directory {
            index(root, &child, depth + 1, entries)?;
        }
    }
    Ok(())
}


