use std::{
    ffi::OsString,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc, Mutex, OnceLock,
    },
    thread,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Mode {
    OpenFile,
    OpenFiles,
    Folder,
    SaveFile,
}

pub(crate) struct Filter {
    pub label: &'static str,
    pub extensions: Vec<OsString>,
}

pub(crate) struct Request {
    pub id: egui::Id,
    pub owner: egui::ViewportId,
    pub title: Option<&'static str>,
    pub mode: Mode,
    pub directory: PathBuf,
    pub suggested_name: OsString,
    pub filters: Vec<Filter>,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Options {
    pub compact: bool,
    pub directory_preference: Option<&'static str>,
    pub exclusive_save: bool,
}

pub(crate) struct Entry {
    pub name: OsString,
    pub path: PathBuf,
    pub directory: bool,
    pub symlink: bool,
    pub size: u64,
    pub modified: Option<std::time::SystemTime>,
}

pub(crate) struct Listing {
    pub generation: u64,
    pub directory: PathBuf,
    pub result: std::io::Result<Vec<Entry>>,
}

struct Work {
    generation: u64,
    directory: PathBuf,
}
#[derive(Default)]
struct Pending {
    work: Option<Work>,
    scheduled: bool,
    shutdown: bool,
}

enum PoolJob {
    Directory {
        pending: Arc<Mutex<Pending>>,
        generation: Arc<AtomicU64>,
        send: mpsc::Sender<Listing>,
    },
    Probe {
        path: PathBuf,
        canceled: Arc<AtomicBool>,
        send: mpsc::Sender<std::io::Result<bool>>,
    },
}
struct Pool {
    sender: mpsc::SyncSender<PoolJob>,
}
static POOL: OnceLock<std::io::Result<Pool>> = OnceLock::new();
fn pool() -> std::io::Result<&'static Pool> {
    let result = POOL.get_or_init(|| {
        let (sender, receiver) = mpsc::sync_channel::<PoolJob>(16);
        let receiver = Arc::new(Mutex::new(receiver));
        for index in 0..2 {
            let receiver = receiver.clone();
            thread::Builder::new()
                .name(format!("file-picker-io-{index}"))
                .spawn(move || loop {
                    let job = match receiver.lock() {
                        Ok(receiver) => receiver.recv(),
                        Err(_) => return,
                    };
                    let Ok(job) = job else {
                        return;
                    };
                    match job {
                        PoolJob::Directory {
                            pending,
                            generation,
                            send,
                        } => loop {
                            let work = {
                                let Ok(mut state) = pending.lock() else {
                                    break;
                                };
                                if state.shutdown {
                                    state.scheduled = false;
                                    break;
                                }
                                match state.work.take() {
                                    Some(work) => work,
                                    None => {
                                        state.scheduled = false;
                                        break;
                                    }
                                }
                            };
                            if generation.load(Ordering::Acquire) != work.generation {
                                continue;
                            }
                            let result = if work.directory.as_os_str().is_empty() {
                                read_drives(&generation, work.generation)
                            } else {
                                read_directory(&work.directory, &generation, work.generation)
                            };
                            if generation.load(Ordering::Acquire) == work.generation {
                                let _ = send.send(Listing {
                                    generation: work.generation,
                                    directory: work.directory,
                                    result,
                                });
                            }
                        },
                        PoolJob::Probe {
                            path,
                            canceled,
                            send,
                        } => {
                            if canceled.load(Ordering::Acquire) {
                                continue;
                            }
                            let result = match std::fs::symlink_metadata(&path) {
                                Ok(metadata)
                                    if metadata.is_dir()
                                        || (metadata.file_type().is_symlink()
                                            && std::fs::metadata(&path)
                                                .is_ok_and(|target| target.is_dir())) =>
                                {
                                    Err(std::io::Error::new(
                                        std::io::ErrorKind::IsADirectory,
                                        "destination is a directory",
                                    ))
                                }
                                Ok(_) => Ok(true),
                                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                                    Ok(false)
                                }
                                Err(error) => Err(error),
                            };
                            if !canceled.load(Ordering::Acquire) {
                                let _ = send.send(result);
                            }
                        }
                    }
                })?;
        }
        Ok(Pool { sender })
    });
    result
        .as_ref()
        .map_err(|error| std::io::Error::new(error.kind(), error.to_string()))
}
fn submit(job: PoolJob) -> std::io::Result<()> {
    pool()?.sender.try_send(job).map_err(|error| match error {
        mpsc::TrySendError::Full(_) => {
            std::io::Error::new(std::io::ErrorKind::WouldBlock, "picker worker queue full")
        }
        mpsc::TrySendError::Disconnected(_) => {
            std::io::Error::new(std::io::ErrorKind::BrokenPipe, "picker worker unavailable")
        }
    })
}

pub(crate) struct DirectoryWorker {
    pending: Arc<Mutex<Pending>>,
    generation: Arc<AtomicU64>,
    sender: mpsc::Sender<Listing>,
    receiver: mpsc::Receiver<Listing>,
}
impl DirectoryWorker {
    pub fn new() -> std::io::Result<Self> {
        pool()?;
        let pending = Arc::new(Mutex::new(Pending::default()));
        let generation = Arc::new(AtomicU64::new(0));
        let (sender, receiver) = mpsc::channel();
        Ok(Self {
            pending,
            generation,
            sender,
            receiver,
        })
    }

    pub fn request(&self, directory: PathBuf) -> Option<u64> {
        let generation = self
            .generation
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        let mut state = self.pending.lock().ok()?;
        if state.shutdown {
            return None;
        }
        state.work = Some(Work {
            generation,
            directory,
        });
        if !state.scheduled {
            state.scheduled = true;
            if submit(PoolJob::Directory {
                pending: self.pending.clone(),
                generation: self.generation.clone(),
                send: self.sender.clone(),
            })
            .is_err()
            {
                state.scheduled = false;
                state.work = None;
                return None;
            }
        }
        Some(generation)
    }

    pub fn try_recv(&self) -> Option<Listing> {
        while let Ok(result) = self.receiver.try_recv() {
            if result.generation == self.generation.load(Ordering::Acquire) {
                return Some(result);
            }
        }
        None
    }
}
impl Drop for DirectoryWorker {
    fn drop(&mut self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        if let Ok(mut state) = self.pending.lock() {
            state.shutdown = true;
            state.work = None;
        }
    }
}

fn read_directory(
    path: &std::path::Path,
    generation: &AtomicU64,
    expected: u64,
) -> std::io::Result<Vec<Entry>> {
    const LIMIT: usize = 100_000;
    let mut entries = Vec::new();
    for item in std::fs::read_dir(path)? {
        if generation.load(Ordering::Acquire) != expected {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "picker request superseded",
            ));
        }
        if entries.len() == LIMIT {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "picker directory entry limit exceeded",
            ));
        }
        let item = match item {
            Ok(item) => item,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err),
        };
        let file_type = match item.file_type() {
            Ok(file_type) => file_type,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err),
        };
        let symlink = file_type.is_symlink();
        let directory = file_type.is_dir()
            || (symlink && std::fs::metadata(item.path()).is_ok_and(|m| m.is_dir()));
        let metadata = item.metadata().ok();
        entries.push(Entry {
            name: item.file_name(),
            path: item.path(),
            directory,
            symlink,
            size: metadata.as_ref().map_or(0, |metadata| metadata.len()),
            modified: metadata.and_then(|metadata| metadata.modified().ok()),
        });
    }
    entries.sort_by(|a, b| {
        b.directory
            .cmp(&a.directory)
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(entries)
}

#[cfg(windows)]
fn read_drives(generation: &AtomicU64, expected: u64) -> std::io::Result<Vec<Entry>> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLogicalDrives() -> u32;
    }
    let drives = unsafe { GetLogicalDrives() };
    if drives == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut entries = Vec::new();
    for letter in b'A'..=b'Z' {
        if generation.load(Ordering::Acquire) != expected {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "picker request superseded",
            ));
        }
        if drives & (1u32 << (letter - b'A')) == 0 {
            continue;
        }
        let name = format!("{}:\\", char::from(letter));
        let path = PathBuf::from(&name);
        entries.push(Entry {
            name: OsString::from(name),
            path,
            directory: true,
            symlink: false,
            size: 0,
            modified: None,
        });
    }
    Ok(entries)
}
#[cfg(not(windows))]
fn read_drives(_generation: &AtomicU64, _expected: u64) -> std::io::Result<Vec<Entry>> {
    Ok(Vec::new())
}

use eframe::egui;

pub(crate) struct Selection {
    pub paths: Vec<PathBuf>,
    pub overwrite_confirmed: bool,
}
pub(crate) enum PickerResult {
    Pending,
    Finished(Option<Selection>),
}

pub(crate) struct Picker {
    request: Request,
    options: Options,
    initial_fallback: Option<PathBuf>,
    remembered_directory: Option<PathBuf>,
    last_listed_directory: Option<PathBuf>,
    worker: DirectoryWorker,
    generation: u64,
    directory: PathBuf,
    entries: Vec<Entry>,
    selected: Vec<usize>,
    filename: OsString,
    filename_edit: String,
    address_edit: String,
    address_invalid: bool,
    address_dirty: bool,
    filter: Option<usize>,
    loading: bool,
    error: Option<std::io::Error>,
    owner_identity: Option<crate::ui_dialogs::OwnerIdentity>,
    selection_anchor: Option<usize>,
    list_focus: bool,
    row_ids: Vec<egui::Id>,
    save_probe: Option<(
        PathBuf,
        Arc<AtomicBool>,
        mpsc::Receiver<std::io::Result<bool>>,
    )>,
    save_error: Option<std::io::Error>,
    replace_path: Option<PathBuf>,
}

impl Picker {
    

    pub fn with_options(request: Request, options: Options) -> std::io::Result<Self> {
        let worker = DirectoryWorker::new()?;
        let remembered_directory = options
            .directory_preference
            .and_then(|path| crate::storage::load::<Option<PathBuf>>(path).ok().flatten())
            .filter(|path| path.is_absolute());
        let initial_fallback = remembered_directory
            .as_ref()
            .filter(|path| **path != request.directory)
            .map(|_| request.directory.clone());
        let directory = remembered_directory
            .clone()
            .unwrap_or_else(|| request.directory.clone());
        let generation = worker.request(directory.clone()).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::BrokenPipe, "picker worker unavailable")
        })?;
        let filename = request.suggested_name.clone();
        let filename_edit = filename.to_string_lossy().into_owned();
        let address_edit = directory.to_string_lossy().into_owned();
        let filter = (!request.filters.is_empty()).then_some(0);
        Ok(Self {
            request,
            options,
            initial_fallback,
            remembered_directory,
            last_listed_directory: None,
            worker,
            generation,
            directory,
            entries: Vec::new(),
            selected: Vec::new(),
            filename,
            filename_edit,
            address_edit,
            address_invalid: false,
            address_dirty: false,
            filter,
            loading: true,
            error: None,
            owner_identity: None,
            selection_anchor: None,
            list_focus: false,
            row_ids: Vec::new(),
            save_probe: None,
            save_error: None,
            replace_path: None,
        })
    }

    pub fn bind_owner(&mut self, identity: crate::ui_dialogs::OwnerIdentity) -> bool {
        if identity.viewport != self.request.owner {
            return false;
        }
        self.owner_identity = Some(identity);
        true
    }

    pub fn remember_directory(&self) {
        if let (Some(preference), Some(directory)) = (
            self.options.directory_preference,
            &self.last_listed_directory,
        ) {
            if self.remembered_directory.as_ref() != Some(directory) {
                let _ = crate::storage::save(preference, directory);
            }
        }
    }

    fn cancel_probe(&self) {
        if let Some((_, canceled, _)) = &self.save_probe {
            canceled.store(true, Ordering::Release);
        }
    }

    fn navigate(&mut self, directory: PathBuf) {
        self.initial_fallback = None;
        self.cancel_probe();
        if let Some(generation) = self.worker.request(directory.clone()) {
            self.generation = generation;
            self.directory = directory;
            self.address_edit = self.directory.to_string_lossy().into_owned();
            self.address_invalid = false;
            self.address_dirty = false;
            self.entries.clear();
            self.selected.clear();
            self.selection_anchor = None;
            self.row_ids.clear();
            self.list_focus = false;
            self.save_error = None;
            self.replace_path = None;
            self.error = None;
            self.loading = true;
        } else {
            self.loading = false;
            self.error = Some(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "picker worker queue full",
            ));
        }
    }

    fn visible(&self, entry: &Entry) -> bool {
        if entry.directory || entry.symlink {
            return true;
        }
        let Some(index) = self.filter else {
            return true;
        };
        let Some(filter) = self.request.filters.get(index) else {
            return true;
        };
        if filter.extensions.is_empty() {
            return true;
        }
        entry.path.extension().is_some_and(|extension| {
            filter.extensions.iter().any(|allowed| {
                extension
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&allowed.to_string_lossy())
            })
        })
    }

    fn save_path(&self) -> Option<PathBuf> {
        use std::path::{Component, Path};
        let mut components = Path::new(&self.filename).components();
        let valid =
            matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none();
        if !valid || self.filename.is_empty() || !self.directory.is_absolute() {
            return None;
        }
        let mut filename = self.filename.clone();
        if Path::new(&filename).extension().is_none() {
            if let Some(extension) = self
                .filter
                .and_then(|i| self.request.filters.get(i))
                .and_then(|filter| filter.extensions.first())
                .filter(|extension| !extension.is_empty())
            {
                filename.push(".");
                filename.push(extension);
            }
        }
        Some(self.directory.join(filename))
    }

    pub fn show(&mut self, ctx: &egui::Context) -> PickerResult {
        if ctx.input(|input| {
            input
                .raw
                .viewports
                .get(&self.request.owner)
                .is_some_and(|owner| owner.close_requested())
        }) {
            return PickerResult::Finished(None);
        }
        match self.owner_identity {
            Some(identity) if crate::ui_dialogs::owner_identity_live(ctx, identity) => {}
            _ => return PickerResult::Finished(None),
        }
        if self.save_probe.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        let result = self
            .save_probe
            .as_ref()
            .and_then(|(path, canceled, receiver)| match receiver.try_recv() {
                Ok(result) => Some((path.clone(), canceled.load(Ordering::Acquire), result)),
                Err(mpsc::TryRecvError::Disconnected) => Some((
                    path.clone(),
                    canceled.load(Ordering::Acquire),
                    Err(std::io::Error::new(
                        std::io::ErrorKind::BrokenPipe,
                        "file check worker unavailable",
                    )),
                )),
                Err(mpsc::TryRecvError::Empty) => None,
            });
        if let Some((path, canceled, result)) = result {
            self.save_probe = None;
            if !canceled && self.save_path().as_ref() == Some(&path) {
                match result {
                    Ok(true) if self.options.exclusive_save => {
                        self.save_error = Some(std::io::ErrorKind::AlreadyExists.into());
                    }
                    Ok(true) => self.replace_path = Some(path),
                    Ok(false) => {
                        return PickerResult::Finished(Some(Selection {
                            paths: vec![path],
                            overwrite_confirmed: false,
                        }))
                    }
                    Err(error) => self.save_error = Some(error),
                }
            }
        }
        if let Some(listing) = self.worker.try_recv() {
            if listing.generation == self.generation && listing.directory == self.directory {
                self.loading = false;
                match listing.result {
                    Ok(entries) => {
                        self.initial_fallback = None;
                        if self.options.directory_preference.is_some()
                            && self.directory.is_absolute()
                        {
                            self.last_listed_directory = Some(self.directory.clone());
                        }
                        self.entries = entries;
                    }
                    Err(error) => match self.initial_fallback.take() {
                        Some(directory) => self.navigate(directory),
                        None => self.error = Some(error),
                    },
                }
            }
        }
        if self.loading {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        let title = self.request.title.unwrap_or(match self.request.mode {
            Mode::OpenFile => "msg.b6f53dadfa2c108b",
            Mode::OpenFiles => "msg.22c3c81f5eb1eaec",
            Mode::Folder => "msg.52df04b778c1e861",
            Mode::SaveFile => "msg.184e017286231850",
        });
        let mut open = true;
        let mut cancel = false;
        let mut accept = false;
        let mut target = None;
        let window = crate::ui_dialogs::Window::new(title)
            .id(self.request.id)
            .owner(self.request.owner)
            .open(&mut open)
            .modal(true);
        let window = if self.options.compact {
            window.default_width(720.0)
        } else {
            window.default_size([720.0, 520.0])
        };
        window.show(ctx, |ui| {
            let mut address_focused = false;
            let mut filename_focused = false;
            let mut open_path_clicked = false;
            let previous_filter = self.filter;
            ui.horizontal_wrapped(|ui| {
                use crate::ui_widgets::{labeled_icon_button, Icon};
                let parent = self.directory.parent();
                if labeled_icon_button(
                    ui, Icon::Up, crate::i18n::text("msg.1478970270d1cf47"), parent.is_some(),
                ).clicked() {
                    target = parent.map(std::path::Path::to_path_buf);
                }
                #[cfg(windows)]
                if labeled_icon_button(
                    ui, Icon::Drive, crate::i18n::text("msg.24355708a2cc8baa"), true,
                ).clicked() {
                    target = Some(PathBuf::new());
                }
                let open_path = labeled_icon_button(
                    ui, Icon::Folder, crate::i18n::text("msg.d9afd66b2bd69784"), true,
                );
                open_path_clicked = open_path.clicked();
                
                if !self.request.filters.is_empty() {
                    let caption = self
                        .filter
                        .and_then(|i| self.request.filters.get(i))
                        .map(|f| crate::i18n::text(f.label))
                        .unwrap_or_else(|| crate::i18n::text("msg.e35a57c34371d722"));
                    egui::ComboBox::from_id_salt(self.request.id.with("filters"))
                        .selected_text(caption)
                        .width(0.0)
                        .icon(|ui, rect, visuals, _, _| {
                            crate::ui_widgets::paint_icon(ui, rect, Icon::File, visuals.fg_stroke);
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.filter,
                                None,
                                crate::i18n::text("msg.e35a57c34371d722"),
                            );
                            for (index, filter) in self.request.filters.iter().enumerate() {
                                ui.selectable_value(
                                    &mut self.filter,
                                    Some(index),
                                    crate::i18n::text(filter.label),
                                );
                            }
                        })
                        .response
                        .on_hover_text(crate::i18n::text("msg.c63981580e667016"));
                }
            });
            if self.filter != previous_filter {
                self.selected.clear();
                self.cancel_probe();
                self.replace_path = None;
                self.save_error = None;
            }
            ui.horizontal(|ui| {
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.1fb883143c35e685"));
                let margin = egui::Margin::symmetric(4.0, 2.0);
                let edit_width = (ui.available_width() - margin.sum().x).max(24.0);
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.address_edit)
                        .margin(margin)
                        .desired_width(edit_width),
                );
                address_focused = response.has_focus();
                if address_focused {
                    self.list_focus = false;
                }
                if response.changed() {
                    self.address_dirty = self.address_edit != self.directory.to_string_lossy();
                    self.address_invalid = false;
                    self.cancel_probe();
                    self.replace_path = None;
                }
                let submitted = (response.has_focus() || response.lost_focus())
                    && ui.input(|i| i.key_pressed(egui::Key::Enter));
                
                if open_path_clicked || submitted {
                    let path = if self.address_dirty {
                        let address = self.address_edit.trim();
                        let address = address
                            .strip_prefix('"')
                            .and_then(|address| address.strip_suffix('"'))
                            .unwrap_or(address);
                        PathBuf::from(address)
                    } else {
                        self.directory.clone()
                    };
                    if path.is_absolute() {
                        target = Some(path);
                    } else {
                        self.address_invalid = true;
                    }
                }
            });
            if self.address_invalid {
                ui.colored_label(
                    egui::Color32::LIGHT_RED,
                    crate::i18n::text("msg.bec31da298ee90a7"),
                );
            }
            if self.loading {
                ui.spinner();
                ui.label(crate::i18n::text("msg.d8ad91daaf6110cc"));
            }
            if let Some(error) = &self.error {
                if error.kind() == std::io::ErrorKind::InvalidData {
                    ui.colored_label(
                        egui::Color32::LIGHT_RED,
                        crate::i18n::text("msg.071c718791697063"),
                    );
                } else if error.kind() == std::io::ErrorKind::WouldBlock {
                    ui.colored_label(
                        egui::Color32::LIGHT_RED,
                        crate::i18n::text("msg.254ae6e21e76337a"),
                    );
                } else {
                    ui.colored_label(
                        egui::Color32::LIGHT_RED,
                        crate::tr_format!("msg.a8059a6390cdee19", error = error),
                    );
                }
            }
            let shown: Vec<usize> = self
                .entries
                .iter()
                .enumerate()
                .filter_map(|(i, e)| self.visible(e).then_some(i))
                .collect();
            if let Some(focused) = ui.memory(|memory| memory.focused()) {
                if !self.row_ids.contains(&focused) {
                    self.list_focus = false;
                }
            }
            if self.list_focus
                && !address_focused
                && !self.loading
                && !shown.is_empty()
                && self.request.mode != Mode::SaveFile
            {
                let (up, down, enter, shift) = ui.input(|i| {
                    (
                        i.key_pressed(egui::Key::ArrowUp),
                        i.key_pressed(egui::Key::ArrowDown),
                        i.key_pressed(egui::Key::Enter),
                        i.modifiers.shift,
                    )
                });
                if up || down {
                    let previous = self
                        .selected
                        .last()
                        .and_then(|value| shown.iter().position(|item| item == value));
                    let next = if up {
                        previous.unwrap_or(shown.len()).saturating_sub(1)
                    } else {
                        previous.map_or(0, |i| (i + 1).min(shown.len() - 1))
                    };
                    if shift && self.request.mode == Mode::OpenFiles {
                        let anchor = self
                            .selection_anchor
                            .and_then(|value| shown.iter().position(|item| *item == value))
                            .or(previous)
                            .unwrap_or(next);
                        self.selected = shown[anchor.min(next)..=anchor.max(next)].to_vec();
                        self.selected.retain(|item| *item != shown[next]);
                        self.selected.push(shown[next]);
                    } else {
                        self.selected.clear();
                        self.selected.push(shown[next]);
                        self.selection_anchor = Some(shown[next]);
                    }
                }
                if enter {
                    if let Some(entry) = self.selected.first().and_then(|&i| self.entries.get(i)) {
                        if entry.directory {
                            target = Some(entry.path.clone());
                        } else if matches!(self.request.mode, Mode::OpenFile | Mode::OpenFiles) {
                            accept = true;
                        }
                    }
                }
            }
            if !self.loading && self.error.is_none() && shown.is_empty() {
                ui.label(crate::i18n::text("msg.ca53ecf72e52223a"));
            }
            self.row_ids.clear();
            let list_height = if self.options.compact {
                (ui.available_height() * 0.62).clamp(64.0, 360.0)
            } else {
                let footer = if self.request.mode == Mode::SaveFile { 100.0 } else { 48.0 };
                (ui.available_height() - footer).max(64.0)
            };
            egui::ScrollArea::vertical()
                .auto_shrink([false, self.options.compact])
                .max_height(list_height)
                .show(ui, |ui| {
                    for index in shown.iter().copied() {
                        let entry = &self.entries[index];
                        let name = entry.name.to_string_lossy();
                        let icon = if entry.path.parent().is_none() {
                            crate::ui_widgets::Icon::Drive
                        } else if entry.directory {
                            crate::ui_widgets::Icon::Folder
                        } else if entry.symlink {
                            crate::ui_widgets::Icon::Transfer
                        } else {
                            crate::ui_widgets::Icon::File
                        };
                        let response = crate::ui_widgets::icon_label(
                            ui,
                            icon,
                            &name,
                            self.selected.contains(&index),
                        );
                        self.row_ids.push(response.id);
                        if response.has_focus() {
                            self.list_focus = true;
                        }
                        if response.clicked() {
                            self.list_focus = true;
                            let (multi, shift) = ui.input(|i| {
                                (i.modifiers.command || i.modifiers.ctrl, i.modifiers.shift)
                            });
                            if shift && self.request.mode == Mode::OpenFiles {
                                let anchor = self
                                    .selection_anchor
                                    .and_then(|a| shown.iter().position(|item| *item == a));
                                let current = shown.iter().position(|item| *item == index);
                                if let (Some(anchor), Some(current)) = (anchor, current) {
                                    if !multi {
                                        self.selected.clear();
                                    }
                                    for &item in &shown[anchor.min(current)..=anchor.max(current)] {
                                        if !self.selected.contains(&item) {
                                            self.selected.push(item);
                                        }
                                    }
                                }
                            } else {
                                let multi = multi && self.request.mode == Mode::OpenFiles;
                                if !multi {
                                    self.selected.clear();
                                }
                                if multi && self.selected.contains(&index) {
                                    self.selected.retain(|i| *i != index);
                                } else {
                                    self.selected.push(index);
                                }
                                self.selection_anchor = Some(index);
                            }
                            if self.request.mode == Mode::SaveFile && !entry.directory {
                                if let Some((_, canceled, _)) = &self.save_probe {
                                    canceled.store(true, Ordering::Release);
                                }
                                self.replace_path = None;
                                self.save_error = None;
                                self.filename = entry.name.clone();
                                self.filename_edit = self.filename.to_string_lossy().into_owned();
                            }
                        }
                        if response.double_clicked() {
                            if entry.directory {
                                target = Some(entry.path.clone());
                            } else if self.request.mode == Mode::OpenFile {
                                accept = true;
                            }
                        }
                    }
                });
            if self.request.mode == Mode::SaveFile {
                ui.horizontal(|ui| {
                    crate::ui_widgets::field_label(ui, crate::i18n::text("msg.186081f3ae9ca865"));
                    let response = ui.add(
                        egui::TextEdit::singleline(&mut self.filename_edit)
                            .desired_width(ui.available_width()),
                    );
                    filename_focused = response.has_focus() || response.lost_focus();
                    if filename_focused {
                        self.list_focus = false;
                    }
                    if response.changed() {
                        self.cancel_probe();
                        self.filename = OsString::from(self.filename_edit.as_str());
                        self.replace_path = None;
                        self.save_error = None;
                    }
                });
                if !self.filename.is_empty() && self.save_path().is_none() {
                    ui.colored_label(
                        egui::Color32::LIGHT_RED,
                        crate::i18n::text("msg.f6b2c30c44847f60"),
                    );
                }
            }
            if self.save_probe.is_some() {
                ui.spinner();
                ui.label(crate::i18n::text("msg.1a3c03789cb7d386"));
            }
            if let Some(error) = &self.save_error {
                if error.kind() == std::io::ErrorKind::AlreadyExists {
                    ui.colored_label(
                        egui::Color32::LIGHT_RED,
                        crate::i18n::text("msg.a45ee17f681f2c89"),
                    );
                } else if error.kind() == std::io::ErrorKind::IsADirectory {
                    ui.colored_label(
                        egui::Color32::LIGHT_RED,
                        crate::i18n::text("msg.3ce1cf3933e62c4a"),
                    );
                } else if error.kind() == std::io::ErrorKind::WouldBlock {
                    ui.colored_label(
                        egui::Color32::LIGHT_RED,
                        crate::i18n::text("msg.254ae6e21e76337a"),
                    );
                } else {
                    ui.colored_label(
                        egui::Color32::LIGHT_RED,
                        crate::tr_format!("msg.ac5cf5bd00b3bd0f", error = error),
                    );
                }
            }
            let enabled = !self.address_dirty
                && !self.loading
                && self.error.is_none()
                && self.save_probe.is_none()
                && self.replace_path.is_none()
                && match self.request.mode {
                    Mode::SaveFile => self.save_path().is_some(),
                    Mode::Folder => {
                        self.directory.is_absolute()
                            || self
                                .selected
                                .first()
                                .and_then(|&i| self.entries.get(i))
                                .is_some_and(|entry| entry.directory && entry.path.is_absolute())
                    }
                    Mode::OpenFile | Mode::OpenFiles => {
                        !self.selected.is_empty()
                            && self
                                .selected
                                .iter()
                                .all(|&i| self.entries.get(i).is_some_and(|e| !e.directory))
                    }
                };
            if enabled && filename_focused && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                accept = true;
            }
            crate::ui_widgets::dialog_actions(ui, |ui| {
                if ui
                    .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                    .clicked()
                {
                    cancel = true;
                }
                let label = match self.request.mode {
                    Mode::SaveFile => "msg.b4d30cae52894cf0",
                    Mode::Folder => "msg.88d4b06d5629e51d",
                    _ => "msg.ea1f40824607e0d1",
                };
                let action =
                    crate::ui_widgets::primary_enabled(ui, crate::i18n::text(label), enabled);
                
                if action.clicked() {
                    accept = true;
                }
            });
            if self.replace_path.is_none() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                cancel = true;
            }
        });
        if !open || cancel {
            return PickerResult::Finished(None);
        }
        if let Some(path) = target {
            self.navigate(path);
            return PickerResult::Pending;
        }
        if let Some(path) = self.replace_path.clone() {
            if self.save_path().as_ref() != Some(&path) {
                self.replace_path = None;
                return PickerResult::Pending;
            }
            let mut confirm_open = true;
            let mut confirmed = false;
            let mut rejected = false;
            let owner = egui::ViewportId::from_hash_of(("codebase-dialog", self.request.id));
            crate::ui_dialogs::Window::new("msg.f961ceb26b51f0c7")
                .id(self.request.id.with("replace-confirmation"))
                .owner(owner)
                .open(&mut confirm_open)
                .modal(true)
                .resizable(true)
                .show(ctx, |ui| {
                    ui.label(crate::i18n::text("msg.79c42590428c25a1"));
                    ui.label(path.to_string_lossy().into_owned());
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked()
                        {
                            rejected = true;
                        }
                        if crate::ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.190e2d85be75a4a4"),
                        )
                        .clicked()
                        {
                            confirmed = true;
                        }
                    });
                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        rejected = true;
                    }
                });
            if !confirm_open || rejected {
                self.replace_path = None;
                return PickerResult::Pending;
            }
            if confirmed {
                self.replace_path = None;
                return PickerResult::Finished(Some(Selection {
                    paths: vec![path],
                    overwrite_confirmed: true,
                }));
            }
            return PickerResult::Pending;
        }
        if accept && !self.address_dirty && !self.loading && self.error.is_none() {
            if self.request.mode == Mode::SaveFile {
                if self.save_probe.is_none() {
                    if let Some(path) = self.save_path() {
                        let (send, receive) = mpsc::channel();
                        let canceled = Arc::new(AtomicBool::new(false));
                        match submit(PoolJob::Probe {
                            path: path.clone(),
                            canceled: canceled.clone(),
                            send,
                        }) {
                            Ok(()) => {
                                self.save_error = None;
                                self.save_probe = Some((path, canceled, receive));
                            }
                            Err(error) => self.save_error = Some(error),
                        }
                    }
                }
                return PickerResult::Pending;
            }
            let paths = match self.request.mode {
                Mode::SaveFile => unreachable!(),
                Mode::Folder => self
                    .selected
                    .first()
                    .and_then(|&i| self.entries.get(i))
                    .filter(|entry| entry.directory && entry.path.is_absolute())
                    .map(|entry| vec![entry.path.clone()])
                    .or_else(|| {
                        self.directory
                            .is_absolute()
                            .then(|| vec![self.directory.clone()])
                    }),
                Mode::OpenFile | Mode::OpenFiles => {
                    let paths: Vec<_> = self
                        .selected
                        .iter()
                        .filter_map(|&i| self.entries.get(i))
                        .filter(|e| !e.directory)
                        .map(|e| e.path.clone())
                        .collect();
                    (!paths.is_empty()).then_some(paths)
                }
            };
            if let Some(paths) = paths {
                return PickerResult::Finished(Some(Selection {
                    paths,
                    overwrite_confirmed: false,
                }));
            }
        }
        PickerResult::Pending
    }
}

impl Drop for Picker {
    fn drop(&mut self) {
        self.cancel_probe();
    }
}


