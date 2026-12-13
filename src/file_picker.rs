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
    pub hidden: bool,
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
    Places {
        send: mpsc::Sender<Vec<PlaceEntry>>,
    },
    CreateDir {
        path: PathBuf,
        send: mpsc::Sender<std::io::Result<PathBuf>>,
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
                                crate::ui_widgets::wake_ui();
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
                                crate::ui_widgets::wake_ui();
                            }
                        }
                        PoolJob::Places { send } => {
                            let _ = send.send(build_places());
                            crate::ui_widgets::wake_ui();
                        }
                        PoolJob::CreateDir { path, send } => {
                            let res = std::fs::create_dir(&path).map(|()| path);
                            let _ = send.send(res);
                            crate::ui_widgets::wake_ui();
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
        let name = item.file_name();
        let hidden = entry_is_hidden(&name, metadata.as_ref());
        entries.push(Entry {
            name,
            path: item.path(),
            directory,
            symlink,
            hidden,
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
            hidden: false,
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SortColumn {
    Name,
    Modified,
    Size,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PlaceGroup {
    Quick,
    Drive,
}

#[derive(Clone)]
pub(crate) struct PlaceEntry {
    pub group: PlaceGroup,
    pub icon: crate::ui_widgets::Icon,
    pub label_key: Option<&'static str>,
    pub custom_label: Option<String>,
    pub path: PathBuf,
}

pub(crate) fn request_places() -> Option<mpsc::Receiver<Vec<PlaceEntry>>> {
    let (send, recv) = mpsc::channel();
    submit(PoolJob::Places { send }).ok()?;
    Some(recv)
}

pub(crate) fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let mut ai = a.chars().peekable();
    let mut bi = b.chars().peekable();
    loop {
        match (ai.peek().copied(), bi.peek().copied()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(ac), Some(bc)) if ac.is_ascii_digit() && bc.is_ascii_digit() => {
                let mut a_digits = String::new();
                while let Some(&c) = ai.peek() {
                    if c.is_ascii_digit() {
                        a_digits.push(c);
                        ai.next();
                    } else {
                        break;
                    }
                }
                let mut b_digits = String::new();
                while let Some(&c) = bi.peek() {
                    if c.is_ascii_digit() {
                        b_digits.push(c);
                        bi.next();
                    } else {
                        break;
                    }
                }
                let a_trim = a_digits.trim_start_matches('0');
                let b_trim = b_digits.trim_start_matches('0');
                let ord = a_trim
                    .len()
                    .cmp(&b_trim.len())
                    .then_with(|| a_trim.cmp(b_trim))
                    .then_with(|| a_digits.len().cmp(&b_digits.len()));
                if ord != std::cmp::Ordering::Equal {
                    return ord;
                }
            }
            (Some(ac), Some(bc)) => {
                ai.next();
                bi.next();
                let ord = ac
                    .to_lowercase()
                    .cmp(bc.to_lowercase())
                    .then_with(|| ac.cmp(&bc));
                if ord != std::cmp::Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

fn entry_is_hidden(name: &std::ffi::OsStr, metadata: Option<&std::fs::Metadata>) -> bool {
    if name.to_string_lossy().starts_with('.') {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
        if let Some(meta) = metadata {
            return (meta.file_attributes() & FILE_ATTRIBUTE_HIDDEN) != 0;
        }
    }
    #[cfg(not(windows))]
    let _ = metadata;
    false
}

pub(crate) fn is_hidden_entry(entry: &Entry) -> bool {
    if entry.path.parent().is_none() {
        return false;
    }
    entry.hidden
}

fn format_file_size(value: u64) -> String {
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

fn format_modified_time(time: Option<std::time::SystemTime>) -> String {
    let Some(time) = time else {
        return String::new();
    };
    let dt: chrono::DateTime<chrono::Local> = time.into();
    dt.format("%d.%m.%Y %H:%M").to_string()
}

pub(crate) fn normalize_user_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    let unquoted = trimmed
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
        .unwrap_or(trimmed)
        .trim();
    if unquoted == "~" || unquoted.starts_with("~/") || unquoted.starts_with("~\\") {
        if let Some(base) = directories::BaseDirs::new() {
            let rest = unquoted.trim_start_matches('~').trim_start_matches(['/', '\\']);
            return if rest.is_empty() {
                base.home_dir().to_path_buf()
            } else {
                base.home_dir().join(rest)
            };
        }
    }
    #[cfg(windows)]
    {
        let bytes = unquoted.as_bytes();
        if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            return PathBuf::from(format!("{unquoted}\\"));
        }
    }
    PathBuf::from(unquoted)
}

pub(crate) fn path_breadcrumbs(directory: &std::path::Path) -> Vec<(String, PathBuf)> {
    use std::path::Component;
    let mut crumbs: Vec<(String, PathBuf)> = Vec::new();
    let mut accum = PathBuf::new();
    let mut has_root = false;
    for component in directory.components() {
        match component {
            Component::Prefix(prefix) => {
                accum.push(prefix.as_os_str());
            }
            Component::RootDir => {
                accum.push(component.as_os_str());
                has_root = true;
                let label = accum.to_string_lossy().into_owned();
                crumbs.push((label, accum.clone()));
            }
            Component::Normal(part) => {
                accum.push(part);
                crumbs.push((part.to_string_lossy().into_owned(), accum.clone()));
            }
            Component::ParentDir => {
                let min_len = usize::from(has_root);
                if crumbs.len() > min_len {
                    crumbs.pop();
                    accum = crumbs
                        .last()
                        .map(|(_, path)| path.clone())
                        .unwrap_or_default();
                }
            }
            Component::CurDir => {}
        }
    }
    crumbs
}

fn build_places() -> Vec<PlaceEntry> {
    let mut places = Vec::new();
    if let Some(user_dirs) = directories::UserDirs::new() {
        let home = user_dirs.home_dir().to_path_buf();
        if home.is_dir() {
            places.push(PlaceEntry {
                group: PlaceGroup::Quick,
                icon: crate::ui_widgets::Icon::Folder,
                label_key: Some("msg.904fc2f84d2715e4"),
                custom_label: None,
                path: home,
            });
        }
        for (dir, key) in [
            (user_dirs.desktop_dir(), "msg.035188e745307999"),
            (user_dirs.document_dir(), "msg.dc9694fc6c531900"),
            (user_dirs.download_dir(), "msg.737a6aa27442fe46"),
        ] {
            if let Some(path) = dir {
                if path.is_dir() {
                    places.push(PlaceEntry {
                        group: PlaceGroup::Quick,
                        icon: crate::ui_widgets::Icon::Folder,
                        label_key: Some(key),
                        custom_label: None,
                        path: path.to_path_buf(),
                    });
                }
            }
        }
    }
    #[cfg(windows)]
    {
        places.push(PlaceEntry {
            group: PlaceGroup::Drive,
            icon: crate::ui_widgets::Icon::Drive,
            label_key: Some("msg.24355708a2cc8baa"),
            custom_label: None,
            path: PathBuf::new(),
        });
        let dummy = AtomicU64::new(0);
        if let Ok(drives) = read_drives(&dummy, 0) {
            for drive in drives {
                places.push(PlaceEntry {
                    group: PlaceGroup::Drive,
                    icon: crate::ui_widgets::Icon::Drive,
                    label_key: None,
                    custom_label: Some(drive.name.to_string_lossy().into_owned()),
                    path: drive.path,
                });
            }
        }
    }
    #[cfg(not(windows))]
    {
        places.push(PlaceEntry {
            group: PlaceGroup::Drive,
            icon: crate::ui_widgets::Icon::Drive,
            label_key: Some("msg.72b3a8e7f9ee4692"),
            custom_label: None,
            path: PathBuf::from("/"),
        });
        let mut mount_roots = vec![PathBuf::from("/mnt"), PathBuf::from("/media")];
        if let Ok(user) = std::env::var("USER") {
            mount_roots.push(PathBuf::from("/run/media").join(user));
        }
        for root in mount_roots {
            if let Ok(read) = std::fs::read_dir(&root) {
                for item in read.flatten().take(12) {
                    let path = item.path();
                    if path.is_dir() {
                        places.push(PlaceEntry {
                            group: PlaceGroup::Drive,
                            icon: crate::ui_widgets::Icon::Drive,
                            label_key: None,
                            custom_label: Some(item.file_name().to_string_lossy().into_owned()),
                            path,
                        });
                    }
                }
            }
        }
    }
    places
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
    back_history: Vec<PathBuf>,
    forward_history: Vec<PathBuf>,
    sort_column: SortColumn,
    sort_desc: bool,
    search: String,
    show_hidden: bool,
    places: Vec<PlaceEntry>,
    places_rx: Option<mpsc::Receiver<Vec<PlaceEntry>>>,
    creating_folder: bool,
    new_folder_name: String,
    new_folder_focus: bool,
    new_folder_error: Option<String>,
    mkdir_rx: Option<mpsc::Receiver<std::io::Result<PathBuf>>>,
    initial_focus_done: bool,
    scroll_to_selected: bool,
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
        let list_focus = request.mode != Mode::SaveFile;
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
            list_focus,
            row_ids: Vec::new(),
            save_probe: None,
            save_error: None,
            replace_path: None,
            back_history: Vec::new(),
            forward_history: Vec::new(),
            sort_column: SortColumn::Name,
            sort_desc: false,
            search: String::new(),
            show_hidden: true,
            places: Vec::new(),
            places_rx: request_places(),
            creating_folder: false,
            new_folder_name: String::new(),
            new_folder_focus: false,
            new_folder_error: None,
            mkdir_rx: None,
            initial_focus_done: false,
            scroll_to_selected: false,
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
        self.navigate_with_history(directory, true);
    }

    fn navigate_with_history(&mut self, directory: PathBuf, record_history: bool) -> bool {
        self.initial_fallback = None;
        self.cancel_probe();
        if let Some(generation) = self.worker.request(directory.clone()) {
            if record_history && directory != self.directory {
                self.back_history.push(self.directory.clone());
                if self.back_history.len() > 64 {
                    self.back_history.remove(0);
                }
                self.forward_history.clear();
            }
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
            self.search.clear();
            self.creating_folder = false;
            self.new_folder_name.clear();
            self.new_folder_error = None;
            self.mkdir_rx = None;
            true
        } else {
            self.loading = false;
            self.error = Some(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "picker worker queue full",
            ));
            false
        }
    }

    fn go_back(&mut self) {
        if let Some(prev) = self.back_history.last().cloned() {
            let current = self.directory.clone();
            if self.navigate_with_history(prev, false) {
                self.back_history.pop();
                self.forward_history.push(current);
            }
        }
    }

    fn go_forward(&mut self) {
        if let Some(next) = self.forward_history.last().cloned() {
            let current = self.directory.clone();
            if self.navigate_with_history(next, false) {
                self.forward_history.pop();
                self.back_history.push(current);
            }
        }
    }

    fn poll_async_tasks(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.places_rx {
            match rx.try_recv() {
                Ok(places) => {
                    self.places = places;
                    self.places_rx = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.places_rx = None;
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(50));
                }
            }
        }
        let mkdir_done = self.mkdir_rx.as_ref().and_then(|rx| match rx.try_recv() {
            Ok(res) => Some(res),
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "picker worker unavailable",
            ))),
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
                None
            }
        });
        if let Some(res) = mkdir_done {
            self.mkdir_rx = None;
            match res {
                Ok(new_path) => {
                    self.creating_folder = false;
                    self.new_folder_name.clear();
                    self.new_folder_error = None;
                    self.navigate(new_path);
                }
                Err(err) => {
                    self.new_folder_error = Some(crate::tr_format!(
                        "msg.77ef8a783068ad89",
                        error = err
                    ));
                }
            }
        }
    }

    fn sort_entries(&mut self) {
        let column = self.sort_column;
        let desc = self.sort_desc;
        self.entries.sort_by(|a, b| {
            let dir_ord = b.directory.cmp(&a.directory);
            if dir_ord != std::cmp::Ordering::Equal {
                return dir_ord;
            }
            let primary = match column {
                SortColumn::Name => natural_cmp(&a.name.to_string_lossy(), &b.name.to_string_lossy()),
                SortColumn::Modified => a.modified.cmp(&b.modified),
                SortColumn::Size => a.size.cmp(&b.size),
            };
            let ordered = if desc { primary.reverse() } else { primary };
            ordered.then_with(|| natural_cmp(&a.name.to_string_lossy(), &b.name.to_string_lossy()))
        });
    }

    fn visible(&self, entry: &Entry) -> bool {
        if !self.show_hidden && is_hidden_entry(entry) {
            return false;
        }
        let query = self.search.trim().to_lowercase();
        if !query.is_empty() && !entry.name.to_string_lossy().to_lowercase().contains(&query) {
            return false;
        }
        if entry.directory {
            return true;
        }
        if self.request.mode == Mode::Folder {
            return false;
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
        self.poll_async_tasks(ctx);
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
                        self.sort_entries();
                    }
                    Err(error) => match self.initial_fallback.take() {
                        Some(directory) => {
                            self.navigate_with_history(directory, false);
                        }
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
        let mut go_back = false;
        let mut go_forward = false;
        let mut do_refresh = false;
        let window = crate::ui_dialogs::Window::new(title)
            .id(self.request.id)
            .owner(self.request.owner)
            .body_scroll(false)
            .open(&mut open)
            .modal(true);
        let window = if self.options.compact {
            window.default_width(680.0)
        } else {
            window.default_size([700.0, 500.0])
        };
        let root_viewport = ctx.viewport_id();
        let dialog_viewport = egui::ViewportId::from_hash_of(("codebase-dialog", self.request.id));
        if self.creating_folder {
            ctx.data_mut(|data| {
                data.insert_temp(egui::Id::new(("suppress-escape-close", root_viewport)), true);
                data.insert_temp(
                    egui::Id::new(("suppress-escape-close", dialog_viewport)),
                    true,
                );
            });
        }
        window.show(ctx, |ui| {
            let mut address_focused = false;
            let mut search_focused = false;
            let mut new_folder_focused = false;
            let mut open_path_clicked = false;
            let mut focus_address = false;
            let mut focus_search = false;
            let previous_filter = self.filter;

            if self.replace_path.is_none() {
                ui.input_mut(|i| {
                    if i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowLeft) {
                        go_back = true;
                    }
                    if i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowRight) {
                        go_forward = true;
                    }
                    if i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowUp) {
                        if let Some(parent) = self.directory.parent() {
                            target = Some(parent.to_path_buf());
                        }
                    }
                    if i.consume_key(egui::Modifiers::NONE, egui::Key::F5) {
                        do_refresh = true;
                    }
                    if i.consume_key(egui::Modifiers::COMMAND, egui::Key::L)
                        || i.consume_key(egui::Modifiers::ALT, egui::Key::D)
                    {
                        focus_address = true;
                    }
                    if i.consume_key(egui::Modifiers::COMMAND, egui::Key::F) {
                        focus_search = true;
                    }
                    if i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::N)
                        && !self.loading
                        && self.directory.is_absolute()
                    {
                        self.creating_folder = true;
                        self.new_folder_name.clear();
                        self.new_folder_focus = true;
                        self.new_folder_error = None;
                    }
                });
            }

            let address_id = self.request.id.with("address-input");
            let search_id = self.request.id.with("search-input");
            let filename_id = self.request.id.with("filename-input");
            let new_folder_id = self.request.id.with("new-folder-input");
            let list_focus_id = self.request.id.with("entries-list-focus");
            let mut filename_focused = ui.memory(|m| m.has_focus(filename_id));
            if ui.memory(|m| m.has_focus(list_focus_id)) {
                self.list_focus = true;
            }
            let mut inline_search = false;

            ui.horizontal_wrapped(|ui| {
                use crate::ui_widgets::{sized_icon_button, Icon};
                let btn_size = 28.0_f32;
                if sized_icon_button(
                    ui,
                    Icon::ArrowLeft,
                    crate::i18n::text("msg.1a9fb1f3cf8e189a"),
                    false,
                    !self.back_history.is_empty(),
                    btn_size,
                    0.0,
                )
                .clicked()
                {
                    go_back = true;
                }
                if sized_icon_button(
                    ui,
                    Icon::ArrowRight,
                    crate::i18n::text("msg.fe23379de9dc0d92"),
                    false,
                    !self.forward_history.is_empty(),
                    btn_size,
                    0.0,
                )
                .clicked()
                {
                    go_forward = true;
                }
                let parent = self.directory.parent();
                if sized_icon_button(
                    ui,
                    Icon::Up,
                    crate::i18n::text("msg.1478970270d1cf47"),
                    false,
                    parent.is_some(),
                    btn_size,
                    0.0,
                )
                .clicked()
                {
                    target = parent.map(std::path::Path::to_path_buf);
                }
                if sized_icon_button(
                    ui,
                    Icon::Refresh,
                    crate::i18n::text("msg.603e460bf59cac0f"),
                    false,
                    !self.loading,
                    btn_size,
                    0.0,
                )
                .clicked()
                {
                    do_refresh = true;
                }
                if sized_icon_button(
                    ui,
                    Icon::NewFolder,
                    crate::i18n::text("msg.fcead30f269d035a"),
                    self.creating_folder,
                    !self.loading && self.directory.is_absolute(),
                    btn_size,
                    0.0,
                )
                .clicked()
                {
                    self.creating_folder = !self.creating_folder;
                    self.new_folder_name.clear();
                    self.new_folder_focus = self.creating_folder;
                    self.new_folder_error = None;
                }
                if sized_icon_button(
                    ui,
                    Icon::Eye,
                    crate::i18n::text("msg.e0536c5fbd214ca1"),
                    self.show_hidden,
                    true,
                    btn_size,
                    0.0,
                )
                .clicked()
                {
                    self.show_hidden = !self.show_hidden;
                    self.selected.clear();
                    self.selection_anchor = None;
                }
                let open_path = sized_icon_button(
                    ui,
                    Icon::Folder,
                    crate::i18n::text("msg.d9afd66b2bd69784"),
                    false,
                    true,
                    btn_size,
                    0.0,
                );
                open_path_clicked = open_path.clicked();
                

                let remaining = ui.available_width();
                if remaining >= 140.0 {
                    inline_search = true;
                    let search_w = remaining.min(200.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if !self.search.is_empty()
                            && ui
                                .push_id(search_id.with("clear"), |ui| {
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
                            self.search.clear();
                        }
                        let search_resp = ui.add(
                            egui::TextEdit::singleline(&mut self.search)
                                .id(search_id)
                                .desired_width((search_w - 30.0).max(70.0))
                                .hint_text(crate::i18n::text("msg.180f58ab975323f9")),
                        );
                        if focus_search {
                            search_resp.request_focus();
                        }
                        search_focused = search_resp.has_focus();
                        if search_focused {
                            self.list_focus = false;
                        }
                    });
                }
            });
            if !inline_search {
                ui.horizontal(|ui| {
                    let search_w = ui.available_width();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if !self.search.is_empty()
                            && ui
                                .push_id(search_id.with("clear"), |ui| {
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
                            self.search.clear();
                        }
                        let search_resp = ui.add(
                            egui::TextEdit::singleline(&mut self.search)
                                .id(search_id)
                                .desired_width((search_w - 30.0).max(60.0))
                                .hint_text(crate::i18n::text("msg.180f58ab975323f9")),
                        );
                        if focus_search {
                            search_resp.request_focus();
                        }
                        search_focused = search_resp.has_focus();
                        if search_focused {
                            self.list_focus = false;
                        }
                    });
                });
            }

            let crumbs = path_breadcrumbs(&self.directory);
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
                        } else if ui
                            .add(egui::Button::new(egui::RichText::new(segment).small()).frame(false))
                            .clicked()
                        {
                            target = Some(path.clone());
                        }
                    }
                });
            }

            ui.horizontal(|ui| {
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.1fb883143c35e685"));
                let margin = egui::Margin::symmetric(4.0, 2.0);
                let edit_width = (ui.available_width() - margin.sum().x).max(24.0);
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.address_edit)
                        .id(address_id)
                        .margin(margin)
                        .desired_width(edit_width)
                        .hint_text(crate::i18n::text("msg.13b29d73a2f998dd")),
                );
                if focus_address {
                    response.request_focus();
                }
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
                        normalize_user_path(&self.address_edit)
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

            if self.creating_folder {
                let mut submit_mkdir = false;
                let mut cancel_mkdir = false;
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    let create_label = crate::i18n::text("msg.dc0de6b1dc5cf3af");
                    let cancel_label = crate::i18n::text("msg.8fbe9b75cbdfbfa6");
                    let btn_font = egui::TextStyle::Button.resolve(ui.style());
                    let pad_x = ui.spacing().button_padding.x * 2.0 + ui.spacing().item_spacing.x;
                    let buttons_w = ui.fonts(|f| {
                        f.layout_no_wrap(
                            create_label.to_owned(),
                            btn_font.clone(),
                            egui::Color32::WHITE,
                        )
                        .size()
                        .x
                            + f.layout_no_wrap(
                                cancel_label.to_owned(),
                                btn_font,
                                egui::Color32::WHITE,
                            )
                            .size()
                            .x
                    }) + pad_x * 2.0
                        + 12.0;
                    let mut inline_btns = false;
                    ui.horizontal(|ui| {
                        crate::ui_widgets::field_label(ui, crate::i18n::text("msg.fcead30f269d035a"));
                        let avail = ui.available_width();
                        inline_btns = avail >= buttons_w + 90.0;
                        let input_w = if inline_btns {
                            (avail - buttons_w).max(80.0)
                        } else {
                            avail.max(60.0)
                        };
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.new_folder_name)
                                .id(new_folder_id)
                                .desired_width(input_w)
                                .hint_text(crate::i18n::text("msg.4a2311725e68ff8a")),
                        );
                        if std::mem::take(&mut self.new_folder_focus) {
                            resp.request_focus();
                        }
                        new_folder_focused = resp.has_focus() || resp.lost_focus();
                        if new_folder_focused {
                            self.list_focus = false;
                            if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
                                submit_mkdir = true;
                            }
                        }
                        if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                            cancel_mkdir = true;
                        }
                        if inline_btns {
                            if crate::ui_widgets::primary_enabled(
                                ui,
                                create_label,
                                !self.new_folder_name.trim().is_empty() && self.mkdir_rx.is_none(),
                            )
                            .clicked()
                            {
                                submit_mkdir = true;
                            }
                            if ui.button(cancel_label).clicked() {
                                cancel_mkdir = true;
                            }
                        }
                    });
                    if !inline_btns {
                        ui.horizontal_wrapped(|ui| {
                            if crate::ui_widgets::primary_enabled(
                                ui,
                                create_label,
                                !self.new_folder_name.trim().is_empty() && self.mkdir_rx.is_none(),
                            )
                            .clicked()
                            {
                                submit_mkdir = true;
                            }
                            if ui.button(cancel_label).clicked() {
                                cancel_mkdir = true;
                            }
                        });
                    }
                    if let Some(err) = &self.new_folder_error {
                        ui.colored_label(ui.visuals().error_fg_color, err);
                    }
                });
                if cancel_mkdir {
                    self.creating_folder = false;
                    self.new_folder_name.clear();
                    self.new_folder_error = None;
                    self.mkdir_rx = None;
                } else if submit_mkdir && self.mkdir_rx.is_none() {
                    let trimmed = self.new_folder_name.trim();
                    let mut comps = std::path::Path::new(trimmed).components();
                    let valid = matches!(comps.next(), Some(std::path::Component::Normal(_)))
                        && comps.next().is_none()
                        && !trimmed.is_empty();
                    if !valid {
                        self.new_folder_error =
                            Some(crate::i18n::text("msg.26458df8786df00b").to_owned());
                    } else {
                        let new_path = self.directory.join(trimmed);
                        let (send, recv) = mpsc::channel();
                        match submit(PoolJob::CreateDir { path: new_path, send }) {
                            Ok(()) => {
                                self.new_folder_error = None;
                                self.mkdir_rx = Some(recv);
                            }
                            Err(err) => {
                                self.new_folder_error = Some(crate::tr_format!(
                                    "msg.77ef8a783068ad89",
                                    error = err
                                ));
                            }
                        }
                    }
                }
            }

            let err_color = ui.visuals().error_fg_color;
            if self.address_invalid {
                ui.colored_label(err_color, crate::i18n::text("msg.bec31da298ee90a7"));
            }
            if self.loading {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(crate::i18n::text("msg.d8ad91daaf6110cc"));
                });
            }
            if let Some(error) = &self.error {
                if error.kind() == std::io::ErrorKind::InvalidData {
                    ui.colored_label(err_color, crate::i18n::text("msg.071c718791697063"));
                } else if error.kind() == std::io::ErrorKind::WouldBlock {
                    ui.colored_label(err_color, crate::i18n::text("msg.254ae6e21e76337a"));
                } else {
                    ui.colored_label(
                        err_color,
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
            if !self.loading {
                self.selected.retain(|idx| shown.binary_search(idx).is_ok());
                if self
                    .selection_anchor
                    .is_some_and(|anchor| shown.binary_search(&anchor).is_err())
                {
                    self.selection_anchor = self.selected.last().copied();
                }
            }

            let any_text_focused =
                address_focused || search_focused || new_folder_focused || filename_focused;
            if any_text_focused {
                self.list_focus = false;
            }
            if self.list_focus && !any_text_focused && !self.loading {
                let (up, down, home, end, page_up, page_down, enter, backspace, shift, select_all) =
                    ui.input(|i| {
                        (
                            i.key_pressed(egui::Key::ArrowUp),
                            i.key_pressed(egui::Key::ArrowDown),
                            i.key_pressed(egui::Key::Home),
                            i.key_pressed(egui::Key::End),
                            i.key_pressed(egui::Key::PageUp),
                            i.key_pressed(egui::Key::PageDown),
                            i.key_pressed(egui::Key::Enter),
                            i.key_pressed(egui::Key::Backspace),
                            i.modifiers.shift,
                            (i.modifiers.command || i.modifiers.ctrl)
                                && i.key_pressed(egui::Key::A),
                        )
                    });
                if backspace {
                    if let Some(parent) = self.directory.parent() {
                        target = Some(parent.to_path_buf());
                    }
                } else if select_all && self.request.mode == Mode::OpenFiles && !shown.is_empty() {
                    self.selected = shown
                        .iter()
                        .copied()
                        .filter(|&i| !self.entries[i].directory)
                        .collect();
                } else if !shown.is_empty() && (up || down || home || end || page_up || page_down) {
                    let previous = self
                        .selected
                        .last()
                        .and_then(|value| shown.iter().position(|item| item == value));
                    let next = if home {
                        0
                    } else if end {
                        shown.len() - 1
                    } else if page_up {
                        previous.unwrap_or(0).saturating_sub(10)
                    } else if page_down {
                        previous
                            .map_or(0, |i| i.saturating_add(10))
                            .min(shown.len() - 1)
                    } else if up {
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
                        if self.request.mode == Mode::SaveFile && !self.entries[shown[next]].directory
                        {
                            self.cancel_probe();
                            self.replace_path = None;
                            self.save_error = None;
                            self.filename = self.entries[shown[next]].name.clone();
                            self.filename_edit = self.filename.to_string_lossy().into_owned();
                        }
                    }
                    self.scroll_to_selected = true;
                }
                if enter && !shown.is_empty() {
                    if let Some(entry) = self.selected.first().and_then(|&i| self.entries.get(i)) {
                        if entry.directory {
                            target = Some(entry.path.clone());
                        } else if matches!(self.request.mode, Mode::OpenFile | Mode::OpenFiles) {
                            accept = true;
                        }
                    }
                }
            }

            let has_filter_row = !self.request.filters.is_empty();
            let mut footer_reserve = if self.options.compact { 56.0_f32 } else { 78.0_f32 };
            if self.request.mode == Mode::SaveFile {
                footer_reserve += 36.0;
                if !self.filename.is_empty() && self.save_path().is_none() {
                    footer_reserve += 22.0;
                }
            } else if has_filter_row {
                footer_reserve += 32.0;
            }
            if self.save_probe.is_some() {
                footer_reserve += 24.0;
            }
            if self.save_error.is_some() {
                footer_reserve += 24.0;
            }
            let body_height = if self.options.compact {
                let desired = (shown.len().max(1) as f32 * 24.0) + 46.0;
                desired
                    .min((ui.available_height() - footer_reserve).max(72.0))
                    .clamp(72.0, 260.0)
            } else {
                (ui.available_height() - footer_reserve).max(96.0)
            };

            self.row_ids.clear();
            let show_sidebar =
                !self.options.compact && !self.places.is_empty() && ui.available_width() >= 520.0;
            let total_w = ui.available_width();
            let sidebar_w = if show_sidebar {
                (total_w * 0.23).clamp(146.0, 190.0)
            } else {
                0.0
            };
            let list_outer_w = if show_sidebar {
                (total_w - sidebar_w - 8.0).max(200.0)
            } else {
                total_w
            };

            ui.horizontal_top(|ui| {
                if show_sidebar {
                    egui::Frame::none()
                        .fill(ui.visuals().faint_bg_color)
                        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                        .rounding(4.0)
                        .inner_margin(egui::Margin::same(6.0))
                        .show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.set_width((sidebar_w - 12.0).max(80.0));
                                ui.set_height((body_height - 12.0).max(60.0));
                                egui::ScrollArea::vertical()
                                    .id_salt(self.request.id.with("places"))
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        let mut shown_quick_header = false;
                                        let mut shown_drive_header = false;
                                        for place in &self.places {
                                            match place.group {
                                                PlaceGroup::Quick if !shown_quick_header => {
                                                    shown_quick_header = true;
                                                    ui.label(
                                                        egui::RichText::new(crate::i18n::text(
                                                            "msg.f7c5138921a6c036",
                                                        ))
                                                        .weak()
                                                        .small(),
                                                    );
                                                }
                                                PlaceGroup::Drive if !shown_drive_header => {
                                                    if shown_quick_header {
                                                        ui.add_space(4.0);
                                                        ui.separator();
                                                        ui.add_space(2.0);
                                                    }
                                                    shown_drive_header = true;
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
                                            let active = self.directory == place.path;
                                            if crate::ui_widgets::icon_label(
                                                ui,
                                                place.icon,
                                                label,
                                                active,
                                            )
                                            .clicked()
                                            {
                                                target = Some(place.path.clone());
                                            }
                                        }
                                    });
                            });
                        });
                }

                let mut sort_clicked = None;
                let list_frame = egui::Frame::none()
                    .fill(ui.visuals().extreme_bg_color)
                    .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                    .rounding(4.0)
                    .inner_margin(egui::Margin::same(4.0))
                    .show(ui, |ui| {
                        ui.vertical(|ui| {
                        let inner_w = (list_outer_w - 10.0).max(120.0);
                        ui.set_width(inner_w);
                        let show_size_col = inner_w >= 280.0;
                        let show_date_col = inner_w >= 410.0;
                        let size_col_w = if show_size_col { 78.0 } else { 0.0 };
                        let date_col_w = if show_date_col { 116.0 } else { 0.0 };
                        let name_col_w = (inner_w
                            - size_col_w
                            - date_col_w
                            - if show_size_col { 8.0 } else { 0.0 }
                            - if show_date_col { 8.0 } else { 0.0 }
                            - 14.0)
                            .max(90.0);

                        let header_label = |col: SortColumn, key: &'static str| -> String {
                            let base = crate::i18n::text(key);
                            if self.sort_column == col {
                                format!("{base} {}", if self.sort_desc { "▼" } else { "▲" })
                            } else {
                                base.to_owned()
                            }
                        };

                        let mut paint_sort_header = |ui: &mut egui::Ui,
                                                     width: f32,
                                                     col: SortColumn,
                                                     key: &'static str,
                                                     align: egui::Align2| {
                            let (rect, resp) = ui.allocate_exact_size(
                                egui::vec2(width, 22.0),
                                egui::Sense {
                                    click: true,
                                    drag: false,
                                    focusable: false,
                                },
                            );
                            if resp.hovered() {
                                ui.painter().rect_filled(
                                    rect,
                                    3.0,
                                    ui.visuals().widgets.hovered.weak_bg_fill,
                                );
                            }
                            let text_x = match align {
                                egui::Align2::RIGHT_CENTER => rect.right() - 6.0,
                                _ => rect.left() + 4.0,
                            };
                            let color = if self.sort_column == col {
                                ui.visuals().strong_text_color()
                            } else {
                                ui.visuals().weak_text_color()
                            };
                            ui.painter().with_clip_rect(rect).text(
                                egui::pos2(text_x, rect.center().y),
                                align,
                                header_label(col, key),
                                egui::TextStyle::Small.resolve(ui.style()),
                                color,
                            );
                            if resp.clicked() {
                                sort_clicked = Some(col);
                            }
                        };

                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            paint_sort_header(
                                ui,
                                name_col_w,
                                SortColumn::Name,
                                "msg.1da7e9372e2f45a2",
                                egui::Align2::LEFT_CENTER,
                            );
                            if show_date_col {
                                paint_sort_header(
                                    ui,
                                    date_col_w,
                                    SortColumn::Modified,
                                    "msg.4a215c69782c8292",
                                    egui::Align2::LEFT_CENTER,
                                );
                            }
                            if show_size_col {
                                paint_sort_header(
                                    ui,
                                    size_col_w,
                                    SortColumn::Size,
                                    "msg.572095d4a787920a",
                                    egui::Align2::RIGHT_CENTER,
                                );
                            }
                        });
                        ui.separator();

                        let scroll_h = (body_height - 46.0).max(48.0);
                        if !self.loading && self.error.is_none() && shown.is_empty() {
                            ui.add_space(8.0);
                            ui.label(
                                egui::RichText::new(crate::i18n::text("msg.ca53ecf72e52223a"))
                                    .weak(),
                            );
                        } else {
                            let row_h = 24.0_f32;
                            let want_scroll = std::mem::take(&mut self.scroll_to_selected);
                            let selected_last = self.selected.last().copied();
                            let selected_pos = selected_last
                                .and_then(|idx| shown.iter().position(|&item| item == idx));
                            let mut scroll = egui::ScrollArea::vertical()
                                .id_salt(self.request.id.with("entries-scroll"))
                                .auto_shrink([false, self.options.compact]);
                            scroll = if self.options.compact {
                                scroll.max_height(scroll_h)
                            } else {
                                scroll.max_height(scroll_h).min_scrolled_height(scroll_h)
                            };
                            scroll.show_rows(ui, row_h, shown.len(), |ui, range| {
                                if want_scroll {
                                    if let Some(target_pos) = selected_pos {
                                        if !range.contains(&target_pos) {
                                            let row_step = row_h + ui.spacing().item_spacing.y;
                                            let origin_y = ui.cursor().top()
                                                - (range.start as f32 * row_step);
                                            let target_rect = egui::Rect::from_min_size(
                                                egui::pos2(
                                                    ui.cursor().left(),
                                                    origin_y + target_pos as f32 * row_step,
                                                ),
                                                egui::vec2(ui.available_width().max(1.0), row_h),
                                            );
                                            ui.scroll_to_rect(
                                                target_rect,
                                                Some(egui::Align::Center),
                                            );
                                        }
                                    }
                                }
                                for pos in range {
                                    let index = shown[pos];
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
                                    let is_selected = self.selected.contains(&index);
                                    let row_w = ui.available_width().max(inner_w - 8.0);
                                    let (row_rect, response) = ui.allocate_exact_size(
                                        egui::vec2(row_w, row_h),
                                        egui::Sense {
                                            click: true,
                                            drag: false,
                                            focusable: false,
                                        },
                                    );
                                    self.row_ids.push(response.id);
                                    if want_scroll && selected_last == Some(index) {
                                        response.scroll_to_me(Some(egui::Align::Center));
                                    }
                                    if ui.is_rect_visible(row_rect) {
                                        let visuals =
                                            ui.style().interact_selectable(&response, is_selected);
                                        if is_selected {
                                            ui.painter().rect_filled(
                                                row_rect,
                                                3.0,
                                                ui.visuals().selection.bg_fill,
                                            );
                                        } else if response.hovered() {
                                            ui.painter().rect_filled(
                                                row_rect,
                                                3.0,
                                                visuals.bg_fill,
                                            );
                                        } else if pos % 2 == 1 {
                                            ui.painter().rect_filled(
                                                row_rect,
                                                2.0,
                                                ui.visuals().faint_bg_color,
                                            );
                                        }
                                        let icon_rect = egui::Rect::from_center_size(
                                            egui::pos2(row_rect.left() + 12.0, row_rect.center().y),
                                            egui::Vec2::splat(14.0),
                                        );
                                        crate::ui_widgets::paint_icon(
                                            ui,
                                            icon_rect,
                                            icon,
                                            visuals.fg_stroke,
                                        );
                                        let text_color = if is_selected {
                                            ui.visuals().selection.stroke.color
                                        } else {
                                            visuals.text_color()
                                        };
                                        let name_left = row_rect.left() + 24.0;
                                        let name_clip = egui::Rect::from_min_max(
                                            egui::pos2(name_left, row_rect.top()),
                                            egui::pos2(
                                                (row_rect.left() + name_col_w).min(row_rect.right()),
                                                row_rect.bottom(),
                                            ),
                                        );
                                        let font = egui::TextStyle::Body.resolve(ui.style());
                                        let small_font = egui::TextStyle::Small.resolve(ui.style());
                                        ui.painter().with_clip_rect(name_clip).text(
                                            egui::pos2(name_left, row_rect.center().y),
                                            egui::Align2::LEFT_CENTER,
                                            name.as_ref(),
                                            font,
                                            text_color,
                                        );
                                        if show_date_col {
                                            let date_x = row_rect.left() + name_col_w + 6.0;
                                            let date_clip = egui::Rect::from_min_max(
                                                egui::pos2(date_x, row_rect.top()),
                                                egui::pos2(
                                                    (date_x + date_col_w - 4.0)
                                                        .min(row_rect.right()),
                                                    row_rect.bottom(),
                                                ),
                                            );
                                            let modified = format_modified_time(entry.modified);
                                            ui.painter().with_clip_rect(date_clip).text(
                                                egui::pos2(date_x, row_rect.center().y),
                                                egui::Align2::LEFT_CENTER,
                                                modified,
                                                small_font.clone(),
                                                ui.visuals().weak_text_color(),
                                            );
                                        }
                                        if show_size_col && !entry.directory {
                                            let size_right = row_rect.right() - 6.0;
                                            ui.painter().text(
                                                egui::pos2(size_right, row_rect.center().y),
                                                egui::Align2::RIGHT_CENTER,
                                                format_file_size(entry.size),
                                                small_font,
                                                ui.visuals().weak_text_color(),
                                            );
                                        }
                                    }
                                    if response.clicked() {
                                        self.list_focus = true;
                                        ui.memory_mut(|m| m.request_focus(list_focus_id));
                                        let (multi, shift) = ui.input(|i| {
                                            (
                                                i.modifiers.command || i.modifiers.ctrl,
                                                i.modifiers.shift,
                                            )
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
                                                for &item in
                                                    &shown[anchor.min(current)..=anchor.max(current)]
                                                {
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
                                            self.cancel_probe();
                                            self.replace_path = None;
                                            self.save_error = None;
                                            self.filename = entry.name.clone();
                                            self.filename_edit =
                                                self.filename.to_string_lossy().into_owned();
                                        }
                                    }
                                    if response.double_clicked() {
                                        if entry.directory {
                                            target = Some(entry.path.clone());
                                        } else if matches!(
                                            self.request.mode,
                                            Mode::OpenFile | Mode::OpenFiles
                                        ) {
                                            if !self.selected.contains(&index) {
                                                self.selected.clear();
                                                self.selected.push(index);
                                            }
                                            accept = true;
                                        } else if self.request.mode == Mode::SaveFile {
                                            self.filename = entry.name.clone();
                                            self.filename_edit =
                                                self.filename.to_string_lossy().into_owned();
                                            accept = true;
                                        }
                                    }
                                }
                            });
                        }
                        });
                    });
                let list_focus_resp = ui.interact(
                    list_frame.response.rect,
                    list_focus_id,
                    egui::Sense::focusable_noninteractive(),
                );
                if list_focus_resp.has_focus() {
                    self.list_focus = true;
                    ui.painter().rect_stroke(
                        list_frame.response.rect,
                        4.0,
                        ui.visuals().selection.stroke,
                    );
                }
                if let Some(col) = sort_clicked {
                    let selected_paths: Vec<PathBuf> = self
                        .selected
                        .iter()
                        .filter_map(|&i| self.entries.get(i).map(|e| e.path.clone()))
                        .collect();
                    let anchor_path = self
                        .selection_anchor
                        .and_then(|i| self.entries.get(i).map(|e| e.path.clone()));
                    if self.sort_column == col {
                        self.sort_desc = !self.sort_desc;
                    } else {
                        self.sort_column = col;
                        self.sort_desc = false;
                    }
                    self.sort_entries();
                    self.selected = self
                        .entries
                        .iter()
                        .enumerate()
                        .filter_map(|(i, e)| selected_paths.contains(&e.path).then_some(i))
                        .collect();
                    self.selection_anchor = anchor_path
                        .and_then(|path| self.entries.iter().position(|e| e.path == path));
                }
            });

            let filter_combo_id = self.request.id.with("filters");
            let render_filter_combo =
                |ui: &mut egui::Ui, filters: &[Filter], filter: &mut Option<usize>| {
                    if filters.is_empty() {
                        return;
                    }
                    let caption = (*filter)
                        .and_then(|i| filters.get(i))
                        .map(|f| crate::i18n::text(f.label))
                        .unwrap_or_else(|| crate::i18n::text("msg.e35a57c34371d722"));
                    egui::ComboBox::from_id_salt(filter_combo_id)
                        .selected_text(caption)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                filter,
                                None,
                                crate::i18n::text("msg.e35a57c34371d722"),
                            );
                            for (index, item) in filters.iter().enumerate() {
                                ui.selectable_value(
                                    filter,
                                    Some(index),
                                    crate::i18n::text(item.label),
                                );
                            }
                        })
                        .response
                        .on_hover_text(crate::i18n::text("msg.c63981580e667016"));
                };

            ui.add_space(4.0);
            if self.request.mode == Mode::SaveFile {
                let filter_caption = self
                    .filter
                    .and_then(|i| self.request.filters.get(i))
                    .map(|f| crate::i18n::text(f.label))
                    .unwrap_or_else(|| crate::i18n::text("msg.e35a57c34371d722"));
                let btn_font = egui::TextStyle::Button.resolve(ui.style());
                let combo_reserve = if has_filter_row {
                    (ui.fonts(|f| {
                        f.layout_no_wrap(
                            filter_caption.to_owned(),
                            btn_font,
                            egui::Color32::WHITE,
                        )
                        .size()
                        .x
                    }) + 48.0)
                        .max(120.0)
                } else {
                    0.0
                };
                let mut inline_filter = false;
                ui.horizontal(|ui| {
                    crate::ui_widgets::field_label(ui, crate::i18n::text("msg.186081f3ae9ca865"));
                    let avail = ui.available_width();
                    inline_filter = !has_filter_row || avail >= combo_reserve + 100.0;
                    let edit_w = if has_filter_row && inline_filter {
                        (avail - combo_reserve).max(80.0)
                    } else {
                        avail.max(60.0)
                    };
                    let response = ui.add(
                        egui::TextEdit::singleline(&mut self.filename_edit)
                            .id(filename_id)
                            .desired_width(edit_w),
                    );
                    if !self.initial_focus_done {
                        self.initial_focus_done = true;
                        response.request_focus();
                    }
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
                    if has_filter_row && inline_filter {
                        render_filter_combo(ui, &self.request.filters, &mut self.filter);
                    }
                });
                if has_filter_row && !inline_filter {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        render_filter_combo(ui, &self.request.filters, &mut self.filter);
                    });
                }
                if !self.filename.is_empty() && self.save_path().is_none() {
                    ui.colored_label(
                        err_color,
                        crate::i18n::text("msg.f6b2c30c44847f60"),
                    );
                }
            } else if has_filter_row {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    render_filter_combo(ui, &self.request.filters, &mut self.filter);
                });
            }

            if self.filter != previous_filter {
                self.selected.clear();
                self.selection_anchor = None;
                self.cancel_probe();
                self.replace_path = None;
                self.save_error = None;
            }

            if self.save_probe.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(crate::i18n::text("msg.1a3c03789cb7d386"));
                });
            }
            if let Some(error) = &self.save_error {
                if error.kind() == std::io::ErrorKind::AlreadyExists {
                    ui.colored_label(err_color, crate::i18n::text("msg.a45ee17f681f2c89"));
                } else if error.kind() == std::io::ErrorKind::IsADirectory {
                    ui.colored_label(err_color, crate::i18n::text("msg.3ce1cf3933e62c4a"));
                } else if error.kind() == std::io::ErrorKind::WouldBlock {
                    ui.colored_label(err_color, crate::i18n::text("msg.254ae6e21e76337a"));
                } else {
                    ui.colored_label(
                        err_color,
                        crate::tr_format!("msg.ac5cf5bd00b3bd0f", error = error),
                    );
                }
            }
            let single_selected_dir = self.selected.len() == 1
                && self
                    .entries
                    .get(self.selected[0])
                    .is_some_and(|e| e.directory);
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
                        single_selected_dir
                            || (!self.selected.is_empty()
                                && self
                                    .selected
                                    .iter()
                                    .all(|&i| self.entries.get(i).is_some_and(|e| !e.directory)))
                    }
                };
            if enabled && filename_focused && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                accept = true;
            }
            if !self.options.compact {
                let mut status = crate::tr_format!("msg.6e698153260426b5", count = shown.len());
                if !self.selected.is_empty() {
                    status.push_str(" · ");
                    status.push_str(&crate::tr_format!(
                        "msg.5010b1caf95ccde9",
                        count = self.selected.len()
                    ));
                }
                ui.label(egui::RichText::new(status).weak().small());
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
            if self.replace_path.is_none()
                && !self.creating_folder
                && ui.input(|i| i.key_pressed(egui::Key::Escape))
            {
                cancel = true;
            }
            let inner_viewport = ui.ctx().viewport_id();
            ui.ctx().data_mut(|data| {
                data.insert_temp(
                    egui::Id::new(("suppress-escape-close", inner_viewport)),
                    self.creating_folder,
                );
            });
        });
        if !self.creating_folder {
            ctx.data_mut(|data| {
                data.insert_temp(
                    egui::Id::new(("suppress-escape-close", root_viewport)),
                    false,
                );
                data.insert_temp(
                    egui::Id::new(("suppress-escape-close", dialog_viewport)),
                    false,
                );
            });
        }
        if !open || cancel {
            return PickerResult::Finished(None);
        }
        if go_back {
            self.go_back();
            return PickerResult::Pending;
        }
        if go_forward {
            self.go_forward();
            return PickerResult::Pending;
        }
        if do_refresh {
            let current = self.directory.clone();
            self.navigate_with_history(current, false);
            return PickerResult::Pending;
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
                    if self.selected.len() == 1 {
                        if let Some(dir) = self
                            .entries
                            .get(self.selected[0])
                            .filter(|e| e.directory)
                            .map(|e| e.path.clone())
                        {
                            self.navigate(dir);
                            return PickerResult::Pending;
                        }
                    }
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


