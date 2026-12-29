use eframe::egui;
use std::{
    collections::VecDeque,
    fs::{File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

pub const LARGE_LOG_THRESHOLD_BYTES: u64 = 4 * 1024 * 1024;
pub const SPARSE_STEP_LINES: usize = 256;
pub const DEFAULT_MAX_INDEX_ENTRIES: usize = 65_536;
pub const DEFAULT_MAX_SEARCH_MATCHES: usize = 10_000;
const SCAN_BUFFER_BYTES: usize = 64 * 1024;
const TAIL_POLL_INTERVAL: Duration = Duration::from_millis(500);
const DEFAULT_WINDOW_SIZE: usize = 200;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LogEncoding {
    #[default]
    Utf8,
    Windows1251,
    Windows1252,
    Ibm866,
    Utf16Le,
    Utf16Be,
}

impl LogEncoding {
    pub const ALL: [Self; 6] = [
        Self::Utf8,
        Self::Windows1251,
        Self::Windows1252,
        Self::Ibm866,
        Self::Utf16Le,
        Self::Utf16Be,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Windows1251 => "Windows-1251",
            Self::Windows1252 => "Windows-1252",
            Self::Ibm866 => "IBM866",
            Self::Utf16Le => "UTF-16 LE",
            Self::Utf16Be => "UTF-16 BE",
        }
    }

    pub fn encoding_rs(self) -> &'static encoding_rs::Encoding {
        match self {
            Self::Utf8 => encoding_rs::UTF_8,
            Self::Windows1251 => encoding_rs::WINDOWS_1251,
            Self::Windows1252 => encoding_rs::WINDOWS_1252,
            Self::Ibm866 => encoding_rs::IBM866,
            Self::Utf16Le => encoding_rs::UTF_16LE,
            Self::Utf16Be => encoding_rs::UTF_16BE,
        }
    }

    pub fn decode_line(self, bytes: &[u8]) -> String {
        let trimmed = strip_crlf_bytes(bytes);
        let (decoded, _, _) = self.encoding_rs().decode(trimmed);
        decoded.into_owned()
    }
}

fn strip_crlf_bytes(mut bytes: &[u8]) -> &[u8] {
    if let Some(rest) = bytes.strip_suffix(b"\n") {
        bytes = rest;
    }
    if let Some(rest) = bytes.strip_suffix(b"\r") {
        bytes = rest;
    }
    bytes
}

pub fn open_nofollow_readonly(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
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
    let file = match options.open(path) {
        Ok(file) => file,
        Err(err) => {
            #[cfg(unix)]
            if err.raw_os_error() == Some(libc::ELOOP) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    crate::i18n::text("msg.2fdbce7f4fe0b3c2"),
                ));
            }
            if std::fs::symlink_metadata(path)
                .is_ok_and(|meta| !meta.is_file() || crate::sftp::local_link(&meta))
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    crate::i18n::text("msg.2fdbce7f4fe0b3c2"),
                ));
            }
            return Err(err);
        }
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() || crate::sftp::local_link(&metadata) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::i18n::text("msg.2fdbce7f4fe0b3c2"),
        ));
    }
    Ok(file)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SparseLineIndex {
    step: usize,
    offsets: Vec<u64>,
    total_lines: usize,
    total_bytes: u64,
    newline_count: usize,
    last_byte_was_newline: bool,
}

impl SparseLineIndex {
    #[allow(dead_code)]
    pub fn step(&self) -> usize {
        self.step
    }

    pub fn total_lines(&self) -> usize {
        self.total_lines
    }

    pub fn total_bytes(&self) -> u64 {
        self.total_bytes
    }

    #[allow(dead_code)]
    pub fn index_entry_count(&self) -> usize {
        self.offsets.len()
    }

    pub fn build_from_reader(
        reader: &mut (impl Read + Seek),
        max_index_entries: usize,
    ) -> io::Result<Self> {
        let mut index = Self {
            step: SPARSE_STEP_LINES,
            offsets: vec![0u64],
            total_lines: 0,
            total_bytes: 0,
            newline_count: 0,
            last_byte_was_newline: true,
        };
        index.append_from_reader(reader, max_index_entries)?;
        Ok(index)
    }

    pub fn append_from_reader(
        &mut self,
        reader: &mut (impl Read + Seek),
        max_index_entries: usize,
    ) -> io::Result<u64> {
        let cap = max_index_entries.max(2);
        if self.step == 0 {
            self.step = SPARSE_STEP_LINES;
        }
        if self.offsets.is_empty() {
            self.offsets.push(0);
            self.last_byte_was_newline = true;
        }

        let start_pos = self.total_bytes;
        reader.seek(SeekFrom::Start(start_pos))?;

        let mut buf = vec![0u8; SCAN_BUFFER_BYTES];
        let mut pos = start_pos;

        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            for &b in &buf[..n] {
                pos += 1;
                if b == b'\n' {
                    self.newline_count += 1;
                    self.last_byte_was_newline = true;
                    if self.newline_count % self.step == 0 {
                        if self.offsets.len() >= cap {
                            let mut compacted = Vec::with_capacity(self.offsets.len() / 2 + 1);
                            for (idx, &off) in self.offsets.iter().enumerate() {
                                if idx % 2 == 0 {
                                    compacted.push(off);
                                }
                            }
                            self.offsets = compacted;
                            self.step = self.step.saturating_mul(2);
                        }
                        if self.newline_count % self.step == 0 {
                            self.offsets.push(pos);
                        }
                    }
                } else {
                    self.last_byte_was_newline = false;
                }
            }
        }

        self.total_bytes = pos;
        self.total_lines = if pos == 0 {
            0
        } else if self.last_byte_was_newline {
            self.newline_count
        } else {
            self.newline_count + 1
        };

        Ok(pos.saturating_sub(start_pos))
    }

    #[allow(dead_code)]
    pub fn read_window(
        &self,
        reader: &mut (impl Read + Seek),
        start_line: usize,
        count: usize,
    ) -> io::Result<Vec<String>> {
        self.read_window_with_encoding(reader, start_line, count, LogEncoding::Utf8)
    }

    pub fn read_window_with_encoding(
        &self,
        reader: &mut (impl Read + Seek),
        start_line: usize,
        count: usize,
        encoding: LogEncoding,
    ) -> io::Result<Vec<String>> {
        if count == 0 || start_line >= self.total_lines || self.offsets.is_empty() {
            return Ok(Vec::new());
        }

        let step = self.step.max(1);
        let anchor_idx = (start_line / step).min(self.offsets.len() - 1);
        let anchor_line = anchor_idx * step;
        let anchor_offset = self.offsets[anchor_idx];

        reader.seek(SeekFrom::Start(anchor_offset))?;
        let mut buf_reader = BufReader::with_capacity(SCAN_BUFFER_BYTES, reader);
        let mut raw_line = Vec::with_capacity(256);

        let skip = start_line.saturating_sub(anchor_line);
        for _ in 0..skip {
            raw_line.clear();
            let read = buf_reader.read_until(b'\n', &mut raw_line)?;
            if read == 0 {
                return Ok(Vec::new());
            }
        }

        let mut lines = Vec::with_capacity(count.min(self.total_lines - start_line));
        for _ in 0..count {
            raw_line.clear();
            let read = buf_reader.read_until(b'\n', &mut raw_line)?;
            if read == 0 {
                break;
            }
            lines.push(encoding.decode_line(&raw_line));
        }
        Ok(lines)
    }

    #[allow(dead_code)]
    pub fn read_tail(
        &self,
        reader: &mut (impl Read + Seek),
        count: usize,
        encoding: LogEncoding,
    ) -> io::Result<Vec<String>> {
        let start = self.total_lines.saturating_sub(count);
        self.read_window_with_encoding(reader, start, count, encoding)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamingSearchResult {
    pub query: String,
    pub matches: Vec<usize>,
    pub truncated: bool,
}

pub fn search_reader_streaming(
    reader: impl Read,
    query: &str,
    encoding: LogEncoding,
    max_matches: usize,
    cancel: &AtomicBool,
) -> io::Result<StreamingSearchResult> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(StreamingSearchResult {
            query: String::new(),
            matches: Vec::new(),
            truncated: false,
        });
    }
    let needle = trimmed.to_lowercase();
    let cap = max_matches.max(1);
    let mut buf_reader = BufReader::with_capacity(SCAN_BUFFER_BYTES, reader);
    let mut raw_line = Vec::with_capacity(256);
    let mut matches = Vec::new();
    let mut truncated = false;
    let mut line_idx = 0usize;

    loop {
        if line_idx % 512 == 0 && cancel.load(Ordering::Relaxed) {
            break;
        }
        raw_line.clear();
        let n = buf_reader.read_until(b'\n', &mut raw_line)?;
        if n == 0 {
            break;
        }
        let decoded = encoding.decode_line(&raw_line);
        if decoded.to_lowercase().contains(&needle) {
            if matches.len() < cap {
                matches.push(line_idx);
            } else {
                truncated = true;
                break;
            }
        }
        line_idx += 1;
    }

    Ok(StreamingSearchResult {
        query: trimmed.to_owned(),
        matches,
        truncated,
    })
}

pub fn search_file_streaming(
    path: &Path,
    query: &str,
    encoding: LogEncoding,
    max_matches: usize,
    cancel: &AtomicBool,
) -> io::Result<StreamingSearchResult> {
    let file = open_nofollow_readonly(path)?;
    search_reader_streaming(file, query, encoding, max_matches, cancel)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileSnapshot {
    pub len: u64,
    pub modified: Option<SystemTime>,
}

impl FileSnapshot {
    pub fn from_file(file: &File) -> io::Result<Self> {
        let meta = file.metadata()?;
        Ok(Self {
            len: meta.len(),
            modified: meta.modified().ok(),
        })
    }

    #[allow(dead_code)]
    pub fn from_path(path: &Path) -> io::Result<Self> {
        let meta = std::fs::symlink_metadata(path)?;
        if !meta.is_file() || crate::sftp::local_link(&meta) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                crate::i18n::text("msg.2fdbce7f4fe0b3c2"),
            ));
        }
        Ok(Self {
            len: meta.len(),
            modified: meta.modified().ok(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileChangeStatus {
    Unchanged,
    Appended {
        #[allow(dead_code)]
        new_len: u64,
    },
    ModifiedConflict {
        #[allow(dead_code)]
        old_len: u64,
        #[allow(dead_code)]
        new_len: u64,
    },
    Missing,
}

pub fn detect_file_change(path: &Path, previous: &FileSnapshot) -> FileChangeStatus {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return FileChangeStatus::Missing;
    };
    if !meta.is_file() || crate::sftp::local_link(&meta) {
        return FileChangeStatus::Missing;
    }
    let new_len = meta.len();
    let new_modified = meta.modified().ok();
    if new_len < previous.len {
        return FileChangeStatus::ModifiedConflict {
            old_len: previous.len,
            new_len,
        };
    }
    if new_len > previous.len {
        return FileChangeStatus::Appended { new_len };
    }
    if new_modified != previous.modified {
        return FileChangeStatus::ModifiedConflict {
            old_len: previous.len,
            new_len,
        };
    }
    FileChangeStatus::Unchanged
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingScrollTarget {
    End,
    Line(usize),
}

pub fn compute_scroll_offset_for_target(
    target: PendingScrollTarget,
    total_lines: usize,
    row_stride: f32,
    viewport_height: f32,
) -> f32 {
    if total_lines == 0 || row_stride <= 0.0 {
        return 0.0;
    }
    let total_height = (total_lines as f32) * row_stride;
    let max_offset = (total_height - viewport_height.max(row_stride)).max(0.0);
    match target {
        PendingScrollTarget::End => max_offset,
        PendingScrollTarget::Line(line_idx) => {
            let clamped = line_idx.min(total_lines.saturating_sub(1));
            let line_y = (clamped as f32) * row_stride;
            (line_y - viewport_height * 0.25).clamp(0.0, max_offset)
        }
    }
}

enum WorkerCmd {
    Open {
        generation: u64,
        path: PathBuf,
        encoding: LogEncoding,
        from_end: bool,
        window_size: usize,
    },
    ReadWindow {
        generation: u64,
        start_line: usize,
        window_size: usize,
        encoding: LogEncoding,
    },
    SetTailFollow {
        generation: u64,
        enabled: bool,
        window_size: usize,
        encoding: LogEncoding,
    },
    PollOnce {
        generation: u64,
        tail_follow: bool,
        window_size: usize,
        encoding: LogEncoding,
    },
}

enum WorkerEvent {
    Opened {
        generation: u64,
        index: SparseLineIndex,
        snapshot: FileSnapshot,
        window_start: usize,
        lines: Vec<String>,
        scroll_to_end: bool,
    },
    WindowLoaded {
        generation: u64,
        window_start: usize,
        lines: Vec<String>,
    },
    TailAppended {
        generation: u64,
        index: SparseLineIndex,
        snapshot: FileSnapshot,
        window_start: Option<usize>,
        lines: Option<Vec<String>>,
        scroll_to_end: bool,
    },
    ConflictDetected {
        generation: u64,
    },
    SearchFinished {
        generation: u64,
        search_seq: u64,
        result: StreamingSearchResult,
    },
    Error {
        generation: u64,
        message: String,
    },
}

fn emit_worker_event(
    tx: &crate::ui_widgets::WakeSender<WorkerEvent>,
    repaint_ctx: &Arc<Mutex<Option<egui::Context>>>,
    event: WorkerEvent,
) {
    let _ = tx.send(event);
    if let Ok(guard) = repaint_ctx.lock() {
        if let Some(ctx) = guard.as_ref() {
            ctx.request_repaint();
        }
    }
}

struct WorkerState {
    generation: u64,
    path: Option<PathBuf>,
    index: SparseLineIndex,
    snapshot: Option<FileSnapshot>,
    tail_follow: bool,
    encoding: LogEncoding,
    window_size: usize,
    conflict: bool,
}

impl WorkerState {
    fn new() -> Self {
        Self {
            generation: 0,
            path: None,
            index: SparseLineIndex::default(),
            snapshot: None,
            tail_follow: false,
            encoding: LogEncoding::Utf8,
            window_size: DEFAULT_WINDOW_SIZE,
            conflict: false,
        }
    }

    fn poll_tail(
        &mut self,
        follow: bool,
        window_size: usize,
        encoding: LogEncoding,
        tx: &crate::ui_widgets::WakeSender<WorkerEvent>,
        repaint_ctx: &Arc<Mutex<Option<egui::Context>>>,
    ) {
        let (Some(path), Some(prev)) = (self.path.as_ref(), self.snapshot.as_ref()) else {
            return;
        };
        match detect_file_change(path, prev) {
            FileChangeStatus::Unchanged => {}
            FileChangeStatus::Appended { .. } => {
                if !follow {
                    self.conflict = true;
                    emit_worker_event(
                        tx,
                        repaint_ctx,
                        WorkerEvent::ConflictDetected {
                            generation: self.generation,
                        },
                    );
                    return;
                }
                match open_nofollow_readonly(path).and_then(|mut file| {
                    let snapshot = FileSnapshot::from_file(&file)?;
                    self.index
                        .append_from_reader(&mut file, DEFAULT_MAX_INDEX_ENTRIES)?;
                    let start = self.index.total_lines().saturating_sub(window_size.max(50));
                    let lines = self.index.read_window_with_encoding(
                        &mut file,
                        start,
                        window_size.max(50),
                        encoding,
                    )?;
                    Ok((snapshot, start, lines))
                }) {
                    Ok((snapshot, start, lines)) => {
                        self.snapshot = Some(snapshot.clone());
                        emit_worker_event(
                            tx,
                            repaint_ctx,
                            WorkerEvent::TailAppended {
                                generation: self.generation,
                                index: self.index.clone(),
                                snapshot,
                                window_start: Some(start),
                                lines: Some(lines),
                                scroll_to_end: true,
                            },
                        );
                    }
                    Err(err) => {
                        emit_worker_event(
                            tx,
                            repaint_ctx,
                            WorkerEvent::Error {
                                generation: self.generation,
                                message: err.to_string(),
                            },
                        );
                    }
                }
            }
            FileChangeStatus::ModifiedConflict { .. } | FileChangeStatus::Missing => {
                self.conflict = true;
                emit_worker_event(
                    tx,
                    repaint_ctx,
                    WorkerEvent::ConflictDetected {
                        generation: self.generation,
                    },
                );
            }
        }
    }
}

fn spawn_log_worker(
    repaint_ctx: Arc<Mutex<Option<egui::Context>>>,
) -> io::Result<(Sender<WorkerCmd>, Receiver<WorkerEvent>, crate::ui_widgets::WakeSender<WorkerEvent>)> {
    let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCmd>();
    let (event_tx, event_rx) = mpsc::channel::<WorkerEvent>();
    let wake_tx = crate::ui_widgets::WakeSender::new(event_tx);
    let worker_tx = wake_tx.clone();

    thread::Builder::new()
        .name("quasar-large-log-worker".into())
        .spawn(move || {
            let mut state = WorkerState::new();
            let mut pending: VecDeque<WorkerCmd> = VecDeque::new();

            loop {
                let next_cmd = if let Some(cmd) = pending.pop_front() {
                    Some(cmd)
                } else if state.tail_follow && state.path.is_some() && !state.conflict {
                    match cmd_rx.recv_timeout(TAIL_POLL_INTERVAL) {
                        Ok(cmd) => Some(cmd),
                        Err(RecvTimeoutError::Timeout) => {
                            let ws = state.window_size;
                            let enc = state.encoding;
                            state.poll_tail(true, ws, enc, &worker_tx, &repaint_ctx);
                            None
                        }
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                } else {
                    match cmd_rx.recv() {
                        Ok(cmd) => Some(cmd),
                        Err(_) => break,
                    }
                };

                while let Ok(extra) = cmd_rx.try_recv() {
                    pending.push_back(extra);
                }

                let Some(mut cmd) = next_cmd else {
                    continue;
                };

                if let WorkerCmd::ReadWindow { generation, .. } = cmd {
                    while let Some(WorkerCmd::ReadWindow {
                        generation: next_gen,
                        ..
                    }) = pending.front()
                    {
                        if *next_gen == generation {
                            if let Some(newer) = pending.pop_front() {
                                cmd = newer;
                            }
                        } else {
                            break;
                        }
                    }
                }

                match cmd {
                    WorkerCmd::Open {
                        generation,
                        path,
                        encoding,
                        from_end,
                        window_size,
                    } => {
                        state.generation = generation;
                        state.path = Some(path.clone());
                        state.encoding = encoding;
                        state.window_size = window_size.max(50);
                        state.tail_follow = from_end;
                        state.conflict = false;
                        state.snapshot = None;
                        state.index = SparseLineIndex::default();

                        match open_nofollow_readonly(&path).and_then(|mut file| {
                            let snapshot = FileSnapshot::from_file(&file)?;
                            let index = SparseLineIndex::build_from_reader(
                                &mut file,
                                DEFAULT_MAX_INDEX_ENTRIES,
                            )?;
                            let ws = window_size.max(50);
                            let start = if from_end {
                                index.total_lines().saturating_sub(ws)
                            } else {
                                0
                            };
                            let lines = index.read_window_with_encoding(
                                &mut file,
                                start,
                                ws,
                                encoding,
                            )?;
                            Ok((index, snapshot, start, lines))
                        }) {
                            Ok((index, snapshot, start, lines)) => {
                                state.index = index.clone();
                                state.snapshot = Some(snapshot.clone());
                                emit_worker_event(
                                    &worker_tx,
                                    &repaint_ctx,
                                    WorkerEvent::Opened {
                                        generation,
                                        index,
                                        snapshot,
                                        window_start: start,
                                        lines,
                                        scroll_to_end: from_end,
                                    },
                                );
                            }
                            Err(err) => {
                                state.path = None;
                                emit_worker_event(
                                    &worker_tx,
                                    &repaint_ctx,
                                    WorkerEvent::Error {
                                        generation,
                                        message: err.to_string(),
                                    },
                                );
                            }
                        }
                    }
                    WorkerCmd::ReadWindow {
                        generation,
                        start_line,
                        window_size,
                        encoding,
                    } => {
                        if generation != state.generation {
                            continue;
                        }
                        state.encoding = encoding;
                        state.window_size = window_size.max(50);
                        let Some(path) = state.path.as_ref() else {
                            continue;
                        };
                        match open_nofollow_readonly(path).and_then(|mut file| {
                            state.index.read_window_with_encoding(
                                &mut file,
                                start_line,
                                window_size.max(50),
                                encoding,
                            )
                        }) {
                            Ok(lines) => {
                                emit_worker_event(
                                    &worker_tx,
                                    &repaint_ctx,
                                    WorkerEvent::WindowLoaded {
                                        generation,
                                        window_start: start_line,
                                        lines,
                                    },
                                );
                            }
                            Err(err) => {
                                emit_worker_event(
                                    &worker_tx,
                                    &repaint_ctx,
                                    WorkerEvent::Error {
                                        generation,
                                        message: err.to_string(),
                                    },
                                );
                            }
                        }
                    }
                    WorkerCmd::SetTailFollow {
                        generation,
                        enabled,
                        window_size,
                        encoding,
                    } => {
                        if generation != state.generation {
                            continue;
                        }
                        state.tail_follow = enabled;
                        state.window_size = window_size.max(50);
                        state.encoding = encoding;
                        if enabled && !state.conflict {
                            state.poll_tail(true, window_size, encoding, &worker_tx, &repaint_ctx);
                        }
                    }
                    WorkerCmd::PollOnce {
                        generation,
                        tail_follow,
                        window_size,
                        encoding,
                    } => {
                        if generation != state.generation || state.conflict {
                            continue;
                        }
                        state.poll_tail(
                            tail_follow,
                            window_size,
                            encoding,
                            &worker_tx,
                            &repaint_ctx,
                        );
                    }
                }
            }
        })?;

    Ok((cmd_tx, event_rx, wake_tx))
}

pub struct LargeLogViewer {
    pub path: Option<PathBuf>,
    pub index: SparseLineIndex,
    pub encoding: LogEncoding,
    pub from_end: bool,
    pub tail_follow: bool,
    pub snapshot: Option<FileSnapshot>,
    pub conflict_detected: bool,
    pub window_start: usize,
    pub window_size: usize,
    pub cached_lines: Vec<String>,
    pub error: String,
    pub search_query: String,
    generation: u64,
    loading: bool,
    pending_scroll: Option<PendingScrollTarget>,
    pending_window_request: Option<(usize, usize)>,
    last_nonfollow_poll: Option<Instant>,
    search_seq: u64,
    search_in_flight: bool,
    search_cancel: Arc<AtomicBool>,
    last_searched_query: String,
    search_matches: Vec<usize>,
    #[allow(dead_code)]
    search_truncated: bool,
    search_cursor: Option<usize>,
    cmd_tx: Option<Sender<WorkerCmd>>,
    event_rx: Option<Receiver<WorkerEvent>>,
    event_tx: Option<crate::ui_widgets::WakeSender<WorkerEvent>>,
    repaint_ctx: Arc<Mutex<Option<egui::Context>>>,
}

impl Default for LargeLogViewer {
    fn default() -> Self {
        Self {
            path: None,
            index: SparseLineIndex::default(),
            encoding: LogEncoding::Utf8,
            from_end: false,
            tail_follow: false,
            snapshot: None,
            conflict_detected: false,
            window_start: 0,
            window_size: DEFAULT_WINDOW_SIZE,
            cached_lines: Vec::new(),
            error: String::new(),
            search_query: String::new(),
            generation: 0,
            loading: false,
            pending_scroll: None,
            pending_window_request: None,
            last_nonfollow_poll: None,
            search_seq: 0,
            search_in_flight: false,
            search_cancel: Arc::new(AtomicBool::new(false)),
            last_searched_query: String::new(),
            search_matches: Vec::new(),
            search_truncated: false,
            search_cursor: None,
            cmd_tx: None,
            event_rx: None,
            event_tx: None,
            repaint_ctx: Arc::new(Mutex::new(None)),
        }
    }
}

impl Drop for LargeLogViewer {
    fn drop(&mut self) {
        self.search_cancel.store(true, Ordering::Relaxed);
        self.cmd_tx = None;
    }
}

impl LargeLogViewer {
    fn ensure_worker(&mut self) -> io::Result<()> {
        if self.cmd_tx.is_some() {
            return Ok(());
        }
        let (cmd_tx, event_rx, event_tx) = spawn_log_worker(Arc::clone(&self.repaint_ctx))?;
        self.cmd_tx = Some(cmd_tx);
        self.event_rx = Some(event_rx);
        self.event_tx = Some(event_tx);
        Ok(())
    }

    pub fn open(&mut self, path: PathBuf, from_end: bool) -> io::Result<()> {
        self.ensure_worker()?;
        self.search_cancel.store(true, Ordering::Relaxed);
        self.generation = self.generation.wrapping_add(1);
        let window_size = if self.window_size == 0 {
            DEFAULT_WINDOW_SIZE
        } else {
            self.window_size
        };
        self.path = Some(path.clone());
        self.index = SparseLineIndex::default();
        self.from_end = from_end;
        self.tail_follow = from_end;
        self.snapshot = None;
        self.conflict_detected = false;
        self.window_start = 0;
        self.window_size = window_size;
        self.cached_lines.clear();
        self.error.clear();
        self.loading = true;
        self.pending_scroll = if from_end {
            Some(PendingScrollTarget::End)
        } else {
            None
        };
        self.pending_window_request = None;
        self.last_nonfollow_poll = Some(Instant::now());
        self.search_in_flight = false;
        self.search_matches.clear();
        self.search_truncated = false;
        self.search_cursor = None;
        self.last_searched_query.clear();

        if let Some(tx) = self.cmd_tx.as_ref() {
            tx.send(WorkerCmd::Open {
                generation: self.generation,
                path,
                encoding: self.encoding,
                from_end,
                window_size,
            })
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "log worker stopped"))?;
        }
        Ok(())
    }

    pub fn reload_window(&mut self, start_line: usize) {
        let window_size = self.window_size.max(50);
        self.request_window_sized(start_line, window_size);
    }

    fn request_window_sized(&mut self, start_line: usize, window_size: usize) {
        if self.path.is_none() || self.loading {
            return;
        }
        let ws = window_size.max(50);
        if self.pending_window_request == Some((start_line, ws)) {
            return;
        }
        self.pending_window_request = Some((start_line, ws));
        if let Some(tx) = self.cmd_tx.as_ref() {
            let _ = tx.send(WorkerCmd::ReadWindow {
                generation: self.generation,
                start_line,
                window_size: ws,
                encoding: self.encoding,
            });
        }
    }

    pub fn jump_to_end(&mut self) {
        self.pending_scroll = Some(PendingScrollTarget::End);
        let ws = self.window_size.max(50);
        let start = self.index.total_lines().saturating_sub(ws);
        self.request_window_sized(start, ws);
    }

    pub fn jump_to_line(&mut self, line_idx: usize) {
        if self.tail_follow {
            self.tail_follow = false;
            if let Some(tx) = self.cmd_tx.as_ref() {
                let _ = tx.send(WorkerCmd::SetTailFollow {
                    generation: self.generation,
                    enabled: false,
                    window_size: self.window_size.max(50),
                    encoding: self.encoding,
                });
            }
        }
        self.pending_scroll = Some(PendingScrollTarget::Line(line_idx));
        let ws = self.window_size.max(50);
        let start = line_idx.saturating_sub(ws / 4);
        self.request_window_sized(start, ws);
    }

    pub fn start_search(&mut self) {
        let query = self.search_query.trim().to_owned();
        if query.is_empty() {
            self.clear_search();
            return;
        }
        let Some(path) = self.path.clone() else {
            return;
        };
        if self.ensure_worker().is_err() {
            return;
        }
        let Some(event_tx) = self.event_tx.clone() else {
            return;
        };

        self.search_cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.search_cancel = Arc::clone(&cancel);
        self.search_seq = self.search_seq.wrapping_add(1);
        let seq = self.search_seq;
        let generation = self.generation;
        let encoding = self.encoding;
        let repaint_ctx = Arc::clone(&self.repaint_ctx);

        self.search_in_flight = true;
        self.last_searched_query = query.clone();
        self.search_matches.clear();
        self.search_truncated = false;
        self.search_cursor = None;

        if let Err(err) = thread::Builder::new()
            .name("quasar-large-log-search".into())
            .spawn(move || {
                match search_file_streaming(
                    &path,
                    &query,
                    encoding,
                    DEFAULT_MAX_SEARCH_MATCHES,
                    &cancel,
                ) {
                    Ok(result) => {
                        if !cancel.load(Ordering::Relaxed) {
                            emit_worker_event(
                                &event_tx,
                                &repaint_ctx,
                                WorkerEvent::SearchFinished {
                                    generation,
                                    search_seq: seq,
                                    result,
                                },
                            );
                        }
                    }
                    Err(err) => {
                        if !cancel.load(Ordering::Relaxed) {
                            emit_worker_event(
                                &event_tx,
                                &repaint_ctx,
                                WorkerEvent::Error {
                                    generation,
                                    message: err.to_string(),
                                },
                            );
                        }
                    }
                }
            })
        {
            self.search_in_flight = false;
            self.error = err.to_string();
        }
    }

    pub fn clear_search(&mut self) {
        self.search_cancel.store(true, Ordering::Relaxed);
        self.search_query.clear();
        self.last_searched_query.clear();
        self.search_in_flight = false;
        self.search_matches.clear();
        self.search_truncated = false;
        self.search_cursor = None;
    }

    pub fn jump_next_match(&mut self) {
        if self.search_matches.is_empty() {
            return;
        }
        let next = match self.search_cursor {
            Some(idx) => (idx + 1) % self.search_matches.len(),
            None => 0,
        };
        self.search_cursor = Some(next);
        let line = self.search_matches[next];
        self.jump_to_line(line);
    }

    pub fn jump_prev_match(&mut self) {
        if self.search_matches.is_empty() {
            return;
        }
        let prev = match self.search_cursor {
            Some(0) | None => self.search_matches.len() - 1,
            Some(idx) => idx - 1,
        };
        self.search_cursor = Some(prev);
        let line = self.search_matches[prev];
        self.jump_to_line(line);
    }

    #[allow(dead_code)]
    pub fn is_loading(&self) -> bool {
        self.loading
    }

    #[allow(dead_code)]
    pub fn is_searching(&self) -> bool {
        self.search_in_flight
    }

    #[allow(dead_code)]
    pub fn search_matches(&self) -> &[usize] {
        &self.search_matches
    }

    fn drain_events(&mut self) {
        let mut received = Vec::new();
        if let Some(rx) = self.event_rx.as_ref() {
            loop {
                match rx.try_recv() {
                    Ok(ev) => received.push(ev),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        self.loading = false;
                        self.search_in_flight = false;
                        break;
                    }
                }
            }
        }
        for ev in received {
            match ev {
                WorkerEvent::Opened {
                    generation,
                    index,
                    snapshot,
                    window_start,
                    lines,
                    scroll_to_end,
                } => {
                    if generation != self.generation {
                        continue;
                    }
                    self.index = index;
                    self.snapshot = Some(snapshot);
                    self.window_start = window_start;
                    self.cached_lines = lines;
                    self.loading = false;
                    self.conflict_detected = false;
                    self.pending_window_request = None;
                    self.error.clear();
                    if scroll_to_end {
                        self.pending_scroll = Some(PendingScrollTarget::End);
                    }
                }
                WorkerEvent::WindowLoaded {
                    generation,
                    window_start,
                    lines,
                } => {
                    if generation != self.generation {
                        continue;
                    }
                    self.window_start = window_start;
                    self.cached_lines = lines;
                    self.pending_window_request = None;
                    self.error.clear();
                }
                WorkerEvent::TailAppended {
                    generation,
                    index,
                    snapshot,
                    window_start,
                    lines,
                    scroll_to_end,
                } => {
                    if generation != self.generation {
                        continue;
                    }
                    self.index = index;
                    self.snapshot = Some(snapshot);
                    if let (Some(ws), Some(new_lines)) = (window_start, lines) {
                        self.window_start = ws;
                        self.cached_lines = new_lines;
                        self.pending_window_request = None;
                    }
                    if scroll_to_end && self.tail_follow {
                        self.pending_scroll = Some(PendingScrollTarget::End);
                    }
                }
                WorkerEvent::ConflictDetected { generation } => {
                    if generation != self.generation {
                        continue;
                    }
                    self.conflict_detected = true;
                }
                WorkerEvent::SearchFinished {
                    generation,
                    search_seq,
                    result,
                } => {
                    if generation != self.generation || search_seq != self.search_seq {
                        continue;
                    }
                    self.search_in_flight = false;
                    self.last_searched_query = result.query;
                    self.search_matches = result.matches;
                    self.search_truncated = result.truncated;
                    if let Some(&first_line) = self.search_matches.first() {
                        self.search_cursor = Some(0);
                        self.jump_to_line(first_line);
                    } else {
                        self.search_cursor = None;
                    }
                }
                WorkerEvent::Error {
                    generation,
                    message,
                } => {
                    if generation != self.generation {
                        continue;
                    }
                    self.loading = false;
                    self.search_in_flight = false;
                    self.pending_window_request = None;
                    self.error = message;
                }
            }
        }
    }

    pub fn poll_changes(&mut self) {
        self.drain_events();
        if self.loading || self.conflict_detected || self.path.is_none() || self.tail_follow {
            return;
        }
        let now = Instant::now();
        let should_poll = self
            .last_nonfollow_poll
            .is_none_or(|prev| now.duration_since(prev) >= TAIL_POLL_INTERVAL);
        if should_poll {
            self.last_nonfollow_poll = Some(now);
            if let Some(tx) = self.cmd_tx.as_ref() {
                let _ = tx.send(WorkerCmd::PollOnce {
                    generation: self.generation,
                    tail_follow: false,
                    window_size: self.window_size.max(50),
                    encoding: self.encoding,
                });
            }
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui) {
        if let Ok(mut guard) = self.repaint_ctx.lock() {
            if guard.is_none() {
                *guard = Some(ui.ctx().clone());
            }
        }
        self.drain_events();

        ui.horizontal_wrapped(|ui| {
            crate::ui_widgets::field_label(ui, crate::i18n::text("msg.a2aa5eb2e96fd68d"));
            egui::ComboBox::from_id_salt("large-log-encoding")
                .selected_text(self.encoding.label())
                .show_ui(ui, |ui| {
                    for enc in LogEncoding::ALL {
                        if ui
                            .selectable_value(&mut self.encoding, enc, enc.label())
                            .changed()
                        {
                            self.pending_window_request = None;
                            self.reload_window(self.window_start);
                            if !self.last_searched_query.is_empty() {
                                self.start_search();
                            }
                        }
                    }
                });
            if ui
                .checkbox(
                    &mut self.tail_follow,
                    crate::i18n::text("msg.bc7962a88983f16f"),
                )
                .changed()
            {
                if let Some(tx) = self.cmd_tx.as_ref() {
                    let _ = tx.send(WorkerCmd::SetTailFollow {
                        generation: self.generation,
                        enabled: self.tail_follow,
                        window_size: self.window_size.max(50),
                        encoding: self.encoding,
                    });
                }
                if self.tail_follow {
                    self.jump_to_end();
                }
            }
            if ui
                .button(crate::i18n::text("msg.6475c3d53567ddb2"))
                .clicked()
            {
                self.jump_to_end();
            }
            ui.small(crate::tr_format!(
                "msg.fd48c98043407982",
                lines = self.index.total_lines(),
                bytes = self.index.total_bytes()
            ));
            ui.small(crate::i18n::text("msg.2e4100d3ffb26b19"));
            if self.loading {
                ui.spinner();
                ui.small(crate::i18n::text("msg.db491ef5033fe069"));
            }
        });

        ui.add_space(crate::ui_widgets::GAP);

        ui.horizontal(|ui| {
            crate::ui_widgets::field_label(ui, crate::i18n::text("msg.fb09874d384f588d"));
            ui.small(crate::i18n::text("msg.a2c43738bfc6f244"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(
                        !self.search_query.trim().is_empty() && self.path.is_some(),
                        egui::Button::new(crate::i18n::text("msg.be6156b8e4de367a")),
                    )
                    .clicked()
                {
                    self.start_search();
                }
                let input_w = ui.available_width().max(80.0);
                let resp = crate::ui_widgets::pasteable_singleline_with_id(
                    ui,
                    ui.next_auto_id(),
                    egui::TextEdit::singleline(&mut self.search_query)
                        .desired_width(input_w)
                        .hint_text(crate::i18n::text("msg.fb09874d384f588d")),
                );
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    self.start_search();
                }
            });
        });

        if self.search_in_flight || !self.last_searched_query.is_empty() {
            ui.horizontal_wrapped(|ui| {
                if self.search_in_flight {
                    ui.spinner();
                    ui.small(crate::i18n::text("msg.cf30e3d134934d1a"));
                } else if self.search_matches.is_empty() {
                    ui.small(crate::i18n::text("msg.74ebc564da570583"));
                } else {
                    ui.small(crate::tr_format!(
                        "msg.065287e716b13582",
                        self.search_matches.len()
                    ));
                    if ui
                        .small_button(crate::i18n::text("msg.bff46c40e8c2b430"))
                        .clicked()
                    {
                        self.jump_prev_match();
                    }
                    if ui
                        .small_button(crate::i18n::text("msg.7a5ce21fed831208"))
                        .clicked()
                    {
                        self.jump_next_match();
                    }
                }
                if ui
                    .small_button(crate::i18n::text("msg.8965271d3c97c79d"))
                    .clicked()
                {
                    self.clear_search();
                }
            });
        }

        if self.conflict_detected {
            ui.horizontal(|ui| {
                ui.colored_label(
                    egui::Color32::from_rgb(240, 190, 80),
                    crate::i18n::text("msg.9ce292415ce479fa"),
                );
                if ui
                    .small_button(crate::i18n::text("msg.b56f4a4bc02f93f4"))
                    .clicked()
                {
                    if let Some(path) = self.path.clone() {
                        let _ = self.open(path, self.tail_follow);
                    }
                }
            });
        }

        if !self.error.is_empty() {
            ui.colored_label(egui::Color32::LIGHT_RED, &self.error);
        }

        let total = self.index.total_lines();
        let row_height = ui.text_style_height(&egui::TextStyle::Monospace) + 3.0;
        let row_stride = row_height + ui.spacing().item_spacing.y;
        let mut requested_window: Option<(usize, usize)> = None;
        let active_match_line = self
            .search_cursor
            .and_then(|idx| self.search_matches.get(idx).copied());

        let mut scroll_area = egui::ScrollArea::vertical()
            .id_salt("large-log-viewer-rows")
            .auto_shrink([false, false]);
        if total > 0 {
            if let Some(target) = self.pending_scroll.take() {
                let offset = compute_scroll_offset_for_target(
                    target,
                    total,
                    row_stride,
                    ui.available_height(),
                );
                scroll_area = scroll_area.vertical_scroll_offset(offset);
            }
        }

        let window_start = self.window_start;
        let cached_len = self.cached_lines.len();
        let window_size = self.window_size.max(50);

        scroll_area.show_rows(ui, row_height, total, |ui, range| {
            if range.start < window_start || range.end > window_start.saturating_add(cached_len) {
                let padded_start = range.start.saturating_sub(window_size / 4);
                let needed = window_size.max(range.len().saturating_mul(2));
                requested_window = Some((padded_start, needed));
            }
            for line_idx in range {
                let text = line_idx
                    .checked_sub(window_start)
                    .and_then(|rel| self.cached_lines.get(rel))
                    .map(String::as_str)
                    .unwrap_or("");
                let mut rt =
                    egui::RichText::new(format!("{:>7} | {text}", line_idx + 1)).monospace();
                if active_match_line == Some(line_idx) {
                    rt = rt.color(egui::Color32::from_rgb(255, 220, 110));
                }
                ui.label(rt);
            }
        });

        if let Some((start, size)) = requested_window {
            self.request_window_sized(start, size);
        }
    }
}


