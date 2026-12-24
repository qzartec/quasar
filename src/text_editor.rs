use eframe::egui;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};

const MAX_BYTES: u64 = 4 * 1024 * 1024;

type Result<T> = std::result::Result<T, DocumentError>;

#[derive(Debug)]
enum DocumentError {
    Phrase(&'static str),
    Context(&'static str, Box<DocumentError>),
    External(anyhow::Error),
}

impl DocumentError {
    fn context(self, phrase: &'static str) -> Self {
        Self::Context(phrase, Box::new(self))
    }
}
impl From<std::io::Error> for DocumentError {
    fn from(error: std::io::Error) -> Self {
        Self::External(error.into())
    }
}
impl From<anyhow::Error> for DocumentError {
    fn from(error: anyhow::Error) -> Self {
        Self::External(error)
    }
}
impl std::fmt::Display for DocumentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Phrase(phrase) => f.write_str(crate::i18n::text(phrase)),
            Self::Context(phrase, source) => write!(f, "{}: {source:#}", crate::i18n::text(phrase)),
            Self::External(source) => write!(f, "{source:#}"),
        }
    }
}

#[path = "editor_tools.rs"]
mod tools;
pub use tools::{render_status_bar, show_text_readonly, StatusBarInfo, TextTools};

pub fn initial_width(ctx: &egui::Context) -> f32 {
    let spacing = ctx
        .global_style()
        .spacing
        .item_spacing
        .x
        .max(crate::ui_widgets::GAP);
    (25. * crate::ui_widgets::CONTROL + 55. + 30. * spacing + 48.).max(1100.)
}

#[derive(Clone)]
enum Replace {
    Close,
    New,
    Open,
    Path(PathBuf),
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Format {
    bom: bool,
    crlf: bool,
}

#[derive(Clone)]
struct Source {
    path: PathBuf,
    digest: [u8; 32],
}

#[derive(Default)]
struct Document {
    text: String,
    saved: String,
    source: Option<Source>,
    format: Format,
    saved_format: Format,
}

impl Document {
    fn modified(&self) -> bool {
        self.text != self.saved || self.format != self.saved_format
    }
}

#[cfg_attr(not(test), allow(dead_code))]
enum Outcome {
    Opened(Document),
    OpenedLargeLog { path: PathBuf, len: u64 },
    Saved(Source, String),
    #[cfg_attr(not(test), allow(dead_code))]
    Cancelled,
}

#[derive(Default)]
enum EditorError {
    #[default]
    Empty,
    Interrupted,
    Spawn(String),
    Picker(String),
    PickerUnavailable,
    Document(DocumentError),
}

impl EditorError {
    fn display(&self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Interrupted => crate::i18n::text("msg.fb0133b93d4536cd").to_owned(),
            Self::Spawn(error) => crate::tr_format!("msg.2e98a286cd4a8db0", error = error),
            Self::Picker(error) => {
                crate::i18n::phrase("msg.c6b9df78c0d73c03", &[("error", error.to_string())])
            }
            Self::PickerUnavailable => crate::i18n::text("msg.cc993a7d4be5ccd4").to_owned(),
            Self::Document(error) => format!("{error:#}"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReaderMode {
    #[default]
    Edit,
    MarkdownPreview,
    JsonTree,
    UnifiedDiff,
    LargeLog,
}

#[derive(Default)]
pub struct Editor {
    pub visible: bool,
    id_salt: &'static str,
    save_confirmation: Option<bool>,
    document: Document,
    confirmation: Option<Replace>,
    pending: Option<Receiver<Result<Outcome>>>,
    queued_open: Option<PathBuf>,
    saving: bool,
    just_saved: bool,
    saved_at: Option<f64>,
    message: Option<&'static str>,
    error: EditorError,
    generation: u64,
    confirm_exit: bool,
    exit_confirmed: bool,
    exit_generation: u64,
    tools: TextTools,
    reader_mode: ReaderMode,
    markdown_view: crate::document_reader::MarkdownView,
    json_view: crate::document_reader::JsonTreeView,
    diff_view: crate::document_reader::UnifiedDiffView,
    pending_markdown_action: Option<crate::document_reader::MarkdownAction>,
    large_log_viewer: crate::large_log_viewer::LargeLogViewer,
    large_log_known_bytes: Option<u64>,
    picker_request: Option<bool>,
    picker: Option<(
        crate::file_picker_broker::Ticket,
        crate::ui_dialogs::OwnerIdentity,
        u64,
        bool,
        String,
    )>,
}



impl Editor {
    pub(crate) fn process_file_picker(
        &mut self,
        ctx: &egui::Context,
        broker: &mut crate::file_picker_broker::Broker,
    ) {
        if !self.visible {
            self.picker = None;
            self.picker_request = None;
            return;
        }
        if let Some((ticket, owner, generation, save, text)) = self.picker.take() {
            if crate::ui_dialogs::owner_identity_live(ctx, owner)
                && generation == self.generation
                && text == self.document.text
                && self.pending.is_none()
            {
                match ticket.try_take() {
                    None => self.picker = Some((ticket, owner, generation, save, text)),
                    Some(crate::file_picker_broker::Reply::Selected(selection)) => {
                        if let Some(path) = selection.paths.into_iter().next() {
                            if save {
                                let format = self.document.format;
                                let overwrite = selection.overwrite_confirmed;
                                self.saving = true;
                                self.saved_at = None;
                                self.just_saved = false;
                                self.background(move || {
                                    let expected = if overwrite {
                                        Some(hash_file_streaming(&path)?.0)
                                    } else {
                                        None
                                    };
                                    let result = save_document(&path, &text, format, expected)?;
                                    crate::export_file::success();
                                    Ok(Outcome::Saved(result, text))
                                });
                            } else {
                                self.background(move || open_document_or_large_log(&path));
                            }
                        }
                    }
                    Some(crate::file_picker_broker::Reply::Failed(error)) => {
                        self.error = EditorError::Picker(error.to_string())
                    }
                    Some(crate::file_picker_broker::Reply::Cancelled) => {}
                }
            }
        }
        if let Some(save) = self.picker_request.take() {
            let viewport = egui::ViewportId::from_hash_of(("codebase-dialog", self.window_id()));
            if let Some(owner) = crate::ui_dialogs::owner_identity(ctx, viewport) {
                broker.activate_owner(owner);
                let directory = self
                    .document
                    .source
                    .as_ref()
                    .and_then(|source| source.path.parent())
                    .map(Path::to_path_buf)
                    .or_else(|| {
                        directories::BaseDirs::new().map(|dirs| dirs.home_dir().to_path_buf())
                    })
                    .unwrap_or_default();
                let suggested_name = self
                    .document
                    .source
                    .as_ref()
                    .and_then(|source| source.path.file_name())
                    .map(|name| name.to_os_string())
                    .unwrap_or_else(|| crate::i18n::text("msg.a08e3a66b0466d1b").into());
                let request = crate::file_picker::Request {
                    id: self.window_id().with("picker"),
                    owner: viewport,
                    title: Some(if save {
                        "msg.fcf428815c4c85f5"
                    } else {
                        "msg.e31dc8f9b63be295"
                    }),
                    mode: if save {
                        crate::file_picker::Mode::SaveFile
                    } else {
                        crate::file_picker::Mode::OpenFile
                    },
                    directory,
                    suggested_name,
                    filters: Vec::new(),
                };
                match broker.client().submit(request, owner) {
                    Ok(ticket) => {
                        self.picker = Some((
                            ticket,
                            owner,
                            self.generation,
                            save,
                            self.document.text.clone(),
                        ))
                    }
                    Err(_) => self.error = EditorError::PickerUnavailable,
                }
            } else {
                self.error = EditorError::PickerUnavailable;
            }
        }
    }
    
    
    
    
    
    
    
    
    
    
    pub(crate) fn window_id(&self) -> egui::Id {
        egui::Id::unique(("local-file-editor", self.id_salt))
    }
    
    
    pub(crate) fn has_unsaved_work(&self) -> bool {
        self.document.modified() || self.pending.is_some()
    }

    pub(crate) fn request_window_close(&mut self) {
        if self.has_unsaved_work() {
            self.confirmation = Some(Replace::Close);
        } else {
            self.visible = false;
        }
    }
    pub fn for_files() -> Self {
        Self {
            id_salt: "file-panels",
            ..Default::default()
        }
    }
    pub fn for_file_pane(index: usize) -> Self {
        Self {
            id_salt: if index == 0 {
                "files-left"
            } else {
                "files-right"
            },
            ..Default::default()
        }
    }
    pub fn open_path(&mut self, path: PathBuf) {
        self.picker = None;
        self.picker_request = None;
        self.visible = true;
        if self.pending.is_some() {
            self.queued_open = Some(path);
        } else {
            self.replace(Replace::Path(path));
        }
    }

    pub fn open_large_log(&mut self, path: PathBuf, from_end: bool) {
        self.visible = true;
        match self.large_log_viewer.open(path, from_end) {
            Ok(()) => {
                self.reader_mode = ReaderMode::LargeLog;
                self.error = EditorError::Empty;
            }
            Err(err) => {
                self.error = EditorError::Document(DocumentError::External(err.into()));
            }
        }
    }

    pub fn set_reader_mode(&mut self, mode: ReaderMode) {
        self.reader_mode = mode;
        if mode == ReaderMode::MarkdownPreview {
            self.markdown_view.set_source(&self.document.text);
        } else if mode == ReaderMode::JsonTree {
            let _ = self.json_view.load(&self.document.text);
        } else if mode == ReaderMode::UnifiedDiff {
            self.diff_view
                .update_if_changed(&self.document.saved, &self.document.text, false);
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn take_markdown_action(&mut self) -> Option<crate::document_reader::MarkdownAction> {
        self.pending_markdown_action.take()
    }

    pub fn poll(&mut self) {
        if self.reader_mode == ReaderMode::LargeLog {
            self.large_log_viewer.poll_changes();
        }
        let Some(receiver) = &self.pending else {
            return;
        };
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.pending = None;
                self.saving = false;
                self.error = EditorError::Interrupted;
                return;
            }
        };
        self.pending = None;
        self.saving = false;
        match result {
            Ok(Outcome::Opened(document)) => {
                self.generation = self.generation.wrapping_add(1);
                self.document = document;
                self.tools.reset();
                self.reader_mode = ReaderMode::Edit;
                self.large_log_known_bytes = None;
                self.markdown_view = Default::default();
                self.diff_view = Default::default();
                self.json_view = Default::default();
                let is_json = self
                    .document
                    .source
                    .as_ref()
                    .and_then(|s| s.path.extension())
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| {
                        matches!(
                            e.to_ascii_lowercase().as_str(),
                            "json" | "ndjson" | "jsonl"
                        )
                    });
                if is_json {
                    let _ = self.json_view.load(&self.document.text);
                }
                self.saved_at = None;
                self.just_saved = false;
                self.message = Some("msg.57c8c1fa590b3162");
            }
            Ok(Outcome::OpenedLargeLog { path, len }) => {
                self.generation = self.generation.wrapping_add(1);
                self.document = Document::default();
                self.tools.reset();
                self.json_view = Default::default();
                self.markdown_view = Default::default();
                self.diff_view = Default::default();
                self.large_log_known_bytes = Some(len);
                self.saved_at = None;
                self.just_saved = false;
                self.message = None;
                self.open_large_log(path, true);
            }
            Ok(Outcome::Saved(source, saved_text)) => {
                self.document.saved = saved_text;
                self.document.saved_format = self.document.format;
                self.document.source = Some(source);
                self.just_saved = true;
                self.message = None;
            }
            Ok(Outcome::Cancelled) => {}
            Err(error) => self.error = EditorError::Document(error),
        }
        if let Some(next_path) = self.queued_open.take() {
            self.replace(Replace::Path(next_path));
        }
    }

    fn background(&mut self, work: impl FnOnce() -> Result<Outcome> + Send + 'static) {
        if self.pending.is_some() {
            self.saving = false;
            return;
        }
        self.error = EditorError::Empty;
        self.message = None;
        let (send, receive) = mpsc::channel();
        match thread::Builder::new()
            .name("codebase-editor".into())
            .spawn(move || {
                let _ = send.send(work());
                crate::ui_widgets::wake_ui();
            }) {
            Ok(_) => self.pending = Some(receive),
            Err(error) => {
                self.saving = false;
                self.error = EditorError::Spawn(error.to_string());
            }
        }
    }

    fn replace(&mut self, action: Replace) {
        if self.document.modified() {
            self.confirmation = Some(action);
        } else {
            self.apply_replace(action);
        }
    }

    fn apply_replace(&mut self, action: Replace) {
        self.confirmation = None;
        match action {
            Replace::Close => {
                self.document = Document::default();
                self.tools.reset();
                self.reader_mode = ReaderMode::Edit;
                self.large_log_known_bytes = None;
                self.json_view = Default::default();
                self.markdown_view = Default::default();
                self.diff_view = Default::default();
                self.generation = self.generation.wrapping_add(1);
                self.visible = false;
            }
            Replace::New => {
                self.document = Document::default();
                self.tools.reset();
                self.reader_mode = ReaderMode::Edit;
                self.large_log_known_bytes = None;
                self.json_view = Default::default();
                self.markdown_view = Default::default();
                self.diff_view = Default::default();
                self.generation = self.generation.wrapping_add(1);
                self.message = None;
                self.error = EditorError::Empty;
            }
            Replace::Path(path) => self.background(move || open_document_or_large_log(&path)),
            Replace::Open => self.picker_request = Some(false),
        }
    }

    fn save(&mut self, copy: bool) {
        if self.pending.is_none() {
            self.save_confirmation = Some(copy);
        }
    }

    fn save_impl(&mut self, copy: bool) {
        let text = self.document.text.clone();
        let format = self.document.format;
        let source = self.document.source.clone();
        if !copy {
            if let Some(source) = source {
                self.saving = true;
                self.saved_at = None;
                self.just_saved = false;
                self.background(move || {
                    let saved = save_document(
                        &source.path,
                        &text,
                        format,
                        Some(source.digest),
                    )?;
                    Ok(Outcome::Saved(saved, text))
                });
                return;
            }
        }
        self.picker_request = Some(true);
    }

    fn document_caption(&self) -> Option<String> {
        if self.reader_mode == ReaderMode::LargeLog && self.document.source.is_none() {
            let path = self.large_log_viewer.path.as_ref()?;
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string());
            return Some(name);
        }
        let source = self.document.source.as_ref()?;
        let name = source
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| source.path.display().to_string());
        Some(if self.document.modified() {
            format!("{name} *")
        } else {
            name
        })
    }
    fn show_body(&mut self, ui: &mut egui::Ui) {
        let enabled = self.pending.is_none()
            && self.confirmation.is_none()
            && self.save_confirmation.is_none()
            && self.picker.is_none()
            && self.picker_request.is_none();
        if self.just_saved {
            self.just_saved = false;
            self.saved_at = Some(ui.input(|i| i.time));
        }
        if self.saving || self.saved_at.is_some() {
            ui.horizontal(|ui| {
                crate::ui_widgets::editor_save_badge(ui, self.saving, self.saved_at);
            });
        } else if self.pending.is_some() {
            ui.spinner();
        }
        crate::ui_widgets::error_notification(ui, self.error.display());
        if let Some(message) = self.message {
            ui.label(crate::i18n::text(message));
        }
        if self.reader_mode == ReaderMode::LargeLog {
            self.large_log_viewer.poll_changes();
            let file_bytes = self
                .large_log_viewer
                .snapshot
                .as_ref()
                .map(|s| s.len)
                .or(self.large_log_known_bytes)
                .unwrap_or(0);
            let can_edit = !self.large_log_viewer.is_loading() && file_bytes <= MAX_BYTES;
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        can_edit,
                        egui::Button::new(crate::i18n::text("msg.119d528f623efe45")).small(),
                    )
                    .clicked()
                {
                    if let Some(log_path) = self.large_log_viewer.path.clone() {
                        let same_loaded = self
                            .document
                            .source
                            .as_ref()
                            .is_some_and(|s| s.path == log_path);
                        self.reader_mode = ReaderMode::Edit;
                        if !same_loaded {
                            self.replace(Replace::Path(log_path));
                        }
                    } else {
                        self.reader_mode = ReaderMode::Edit;
                    }
                }
            });
            self.large_log_viewer.show(ui);
            return;
        }
        let doc_ext = self
            .document
            .source
            .as_ref()
            .and_then(|s| s.path.extension())
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        let show_reader_bar = self.reader_mode != ReaderMode::Edit
            || self.document.modified()
            || matches!(
                doc_ext.as_str(),
                "md" | "markdown" | "json" | "ndjson" | "jsonl" | "diff" | "patch"
            );
        if show_reader_bar {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .selectable_label(
                        self.reader_mode == ReaderMode::Edit,
                        crate::i18n::text("msg.119d528f623efe45"),
                    )
                    .clicked()
                {
                    self.reader_mode = ReaderMode::Edit;
                }
                if ui
                    .selectable_label(
                        self.reader_mode == ReaderMode::MarkdownPreview,
                        crate::i18n::text("msg.def1f5fb52a454f5"),
                    )
                    .clicked()
                {
                    self.set_reader_mode(ReaderMode::MarkdownPreview);
                }
                if ui
                    .selectable_label(
                        self.reader_mode == ReaderMode::JsonTree,
                        crate::i18n::text("msg.052c353ae72a15c1"),
                    )
                    .clicked()
                {
                    self.set_reader_mode(ReaderMode::JsonTree);
                }
                if ui
                    .selectable_label(
                        self.reader_mode == ReaderMode::UnifiedDiff,
                        crate::i18n::text("msg.71aeeaf36ad8c253"),
                    )
                    .clicked()
                {
                    self.set_reader_mode(ReaderMode::UnifiedDiff);
                }
            });
        }
        match self.reader_mode {
            ReaderMode::MarkdownPreview => {
                self.markdown_view.set_source(&self.document.text);
                let airgapped = crate::enterprise_policy::current().preset
                    == crate::enterprise_policy::Preset::Airgapped;
                if let Some(action) = self.markdown_view.show(ui, true, airgapped) {
                    self.pending_markdown_action = Some(action);
                }
                return;
            }
            ReaderMode::JsonTree => {
                let _ = self.json_view.show(ui);
                return;
            }
            ReaderMode::UnifiedDiff => {
                self.diff_view
                    .update_if_changed(&self.document.saved, &self.document.text, false);
                self.diff_view.show(ui);
                return;
            }
            ReaderMode::Edit | ReaderMode::LargeLog => {}
        }
        {
            let path = self
                .document
                .source
                .as_ref()
                .map(|s| s.path.to_string_lossy().into_owned())
                .unwrap_or_else(|| "untitled.txt".into());
            let document_id =
                egui::Id::unique(("text-editor-document", self.id_salt, self.generation));
            ui.ctx()
                .data_mut(|data| data.insert_temp(document_id.with("footer-reserve"), 28.0_f32));
            let mut action = None;
            let mut save_action = None;
            
            
            let response = tools::show_text_with_actions(
                ui,
                &mut self.document.text,
                &path,
                document_id,
                enabled,
                &mut self.tools,
                |ui| {
                    use crate::ui_widgets::{icon_button, tooltip_with_shortcut, Icon};
                    let new_tip = tooltip_with_shortcut(
                        crate::i18n::text("msg.f9a506077fa0d961"),
                        "Ctrl+N",
                    );
                    let open_tip = tooltip_with_shortcut(
                        crate::i18n::text("msg.0df7e18370131f50"),
                        "Ctrl+O",
                    );
                    let save_tip = tooltip_with_shortcut(
                        crate::i18n::text("msg.b4d30cae52894cf0"),
                        "Ctrl+S",
                    );
                    let save_as_tip = tooltip_with_shortcut(
                        crate::i18n::text("msg.8863daa84c4e4ea1"),
                        "Ctrl+Shift+S",
                    );
                    let new = icon_button(ui, Icon::Plus, &new_tip, false, true);
                    let open = icon_button(ui, Icon::Folder, &open_tip, false, true);
                    let save = icon_button(ui, Icon::Save, &save_tip, false, true);
                    let save_as = icon_button(ui, Icon::File, &save_as_tip, false, true);
                    
                    
                    if new.clicked() {
                        action = Some(Replace::New);
                    } else if open.clicked() {
                        action = Some(Replace::Open);
                    } else if save.clicked() {
                        save_action = Some(false);
                    } else if save_as.clicked() {
                        save_action = Some(true);
                    }
                },
            );
            let status_action = tools::render_status_bar(
                ui,
                document_id,
                &mut self.tools,
                tools::StatusBarInfo {
                    text: &self.document.text,
                    path: &path,
                    utf8_bom: self.document.format.bom,
                    crlf: self.document.format.crlf,
                    editable: enabled,
                    extra_status: self.message.map(crate::i18n::text),
                },
            );
            if enabled && status_action.toggle_crlf {
                self.document.format.crlf = !self.document.format.crlf;
                self.message = None;
                self.saved_at = None;
                self.just_saved = false;
            }
            if enabled && status_action.toggle_bom {
                self.document.format.bom = !self.document.format.bom;
                self.message = None;
                self.saved_at = None;
                self.just_saved = false;
            }
            
            if response.changed() {
                self.message = None;
                self.saved_at = None;
                self.just_saved = false;
            }
            if enabled && !crate::ui_dialogs::modal_is_open(ui.ctx()) {
                if ui.input_mut(|input| {
                    input.consume_key(
                        egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                        egui::Key::S,
                    )
                }) {
                    save_action = Some(true);
                } else if ui
                    .input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::S))
                {
                    save_action = Some(false);
                } else if ui
                    .input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::N))
                {
                    action = Some(Replace::New);
                } else if ui
                    .input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::O))
                {
                    action = Some(Replace::Open);
                } else if ui
                    .input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::W))
                {
                    self.request_window_close();
                }
            }
            if let Some(action) = action {
                self.replace(action);
            }
            if let Some(copy) = save_action {
                self.save(copy);
            }
        }
    }
    pub fn show(&mut self, ctx: &egui::Context) {
        let generation = crate::ui_dialogs::application_exit_generation(ctx);
        if self.exit_generation != generation {
            self.exit_generation = generation;
            self.exit_confirmed = false;
            self.confirm_exit = false;
        }
        if !self.exit_confirmed
            && (self.document.modified() || self.pending.is_some())
            && ctx.input(|input| input.viewport().close_requested())
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm_exit = true;
            self.visible = true;
        }
        if !self.visible {
            self.picker = None;
            self.picker_request = None;
            return;
        }
        let mut visible = self.visible;
        let caption = self.document_caption();
        let mut window = crate::ui_dialogs::Window::new("msg.7ae4f502fdcd7830");
        if let Some(caption) = &caption {
            window = window.display_name(caption);
        }
        window
            .id(self.window_id())
            .independent(true)
            .open(&mut visible)
            .close_on_escape(false)
            .default_size([initial_width(ctx), 600.0])
            .body_scroll(false)
            .show(ctx, |ui| self.show_body(ui));
        if !self.visible {
            visible = false;
        } else if !visible {
            self.request_window_close();
            visible = self.visible;
        }
        if let Some(action) = self.confirmation.clone() {
            let mut confirmation_open = true;
            crate::ui_dialogs::Window::new("msg.619c3393be13f296")
                .open(&mut confirmation_open)
                .owner(egui::ViewportId::from_hash_of((
                    "codebase-dialog",
                    egui::Id::unique(("local-file-editor", self.id_salt)),
                )))
                .id(egui::Id::unique((
                    "local-unsaved-confirmation",
                    self.id_salt,
                    self.generation,
                )))
                .modal(true)
                .collapsible(false)
                .show(ctx, |ui| {
                    ui.label(crate::i18n::text("msg.c840a86d93142595"));
                    if let Some(source) = &self.document.source {
                        ui.monospace(source.path.display().to_string());
                    }
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if crate::ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.ef3b0ed3ecec513b"),
                        )
                        .clicked()
                        {
                            self.confirmation = None;
                        }
                        if ui
                            .add_enabled(
                                self.pending.is_none(),
                                egui::Button::new(crate::i18n::text("msg.1811b4de6890b7ab")),
                            )
                            .clicked()
                        {
                            if matches!(action, Replace::Close) {
                                visible = false;
                            }
                            self.apply_replace(action);
                        }
                    });
                });
            if !confirmation_open {
                self.confirmation = None;
            }
        }
        if self.confirm_exit {
            let mut confirmation_open = true;
            crate::ui_dialogs::Window::new("msg.7a0a4baef2a4b3b5")
                .open(&mut confirmation_open)
                .owner(egui::ViewportId::from_hash_of((
                    "codebase-dialog",
                    egui::Id::unique(("local-file-editor", self.id_salt)),
                )))
                .id(egui::Id::unique((
                    "local-editor-exit-confirmation",
                    self.id_salt,
                    self.generation,
                )))
                .modal(true)
                .collapsible(false)
                .show(ctx, |ui| {
                    ui.label(if self.pending.is_some() {
                        crate::i18n::text("msg.e639b7a35aa17727")
                    } else {
                        crate::i18n::text("msg.e8484563295615f5")
                    });
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        let stay = crate::ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.3a5acd0245fe70cb"),
                        );
                        
                        if stay.clicked() {
                            self.confirm_exit = false;
                            crate::ui_dialogs::cancel_application_close(ctx);
                        }
                        let discard = ui.add_enabled(
                            self.pending.is_none(),
                            egui::Button::new(crate::i18n::text("msg.baff142147366926")),
                        );
                        
                        if discard.clicked() {
                            self.exit_confirmed = true;
                            self.confirm_exit = false;
                            crate::ui_dialogs::request_application_close(ctx);
                        }
                    });
                });
            if !confirmation_open {
                self.confirm_exit = false;
                crate::ui_dialogs::cancel_application_close(ctx);
            }
        }
        if let Some(copy) = self.save_confirmation {
            let mut decision = None;
            let mut confirmation_open = true;
            crate::ui_dialogs::Window::new("msg.5c091f8ea6b0f854")
                .open(&mut confirmation_open)
                .owner(egui::ViewportId::from_hash_of((
                    "codebase-dialog",
                    egui::Id::unique(("local-file-editor", self.id_salt)),
                )))
                .id(egui::Id::unique((
                    "local-save-confirmation",
                    self.id_salt,
                    self.generation,
                )))
                .modal(true)
                .collapsible(false)
                .resizable(true)
                .show(ctx, |ui| {
                    ui.label(crate::i18n::text("msg.b20f5340909b1ee1"));
                    if crate::ui_widgets::modal_enter_pressed(ui) {
                        decision = Some(true);
                    }
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked()
                        {
                            decision = Some(false);
                        }

                        if crate::ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.b4d30cae52894cf0"),
                        )
                        .clicked()
                        {
                            decision = Some(true);
                        }
                    });
                });
            if !confirmation_open {
                decision = Some(false);
            }
            if let Some(confirmed) = decision {
                self.save_confirmation = None;
                if confirmed {
                    self.save_impl(copy);
                }
            }
        }
        self.visible = visible;
        if !visible {
            self.picker = None;
            self.picker_request = None;
        }
    }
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

fn read_file(path: &Path) -> Result<(Vec<u8>, fs::Permissions)> {
    let file = match open_nofollow_readonly(path) {
        Ok(file) => file,
        Err(error) => {
            #[cfg(unix)]
            if error.raw_os_error() == Some(libc::ELOOP) {
                return Err(DocumentError::Phrase("msg.2fdbce7f4fe0b3c2"));
            }
            if fs::symlink_metadata(path)
                .is_ok_and(|metadata| !metadata.is_file() || crate::sftp::local_link(&metadata))
            {
                return Err(DocumentError::Phrase("msg.2fdbce7f4fe0b3c2"));
            }
            return Err(error.into());
        }
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() || crate::sftp::local_link(&metadata) {
        return Err(DocumentError::Phrase("msg.2fdbce7f4fe0b3c2"));
    }
    if metadata.len() > MAX_BYTES {
        return Err(DocumentError::Phrase("msg.5826124bc84b61e3"));
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(DocumentError::Phrase("msg.5826124bc84b61e3"));
    }
    Ok((bytes, metadata.permissions()))
}

fn open_document_or_large_log(path: &Path) -> Result<Outcome> {
    let resolved = crate::transfer_stage::local_destination(path)?;
    if let Ok(file) = open_nofollow_readonly(&resolved) {
        let metadata = file.metadata()?;
        if !metadata.is_file() || crate::sftp::local_link(&metadata) {
            return Err(
                DocumentError::Phrase("msg.2fdbce7f4fe0b3c2").context("msg.b48ed78096dda264")
            );
        }
        if metadata.len() > crate::large_log_viewer::LARGE_LOG_THRESHOLD_BYTES {
            return Ok(Outcome::OpenedLargeLog {
                path: resolved,
                len: metadata.len(),
            });
        }
    }
    Ok(Outcome::Opened(open_document(path)?))
}

fn open_document(path: &Path) -> Result<Document> {
    let path = crate::transfer_stage::local_destination(path)?;
    let (bytes, _) = read_file(&path).map_err(|error| error.context("msg.b48ed78096dda264"))?;
    let (bom, content) = match bytes.strip_prefix(b"\xEF\xBB\xBF") {
        Some(content) => (true, content),
        None => (false, bytes.as_slice()),
    };
    let text = std::str::from_utf8(content)
        .map_err(|error| DocumentError::External(error.into()).context("msg.2a4fa7dafc4da4f0"))?;
    if text.contains('\0') {
        return Err(DocumentError::Phrase("msg.c0e59774d0316df6"));
    }
    let crlf = text.contains("\r\n")
        && !text
            .as_bytes()
            .windows(2)
            .any(|pair| pair[1] == b'\n' && pair[0] != b'\r')
        && !text.starts_with('\n');
    let text = if crlf {
        text.replace("\r\n", "\n")
    } else {
        text.to_owned()
    };
    let format = Format { bom, crlf };
    Ok(Document {
        saved: text.clone(),
        text,
        source: Some(Source {
            path,
            digest: Sha256::digest(&bytes).into(),
        }),
        format,
        saved_format: format,
    })
}

fn hash_file_streaming(path: &Path) -> Result<([u8; 32], fs::Permissions)> {
    let mut file = open_regular_file(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || crate::sftp::local_link(&metadata) {
        return Err(DocumentError::Phrase("msg.2fdbce7f4fe0b3c2"));
    }
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok((hasher.finalize().into(), metadata.permissions()))
}

fn open_regular_file(path: &Path) -> Result<fs::File> {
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
    match options.open(path) {
        Ok(file) => Ok(file),
        Err(error) => {
            #[cfg(unix)]
            if error.raw_os_error() == Some(libc::ELOOP) {
                return Err(DocumentError::Phrase("msg.2fdbce7f4fe0b3c2"));
            }
            if fs::symlink_metadata(path)
                .is_ok_and(|metadata| !metadata.is_file() || crate::sftp::local_link(&metadata))
            {
                return Err(DocumentError::Phrase("msg.2fdbce7f4fe0b3c2"));
            }
            Err(error.into())
        }
    }
}

fn save_document(
    path: &Path,
    text: &str,
    format: Format,
    expected: Option<[u8; 32]>,
) -> Result<Source> {
    let path = crate::transfer_stage::local_destination(path)?;
    let body = if format.crlf {
        std::borrow::Cow::Owned(text.replace('\n', "\r\n"))
    } else {
        std::borrow::Cow::Borrowed(text)
    };
    let bom = if format.bom {
        b"\xEF\xBB\xBF".as_slice()
    } else {
        &[]
    };
    if (body.len() + bom.len()) as u64 > MAX_BYTES {
        return Err(DocumentError::Phrase("msg.4b0676849d7bfcb2"));
    }
    let existing_permissions = if let Some(expected) = expected {
        let (current, permissions) =
            hash_file_streaming(&path).map_err(|error| error.context("msg.b68aed6dbc3b5ad0"))?;
        if current != expected {
            return Err(DocumentError::Phrase("msg.5c3a7d35c494a29b"));
        }
        #[cfg(windows)]
        if permissions.readonly() {
            return Err(DocumentError::External(
                std::io::Error::new(std::io::ErrorKind::PermissionDenied, "file is read-only")
                    .into(),
            )
            .context("msg.029610b97f902181"));
        }
        Some(permissions)
    } else {
        None
    };
    let mut temporary = tempfile::NamedTempFile::new_in(
        path.parent()
            .ok_or(DocumentError::Phrase("msg.08764e56e36ec9aa"))?,
    )?;
    temporary.write_all(bom)?;
    temporary.write_all(body.as_bytes())?;
    #[cfg(unix)]
    if let Some(permissions) = existing_permissions {
        use std::os::unix::fs::PermissionsExt;
        crate::file_ops::apply_handle_permissions_best_effort(
            temporary.as_file(),
            permissions.mode(),
        )?;
    }
    #[cfg(not(unix))]
    let _ = existing_permissions;
    temporary.as_file().sync_all()?;
    let temp_path = temporary.into_temp_path();
    crate::transfer_stage::publish_local(&temp_path, &path, expected.is_some())
        .map_err(|error| DocumentError::External(error).context("msg.029610b97f902181"))?;
    let _ = temp_path.keep();
    let mut hash = Sha256::new();
    hash.update(bom);
    hash.update(body.as_bytes());
    Ok(Source {
        path,
        digest: hash.finalize().into(),
    })
}


