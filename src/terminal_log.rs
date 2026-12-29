use anyhow::{bail, Context, Result};
use chrono::{DateTime, Local, Utc};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    fs::{File, OpenOptions},
    io::{BufWriter, ErrorKind, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
        Arc, Condvar, Mutex, PoisonError,
    },
    thread,
    time::{Duration, Instant},
};

pub const DEFAULT_TEMPLATE: &str = "{group}/{host}_{user}_{port}_{session}_{date}_{time}.log";
pub const MAX_QUEUE_BYTES: usize = 8 * 1024 * 1024;
const RING_DRAIN_CHUNK_BYTES: usize = 64 * 1024;
const RETRY_BACKOFF_MS: [u64; 4] = [250, 1_000, 3_000, 10_000];
const MAX_NUMBERED_ATTEMPTS: u32 = 10_000;

#[allow(dead_code)]
pub mod phrases {
    pub const FAILURE_BANNER_PREFIX: &str = "msg.ba042dee414b336e";
    pub const INPUT_LOCKED_HINT: &str = "msg.9d86f4a67e4012d0";
    pub const RETRY_BUTTON: &str = "msg.5189135a6110bd31";
    pub const STOP_BUTTON: &str = "msg.3396400da0c46e24";
    pub const FAILURE_QUEUE_OVERFLOW: &str = "msg.7f92726f65419574";
    pub const FAILURE_DISK_FULL: &str = "msg.1a8335227e9ad5d2";
    pub const FAILURE_PERMISSION_DENIED: &str = "msg.03c8b9b35ac2187a";
    pub const FAILURE_FILE_DELETED: &str = "msg.1a410c331d7738ac";
    pub const INVALID_TEMPLATE_PATH: &str = "msg.d0ef22cef2f6c694";
    pub const SYMLINK_REJECTED: &str = "msg.264c7ed9096fc322";
    pub const MODE_FOLLOW_GLOBAL: &str = "msg.f3e942cf771350b1";
    pub const MODE_ALWAYS: &str = "msg.22f51c4c12bfb9e6";
    pub const MODE_NEVER: &str = "msg.d2dceadce37c65a8";
    pub const FORMAT_PLAIN: &str = "msg.508b26de5461f2f8";
    pub const FORMAT_RAW: &str = "msg.c9ab6fe09aeabb1c";
    pub const TIMESTAMPS_OFF: &str = "msg.f88a8942c8a9654d";
    pub const TIMESTAMPS_LOCAL: &str = "msg.e03d59abb1c582e7";
    pub const TIMESTAMPS_UTC: &str = "msg.5bd7788c4c0fcbf0";
    pub const POLICY_NEW_NUMBERED: &str = "msg.a7af7e32afcaf896";
    pub const POLICY_SAFE_APPEND: &str = "msg.73766719a24d6974";
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LogMode {
    #[default]
    FollowGlobal,
    Always,
    Never,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LogFormat {
    #[default]
    Plain,
    Raw,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TimestampMode {
    #[default]
    Off,
    Local,
    Utc,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ExistingLogPolicy {
    #[default]
    NewNumbered,
    SafeAppend,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionLogConfig {
    pub mode: LogMode,
    pub template: String,
    pub format: LogFormat,
    pub timestamps: TimestampMode,
    pub rotate_mb: u32,
    pub existing_policy: ExistingLogPolicy,
    pub lock_input_on_log_failure: bool,
}

impl Default for SessionLogConfig {
    fn default() -> Self {
        Self {
            mode: LogMode::FollowGlobal,
            template: DEFAULT_TEMPLATE.to_owned(),
            format: LogFormat::Plain,
            timestamps: TimestampMode::Off,
            rotate_mb: 0,
            existing_policy: ExistingLogPolicy::NewNumbered,
            lock_input_on_log_failure: false,
        }
    }
}

impl SessionLogConfig {
    pub fn resolve_effective(&self, global: &Self) -> Option<Self> {
        match self.mode {
            LogMode::Never => None,
            LogMode::Always => Some(self.clone()),
            LogMode::FollowGlobal => (global.mode == LogMode::Always).then(|| {
                let mut merged = global.clone();
                merged.lock_input_on_log_failure =
                    global.lock_input_on_log_failure || self.lock_input_on_log_failure;
                merged
            }),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LogTemplateContext {
    pub group: String,
    pub host: String,
    pub user: String,
    pub port: u16,
    pub session: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogFailureKind {
    QueueOverflow,
    DiskFull,
    PermissionDenied,
    FileDeleted,
    IoError,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogFailure {
    pub kind: LogFailureKind,
    pub message: String,
    pub path: Option<PathBuf>,
}

pub fn convert_putty_template(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 16);
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '&' {
            match chars.peek().copied() {
                Some('H') => {
                    chars.next();
                    out.push_str("{host}");
                }
                Some('P') => {
                    chars.next();
                    out.push_str("{port}");
                }
                Some('Y') => {
                    chars.next();
                    out.push_str("{year}");
                }
                Some('M') => {
                    chars.next();
                    out.push_str("{month}");
                }
                Some('D') => {
                    chars.next();
                    out.push_str("{day}");
                }
                Some('T') => {
                    chars.next();
                    out.push_str("{time}");
                }
                Some('S') => {
                    chars.next();
                    out.push_str("{session}");
                }
                Some('&') => {
                    chars.next();
                    out.push('&');
                }
                _ => out.push('&'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn is_windows_reserved(stem: &str) -> bool {
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn sanitize_value(raw: &str, fallback: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_control()
            || matches!(
                ch,
                '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0'
            )
        {
            out.push('_');
        } else {
            out.push(ch);
        }
    }
    while out.contains("..") {
        out = out.replace("..", "_");
    }
    let trimmed = out.trim().trim_matches('.');
    if trimmed.is_empty() {
        fallback.to_owned()
    } else {
        trimmed.chars().take(120).collect()
    }
}

fn sanitize_segment(raw: &str, is_file_name: bool) -> Result<String> {
    if raw.is_empty() || raw == "." || raw == ".." || raw.contains("..") {
        bail!("{}", crate::i18n::text(phrases::INVALID_TEMPLATE_PATH));
    }
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_control()
            || matches!(
                ch,
                '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0'
            )
        {
            out.push('_');
        } else {
            out.push(ch);
        }
    }
    let trimmed = out.trim().trim_end_matches(['.', ' ']);
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        bail!("{}", crate::i18n::text(phrases::INVALID_TEMPLATE_PATH));
    }
    let mut safe: String = trimmed.chars().take(180).collect();
    let stem = safe.split('.').next().unwrap_or(&safe).trim_end();
    if is_windows_reserved(stem) {
        safe.insert(0, '_');
    }
    if is_file_name && crate::transfer_stage::staging_name(&safe) {
        safe.insert(0, '_');
    }
    Ok(safe)
}

fn check_no_symlink(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || crate::sftp::local_link(&meta) {
                bail!("{}", crate::i18n::text(phrases::SYMLINK_REJECTED));
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if meta.file_attributes() & 0x400 != 0 {
                    bail!("{}", crate::i18n::text(phrases::SYMLINK_REJECTED));
                }
            }
            Ok(())
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err.into()),
    }
}

fn has_drive_prefix(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn ensure_log_root(root: &Path) -> Result<()> {
    let ancestors: Vec<_> = root.ancestors().collect();
    for ancestor in ancestors.into_iter().rev() {
        if ancestor.as_os_str().is_empty() {
            continue;
        }
        check_no_symlink(ancestor)?;
        match std::fs::symlink_metadata(ancestor) {
            Ok(meta) if !meta.is_dir() => {
                bail!("{}", crate::i18n::text(phrases::INVALID_TEMPLATE_PATH));
            }
            Ok(_) => {}
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
    }
    std::fs::create_dir_all(root)?;
    check_no_symlink(root)?;
    let meta = std::fs::metadata(root)
        .with_context(|| crate::i18n::text(phrases::INVALID_TEMPLATE_PATH).to_owned())?;
    if !meta.is_dir() {
        bail!("{}", crate::i18n::text(phrases::INVALID_TEMPLATE_PATH));
    }
    Ok(())
}

pub fn resolve_template_path(
    root: &Path,
    template: &str,
    ctx: &LogTemplateContext,
) -> Result<PathBuf> {
    resolve_template_path_at(root, template, ctx, Utc::now())
}

pub fn resolve_template_path_at(
    root: &Path,
    template: &str,
    ctx: &LogTemplateContext,
    now: DateTime<Utc>,
) -> Result<PathBuf> {
    check_no_symlink(root)?;
    let root_meta =
        std::fs::metadata(root).with_context(|| crate::i18n::text(phrases::INVALID_TEMPLATE_PATH).to_owned())?;
    if !root_meta.is_dir() {
        bail!("{}", crate::i18n::text(phrases::INVALID_TEMPLATE_PATH));
    }
    let canonical_root = std::fs::canonicalize(root)?;

    let trimmed = template.trim();
    let effective = if trimmed.is_empty() {
        DEFAULT_TEMPLATE
    } else {
        trimmed
    };
    let converted = convert_putty_template(effective);
    if converted.starts_with('/')
        || converted.starts_with('\\')
        || has_drive_prefix(&converted)
        || converted.chars().any(char::is_control)
    {
        bail!("{}", crate::i18n::text(phrases::INVALID_TEMPLATE_PATH));
    }

    let raw_segments: Vec<&str> = converted.split(['/', '\\']).collect();
    if raw_segments.is_empty() || raw_segments.iter().any(|s| s.is_empty()) {
        bail!("{}", crate::i18n::text(phrases::INVALID_TEMPLATE_PATH));
    }
    for segment in &raw_segments {
        if *segment == "." || *segment == ".." || segment.contains("..") || has_drive_prefix(segment)
        {
            bail!("{}", crate::i18n::text(phrases::INVALID_TEMPLATE_PATH));
        }
    }

    let year = now.format("%Y").to_string();
    let month = now.format("%m").to_string();
    let day = now.format("%d").to_string();
    let date = now.format("%Y-%m-%d").to_string();
    let time = now.format("%H-%M-%S").to_string();
    let host_val = sanitize_value(&ctx.host, "host");
    let user_val = sanitize_value(&ctx.user, "user");
    let port_val = ctx.port.to_string();
    let session_val = sanitize_value(&ctx.session, "session");
    let group_flat = sanitize_value(&ctx.group, "default");

    let expand_tokens = |seg: &str| -> String {
        seg.replace("{group}", &group_flat)
            .replace("{host}", &host_val)
            .replace("{user}", &user_val)
            .replace("{port}", &port_val)
            .replace("{session}", &session_val)
            .replace("{date}", &date)
            .replace("{time}", &time)
            .replace("{year}", &year)
            .replace("{month}", &month)
            .replace("{day}", &day)
    };

    let (dir_raw, file_raw) = raw_segments.split_at(raw_segments.len() - 1);
    let mut dir_segments = Vec::new();
    for &seg in dir_raw {
        if seg == "{group}" {
            let group_trimmed = ctx.group.trim();
            if group_trimmed.is_empty() {
                continue;
            }
            if group_trimmed.starts_with('/')
                || group_trimmed.starts_with('\\')
                || has_drive_prefix(group_trimmed)
            {
                bail!("{}", crate::i18n::text(phrases::INVALID_TEMPLATE_PATH));
            }
            for part in group_trimmed.split(['/', '\\']) {
                if part.is_empty()
                    || part == "."
                    || part == ".."
                    || part.contains("..")
                    || has_drive_prefix(part)
                {
                    bail!("{}", crate::i18n::text(phrases::INVALID_TEMPLATE_PATH));
                }
                dir_segments.push(sanitize_segment(part, false)?);
            }
        } else {
            let expanded = expand_tokens(seg);
            dir_segments.push(sanitize_segment(&expanded, false)?);
        }
    }

    let expanded_file = expand_tokens(file_raw[0]);
    let file_name = sanitize_segment(&expanded_file, true)?;

    let mut current = canonical_root.clone();
    for segment in &dir_segments {
        current = current.join(segment);
        check_no_symlink(&current)?;
        match std::fs::symlink_metadata(&current) {
            Ok(meta) => {
                if !meta.is_dir() {
                    bail!("{}", crate::i18n::text(phrases::INVALID_TEMPLATE_PATH));
                }
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {
                std::fs::create_dir(&current)?;
            }
            Err(err) => return Err(err.into()),
        }
        let canonical_cur = std::fs::canonicalize(&current)?;
        if !canonical_cur.starts_with(&canonical_root) {
            bail!("{}", crate::i18n::text(phrases::SYMLINK_REJECTED));
        }
        current = canonical_cur;
    }

    let final_path = current.join(file_name);
    check_no_symlink(&final_path)?;
    if let Ok(meta) = std::fs::symlink_metadata(&final_path) {
        if !meta.is_file() {
            bail!("{}", crate::i18n::text(phrases::INVALID_TEMPLATE_PATH));
        }
    }
    Ok(final_path)
}

enum Event {
    Opened(PathBuf),
    Paused(LogFailureKind, String),
    Resumed,
    Saved(PathBuf),
    Failed(LogFailureKind, anyhow::Error),
}

#[derive(Debug)]
struct LogContext(&'static str);
impl std::fmt::Display for LogContext {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(crate::i18n::text(self.0))
    }
}
impl std::error::Error for LogContext {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RingPushError {
    Full,
    Disconnected,
}

enum RingPop {
    Data(Vec<u8>),
    Timeout,
    Closed,
}

struct RingState {
    bytes: VecDeque<u8>,
    sender_closed: bool,
    worker_closed: bool,
}

struct ByteRingQueue {
    state: Mutex<RingState>,
    notify: Condvar,
    capacity: usize,
}

impl ByteRingQueue {
    fn new(capacity: usize) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(RingState {
                bytes: VecDeque::new(),
                sender_closed: false,
                worker_closed: false,
            }),
            notify: Condvar::new(),
            capacity,
        })
    }

    fn push(&self, data: &[u8]) -> Result<(), RingPushError> {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.worker_closed {
            return Err(RingPushError::Disconnected);
        }
        if guard.bytes.len().saturating_add(data.len()) > self.capacity {
            return Err(RingPushError::Full);
        }
        guard.bytes.extend(data);
        self.notify.notify_one();
        Ok(())
    }

    fn close_sender(&self) {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        guard.sender_closed = true;
        self.notify.notify_all();
    }

    fn close_worker(&self) {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        guard.worker_closed = true;
        self.notify.notify_all();
    }

    fn is_sender_closed(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .sender_closed
    }

    fn pop_timeout(&self, max_bytes: usize, timeout: Duration) -> RingPop {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.bytes.is_empty() && !guard.sender_closed {
            if !timeout.is_zero() {
                let (next_guard, _) = self
                    .notify
                    .wait_timeout(guard, timeout)
                    .unwrap_or_else(PoisonError::into_inner);
                guard = next_guard;
            }
        }
        if !guard.bytes.is_empty() {
            let take = guard.bytes.len().min(max_bytes);
            let mut out = Vec::with_capacity(take);
            out.extend(guard.bytes.drain(..take));
            return RingPop::Data(out);
        }
        if guard.sender_closed {
            RingPop::Closed
        } else {
            RingPop::Timeout
        }
    }

    fn wait_retry(&self, delay: Duration) -> bool {
        let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.sender_closed {
            return true;
        }
        let (next_guard, _) = self
            .notify
            .wait_timeout(guard, delay)
            .unwrap_or_else(PoisonError::into_inner);
        next_guard.sender_closed
    }
}

struct Worker {
    ring: Option<Arc<ByteRingQueue>>,
    events: Receiver<Event>,
    truncated: Arc<AtomicBool>,
    raw: bool,
    #[allow(dead_code)]
    thread: thread::JoinHandle<()>,
}

#[derive(Default)]
enum LogError {
    #[default]
    Empty,
    Phrase(&'static str),
    Spawn(String),
    External(anyhow::Error),
}
impl LogError {
    fn clear(&mut self) {
        *self = Self::Empty;
    }
    fn display(&self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Phrase(key) => crate::i18n::text(key).to_owned(),
            Self::Spawn(error) => crate::tr_format!("msg.ad5bc780a5ac0ba5", error = error),
            Self::External(error) => format!("{error:#}"),
        }
    }
}

#[derive(Clone)]
enum RetryTarget {
    Append(PathBuf),
    Session {
        root_dir: PathBuf,
        config: SessionLogConfig,
        context: LogTemplateContext,
    },
}

#[derive(Default)]
pub struct Log {
    picker: Option<(crate::file_picker_broker::Ticket, egui::Context)>,
    worker: Option<Worker>,
    sync_frequently: bool,
    path: Option<PathBuf>,
    error: LogError,
    failure: Option<LogFailure>,
    lock_input_on_failure: bool,
    retry_target: Option<RetryTarget>,
}

struct SessionDestination {
    path: PathBuf,
    format: LogFormat,
    timestamps: TimestampMode,
    rotate_bytes: u64,
    existing_policy: ExistingLogPolicy,
    redact: bool,
}

enum Destination {
    Picked(crate::file_picker::Selection),
    Append(PathBuf),
    Session(SessionDestination),
}

impl Log {
    pub fn is_active(&self) -> bool {
        self.worker.is_some()
    }

    pub fn is_raw(&self) -> bool {
        self.worker.as_ref().is_some_and(|worker| worker.raw)
    }

    #[allow(dead_code)]
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn set_lock_input_on_failure(&mut self, lock: bool) {
        self.lock_input_on_failure = lock;
    }

    pub fn error_state(&self) -> Option<&LogFailure> {
        self.failure.as_ref()
    }

    pub fn should_lock_input(&self) -> bool {
        self.lock_input_on_failure && self.failure.is_some()
    }

    pub fn start_session_log(
        &mut self,
        root_dir: PathBuf,
        config: SessionLogConfig,
        context: LogTemplateContext,
    ) -> Result<()> {
        self.lock_input_on_failure = config.lock_input_on_log_failure;
        self.retry_target = Some(RetryTarget::Session {
            root_dir: root_dir.clone(),
            config: config.clone(),
            context: context.clone(),
        });
        if self.worker.is_some() {
            return Ok(());
        }
        let target = match ensure_log_root(&root_dir)
            .and_then(|()| resolve_template_path(&root_dir, &config.template, &context))
        {
            Ok(path) => path,
            Err(error) => {
                let kind = classify_anyhow(&error);
                let message = format!("{error:#}");
                self.failure = Some(LogFailure {
                    kind,
                    message,
                    path: Some(root_dir),
                });
                self.error = LogError::External(error);
                return Err(anyhow::anyhow!(self.error.display()));
            }
        };
        let rotate_bytes = u64::from(config.rotate_mb).saturating_mul(1024 * 1024);
        self.failure = None;
        self.error.clear();
        self.open_destination(
            Destination::Session(SessionDestination {
                path: target,
                format: config.format,
                timestamps: config.timestamps,
                rotate_bytes,
                existing_policy: config.existing_policy,
                redact: config.format == LogFormat::Plain,
            }),
            None,
        );
        Ok(())
    }

    pub fn retry(&mut self) -> bool {
        if self.worker.is_some() {
            return false;
        }
        let Some(target) = self.retry_target.clone() else {
            return false;
        };
        self.failure = None;
        self.error.clear();
        match target {
            RetryTarget::Append(path) => {
                self.open_destination(Destination::Append(path), None);
                self.worker.is_some()
            }
            RetryTarget::Session {
                root_dir,
                config,
                context,
            } => self.start_session_log(root_dir, config, context).is_ok(),
        }
    }

    fn start(
        &mut self,
        ui: &egui::Ui,
        broker: Option<&mut crate::file_picker_broker::Broker>,
        terminal_id: u64,
    ) {
        if self.worker.is_some() || self.picker.is_some() {
            return;
        }
        let viewport = ui.ctx().viewport_id();
        let (Some(owner), Some(broker)) = (
            crate::ui_dialogs::owner_identity(ui.ctx(), viewport),
            broker,
        ) else {
            self.error = LogError::Phrase("msg.cc993a7d4be5ccd4");
            return;
        };
        broker.activate_owner(owner);
        let request = crate::file_picker::Request {
            id: egui::Id::unique(("terminal-log-picker", terminal_id)),
            owner: viewport,
            title: Some("msg.7796ad0ff1881c61"),
            mode: crate::file_picker::Mode::SaveFile,
            directory: directories::BaseDirs::new()
                .map(|dirs| dirs.home_dir().to_path_buf())
                .unwrap_or_default(),
            suggested_name: "codebase-terminal.log".into(),
            filters: vec![crate::file_picker::Filter {
                label: "msg.97c459a6bb7c9174",
                extensions: vec!["log".into(), "txt".into()],
            }],
        };
        let ticket = match broker.client().submit(request, owner) {
            Ok(ticket) => ticket,
            Err(_) => {
                self.error = LogError::Phrase("msg.cc993a7d4be5ccd4");
                return;
            }
        };
        self.failure = None;
        self.error.clear();
        self.picker = Some((ticket, ui.ctx().clone()));
    }

    fn open(&mut self, selection: crate::file_picker::Selection, ctx: egui::Context) {
        self.open_destination(Destination::Picked(selection), Some(ctx));
    }

    pub fn start_profile_log(&mut self, path: PathBuf) {
        self.retry_target = Some(RetryTarget::Append(path.clone()));
        if self.worker.is_none() {
            self.failure = None;
            self.error.clear();
            self.open_destination(Destination::Append(path), None);
        }
    }

    fn open_destination(&mut self, destination: Destination, ctx: Option<egui::Context>) {
        self.path = None;
        let raw = matches!(
            &destination,
            Destination::Session(spec) if spec.format == LogFormat::Raw
        );
        let ring = ByteRingQueue::new(MAX_QUEUE_BYTES);
        let worker_ring = ring.clone();
        let (output, events) = mpsc::channel();
        let sync_frequently = self.sync_frequently;
        let truncated = Arc::new(AtomicBool::new(false));
        let worker_truncated = truncated.clone();
        match thread::Builder::new()
            .name("codebase-terminal-log".into())
            .spawn(move || {
                let repaint = || {
                    if let Some(ctx) = &ctx {
                        ctx.request_repaint();
                    }
                };
                let outcome = write_destination(
                    worker_ring.clone(),
                    &output,
                    sync_frequently,
                    destination,
                    worker_truncated,
                    &repaint,
                )
                .unwrap_or_else(|(kind, error)| Event::Failed(kind, error));
                worker_ring.close_worker();
                let _ = output.send(outcome);
                repaint();
            }) {
            Ok(thread) => {
                self.worker = Some(Worker {
                    ring: Some(ring),
                    events,
                    truncated,
                    raw,
                    thread,
                })
            }
            Err(error) => {
                let message = error.to_string();
                self.failure = Some(LogFailure {
                    kind: LogFailureKind::IoError,
                    message: message.clone(),
                    path: None,
                });
                self.error = LogError::Spawn(message);
            }
        }
    }

    pub fn poll(&mut self) {
        if let Some(reply) = self.picker.as_ref().and_then(|(ticket, _)| ticket.try_take()) {
            if let Some((_, ctx)) = self.picker.take() {
                match reply {
                    crate::file_picker_broker::Reply::Selected(selection) => {
                        self.open(selection, ctx)
                    }
                    crate::file_picker_broker::Reply::Cancelled => {}
                    crate::file_picker_broker::Reply::Failed(error) => {
                        let kind = classify_io_error(&error);
                        self.failure = Some(LogFailure {
                            kind,
                            message: error.to_string(),
                            path: self.path.clone(),
                        });
                        self.error = LogError::External(error.into());
                    }
                }
            }
        }
        while let Some(worker) = &self.worker {
            match worker.events.try_recv() {
                Ok(Event::Opened(path)) => {
                    self.path = Some(path);
                }
                Ok(Event::Paused(kind, message)) => {
                    self.failure = Some(LogFailure {
                        kind,
                        message: message.clone(),
                        path: self.path.clone(),
                    });
                    self.error = LogError::External(anyhow::anyhow!(message));
                }
                Ok(Event::Resumed) => {
                    self.failure = None;
                    self.error.clear();
                }
                Ok(Event::Saved(path)) => {
                    self.worker = None;
                    self.path = Some(path);
                }
                Ok(Event::Failed(kind, error)) => {
                    self.worker = None;
                    self.failure = Some(LogFailure {
                        kind,
                        message: format!("{error:#}"),
                        path: self.path.clone(),
                    });
                    self.error = LogError::External(error);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.worker = None;
                    self.error = LogError::Phrase("msg.ef64077e2e8be1da");
                    self.failure = Some(LogFailure {
                        kind: LogFailureKind::IoError,
                        message: self.error.display(),
                        path: self.path.clone(),
                    });
                }
            }
        }
    }

    pub fn feed(&mut self, text: &str) {
        self.feed_bytes(text.as_bytes());
    }

    pub fn feed_bytes(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let Some(worker) = &self.worker else {
            return;
        };
        let Some(ring) = worker.ring.as_ref() else {
            return;
        };
        match ring.push(bytes) {
            Ok(()) => {}
            Err(RingPushError::Full) => {
                worker.truncated.store(true, Ordering::Release);
                self.error = LogError::Phrase("msg.d161e6203e5ed8d3");
                self.failure = Some(LogFailure {
                    kind: LogFailureKind::QueueOverflow,
                    message: crate::i18n::text(phrases::FAILURE_QUEUE_OVERFLOW).to_owned(),
                    path: self.path.clone(),
                });
                self.stop_worker();
            }
            Err(RingPushError::Disconnected) => {
                self.error = LogError::Phrase("msg.ef64077e2e8be1da");
                self.failure = Some(LogFailure {
                    kind: LogFailureKind::IoError,
                    message: self.error.display(),
                    path: self.path.clone(),
                });
                self.stop_worker();
            }
        }
    }

    fn stop_worker(&mut self) {
        if let Some(worker) = &mut self.worker {
            if let Some(ring) = worker.ring.take() {
                ring.close_sender();
            }
        }
    }

    pub fn stop(&mut self) {
        self.stop_worker();
        self.failure = None;
    }

    pub fn take_for_tab_close(&mut self) -> Option<Self> {
        self.picker = None;
        self.worker.as_ref()?;
        self.stop_worker();
        Some(std::mem::take(self))
    }

    pub fn poll_closed(&mut self) -> Option<String> {
        self.poll();
        self.worker.is_none().then(|| self.error.display())
    }

    pub fn notify(&self, ui: &mut egui::Ui) {
        crate::ui_widgets::error_notification(ui, self.error.display());
    }

    pub fn show_failure_banner(&mut self, ui: &mut egui::Ui) {
        let Some(failure) = self.failure.clone() else {
            return;
        };
        egui::Frame::NONE
            .fill(egui::Color32::from_rgb(56, 20, 22))
            .stroke(egui::Stroke::new(
                1.0_f32,
                egui::Color32::from_rgb(220, 72, 72),
            ))
            .inner_margin(egui::Margin::symmetric(10, 5))
            .corner_radius(egui::CornerRadius::same(4))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(
                        egui::Color32::from_rgb(255, 130, 130),
                        format!(
                            "{}: {}",
                            crate::i18n::text(phrases::FAILURE_BANNER_PREFIX),
                            failure.message
                        ),
                    );
                    if self.should_lock_input() {
                        ui.small(crate::i18n::text(phrases::INPUT_LOCKED_HINT));
                    }
                    if self.retry_target.is_some()
                        && ui.small_button(crate::i18n::text(phrases::RETRY_BUTTON)).clicked()
                    {
                        self.retry();
                    }
                    if ui.small_button(crate::i18n::text(phrases::STOP_BUTTON)).clicked() {
                        self.stop();
                    }
                });
            });
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        ended: bool,
        broker: Option<&mut crate::file_picker_broker::Broker>,
        terminal_id: u64,
    ) {
        if self.worker.as_ref().is_some_and(|worker| worker.ring.is_some()) {
            if ui
                .small_button(crate::i18n::text("msg.22b0484564a37bd9"))
                .clicked()
            {
                self.stop();
                ui.close();
            }
        } else if self.worker.is_some() || self.picker.is_some() {
            ui.spinner();
        } else {
            if ui
                .add_enabled(
                    !ended,
                    egui::Button::new(crate::i18n::text("msg.7caa89e2f7e06dfd")),
                )
                .clicked()
            {
                self.start(ui, broker, terminal_id);
                ui.close();
                return;
            }
            ui.add_enabled_ui(!ended, |ui| {
                ui.checkbox(
                    &mut self.sync_frequently,
                    crate::i18n::text("msg.2f3b97163afe337d"),
                )
                .on_hover_text(crate::i18n::text("msg.6b6ff73f4bef9fb9"));
            });
        }
        if ui
            .button(crate::i18n::text("msg.fddaa18e421a4eba"))
            .clicked()
        {
            let dir = self
                .path
                .as_ref()
                .and_then(|p| p.parent().map(Path::to_path_buf))
                .or_else(|| crate::storage::path("logs").ok());
            if let Some(dir) = dir {
                let _ = std::fs::create_dir_all(&dir);
                open_logs_folder(&dir);
            }
            ui.close();
        }
        if let Some(path) = &self.path {
            let name = path
                .file_name()
                .unwrap_or_else(|| path.as_os_str())
                .to_string_lossy();
            ui.small(name.as_ref())
                .on_hover_text(path.display().to_string());
        }
    }
}

fn open_logs_folder(dir: &Path) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(dir).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
    }
}

impl Drop for Log {
    fn drop(&mut self) {
        self.stop_worker();
        let _ = self.worker.take();
    }
}

fn classify_io_error(error: &std::io::Error) -> LogFailureKind {
    match error.kind() {
        ErrorKind::PermissionDenied => LogFailureKind::PermissionDenied,
        ErrorKind::NotFound => LogFailureKind::FileDeleted,
        ErrorKind::StorageFull => LogFailureKind::DiskFull,
        _ => {
            #[cfg(windows)]
            if matches!(error.raw_os_error(), Some(39 | 112)) {
                return LogFailureKind::DiskFull;
            }
            #[cfg(unix)]
            if matches!(error.raw_os_error(), Some(28 | 122)) {
                return LogFailureKind::DiskFull;
            }
            LogFailureKind::IoError
        }
    }
}

fn classify_anyhow(error: &anyhow::Error) -> LogFailureKind {
    for cause in error.chain() {
        if let Some(io_err) = cause.downcast_ref::<std::io::Error>() {
            return classify_io_error(io_err);
        }
    }
    LogFailureKind::IoError
}

fn map_err(error: anyhow::Error) -> (LogFailureKind, anyhow::Error) {
    let kind = classify_anyhow(&error);
    (kind, error)
}

fn numbered_variant(base: &Path, index: u32) -> PathBuf {
    let stem = base
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("session");
    let ext = base.extension().and_then(|s| s.to_str());
    let name = match ext {
        Some(ext) if !ext.is_empty() => format!("{stem}.{index}.{ext}"),
        _ => format!("{stem}.{index}"),
    };
    base.with_file_name(name)
}

fn open_secure_file(path: &Path, append: bool, overwrite: bool) -> Result<File> {
    crate::export_file::validate(path)?;
    let mut options = OpenOptions::new();
    options.write(true);
    if append {
        options.append(true).create(true);
    } else if overwrite {
        options.create(true);
    } else {
        options.create_new(true);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1).custom_flags(0x00200000);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = crate::storage::retry_fs_sharing(|| options.open(path))
        .context(LogContext("msg.5cd6937e350cf867"))?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || crate::sftp::local_link(&metadata) {
        anyhow::bail!(crate::i18n::text("msg.e4d6890c68281c3b"));
    }
    if overwrite {
        file.set_len(0)?;
    }
    Ok(file)
}

fn open_new_numbered(base: &Path, start_index: &mut u32) -> Result<(PathBuf, File)> {
    if *start_index == 0 {
        match open_secure_file(base, false, false) {
            Ok(file) => return Ok((base.to_path_buf(), file)),
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .or_else(|| {
                        error
                            .chain()
                            .find_map(|c| c.downcast_ref::<std::io::Error>())
                    })
                    .is_some_and(|e| e.kind() == ErrorKind::AlreadyExists) => {}
            Err(error) => return Err(error),
        }
        *start_index = 1;
    }
    while *start_index <= MAX_NUMBERED_ATTEMPTS {
        let candidate = numbered_variant(base, *start_index);
        *start_index += 1;
        match open_secure_file(&candidate, false, false) {
            Ok(file) => return Ok((candidate, file)),
            Err(error)
                if error
                    .chain()
                    .find_map(|c| c.downcast_ref::<std::io::Error>())
                    .is_some_and(|e| e.kind() == ErrorKind::AlreadyExists) =>
            {
                continue;
            }
            Err(error) => return Err(error),
        }
    }
    bail!("{}", crate::i18n::text(phrases::INVALID_TEMPLATE_PATH))
}

struct RotatingWriter {
    base_path: PathBuf,
    current_path: PathBuf,
    file: BufWriter<File>,
    bytes_written: u64,
    rotate_limit_bytes: u64,
    rotation_index: u32,
}

impl RotatingWriter {
    fn new(
        base_path: PathBuf,
        current_path: PathBuf,
        file: File,
        rotate_limit_bytes: u64,
        rotation_index: u32,
    ) -> Result<Self> {
        let existing_len = file.metadata()?.len();
        Ok(Self {
            base_path,
            current_path,
            file: BufWriter::new(file),
            bytes_written: existing_len,
            rotate_limit_bytes,
            rotation_index,
        })
    }

    fn write_bytes(
        &mut self,
        data: &[u8],
        output: &mpsc::Sender<Event>,
        repaint: &dyn Fn(),
    ) -> Result<(), (LogFailureKind, anyhow::Error)> {
        if self.rotate_limit_bytes == 0 {
            self.file
                .write_all(data)
                .map_err(|e| (classify_io_error(&e), e.into()))?;
            self.bytes_written = self.bytes_written.saturating_add(data.len() as u64);
            return Ok(());
        }
        for piece in data.split_inclusive(|&byte| byte == b'\n') {
            self.file
                .write_all(piece)
                .map_err(|e| (classify_io_error(&e), e.into()))?;
            self.bytes_written = self.bytes_written.saturating_add(piece.len() as u64);
            if piece.ends_with(b"\n") && self.bytes_written >= self.rotate_limit_bytes {
                self.rotate(output, repaint)?;
            }
        }
        Ok(())
    }

    fn rotate(
        &mut self,
        output: &mpsc::Sender<Event>,
        repaint: &dyn Fn(),
    ) -> Result<(), (LogFailureKind, anyhow::Error)> {
        self.file
            .flush()
            .map_err(|e| (classify_io_error(&e), e.into()))?;
        self.file
            .get_ref()
            .sync_all()
            .map_err(|e| (classify_io_error(&e), e.into()))?;
        if self.rotation_index == 0 {
            self.rotation_index = 1;
        }
        let (next_path, next_file) =
            open_new_numbered(&self.base_path, &mut self.rotation_index).map_err(map_err)?;
        self.current_path = next_path.clone();
        self.file = BufWriter::new(next_file);
        self.bytes_written = 0;
        let _ = output.send(Event::Opened(next_path));
        repaint();
        Ok(())
    }

    fn check_present(&self) -> Result<(), (LogFailureKind, anyhow::Error)> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = self
                .file
                .get_ref()
                .metadata()
                .map_err(|e| (classify_io_error(&e), e.into()))?;
            if meta.nlink() == 0 {
                return Err((
                    LogFailureKind::FileDeleted,
                    anyhow::anyhow!("{}", crate::i18n::text(phrases::FAILURE_FILE_DELETED)),
                ));
            }
        }
        match std::fs::symlink_metadata(&self.current_path) {
            Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => Ok(()),
            Ok(_) => Err((
                LogFailureKind::FileDeleted,
                anyhow::anyhow!("{}", crate::i18n::text(phrases::FAILURE_FILE_DELETED)),
            )),
            Err(err) if err.kind() == ErrorKind::NotFound => Err((
                LogFailureKind::FileDeleted,
                anyhow::anyhow!("{}", crate::i18n::text(phrases::FAILURE_FILE_DELETED)),
            )),
            Err(err) => Err((classify_io_error(&err), err.into())),
        }
    }

    fn flush(&mut self, sync_data: bool) -> Result<(), (LogFailureKind, anyhow::Error)> {
        self.check_present()?;
        self.file
            .flush()
            .context(LogContext("msg.f53a37d0e9dd52ba"))
            .map_err(map_err)?;
        if sync_data {
            self.file
                .get_ref()
                .sync_data()
                .context(LogContext("msg.b3179426c31b84f1"))
                .map_err(map_err)?;
        }
        Ok(())
    }

    fn finish(mut self) -> Result<PathBuf, (LogFailureKind, anyhow::Error)> {
        self.file
            .flush()
            .map_err(|e| (classify_io_error(&e), e.into()))?;
        self.file
            .get_ref()
            .sync_all()
            .map_err(|e| (classify_io_error(&e), e.into()))?;
        Ok(self.current_path)
    }
}

fn format_timestamp_prefix(mode: TimestampMode) -> Option<String> {
    match mode {
        TimestampMode::Off => None,
        TimestampMode::Utc => Some(Utc::now().format("[%Y-%m-%dT%H:%M:%SZ] ").to_string()),
        TimestampMode::Local => Some(Local::now().format("[%Y-%m-%dT%H:%M:%S%:z] ").to_string()),
    }
}

fn write_timestamped_text(
    writer: &mut RotatingWriter,
    text: &str,
    timestamps: TimestampMode,
    at_line_start: &mut bool,
    output: &mpsc::Sender<Event>,
    repaint: &dyn Fn(),
) -> Result<(), (LogFailureKind, anyhow::Error)> {
    if timestamps == TimestampMode::Off {
        return writer.write_bytes(text.as_bytes(), output, repaint);
    }
    for piece in text.split_inclusive('\n') {
        if *at_line_start && !piece.is_empty() {
            if let Some(prefix) = format_timestamp_prefix(timestamps) {
                writer.write_bytes(prefix.as_bytes(), output, repaint)?;
            }
            *at_line_start = false;
        }
        writer.write_bytes(piece.as_bytes(), output, repaint)?;
        if piece.ends_with('\n') {
            *at_line_start = true;
        }
    }
    Ok(())
}



fn is_retryable_write_failure(kind: LogFailureKind, error: &anyhow::Error) -> bool {
    if kind == LogFailureKind::DiskFull {
        return true;
    }
    for cause in error.chain() {
        if let Some(io_err) = cause.downcast_ref::<std::io::Error>() {
            if matches!(io_err.kind(), ErrorKind::Interrupted | ErrorKind::WouldBlock) {
                return true;
            }
            #[cfg(windows)]
            if matches!(io_err.raw_os_error(), Some(5 | 32 | 39 | 112)) {
                return true;
            }
            #[cfg(unix)]
            if matches!(io_err.raw_os_error(), Some(28 | 122)) {
                return true;
            }
        }
    }
    false
}

fn run_with_pause_retry<F>(
    ring: &ByteRingQueue,
    output: &mpsc::Sender<Event>,
    repaint: &dyn Fn(),
    mut op: F,
) -> Result<(), (LogFailureKind, anyhow::Error)>
where
    F: FnMut() -> Result<(), (LogFailureKind, anyhow::Error)>,
{
    let mut paused = false;
    let mut attempt = 0usize;
    loop {
        match op() {
            Ok(()) => {
                if paused {
                    let _ = output.send(Event::Resumed);
                    repaint();
                }
                return Ok(());
            }
            Err((kind, error)) => {
                if !is_retryable_write_failure(kind, &error) {
                    return Err((kind, error));
                }
                if !paused {
                    paused = true;
                    let _ = output.send(Event::Paused(kind, format!("{error:#}")));
                    repaint();
                }
                if ring.is_sender_closed() {
                    return Err((kind, error));
                }
                let delay_ms = RETRY_BACKOFF_MS[attempt.min(RETRY_BACKOFF_MS.len() - 1)];
                attempt = attempt.saturating_add(1);
                let _ = ring.wait_retry(Duration::from_millis(delay_ms));
            }
        }
    }
}

fn write_destination(
    input: Arc<ByteRingQueue>,
    output: &mpsc::Sender<Event>,
    sync_frequently: bool,
    destination: Destination,
    truncated: Arc<AtomicBool>,
    repaint: &dyn Fn(),
) -> Result<Event, (LogFailureKind, anyhow::Error)> {
    let (
        base_path,
        current_path,
        file,
        format,
        timestamps,
        rotate_bytes,
        redact,
        emit_export_notice,
        rotation_index,
        _directory_guards,
    ) = match destination {
        Destination::Picked(selection) => {
            let raw_path = selection
                .paths
                .into_iter()
                .next()
                .context(LogContext("msg.a943a14641c3f82b"))
                .map_err(map_err)?;
            let path = crate::transfer_stage::local_destination(&raw_path).map_err(map_err)?;
            #[cfg(windows)]
            let guards = crate::file_ops::guard_destination(
                path.parent()
                    .context(LogContext("msg.19d11a1a74494250"))
                    .map_err(map_err)?,
            )
            .map_err(map_err)?;
            #[cfg(not(windows))]
            let guards = ();
            let file =
                open_secure_file(&path, false, selection.overwrite_confirmed).map_err(map_err)?;
            (
                path.clone(),
                path,
                file,
                LogFormat::Plain,
                TimestampMode::Off,
                0u64,
                false,
                true,
                0u32,
                guards,
            )
        }
        Destination::Append(raw_path) => {
            let path = crate::transfer_stage::local_destination(&raw_path).map_err(map_err)?;
            #[cfg(windows)]
            let guards = crate::file_ops::guard_destination(
                path.parent()
                    .context(LogContext("msg.19d11a1a74494250"))
                    .map_err(map_err)?,
            )
            .map_err(map_err)?;
            #[cfg(not(windows))]
            let guards = ();
            let file = open_secure_file(&path, true, false).map_err(map_err)?;
            (
                path.clone(),
                path,
                file,
                LogFormat::Plain,
                TimestampMode::Off,
                0u64,
                true,
                false,
                0u32,
                guards,
            )
        }
        Destination::Session(spec) => {
            let path = crate::transfer_stage::local_destination(&spec.path).map_err(map_err)?;
            #[cfg(windows)]
            let guards = crate::file_ops::guard_destination(
                path.parent()
                    .context(LogContext("msg.19d11a1a74494250"))
                    .map_err(map_err)?,
            )
            .map_err(map_err)?;
            #[cfg(not(windows))]
            let guards = ();
            let mut next_index = 0u32;
            let (opened_path, file) = match spec.existing_policy {
                ExistingLogPolicy::NewNumbered => {
                    open_new_numbered(&path, &mut next_index).map_err(map_err)?
                }
                ExistingLogPolicy::SafeAppend => {
                    let file = open_secure_file(&path, true, false).map_err(map_err)?;
                    (path.clone(), file)
                }
            };
            (
                path,
                opened_path,
                file,
                spec.format,
                spec.timestamps,
                spec.rotate_bytes,
                spec.redact,
                false,
                next_index,
                guards,
            )
        }
    };

    let mut writer = RotatingWriter::new(
        base_path,
        current_path.clone(),
        file,
        rotate_bytes,
        rotation_index,
    )
    .map_err(map_err)?;

    let _ = output.send(Event::Opened(current_path));
    repaint();

    let mut parser = vte::Parser::new();
    let mut text = Plain::default();
    let mut redactor = crate::ai_security::OutputRedactor::default();
    let mut discard_line = false;
    let mut at_line_start = true;
    let interval = Duration::from_millis(250);
    let mut flushed = Instant::now();
    let mut dirty = false;

    loop {
        match input.pop_timeout(
            RING_DRAIN_CHUNK_BYTES,
            interval.saturating_sub(flushed.elapsed()),
        ) {
            RingPop::Data(chunk) => match format {
                LogFormat::Raw => {
                    run_with_pause_retry(&input, output, repaint, || {
                        writer.write_bytes(&chunk, output, repaint)
                    })?;
                    dirty = true;
                }
                LogFormat::Plain => {
                    parser.advance(&mut text, &chunk);
                    if !text.buffer.is_empty() {
                        if redact {
                            let mut pending_buf = std::mem::take(&mut text.buffer);
                            let complete = pending_buf.rfind('\n').map_or(0, |end| end + 1);
                            let mut rendered_batch = String::new();
                            for line in pending_buf[..complete].split_inclusive('\n') {
                                let rendered = zeroize::Zeroizing::new(redactor.redact_output_line(line));
                                if !discard_line {
                                    rendered_batch.push_str(&rendered);
                                }
                                discard_line = false;
                            }
                            let remainder = pending_buf.split_off(complete);
                            zeroize::Zeroize::zeroize(&mut pending_buf);
                            text.buffer = remainder;
                            if text.buffer.len() > 64 * 1024 {
                                drop(zeroize::Zeroizing::new(
                                    redactor.redact_output_line(&text.buffer),
                                ));
                                zeroize::Zeroize::zeroize(&mut text.buffer);
                                discard_line = true;
                            }
                            if !rendered_batch.is_empty() {
                                run_with_pause_retry(&input, output, repaint, || {
                                    write_timestamped_text(
                                        &mut writer,
                                        &rendered_batch,
                                        timestamps,
                                        &mut at_line_start,
                                        output,
                                        repaint,
                                    )
                                })?;
                            }
                        } else {
                            let batch = std::mem::take(&mut text.buffer);
                            run_with_pause_retry(&input, output, repaint, || {
                                write_timestamped_text(
                                    &mut writer,
                                    &batch,
                                    timestamps,
                                    &mut at_line_start,
                                    output,
                                    repaint,
                                )
                            })?;
                        }
                        dirty = true;
                    }
                }
            },
            RingPop::Timeout => {}
            RingPop::Closed => break,
        }
        if flushed.elapsed() >= interval {
            if dirty {
                run_with_pause_retry(&input, output, repaint, || {
                    writer.flush(sync_frequently)
                })?;
                dirty = false;
            }
            flushed = Instant::now();
        }
    }

    if format == LogFormat::Plain {
        text.finish_cr();
        if redact {
            write_profile_lines(
                &mut writer,
                &mut text.buffer,
                &mut redactor,
                &mut discard_line,
                timestamps,
                &mut at_line_start,
                output,
                repaint,
                true,
            )?;
        } else if !text.buffer.is_empty() {
            write_timestamped_text(
                &mut writer,
                &text.buffer,
                timestamps,
                &mut at_line_start,
                output,
                repaint,
            )?;
        }
    }

    let final_path = writer.finish()?;
    if emit_export_notice && !truncated.load(Ordering::Acquire) {
        crate::export_file::success();
    }
    Ok(Event::Saved(final_path))
}

#[allow(clippy::too_many_arguments)]
fn write_profile_lines(
    writer: &mut RotatingWriter,
    buffer: &mut String,
    redactor: &mut crate::ai_security::OutputRedactor,
    discard_line: &mut bool,
    timestamps: TimestampMode,
    at_line_start: &mut bool,
    output: &mpsc::Sender<Event>,
    repaint: &dyn Fn(),
    finished: bool,
) -> Result<(), (LogFailureKind, anyhow::Error)> {
    let complete = if finished {
        buffer.len()
    } else {
        buffer.rfind('\n').map_or(0, |end| end + 1)
    };
    for line in buffer[..complete].split_inclusive('\n') {
        let rendered = zeroize::Zeroizing::new(redactor.redact_output_line(line));
        if !*discard_line {
            write_timestamped_text(
                writer,
                &rendered,
                timestamps,
                at_line_start,
                output,
                repaint,
            )?;
        }
        *discard_line = false;
    }
    let remainder = buffer.split_off(complete);
    zeroize::Zeroize::zeroize(buffer);
    *buffer = remainder;
    if buffer.len() > 64 * 1024 {
        drop(zeroize::Zeroizing::new(redactor.redact_output_line(buffer)));
        zeroize::Zeroize::zeroize(buffer);
        *discard_line = true;
    }
    Ok(())
}

#[derive(Default)]
struct Plain {
    buffer: String,
    pending_cr: bool,
}

impl Plain {
    fn finish_cr(&mut self) {
        if self.pending_cr {
            self.buffer.push('\n');
            self.pending_cr = false;
        }
    }
}

impl vte::Perform for Plain {
    fn print(&mut self, character: char) {
        self.finish_cr();
        if !character.is_control() {
            self.buffer.push(character);
        }
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\r' => {
                self.finish_cr();
                self.pending_cr = true;
            }
            b'\n' => {
                self.pending_cr = false;
                self.buffer.push('\n');
            }
            b'\t' => {
                self.finish_cr();
                self.buffer.push('\t');
            }
            _ => {}
        }
    }
}


