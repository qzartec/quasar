//! Linux CLIPRDR backend with clipboard change events and delayed rendering.
//!
//! Wayland uses the shared [`crate::data_control`] client. X11/XWayland uses
//! XFixes selection notifications and selection ownership. Both advertise
//! remote formats immediately and request data only when an application pastes.
//! Plain text (`CF_UNICODETEXT`), PNG images (`CF_DIB`/`CF_DIBV5`), and
//! optional file clipboard transfers (`FileGroupDescriptorW` / `text/uri-list` /
//! `x-special/gnome-copied-files`) travel in both directions.

pub mod os;
pub mod worker;
pub mod x11;

use core::cell::RefCell;
use core::fmt;
use core::time::Duration;
use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::UNIX_EPOCH;

use ironrdp_cliprdr::backend::{ClipboardMessage, ClipboardMessageProxy, CliprdrBackend, CliprdrBackendFactory};
use ironrdp_cliprdr::pdu::{
    ClipboardFileAttributes, ClipboardFormat, ClipboardGeneralCapabilityFlags, FileContentsFlags, FileContentsRequest,
    FileContentsResponse, FileDescriptor, FormatDataRequest, FormatDataResponse, LockDataId,
};
use ironrdp_core::{IntoOwned as _, impl_as_any};
use tracing::{debug, warn};

use self::os::OsClipboard;
use self::worker::{Command, Worker};

/// How long [`LinuxClipboard::new`] waits for the OS clipboard to open. A stale
/// `DISPLAY` or an unresponsive compositor must not stall the session setup.
const STARTUP_TIMEOUT: Duration = Duration::from_secs(10);
pub(super) const URI_LIST_MIME: &str = "text/uri-list";
pub(super) const GNOME_COPIED_FILES_MIME: &str = "x-special/gnome-copied-files";
pub(super) const MAX_LOCAL_FILES: usize = 4096;
const MAX_FILE_READ_CHUNK: usize = 16 * 1024 * 1024;
const MAX_LOCKED_SNAPSHOTS: usize = 100;
const FILE_IO_QUEUE_CAPACITY: usize = 64;
const WINDOWS_EPOCH_OFFSET_SECS: u64 = 11_644_473_600;

#[derive(Debug, Clone)]
struct LocalFileEntry {
    path: PathBuf,
    descriptor: FileDescriptor,
}

#[derive(Debug, Default)]
struct FileClipboardState {
    file_transfer_enabled: bool,
    file_transfer_negotiated: bool,
    pending_local_files: Vec<LocalFileEntry>,
    active_local_files: Arc<Vec<LocalFileEntry>>,
    locked: HashMap<u32, Arc<Vec<LocalFileEntry>>>,
    lock_order: VecDeque<u32>,
}

#[derive(Debug)]
struct FileReadJob {
    request: FileContentsRequest,
    entries: Arc<Vec<LocalFileEntry>>,
}

#[derive(Debug)]
enum FileIoMsg {
    Read(FileReadJob),
    Shutdown,
}

type SharedProxy = Arc<Mutex<Box<dyn ClipboardMessageProxy>>>;

#[derive(Debug, Clone)]
struct FileAwareProxy {
    inner: SharedProxy,
    state: Arc<Mutex<FileClipboardState>>,
}

impl ClipboardMessageProxy for FileAwareProxy {
    fn send_clipboard_message(&self, message: ClipboardMessage) {
        let outgoing = match message {
            ClipboardMessage::SendInitiateCopy(formats) => {
                let mut state = self
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if state.file_transfer_enabled
                    && state.file_transfer_negotiated
                    && !state.pending_local_files.is_empty()
                {
                    let entries = std::mem::take(&mut state.pending_local_files);
                    let descriptors = entries.iter().map(|entry| entry.descriptor.clone()).collect();
                    state.active_local_files = Arc::new(entries);
                    ClipboardMessage::SendInitiateFileCopy(descriptors)
                } else {
                    state.pending_local_files.clear();
                    state.active_local_files = Arc::new(Vec::new());
                    ClipboardMessage::SendInitiateCopy(formats)
                }
            }
            other => other,
        };
        if let Ok(proxy) = self.inner.lock() {
            proxy.send_clipboard_message(outgoing);
        }
    }
}

struct FileAwareOsClipboard<O> {
    inner: RefCell<O>,
    state: Arc<Mutex<FileClipboardState>>,
}

impl<O: OsClipboard> OsClipboard for FileAwareOsClipboard<O> {
    fn is_owner(&self) -> bool {
        self.inner.borrow().is_owner()
    }

    fn mime_types(&self) -> Vec<String> {
        let mimes = self.inner.borrow().mime_types();
        let can_scan_files = self
            .state
            .lock()
            .map(|state| state.file_transfer_enabled && state.file_transfer_negotiated)
            .unwrap_or(false);
        if !can_scan_files {
            if let Ok(mut state) = self.state.lock() {
                state.pending_local_files.clear();
            }
            return mimes;
        }
        let file_mime = if mimes.iter().any(|mime| mime == GNOME_COPIED_FILES_MIME) {
            Some(GNOME_COPIED_FILES_MIME)
        } else if mimes.iter().any(|mime| mime == URI_LIST_MIME) {
            Some(URI_LIST_MIME)
        } else {
            None
        };
        let entries = if let Some(mime) = file_mime {
            match self.inner.borrow_mut().read(mime) {
                Ok(Some(bytes)) => {
                    let paths = parse_linux_file_uris(mime, &bytes);
                    collect_local_file_entries(&paths)
                }
                Ok(None) => Vec::new(),
                Err(error) => {
                    debug!(%error, mime, "Could not read Linux file clipboard URIs");
                    Vec::new()
                }
            }
        } else {
            Vec::new()
        };
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.pending_local_files = entries;
        mimes
    }

    fn read(&mut self, mime: &str) -> Result<Option<Vec<u8>>, String> {
        self.inner.get_mut().read(mime)
    }

    fn offer(&mut self, mimes: &[String], generation: u64) -> Result<(), String> {
        self.inner.get_mut().offer(mimes, generation)
    }

    fn clear(&mut self) -> Result<(), String> {
        self.inner.get_mut().clear()
    }
}

fn percent_decode_bytes(input: &str) -> Option<Vec<u8>> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = (bytes[i + 1] as char).to_digit(16)?;
            let lo = (bytes[i + 2] as char).to_digit(16)?;
            let decoded = ((hi << 4) | lo) as u8;
            if decoded == 0 {
                return None;
            }
            out.push(decoded);
            i += 3;
        } else {
            if bytes[i] == 0 {
                return None;
            }
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(out)
}

fn parse_file_uri(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    let rest = trimmed.strip_prefix("file://")?;
    let path_part = if rest.starts_with('/') {
        rest
    } else if let Some(after_localhost) = rest.strip_prefix("localhost/") {
        return percent_decode_bytes(after_localhost).map(|mut decoded| {
            let mut full = Vec::with_capacity(decoded.len() + 1);
            full.push(b'/');
            full.append(&mut decoded);
            PathBuf::from(OsString::from_vec(full))
        });
    } else {
        return None;
    };
    let decoded = percent_decode_bytes(path_part)?;
    Some(PathBuf::from(OsString::from_vec(decoded)))
}

fn parse_linux_file_uris(mime: &str, bytes: &[u8]) -> Vec<PathBuf> {
    let Ok(text) = core::str::from_utf8(bytes) else {
        return Vec::new();
    };
    let mut lines = text.lines();
    if mime == GNOME_COPIED_FILES_MIME {
        let Some(action) = lines.next() else {
            return Vec::new();
        };
        let action = action.trim();
        if action != "copy" && action != "cut" {
            return Vec::new();
        }
    }
    let mut paths = Vec::new();
    for line in lines {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(path) = parse_file_uri(line) {
            if path.is_absolute() {
                paths.push(path);
                if paths.len() >= MAX_LOCAL_FILES {
                    break;
                }
            }
        }
    }
    paths
}

fn unix_to_filetime(metadata: &fs::Metadata) -> Option<u64> {
    let modified = metadata.modified().ok()?;
    let duration = modified.duration_since(UNIX_EPOCH).ok()?;
    let secs = duration.as_secs().checked_add(WINDOWS_EPOCH_OFFSET_SECS)?;
    let ticks = secs.checked_mul(10_000_000)?;
    ticks.checked_add(u64::from(duration.subsec_nanos() / 100))
}

fn push_local_entry(
    path: &Path,
    relative_dir: Option<&str>,
    entries: &mut Vec<LocalFileEntry>,
    depth: usize,
) {
    if entries.len() >= MAX_LOCAL_FILES || depth > 32 {
        return;
    }
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    if meta.file_type().is_symlink() {
        return;
    }
    let Some(name_os) = path.file_name() else {
        return;
    };
    let Ok(name) = core::str::from_utf8(name_os.as_bytes()) else {
        return;
    };
    if name.is_empty() || name.contains('\\') || name.contains('/') || name.contains('\0') {
        return;
    }
    let mut descriptor = FileDescriptor::new(name);
    if let Some(rel) = relative_dir {
        descriptor = descriptor.with_relative_path(rel);
    }
    if let Some(ft) = unix_to_filetime(&meta) {
        descriptor = descriptor.with_last_write_time(ft);
    }
    if meta.is_dir() {
        descriptor = descriptor.with_attributes(ClipboardFileAttributes::DIRECTORY);
        entries.push(LocalFileEntry {
            path: path.to_path_buf(),
            descriptor,
        });
        let child_rel = match relative_dir {
            Some(rel) => format!("{rel}\\{name}"),
            None => name.to_owned(),
        };
        let Ok(read_dir) = fs::read_dir(path) else {
            return;
        };
        for child in read_dir.flatten() {
            if entries.len() >= MAX_LOCAL_FILES {
                break;
            }
            push_local_entry(&child.path(), Some(&child_rel), entries, depth + 1);
        }
    } else if meta.is_file() {
        descriptor = descriptor
            .with_attributes(ClipboardFileAttributes::NORMAL)
            .with_file_size(meta.len());
        entries.push(LocalFileEntry {
            path: path.to_path_buf(),
            descriptor,
        });
    }
}

fn collect_local_file_entries(paths: &[PathBuf]) -> Vec<LocalFileEntry> {
    let mut entries = Vec::new();
    for path in paths {
        if entries.len() >= MAX_LOCAL_FILES {
            break;
        }
        push_local_entry(path, None, &mut entries, 0);
    }
    entries
}

fn open_local_file_nofollow(path: &Path) -> std::io::Result<fs::File> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    Ok(file)
}

fn serve_file_contents_request(
    request: &FileContentsRequest,
    entries: &[LocalFileEntry],
) -> FileContentsResponse<'static> {
    if request.flags.validate().is_err() || request.index < 0 {
        return FileContentsResponse::new_error(request.stream_id);
    }
    let Some(entry) = entries.get(request.index as usize) else {
        return FileContentsResponse::new_error(request.stream_id);
    };
    let Ok(mut file) = open_local_file_nofollow(&entry.path) else {
        return FileContentsResponse::new_error(request.stream_id);
    };
    if request.flags.contains(FileContentsFlags::SIZE) {
        let Ok(meta) = file.metadata() else {
            return FileContentsResponse::new_error(request.stream_id);
        };
        return FileContentsResponse::new_size_response(request.stream_id, meta.len());
    }
    if request.flags.contains(FileContentsFlags::RANGE) {
        let to_read = (request.requested_size as usize).min(MAX_FILE_READ_CHUNK);
        if file.seek(SeekFrom::Start(request.position)).is_err() {
            return FileContentsResponse::new_error(request.stream_id);
        }
        let mut buf = vec![0u8; to_read];
        let mut filled = 0usize;
        while filled < to_read {
            match file.read(&mut buf[filled..]) {
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return FileContentsResponse::new_error(request.stream_id),
            }
        }
        buf.truncate(filled);
        return FileContentsResponse::new_data_response(request.stream_id, buf);
    }
    FileContentsResponse::new_error(request.stream_id)
}

#[derive(Debug)]
pub enum LinuxCliprdrError {
    /// No usable clipboard: neither a Wayland data-control clipboard nor an X11
    /// display could be opened.
    Clipboard(String),
    Spawn(std::io::Error),
    /// The clipboard thread stopped before reporting whether it could start.
    WorkerStopped,
    /// The OS clipboard did not open within the startup timeout.
    TimedOut,
}

impl fmt::Display for LinuxCliprdrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Clipboard(error) => write!(f, "cannot open the OS clipboard: {error}"),
            Self::Spawn(error) => write!(f, "cannot start the clipboard thread: {error}"),
            Self::WorkerStopped => f.write_str("the clipboard thread stopped unexpectedly"),
            Self::TimedOut => f.write_str("the OS clipboard did not open in time"),
        }
    }
}

impl core::error::Error for LinuxCliprdrError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Clipboard(_) => None,
            Self::Spawn(error) => Some(error),
            Self::WorkerStopped | Self::TimedOut => None,
        }
    }
}

/// The Linux clipboard bridge. Owns the thread that talks to the OS clipboard;
/// keep it alive for as long as the connection it serves, and build one
/// [`CliprdrBackend`] per channel initialization through
/// [`backend_factory`](Self::backend_factory).
pub struct LinuxClipboard {
    commands: Sender<Command>,
    file_io: SyncSender<FileIoMsg>,
    thread: Option<JoinHandle<()>>,
    file_io_thread: Option<JoinHandle<()>>,
    proxy: SharedProxy,
    file_transfer: bool,
    file_state: Arc<Mutex<FileClipboardState>>,
}

impl fmt::Debug for LinuxClipboard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LinuxClipboard").finish_non_exhaustive()
    }
}

impl LinuxClipboard {
    /// Opens the OS clipboard and starts the clipboard thread with file transfer disabled.
    pub fn new(message_proxy: impl ClipboardMessageProxy + 'static) -> Result<Self, LinuxCliprdrError> {
        Self::with_file_transfer(message_proxy, false)
    }

    /// Opens the OS clipboard and starts the clipboard thread with optional file transfer.
    ///
    /// `message_proxy` delivers the resulting `CLIPRDR` messages to the RDP
    /// session; it is called from the clipboard or file I/O worker thread.
    ///
    /// Gives up with [`LinuxCliprdrError::TimedOut`] if the OS clipboard does not
    /// open within 10 seconds. A thread still blocked in the OS call is left
    /// behind and exits without starting the bridge if the call later returns.
    pub fn with_file_transfer(
        message_proxy: impl ClipboardMessageProxy + 'static,
        file_transfer: bool,
    ) -> Result<Self, LinuxCliprdrError> {
        let (commands, receiver) = mpsc::channel();
        let (ready_sender, ready) = mpsc::channel();
        let (file_io, file_io_rx) = mpsc::sync_channel::<FileIoMsg>(FILE_IO_QUEUE_CAPACITY);
        let shared_proxy: SharedProxy = Arc::new(Mutex::new(Box::new(message_proxy)));
        let file_state = Arc::new(Mutex::new(FileClipboardState {
            file_transfer_enabled: file_transfer,
            ..FileClipboardState::default()
        }));

        let io_proxy = Arc::clone(&shared_proxy);
        let file_io_thread = std::thread::Builder::new()
            .name("cliprdr-linux-file-io".to_owned())
            .spawn(move || {
                while let Ok(msg) = file_io_rx.recv() {
                    match msg {
                        FileIoMsg::Read(job) => {
                            let response = serve_file_contents_request(&job.request, &job.entries);
                            if let Ok(proxy) = io_proxy.lock() {
                                proxy.send_clipboard_message(ClipboardMessage::SendFileContentsResponse(response));
                            }
                        }
                        FileIoMsg::Shutdown => break,
                    }
                }
            })
            .map_err(LinuxCliprdrError::Spawn)?;

        let events = commands.clone();
        let worker_proxy = FileAwareProxy {
            inner: Arc::clone(&shared_proxy),
            state: Arc::clone(&file_state),
        };
        let worker_state = Arc::clone(&file_state);
        let thread = match std::thread::Builder::new()
            .name("cliprdr-linux".to_owned())
            .spawn(move || {
                let os = match os::NativeClipboard::open(events) {
                    Ok(os) => os,
                    Err(error) => {
                        let _ = ready_sender.send(Err(error));
                        return;
                    }
                };
                if ready_sender.send(Ok(())).is_err() {
                    // `new` timed out and nobody holds the bridge.
                    return;
                }
                let os = FileAwareOsClipboard {
                    inner: RefCell::new(os),
                    state: worker_state,
                };
                Worker::with_file_transfer(os, worker_proxy, file_transfer).run(&receiver);
                debug!("Clipboard thread stopped");
            }) {
            Ok(thread) => thread,
            Err(error) => {
                let _ = file_io.send(FileIoMsg::Shutdown);
                let _ = file_io_thread.join();
                return Err(LinuxCliprdrError::Spawn(error));
            }
        };

        match ready.recv_timeout(STARTUP_TIMEOUT) {
            Ok(Ok(())) => Ok(Self {
                commands,
                file_io,
                thread: Some(thread),
                file_io_thread: Some(file_io_thread),
                proxy: shared_proxy,
                file_transfer,
                file_state,
            }),
            Ok(Err(error)) => {
                let _ = file_io.send(FileIoMsg::Shutdown);
                let _ = file_io_thread.join();
                Err(LinuxCliprdrError::Clipboard(error))
            }
            Err(RecvTimeoutError::Timeout) => {
                let _ = file_io.send(FileIoMsg::Shutdown);
                let _ = file_io_thread.join();
                Err(LinuxCliprdrError::TimedOut)
            }
            Err(RecvTimeoutError::Disconnected) => {
                let _ = file_io.send(FileIoMsg::Shutdown);
                let _ = file_io_thread.join();
                Err(LinuxCliprdrError::WorkerStopped)
            }
        }
    }

    pub fn backend_factory(&self) -> Box<dyn CliprdrBackendFactory + Send> {
        Box::new(LinuxCliprdrBackendFactory {
            commands: self.commands.clone(),
            file_io: self.file_io.clone(),
            proxy: Arc::clone(&self.proxy),
            file_transfer: self.file_transfer,
            file_state: Arc::clone(&self.file_state),
        })
    }
}

impl Drop for LinuxClipboard {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Shutdown);
        let _ = self.file_io.send(FileIoMsg::Shutdown);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        if let Some(thread) = self.file_io_thread.take() {
            let _ = thread.join();
        }
    }
}

struct LinuxCliprdrBackendFactory {
    commands: Sender<Command>,
    file_io: SyncSender<FileIoMsg>,
    proxy: SharedProxy,
    file_transfer: bool,
    file_state: Arc<Mutex<FileClipboardState>>,
}

impl CliprdrBackendFactory for LinuxCliprdrBackendFactory {
    fn build_cliprdr_backend(&self) -> Box<dyn CliprdrBackend> {
        if let Ok(mut state) = self.file_state.lock() {
            state.file_transfer_negotiated = false;
            state.pending_local_files.clear();
            state.active_local_files = Arc::new(Vec::new());
            state.locked.clear();
            state.lock_order.clear();
        }
        let _ = self.commands.send(Command::Reset);
        Box::new(LinuxCliprdrBackend {
            commands: self.commands.clone(),
            file_io: self.file_io.clone(),
            proxy: Arc::clone(&self.proxy),
            file_transfer: self.file_transfer,
            file_state: Arc::clone(&self.file_state),
        })
    }
}

/// Forwards the `CLIPRDR` callbacks to the clipboard thread.
#[derive(Debug)]
pub struct LinuxCliprdrBackend {
    commands: Sender<Command>,
    file_io: SyncSender<FileIoMsg>,
    proxy: SharedProxy,
    file_transfer: bool,
    file_state: Arc<Mutex<FileClipboardState>>,
}

impl_as_any!(LinuxCliprdrBackend);

impl LinuxCliprdrBackend {
    fn send(&self, command: Command) {
        if self.commands.send(command).is_err() {
            warn!("The clipboard thread is gone; dropping a CLIPRDR event");
        }
    }

    fn send_file_error(&self, stream_id: u32) {
        if let Ok(proxy) = self.proxy.lock() {
            proxy.send_clipboard_message(ClipboardMessage::SendFileContentsResponse(
                FileContentsResponse::new_error(stream_id),
            ));
        }
    }
}

impl CliprdrBackend for LinuxCliprdrBackend {
    fn temporary_directory(&self) -> &str {
        ".cliprdr"
    }

    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
        if self.file_transfer {
            ClipboardGeneralCapabilityFlags::STREAM_FILECLIP_ENABLED
                | ClipboardGeneralCapabilityFlags::FILECLIP_NO_FILE_PATHS
                | ClipboardGeneralCapabilityFlags::CAN_LOCK_CLIPDATA
                | ClipboardGeneralCapabilityFlags::HUGE_FILE_SUPPORT_ENABLED
        } else {
            ClipboardGeneralCapabilityFlags::empty()
        }
    }

    fn on_ready(&mut self) {}

    fn on_request_format_list(&mut self) {
        self.send(Command::AdvertiseLocal);
    }

    fn on_process_negotiated_capabilities(&mut self, capabilities: ClipboardGeneralCapabilityFlags) {
        let negotiated = self.file_transfer
            && capabilities.contains(ClipboardGeneralCapabilityFlags::STREAM_FILECLIP_ENABLED);
        if let Ok(mut state) = self.file_state.lock() {
            state.file_transfer_negotiated = negotiated;
        }
        self.send(Command::SetFileTransferNegotiated(negotiated));
        debug!(?capabilities, negotiated, "CLIPRDR capabilities negotiated");
    }

    fn on_remote_copy(&mut self, available_formats: &[ClipboardFormat]) {
        self.send(Command::RemoteCopy(available_formats.to_vec()));
    }

    fn on_format_data_request(&mut self, request: FormatDataRequest) {
        self.send(Command::RenderLocal(request.format));
    }

    fn on_format_data_response(&mut self, response: FormatDataResponse<'_>) {
        let data = (!response.is_error() && response.data().len() <= worker::MAX_TRANSFER_BYTES)
            .then(|| response.data().to_vec());
        self.send(Command::RemoteData(data));
    }

    fn on_remote_file_list(&mut self, files: &[FileDescriptor], clip_data_id: Option<u32>) {
        debug!(count = files.len(), ?clip_data_id, "Remote file clipboard list received");
        self.send(Command::RemoteFileList {
            files: files.to_vec(),
            clip_data_id,
        });
    }

    fn on_file_contents_request(&mut self, request: FileContentsRequest) {
        let entries = self.file_state.lock().ok().and_then(|state| {
            if !state.file_transfer_enabled || !state.file_transfer_negotiated {
                return None;
            }
            if let Some(lock_id) = request.data_id {
                state.locked.get(&lock_id).map(Arc::clone)
            } else {
                Some(Arc::clone(&state.active_local_files))
            }
        });
        let Some(entries) = entries else {
            self.send_file_error(request.stream_id);
            return;
        };
        let stream_id = request.stream_id;
        if self
            .file_io
            .try_send(FileIoMsg::Read(FileReadJob { request, entries }))
            .is_err()
        {
            self.send_file_error(stream_id);
        }
    }

    fn on_file_contents_response(&mut self, response: FileContentsResponse<'_>) {
        debug!(
            stream_id = response.stream_id(),
            is_error = response.is_error(),
            "File contents response received"
        );
        self.send(Command::FileContentsResponse(response.into_owned()));
    }

    fn on_lock(&mut self, data_id: LockDataId) {
        if let Ok(mut state) = self.file_state.lock() {
            if !state.locked.contains_key(&data_id.0) {
                if state.locked.len() >= MAX_LOCKED_SNAPSHOTS {
                    if let Some(oldest) = state.lock_order.pop_front() {
                        state.locked.remove(&oldest);
                    }
                }
                state.lock_order.push_back(data_id.0);
            }
            let snapshot = Arc::clone(&state.active_local_files);
            state.locked.insert(data_id.0, snapshot);
        }
        debug!(?data_id, "Locked local file clipboard snapshot");
    }

    fn on_unlock(&mut self, data_id: LockDataId) {
        if let Ok(mut state) = self.file_state.lock() {
            state.locked.remove(&data_id.0);
            state.lock_order.retain(|id| *id != data_id.0);
        }
        debug!(?data_id, "Unlocked local file clipboard snapshot");
    }

    fn now_ms(&self) -> u64 {
        crate::native_now_ms()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[derive(Default)]
    struct StubOs {
        mimes: Vec<String>,
        reads: usize,
        payload: Vec<u8>,
    }

    impl OsClipboard for StubOs {
        fn is_owner(&self) -> bool {
            false
        }

        fn mime_types(&self) -> Vec<String> {
            self.mimes.clone()
        }

        fn read(&mut self, _mime: &str) -> Result<Option<Vec<u8>>, String> {
            self.reads += 1;
            Ok(Some(self.payload.clone()))
        }

        fn offer(&mut self, _mimes: &[String], _generation: u64) -> Result<(), String> {
            Ok(())
        }

        fn clear(&mut self) -> Result<(), String> {
            Ok(())
        }
    }

    #[derive(Debug, Default)]
    struct CapturingProxy {
        messages: Arc<Mutex<Vec<ClipboardMessage>>>,
    }

    impl ClipboardMessageProxy for CapturingProxy {
        fn send_clipboard_message(&self, message: ClipboardMessage) {
            self.messages.lock().unwrap().push(message);
        }
    }

    #[test]
    fn disabled_or_unnegotiated_file_transfer_never_scans_fs_or_advertises_file_caps() {
        let state = Arc::new(Mutex::new(FileClipboardState {
            file_transfer_enabled: false,
            file_transfer_negotiated: false,
            ..FileClipboardState::default()
        }));
        let wrapper = FileAwareOsClipboard {
            inner: RefCell::new(StubOs {
                mimes: vec![URI_LIST_MIME.to_owned()],
                reads: 0,
                payload: b"file:///etc/hosts\r\n".to_vec(),
            }),
            state: Arc::clone(&state),
        };
        let _ = wrapper.mime_types();
        assert_eq!(wrapper.inner.borrow().reads, 0);
        assert!(state.lock().unwrap().pending_local_files.is_empty());

        let (cmd_tx, _cmd_rx) = mpsc::channel();
        let (io_tx, _io_rx) = mpsc::sync_channel(4);
        let proxy: SharedProxy = Arc::new(Mutex::new(Box::new(CapturingProxy::default())));
        let backend = LinuxCliprdrBackend {
            commands: cmd_tx,
            file_io: io_tx,
            proxy,
            file_transfer: false,
            file_state: state,
        };
        assert_eq!(backend.client_capabilities(), ClipboardGeneralCapabilityFlags::empty());
    }

    #[test]
    fn lock_snapshot_survives_clipboard_replacement_and_nofollow_rejects_symlinks() {
        let base = std::env::temp_dir().join(format!("quasar-cliprdr-mod-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let first_file = base.join("a.txt");
        let second_file = base.join("b.txt");
        let link_file = base.join("link.txt");
        fs::write(&first_file, b"alpha").unwrap();
        fs::write(&second_file, b"bravo").unwrap();
        symlink(&first_file, &link_file).unwrap();

        let state = Arc::new(Mutex::new(FileClipboardState {
            file_transfer_enabled: true,
            file_transfer_negotiated: true,
            active_local_files: Arc::new(vec![LocalFileEntry {
                path: first_file.clone(),
                descriptor: FileDescriptor::new("a.txt"),
            }]),
            ..FileClipboardState::default()
        }));

        let messages = Arc::new(Mutex::new(Vec::new()));
        let proxy: SharedProxy = Arc::new(Mutex::new(Box::new(CapturingProxy {
            messages: Arc::clone(&messages),
        })));
        let (cmd_tx, _cmd_rx) = mpsc::channel();
        let (io_tx, io_rx) = mpsc::sync_channel::<FileIoMsg>(8);
        let mut backend = LinuxCliprdrBackend {
            commands: cmd_tx,
            file_io: io_tx,
            proxy,
            file_transfer: true,
            file_state: Arc::clone(&state),
        };
        assert!(backend
            .client_capabilities()
            .contains(ClipboardGeneralCapabilityFlags::CAN_LOCK_CLIPDATA));

        backend.on_lock(LockDataId(42));
        state.lock().unwrap().active_local_files = Arc::new(vec![LocalFileEntry {
            path: second_file.clone(),
            descriptor: FileDescriptor::new("b.txt"),
        }]);

        backend.on_file_contents_request(FileContentsRequest {
            stream_id: 1,
            index: 0,
            flags: FileContentsFlags::RANGE,
            position: 0,
            requested_size: 16,
            data_id: Some(42),
        });
        let job = match io_rx.try_recv().unwrap() {
            FileIoMsg::Read(job) => job,
            FileIoMsg::Shutdown => panic!("unexpected shutdown"),
        };
        let resp = serve_file_contents_request(&job.request, &job.entries);
        assert!(!resp.is_error());
        assert_eq!(resp.data(), b"alpha");

        let symlink_resp = serve_file_contents_request(
            &FileContentsRequest {
                stream_id: 2,
                index: 0,
                flags: FileContentsFlags::RANGE,
                position: 0,
                requested_size: 16,
                data_id: None,
            },
            &[LocalFileEntry {
                path: link_file,
                descriptor: FileDescriptor::new("link.txt"),
            }],
        );
        assert!(symlink_resp.is_error());

        backend.on_unlock(LockDataId(42));
        assert!(!state.lock().unwrap().locked.contains_key(&42));
        let _ = fs::remove_dir_all(&base);
    }
}
