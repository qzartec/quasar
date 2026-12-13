use crate::file_picker::{DirectoryWorker, Entry};
use eframe::egui;
use std::{
    fs::File,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
        Arc,
    },
    thread,
    time::Duration,
};

const MAX_INPUT: u64 = 64 * 1024 * 1024;
const IMAGE_EXTENSIONS: [&str; 9] = [
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "tif", "tiff",
];
const SIZE_COLUMN: f32 = 76.0;
const KIND_COLUMN: f32 = 58.0;
const DATE_COLUMN: f32 = 106.0;
const COLUMNS_KEY: &str = "image-viewer-browser";




type Result<T> = std::result::Result<T, DecodeError>;

#[derive(Debug)]
enum DecodeError {
    Phrase(&'static str),
    Context(&'static str, anyhow::Error),
    OpenPath(PathBuf, anyhow::Error),
    External(anyhow::Error),
}
impl From<std::io::Error> for DecodeError {
    fn from(error: std::io::Error) -> Self {
        Self::External(error.into())
    }
}
impl DecodeError {
    fn display(&self) -> String {
        match self {
            Self::Phrase(key) => crate::i18n::text(key).to_owned(),
            Self::Context(key, source) => format!("{}: {source:#}", crate::i18n::text(key)),
            Self::OpenPath(path, source) => format!(
                "{}: {source:#}",
                crate::tr_format!("msg.d46384f1b5917d1a", path.display())
            ),
            Self::External(source) => format!("{source:#}"),
        }
    }
}

struct Decoded {
    path: PathBuf,
    dimensions: [u32; 2],
    pixels: egui::ColorImage,
}

#[derive(Clone)]
struct Picture {
    texture: egui::TextureHandle,
    path: PathBuf,
    dimensions: [u32; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stage {
    Browse,
    Full,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Target {
    Preview,
    Full,
}

struct Request {
    path: PathBuf,
    target: Target,
}

struct Decoding {
    path: PathBuf,
    target: Target,
    receiver: Receiver<Result<Option<Decoded>>>,
    cancel: Arc<AtomicBool>,
    owner: Option<crate::ui_dialogs::OwnerIdentity>,
}

#[derive(Default)]
enum ImageError {
    #[default]
    Empty,
    Interrupted,
    Spawn(String),
    Folder(std::io::Error),
    Decode(DecodeError),
}
impl ImageError {
    fn clear(&mut self) {
        *self = Self::Empty;
    }
    fn display(&self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Interrupted => crate::i18n::text("msg.9116ccc28fdaa001").to_owned(),
            Self::Spawn(error) => crate::tr_format!("msg.475a907ff7800b6c", error = error),
            Self::Folder(error) if error.kind() == std::io::ErrorKind::InvalidData => {
                crate::i18n::text("msg.071c718791697063").to_owned()
            }
            Self::Folder(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                crate::i18n::text("msg.254ae6e21e76337a").to_owned()
            }
            Self::Folder(error) => crate::tr_format!("msg.a8059a6390cdee19", error = error),
            Self::Decode(error) => error.display(),
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum BrowserSortColumn {
    Name,
    Size,
    Kind,
    Date,
}

struct Browser {
    worker: DirectoryWorker,
    directory: PathBuf,
    initialized: bool,
    entries: Vec<Entry>,
    selected: Option<PathBuf>,
    loading: bool,
    list_focus: bool,
    scroll_to_selected: bool,
    row_ids: Vec<egui::Id>,
    back_history: Vec<PathBuf>,
    forward_history: Vec<PathBuf>,
    sort_column: BrowserSortColumn,
    sort_desc: bool,
    search: String,
    show_hidden: bool,
    places: Vec<crate::file_picker::PlaceEntry>,
    places_rx: Option<mpsc::Receiver<Vec<crate::file_picker::PlaceEntry>>>,
}
impl Browser {
    fn new() -> std::io::Result<Self> {
        Ok(Self {
            worker: DirectoryWorker::new()?,
            directory: PathBuf::new(),
            initialized: false,
            entries: Vec::new(),
            selected: None,
            loading: false,
            list_focus: false,
            scroll_to_selected: false,
            row_ids: Vec::new(),
            back_history: Vec::new(),
            forward_history: Vec::new(),
            sort_column: BrowserSortColumn::Name,
            sort_desc: false,
            search: String::new(),
            show_hidden: true,
            places: Vec::new(),
            places_rx: crate::file_picker::request_places(),
        })
    }

    fn sort_entries(&mut self) {
        let col = self.sort_column;
        let desc = self.sort_desc;
        self.entries.sort_by(|a, b| {
            let dir_ord = b.directory.cmp(&a.directory);
            if dir_ord != std::cmp::Ordering::Equal {
                return dir_ord;
            }
            let primary = match col {
                BrowserSortColumn::Name => crate::file_picker::natural_cmp(
                    &a.name.to_string_lossy(),
                    &b.name.to_string_lossy(),
                ),
                BrowserSortColumn::Size => a.size.cmp(&b.size),
                BrowserSortColumn::Kind => {
                    let ak = a
                        .path
                        .extension()
                        .map(|e| e.to_string_lossy().to_ascii_lowercase())
                        .unwrap_or_default();
                    let bk = b
                        .path
                        .extension()
                        .map(|e| e.to_string_lossy().to_ascii_lowercase())
                        .unwrap_or_default();
                    ak.cmp(&bk)
                }
                BrowserSortColumn::Date => a.modified.cmp(&b.modified),
            };
            let ordered = if desc { primary.reverse() } else { primary };
            ordered.then_with(|| {
                crate::file_picker::natural_cmp(
                    &a.name.to_string_lossy(),
                    &b.name.to_string_lossy(),
                )
            })
        });
    }
}

struct Selection {
    path: PathBuf,
    name: String,
    directory: bool,
    size: u64,
    modified: Option<std::time::SystemTime>,
}

#[derive(Clone, Copy)]
struct Columns {
    name: f32,
    size: f32,
    kind: f32,
    date: f32,
}

enum Activate {
    Directory(PathBuf),
    File(PathBuf),
}

pub struct Viewer {
    pub visible: bool,
    stage: Stage,
    picture: Option<Picture>,
    preview: Option<Picture>,
    browser: Option<Browser>,
    address: String,
    address_invalid: bool,
    images_only: bool,
    decoding: Option<Decoding>,
    requested: Option<Request>,
    full_path: Option<PathBuf>,
    pending_browse: Option<(PathBuf, Option<PathBuf>)>,
    picture_generation: u64,
    preview_failed: Option<PathBuf>,
    fit: bool,
    zoom: f32,
    error: ImageError,
    
}

impl Default for Viewer {
    fn default() -> Self {
        Self {
            visible: false,
            stage: Stage::Browse,
            picture: None,
            preview: None,
            browser: None,
            address: String::new(),
            address_invalid: false,
            images_only: true,
            decoding: None,
            requested: None,
            full_path: None,
            pending_browse: None,
            picture_generation: 0,
            preview_failed: None,
            fit: true,
            zoom: 100.0,
            error: ImageError::default(),
            
        }
    }
}

fn home_directory() -> PathBuf {
    directories::BaseDirs::new()
        .map(|dirs| dirs.home_dir().to_path_buf())
        .unwrap_or_default()
}

fn computer_directory() -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::new()
    }
    #[cfg(not(windows))]
    {
        home_directory()
    }
}

impl Viewer {
    pub(crate) fn choose_file(
        &mut self,
        ctx: &egui::Context,
        broker: Option<&mut crate::file_picker_broker::Broker>,
    ) {
        self.choose_file_at(ctx, broker, None);
    }

    pub(crate) fn choose_file_at(
        &mut self,
        ctx: &egui::Context,
        _broker: Option<&mut crate::file_picker_broker::Broker>,
        directory: Option<PathBuf>,
    ) {
        self.visible = true;
        self.stage = Stage::Browse;
        self.error.clear();
        self.pending_browse = None;
        self.navigate(ctx, directory.unwrap_or_else(home_directory));
    }

    pub fn open_path(&mut self, path: PathBuf) {
        self.visible = true;
        self.stage = Stage::Full;
        self.error.clear();
        if self
            .picture
            .as_ref()
            .is_some_and(|picture| picture.path != path)
        {
            self.picture = None;
        }
        self.pending_browse = path
            .parent()
            .map(|parent| (parent.to_path_buf(), Some(path.clone())));
        self.full_path = Some(path.clone());
        self.request(path, Target::Full);
    }

    fn navigate(&mut self, ctx: &egui::Context, directory: PathBuf) {
        self.navigate_with_history(ctx, directory, true);
    }

    fn navigate_with_history(&mut self, ctx: &egui::Context, directory: PathBuf, record: bool) -> bool {
        self.cancel_preview();
        self.preview_failed = None;
        if self.browser.is_none() {
            match Browser::new() {
                Ok(browser) => self.browser = Some(browser),
                Err(error) => {
                    if self.stage != Stage::Full || matches!(self.error, ImageError::Empty) {
                        self.error = ImageError::Folder(error);
                    }
                    return false;
                }
            }
        }
        let Some(browser) = self.browser.as_mut() else {
            return false;
        };
        if browser.worker.request(directory.clone()).is_none() {
            browser.loading = false;
            if self.stage != Stage::Full || matches!(self.error, ImageError::Empty) {
                self.error = ImageError::Folder(std::io::Error::new(
                    std::io::ErrorKind::WouldBlock,
                    "image browser queue is full",
                ));
            }
            return false;
        }
        if record && browser.initialized && directory != browser.directory {
            browser.back_history.push(browser.directory.clone());
            if browser.back_history.len() > 64 {
                browser.back_history.remove(0);
            }
            browser.forward_history.clear();
        }
        browser.initialized = true;
        browser.directory = directory.clone();
        browser.entries.clear();
        browser.selected = None;
        browser.row_ids.clear();
        browser.list_focus = false;
        browser.scroll_to_selected = false;
        browser.search.clear();
        browser.loading = true;
        self.address = directory.to_string_lossy().into_owned();
        self.address_invalid = false;
        if self.stage != Stage::Full {
            self.error.clear();
        }
        ctx.request_repaint();
        true
    }

    fn go_back(&mut self, ctx: &egui::Context) {
        let next = self
            .browser
            .as_ref()
            .and_then(|browser| Some((browser.back_history.last()?.clone(), browser.directory.clone())));
        if let Some((prev, current)) = next {
            if self.navigate_with_history(ctx, prev, false) {
                if let Some(browser) = self.browser.as_mut() {
                    browser.back_history.pop();
                    browser.forward_history.push(current);
                }
            }
        }
    }

    fn go_forward(&mut self, ctx: &egui::Context) {
        let next = self
            .browser
            .as_ref()
            .and_then(|browser| Some((browser.forward_history.last()?.clone(), browser.directory.clone())));
        if let Some((fwd, current)) = next {
            if self.navigate_with_history(ctx, fwd, false) {
                if let Some(browser) = self.browser.as_mut() {
                    browser.forward_history.pop();
                    browser.back_history.push(current);
                }
            }
        }
    }

    fn refresh(&mut self, ctx: &egui::Context) {
        let directory = self
            .browser
            .as_ref()
            .map(|browser| browser.directory.clone())
            .unwrap_or_else(computer_directory);
        self.navigate_with_history(ctx, directory, false);
    }

    fn apply_address(&mut self, ctx: &egui::Context) {
        let address = self.address.trim();
        let address = address
            .strip_prefix('"')
            .and_then(|address| address.strip_suffix('"'))
            .unwrap_or(address);
        if address.is_empty() {
            self.navigate(ctx, computer_directory());
            return;
        }
        let path = crate::file_picker::normalize_user_path(address);
        if path.is_absolute() {
            self.navigate(ctx, path);
        } else {
            self.address_invalid = true;
        }
    }

    fn browse_again(&mut self) {
        self.stage = Stage::Browse;
        let Some(picture) = &self.picture else {
            return;
        };
        let path = picture.path.clone();
        let parent = path.parent().map(Path::to_path_buf).unwrap_or_default();
        match &mut self.browser {
            Some(browser) if browser.directory == parent => {
                browser.selected = Some(path);
            }
            _ => self.pending_browse = Some((parent, Some(path))),
        }
    }

    fn show_full(&mut self, path: PathBuf) {
        self.stage = Stage::Full;
        self.error.clear();
        self.full_path = Some(path.clone());
        if self
            .picture
            .as_ref()
            .is_some_and(|picture| picture.path == path)
        {
            return;
        }
        if self
            .preview
            .as_ref()
            .is_some_and(|preview| preview.path == path)
        {
            self.picture = self.preview.clone();
            self.fit = true;
            self.zoom = 100.0;
            return;
        }
        self.picture = None;
        self.request(path, Target::Full);
    }

    fn open_selected(&mut self, ctx: &egui::Context) {
        let Some(selection) = self.selection() else {
            return;
        };
        if selection.directory {
            self.navigate(ctx, selection.path);
        } else {
            self.show_full(selection.path);
        }
    }

    fn activate(&mut self, ctx: &egui::Context, action: Activate) {
        match action {
            Activate::Directory(path) => self.navigate(ctx, path),
            Activate::File(path) => self.show_full(path),
        }
    }

    fn request(&mut self, path: PathBuf, target: Target) {
        if let Some(decoding) = &self.decoding {
            if decoding.path != path || (target == Target::Full && decoding.target != Target::Full) {
                decoding.cancel.store(true, Ordering::Release);
            }
        }
        if target == Target::Full {
            self.full_path = Some(path.clone());
        } else if self.preview_failed.as_deref() != Some(path.as_path()) {
            self.preview_failed = None;
        }
        self.requested = Some(Request { path, target });
    }

    fn cancel_preview(&mut self) {
        if self
            .requested
            .as_ref()
            .is_some_and(|request| request.target == Target::Preview)
        {
            self.requested = None;
        }
        if let Some(decoding) = &self.decoding {
            if decoding.target == Target::Preview {
                decoding.cancel.store(true, Ordering::Release);
            }
        }
        self.preview = None;
    }

    fn full_pending(&self) -> bool {
        self.requested
            .as_ref()
            .is_some_and(|request| request.target == Target::Full)
            || self
                .decoding
                .as_ref()
                .is_some_and(|decoding| decoding.target == Target::Full)
    }

    fn selection(&self) -> Option<Selection> {
        let browser = self.browser.as_ref()?;
        let selected = browser.selected.as_ref()?;
        let entry = browser
            .entries
            .iter()
            .find(|entry| &entry.path == selected)?;
        Some(Selection {
            path: entry.path.clone(),
            name: entry.name.to_string_lossy().into_owned(),
            directory: entry.directory,
            size: entry.size,
            modified: entry.modified,
        })
    }

    fn preview_path(&self) -> Option<PathBuf> {
        let selection = self.selection()?;
        (!selection.directory && is_image_path(&selection.path)).then_some(selection.path)
    }

    fn sync_preview(&mut self) {
        if self.stage != Stage::Browse {
            return;
        }
        match self.preview_path() {
            Some(path) => {
                if self
                    .preview
                    .as_ref()
                    .is_some_and(|preview| preview.path == path)
                {
                    return;
                }
                if let Some(picture) = &self.picture {
                    if picture.path == path {
                        self.preview = Some(picture.clone());
                        return;
                    }
                }
                if self.full_pending() {
                    return;
                }
                if self
                    .decoding
                    .as_ref()
                    .is_some_and(|decoding| decoding.target == Target::Preview && decoding.path == path)
                {
                    return;
                }
                if self.requested.as_ref().is_some_and(|request| {
                    request.target == Target::Preview && request.path == path
                }) {
                    return;
                }
                if self.preview_failed.as_deref() == Some(path.as_path()) {
                    return;
                }
                self.request(path, Target::Preview);
            }
            None => {
                self.cancel_preview();
                self.preview = None;
                self.preview_failed = None;
            }
        }
    }

    fn start_pending(&mut self, ctx: &egui::Context) {
        if self.decoding.is_some() {
            return;
        }
        let Some(request) = self.requested.take() else {
            return;
        };
        let texture_limit = ctx.input(|input| input.max_texture_side).clamp(1, 4096) as u32;
        let cancel = Arc::new(AtomicBool::new(false));
        let (send, receiver) = mpsc::channel::<Result<Option<Decoded>>>();
        let Request { path, target } = request;
        let thread_path = path.clone();
        let cancelled = cancel.clone();
        let repaint = ctx.clone();
        let spawn = thread::Builder::new()
            .name("codebase-image".into())
            .spawn(move || {
                let result = if cancelled.load(Ordering::Acquire) {
                    Ok(None)
                } else {
                    match read_image(&thread_path) {
                        Err(error) => Err(error),
                        Ok(bytes) => {
                            if cancelled.load(Ordering::Acquire) {
                                Ok(None)
                            } else {
                                decode_bytes(thread_path, bytes, texture_limit).map(Some)
                            }
                        }
                    }
                };
                let _ = send.send(result);
                repaint.request_repaint();
            });
        match spawn {
            Ok(_) => {
                self.decoding = Some(Decoding {
                    path,
                    target,
                    receiver,
                    cancel,
                    owner: crate::ui_dialogs::owner_identity(ctx, ctx.viewport_id()),
                });
            }
            Err(error) => self.error = ImageError::Spawn(error.to_string()),
        }
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        if !self.visible {
            self.release();
            return;
        }
        self.poll_listing();
        self.poll_decode(ctx);
        self.start_pending(ctx);
        if self
            .browser
            .as_ref()
            .is_some_and(|browser| browser.loading || browser.places_rx.is_some())
            || self.decoding.is_some()
        {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    fn poll_listing(&mut self) {
        let Some(browser) = self.browser.as_mut() else {
            return;
        };
        if let Some(rx) = &browser.places_rx {
            match rx.try_recv() {
                Ok(places) => {
                    browser.places = places;
                    browser.places_rx = None;
                }
                Err(TryRecvError::Disconnected) => {
                    browser.places_rx = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        let Some(listing) = browser.worker.try_recv() else {
            return;
        };
        browser.loading = false;
        if listing.directory != browser.directory {
            return;
        }
        match listing.result {
            Ok(entries) => {
                browser.entries = entries;
                browser.sort_entries();
                let keep = match &browser.selected {
                    Some(selected) => browser
                        .entries
                        .iter()
                        .any(|entry| &entry.path == selected),
                    None => false,
                };
                if !keep {
                    browser.selected = None;
                }
            }
            Err(error) => self.error = ImageError::Folder(error),
        }
    }

    fn decode_still_wanted(&self, target: Target, path: &Path) -> bool {
        match target {
            Target::Preview => {
                self.stage == Stage::Browse
                    && self.preview_path().as_deref() == Some(path)
            }
            Target::Full => self.full_path.as_deref() == Some(path),
        }
    }

    fn poll_decode(&mut self, ctx: &egui::Context) {
        let expired = self.decoding.as_ref().is_some_and(|decoding| {
            decoding
                .owner
                .is_some_and(|owner| !crate::ui_dialogs::owner_identity_live(ctx, owner))
        });
        if expired {
            if let Some(decoding) = &self.decoding {
                decoding.cancel.store(true, Ordering::Release);
            }
            self.decoding = None;
            return;
        }
        let Some(decoding) = &self.decoding else {
            return;
        };
        let (target, path, received) = match decoding.receiver.try_recv() {
            Ok(result) => (decoding.target, decoding.path.clone(), Some(result)),
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                (decoding.target, decoding.path.clone(), None)
            }
        };
        self.decoding = None;
        let Some(result) = received else {
            if self.decode_still_wanted(target, &path) {
                match target {
                    Target::Preview => self.preview_failed = Some(path),
                    Target::Full => self.picture = None,
                }
                self.error = ImageError::Interrupted;
            }
            return;
        };
        match result {
            Ok(Some(decoded)) => {
                if !self.decode_still_wanted(target, &decoded.path) {
                    return;
                }
                self.error.clear();
                let name = match target {
                    Target::Preview => "codebase-image-preview",
                    Target::Full => "codebase-image-view",
                };
                let picture = Picture {
                    texture: ctx.load_texture(name, decoded.pixels, egui::TextureOptions::LINEAR),
                    path: decoded.path,
                    dimensions: decoded.dimensions,
                };
                match target {
                    Target::Preview => self.preview = Some(picture),
                    Target::Full => {
                        self.picture = Some(picture);
                        self.fit = true;
                        self.zoom = 100.0;
                    }
                }
                self.picture_generation = self.picture_generation.wrapping_add(1);
            }
            Ok(None) => {}
            Err(error) => {
                if self.decode_still_wanted(target, &path) {
                    match target {
                        Target::Preview => self.preview_failed = Some(path),
                        Target::Full => self.picture = None,
                    }
                    self.error = ImageError::Decode(error);
                }
            }
        }
    }

    fn release(&mut self) {
        if let Some(decoding) = &self.decoding {
            decoding.cancel.store(true, Ordering::Release);
        }
        self.decoding = None;
        self.requested = None;
        self.pending_browse = None;
        self.browser = None;
        self.picture = None;
        self.full_path = None;
        self.preview = None;
        self.preview_failed = None;
        self.address_invalid = false;
        self.error.clear();
    }

    pub fn show_with_broker(
        &mut self,
        ctx: &egui::Context,
        _broker: Option<&mut crate::file_picker_broker::Broker>,
    ) {
        
        if !self.visible {
            self.release();
            return;
        }
        if let Some((directory, selected)) = self.pending_browse.take() {
            self.navigate(ctx, directory);
            if let Some(browser) = &mut self.browser {
                browser.selected = selected;
            }
        }
        self.sync_preview();
        self.start_pending(ctx);
        if self
            .browser
            .as_ref()
            .is_some_and(|browser| browser.loading || browser.places_rx.is_some())
            || self.decoding.is_some()
        {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        let caption = if self.stage == Stage::Full {
            self.picture
                .as_ref()
                .and_then(|picture| picture.path.file_name())
                .map(|name| name.to_string_lossy().into_owned())
        } else {
            None
        };
        let mut visible = self.visible;
        let mut window = crate::ui_dialogs::Window::new("msg.0a6258a5f30f27c8")
            .open(&mut visible)
            .body_scroll(false);
        if let Some(caption) = &caption {
            window = window.display_name(caption);
        }
        window.default_size([980.0, 640.0]).show(ctx, |ui| {
            
            let dropped = ui.input(|input| {
                input
                    .raw
                    .dropped_files
                    .iter()
                    .find_map(|file| file.path.clone())
            });
            if let Some(path) = dropped {
                self.pending_browse = path
                    .parent()
                    .map(|parent| (parent.to_path_buf(), Some(path.clone())));
                self.show_full(path);
                self.start_pending(ctx);
                ui.ctx().request_repaint();
            }
            if self.stage == Stage::Full {
                self.full_ui(ui, ctx);
            } else {
                self.browser_ui(ui, ctx);
            }
        });
        self.visible = visible;
        if !visible {
            self.release();
        }
    }

    fn browser_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let busy = self.browser.as_ref().is_some_and(|browser| browser.loading);
        let parent = self
            .browser
            .as_ref()
            .and_then(|browser| browser.directory.parent().map(Path::to_path_buf));
        let can_back = self
            .browser
            .as_ref()
            .is_some_and(|browser| !browser.back_history.is_empty());
        let can_forward = self
            .browser
            .as_ref()
            .is_some_and(|browser| !browser.forward_history.is_empty());
        let show_hidden = self
            .browser
            .as_ref()
            .is_none_or(|browser| browser.show_hidden);
        let selected_file = self
            .selection()
            .is_some_and(|selection| !selection.directory);
        let images_only = self.images_only;
        let mut focus_address = false;
        let mut focus_search = false;
        let mut shortcut_back = false;
        let mut shortcut_forward = false;
        let mut shortcut_up = false;
        let mut shortcut_refresh = false;
        ui.input_mut(|input| {
            if input.consume_key(egui::Modifiers::ALT, egui::Key::ArrowLeft) {
                shortcut_back = true;
            }
            if input.consume_key(egui::Modifiers::ALT, egui::Key::ArrowRight) {
                shortcut_forward = true;
            }
            if input.consume_key(egui::Modifiers::ALT, egui::Key::ArrowUp) {
                shortcut_up = true;
            }
            if input.consume_key(egui::Modifiers::NONE, egui::Key::F5) {
                shortcut_refresh = true;
            }
            if input.consume_key(egui::Modifiers::COMMAND, egui::Key::L)
                || input.consume_key(egui::Modifiers::ALT, egui::Key::D)
            {
                focus_address = true;
            }
            if input.consume_key(egui::Modifiers::COMMAND, egui::Key::F) {
                focus_search = true;
            }
        });
        if shortcut_back && !busy {
            self.go_back(ctx);
        } else if shortcut_forward && !busy {
            self.go_forward(ctx);
        } else if shortcut_up && !busy {
            if let Some(parent) = parent.clone() {
                self.navigate(ctx, parent);
            }
        } else if shortcut_refresh && !busy {
            self.refresh(ctx);
        }
        
        let search_id = egui::Id::new("image-viewer-search");
        let mut inline_search = false;
        ui.horizontal_wrapped(|ui| {
            use crate::ui_widgets::{icon_button, sized_icon_button, Icon};
            if icon_button(
                ui,
                Icon::ArrowLeft,
                crate::i18n::text("msg.1a9fb1f3cf8e189a"),
                false,
                !busy && can_back,
            )
            .clicked()
            {
                self.go_back(ctx);
            }
            if icon_button(
                ui,
                Icon::ArrowRight,
                crate::i18n::text("msg.fe23379de9dc0d92"),
                false,
                !busy && can_forward,
            )
            .clicked()
            {
                self.go_forward(ctx);
            }
            let up = icon_button(
                ui,
                Icon::Up,
                crate::i18n::text("msg.1478970270d1cf47"),
                false,
                !busy && parent.is_some(),
            );
            
            
            if up.clicked() {
                if let Some(parent) = parent.clone() {
                    self.navigate(ctx, parent);
                }
            }
            let computer = icon_button(
                ui,
                Icon::Drive,
                crate::i18n::text("msg.24355708a2cc8baa"),
                false,
                !busy,
            );
            
            
            if computer.clicked() {
                self.navigate(ctx, computer_directory());
            }
            let open_path = icon_button(
                ui,
                Icon::Folder,
                crate::i18n::text("msg.d9afd66b2bd69784"),
                false,
                !busy,
            );
            
            
            if open_path.clicked() {
                self.apply_address(ctx);
            }
            let filter = icon_button(
                ui,
                Icon::File,
                crate::i18n::text("msg.0a6258a5f30f27c8"),
                images_only,
                true,
            );
            
            
            if filter.clicked() {
                self.images_only = !self.images_only;
                let hidden = self
                    .selection()
                    .is_some_and(|selection| !selection.directory && !is_image_path(&selection.path));
                if self.images_only && hidden {
                    if let Some(browser) = &mut self.browser {
                        browser.selected = None;
                    }
                }
            }
            if icon_button(
                ui,
                Icon::Eye,
                crate::i18n::text("msg.e0536c5fbd214ca1"),
                show_hidden,
                true,
            )
            .clicked()
            {
                if let Some(browser) = &mut self.browser {
                    browser.show_hidden = !browser.show_hidden;
                    if !browser.show_hidden {
                        let hide_selected = browser.selected.as_ref().is_some_and(|path| {
                            browser
                                .entries
                                .iter()
                                .find(|entry| &entry.path == path)
                                .is_some_and(crate::file_picker::is_hidden_entry)
                        });
                        if hide_selected {
                            browser.selected = None;
                        }
                    }
                }
            }
            let refresh = icon_button(
                ui,
                Icon::Refresh,
                crate::i18n::text("msg.603e460bf59cac0f"),
                false,
                !busy,
            );
            
            
            if refresh.clicked() {
                self.refresh(ctx);
            }
            let open = icon_button(
                ui,
                Icon::Maximize,
                crate::i18n::text("msg.ea1f40824607e0d1"),
                false,
                selected_file && !busy,
            );
            
            
            if open.clicked() {
                self.open_selected(ctx);
            }
            if let Some(browser) = &mut self.browser {
                let remaining = ui.available_width();
                if remaining >= 140.0 {
                    inline_search = true;
                    let search_w = remaining.min(200.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if !browser.search.is_empty()
                            && ui
                                .push_id("image-viewer-search-clear", |ui| {
                                    sized_icon_button(
                                        ui,
                                        Icon::Close,
                                        crate::i18n::text("msg.6e1f7baa472fcfbb"),
                                        false,
                                        true,
                                        24.0,
                                        0.0,
                                    )
                                })
                                .inner
                                .clicked()
                        {
                            browser.search.clear();
                        }
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut browser.search)
                                .id(search_id)
                                .desired_width((search_w - 30.0).max(70.0))
                                .hint_text(crate::i18n::text("msg.180f58ab975323f9")),
                        );
                        if focus_search {
                            resp.request_focus();
                        }
                        if resp.has_focus() {
                            browser.list_focus = false;
                        }
                    });
                }
            }
            if busy {
                ui.spinner();
            }
        });
        if !inline_search {
            if let Some(browser) = &mut self.browser {
                ui.horizontal(|ui| {
                    let search_w = ui.available_width();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if !browser.search.is_empty()
                            && ui
                                .push_id("image-viewer-search-clear", |ui| {
                                    crate::ui_widgets::sized_icon_button(
                                        ui,
                                        crate::ui_widgets::Icon::Close,
                                        crate::i18n::text("msg.6e1f7baa472fcfbb"),
                                        false,
                                        true,
                                        24.0,
                                        0.0,
                                    )
                                })
                                .inner
                                .clicked()
                        {
                            browser.search.clear();
                        }
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut browser.search)
                                .id(search_id)
                                .desired_width((search_w - 30.0).max(60.0))
                                .hint_text(crate::i18n::text("msg.180f58ab975323f9")),
                        );
                        if focus_search {
                            resp.request_focus();
                        }
                        if resp.has_focus() {
                            browser.list_focus = false;
                        }
                    });
                });
            }
        }
        
        let mut breadcrumb_target = None;
        if let Some(directory) = self.browser.as_ref().map(|b| b.directory.clone()) {
            let crumbs = crate::file_picker::path_breadcrumbs(&directory);
            if !crumbs.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    for (idx, (segment, path)) in crumbs.iter().enumerate() {
                        if idx > 0 {
                            ui.label(egui::RichText::new("›").weak().small());
                        }
                        let is_last = idx + 1 == crumbs.len();
                        if is_last {
                            ui.label(egui::RichText::new(segment).strong().small());
                        } else if busy {
                            ui.label(egui::RichText::new(segment).weak().small());
                        } else if ui
                            .add(egui::Button::new(egui::RichText::new(segment).small()).frame(false))
                            .clicked()
                        {
                            breadcrumb_target = Some(path.clone());
                        }
                    }
                });
            }
        }
        if let Some(path) = breadcrumb_target {
            self.navigate(ctx, path);
        }
        ui.horizontal(|ui| {
            crate::ui_widgets::field_label(ui, crate::i18n::text("msg.1fb883143c35e685"));
            let margin = egui::Margin::symmetric(4.0, 2.0);
            let edit_width = (ui.available_width() - margin.sum().x).max(24.0);
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.address)
                    .margin(margin)
                    .desired_width(edit_width)
                    .hint_text(crate::i18n::text("msg.24355708a2cc8baa")),
            );
            if focus_address {
                response.request_focus();
            }
            
            if response.has_focus() {
                if let Some(browser) = &mut self.browser {
                    browser.list_focus = false;
                }
            }
            if response.changed() {
                self.address_invalid = false;
            }
            let submitted = (response.has_focus() || response.lost_focus())
                && ui.input(|input| input.key_pressed(egui::Key::Enter));
            if submitted {
                self.apply_address(ctx);
            }
        });
        if self.address_invalid {
            ui.colored_label(
                ui.visuals().error_fg_color,
                crate::i18n::text("msg.bec31da298ee90a7"),
            );
        }
        if busy {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(crate::i18n::text("msg.d8ad91daaf6110cc"));
            });
        }
        crate::ui_widgets::error_notification(ui, self.error.display());
        ui.separator();
        let places = self
            .browser
            .as_ref()
            .map(|b| (b.directory.clone(), b.places.clone()))
            .unwrap_or_default();
        let show_sidebar = !places.1.is_empty() && ui.available_width() >= 680.0;
        let mut place_target = None;
        if show_sidebar {
            let sidebar_w = (ui.available_width() * 0.18).clamp(136.0, 178.0);
            let avail_h = ui.available_height().max(120.0);
            ui.horizontal_top(|ui| {
                egui::Frame::none()
                    .fill(ui.visuals().faint_bg_color)
                    .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                    .rounding(4.0)
                    .inner_margin(egui::Margin::same(6.0))
                    .show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.set_width((sidebar_w - 12.0).max(80.0));
                            ui.set_height((avail_h - 14.0).max(80.0));
                            egui::ScrollArea::vertical()
                                .id_salt("image-viewer-places")
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    let mut shown_quick = false;
                                    let mut shown_drive = false;
                                    for place in &places.1 {
                                        match place.group {
                                            crate::file_picker::PlaceGroup::Quick
                                                if !shown_quick =>
                                            {
                                                shown_quick = true;
                                                ui.label(
                                                    egui::RichText::new(crate::i18n::text(
                                                        "msg.f7c5138921a6c036",
                                                    ))
                                                    .weak()
                                                    .small(),
                                                );
                                            }
                                            crate::file_picker::PlaceGroup::Drive
                                                if !shown_drive =>
                                            {
                                                if shown_quick {
                                                    ui.add_space(4.0);
                                                    ui.separator();
                                                    ui.add_space(2.0);
                                                }
                                                shown_drive = true;
                                                ui.label(
                                                    egui::RichText::new(crate::i18n::text(
                                                        "msg.e9cd5d2dc6ab2814",
                                                    ))
                                                    .weak()
                                                    .small(),
                                                );
                                            }
                                            _ => {}
                                        }
                                        let label = place
                                            .label_key
                                            .map(crate::i18n::text)
                                            .or(place.custom_label.as_deref())
                                            .unwrap_or("");
                                        let active = places.0 == place.path;
                                        if crate::ui_widgets::icon_label(
                                            ui,
                                            place.icon,
                                            label,
                                            active,
                                        )
                                        .clicked()
                                        {
                                            place_target = Some(place.path.clone());
                                        }
                                    }
                                });
                        });
                    });
                ui.vertical(|ui| {
                    crate::ui_widgets::resizable_columns(ui, COLUMNS_KEY, 2, |panels| {
                        self.list_ui(&mut panels[0], ctx);
                        self.preview_ui(&mut panels[1]);
                    });
                });
            });
        } else {
            crate::ui_widgets::resizable_columns(ui, COLUMNS_KEY, 2, |panels| {
                self.list_ui(&mut panels[0], ctx);
                self.preview_ui(&mut panels[1]);
            });
        }
        if let Some(path) = place_target {
            self.navigate(ctx, path);
        }
    }

    fn list_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        
        let columns = browser_columns(ui.available_width());
        let (sort_col, sort_desc) = self
            .browser
            .as_ref()
            .map(|b| (b.sort_column, b.sort_desc))
            .unwrap_or((BrowserSortColumn::Name, false));
        if let Some(clicked_col) = column_header(ui, &columns, sort_col, sort_desc) {
            if let Some(browser) = self.browser.as_mut() {
                if browser.sort_column == clicked_col {
                    browser.sort_desc = !browser.sort_desc;
                } else {
                    browser.sort_column = clicked_col;
                    browser.sort_desc = false;
                }
                browser.sort_entries();
            }
        }
        
        let mut activate = None;
        let images_only = self.images_only;
        let mut go_parent = None;
        {
            let Some(browser) = self.browser.as_mut() else {
                return;
            };
            let query = browser.search.trim().to_lowercase();
            let show_hidden = browser.show_hidden;
            let shown: Vec<usize> = browser
                .entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| {
                    visible_entry(entry, images_only)
                        && (show_hidden || !crate::file_picker::is_hidden_entry(entry))
                        && (query.is_empty()
                            || entry.name.to_string_lossy().to_lowercase().contains(&query))
                })
                .map(|(index, _)| index)
                .collect();
            if !browser.loading {
                if let Some(selected) = browser.selected.as_ref() {
                    if !shown
                        .iter()
                        .any(|&index| &browser.entries[index].path == selected)
                    {
                        browser.selected = None;
                    }
                }
            }
            let list_focus_id = egui::Id::new("image-viewer-list-focus");
            let want_scroll = std::mem::take(&mut browser.scroll_to_selected);
            let selected_pos = browser.selected.as_ref().and_then(|selected| {
                shown
                    .iter()
                    .position(|&index| &browser.entries[index].path == selected)
            });
            browser.row_ids.clear();
            let list_rect = if shown.is_empty() && !browser.loading {
                egui::ScrollArea::vertical()
                    .id_salt("image-viewer-list")
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        ui.label(crate::i18n::text("msg.ca53ecf72e52223a"));
                    })
                    .inner_rect
            } else {
                let row_h = crate::ui_widgets::CONTROL;
                egui::ScrollArea::vertical()
                    .id_salt("image-viewer-list")
                    .auto_shrink([false; 2])
                    .show_rows(ui, row_h, shown.len(), |ui, range| {
                        if want_scroll {
                            if let Some(target_pos) = selected_pos {
                                if !range.contains(&target_pos) {
                                    let row_step = row_h + ui.spacing().item_spacing.y;
                                    let origin_y =
                                        ui.cursor().top() - (range.start as f32 * row_step);
                                    let target_rect = egui::Rect::from_min_size(
                                        egui::pos2(
                                            ui.cursor().left(),
                                            origin_y + target_pos as f32 * row_step,
                                        ),
                                        egui::vec2(ui.available_width().max(1.0), row_h),
                                    );
                                    ui.scroll_to_rect(target_rect, Some(egui::Align::Center));
                                }
                            }
                        }
                        for pos in range {
                            let index = shown[pos];
                            let (path, name, icon, size, kind, date, directory) = {
                                let entry = &browser.entries[index];
                                let (icon, size, kind, date) = entry_cells(entry);
                                (
                                    entry.path.clone(),
                                    entry.name.to_string_lossy().into_owned(),
                                    icon,
                                    size,
                                    kind,
                                    date,
                                    entry.directory,
                                )
                            };
                            let selected = browser.selected.as_ref() == Some(&path);
                            let response = entry_row(
                                ui,
                                icon,
                                &name,
                                &size,
                                &kind,
                                &date,
                                selected,
                                pos % 2 == 1,
                                &columns,
                            );
                            browser.row_ids.push(response.id);
                            if want_scroll && selected {
                                response.scroll_to_me(Some(egui::Align::Center));
                            }
                            
                            if response.clicked() {
                                browser.list_focus = true;
                                let already_selected =
                                    browser.selected.as_ref() == Some(&path);
                                if !already_selected {
                                    self.error.clear();
                                }
                                browser.selected = Some(path.clone());
                                ui.memory_mut(|memory| memory.request_focus(list_focus_id));
                                if already_selected && response.double_clicked() {
                                    activate = Some(if directory {
                                        Activate::Directory(path)
                                    } else {
                                        Activate::File(path)
                                    });
                                }
                            }
                        }
                    })
                    .inner_rect
            };
            let list_focus_resp = ui.interact(
                list_rect,
                list_focus_id,
                egui::Sense::focusable_noninteractive(),
            );
            if list_focus_resp.has_focus() {
                browser.list_focus = true;
                ui.painter()
                    .rect_stroke(list_rect, 3.0, ui.visuals().selection.stroke);
            }
            if let Some(focused) = ui.memory(|memory| memory.focused()) {
                if focused != list_focus_id {
                    browser.list_focus = false;
                }
            }
            if browser.list_focus && !browser.loading {
                let (up, down, home, end, page_up, page_down, enter, backspace) = ui.input(|input| {
                    (
                        input.key_pressed(egui::Key::ArrowUp),
                        input.key_pressed(egui::Key::ArrowDown),
                        input.key_pressed(egui::Key::Home),
                        input.key_pressed(egui::Key::End),
                        input.key_pressed(egui::Key::PageUp),
                        input.key_pressed(egui::Key::PageDown),
                        input.key_pressed(egui::Key::Enter),
                        input.key_pressed(egui::Key::Backspace),
                    )
                });
                if backspace {
                    go_parent = browser.directory.parent().map(Path::to_path_buf);
                } else if !shown.is_empty() && (up || down || home || end || page_up || page_down) {
                    let current = match &browser.selected {
                        Some(selected) => shown
                            .iter()
                            .position(|&index| &browser.entries[index].path == selected),
                        None => None,
                    };
                    let last = shown.len() - 1;
                    let next = if home {
                        0
                    } else if end {
                        last
                    } else if page_up {
                        current.unwrap_or(0).saturating_sub(10)
                    } else if page_down {
                        (current.unwrap_or(0) + 10).min(last)
                    } else if up {
                        current.unwrap_or(shown.len()).saturating_sub(1)
                    } else {
                        current.map_or(0, |index| (index + 1).min(last))
                    };
                    let path = browser.entries[shown[next]].path.clone();
                    if browser.selected.as_ref() != Some(&path) {
                        self.error.clear();
                    }
                    browser.selected = Some(path);
                    browser.scroll_to_selected = true;
                }
                if enter && !shown.is_empty() {
                    let target_entry = match &browser.selected {
                        Some(selected) => shown
                            .iter()
                            .map(|&index| &browser.entries[index])
                            .find(|entry| &entry.path == selected)
                            .map(|entry| (entry.path.clone(), entry.directory)),
                        None => None,
                    };
                    if let Some((path, directory)) = target_entry {
                        activate = Some(if directory {
                            Activate::Directory(path)
                        } else {
                            Activate::File(path)
                        });
                    }
                }
            }
        }
        
        if let Some(parent) = go_parent {
            self.navigate(ctx, parent);
        } else if let Some(action) = activate {
            self.activate(ctx, action);
        }
    }

    fn preview_ui(&mut self, ui: &mut egui::Ui) {
        ui.label(egui::RichText::new(crate::i18n::text("msg.32060a34f5be5747")).strong());
        ui.separator();
        let Some(selection) = self.selection() else {
            preview_hint(ui);
            return;
        };
        ui.add(egui::Label::new(egui::RichText::new(&selection.name).strong()).wrap());
        if selection.directory {
            ui.add(egui::Label::new(egui::RichText::new("<DIR>").weak()).wrap());
            return;
        }
        let kind = selection
            .path
            .extension()
            .map(|extension| extension.to_string_lossy().to_ascii_uppercase())
            .unwrap_or_default();
        let details = if kind.is_empty() {
            size_text(selection.size)
        } else {
            format!("{kind} \u{00b7} {}", size_text(selection.size))
        };
        ui.add(egui::Label::new(egui::RichText::new(details).weak()).wrap());
        let modified = modified_text(selection.modified);
        if !modified.is_empty() {
            ui.add(egui::Label::new(egui::RichText::new(modified).weak()).wrap());
        }
        if let Some(picture) = &self.preview {
            if picture.path == selection.path {
                let [width, height] = picture.dimensions;
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(format!("{width} × {height}")).weak(),
                    )
                    .wrap(),
                );
                let original = egui::vec2(width as f32, height as f32);
                let available = ui.available_size().max(egui::vec2(64.0, 64.0));
                let (rect, _response) =
                    ui.allocate_exact_size(available, egui::Sense::hover());
                let scale = (rect.width() / original.x)
                    .min(rect.height() / original.y)
                    .min(1.0)
                    .max(0.01);
                let size = original * scale;
                let image_rect = egui::Rect::from_center_size(rect.center(), size);
                egui::Image::new((picture.texture.id(), size)).paint_at(ui, image_rect);
                return;
            }
        }
        if self.decoding.is_some() {
            ui.spinner();
        }
    }

    fn full_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let dimensions = self.picture.as_ref().map(|picture| picture.dimensions);
        let busy = self.decoding.is_some();
        
        ui.horizontal_wrapped(|ui| {
            use crate::ui_widgets::{icon_button, Icon};
            let back = icon_button(
                ui,
                Icon::ChevronLeft,
                crate::i18n::text("msg.b6f53dadfa2c108b"),
                false,
                true,
            );
            
            
            if back.clicked() {
                self.browse_again();
            }
            let fit = icon_button(
                ui,
                Icon::FitScreen,
                crate::i18n::text("msg.3681a2658ab51b2d"),
                self.fit,
                dimensions.is_some(),
            );
            
            
            if fit.clicked() {
                self.fit = true;
            }
            if dimensions.is_some() {
                if ui
                    .add(egui::Slider::new(&mut self.zoom, 10.0..=400.0).suffix(" %"))
                    .changed()
                {
                    self.fit = false;
                }
                if let Some([width, height]) = dimensions {
                    let response = ui.small(format!("{width} × {height}"));
                    if let Some(picture) = &self.picture {
                        response.on_hover_text(picture.path.to_string_lossy());
                    }
                }
            }
            if busy {
                ui.spinner();
            }
        });
        
        ui.separator();
        crate::ui_widgets::error_notification(ui, self.error.display());
        let Some(picture) = &self.picture else {
            let hint = crate::i18n::text("msg.457afa0bcb1117f5");
            let height = ui.available_height().max(crate::ui_widgets::CONTROL * 3.);
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), height),
                egui::Layout::centered_and_justified(egui::Direction::TopDown),
                |ui| {
                    ui.add(egui::Label::new(hint).wrap());
                },
            );
            return;
        };
        let [width, height] = picture.dimensions;
        let original = egui::vec2(width as f32, height as f32);
        let viewport = ui.available_size().max(egui::vec2(100.0, 100.0));
        let scale = if self.fit {
            (viewport.x / original.x)
                .min(viewport.y / original.y)
                .min(1.0)
        } else {
            self.zoom / 100.0
        };
        let scale = ctx.animate_value_with_time(
            egui::Id::new(("image-scale", self.picture_generation)),
            scale,
            ui.style().animation_time,
        );
        let size = original * scale;
        egui::ScrollArea::both()
            .id_salt(("image-viewer", self.picture_generation))
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                ui.add(egui::Image::new((picture.texture.id(), size)));
            });
    }
}

fn visible_entry(entry: &Entry, images_only: bool) -> bool {
    entry.directory || !images_only || is_image_path(&entry.path)
}

fn is_image_path(path: &Path) -> bool {
    path.extension().is_some_and(|extension| {
        let extension = extension.to_string_lossy().to_ascii_lowercase();
        IMAGE_EXTENSIONS.contains(&extension.as_str())
    })
}

fn size_text(value: u64) -> String {
    if value >= 1024 * 1024 * 1024 {
        crate::tr_format!(
            "msg.7f900d9591bee1ff",
            value as f64 / (1024.0 * 1024.0 * 1024.0)
        )
    } else if value >= 1024 * 1024 {
        crate::tr_format!("msg.8a0ee8f8085f436b", value as f64 / (1024.0 * 1024.0))
    } else if value >= 1024 {
        crate::tr_format!("msg.8d45ba26f03d1079", value as f64 / 1024.0)
    } else {
        crate::tr_format!("msg.42fbc0ec920c07db", value = value)
    }
}

fn modified_text(modified: Option<std::time::SystemTime>) -> String {
    modified
        .map(|modified| {
            let date: chrono::DateTime<chrono::Local> = modified.into();
            date.format("%d.%m.%y %H:%M").to_string()
        })
        .unwrap_or_default()
}

fn entry_cells(entry: &Entry) -> (crate::ui_widgets::Icon, String, String, String) {
    use crate::ui_widgets::Icon;
    let icon = if entry.directory {
        if entry.path.parent().is_none() {
            Icon::Drive
        } else {
            Icon::Folder
        }
    } else if entry.symlink {
        Icon::Transfer
    } else {
        Icon::File
    };
    let size = if entry.directory {
        "<DIR>".to_owned()
    } else {
        size_text(entry.size)
    };
    let kind = entry
        .path
        .extension()
        .map(|extension| extension.to_string_lossy().to_ascii_uppercase())
        .unwrap_or_default();
    (icon, size, kind, modified_text(entry.modified))
}

fn browser_columns(width: f32) -> Columns {
    let date = if width >= 430.0 { DATE_COLUMN } else { 0.0 };
    let kind = if width >= 360.0 { KIND_COLUMN } else { 0.0 };
    let size = if width >= 300.0 { SIZE_COLUMN } else { 0.0 };
    Columns {
        name: (width - date - kind - size - 34.0).max(48.0),
        size,
        kind,
        date,
    }
}

fn column_header(
    ui: &mut egui::Ui,
    columns: &Columns,
    sort_col: BrowserSortColumn,
    sort_desc: bool,
) -> Option<BrowserSortColumn> {
    let height = ui.spacing().interact_size.y.max(20.0);
    let (rect, _response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        egui::Sense::hover(),
    );
    let font = egui::TextStyle::Small.resolve(ui.style());
    let mut clicked = None;
    let mut left = rect.left() + 30.0;
    let mut draw_col = |col: BrowserSortColumn,
                        key: &'static str,
                        col_left: f32,
                        col_width: f32,
                        align: egui::Align2| {
        if col_width <= 0.0 {
            return;
        }
        let cell_rect = egui::Rect::from_min_max(
            egui::pos2(col_left, rect.top()),
            egui::pos2((col_left + col_width).min(rect.right()), rect.bottom()),
        );
        let resp = ui.interact(
            cell_rect,
            ui.id().with(("img-sort-col", key)),
            egui::Sense {
                click: true,
                drag: false,
                focusable: false,
            },
        );
        if resp.hovered() {
            ui.painter()
                .rect_filled(cell_rect, 3.0, ui.visuals().widgets.hovered.weak_bg_fill);
        }
        let base = crate::i18n::text(key);
        let label = if sort_col == col {
            format!("{base} {}", if sort_desc { "▼" } else { "▲" })
        } else {
            base.to_owned()
        };
        let color = if sort_col == col {
            ui.visuals().strong_text_color()
        } else {
            ui.visuals().weak_text_color()
        };
        let text_x = match align {
            egui::Align2::RIGHT_CENTER => cell_rect.right() - 6.0,
            _ => cell_rect.left() + 2.0,
        };
        ui.painter().with_clip_rect(cell_rect).text(
            egui::pos2(text_x, cell_rect.center().y),
            align,
            label,
            font.clone(),
            color,
        );
        if resp.clicked() {
            clicked = Some(col);
        }
    };
    draw_col(
        BrowserSortColumn::Name,
        "msg.1da7e9372e2f45a2",
        left,
        columns.name,
        egui::Align2::LEFT_CENTER,
    );
    left += columns.name;
    if columns.size > 0.0 {
        draw_col(
            BrowserSortColumn::Size,
            "msg.572095d4a787920a",
            left,
            columns.size,
            egui::Align2::RIGHT_CENTER,
        );
        left += columns.size;
    }
    if columns.kind > 0.0 {
        draw_col(
            BrowserSortColumn::Kind,
            "msg.d4a6795c199fb461",
            left,
            columns.kind,
            egui::Align2::LEFT_CENTER,
        );
        left += columns.kind;
    }
    if columns.date > 0.0 {
        draw_col(
            BrowserSortColumn::Date,
            "msg.4a215c69782c8292",
            left,
            columns.date,
            egui::Align2::LEFT_CENTER,
        );
    }
    clicked
}

fn entry_row(
    ui: &mut egui::Ui,
    icon: crate::ui_widgets::Icon,
    name: &str,
    size: &str,
    kind: &str,
    date: &str,
    selected: bool,
    zebra: bool,
    columns: &Columns,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), crate::ui_widgets::CONTROL),
        egui::Sense {
            click: true,
            drag: false,
            focusable: false,
        },
    );
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let visuals = ui.style().interact_selectable(&response, selected);
    if selected || response.hovered() {
        ui.painter()
            .rect(rect.shrink(1.5), 4.0, visuals.weak_bg_fill, visuals.bg_stroke);
    } else if zebra {
        ui.painter()
            .rect_filled(rect.shrink(1.5), 2.0, ui.visuals().faint_bg_color);
    }
    let icon_rect = egui::Rect::from_min_size(
        egui::pos2(rect.left() + 7.0, rect.center().y - 8.0),
        egui::vec2(16.0, 16.0),
    );
    crate::ui_widgets::paint_icon(ui, icon_rect, icon, visuals.fg_stroke);
    let font = egui::TextStyle::Body.resolve(ui.style());
    let color = visuals.text_color();
    let weak = color.gamma_multiply(0.75);
    let mut left = rect.left() + 30.0;
    let name_clip = egui::Rect::from_min_max(
        egui::pos2(left, rect.top()),
        egui::pos2(left + columns.name, rect.bottom()),
    );
    ui.painter().with_clip_rect(name_clip).text(
        egui::pos2(left, rect.center().y),
        egui::Align2::LEFT_CENTER,
        name,
        font.clone(),
        color,
    );
    left += columns.name;
    if columns.size > 0.0 {
        ui.painter().text(
            egui::pos2(left + columns.size - 6.0, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            size,
            font.clone(),
            weak,
        );
        left += columns.size;
    }
    if columns.kind > 0.0 {
        ui.painter().text(
            egui::pos2(left + 2.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            kind,
            font.clone(),
            weak,
        );
        left += columns.kind;
    }
    if columns.date > 0.0 {
        let date_clip = egui::Rect::from_min_max(
            egui::pos2(left, rect.top()),
            egui::pos2(rect.right() - 4.0, rect.bottom()),
        );
        ui.painter().with_clip_rect(date_clip).text(
            egui::pos2(left + 2.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            date,
            font,
            weak,
        );
    }
    response
}

fn preview_hint(ui: &mut egui::Ui) {
    ui.add_space(crate::ui_widgets::CONTROL);
    ui.add(egui::Label::new(crate::i18n::text("msg.457afa0bcb1117f5")).wrap());
}



fn decode(path: PathBuf, texture_limit: u32) -> Result<Decoded> {
    let bytes = read_image(&path)?;
    decode_bytes(path, bytes, texture_limit)
}

fn read_image(path: &Path) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let file = open_image(path)?;
    file.take(MAX_INPUT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_INPUT {
        return Err(DecodeError::Phrase("msg.b16f287ed35ada47"));
    }
    Ok(bytes)
}

fn decode_bytes(path: PathBuf, bytes: Vec<u8>, texture_limit: u32) -> Result<Decoded> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(384 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader
        .into_decoder()
        .map_err(|error| DecodeError::Context("msg.9f99e8f2d10a4abf", error.into()))?;
    let orientation = image::ImageDecoder::orientation(&mut decoder)
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut image = image::DynamicImage::from_decoder(decoder)
        .map_err(|error| DecodeError::Context("msg.9f99e8f2d10a4abf", error.into()))?;
    image.apply_orientation(orientation);
    let dimensions = [image.width(), image.height()];
    if image.width() > texture_limit || image.height() > texture_limit {
        image = image.resize(
            texture_limit,
            texture_limit,
            image::imageops::FilterType::Triangle,
        );
    }
    let rgba = image.into_rgba8();
    let pixels = egui::ColorImage::from_rgba_unmultiplied(
        [rgba.width() as usize, rgba.height() as usize],
        rgba.as_raw(),
    );
    Ok(Decoded {
        path,
        dimensions,
        pixels,
    })
}

fn open_image(path: &Path) -> Result<File> {
    let sym = std::fs::symlink_metadata(path)
        .map_err(|error| DecodeError::OpenPath(path.to_owned(), error.into()))?;
    if !sym.is_file() || crate::sftp::local_link(&sym) {
        return Err(DecodeError::Phrase("msg.d1b13a485f7ecd4b"));
    }
    let mut options = std::fs::OpenOptions::new();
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
    let file = options
        .open(path)
        .map_err(|error| DecodeError::OpenPath(path.to_owned(), error.into()))?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || crate::sftp::local_link(&metadata) {
        return Err(DecodeError::Phrase("msg.d1b13a485f7ecd4b"));
    }
    if metadata.len() > MAX_INPUT {
        return Err(DecodeError::Phrase("msg.b16f287ed35ada47"));
    }
    Ok(file)
}


