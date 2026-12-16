//! Serializes the CLIPRDR request/response stream and OS clipboard events.

use core::fmt::Write as _;
use core::time::Duration;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::Write as _;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Instant;

use ironrdp_cliprdr::backend::{ClipboardMessage, ClipboardMessageProxy};
use ironrdp_cliprdr::loop_detector::{ClipboardSource, LoopDetector};
use ironrdp_cliprdr::pdu::{
    ClipboardFileAttributes, ClipboardFormat, ClipboardFormatId, ClipboardFormatName, FileContentsFlags,
    FileContentsRequest, FileContentsResponse, FileDescriptor, FormatDataResponse,
};
use ironrdp_cliprdr_format::bitmap;
use ironrdp_core::IntoOwned as _;
use tracing::{debug, warn};

use super::os::{OsClipboard, PNG, TEXT, Transfer};
use super::{GNOME_COPIED_FILES_MIME, MAX_LOCAL_FILES, URI_LIST_MIME};
use crate::data_control::find_mime_match;

pub const PASTE_TIMEOUT: Duration = Duration::from_secs(5);
const FILE_DOWNLOAD_STEP_TIMEOUT: Duration = Duration::from_secs(30);
pub const MAX_TRANSFER_BYTES: usize = 100 * 1024 * 1024;
const REMOTE_FILE_CHUNK_SIZE: usize = 1024 * 1024;
const MAX_WAITERS: usize = 16;
const MAX_REMOTE_DEPTH: usize = 32;

#[derive(Debug)]
pub enum Command {
    AdvertiseLocal,
    LocalChanged,
    SetFileTransferNegotiated(bool),
    RemoteCopy(Vec<ClipboardFormat>),
    RemoteData(Option<Vec<u8>>),
    RemoteFileList {
        files: Vec<FileDescriptor>,
        clip_data_id: Option<u32>,
    },
    FileContentsResponse(FileContentsResponse<'static>),
    RenderLocal(ClipboardFormatId),
    Paste(Transfer),
    Reset,
    Shutdown,
}

struct TempStagingDir {
    path: PathBuf,
}

impl TempStagingDir {
    fn create() -> std::io::Result<Self> {
        static COUNTER: AtomicU64 = AtomicU64::new(1);
        let base = std::env::temp_dir();
        let pid = std::process::id();
        for _ in 0..64 {
            let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
            let candidate = base.join(format!("quasar-cliprdr-{pid}-{seq}"));
            match fs::DirBuilder::new().mode(0o700).create(&candidate) {
                Ok(()) => return Ok(Self { path: candidate }),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(std::io::Error::other(
            "could not allocate private clipboard staging directory",
        ))
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempStagingDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn valid_remote_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment != "."
        && segment != ".."
        && !segment
            .chars()
            .any(|ch| ch < '\x20' || matches!(ch, '/' | '\\' | '\0' | ':'))
}

fn validate_remote_relative_path(descriptor: &FileDescriptor) -> Option<PathBuf> {
    if !valid_remote_segment(&descriptor.name) {
        return None;
    }
    let mut rel = PathBuf::new();
    let mut depth = 0usize;
    if let Some(dir) = descriptor.relative_path.as_deref() {
        if !dir.is_empty() {
            for segment in dir.split('\\') {
                if !valid_remote_segment(segment) {
                    return None;
                }
                depth += 1;
                if depth > MAX_REMOTE_DEPTH {
                    return None;
                }
                rel.push(segment);
            }
        }
    }
    rel.push(&descriptor.name);
    if !rel.components().all(|c| matches!(c, Component::Normal(_))) {
        return None;
    }
    Some(rel)
}

fn create_dir_all_private(root: &Path, rel: &Path) -> std::io::Result<()> {
    let mut cur = root.to_path_buf();
    for component in rel.components() {
        let Component::Normal(segment) = component else {
            return Err(std::io::Error::other("non-normal path component"));
        };
        cur.push(segment);
        match fs::DirBuilder::new().mode(0o700).create(&cur) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                let meta = fs::symlink_metadata(&cur)?;
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    return Err(std::io::Error::other("staging directory entry is not a real directory"));
                }
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn open_staging_file(root: &Path, rel: &Path) -> std::io::Result<fs::File> {
    if let Some(parent) = rel.parent() {
        if !parent.as_os_str().is_empty() {
            create_dir_all_private(root, parent)?;
        }
    }
    let full = root.join(rel);
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(nix::libc::O_NOFOLLOW)
        .open(full)
}

fn encode_file_uri(path: &Path) -> String {
    let mut out = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn format_file_paste_payload(mime: &str, uri_list: &[u8], gnome: &[u8]) -> Option<Vec<u8>> {
    if mime == URI_LIST_MIME {
        Some(uri_list.to_vec())
    } else if mime == GNOME_COPIED_FILES_MIME {
        Some(gnome.to_vec())
    } else {
        None
    }
}

struct DownloadItem {
    index: i32,
    rel_path: PathBuf,
    is_dir: bool,
}

enum DownloadStage {
    Size {
        stream_id: u32,
    },
    Range {
        stream_id: u32,
        file: fs::File,
        expected_size: u64,
        received: u64,
    },
}

struct PendingFileDownload {
    generation: u64,
    clip_data_id: Option<u32>,
    staging: TempStagingDir,
    items: Vec<DownloadItem>,
    top_level: Vec<PathBuf>,
    cursor: usize,
    total_bytes: u64,
    stage: Option<DownloadStage>,
    deadline: Instant,
    waiters: Vec<Transfer>,
}

struct Pending {
    format: ClipboardFormatId,
    generation: u64,
    deadline: Instant,
    expired: bool,
    waiters: Vec<Transfer>,
}

struct Queued {
    deadline: Instant,
    transfer: Transfer,
}

pub struct Worker<O, P> {
    os: O,
    proxy: P,
    file_transfer_enabled: bool,
    file_transfer_negotiated: bool,
    ready: bool,
    remote: Vec<ClipboardFormat>,
    remote_file_format_id: Option<ClipboardFormatId>,
    owns_remote: bool,
    generation: u64,
    pending: Option<Pending>,
    file_download: Option<PendingFileDownload>,
    queue: VecDeque<Queued>,
    cache: HashMap<ClipboardFormatId, Vec<u8>>,
    cached_uri_list: Option<Vec<u8>>,
    cached_gnome_copied_files: Option<Vec<u8>>,
    staging_dir: Option<TempStagingDir>,
    next_stream_id: u32,
    loops: LoopDetector,
}

impl<O: OsClipboard, P: ClipboardMessageProxy> Worker<O, P> {
    pub fn new(os: O, proxy: P) -> Self {
        Self::with_file_transfer(os, proxy, false)
    }

    pub fn with_file_transfer(os: O, proxy: P, file_transfer_enabled: bool) -> Self {
        Self {
            os,
            proxy,
            file_transfer_enabled,
            file_transfer_negotiated: false,
            ready: false,
            remote: Vec::new(),
            remote_file_format_id: None,
            owns_remote: false,
            generation: 0,
            pending: None,
            file_download: None,
            queue: VecDeque::new(),
            cache: HashMap::new(),
            cached_uri_list: None,
            cached_gnome_copied_files: None,
            staging_dir: None,
            next_stream_id: 1,
            loops: LoopDetector::new(),
        }
    }

    pub fn run(mut self, receiver: &Receiver<Command>) {
        loop {
            match receiver.recv_timeout(Duration::from_millis(100)) {
                Ok(Command::Shutdown) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(command) => self.handle(command),
                Err(RecvTimeoutError::Timeout) => {}
            }
            self.expire(Instant::now());
        }
        let _ = self.os.clear();
    }

    pub fn handle(&mut self, command: Command) {
        match command {
            Command::AdvertiseLocal => {
                self.ready = true;
                if !self.owns_remote {
                    self.advertise_local();
                }
            }
            Command::LocalChanged => {
                // An OS event queued before offer() acknowledged our ownership
                // must not invalidate the selection that was just installed.
                if self.os.is_owner() {
                    return;
                }
                self.invalidate();
                self.revert_to_local();
            }
            Command::SetFileTransferNegotiated(negotiated) => {
                self.file_transfer_negotiated = self.file_transfer_enabled && negotiated;
            }
            Command::RemoteCopy(formats) => {
                self.invalidate();
                let mut mimes = Vec::new();
                if formats.iter().any(|f| f.id() == ClipboardFormatId::CF_UNICODETEXT) {
                    mimes.extend([TEXT.to_owned(), "text/plain".to_owned()]);
                }
                if formats
                    .iter()
                    .any(|f| matches!(f.id(), ClipboardFormatId::CF_DIB | ClipboardFormatId::CF_DIBV5))
                {
                    mimes.push(PNG.to_owned());
                }
                let file_format_id = if self.file_transfer_enabled && self.file_transfer_negotiated {
                    formats
                        .iter()
                        .find(|f| f.name() == Some(&ClipboardFormatName::FILE_LIST))
                        .map(ClipboardFormat::id)
                } else {
                    None
                };
                if file_format_id.is_some() {
                    mimes.push(URI_LIST_MIME.to_owned());
                    mimes.push(GNOME_COPIED_FILES_MIME.to_owned());
                }
                if mimes.is_empty() && !self.owns_remote {
                    // Nothing here can be rendered locally. Keep the user's local
                    // clipboard rather than replacing it with an owner that serves
                    // nothing. When an earlier remote copy is still on offer, the
                    // empty offer below withdraws its formats.
                    debug!("No supported format in the remote clipboard");
                    return;
                }
                self.remote = formats;
                self.remote_file_format_id = file_format_id;
                self.owns_remote = true;
                if let Err(error) = self.os.offer(&mimes, self.generation) {
                    warn!(%error, "Could not advertise the remote clipboard");
                    let _ = self.os.clear();
                    // The peer's Format List was already acknowledged. Announcing the
                    // local formats supersedes it, so the peer stops treating its own
                    // content as available here.
                    self.revert_to_local();
                }
            }
            Command::Paste(transfer) => self.paste(transfer),
            Command::RemoteData(data) => self.remote_data(data),
            Command::RemoteFileList { files, clip_data_id } => {
                self.remote_file_list(files, clip_data_id);
            }
            Command::FileContentsResponse(response) => self.file_contents_response(response),
            Command::RenderLocal(format) => self.render_local(format),
            Command::Reset => {
                self.invalidate();
                self.pending = None;
                self.ready = false;
                self.file_transfer_negotiated = false;
                self.remote.clear();
                self.remote_file_format_id = None;
                if self.owns_remote {
                    let _ = self.os.clear();
                }
                self.owns_remote = false;
                self.loops.clear();
            }
            Command::Shutdown => {}
        }
    }

    fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.queue.clear();
        self.cache.clear();
        self.cached_uri_list = None;
        self.cached_gnome_copied_files = None;
        self.file_download = None;
        self.staging_dir = None;
        self.remote_file_format_id = None;
        if let Some(pending) = &mut self.pending {
            pending.waiters.clear();
        }
    }

    /// Drop the remote formats and announce what the local clipboard holds.
    fn revert_to_local(&mut self) {
        self.owns_remote = false;
        self.remote.clear();
        if self.ready {
            self.advertise_local();
        }
    }

    fn advertise_local(&self) {
        let local_mimes = self.os.mime_types();
        let mut formats = Vec::new();
        if find_mime_match(TEXT, &local_mimes).is_some() {
            formats.push(ClipboardFormat::new(ClipboardFormatId::CF_UNICODETEXT));
        }
        if find_mime_match(PNG, &local_mimes).is_some() {
            formats.extend([
                ClipboardFormat::new(ClipboardFormatId::CF_DIB),
                ClipboardFormat::new(ClipboardFormatId::CF_DIBV5),
            ]);
        }
        self.proxy
            .send_clipboard_message(ClipboardMessage::SendInitiateCopy(formats));
    }

    fn paste(&mut self, transfer: Transfer) {
        if !self.owns_remote || transfer.generation() != self.generation {
            return;
        }
        let mime = transfer.mime_type();
        if mime == URI_LIST_MIME || mime == GNOME_COPIED_FILES_MIME {
            let Some(file_format) = self.remote_file_format_id else {
                return;
            };
            if !self.file_transfer_enabled || !self.file_transfer_negotiated {
                return;
            }
            if let (Some(uri_list), Some(gnome)) = (&self.cached_uri_list, &self.cached_gnome_copied_files) {
                let payload = format_file_paste_payload(mime, uri_list, gnome);
                transfer.finish(payload);
                return;
            }
            if let Some(dl) = &mut self.file_download {
                if dl.generation == self.generation && dl.waiters.len() < MAX_WAITERS {
                    dl.waiters.push(transfer);
                }
                return;
            }
            if let Some(pending) = &mut self.pending {
                if pending.expired || MAX_WAITERS <= pending.waiters.len() + self.queue.len() {
                    return;
                }
                if pending.generation == self.generation && pending.format == file_format {
                    pending.waiters.push(transfer);
                } else {
                    self.queue.push_back(Queued {
                        deadline: Instant::now() + PASTE_TIMEOUT,
                        transfer,
                    });
                }
            } else {
                self.start(file_format, transfer);
            }
            return;
        }
        let has = |id| self.remote.iter().any(|f| f.id() == id);
        let format =
            if mime.split(';').next() == Some("text/plain") && has(ClipboardFormatId::CF_UNICODETEXT) {
                ClipboardFormatId::CF_UNICODETEXT
            } else if mime == PNG && has(ClipboardFormatId::CF_DIBV5) {
                ClipboardFormatId::CF_DIBV5
            } else if mime == PNG && has(ClipboardFormatId::CF_DIB) {
                ClipboardFormatId::CF_DIB
            } else {
                return;
            };
        if let Some(data) = self.cache.get(&format) {
            transfer.finish(Some(data.clone()));
            return;
        }
        if let Some(pending) = &mut self.pending {
            if pending.expired || MAX_WAITERS <= pending.waiters.len() + self.queue.len() {
                return;
            }
            if pending.generation == self.generation && pending.format == format {
                pending.waiters.push(transfer);
            } else {
                self.queue.push_back(Queued {
                    deadline: Instant::now() + PASTE_TIMEOUT,
                    transfer,
                });
            }
        } else {
            self.start(format, transfer);
        }
    }

    fn start(&mut self, format: ClipboardFormatId, transfer: Transfer) {
        self.pending = Some(Pending {
            format,
            generation: self.generation,
            deadline: Instant::now() + PASTE_TIMEOUT,
            expired: false,
            waiters: vec![transfer],
        });
        self.proxy
            .send_clipboard_message(ClipboardMessage::SendInitiatePaste(format));
    }

    /// Expire OS waiters, but keep the outstanding wire request until its reply arrives.
    /// [MS-RDPECLIP 2.2.5.2] has no response identifier, so starting another request
    /// after a timeout would misinterpret the late reply as the new clipboard content.
    ///
    /// [MS-RDPECLIP 2.2.5.2]: https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpeclip/28c193b8-4cec-413e-a07b-9235e5e15f6b
    pub fn expire(&mut self, now: Instant) {
        if let Some(pending) = &mut self.pending {
            if pending.deadline <= now {
                pending.expired = true;
                pending.waiters.clear();
            }
        }
        if self
            .file_download
            .as_ref()
            .is_some_and(|dl| dl.deadline <= now)
        {
            self.file_download = None;
        }
        self.queue.retain(|queued| now < queued.deadline);
    }

    fn alloc_stream_id(&mut self) -> u32 {
        let id = self.next_stream_id;
        self.next_stream_id = self.next_stream_id.wrapping_add(1);
        if self.next_stream_id == 0 {
            self.next_stream_id = 1;
        }
        id
    }

    fn drain_queue(&mut self) {
        while self.pending.is_none() {
            let Some(queued) = self.queue.pop_front() else {
                break;
            };
            if Instant::now() < queued.deadline {
                self.paste(queued.transfer);
            }
        }
    }

    fn remote_file_list(&mut self, files: Vec<FileDescriptor>, clip_data_id: Option<u32>) {
        let Some(file_format) = self.remote_file_format_id else {
            return;
        };
        if self
            .pending
            .as_ref()
            .is_none_or(|pending| pending.format != file_format)
        {
            return;
        }
        let Some(pending) = self.pending.take() else {
            return;
        };
        if pending.expired
            || Instant::now() >= pending.deadline
            || pending.generation != self.generation
            || !self.owns_remote
            || !self.file_transfer_enabled
            || !self.file_transfer_negotiated
        {
            self.drain_queue();
            return;
        }
        if files.is_empty() || files.len() > MAX_LOCAL_FILES {
            self.drain_queue();
            return;
        }
        let mut items = Vec::with_capacity(files.len());
        let mut top_level = Vec::new();
        let mut seen_top = HashSet::new();
        for (idx, descriptor) in files.iter().enumerate() {
            let Ok(index) = i32::try_from(idx) else {
                self.drain_queue();
                return;
            };
            let Some(rel_path) = validate_remote_relative_path(descriptor) else {
                warn!(name = %descriptor.name, "Rejecting remote clipboard file path");
                self.drain_queue();
                return;
            };
            if let Some(Component::Normal(first)) = rel_path.components().next() {
                let first_path = PathBuf::from(first);
                if seen_top.insert(first_path.clone()) {
                    top_level.push(first_path);
                }
            }
            let is_dir = descriptor
                .attributes
                .is_some_and(|attrs| attrs.contains(ClipboardFileAttributes::DIRECTORY));
            items.push(DownloadItem {
                index,
                rel_path,
                is_dir,
            });
        }
        let staging = match TempStagingDir::create() {
            Ok(dir) => dir,
            Err(error) => {
                warn!(%error, "Could not create private staging dir for remote clipboard files");
                self.drain_queue();
                return;
            }
        };
        for item in &items {
            if item.is_dir {
                if let Err(error) = create_dir_all_private(staging.path(), &item.rel_path) {
                    warn!(%error, "Could not create staged directory for remote clipboard files");
                    self.drain_queue();
                    return;
                }
            }
        }
        self.file_download = Some(PendingFileDownload {
            generation: self.generation,
            clip_data_id,
            staging,
            items,
            top_level,
            cursor: 0,
            total_bytes: 0,
            stage: None,
            deadline: Instant::now() + FILE_DOWNLOAD_STEP_TIMEOUT,
            waiters: pending.waiters,
        });
        self.advance_file_download();
        self.drain_queue();
    }

    fn advance_file_download(&mut self) {
        let Some(mut dl) = self.file_download.take() else {
            return;
        };
        while dl.cursor < dl.items.len() && dl.items[dl.cursor].is_dir {
            dl.cursor += 1;
        }
        if dl.cursor >= dl.items.len() {
            let uris: Vec<String> = dl
                .top_level
                .iter()
                .map(|rel| encode_file_uri(&dl.staging.path().join(rel)))
                .collect();
            let uri_list = format!("{}\r\n", uris.join("\r\n")).into_bytes();
            let gnome = format!("copy\n{}", uris.join("\n")).into_bytes();
            self.staging_dir = Some(dl.staging);
            self.cached_uri_list = Some(uri_list.clone());
            self.cached_gnome_copied_files = Some(gnome.clone());
            for transfer in dl.waiters {
                let payload = format_file_paste_payload(transfer.mime_type(), &uri_list, &gnome);
                transfer.finish(payload);
            }
            return;
        }
        let index = dl.items[dl.cursor].index;
        let stream_id = self.alloc_stream_id();
        dl.stage = Some(DownloadStage::Size { stream_id });
        dl.deadline = Instant::now() + FILE_DOWNLOAD_STEP_TIMEOUT;
        let data_id = dl.clip_data_id;
        self.file_download = Some(dl);
        self.proxy
            .send_clipboard_message(ClipboardMessage::SendFileContentsRequest(FileContentsRequest {
                stream_id,
                index,
                flags: FileContentsFlags::SIZE,
                position: 0,
                requested_size: 8,
                data_id,
            }));
    }

    fn file_contents_response(&mut self, response: FileContentsResponse<'static>) {
        let Some(mut dl) = self.file_download.take() else {
            return;
        };
        if dl.generation != self.generation || !self.owns_remote || dl.cursor >= dl.items.len() {
            return;
        }
        let Some(stage) = dl.stage.take() else {
            return;
        };
        match stage {
            DownloadStage::Size { stream_id } => {
                if response.stream_id() != stream_id {
                    dl.stage = Some(DownloadStage::Size { stream_id });
                    self.file_download = Some(dl);
                    return;
                }
                if response.is_error() {
                    return;
                }
                let Ok(size) = response.data_as_size() else {
                    return;
                };
                if dl.total_bytes.saturating_add(size) > MAX_TRANSFER_BYTES as u64 {
                    warn!(size, "Remote clipboard file exceeds transfer size limit");
                    return;
                }
                let Ok(file) = open_staging_file(dl.staging.path(), &dl.items[dl.cursor].rel_path) else {
                    return;
                };
                if size == 0 {
                    drop(file);
                    dl.cursor += 1;
                    self.file_download = Some(dl);
                    self.advance_file_download();
                    return;
                }
                let chunk = size.min(REMOTE_FILE_CHUNK_SIZE as u64) as u32;
                let next_id = self.alloc_stream_id();
                let index = dl.items[dl.cursor].index;
                let data_id = dl.clip_data_id;
                dl.stage = Some(DownloadStage::Range {
                    stream_id: next_id,
                    file,
                    expected_size: size,
                    received: 0,
                });
                dl.deadline = Instant::now() + FILE_DOWNLOAD_STEP_TIMEOUT;
                self.file_download = Some(dl);
                self.proxy
                    .send_clipboard_message(ClipboardMessage::SendFileContentsRequest(FileContentsRequest {
                        stream_id: next_id,
                        index,
                        flags: FileContentsFlags::RANGE,
                        position: 0,
                        requested_size: chunk,
                        data_id,
                    }));
            }
            DownloadStage::Range {
                stream_id,
                mut file,
                expected_size,
                mut received,
            } => {
                if response.stream_id() != stream_id {
                    dl.stage = Some(DownloadStage::Range {
                        stream_id,
                        file,
                        expected_size,
                        received,
                    });
                    self.file_download = Some(dl);
                    return;
                }
                if response.is_error() {
                    return;
                }
                let data = response.data();
                let chunk_len = data.len() as u64;
                if (chunk_len == 0 && received < expected_size)
                    || received.saturating_add(chunk_len) > expected_size
                    || dl.total_bytes.saturating_add(chunk_len) > MAX_TRANSFER_BYTES as u64
                {
                    return;
                }
                if file.write_all(data).is_err() {
                    return;
                }
                received += chunk_len;
                dl.total_bytes += chunk_len;
                if received >= expected_size {
                    drop(file);
                    dl.cursor += 1;
                    self.file_download = Some(dl);
                    self.advance_file_download();
                    return;
                }
                let remaining = expected_size - received;
                let next_chunk = remaining.min(REMOTE_FILE_CHUNK_SIZE as u64) as u32;
                let next_id = self.alloc_stream_id();
                let index = dl.items[dl.cursor].index;
                let data_id = dl.clip_data_id;
                dl.stage = Some(DownloadStage::Range {
                    stream_id: next_id,
                    file,
                    expected_size,
                    received,
                });
                dl.deadline = Instant::now() + FILE_DOWNLOAD_STEP_TIMEOUT;
                self.file_download = Some(dl);
                self.proxy
                    .send_clipboard_message(ClipboardMessage::SendFileContentsRequest(FileContentsRequest {
                        stream_id: next_id,
                        index,
                        flags: FileContentsFlags::RANGE,
                        position: received,
                        requested_size: next_chunk,
                        data_id,
                    }));
            }
        }
    }

    fn remote_data(&mut self, data: Option<Vec<u8>>) {
        let Some(pending) = self.pending.take() else {
            debug!("Discarding an unsolicited clipboard response");
            return;
        };
        if !pending.expired
            && Instant::now() < pending.deadline
            && pending.generation == self.generation
            && self.owns_remote
        {
            let decoded = data.filter(|data| data.len() <= MAX_TRANSFER_BYTES).and_then(|data| {
                let result = match pending.format {
                    ClipboardFormatId::CF_UNICODETEXT => FormatDataResponse::new_data(data.as_slice())
                        .to_unicode_string()
                        .map(String::into_bytes)
                        .map_err(|error| error.to_string()),
                    ClipboardFormatId::CF_DIB => bitmap::dib_to_png(&data).map_err(|error| error.to_string()),
                    ClipboardFormatId::CF_DIBV5 => bitmap::dibv5_to_png(&data).map_err(|error| error.to_string()),
                    _ => return None,
                };
                match result {
                    Ok(data) => Some(data),
                    Err(error) => {
                        warn!(%error, "Could not decode the remote clipboard");
                        None
                    }
                }
            });
            if let Some(data) = &decoded {
                self.loops
                    .record_content(data, ClipboardSource::Remote, crate::native_now_ms());
                self.cache.insert(pending.format, data.clone());
            }
            for transfer in pending.waiters {
                transfer.finish(decoded.clone());
            }
        }
        self.drain_queue();
    }

    fn render_local(&mut self, format: ClipboardFormatId) {
        let result = (|| -> Result<Vec<u8>, String> {
            if self.owns_remote {
                return Err("local clipboard selection was replaced".into());
            }
            let mime = match format {
                ClipboardFormatId::CF_UNICODETEXT => TEXT,
                ClipboardFormatId::CF_DIB | ClipboardFormatId::CF_DIBV5 => PNG,
                _ => return Err("unsupported clipboard format".into()),
            };
            let data = self.os.read(mime)?.ok_or("clipboard format is no longer available")?;
            if MAX_TRANSFER_BYTES < data.len() {
                return Err("clipboard data exceeds the size limit".into());
            }
            // Native APIs suppress our own selection events. This also stops a
            // clipboard manager that republishes recently received content.
            if self
                .loops
                .would_cause_content_loop(&data, ClipboardSource::Local, crate::native_now_ms())
            {
                return Err("clipboard content would echo a recent remote paste".into());
            }
            self.loops
                .record_content(&data, ClipboardSource::Local, crate::native_now_ms());
            match format {
                ClipboardFormatId::CF_UNICODETEXT => {
                    let text = core::str::from_utf8(&data).map_err(|error| error.to_string())?;
                    let units = text.encode_utf16().count().saturating_add(1);
                    if MAX_TRANSFER_BYTES / 2 < units {
                        return Err("encoded clipboard text exceeds the size limit".into());
                    }
                    Ok(FormatDataResponse::new_unicode_string(text).into_data().into_owned())
                }
                ClipboardFormatId::CF_DIB => bitmap::png_to_cf_dib(&data).map_err(|error| error.to_string()),
                ClipboardFormatId::CF_DIBV5 => bitmap::png_to_cf_dibv5(&data).map_err(|error| error.to_string()),
                _ => Err("unsupported clipboard format".into()),
            }
        })();
        let response = match result {
            Ok(data) => FormatDataResponse::new_data(data).into_owned(),
            Err(error) => {
                debug!(%error, "Could not render the local clipboard");
                FormatDataResponse::new_error()
            }
        };
        self.proxy
            .send_clipboard_message(ClipboardMessage::SendFormatData(response));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct MockOs {
        owner: bool,
        offered: Vec<(Vec<String>, u64)>,
        cleared: usize,
    }

    impl OsClipboard for MockOs {
        fn is_owner(&self) -> bool {
            self.owner
        }

        fn mime_types(&self) -> Vec<String> {
            Vec::new()
        }

        fn read(&mut self, _mime: &str) -> Result<Option<Vec<u8>>, String> {
            Ok(None)
        }

        fn offer(&mut self, mimes: &[String], generation: u64) -> Result<(), String> {
            self.owner = true;
            self.offered.push((mimes.to_vec(), generation));
            Ok(())
        }

        fn clear(&mut self) -> Result<(), String> {
            self.owner = false;
            self.cleared += 1;
            Ok(())
        }
    }

    #[derive(Clone, Debug, Default)]
    struct MockProxy {
        messages: Arc<Mutex<Vec<ClipboardMessage>>>,
    }

    impl ClipboardMessageProxy for MockProxy {
        fn send_clipboard_message(&self, message: ClipboardMessage) {
            self.messages.lock().unwrap().push(message);
        }
    }

    #[test]
    fn remote_to_local_file_clipboard_downloads_stages_private_dir_and_cleans_up() {
        let proxy = MockProxy::default();
        let mut worker = Worker::with_file_transfer(MockOs::default(), proxy.clone(), true);
        worker.handle(Command::SetFileTransferNegotiated(true));

        let file_fmt = ClipboardFormat::new(ClipboardFormatId(0xC001)).with_name(ClipboardFormatName::FILE_LIST);
        worker.handle(Command::RemoteCopy(vec![file_fmt]));
        assert_eq!(worker.os.offered.len(), 1);
        let (offered_mimes, generation) = &worker.os.offered[0];
        assert!(offered_mimes.iter().any(|m| m == URI_LIST_MIME));
        assert!(offered_mimes.iter().any(|m| m == GNOME_COPIED_FILES_MIME));

        let uri_result = Arc::new(Mutex::new(None));
        let uri_slot = Arc::clone(&uri_result);
        let gnome_result = Arc::new(Mutex::new(None));
        let gnome_slot = Arc::clone(&gnome_result);

        worker.handle(Command::Paste(Transfer::new(
            URI_LIST_MIME.to_owned(),
            *generation,
            move |data| *uri_slot.lock().unwrap() = data,
        )));
        worker.handle(Command::Paste(Transfer::new(
            GNOME_COPIED_FILES_MIME.to_owned(),
            *generation,
            move |data| *gnome_slot.lock().unwrap() = data,
        )));

        {
            let msgs = proxy.messages.lock().unwrap();
            assert!(matches!(
                msgs.as_slice(),
                [ClipboardMessage::SendInitiatePaste(ClipboardFormatId(0xC001))]
            ));
        }

        let dir_desc = FileDescriptor::new("docs").with_attributes(ClipboardFileAttributes::DIRECTORY);
        let file_desc = FileDescriptor::new("hello world.txt")
            .with_relative_path("docs")
            .with_attributes(ClipboardFileAttributes::NORMAL)
            .with_file_size(11);
        worker.handle(Command::RemoteFileList {
            files: vec![dir_desc, file_desc],
            clip_data_id: Some(7),
        });

        let size_req = match proxy.messages.lock().unwrap().pop().unwrap() {
            ClipboardMessage::SendFileContentsRequest(req) => req,
            other => panic!("expected SIZE FileContentsRequest, got {other:?}"),
        };
        assert_eq!(size_req.index, 1);
        assert_eq!(size_req.flags, FileContentsFlags::SIZE);
        assert_eq!(size_req.data_id, Some(7));

        worker.handle(Command::FileContentsResponse(
            FileContentsResponse::new_size_response(size_req.stream_id, 11),
        ));

        let range_req = match proxy.messages.lock().unwrap().pop().unwrap() {
            ClipboardMessage::SendFileContentsRequest(req) => req,
            other => panic!("expected RANGE FileContentsRequest, got {other:?}"),
        };
        assert_eq!(range_req.index, 1);
        assert_eq!(range_req.flags, FileContentsFlags::RANGE);
        assert_eq!(range_req.position, 0);
        assert_eq!(range_req.requested_size, 11);

        worker.handle(Command::FileContentsResponse(
            FileContentsResponse::new_data_response(range_req.stream_id, b"hello world".to_vec()),
        ));

        let uri_bytes = uri_result.lock().unwrap().clone().expect("uri-list payload");
        let uri_text = String::from_utf8(uri_bytes).unwrap();
        assert!(uri_text.starts_with("file://"));
        assert!(uri_text.trim_end().ends_with("/docs"));

        let gnome_bytes = gnome_result.lock().unwrap().clone().expect("gnome payload");
        let gnome_text = String::from_utf8(gnome_bytes).unwrap();
        assert!(gnome_text.starts_with("copy\nfile://"));

        let staging_path = worker.staging_dir.as_ref().unwrap().path().to_path_buf();
        let mode = fs::metadata(&staging_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        assert_eq!(
            fs::read(staging_path.join("docs").join("hello world.txt")).unwrap(),
            b"hello world"
        );

        worker.os.owner = false;
        worker.handle(Command::LocalChanged);
        assert!(!staging_path.exists());
    }

    #[test]
    fn remote_to_local_rejects_path_traversal_and_disabled_file_transfer() {
        let proxy = MockProxy::default();
        let mut disabled = Worker::with_file_transfer(MockOs::default(), proxy.clone(), false);
        let file_fmt = ClipboardFormat::new(ClipboardFormatId(0xC001)).with_name(ClipboardFormatName::FILE_LIST);
        disabled.handle(Command::RemoteCopy(vec![file_fmt.clone()]));
        assert!(disabled.os.offered.is_empty());

        let mut worker = Worker::with_file_transfer(MockOs::default(), proxy.clone(), true);
        worker.handle(Command::SetFileTransferNegotiated(true));
        worker.handle(Command::RemoteCopy(vec![file_fmt]));
        let generation = worker.os.offered[0].1;

        let received = Arc::new(Mutex::new(Some(vec![1u8])));
        let slot = Arc::clone(&received);
        worker.handle(Command::Paste(Transfer::new(
            URI_LIST_MIME.to_owned(),
            generation,
            move |data| *slot.lock().unwrap() = data,
        )));
        proxy.messages.lock().unwrap().clear();

        worker.handle(Command::RemoteFileList {
            files: vec![FileDescriptor::new("../escape.txt")],
            clip_data_id: None,
        });
        assert!(received.lock().unwrap().is_none());
        assert!(proxy.messages.lock().unwrap().is_empty());
        assert!(worker.staging_dir.is_none());
    }
}
