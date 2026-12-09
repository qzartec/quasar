use crate::{
    session::Session,
    storage,
    transfer_stage::{self as stage, Checkpoint, Options, Slot, Stamp},
};
use anyhow::{bail, Context, Result};
use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use ssh2::{FileStat, OpenFlags, OpenType, RenameFlags, Sftp};
use std::{
    collections::HashMap,
    io::{Read, Seek, SeekFrom, Write},
    net::{Shutdown, TcpStream, ToSocketAddrs},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender, SyncSender},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant, UNIX_EPOCH},
};
use zeroize::Zeroizing;

pub(crate) type EventSender = crate::ui_widgets::WakeSender<Event>;

#[path = "ssh_workspace.rs"]
mod workspace;

#[path = "sftp_jump.rs"]
pub(crate) mod jump;
#[path = "ssh_key_prompt.rs"]
mod key_prompt;
#[path = "scp.rs"]
mod scp;

#[derive(Clone)]
pub struct Entry {
    pub path: String,
    pub name: String,
    pub directory: bool,
    pub regular: bool,
    pub size: Option<u64>,
    pub mode: Option<u32>,
    pub modified: Option<u64>,
}

#[derive(Clone, Serialize, Deserialize)]
pub enum Operation {
    List(String),
    SearchNames {
        root: String,
        query: String,
    },
    ReadText(String),
    CreateFile(String),
    WriteText {
        path: String,
        text: String,
        original: String,
        #[serde(skip)]
        password: Option<(String, Zeroizing<String>)>,
    },
    Archive {
        path: String,
        extract: bool,
    },
    Compress {
        paths: Vec<String>,
        destination: String,
    },
    CopyRemote {
        paths: Vec<String>,
        directory: String,
        overwrite: bool,
    },
    Upload {
        local: PathBuf,
        remote: String,
        directory: bool,
        options: Options,
        #[serde(default)]
        protocol: FileProtocol,
    },
    Download {
        remote: String,
        local: PathBuf,
        directory: bool,
        options: Options,
        #[serde(default)]
        protocol: FileProtocol,
    },
    BackupDownload {
        remote: String,
        local: PathBuf,
        directory: bool,
        protocol: FileProtocol,
    },
    Mkdir(String),
    Rename {
        from: String,
        to: String,
    },
    Remove {
        path: String,
        directory: bool,
        recursive: bool,
    },
    RemoveVerified {
        path: String,
        staged: PathBuf,
        directory: bool,
    },
    Chmod {
        path: String,
        mode: u32,
    },
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileProtocol {
    #[default]
    Sftp,
    Scp,
    ScpCompatibility,
}

impl Operation {
    pub fn compatibility_transfer(&self) -> bool {
        matches!(
            self,
            Self::Upload {
                protocol: FileProtocol::ScpCompatibility,
                ..
            } | Self::Download {
                protocol: FileProtocol::ScpCompatibility,
                ..
            }
        )
    }
    pub fn is_transfer(&self) -> bool {
        matches!(self, Self::Upload { .. } | Self::Download { .. })
    }
    fn can_retry(&self) -> bool {
        matches!(self,
            Self::Upload { options, protocol: FileProtocol::Sftp, .. }
            | Self::Download { options, protocol: FileProtocol::Sftp, .. } if options.resume)
    }
    pub fn with_options(mut self, options: Options) -> Self {
        match &mut self {
            Self::Upload {
                options: current, ..
            }
            | Self::Download {
                options: current, ..
            } => *current = options,
            _ => {}
        }
        self
    }
}

pub struct Request {
    pub id: u64,
    pub operation: Operation,
    pub cancel: Arc<AtomicBool>,
    pub completion: Option<Arc<AtomicBool>>,
}
impl Request {
    pub(crate) fn run_backup(&self, stop: &AtomicBool, execute: impl FnOnce(&Self) -> Result<()>) -> Option<Result<()>> {
        let Operation::BackupDownload { remote, local, directory, protocol } = &self.operation else {
            return None;
        };
        Some(crate::file_ops::write_backup(local, |staged| {
            check_cancel(stop, &self.cancel)?;
            execute(&Self {
                id: self.id,
                operation: Operation::Download {
                    remote: remote.clone(),
                    local: staged.to_owned(),
                    directory: *directory,
                    options: Options { overwrite: false, resume: false, ..Options::default() },
                    protocol: *protocol,
                },
                cancel: self.cancel.clone(),
                completion: None,
            })?;
            check_cancel(stop, &self.cancel)
        }))
    }
}
impl Drop for Request {
    fn drop(&mut self) {
        if let Some(completion) = &self.completion {
            completion.store(true, Ordering::Release);
        }
    }
}

#[derive(Clone, Copy)]
pub enum NoticeKind {
    HomeOpen,
    HomeRead,
    ClearTransfer,
    FtpUploadCleanup,
    FtpDownloadCleanup,
    RetainedBackup,
}
impl NoticeKind {
    pub fn display(self, error: &anyhow::Error) -> String {
        match self {
            Self::HomeOpen => crate::tr_format!("msg.a7a90cb7b5579058", error = error),
            Self::HomeRead => crate::tr_format!("msg.e2f83803f74c7600", error = error),
            Self::ClearTransfer => crate::tr_format!("msg.f7e64faa4aef2e8f", error = error),
            Self::FtpUploadCleanup => crate::tr_format!("msg.8f03160a0f8c9227", error = error),
            Self::FtpDownloadCleanup => crate::tr_format!("msg.8ddb312ebb559657", error = error),
            Self::RetainedBackup => crate::tr_format!("msg.0e772a52bcd66da9", path = error),
        }
    }
}
pub(crate) fn retained_backup_notice(send: &EventSender, path: &str) -> Result<()> {
    let error = Arc::new(anyhow::anyhow!(path.to_owned()));
    let kind = NoticeKind::RetainedBackup;
    let original = kind.display(&error);
    send.send(Event::NoticeDetail {
        kind,
        error,
        original: original.clone(),
    })?;
    send.send(Event::Notice(original))?;
    Ok(())
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    DeleteTree,
    Transfer,
    VerifyPrefix,
    SaveFile,
}
impl Phase {
    pub fn display_key(self) -> &'static str {
        match self {
            Self::DeleteTree => "msg.b8505f70b6c216b2",
            Self::Transfer => "msg.aa02b9f618ba5df2",
            Self::VerifyPrefix => "msg.95055c10eea02511",
            Self::SaveFile => "msg.69024748c0a9f52b",
        }
    }
}
pub enum Event {
    Trust {
        host: String,
        fingerprint: String,
        previous_fingerprint: Option<String>,
        answer: Sender<Trust>,
    },
    Authentication {
        source: AuthSource,
        host: String,
        username: String,
        instructions: String,
        prompts: Vec<AuthPrompt>,
        answer: Sender<Option<Vec<Zeroizing<String>>>>,
    },
    PasswordAccepted {
        profile: Session,
        password: Zeroizing<String>,
    },
    Connected {
        home: String,
    },
    ConnectMethodResolved(crate::ssh_options::ConnectMethod),
    TerminalOnly,
    Listed {
        id: u64,
        path: String,
        entries: Vec<Entry>,
    },
    SearchResults {
        id: u64,
        entries: Vec<Entry>,
        warnings: Vec<String>,
    },
    Text {
        path: String,
        text: String,
    },
    TextSaved(String),
    AdminRequired { id: u64 },
    Started(u64),
    Item {
        id: u64,
        path: String,
    },
    Phase {
        id: u64,
        label: Phase,
    },
    Retrying {
        id: u64,
        attempt: u8,
        seconds: u8,
    },
    Progress {
        id: u64,
        done: u64,
        total: u64,
    },
    TransferSize { id: u64, total: u64 },
    Finished {
        id: u64,
    },
    Failed {
        id: u64,
        message: String,
    },
    FailureDetail {
        id: u64,
        error: Arc<anyhow::Error>,
    },
    ConnectionFailureDetail(Arc<anyhow::Error>),
    NoticeDetail {
        kind: NoticeKind,
        error: Arc<anyhow::Error>,
        original: String,
    },
    ConnectionFailed(String),
    Notice(String),
    Disconnected,
}

pub struct AuthPrompt {
    pub text: String,
    pub echo: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AuthSource {
    Server,
    Password,
    PrivateKey,
}

struct Interactive<'a> {
    host: String,
    source: AuthSource,
    send: &'a EventSender,
    stop: &'a AtomicBool,
    failure: Option<&'static str>,
    rounds: usize,
}

impl ssh2::KeyboardInteractivePrompt for Interactive<'_> {
    fn prompt<'a>(
        &mut self,
        username: &str,
        instructions: &str,
        prompts: &[ssh2::Prompt<'a>],
    ) -> Vec<String> {
        if self.failure.is_some() || self.stop.load(Ordering::Relaxed) {
            return Vec::new();
        }
        self.rounds += 1;
        if self.rounds > 16 || prompts.len() > 32 {
            self.failure = Some(crate::i18n::text("msg.7b7b86c9b9f18474"));
            return Vec::new();
        }
        if prompts.is_empty() && instructions.is_empty() {
            return Vec::new();
        }
        let (answer, receive) = mpsc::channel();
        let event = Event::Authentication {
            source: self.source,
            host: self.host.clone(),
            username: username.chars().take(256).collect(),
            instructions: instructions.chars().take(4096).collect(),
            prompts: prompts
                .iter()
                .map(|prompt| AuthPrompt {
                    text: prompt.text.chars().take(1024).collect(),
                    echo: prompt.echo,
                })
                .collect(),
            answer,
        };
        if self.send.send(event).is_err() {
            self.failure = Some(crate::i18n::text("msg.c9c3b669e218c2be"));
            return Vec::new();
        }
        let deadline = Instant::now() + Duration::from_secs(180);
        while !self.stop.load(Ordering::Relaxed) && Instant::now() < deadline {
            match receive.recv_timeout(Duration::from_millis(200)) {
                Ok(Some(mut answers)) if answers.len() == prompts.len() => {
                    return answers
                        .iter_mut()
                        .map(|answer| std::mem::take(&mut **answer))
                        .collect();
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                _ => break,
            }
        }
        self.failure = Some(crate::i18n::text("msg.70f35d10877f6115"));
        Vec::new()
    }
}

pub enum Trust {
    Once,
    Remember,
    Replace(String),
    Reject,
}

#[derive(Serialize, Deserialize)]
struct HostKey {
    host: String,
    port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key_type: Option<String>,
    key: Vec<u8>,
}

fn normalize_host(host: &str) -> String {
    host.trim().trim_matches(['[', ']']).to_ascii_lowercase()
}

fn host_key_type(key: &[u8]) -> Option<String> {
    let length = key
        .get(..4)
        .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
        .map(u32::from_be_bytes)? as usize;
    let end = 4usize.checked_add(length)?;
    let kind = key
        .get(4..end)
        .and_then(|bytes| std::str::from_utf8(bytes).ok())?;
    if kind.is_empty()
        || !kind
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-@._".contains(&byte))
    {
        return None;
    }
    Some(kind.to_owned())
}

impl HostKey {
    fn effective_key_type(&self) -> Option<String> {
        self.key_type.clone().or_else(|| host_key_type(&self.key))
    }

    fn matches_endpoint(&self, host: &str, port: u16, key_type: Option<&str>) -> bool {
        normalize_host(&self.host) == normalize_host(host)
            && self.port == port
            && match (key_type, self.effective_key_type()) {
                (Some(expected), Some(actual)) => expected == actual,
                _ => true,
            }
    }
}

pub(crate) fn openssh_host_record(profile: &Session) -> Result<Option<String>> {
    let hosts: Vec<HostKey> = storage::load("sftp-hostkeys.json")?;
    let normalized = normalize_host(&profile.host);
    let matching: Vec<&HostKey> = hosts
        .iter()
        .filter(|host| normalize_host(&host.host) == normalized && host.port == profile.port)
        .collect();
    if matching.is_empty() {
        return Ok(None);
    }
    profile.validate_endpoint()?;
    if normalized.bytes().any(|byte| b",!?*\\@".contains(&byte)) {
        return Ok(None);
    }
    let host = if profile.port == 22 {
        normalized
    } else {
        format!("[{normalized}]:{}", profile.port)
    };
    let mut out = String::new();
    for record in matching {
        let Some(kind) = host_key_type(&record.key) else {
            continue;
        };
        out.push_str(&format!(
            "{host} {kind} {}\n",
            base64::engine::general_purpose::STANDARD.encode(&record.key)
        ));
    }
    if out.is_empty() {
        Ok(None)
    } else {
        Ok(Some(out))
    }
}

fn host_key_preference_list(saved_types: &[String], supported: &[&str]) -> Option<String> {
    let mut ordered: Vec<&str> = Vec::new();
    let mut push_if_supported = |alg: &str| {
        if let Some(&matched) = supported.iter().find(|&&item| item == alg) {
            if !ordered.contains(&matched) {
                ordered.push(matched);
            }
        }
    };
    for kind in saved_types {
        if kind == "ssh-rsa" {
            for rsa_alg in ["rsa-sha2-512", "rsa-sha2-256", "ssh-rsa"] {
                push_if_supported(rsa_alg);
            }
        } else {
            push_if_supported(kind);
        }
    }
    if ordered.is_empty() {
        return None;
    }
    for &alg in supported {
        if !ordered.contains(&alg) {
            ordered.push(alg);
        }
    }
    Some(ordered.join(","))
}

fn prioritize_saved_host_keys(profile: &Session, session: &ssh2::Session) {
    let Ok(hosts) = storage::load::<Vec<HostKey>>("sftp-hostkeys.json") else {
        return;
    };
    let normalized = normalize_host(&profile.host);
    let saved_types: Vec<String> = hosts
        .iter()
        .filter(|host| normalize_host(&host.host) == normalized && host.port == profile.port)
        .filter_map(HostKey::effective_key_type)
        .collect();
    if saved_types.is_empty() {
        return;
    }
    if let Ok(supported) = session.supported_algs(ssh2::MethodType::HostKey) {
        if let Some(prefs) = host_key_preference_list(&saved_types, &supported) {
            let _ = session.method_pref(ssh2::MethodType::HostKey, &prefs);
        }
    }
}

pub struct Connection {
    pub requests: SyncSender<Request>,
    pub events: Receiver<Event>,
    stop: Arc<AtomicBool>,
    socket: Arc<Mutex<Option<TcpStream>>>,
}

impl Connection {
    pub(crate) fn adapter(
        work: impl FnOnce(Receiver<Request>, EventSender, Arc<AtomicBool>) + Send + 'static,
    ) -> Self {
        let (requests, receive) = mpsc::sync_channel(32);
        let (send, events) = mpsc::channel();
        let send = EventSender::new(send);
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        thread::spawn(move || work(receive, send, worker_stop));
        Self {
            requests,
            events,
            stop,
            socket: Arc::new(Mutex::new(None)),
        }
    }
    pub fn workspace(
        profile: Session,
        agent_socket: Option<PathBuf>,
    ) -> (Self, crate::terminal_io::Connection) {
        Self::workspace_with_password(profile, agent_socket, Zeroizing::new(String::new()))
    }

    pub fn workspace_with_password(
        profile: Session,
        agent_socket: Option<PathBuf>,
        password: Zeroizing<String>,
    ) -> (Self, crate::terminal_io::Connection) {
        let (requests, receive) = mpsc::sync_channel(32);
        let (send, events) = mpsc::channel();
        let send = EventSender::new(send);
        let stop = Arc::new(AtomicBool::new(false));
        let socket = Arc::new(Mutex::new(None));
        let thread_stop = stop.clone();
        let thread_socket = socket.clone();
        let (terminal, mut port) = workspace::Port::new();
        thread::spawn(move || {
            let passphrase = Zeroizing::new(String::new());
            let mut worker = Worker {
                profile: &profile,
                password: &password,
                passphrase: &passphrase,
                agent_socket: agent_socket.as_deref(),
                send: &send,
                stop: &thread_stop,
                socket: &thread_socket,
                connect_log: Some(port.log_sender()),
                keys: HashMap::new(),
                compatibility: profile.options.browser == crate::ssh_options::Browser::Scp,
                prompt_password: password.is_empty(),
                allow_openssh_fallback: profile.can_auto_fallback_to_openssh(),
            };
            match worker.serve_workspace(&receive, &mut port) {
                Ok(()) => {}
                Err(error) if error.downcast_ref::<OpenSshFallbackNeeded>().is_some() => {
                    if !thread_stop.load(Ordering::Relaxed) {
                        port.request_openssh_fallback(format!("{error:#}"));
                    }
                }
                Err(error) => {
                    if !thread_stop.load(Ordering::Relaxed) {
                        port.error(format!("{error:#}"));
                        let error = Arc::new(error);
                        let _ = send.send(Event::ConnectionFailureDetail(error.clone()));
                        let _ = send.send(Event::ConnectionFailed(format!("{error:#}")));
                    }
                }
            }
            let _ = send.send(Event::Disconnected);
        });
        (
            Self {
                requests,
                events,
                stop,
                socket,
            },
            terminal,
        )
    }

    pub fn start(
        profile: Session,
        password: Zeroizing<String>,
        passphrase: Zeroizing<String>,
        compatibility: bool,
        agent_socket: Option<PathBuf>,
    ) -> Self {
        let (requests, receive) = mpsc::sync_channel(32);
        let (send, events) = mpsc::channel();
        let send = EventSender::new(send);
        let stop = Arc::new(AtomicBool::new(false));
        let socket = Arc::new(Mutex::new(None));
        let thread_stop = stop.clone();
        let thread_socket = socket.clone();
        thread::spawn(move || {
            let mut worker = Worker {
                profile: &profile,
                password: &password,
                passphrase: &passphrase,
                agent_socket: agent_socket.as_deref(),
                send: &send,
                stop: &thread_stop,
                socket: &thread_socket,
                connect_log: None,
                keys: HashMap::new(),
                compatibility,
                prompt_password: password.is_empty(),
                allow_openssh_fallback: false,
            };
            if let Err(error) = worker.serve(&receive) {
                if !thread_stop.load(Ordering::Relaxed) {
                    let error = Arc::new(error);
                    let _ = send.send(Event::ConnectionFailureDetail(error.clone()));
                    let _ = send.send(Event::ConnectionFailed(format!("{error:#}")));
                }
            }
            let _ = send.send(Event::Disconnected);
        });
        Self {
            requests,
            events,
            stop,
            socket,
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Ok(socket) = self.socket.lock() {
            if let Some(socket) = socket.as_ref() {
                let _ = socket.shutdown(Shutdown::Both);
            }
        }
    }
}

fn check_cancel(stop: &AtomicBool, cancel: &AtomicBool) -> Result<()> {
    let mut cancel_drain_deadline: Option<Instant> = None;
    loop {
        match workspace::pump_active()? {
            workspace::ShellPump::Idle | workspace::ShellPump::MoreData => break,
            workspace::ShellPump::Ended => bail!(crate::i18n::text("msg.a58a5ff0df96eb7f")),
            workspace::ShellPump::Busy => {
                if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
                    let deadline = *cancel_drain_deadline
                        .get_or_insert_with(|| Instant::now() + Duration::from_millis(250));
                    if Instant::now() >= deadline {
                        bail!(crate::file_ops::LocalizedFileError("msg.00cbde2e74dd1cfc"));
                    }
                }
                thread::sleep(Duration::from_millis(2));
            }
        }
    }
    if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
        bail!(crate::file_ops::LocalizedFileError("msg.00cbde2e74dd1cfc"));
    }
    Ok(())
}

fn verify_host(
    profile: &Session,
    session: &ssh2::Session,
    send: &EventSender,
    stop: &AtomicBool,
) -> Result<()> {
    let (key, _) = session
        .host_key()
        .context(crate::file_ops::LocalizedFileError("msg.c1683af24f14c2d0"))?;
    let known_hosts_file = directories::BaseDirs::new()
        .map(|base| base.home_dir().join(".ssh").join("known_hosts"));
    verify_host_key(
        profile,
        key,
        known_hosts_file.as_deref(),
        session,
        send,
        stop,
    )
}

fn verify_host_key(
    profile: &Session,
    key: &[u8],
    known_hosts_file: Option<&Path>,
    session: &ssh2::Session,
    send: &EventSender,
    stop: &AtomicBool,
) -> Result<()> {
    let fingerprint = key_fingerprint(key);
    let key_type = host_key_type(key);
    let normalized_host = normalize_host(&profile.host);
    let hosts: Vec<HostKey> = storage::load("sftp-hostkeys.json")?;
    let exact = hosts
        .iter()
        .find(|host| host.matches_endpoint(&normalized_host, profile.port, key_type.as_deref()));
    if exact.is_some_and(|known| known.key.as_slice() == key) {
        return Ok(());
    }
    let previous = exact.or_else(|| {
        hosts
            .iter()
            .find(|host| host.matches_endpoint(&normalized_host, profile.port, None))
    });
    if previous.is_none() {
        if let Some(file) = known_hosts_file {
            if file.try_exists()? {
                let mut known = session.known_hosts()?;
                known.read_file(file, ssh2::KnownHostFileKind::OpenSSH)?;
                match known.check_port(&normalized_host, profile.port, key) {
                    ssh2::CheckResult::Match => return Ok(()),
                    ssh2::CheckResult::Mismatch => bail!(crate::tr_format!(
                        "msg.55c25b489e9187ba",
                        fingerprint = fingerprint
                    )),
                    ssh2::CheckResult::Failure => {
                        bail!(crate::file_ops::LocalizedFileError("msg.f98b4cd65fd29548"))
                    }
                    ssh2::CheckResult::NotFound => {}
                }
            }
        }
    }
    let (answer, receive) = mpsc::channel();
    send.send(Event::Trust {
        host: format!("{}:{}", profile.host, profile.port),
        fingerprint: fingerprint.clone(),
        previous_fingerprint: previous.map(|host| key_fingerprint(&host.key)),
        answer,
    })?;
    let deadline = Instant::now() + Duration::from_secs(180);
    let decision = loop {
        if stop.load(Ordering::Relaxed) {
            bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
        }
        if Instant::now() >= deadline {
            bail!(crate::file_ops::LocalizedFileError("msg.1a596821bc913f5c"));
        }
        match receive.recv_timeout(Duration::from_millis(200)) {
            Ok(value) => break value,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => bail!(crate::file_ops::LocalizedFileError("msg.46ce63399a57d230")),
        }
    };
    if stop.load(Ordering::Relaxed) {
        bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
    }
    match decision {
        Trust::Reject => bail!(crate::file_ops::LocalizedFileError("msg.139a94726b3f090f")),
        Trust::Once if previous.is_none() => Ok(()),
        Trust::Remember if previous.is_none() => save_host_key(profile, None, key),
        Trust::Replace(confirmed) if previous.is_some() && confirmed.trim() == fingerprint => {
            save_host_key(profile, previous.map(|host| host.key.as_slice()), key)
        }
        _ => bail!(crate::file_ops::LocalizedFileError("msg.2032a1afb991ce4f")),
    }
}

fn key_fingerprint(key: &[u8]) -> String {
    format!(
        "SHA256:{}",
        base64::engine::general_purpose::STANDARD_NO_PAD.encode(Sha256::digest(key))
    )
}

fn save_host_key(profile: &Session, previous: Option<&[u8]>, key: &[u8]) -> Result<()> {
    let lock_path = storage::path("sftp-hostkeys.lock")?;
    std::fs::create_dir_all(
        lock_path
            .parent()
            .context(crate::file_ops::LocalizedFileError("msg.cc6eb67bad584d1f"))?,
    )?;
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)?;
    storage::lock_exclusive_with_timeout(&lock, Duration::from_secs(2))
        .context(crate::file_ops::LocalizedFileError("msg.6e1e1a5a68c9a6f8"))?;
    let mut hosts: Vec<HostKey> = storage::load("sftp-hostkeys.json")?;
    let normalized_host = normalize_host(&profile.host);
    let key_type = host_key_type(key);
    let current_index = hosts
        .iter()
        .position(|host| host.matches_endpoint(&normalized_host, profile.port, key_type.as_deref()))
        .or_else(|| {
            previous.and_then(|expected| {
                hosts.iter().position(|host| {
                    host.matches_endpoint(&normalized_host, profile.port, None)
                        && host.key.as_slice() == expected
                })
            })
        });
    let current = current_index.map(|idx| &mut hosts[idx]);
    match (current, previous) {
        (Some(host), _) if host.key.as_slice() == key => {
            if host.host != normalized_host || host.key_type != key_type {
                host.host = normalized_host;
                host.key_type = key_type;
                storage::save("sftp-hostkeys.json", &hosts)?;
            }
            return Ok(());
        }
        (Some(host), Some(expected)) if host.key.as_slice() == expected => {
            host.host = normalized_host;
            host.key_type = key_type;
            host.key = key.to_vec();
        }
        (None, None) => hosts.push(HostKey {
            host: normalized_host,
            port: profile.port,
            key_type,
            key: key.to_vec(),
        }),
        _ => bail!(crate::file_ops::LocalizedFileError("msg.b61682603972e19b")),
    }
    storage::save("sftp-hostkeys.json", &hosts)
}

type HostKeys = HashMap<(String, u16), Vec<u8>>;

struct Worker<'a> {
    agent_socket: Option<&'a Path>,
    profile: &'a Session,
    password: &'a str,
    passphrase: &'a str,
    send: &'a EventSender,
    stop: &'a AtomicBool,
    socket: &'a Mutex<Option<TcpStream>>,
    connect_log: Option<crate::terminal_io::Output>,
    keys: HostKeys,
    compatibility: bool,
    prompt_password: bool,
    allow_openssh_fallback: bool,
}

#[derive(Debug)]
pub(super) struct OpenSshFallbackNeeded(String);

impl std::fmt::Display for OpenSshFallbackNeeded {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for OpenSshFallbackNeeded {}

pub(crate) struct Forward {
    pub stream: TcpStream,
    _route: jump::Route,
    _command_proxy: Option<crate::command_proxy::Bridge>,
}

pub(crate) fn forward(
    profile: &Session,
    target_host: &str,
    target_port: u16,
    send: &EventSender,
    stop: &AtomicBool,
    socket: &Mutex<Option<TcpStream>>,
    agent_socket: Option<&Path>,
) -> Result<Forward> {
    let mut target = Session::default();
    target.host = target_host.into();
    target.port = target_port;
    target.validate_endpoint()?;
    let mut worker = Worker {
        profile,
        password: "",
        passphrase: "",
        send,
        stop,
        socket,
        connect_log: None,
        agent_socket,
        keys: HashMap::new(),
        compatibility: true,
        prompt_password: true,
        allow_openssh_fallback: false,
    };
    let transport = worker.connect(false, false)?;
    let mut route = transport._route;
    let stream = route.forward(
        transport.session,
        &target,
        profile.effective_keepalive_seconds(),
        send,
    )?;
    Ok(Forward {
        stream,
        _route: route,
        _command_proxy: transport._command_proxy,
    })
}

struct Transport {
    authentication: crate::ssh_session_info::Authentication,
    sftp: Option<Sftp>,
    session: ssh2::Session,
    next_keepalive: Option<Instant>,
    resolved_method: Option<crate::ssh_options::ConnectMethod>,
    _route: jump::Route,
    _command_proxy: Option<crate::command_proxy::Bridge>,
}

pub(super) fn keepalive_retry_seconds(
    outcome: std::result::Result<u32, ssh2::Error>,
) -> std::result::Result<u64, ssh2::Error> {
    match outcome {
        Ok(seconds) => Ok(u64::from(seconds.max(1))),
        Err(error) if error.code() == ssh2::ErrorCode::Session(-37) => Ok(1),
        Err(error) => Err(error),
    }
}

#[cfg(windows)]
pub(crate) fn enable_tcp_keepalive(stream: &TcpStream, interval_seconds: u16) -> std::io::Result<()> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{
        tcp_keepalive, WSAIoctl, SIO_KEEPALIVE_VALS, SOCKET,
    };

    let idle_ms = u32::from(interval_seconds.max(2))
        .saturating_mul(1_000)
        .clamp(2_000, 3_600_000);
    let mut settings = tcp_keepalive {
        onoff: 1,
        keepalivetime: idle_ms,
        keepaliveinterval: 10_000,
    };
    let mut returned: u32 = 0;
    // SAFETY: `stream` holds a live WinSock socket for the duration of `WSAIoctl`,
    // `settings` is a valid `tcp_keepalive` struct of exact byte size, and `returned` is writable.
    let rc = unsafe {
        WSAIoctl(
            stream.as_raw_socket() as SOCKET,
            SIO_KEEPALIVE_VALS,
            (&mut settings as *mut tcp_keepalive).cast(),
            std::mem::size_of::<tcp_keepalive>() as u32,
            std::ptr::null_mut(),
            0,
            &mut returned,
            std::ptr::null_mut(),
            None,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(unix)]
pub(crate) fn enable_tcp_keepalive(stream: &TcpStream, interval_seconds: u16) -> std::io::Result<()> {
    use std::os::unix::io::AsRawFd;

    let fd = stream.as_raw_fd();
    let enable: libc::c_int = 1;
    // SAFETY: `fd` is a valid open socket owned by `stream` and `enable` is a valid `c_int`.
    let rc = unsafe {
        libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_KEEPALIVE,
            (&enable as *const libc::c_int).cast(),
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        )
    };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let idle: libc::c_int = i32::from(interval_seconds.max(2)).clamp(2, 3_600);
    let probe_interval: libc::c_int = 10;
    let probe_count: libc::c_int = 6;
    #[cfg(any(target_os = "linux", target_os = "android", target_os = "freebsd"))]
    {
        // SAFETY: `fd` is a valid TCP socket and each option value is a valid `c_int`.
        unsafe {
            let _ = libc::setsockopt(
                fd,
                libc::IPPROTO_TCP,
                libc::TCP_KEEPIDLE,
                (&idle as *const libc::c_int).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
            let _ = libc::setsockopt(
                fd,
                libc::IPPROTO_TCP,
                libc::TCP_KEEPINTVL,
                (&probe_interval as *const libc::c_int).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
            let _ = libc::setsockopt(
                fd,
                libc::IPPROTO_TCP,
                libc::TCP_KEEPCNT,
                (&probe_count as *const libc::c_int).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
        }
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        // SAFETY: `fd` is a valid TCP socket and each option value is a valid `c_int`.
        unsafe {
            let _ = libc::setsockopt(
                fd,
                libc::IPPROTO_TCP,
                libc::TCP_KEEPALIVE,
                (&idle as *const libc::c_int).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
            let _ = libc::setsockopt(
                fd,
                libc::IPPROTO_TCP,
                libc::TCP_KEEPINTVL,
                (&probe_interval as *const libc::c_int).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
            let _ = libc::setsockopt(
                fd,
                libc::IPPROTO_TCP,
                libc::TCP_KEEPCNT,
                (&probe_count as *const libc::c_int).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
        }
    }
    Ok(())
}

#[cfg(not(any(windows, unix)))]
pub(crate) fn enable_tcp_keepalive(_stream: &TcpStream, _interval_seconds: u16) -> std::io::Result<()> {
    Ok(())
}

impl Transport {
    fn keepalive_if_due(&mut self) -> Result<()> {
        let now = Instant::now();
        if self.next_keepalive.is_some_and(|deadline| now >= deadline) {
            let next = keepalive_retry_seconds(self.session.keepalive_send())
                .context(crate::file_ops::LocalizedFileError("msg.5130cdd65c588e42"))?;
            self.next_keepalive = Some(Instant::now() + Duration::from_secs(next));
        }
        Ok(())
    }
}

impl Worker<'_> {
    fn connect(&mut self, reconnect: bool, require_sftp: bool) -> Result<Transport> {
        let (profile, password, passphrase, send, stop, socket) = (
            self.profile,
            self.password,
            self.passphrase,
            self.send,
            self.stop,
            self.socket,
        );
        let log = self.connect_log.as_ref();
        let keys = &mut self.keys;
        profile.validate_endpoint()?;
        profile.validate_file_proxy()?;
        if profile.vault_certificate.is_some() {
            bail!(crate::file_ops::LocalizedFileError("msg.909f7edeecda4263"));
        }
        if profile.user.is_empty() {
            bail!(crate::file_ops::LocalizedFileError("msg.24cd35bc371d7c66"));
        }
        log_connect(
            log,
            format!("Connecting to {}@{}:{}...", profile.user, profile.host, profile.port),
        );
        let mut hops = jump::parse(&profile.jump)?;
        for hop in &mut hops {
            hop.keepalive_seconds = profile.keepalive_seconds;
        }
        let mut route = jump::Route::default();
        let first = hops.first().unwrap_or(profile);
        let mut command_proxy = None;
        let mut resolved_method = None;
        let (session, authentication) = if profile.file_proxy.is_none()
            && hops.is_empty()
            && !crate::network_proxy::connection_enabled()
        {
            let (session, method) = match adaptive_handshake(profile, stop, socket, log) {
                Ok(pair) => pair,
                Err((error, true)) if self.allow_openssh_fallback && !reconnect => {
                    return Err(anyhow::Error::new(OpenSshFallbackNeeded(format!(
                        "{error:#}"
                    ))));
                }
                Err((error, _)) => return Err(error),
            };
            resolved_method = Some(method);
            authenticate_session(
                profile,
                session,
                password,
                passphrase,
                self.prompt_password,
                send,
                stop,
                keys,
                reconnect,
                self.agent_socket,
                log,
            )?
        } else if profile.file_proxy.is_none()
            && hops.is_empty()
            && crate::network_proxy::connection_enabled()
        {
            let mut last_error: Option<anyhow::Error> = None;
            let mut established = None;
            for attempt in 0..MAX_HANDSHAKE_ATTEMPTS {
                if stop.load(Ordering::Relaxed) {
                    bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
                }
                log_connect(log, format!("Dialing {}:{} via proxy...", first.host, first.port));
                let stream = match direct_socket(&first.host, first.port, stop) {
                    Ok(stream) => stream,
                    Err(error) => {
                        log_connect(log, format!("Proxy connect failed: {error:#}"));
                        last_error = Some(error);
                        if attempt + 1 < MAX_HANDSHAKE_ATTEMPTS {
                            sleep_cancellable(handshake_retry_delay(attempt), stop)?;
                        }
                        continue;
                    }
                };
                match handshake_stream(profile, stream, socket, stop, log) {
                    Ok(session) => {
                        established = Some(session);
                        break;
                    }
                    Err((error, true)) => {
                        log_connect(
                            log,
                            format!(
                                "SSH handshake failed on {}:{}: {error:#}",
                                first.host, first.port
                            ),
                        );
                        last_error = Some(error);
                        if attempt + 1 < MAX_HANDSHAKE_ATTEMPTS {
                            log_connect(
                                log,
                                format!(
                                    "Retrying SSH handshake ({}/{})...",
                                    attempt + 2,
                                    MAX_HANDSHAKE_ATTEMPTS
                                ),
                            );
                            sleep_cancellable(handshake_retry_delay(attempt), stop)?;
                        }
                    }
                    Err((error, false)) => return Err(error),
                }
            }
            let session = match established {
                Some(session) => session,
                None => {
                    return Err(last_error.unwrap_or_else(|| {
                        anyhow::anyhow!(crate::tr_format!(
                            "msg.fda28e8396cf3484",
                            host = first.host,
                            port = first.port
                        ))
                    }));
                }
            };
            authenticate_session(
                profile,
                session,
                password,
                passphrase,
                self.prompt_password,
                send,
                stop,
                keys,
                reconnect,
                self.agent_socket,
                log,
            )?
        } else {
            let mut stream = if let Some(proxy) = &profile.file_proxy {
                if proxy.kind.is_ssh() {
                    let mut gateway = proxy.gateway()?;
                    gateway.keepalive_seconds = profile.keepalive_seconds;
                    log_connect(
                        log,
                        format!("Connecting via SSH gateway {}@{}:{}...", gateway.user, gateway.host, gateway.port),
                    );
                    let gateway_stream = direct_socket(&gateway.host, gateway.port, stop)?;
                    let (gateway_session, _) = authenticate(
                        &gateway,
                        gateway_stream,
                        "",
                        "",
                        true,
                        send,
                        stop,
                        socket,
                        keys,
                        reconnect,
                        self.agent_socket,
                        log,
                    )
                    .context(crate::file_ops::LocalizedFileError("msg.99604c25bdb9b5eb"))?;
                    if proxy.kind == crate::ssh_proxy::Kind::SshForward {
                        route.forward(
                            gateway_session,
                            first,
                            gateway.effective_keepalive_seconds(),
                            send,
                        )?
                    } else {
                        route.command(
                            gateway_session,
                            &proxy.remote_command(&first.host, first.port)?,
                            gateway.effective_keepalive_seconds(),
                            send,
                        )?
                    }
                } else if proxy.kind == crate::ssh_proxy::Kind::LocalCommand {
                    log_connect(log, format!("Starting local proxy command for {}:{}...", first.host, first.port));
                    let mut command = proxy.local_command(&first.host, first.port)?;
                    if let Some(socket) = self.agent_socket {
                        command.env("SSH_AUTH_SOCK", socket);
                    }
                    let (stream, bridge) =
                        crate::command_proxy::Bridge::start(command, stop, send.inner())?;
                    command_proxy = Some(bridge);
                    stream
                } else {
                    log_connect(log, format!("Connecting via proxy {}:{}...", proxy.host, proxy.port));
                    let mut stream = direct_socket(&proxy.host, proxy.port, stop)?;
                    *socket.lock().map_err(|_| {
                        anyhow::anyhow!(crate::file_ops::LocalizedFileError("msg.5cb7a7d140180d44"))
                    })? = Some(stream.try_clone()?);
                    if stop.load(Ordering::Relaxed) {
                        bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
                    }
                    proxy
                        .negotiate(&mut stream, &first.host, first.port)
                        .context(crate::file_ops::LocalizedFileError("msg.7c11e78e90225b06"))?;
                    stream
                }
            } else {
                log_connect(log, format!("Dialing {}:{}...", first.host, first.port));
                direct_socket(&first.host, first.port, stop)?
            };
            for (index, hop) in hops.iter().enumerate() {
                let next = hops.get(index + 1).unwrap_or(profile);
                log_connect(
                    log,
                    format!("Connecting jump host {}@{}:{}...", hop.user, hop.host, hop.port),
                );
                let (session, _) = authenticate(
                    hop,
                    stream,
                    "",
                    "",
                    true,
                    send,
                    stop,
                    socket,
                    keys,
                    reconnect,
                    self.agent_socket,
                    log,
                )
                .with_context(|| crate::tr_format!("msg.500f3752bc3ba381", hop.host, hop.port))?;
                stream = route.forward(
                    session,
                    next,
                    hop.effective_keepalive_seconds(),
                    send,
                )?;
            }
            authenticate(
                profile,
                stream,
                password,
                passphrase,
                self.prompt_password,
                send,
                stop,
                socket,
                keys,
                reconnect,
                self.agent_socket,
                log,
            )?
        };
        let sftp = if require_sftp && !self.compatibility {
            Some(session.sftp()?)
        } else {
            None
        };
        let interval = profile.effective_keepalive_seconds().max(2);
        let next_keepalive = Some(Instant::now() + Duration::from_secs(u64::from(interval)));
        Ok(Transport {
            authentication,
            sftp,
            session,
            next_keepalive,
            resolved_method,
            _route: route,
            _command_proxy: command_proxy,
        })
    }
}

fn direct_socket(host: &str, port: u16, stop: &AtomicBool) -> Result<TcpStream> {
    if crate::network_proxy::connection_enabled() {
        return crate::network_proxy::connect(host, port, Duration::from_secs(10));
    }
    let host = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host);
    crate::network_proxy::dial_addresses((host, port).to_socket_addrs()?, Duration::from_secs(10), || {
        if stop.load(Ordering::Relaxed) {
            bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
        }
        Ok(())
    }).with_context(|| crate::tr_format!("msg.fda28e8396cf3484", host = host, port = port))
}

const DEFAULT_SESSION_TIMEOUT_MS: u32 = 20_000;
const PROBE_SESSION_TIMEOUT_MS: u32 = 8_000;
const INTERACTIVE_AUTH_TIMEOUT_MS: u32 = 180_000;
const MAX_AUTH_ROUNDS: usize = 4;
const MAX_HANDSHAKE_ATTEMPTS: usize = 4;

fn log_connect(log: Option<&crate::terminal_io::Output>, line: impl Into<String>) {
    if let Some(output) = log {
        let _ = output.try_send(crate::terminal_io::Event::ConnectLog(line.into()));
    }
}

fn is_retryable_handshake_error(error: &ssh2::Error) -> bool {
    matches!(
        error.code(),
        ssh2::ErrorCode::Session(-13 | -2 | -3 | -1 | -43 | -30 | -9 | -7 | -14)
    )
}

fn apply_compat_kex_preferences(session: &ssh2::Session) {
    let Ok(supported) = session.supported_algs(ssh2::MethodType::Kex) else {
        return;
    };
    let preferred = [
        "curve25519-sha256",
        "curve25519-sha256@libssh2.org",
        "ecdh-sha2-nistp256",
        "diffie-hellman-group14-sha256",
        "diffie-hellman-group16-sha512",
    ];
    let mut ordered: Vec<&str> = Vec::new();
    for alg in preferred {
        if supported.contains(&alg) && !ordered.contains(&alg) {
            ordered.push(alg);
        }
    }
    for &alg in &supported {
        if !ordered.contains(&alg) {
            ordered.push(alg);
        }
    }
    if !ordered.is_empty() {
        let _ = session.method_pref(ssh2::MethodType::Kex, &ordered.join(","));
    }
}

fn handshake_retry_delay(attempt: usize) -> Duration {
    match attempt {
        0 => Duration::from_millis(500),
        1 => Duration::from_millis(1_000),
        _ => Duration::from_millis(2_000),
    }
}

fn sleep_cancellable(duration: Duration, stop: &AtomicBool) -> Result<()> {
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline {
        if stop.load(Ordering::Relaxed) {
            bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
        }
        let step = deadline
            .saturating_duration_since(Instant::now())
            .min(Duration::from_millis(50));
        if !step.is_zero() {
            thread::sleep(step);
        }
    }
    Ok(())
}

fn handshake_stream(
    profile: &Session,
    stream: TcpStream,
    socket: &Mutex<Option<TcpStream>>,
    stop: &AtomicBool,
    log: Option<&crate::terminal_io::Output>,
) -> std::result::Result<ssh2::Session, (anyhow::Error, bool)> {
    handshake_stream_configured(
        profile,
        stream,
        socket,
        stop,
        log,
        DEFAULT_SESSION_TIMEOUT_MS,
        false,
    )
}

fn handshake_stream_configured(
    profile: &Session,
    stream: TcpStream,
    socket: &Mutex<Option<TcpStream>>,
    stop: &AtomicBool,
    log: Option<&crate::terminal_io::Output>,
    timeout_ms: u32,
    compat: bool,
) -> std::result::Result<ssh2::Session, (anyhow::Error, bool)> {
    if stop.load(Ordering::Relaxed) {
        return Err((
            anyhow::Error::new(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04")),
            false,
        ));
    }
    let timeout = Duration::from_millis(u64::from(timeout_ms));
    if let Err(error) = stream.set_nodelay(!compat) {
        return Err((error.into(), false));
    }
    let _ = enable_tcp_keepalive(&stream, profile.effective_keepalive_seconds());
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    let cloned = match stream.try_clone() {
        Ok(cloned) => cloned,
        Err(error) => return Err((error.into(), false)),
    };
    {
        let mut guard = match socket.lock() {
            Ok(guard) => guard,
            Err(_) => {
                return Err((
                    anyhow::anyhow!(crate::file_ops::LocalizedFileError("msg.5cb7a7d140180d44")),
                    false,
                ));
            }
        };
        *guard = Some(cloned);
    }
    let mut session = match ssh2::Session::new() {
        Ok(session) => session,
        Err(error) => return Err((error.into(), false)),
    };
    session.set_timeout(timeout_ms);
    session.set_compress(if compat { false } else { profile.compression });
    if compat {
        apply_compat_kex_preferences(&session);
    }
    prioritize_saved_host_keys(profile, &session);
    session.set_tcp_stream(stream);
    log_connect(log, "Exchanging SSH banner and keys...");
    if let Err(error) = session.handshake() {
        let retryable = is_retryable_handshake_error(&error);
        return Err((error.into(), retryable));
    }
    session.set_timeout(DEFAULT_SESSION_TIMEOUT_MS);
    if let Ok(guard) = socket.lock() {
        if let Some(cloned) = guard.as_ref() {
            let _ = cloned.set_read_timeout(None);
            let _ = cloned.set_write_timeout(None);
        }
    }
    if let Some(banner) = session.banner() {
        log_connect(log, format!("Server banner: {banner}"));
    }
    Ok(session)
}

fn adaptive_handshake(
    profile: &Session,
    stop: &AtomicBool,
    socket: &Mutex<Option<TcpStream>>,
    log: Option<&crate::terminal_io::Output>,
) -> std::result::Result<(ssh2::Session, crate::ssh_options::ConnectMethod), (anyhow::Error, bool)> {
    use crate::{
        ssh_connect::{
            dial_via_system_proxy, dial_via_uplink, discover_system_proxies, discover_uplink_state,
            is_loopback_host, order_addresses_ipv4_first, plan_builtin_methods,
            resolve_ipv4_for_uplink, ProbeEnvironment,
        },
        ssh_options::ConnectMethod,
    };

    let host = profile
        .host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(&profile.host);
    let uplink_state = discover_uplink_state();
    let system_proxies = discover_system_proxies();
    let target_is_loopback = is_loopback_host(host);
    let raw_addresses = (host, profile.port)
        .to_socket_addrs()
        .map(|iter| order_addresses_ipv4_first(iter.take(8).collect()));
    let (addresses, dns_error) = match raw_addresses {
        Ok(list) => (list, None),
        Err(error) => (Vec::new(), Some(error)),
    };
    let has_v4 = addresses.iter().any(std::net::SocketAddr::is_ipv4);
    let has_v6 = addresses.iter().any(std::net::SocketAddr::is_ipv6);
    let env = ProbeEnvironment {
        vpn_active: uplink_state.vpn_active,
        has_physical_uplink: !uplink_state.uplinks.is_empty(),
        has_system_proxy: !system_proxies.is_empty(),
        target_is_loopback,
        has_dual_stack: has_v4 && has_v6,
        explicit_proxy_or_jump: false,
    };
    let methods = plan_builtin_methods(profile.options.connect_method, &env);
    let total = methods.len();
    let multi_method = total > 1;
    let mut last_error: Option<anyhow::Error> = None;
    let mut saw_retryable = false;

    for (index, &method) in methods.iter().enumerate() {
        if stop.load(Ordering::Relaxed) {
            return Err((
                anyhow::Error::new(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04")),
                false,
            ));
        }
        let has_more = index + 1 < total;
        let connect_timeout = if multi_method && has_more && method != ConnectMethod::DirectCompat {
            Duration::from_secs(5)
        } else {
            Duration::from_secs(10)
        };
        let handshake_timeout_ms =
            if multi_method && has_more && method != ConnectMethod::DirectCompat {
                PROBE_SESSION_TIMEOUT_MS
            } else {
                DEFAULT_SESSION_TIMEOUT_MS
            };
        log_connect(
            log,
            format!("[{}/{total}] Method: {}", index + 1, method.log_name()),
        );
        match method {
            ConnectMethod::Direct | ConnectMethod::DirectIpv4 | ConnectMethod::Auto => {
                let candidates: Vec<_> = addresses
                    .iter()
                    .copied()
                    .filter(|addr| method != ConnectMethod::DirectIpv4 || addr.is_ipv4())
                    .collect();
                if candidates.is_empty() {
                    if let Some(error) = &dns_error {
                        log_connect(log, format!("DNS resolution failed for {host}: {error}"));
                        last_error = Some(anyhow::anyhow!("{error}").context(crate::tr_format!(
                            "msg.fda28e8396cf3484",
                            host = host,
                            port = profile.port
                        )));
                    }
                    continue;
                }
                for addr in candidates {
                    if stop.load(Ordering::Relaxed) {
                        return Err((
                            anyhow::Error::new(crate::file_ops::LocalizedFileError(
                                "msg.efdfb28539c04e04",
                            )),
                            false,
                        ));
                    }
                    log_connect(log, format!("Dialing {addr}..."));
                    let stream = match TcpStream::connect_timeout(&addr, connect_timeout) {
                        Ok(stream) => {
                            log_connect(log, format!("TCP connected to {addr}."));
                            stream
                        }
                        Err(error) => {
                            log_connect(log, format!("TCP connect to {addr} failed: {error}"));
                            last_error = Some(anyhow::Error::from(error).context(
                                crate::tr_format!(
                                    "msg.fda28e8396cf3484",
                                    host = host,
                                    port = profile.port
                                ),
                            ));
                            continue;
                        }
                    };
                    match handshake_stream_configured(
                        profile,
                        stream,
                        socket,
                        stop,
                        log,
                        handshake_timeout_ms,
                        false,
                    ) {
                        Ok(session) => return Ok((session, method)),
                        Err((error, retryable)) => {
                            log_connect(
                                log,
                                format!("SSH handshake failed on {addr}: {error:#}"),
                            );
                            last_error = Some(error);
                            saw_retryable |= retryable;
                        }
                    }
                }
            }
            ConnectMethod::BypassVpn => {
                for uplink in &uplink_state.uplinks {
                    if stop.load(Ordering::Relaxed) {
                        return Err((
                            anyhow::Error::new(crate::file_ops::LocalizedFileError(
                                "msg.efdfb28539c04e04",
                            )),
                            false,
                        ));
                    }
                    let targets = resolve_ipv4_for_uplink(host, profile.port, uplink, stop);
                    if targets.is_empty() {
                        log_connect(
                            log,
                            format!("No IPv4 address resolved via {} ({}).", uplink.name, uplink.ipv4),
                        );
                        continue;
                    }
                    for dest in targets {
                        if stop.load(Ordering::Relaxed) {
                            return Err((
                                anyhow::Error::new(crate::file_ops::LocalizedFileError(
                                    "msg.efdfb28539c04e04",
                                )),
                                false,
                            ));
                        }
                        log_connect(
                            log,
                            format!("Dialing {dest} via {} ({})...", uplink.name, uplink.ipv4),
                        );
                        let stream = match dial_via_uplink(dest, uplink, connect_timeout, stop) {
                            Ok(stream) => {
                                log_connect(
                                    log,
                                    format!("TCP connected to {dest} via {}.", uplink.name),
                                );
                                stream
                            }
                            Err(error) => {
                                log_connect(
                                    log,
                                    format!(
                                        "TCP connect to {dest} via {} failed: {error}",
                                        uplink.name
                                    ),
                                );
                                last_error = Some(anyhow::Error::from(error).context(
                                    crate::tr_format!(
                                        "msg.fda28e8396cf3484",
                                        host = host,
                                        port = profile.port
                                    ),
                                ));
                                continue;
                            }
                        };
                        match handshake_stream_configured(
                            profile,
                            stream,
                            socket,
                            stop,
                            log,
                            handshake_timeout_ms,
                            false,
                        ) {
                            Ok(session) => return Ok((session, ConnectMethod::BypassVpn)),
                            Err((error, retryable)) => {
                                log_connect(
                                    log,
                                    format!(
                                        "SSH handshake failed on {dest} via {}: {error:#}",
                                        uplink.name
                                    ),
                                );
                                last_error = Some(error);
                                saw_retryable |= retryable;
                            }
                        }
                    }
                }
            }
            ConnectMethod::SystemProxy => {
                for candidate in &system_proxies {
                    if stop.load(Ordering::Relaxed) {
                        return Err((
                            anyhow::Error::new(crate::file_ops::LocalizedFileError(
                                "msg.efdfb28539c04e04",
                            )),
                            false,
                        ));
                    }
                    log_connect(
                        log,
                        format!(
                            "Dialing {host}:{} via system proxy {}...",
                            profile.port, candidate.label
                        ),
                    );
                    let stream = match dial_via_system_proxy(
                        candidate,
                        host,
                        profile.port,
                        connect_timeout,
                        stop,
                    ) {
                        Ok(stream) => {
                            log_connect(
                                log,
                                format!("Connected via system proxy {}.", candidate.label),
                            );
                            stream
                        }
                        Err(error) => {
                            log_connect(
                                log,
                                format!("System proxy {} failed: {error:#}", candidate.label),
                            );
                            last_error = Some(error);
                            continue;
                        }
                    };
                    match handshake_stream_configured(
                        profile,
                        stream,
                        socket,
                        stop,
                        log,
                        handshake_timeout_ms,
                        false,
                    ) {
                        Ok(session) => return Ok((session, ConnectMethod::SystemProxy)),
                        Err((error, retryable)) => {
                            log_connect(
                                log,
                                format!(
                                    "SSH handshake failed via {}: {error:#}",
                                    candidate.label
                                ),
                            );
                            last_error = Some(error);
                            saw_retryable |= retryable;
                        }
                    }
                }
            }
            ConnectMethod::DirectCompat => {
                for addr in &addresses {
                    if stop.load(Ordering::Relaxed) {
                        return Err((
                            anyhow::Error::new(crate::file_ops::LocalizedFileError(
                                "msg.efdfb28539c04e04",
                            )),
                            false,
                        ));
                    }
                    log_connect(log, format!("Dialing {addr} (compatibility mode)..."));
                    let stream = match TcpStream::connect_timeout(addr, connect_timeout) {
                        Ok(stream) => {
                            log_connect(log, format!("TCP connected to {addr}."));
                            stream
                        }
                        Err(error) => {
                            log_connect(log, format!("TCP connect to {addr} failed: {error}"));
                            last_error = Some(anyhow::Error::from(error).context(
                                crate::tr_format!(
                                    "msg.fda28e8396cf3484",
                                    host = host,
                                    port = profile.port
                                ),
                            ));
                            continue;
                        }
                    };
                    match handshake_stream_configured(
                        profile,
                        stream,
                        socket,
                        stop,
                        log,
                        DEFAULT_SESSION_TIMEOUT_MS,
                        true,
                    ) {
                        Ok(session) => return Ok((session, ConnectMethod::DirectCompat)),
                        Err((error, retryable)) => {
                            log_connect(
                                log,
                                format!("SSH compat handshake failed on {addr}: {error:#}"),
                            );
                            last_error = Some(error);
                            saw_retryable |= retryable;
                        }
                    }
                }
                if uplink_state.vpn_active && !target_is_loopback {
                    if let Some(uplink) = uplink_state.uplinks.first() {
                        for dest in resolve_ipv4_for_uplink(host, profile.port, uplink, stop) {
                            if stop.load(Ordering::Relaxed) {
                                return Err((
                                    anyhow::Error::new(crate::file_ops::LocalizedFileError(
                                        "msg.efdfb28539c04e04",
                                    )),
                                    false,
                                ));
                            }
                            log_connect(
                                log,
                                format!(
                                    "Dialing {dest} via {} (compatibility mode)...",
                                    uplink.name
                                ),
                            );
                            if let Ok(stream) =
                                dial_via_uplink(dest, uplink, connect_timeout, stop)
                            {
                                match handshake_stream_configured(
                                    profile,
                                    stream,
                                    socket,
                                    stop,
                                    log,
                                    DEFAULT_SESSION_TIMEOUT_MS,
                                    true,
                                ) {
                                    Ok(session) => {
                                        return Ok((session, ConnectMethod::DirectCompat));
                                    }
                                    Err((error, _)) => {
                                        last_error = Some(error);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            ConnectMethod::OpenSsh | ConnectMethod::OpenSshBypassVpn => {}
        }
    }

    if saw_retryable && !uplink_state.vpn_active && !addresses.is_empty() {
        for attempt in 0..2 {
            if stop.load(Ordering::Relaxed) {
                return Err((
                    anyhow::Error::new(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04")),
                    false,
                ));
            }
            if let Err(error) = sleep_cancellable(handshake_retry_delay(attempt), stop) {
                return Err((error, false));
            }
            log_connect(log, format!("Retrying SSH handshake ({}/3)...", attempt + 2));
            for addr in &addresses {
                if let Ok(stream) = TcpStream::connect_timeout(addr, Duration::from_secs(10)) {
                    match handshake_stream_configured(
                        profile,
                        stream,
                        socket,
                        stop,
                        log,
                        DEFAULT_SESSION_TIMEOUT_MS,
                        false,
                    ) {
                        Ok(session) => return Ok((session, ConnectMethod::Direct)),
                        Err((error, _)) => last_error = Some(error),
                    }
                }
            }
        }
    }

    let transport_only = !stop.load(Ordering::Relaxed);
    Err((
        last_error.unwrap_or_else(|| {
            anyhow::anyhow!(crate::tr_format!(
                "msg.fda28e8396cf3484",
                host = host,
                port = profile.port
            ))
        }),
        transport_only,
    ))
}

struct SessionTimeoutGuard<'a> {
    session: &'a ssh2::Session,
    restore_ms: u32,
}

impl<'a> SessionTimeoutGuard<'a> {
    fn new(session: &'a ssh2::Session, temporary_ms: u32, restore_ms: u32) -> Self {
        session.set_timeout(temporary_ms);
        Self {
            session,
            restore_ms,
        }
    }
}

impl Drop for SessionTimeoutGuard<'_> {
    fn drop(&mut self) {
        self.session.set_timeout(self.restore_ms);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AuthStep {
    KeyboardInteractive,
    PasswordPrompt,
    None,
}

fn next_auth_step(
    methods: &str,
    allow_password_prompt: bool,
    tried_password: bool,
    tried_interactive: bool,
) -> AuthStep {
    let has_interactive = methods
        .split(',')
        .any(|method| method.trim() == "keyboard-interactive");
    let has_password = methods
        .split(',')
        .any(|method| method.trim() == "password");
    if has_interactive && !tried_interactive {
        AuthStep::KeyboardInteractive
    } else if allow_password_prompt && has_password && !tried_password {
        AuthStep::PasswordPrompt
    } else {
        AuthStep::None
    }
}

fn authenticate(
    profile: &Session,
    stream: TcpStream,
    password: &str,
    passphrase: &str,
    hop: bool,
    send: &EventSender,
    stop: &AtomicBool,
    socket: &Mutex<Option<TcpStream>>,
    keys: &mut HostKeys,
    reconnect: bool,
    agent_socket: Option<&Path>,
    log: Option<&crate::terminal_io::Output>,
) -> Result<(ssh2::Session, crate::ssh_session_info::Authentication)> {
    let session = handshake_stream(profile, stream, socket, stop, log).map_err(|(error, _)| error)?;
    authenticate_session(
        profile,
        session,
        password,
        passphrase,
        hop,
        send,
        stop,
        keys,
        reconnect,
        agent_socket,
        log,
    )
}

fn authenticate_session(
    profile: &Session,
    session: ssh2::Session,
    password: &str,
    passphrase: &str,
    hop: bool,
    send: &EventSender,
    stop: &AtomicBool,
    keys: &mut HostKeys,
    reconnect: bool,
    agent_socket: Option<&Path>,
    log: Option<&crate::terminal_io::Output>,
) -> Result<(ssh2::Session, crate::ssh_session_info::Authentication)> {
    if stop.load(Ordering::Relaxed) {
        bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
    }
    let endpoint = (normalize_host(&profile.host), profile.port);
    let (key, _) = session
        .host_key()
        .context(crate::file_ops::LocalizedFileError("msg.c1683af24f14c2d0"))?;
    let fp = key_fingerprint(key);
    log_connect(
        log,
        format!(
            "Verifying host key ({} {fp})...",
            host_key_type(key).as_deref().unwrap_or("ssh")
        ),
    );
    if reconnect {
        if keys.get(&endpoint).map(Vec::as_slice) != Some(key) {
            bail!(crate::tr_format!(
                "msg.5c56bd2975343786",
                profile.host,
                profile.port
            ));
        }
    } else {
        verify_host(profile, &session, send, stop)?;
        keys.insert(endpoint, key.to_vec());
    }
    if stop.load(Ordering::Relaxed) {
        bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
    }
    let prompted_passphrase = key_prompt::request(profile, passphrase, reconnect, send, stop)?;
    if stop.load(Ordering::Relaxed) {
        bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
    }
    let key_passphrase = prompted_passphrase
        .as_ref()
        .map(|value| value.as_str())
        .unwrap_or(passphrase);
    use crate::ssh_session_info::Authentication;
    let mut authentication = if !profile.key.is_empty() {
        Authentication::Key
    } else if !password.is_empty() {
        Authentication::Password
    } else {
        Authentication::Agent
    };
    log_connect(
        log,
        format!(
            "Authenticating as {} ({})...",
            profile.user,
            if !profile.key.is_empty() {
                "publickey"
            } else if !password.is_empty() {
                "password"
            } else {
                "agent"
            }
        ),
    );
    let initial = if !profile.key.is_empty() {
        session.userauth_pubkey_file(
            &profile.user,
            None,
            Path::new(&profile.key),
            if key_passphrase.is_empty() {
                None
            } else {
                Some(key_passphrase)
            },
        )
    } else if !password.is_empty() {
        session.userauth_password(&profile.user, password)
    } else if let Some(path) = agent_socket {
        authenticate_agent(&session, &profile.user, path)
    } else {
        session.userauth_agent(&profile.user)
    };
    drop(prompted_passphrase);
    if !session.authenticated() {
        if reconnect {
            if initial.as_ref().err().is_some_and(transient_ssh) {
                initial?;
            }
            bail!(crate::tr_format!(
                "msg.7e5d975129edc152",
                profile.host,
                profile.port
            ));
        }
        let mut tried_password = false;
        let mut tried_interactive = false;
        let mut previous_methods = String::new();
        let mut last_error: Option<anyhow::Error> = None;
        for _round in 0..MAX_AUTH_ROUNDS {
            if session.authenticated() {
                break;
            }
            if stop.load(Ordering::Relaxed) {
                bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
            }
            let methods = session.auth_methods(&profile.user).unwrap_or_default();
            if !previous_methods.is_empty() && methods != previous_methods {
                tried_password = false;
                tried_interactive = false;
            }
            previous_methods = methods.to_string();
            match next_auth_step(&methods, hop, tried_password, tried_interactive) {
                AuthStep::KeyboardInteractive => {
                    authentication = Authentication::Interactive;
                    let mut prompt = Interactive {
                        source: AuthSource::Server,
                        host: format!("{}:{}", profile.host, profile.port),
                        send,
                        stop,
                        failure: None,
                        rounds: 0,
                    };
                    let outcome = {
                        let _timeout = SessionTimeoutGuard::new(
                            &session,
                            INTERACTIVE_AUTH_TIMEOUT_MS,
                            DEFAULT_SESSION_TIMEOUT_MS,
                        );
                        session.userauth_keyboard_interactive(&profile.user, &mut prompt)
                    };
                    if let Some(message) = prompt.failure {
                        bail!("{message}");
                    }
                    if let Err(error) = outcome {
                        if transient_ssh(&error) {
                            return Err(error)
                                .context(crate::file_ops::LocalizedFileError("msg.2b2fc1f4ae1a5c4c"));
                        }
                        tried_interactive = true;
                        last_error = Some(
                            anyhow::Error::new(error)
                                .context(crate::file_ops::LocalizedFileError("msg.2b2fc1f4ae1a5c4c")),
                        );
                    }
                }
                AuthStep::PasswordPrompt => {
                    authentication = Authentication::Password;
                    use ssh2::KeyboardInteractivePrompt;
                    let mut prompt = Interactive {
                        source: AuthSource::Password,
                        host: format!("{}:{}", profile.host, profile.port),
                        send,
                        stop,
                        failure: None,
                        rounds: 0,
                    };
                    let mut answers = prompt.prompt(
                        &profile.user,
                        crate::i18n::text("msg.761b074a58b74faf"),
                        &[ssh2::Prompt {
                            text: crate::i18n::text("msg.cb1a2074b3a027ff").into(),
                            echo: false,
                        }],
                    );
                    if let Some(message) = prompt.failure {
                        bail!("{message}");
                    }
                    let entered = Zeroizing::new(
                        answers
                            .pop()
                            .context(crate::file_ops::LocalizedFileError("msg.ff14600ff96fd0c2"))?,
                    );
                    match session.userauth_password(&profile.user, &entered) {
                        Ok(()) => {
                            send.send(Event::PasswordAccepted {
                                profile: profile.clone(),
                                password: entered,
                            })?;
                        }
                        Err(error) => {
                            if transient_ssh(&error) {
                                return Err(error.into());
                            }
                            tried_password = true;
                            last_error = Some(error.into());
                        }
                    }
                }
                AuthStep::None => {
                    if let Some(error) = last_error.take() {
                        return Err(error);
                    }
                    initial.context(crate::file_ops::LocalizedFileError("msg.2e4ddfc0eddf216e"))?;
                    break;
                }
            }
        }
        if !session.authenticated() {
            if let Some(error) = last_error {
                return Err(error);
            }
        }
    }
    if !session.authenticated() {
        bail!(crate::file_ops::LocalizedFileError("msg.114492657339a0cb"));
    }
    log_connect(log, "Authentication succeeded.");
    let keepalive = profile.effective_keepalive_seconds().max(2);
    session.set_keepalive(false, u32::from(keepalive));
    Ok((session, authentication))
}

fn authenticate_agent(
    session: &ssh2::Session,
    username: &str,
    path: &Path,
) -> std::result::Result<(), ssh2::Error> {
    let mut agent = session.agent()?;
    agent.set_identity_path(path)?;
    agent.connect()?;
    agent.list_identities()?;
    let mut last_error = ssh2::Error::new(
        ssh2::ErrorCode::Session(-18),
        crate::i18n::text("msg.ad39ee5715d9a0e0"),
    );
    for identity in agent.identities()? {
        match agent.userauth(username, &identity) {
            Ok(()) => return Ok(()),
            Err(error) if transient_ssh(&error) => return Err(error),
            Err(error) => last_error = error,
        }
    }
    Err(last_error)
}

impl Worker<'_> {
    fn serve(&mut self, receive: &Receiver<Request>) -> Result<()> {
        let initial = self.connect(false, true)?;
        let (key, _) = initial
            .session
            .host_key()
            .context(crate::file_ops::LocalizedFileError("msg.c1683af24f14c2d0"))?;
        let profile = self.profile;
        let identity = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(
                &profile.host,
                profile.port,
                &profile.user,
                key
            ))?)
        );
        if let Some(sftp) = &initial.sftp {
            let home = remote_string(sftp.realpath(Path::new("."))?)?;
            self.send.send(Event::Connected { home: home.clone() })?;
            list(sftp, 0, &home, self.send)?;
        } else {
            self.send.send(Event::Connected { home: "/".into() })?;
            if let Err(error) = scp::list(&initial.session, ".", 0, self.send, self.stop, self.stop)
            {
                let error = Arc::new(error);
                let original = NoticeKind::HomeOpen.display(&error);
                self.send.send(Event::NoticeDetail {
                    kind: NoticeKind::HomeOpen,
                    error: error.clone(),
                    original: original.clone(),
                })?;
                self.send.send(Event::Notice(original))?;
            }
        }
        let mut transport = Some(initial);
        while !self.stop.load(Ordering::Relaxed) {
            let request = match receive.recv_timeout(Duration::from_millis(200)) {
                Ok(request) => request,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if let Some(transport) = &mut transport {
                        transport.keepalive_if_due()?;
                    }
                    continue;
                }
                Err(_) => break,
            };
            self.send.send(Event::Started(request.id))?;
            let result = self.run(&mut transport, &identity, &request);
            let event = match result {
                Ok(()) => Event::Finished { id: request.id },
                Err(error) => {
                    let error = Arc::new(error);
                    self.send.send(Event::FailureDetail {
                        id: request.id,
                        error: error.clone(),
                    })?;
                    Event::Failed {
                        id: request.id,
                        message: format!("{error:#}"),
                    }
                }
            };
            self.send.send(event)?;
            if transport.is_none() {
                bail!(crate::file_ops::LocalizedFileError("msg.d1d389af0d1f4ae7"));
            }
        }
        Ok(())
    }

    fn run(
        &mut self,
        transport: &mut Option<Transport>,
        identity: &str,
        request: &Request,
    ) -> Result<()> {
        for attempt in 0..=2u8 {
            check_cancel(self.stop, &request.cancel)?;
            if attempt > 0 {
                let seconds = 1 << (attempt - 1);
                self.send.send(Event::Retrying {
                    id: request.id,
                    attempt,
                    seconds,
                })?;
                let deadline = Instant::now() + Duration::from_secs(u64::from(seconds));
                while Instant::now() < deadline {
                    check_cancel(self.stop, &request.cancel)?;
                    thread::sleep(Duration::from_millis(50));
                }
                match self.connect(true, true) {
                    Ok(connected) => *transport = Some(connected),
                    Err(error) if attempt < 2 && transient(&error) => continue,
                    Err(error) => {
                        return Err(error
                            .context(crate::file_ops::LocalizedFileError("msg.2fa21fc970a72302")))
                    }
                }
                check_cancel(self.stop, &request.cancel)?;
            }
            let current = transport
                .as_ref()
                .context(crate::file_ops::LocalizedFileError("msg.de24698b323bc0a4"))?;
            let result = execute(current, identity, request, self.send, self.stop);
            if let Err(error) = &result {
                let network_failed = transient(error)
                    || (request.operation.can_retry()
                        && !request.cancel.load(Ordering::Relaxed)
                        && !self.stop.load(Ordering::Relaxed)
                        && opaque_io(error)
                        && current.sftp.as_ref().is_some_and(|sftp| {
                            sftp.stat(Path::new("."))
                                .as_ref()
                                .err()
                                .is_some_and(transient_ssh)
                        }));
                if network_failed {
                    self.close_broken(transport);
                    if error.downcast_ref::<UnconfirmedRename>().is_none()
                        && request.operation.can_retry()
                        && attempt < 2
                    {
                        continue;
                    }
                }
            }
            return result;
        }
        unreachable!("retry loop returns on the last attempt")
    }

    fn close_broken(&self, transport: &mut Option<Transport>) {
        if let Ok(mut socket) = self.socket.lock() {
            if let Some(socket) = socket.take() {
                let _ = socket.shutdown(Shutdown::Both);
            }
        }
        drop(transport.take());
    }
}

#[derive(Debug)]
struct UnconfirmedRename;

impl std::fmt::Display for UnconfirmedRename {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(crate::i18n::text("msg.164c9e78caaf30ef"))
    }
}

fn transient_ssh(error: &ssh2::Error) -> bool {
    matches!(
        error.code(),
        ssh2::ErrorCode::Session(-7 | -9 | -13 | -30 | -43) | ssh2::ErrorCode::SFTP(6 | 7)
    )
}

fn transient(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<ssh2::Error>()
            .is_some_and(transient_ssh)
            || cause.downcast_ref::<std::io::Error>().is_some_and(|io| {
                use std::io::ErrorKind::*;
                matches!(
                    io.kind(),
                    ConnectionReset
                        | ConnectionAborted
                        | ConnectionRefused
                        | BrokenPipe
                        | TimedOut
                        | NotConnected
                ) || io
                    .get_ref()
                    .and_then(|inner| inner.downcast_ref::<ssh2::Error>())
                    .is_some_and(transient_ssh)
            })
    })
}

fn opaque_io(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause.downcast_ref::<std::io::Error>().is_some_and(|io| {
            matches!(
                io.kind(),
                std::io::ErrorKind::Other | std::io::ErrorKind::UnexpectedEof
            )
        })
    })
}

fn remote_string(path: PathBuf) -> Result<String> {
    let value = path.into_os_string().into_string().map_err(|_| {
        anyhow::anyhow!(crate::file_ops::LocalizedFileError("msg.68f1758e329f39af"))
    })?;
    #[cfg(windows)]
    let value = value.replace('\\', "/");
    Ok(value)
}

fn list(sftp: &Sftp, id: u64, path: &str, send: &EventSender) -> Result<()> {
    let canonical = sftp.realpath(Path::new(path))?;
    let canonical = remote_string(canonical)?;
    let mut directory = sftp.opendir(Path::new(&canonical))?;
    let mut entries = Vec::new();
    while let Some((name, stat)) = tree::next_remote_entry(&mut directory)? {
        let path = crate::files::remote_child(&canonical, &name)?;
        entries.push(Entry {
            name,
            path,
            directory: stat.is_dir(),
            regular: stat.is_file(),
            size: stat.size,
            mode: stat.perm,
            modified: stat.mtime,
        });
    }
    entries.sort_by(|a, b| {
        b.directory
            .cmp(&a.directory)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    send.send(Event::Listed {
        id,
        path: canonical,
        entries,
    })?;
    Ok(())
}

fn empty_stat() -> FileStat {
    FileStat {
        size: None,
        uid: None,
        gid: None,
        perm: None,
        atime: None,
        mtime: None,
    }
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace("'", "'\"'\"'"))
}

fn root_backup_path(temporary: &str, path: &str) -> String {
    format!(
        "{path}.qz-backup-{:x}",
        Sha256::digest(temporary.as_bytes())
    )
}
const ROOT_READY_MARKER: &[u8] = b"__QZ_ROOT_READY__";

fn root_prompt_ready(banner: &[u8]) -> bool {
    let Some(pos) = banner
        .windows(ROOT_READY_MARKER.len())
        .rposition(|window| window == ROOT_READY_MARKER)
    else {
        return false;
    };
    let after = &banner[pos + ROOT_READY_MARKER.len()..];
    let Some(last_line) = after
        .split(|&byte| byte == b'\n' || byte == b'\r')
        .rev()
        .map(|line| line.trim_ascii())
        .find(|line| !line.is_empty())
    else {
        return false;
    };
    let Some(stem) = last_line.strip_suffix(b":") else {
        return false;
    };
    let stem = stem.trim_ascii();
    if stem.is_empty() || stem.contains(&b':') {
        return false;
    }
    let lowered: Vec<u8> = stem.iter().map(u8::to_ascii_lowercase).collect();
    lowered == b"password" || lowered.ends_with(b" password")
}

fn validate_zip_entries(listing: &[u8]) -> Result<()> {
    let text = std::str::from_utf8(listing).context(
        crate::i18n::text("msg.2138aa322edc18d3"),
    )?;
    for raw_line in text.lines() {
        let entry = raw_line.trim_end_matches('\r');
        if entry.is_empty() {
            continue;
        }
        if entry.starts_with('/')
            || entry.starts_with('\\')
            || entry.contains('\\')
            || entry.chars().any(char::is_control)
            || entry
                .split('/')
                .any(|segment| segment == "..")
        {
            bail!(
                crate::i18n::text("msg.2138aa322edc18d3")
            );
        }
        let bytes = entry.as_bytes();
        if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            bail!(
                crate::i18n::text("msg.2138aa322edc18d3")
            );
        }
    }
    Ok(())
}

fn validate_zip_modes(listing: &[u8]) -> Result<()> {
    let text = std::str::from_utf8(listing).context(
        crate::i18n::text("msg.2138aa322edc18d3"),
    )?;
    for raw_line in text.lines() {
        let line = raw_line.trim_end_matches('\r');
        let bytes = line.as_bytes();
        if bytes.len() >= 10
            && bytes[0] == b'l'
            && bytes[1..10]
                .iter()
                .all(|b| matches!(b, b'r' | b'w' | b'x' | b'-' | b's' | b'S' | b't' | b'T'))
        {
            bail!(crate::i18n::text("msg.2138aa322edc18d3"));
        }
    }
    Ok(())
}

pub(crate) fn valid_save_account(account: &str) -> bool {
    !account.starts_with('-')
        && !account.is_empty()
        && account.len() <= 64
        && account.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-$".contains(&b))
}

fn root_write_inner(temporary: &str, path: &str, alternate: bool) -> String {
    let staged = if alternate { "\"$work/staged\"".into() } else { shell_quote(temporary) };
    let expected = if alternate { "\"$work/expected\"".into() } else { shell_quote(&format!("{temporary}.original")) };
    let inner = format!(
        "[ ! -L {target} ] || exit 74; sibling=$(mktemp {template}) || exit 74; trap 'rm -f -- \"$sibling\"; if [ -n \"${{work-}}\" ]; then rm -f -- \"$work/staged\" \"$work/expected\" \"$work/data\"; rmdir -- \"$work\"; fi' EXIT; cat -- {staged} > \"$sibling\" || exit 74; owner=$(ls -nd -- {target} | awk '{{print $3 \":\" $4}}') || exit 74; current=$(ls -nd -- \"$sibling\" | awk '{{print $3 \":\" $4}}') || exit 74; mode=$(stat -c '%a' {target} 2>/dev/null || stat -f '%OLp' {target} 2>/dev/null) || exit 74; if [ \"$owner\" != \"$current\" ]; then chown -- \"$owner\" \"$sibling\" || exit 74; fi; chmod -- \"$mode\" \"$sibling\" && sync || exit 74; cmp -s -- {expected} {target} || exit 73; backup={backup_directory}; mkdir -m 700 -- \"$backup\" || exit 74; mv -- {target} \"$backup/original\" || exit 74; if [ -L \"$backup/original\" ] || ! cmp -s -- {expected} \"$backup/original\"; then [ ! -e {target} ] && ln -- \"$backup/original\" {target}; exit 73; fi; if [ -e {target} ] || ! ln -- \"$sibling\" {target}; then [ ! -e {target} ] && ln -- \"$backup/original\" {target}; exit 73; fi",
        target = shell_quote(path),
        backup_directory = shell_quote(&root_backup_path(temporary, path)),
        template = shell_quote(&format!("{path}.qz-edit-XXXXXXXX")),
    );
    if alternate {
        format!(
            "umask 077; work=$(mktemp -d /tmp/.qz-save-XXXXXXXX) || exit 74; trap 'rm -f -- \"$work/staged\" \"$work/expected\" \"$work/data\"; rmdir -- \"$work\"' EXIT; recv() {{ : > \"$work/data\" || return 1; while IFS= read -r line; do if [ \"$line\" = . ]; then base64 -d < \"$work/data\" > \"$1\"; return $?; fi; printf '%s' \"$line\" >> \"$work/data\" || return 1; done; return 1; }}; stty -echo || exit 74; printf '__QZ_SAVE_INPUT__'; recv \"$work/staged\" && recv \"$work/expected\" || exit 74; {inner}"
        )
    } else {
        format!("unset work; {inner}")
    }
}

fn root_write_command(temporary: &str, path: &str, account: Option<&str>) -> String {
    let alternate = account.is_some_and(|account| account != "root");
    let quoted_inner = shell_quote(&root_write_inner(temporary, path, alternate));
    if let Some(account) = account {
        let account = if account == "root" { "root".into() } else { shell_quote(account) };
        format!("stty -echo || exit 1; printf '__QZ_ROOT_READY__'; LC_ALL=C exec su {account} -c {quoted_inner}")
    } else {
        format!("exec sudo -n sh -c {quoted_inner}")
    }
}

const ALTERNATE_RAW_CHUNK_BYTES: usize = 180;

fn write_alternate_payload(
    values: [&str; 2],
    stop: &AtomicBool,
    cancel: &AtomicBool,
    mut write_line: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    for value in values {
        for chunk in value.as_bytes().chunks(ALTERNATE_RAW_CHUNK_BYTES) {
            check_cancel(stop, cancel)?;
            let mut encoded = Zeroizing::new(base64::engine::general_purpose::STANDARD.encode(chunk));
            encoded.push('\n');
            write_line(encoded.as_bytes())?;
        }
        check_cancel(stop, cancel)?;
        write_line(b".\n")?;
    }
    Ok(())
}

fn ensure_regular_file_before_write(
    is_regular_file: bool,
    open_write: impl FnOnce() -> Result<()>,
) -> Result<()> {
    if !is_regular_file {
        bail!(crate::file_ops::LocalizedFileError("msg.582f2f916f8ef4f9"));
    }
    open_write()
}

fn is_zip_archive_path(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".zip")
}

fn archive_compress_command(parent: &str, path: &str, name: &str) -> String {
    let archive = format!("{path}.tar.gz");
    format!(
        "cd {} && test ! -e {} && test ! -L {} && tar -czf {} -- {}",
        shell_quote(parent),
        shell_quote(&archive),
        shell_quote(&archive),
        shell_quote(&archive),
        shell_quote(name)
    )
}

fn copy_remote_command(source: &str, destination: &str, overwrite: bool) -> String {
    let src = shell_quote(source);
    let dst = shell_quote(destination);
    if overwrite {
        format!(
            "if [ ! -L {src} ] && [ -d {src} ]; then [ ! -L {dst} ] && mkdir -p -- {dst} && cp -PRp -- {src}/. {dst}/; else [ ! -L {dst} ] && [ ! -d {dst} ] && cp -Pp -- {src} {dst}; fi"
        )
    } else {
        format!("test ! -e {dst} && test ! -L {dst} && cp -PRp -- {src} {dst}")
    }
}

fn next_copy_remote_destination(
    directory: &str,
    name: &str,
    source_is_dir: bool,
    mut exists: impl FnMut(&str) -> Result<bool>,
) -> Result<String> {
    let (stem, ext) = if !source_is_dir {
        match name.rsplit_once('.') {
            Some((s, e)) if !s.is_empty() => (s, Some(e)),
            _ => (name, None),
        }
    } else {
        (name, None)
    };
    for index in 1..=999usize {
        let candidate_name = match (index, ext) {
            (1, Some(e)) => format!("{stem} - Copy.{e}"),
            (1, None) => format!("{stem} - Copy"),
            (n, Some(e)) => format!("{stem} - Copy ({n}).{e}"),
            (n, None) => format!("{stem} - Copy ({n})"),
        };
        let candidate = crate::files::remote_child(directory, &candidate_name)?;
        if !exists(&candidate)? {
            return Ok(candidate);
        }
    }
    bail!(crate::file_ops::LocalizedFileError("msg.620376e7712d5a88"))
}

fn root_write_sudo_su_command(temporary: &str, path: &str) -> String {
    let quoted_inner = shell_quote(&root_write_inner(temporary, path, false));
    format!("exec sudo -n su root -c {quoted_inner}")
}

fn atomic_write_text(
    sftp: &Sftp,
    path: &str,
    text: &str,
    original: &str,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<String> {
    let attributes = sftp.lstat(Path::new(path))?;
    if !attributes.is_file() {
        bail!(crate::file_ops::LocalizedFileError("msg.582f2f916f8ef4f9"));
    }
    let token = crate::transfer_stage::Checkpoint::new(crate::transfer_stage::Stamp {
        size: text.len() as u64,
        modified_ns: None,
    })?;
    let temporary = token.remote_path(path);
    let backup = format!("{temporary}.original");
    let result = (|| -> Result<()> {
        let mut file = sftp.open_mode(
            Path::new(&temporary),
            OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUSIVE,
            0o600,
            OpenType::File,
        )?;
        for chunk in text.as_bytes().chunks(65536) {
            check_cancel(stop, cancel)?;
            file.write_all(chunk)?;
        }
        let mut preserved = empty_stat();
        preserved.perm = attributes.perm;
        preserved.uid = attributes.uid;
        preserved.gid = attributes.gid;
        file.setstat(preserved)?;
        let synced = file.fsync();
        let closed = file.close();
        if let Err(error) = synced {
            if error.code() != ssh2::ErrorCode::SFTP(8) {
                return Err(error.into());
            }
        }
        closed?;
        check_cancel(stop, cancel)?;
        if read_text(sftp, path)? != original {
            bail!(crate::file_ops::LocalizedFileError("msg.296add800f3c01e5"));
        }
        sftp.rename(
            Path::new(path),
            Path::new(&backup),
            Some(RenameFlags::empty()),
        )?;
        let publication = (|| -> Result<()> {
            if !sftp.lstat(Path::new(&backup))?.is_file() {
                bail!(crate::file_ops::LocalizedFileError("msg.296add800f3c01e5"));
            }
            if read_text(sftp, &backup)? != original {
                bail!(crate::file_ops::LocalizedFileError("msg.296add800f3c01e5"));
            }
            check_cancel(stop, cancel)?;
            sftp.rename(
                Path::new(&temporary),
                Path::new(path),
                Some(RenameFlags::empty()),
            )?;
            Ok(())
        })();
        if let Err(error) = publication {
            if sftp
                .rename(
                    Path::new(&backup),
                    Path::new(path),
                    Some(RenameFlags::empty()),
                )
                .is_err()
            {
                return Err(error.context(crate::tr_format!("msg.0e772a52bcd66da9", path = backup)));
            }
            return Err(error);
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = sftp.unlink(Path::new(&temporary));
    }
    result.map(|()| backup)
}

fn fast_search_entry(record: &[u8], root: &str, query: &str) -> Result<Option<Entry>> {
    if record.len() < 2 || !b"bcdflpsD".contains(&record[0]) {
        bail!(crate::file_ops::LocalizedFileError("msg.a8ed313dbda33f9b"));
    }
    let path = std::str::from_utf8(&record[1..])
        .context(crate::file_ops::LocalizedFileError("msg.2ec4b43898c380af"))?;
    if path == root {
        return Ok(None);
    }
    if !crate::files::within_directory(root, path) {
        bail!(crate::file_ops::LocalizedFileError("msg.0e9ee9337eb3976e"));
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    if !name.to_lowercase().contains(query) {
        return Ok(None);
    }
    Ok(Some(Entry {
        path: path.to_owned(),
        name: name.to_owned(),
        directory: record[0] == b'd',
        regular: record[0] == b'f',
        size: None,
        mode: None,
        modified: None,
    }))
}

fn search_remote_fast(
    session: &ssh2::Session,
    root: &str,
    query: &str,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<Option<(Vec<Entry>, Vec<String>)>> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        bail!(crate::file_ops::LocalizedFileError("msg.eaeb08a8b80d46df"));
    }
    let mut channel = match session.channel_session() {
        Ok(channel) => channel,
        Err(_) => return Ok(None),
    };
    let command = format!(
        "LC_ALL=C find -P {} -maxdepth 128 -printf '%y%p\\0' 2>/dev/null",
        shell_quote(root)
    );
    if channel.exec(&command).is_err() {
        return Ok(None);
    }
    struct BlockingGuard(ssh2::Session, bool);
    impl Drop for BlockingGuard {
        fn drop(&mut self) {
            self.0.set_blocking(self.1);
        }
    }
    let _blocking = BlockingGuard(session.clone(), session.is_blocking());
    session.set_blocking(false);
    let mut entries = Vec::new();
    let mut warnings = Vec::new();
    let mut pending = Vec::new();
    let mut buffer = [0u8; 16384];
    let mut scanned = 0usize;
    loop {
        if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
            let _ = channel.close();
            bail!(crate::file_ops::LocalizedFileError("msg.c1a883622f70b797"));
        }
        if let Err(error) = check_cancel(stop, cancel) {
            let _ = channel.close();
            return Err(error);
        }
        let count = match channel.read(&mut buffer) {
            Ok(0) => {
                if channel.eof() {
                    break;
                }
                thread::sleep(Duration::from_millis(2));
                continue;
            }
            Ok(count) => count,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(2));
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        for &byte in &buffer[..count] {
            if byte == 0 {
                scanned += 1;
                if let Some(entry) = fast_search_entry(&pending, root, &query)? {
                    entries.push(entry);
                }
                pending.clear();
                if scanned >= 1_000_000 || entries.len() >= 20_000 {
                    warnings.push(crate::i18n::text("msg.0741a1290969f2af").into());
                    let _ = channel.close();
                    entries.sort_by_cached_key(|entry| entry.path.to_lowercase());
                    return Ok(Some((entries, warnings)));
                }
            } else {
                pending.push(byte);
                if pending.len() > 1024 * 1024 {
                    let _ = channel.close();
                    bail!(crate::file_ops::LocalizedFileError("msg.66107ac7842a8648"));
                }
            }
        }
    }
    let close_deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Err(error) = check_cancel(stop, cancel) {
            let _ = channel.close();
            return Err(error);
        }
        if Instant::now() >= close_deadline {
            let _ = channel.close();
            bail!(crate::file_ops::LocalizedFileError("msg.3d1879a263cede47"));
        }
        match channel.wait_close() {
            Ok(()) => break,
            Err(error) if error.code() == ssh2::ErrorCode::Session(-37) => {
                thread::sleep(Duration::from_millis(2));
            }
            Err(error) => return Err(error.into()),
        }
    }
    let status = channel.exit_status()?;
    if scanned == 0 && status != 0 {
        return Ok(None);
    }
    if !pending.is_empty() {
        bail!(crate::file_ops::LocalizedFileError("msg.201414059c1af8cf"));
    }
    if status != 0 {
        warnings.push(crate::i18n::text("msg.32de03fce052fb93").into());
    }
    warnings.push(crate::i18n::text("msg.ac53b58c9c13afe4").into());
    entries.sort_by_cached_key(|entry| entry.path.to_lowercase());
    Ok(Some((entries, warnings)))
}

fn read_text(sftp: &Sftp, path: &str) -> Result<String> {
    let mut file = sftp.open(Path::new(path))?;
    if file.stat()?.size.unwrap_or(0) > 4 * 1024 * 1024 {
        bail!(crate::file_ops::LocalizedFileError("msg.4d67a7eba3ad539d"));
    }
    let mut text = String::new();
    file.take(4 * 1024 * 1024 + 1).read_to_string(&mut text)?;
    if text.len() > 4 * 1024 * 1024 {
        bail!(crate::file_ops::LocalizedFileError("msg.4d67a7eba3ad539d"));
    }
    if text.contains('\0') {
        bail!(crate::file_ops::LocalizedFileError("msg.c0e59774d0316df6"));
    }
    Ok(text)
}

fn bounded_channel_output(
    session: &ssh2::Session,
    channel: &mut ssh2::Channel,
    stop: &AtomicBool,
    cancel: &AtomicBool,
    budget: usize,
    capture_stdout: bool,
) -> Result<(i32, Vec<u8>)> {
    struct BlockingGuard(ssh2::Session, bool);
    impl Drop for BlockingGuard {
        fn drop(&mut self) {
            self.0.set_blocking(self.1);
        }
    }
    let _blocking = BlockingGuard(session.clone(), session.is_blocking());
    session.set_blocking(false);
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut total = 0usize;
    let mut stdout = Vec::new();
    let mut buffer = [0u8; 8192];
    let result = (|| -> Result<i32> {
        loop {
            check_cancel(stop, cancel)?;
            if Instant::now() >= deadline {
                bail!(crate::file_ops::LocalizedFileError("msg.0c385e47419c1cc3"));
            }
            let mut read_any = false;
            for stream in 0..=1 {
                let read = if stream == 0 {
                    channel.read(&mut buffer)
                } else {
                    channel.stderr().read(&mut buffer)
                };
                match read {
                    Ok(n) => {
                        total += n;
                        if total > budget {
                            if budget == 1024 * 1024 {
                                bail!(crate::file_ops::LocalizedFileError("msg.1cb67dc274c20db9"));
                            }
                            bail!(crate::tr_format!("msg.27efa53b31824ba9", budget = budget));
                        }
                        if stream == 0 && capture_stdout {
                            stdout.extend_from_slice(&buffer[..n]);
                        }
                        read_any |= n > 0;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(error) => return Err(error.into()),
                }
            }
            if channel.eof() && !read_any {
                break;
            }
            if !read_any {
                thread::sleep(Duration::from_millis(2));
            }
        }
        loop {
            check_cancel(stop, cancel)?;
            if Instant::now() >= deadline {
                bail!(crate::file_ops::LocalizedFileError("msg.3d1879a263cede47"));
            }
            match channel.wait_close() {
                Ok(()) => break,
                Err(error) if error.code() == ssh2::ErrorCode::Session(-37) => {
                    thread::sleep(Duration::from_millis(2))
                }
                Err(error) => return Err(error.into()),
            }
        }
        Ok(channel.exit_status()?)
    })();
    if result.is_err() {
        let _ = channel.close();
    }
    result.map(|status| (status, stdout))
}
fn bounded_channel_status(
    session: &ssh2::Session,
    channel: &mut ssh2::Channel,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<i32> {
    bounded_channel_output(session, channel, stop, cancel, 1024 * 1024, false)
        .map(|(status, _)| status)
}
fn read_file_command(
    session: &ssh2::Session,
    command: &str,
    stop: &AtomicBool,
    cancel: &AtomicBool,
    budget: usize,
) -> Result<Vec<u8>> {
    ensure_file_budget(budget)?;
    check_cancel(stop, cancel)?;
    let mut channel = session.channel_session()?;
    channel.exec(command)?;
    channel.send_eof()?;
    let result = bounded_channel_output(session, &mut channel, stop, cancel, budget, true);
    if result.is_err() {
        let blocking = session.is_blocking();
        session.set_blocking(false);
        drop(channel);
        session.set_blocking(blocking);
        return result.map(|(_, bytes)| bytes);
    }
    let (status, bytes) = result?;
    if status != 0 {
        bail!(crate::tr_format!("msg.8b6137cc717eb467", status = status));
    }
    Ok(bytes)
}
fn ensure_file_budget(budget: usize) -> Result<()> {
    if budget == 0 || budget > 8 * 1024 * 1024 {
        bail!(crate::file_ops::LocalizedFileError("msg.00b932baa91644da"));
    }
    Ok(())
}

fn run_file_command(
    session: &ssh2::Session,
    command: &str,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<()> {
    check_cancel(stop, cancel)?;
    let mut channel = session.channel_session()?;
    channel.exec(command)?;
    let result = bounded_channel_status(session, &mut channel, stop, cancel);
    if result.is_err() {
        let blocking = session.is_blocking();
        session.set_blocking(false);
        drop(channel);
        session.set_blocking(blocking);
        return result.map(|_| ());
    }
    let status = result?;
    if status != 0 {
        bail!(crate::tr_format!("msg.4b9857360a1da0c7", status = status));
    }
    Ok(())
}

fn cancelled_request(stop: &AtomicBool, request: &Request) -> bool {
    stop.load(Ordering::Relaxed) || request.cancel.load(Ordering::Relaxed)
}

fn execute(
    transport: &Transport,
    identity: &str,
    request: &Request,
    send: &EventSender,
    stop: &AtomicBool,
) -> Result<()> {
    if let Some(result) = request.run_backup(stop, |download| execute(transport, identity, download, send, stop)) {
        return result;
    }
    if let (None, Operation::List(path)) = (&transport.sftp, &request.operation) {
        return scp::list(
            &transport.session,
            path,
            request.id,
            send,
            stop,
            &request.cancel,
        );
    }
    if request.operation.compatibility_transfer() {
        if transport.sftp.is_some() {
            bail!(crate::file_ops::LocalizedFileError("msg.275668b211b31d73"));
        }
        return match &request.operation {
            Operation::Upload {
                local,
                remote,
                directory,
                options,
                ..
            } => {
                let transfer = scp::Transfer::new(transport, request, send, stop, *options);
                if *directory {
                    let total = crate::file_ops::local_copy_size(
                        local, &|| cancelled_request(stop, request), 0,
                    )?;
                    send.send(Event::TransferSize { id: request.id, total })?;
                    transfer.upload_tree(local, remote, 0)
                } else {
                    transfer.upload_compat(local, remote)
                }
            }
            Operation::Download {
                local,
                remote,
                directory,
                options,
                ..
            } => {
                let transfer = scp::Transfer::new(transport, request, send, stop, *options);
                if *directory {
                    let total = transfer.download_size(remote, 0)?;
                    send.send(Event::TransferSize { id: request.id, total })?;
                    transfer.download_tree(remote, local, 0)
                } else {
                    transfer.download(remote, local)
                }
            }
            _ => unreachable!("compatibility transfers are uploads or downloads"),
        };
    }
    let sftp = transport
        .sftp
        .as_ref()
        .context(crate::file_ops::LocalizedFileError("msg.407c000658e77010"))?;
    match &request.operation {
        Operation::List(path) => list(sftp, request.id, path, send),
        Operation::SearchNames { root, query } => {
            let root = remote_string(sftp.realpath(Path::new(root))?)?;
            if let Some((entries, warnings)) =
                search_remote_fast(&transport.session, &root, query, stop, &request.cancel)?
            {
                send.send(Event::SearchResults {
                    id: request.id,
                    entries,
                    warnings,
                })?;
                return Ok(());
            }
            let (entries, warnings) = crate::file_ops::search_names(
                &root,
                query,
                || stop.load(Ordering::Relaxed) || request.cancel.load(Ordering::Relaxed),
                |path| {
                    let mut directory = sftp.opendir(Path::new(path))?;
                    let mut entries = Vec::new();
                    while let Some((name, _stat)) = tree::next_remote_entry(&mut directory)? {
                        check_cancel(stop, &request.cancel)?;
                        let child = crate::files::remote_child(path, &name)?;
                        let stat = sftp.lstat(Path::new(&child))?;
                        entries.push(Entry {
                            path: child,
                            name,
                            directory: stat.is_dir(),
                            regular: stat.is_file(),
                            size: stat.size,
                            mode: stat.perm,
                            modified: stat.mtime,
                        });
                    }
                    Ok(entries)
                },
            )?;
            send.send(Event::SearchResults {
                id: request.id,
                entries,
                warnings,
            })?;
            Ok(())
        }
        Operation::ReadText(path) => {
            let text = read_text(sftp, path)?;
            send.send(Event::Text {
                path: path.clone(),
                text,
            })?;
            Ok(())
        }
        Operation::CreateFile(path) => {
            let mut file = sftp.open_mode(
                Path::new(path),
                OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUSIVE,
                0o644,
                OpenType::File,
            )?;
            file.close()?;
            send.send(Event::Text {
                path: path.clone(),
                text: String::new(),
            })?;
            Ok(())
        }
        Operation::RemoveVerified {
            path,
            staged,
            directory,
        } => {
            let temp = tempfile::tempdir()?;
            let checked = temp.path().join("verified-source");
            let token = Checkpoint::new(Stamp {
                size: 0,
                modified_ns: None,
            })?;
            let captured = format!("{}.move", token.remote_path(path));
            sftp.rename(
                Path::new(path),
                Path::new(&captured),
                Some(RenameFlags::empty()),
            )?;
            let download = Request {
                id: request.id,
                cancel: request.cancel.clone(),
                completion: None,
                operation: Operation::Download {
                    remote: captured.clone(),
                    local: checked.clone(),
                    directory: *directory,
                    options: Options {
                        preserve_time: false,
                        resume: false,
                        overwrite: false,
                    },
                    protocol: FileProtocol::Sftp,
                },
            };
            let result = (|| -> Result<()> {
                execute(transport, identity, &download, send, stop)?;
                crate::file_ops::verify_same_tree(&checked, staged, &request.cancel)?;
                check_cancel(stop, &request.cancel)?;
                if remote_metadata(sftp, path)?.is_some() {
                    bail!(crate::file_ops::LocalizedFileError("msg.70777488b7259898"));
                }
                if *directory {
                    tree::remove(sftp, &captured, request, send, stop)?;
                } else {
                    remove_remote(sftp, &captured)?;
                }
                Ok(())
            })();
            if result.is_err() {
                if sftp
                    .rename(
                        Path::new(&captured),
                        Path::new(path),
                        Some(RenameFlags::empty()),
                    )
                    .is_err()
                {
                    return result.with_context(|| {
                        crate::tr_format!("msg.0e772a52bcd66da9", path = captured)
                    });
                }
            }
            result
        }
        Operation::WriteText {
            path,
            text,
            original,
            password,
        } => {
            if text.len() > 4 * 1024 * 1024 {
                bail!(crate::file_ops::LocalizedFileError("msg.116cbc28dfd2b361"));
            }
            if read_text(sftp, path)? != *original {
                bail!(crate::file_ops::LocalizedFileError("msg.402a437ce6a1ef86"));
            }
            let saved_backup;
            let ordinary = (|| -> Result<String> {
                let is_regular = sftp.lstat(Path::new(path))?.is_file();
                ensure_regular_file_before_write(is_regular, || {
                    sftp.open_mode(Path::new(path), OpenFlags::WRITE, 0o644, OpenType::File)?
                        .close()?;
                    Ok(())
                })?;
                atomic_write_text(sftp, path, text, original, stop, &request.cancel)
            })();
            match ordinary {
                Ok(backup) => saved_backup = backup,
                Err(error) if error.downcast_ref::<ssh2::Error>().is_some_and(|e| e.code() == ssh2::ErrorCode::SFTP(3)) => {
                    if password.as_ref().is_some_and(|(account, value)| {
                        !valid_save_account(account) || value.contains(['\n', '\r', '\0'])
                    }) {
                        bail!(crate::file_ops::LocalizedFileError("msg.e226a01936611c5e"));
                    }
                    let account = password.as_ref().map(|(account, _)| account.as_str());
                    let alternate = account.is_some_and(|account| account != "root");
                    let temporary = format!(
                        "/tmp/.codebase-edit-{}-{}-{}",
                        std::process::id(),
                        request.id,
                        std::time::SystemTime::now()
                            .duration_since(UNIX_EPOCH)?
                            .as_nanos()
                    );
                    let mut staged_created = false;
                    let mut expected_created = false;
                    let result = (|| -> Result<()> {
                        if !alternate {
                        let mut staged = sftp.open_mode(
                            Path::new(&temporary),
                            OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUSIVE,
                            0o600,
                            OpenType::File,
                        )?;
                        staged_created = true;
                        staged.write_all(text.as_bytes())?;
                        staged.close()?;
                        let mut expected = sftp.open_mode(
                            Path::new(&format!("{temporary}.original")),
                            OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUSIVE,
                            0o600,
                            OpenType::File,
                        )?;
                        expected_created = true;
                        expected.write_all(original.as_bytes())?;
                        expected.close()?;
                        }
                        let run_attempt = |command: &str, use_pty: bool| -> Result<i32> {
                            let mut channel = transport.session.channel_session()?;
                            if use_pty {
                                channel.request_pty("xterm", None, Some((80, 24, 0, 0)))?;
                            }
                            channel.exec(command)?;
                            if let Some((_, password)) = password {
                                let mut banner = Vec::new();
                                let mut byte = [0u8; 1];
                                while !root_prompt_ready(&banner) {
                                    check_cancel(stop, &request.cancel)?;
                                    if channel.read(&mut byte)? == 0 || banner.len() > 64 * 1024 {
                                        bail!(crate::file_ops::LocalizedFileError("msg.d352a9a56d040622"));
                                    }
                                    banner.push(byte[0]);
                                }
                                channel.write_all(password.as_bytes())?;
                                channel.write_all(b"\n")?;
                                if alternate {
                                    let mut received = Vec::new();
                                    while !received.ends_with(b"__QZ_SAVE_INPUT__") {
                                        check_cancel(stop, &request.cancel)?;
                                        if channel.read(&mut byte)? == 0 || received.len() >= 64 * 1024 {
                                            bail!(crate::file_ops::LocalizedFileError("msg.e226a01936611c5e"));
                                        }
                                        received.push(byte[0]);
                                    }
                                    struct BlockingGuard(ssh2::Session, bool);
                                    impl Drop for BlockingGuard {
                                        fn drop(&mut self) {
                                            self.0.set_blocking(self.1);
                                        }
                                    }
                                    let _blocking = BlockingGuard(
                                        transport.session.clone(),
                                        transport.session.is_blocking(),
                                    );
                                    transport.session.set_blocking(false);
                                    let mut drain_buf = [0u8; 4096];
                                    let mut drained = 0usize;
                                    write_alternate_payload(
                                        [text.as_str(), original.as_str()],
                                        stop,
                                        &request.cancel,
                                        |line| {
                                            let mut offset = 0usize;
                                            while offset < line.len() {
                                                check_cancel(stop, &request.cancel)?;
                                                loop {
                                                    match channel.read(&mut drain_buf) {
                                                        Ok(0) => break,
                                                        Ok(n) => {
                                                            drained += n;
                                                            if drained > 1024 * 1024 {
                                                                let _ = channel.close();
                                                                bail!(crate::file_ops::LocalizedFileError("msg.9c542509774e0786"));
                                                            }
                                                        }
                                                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                                                        Err(error) => return Err(error.into()),
                                                    }
                                                }
                                                match channel.write(&line[offset..]) {
                                                    Ok(0) => thread::sleep(Duration::from_millis(2)),
                                                    Ok(written) => offset += written,
                                                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                                                        thread::sleep(Duration::from_millis(2));
                                                    }
                                                    Err(error) => return Err(error.into()),
                                                }
                                            }
                                            Ok(())
                                        },
                                    )?;
                                }
                            }
                            let mut discarded = [0u8; 4096];
                            let mut total = 0usize;
                            loop {
                                check_cancel(stop, &request.cancel)?;
                                let count = channel.read(&mut discarded)?;
                                if count == 0 {
                                    break;
                                }
                                total += count;
                                if total > 1024 * 1024 {
                                    let _ = channel.close();
                                    bail!(crate::file_ops::LocalizedFileError("msg.9c542509774e0786"));
                                }
                            }
                            channel.wait_close()?;
                            Ok(channel.exit_status()?)
                        };
                        let status = if password.is_some() {
                            let command = root_write_command(&temporary, path, account);
                            run_attempt(&command, true)?
                        } else {
                            let sh_cmd = root_write_command(&temporary, path, None);
                            let mut status = run_attempt(&sh_cmd, false)?;
                            if status != 0 && status != 73 {
                                status = run_attempt(&sh_cmd, true)?;
                            }
                            if status != 0 && status != 73 {
                                let su_cmd = root_write_sudo_su_command(&temporary, path);
                                status = run_attempt(&su_cmd, true)?;
                            }
                            status
                        };
                        if status == 73 {
                            bail!(crate::i18n::text("msg.402a437ce6a1ef86"));
                        }
                        if status != 0 {
                            send.send(Event::AdminRequired { id: request.id })?;
                            bail!(crate::file_ops::LocalizedFileError("msg.e226a01936611c5e"));
                        }
                        Ok(())
                    })();
                    if staged_created {
                        let _ = sftp.unlink(Path::new(&temporary));
                    }
                    if expected_created {
                        let _ = sftp.unlink(Path::new(&format!("{temporary}.original")));
                    }
                    result?;
                    saved_backup = format!("{}/original", root_backup_path(&temporary, path));
                }
                Err(error) => return Err(error.into()),
            }
            send.send(Event::TextSaved(path.clone()))?;
            retained_backup_notice(send, &saved_backup)?;
            Ok(())
        }
        Operation::Compress { paths, destination } => {
            let paths = crate::file_ops::reduced_paths(paths, true);
            if paths.is_empty() {
                bail!(crate::file_ops::LocalizedFileError("msg.0783f5c587a12b5b"));
            }
            let mut base = crate::files::remote_parent(&paths[0]);
            while paths
                .iter()
                .any(|path| !crate::files::within_directory(&base, path))
            {
                let parent = crate::files::remote_parent(&base);
                if parent == base {
                    break;
                }
                base = parent;
            }
            let names = paths
                .iter()
                .map(|path| {
                    path.strip_prefix(base.trim_end_matches('/'))
                        .unwrap_or(path)
                        .trim_start_matches('/')
                })
                .map(shell_quote)
                .collect::<Vec<_>>()
                .join(" ");
            let parent = crate::files::remote_parent(destination);
            let command = format!(
                "temporary=$(mktemp {}) || exit; trap 'rm -f -- \"$temporary\"' EXIT HUP INT TERM; tar -C {} -czf \"$temporary\" -- {} && [ ! -e {dest} ] && [ ! -L {dest} ] && ln -- \"$temporary\" {dest}",
                shell_quote(&format!("{parent}/.codebase-archive.XXXXXX")),
                shell_quote(&base),
                names,
                dest = shell_quote(destination)
            );
            run_file_command(&transport.session, &command, stop, &request.cancel)
        }
        Operation::CopyRemote {
            paths,
            directory,
            overwrite,
        } => {
            let directory = remote_string(sftp.realpath(Path::new(directory))?)?;
            for source in crate::file_ops::reduced_paths(paths, true) {
                let name = source
                    .rsplit('/')
                    .next()
                    .context(crate::file_ops::LocalizedFileError("msg.5eb552d8ab94b7ee"))?;
                let source_stat = remote_metadata(sftp, &source)?
                    .context(crate::file_ops::LocalizedFileError("msg.912196c89e3279d2"))?;
                let source_is_dir = source_stat.is_dir();
                let canonical_source = if source_is_dir {
                    Some(remote_string(sftp.realpath(Path::new(&source))?)?)
                } else {
                    None
                };
                let mut destination = crate::files::remote_child(&directory, name)?;
                let same_target = destination == source
                    || canonical_source.as_deref() == Some(destination.as_str());
                if same_target {
                    destination = next_copy_remote_destination(
                        &directory,
                        name,
                        source_is_dir,
                        |candidate| Ok(remote_metadata(sftp, candidate)?.is_some()),
                    )?;
                } else if crate::files::within_directory(&source, &destination)
                    || canonical_source
                        .as_deref()
                        .is_some_and(|canon| crate::files::within_directory(canon, &destination))
                {
                    bail!(crate::file_ops::LocalizedFileError("msg.620376e7712d5a88"));
                }
                let copy_cmd = copy_remote_command(&source, &destination, *overwrite);
                run_file_command(&transport.session, &copy_cmd, stop, &request.cancel)?;
            }
            Ok(())
        }
        Operation::Archive { path, extract } => {
            let parent = path
                .rsplit_once('/')
                .map(|v| v.0)
                .filter(|v| !v.is_empty())
                .unwrap_or("/");
            let name = path
                .rsplit('/')
                .next()
                .context(crate::file_ops::LocalizedFileError("msg.5eb552d8ab94b7ee"))?;
            let command = if *extract {
                let destination = format!("{path}.extracted");
                let unpack = if is_zip_archive_path(path) {
                    let listing = read_file_command(
                        &transport.session,
                        &format!("unzip -Z1 -- {}", shell_quote(path)),
                        stop,
                        &request.cancel,
                        8 * 1024 * 1024,
                    )?;
                    validate_zip_entries(&listing)?;
                    let modes = read_file_command(
                        &transport.session,
                        &format!("unzip -Z -- {}", shell_quote(path)),
                        stop,
                        &request.cancel,
                        8 * 1024 * 1024,
                    )?;
                    validate_zip_modes(&modes)?;
                    format!("unzip -n -- {}", shell_quote(path))
                } else {
                    format!(
                        "tar -xkf {} --no-same-owner --no-same-permissions",
                        shell_quote(path)
                    )
                };
                format!(
                    "mkdir -- {} && cd {} && {unpack}",
                    shell_quote(&destination),
                    shell_quote(&destination)
                )
            } else {
                archive_compress_command(parent, path, name)
            };
            run_file_command(&transport.session, &command, stop, &request.cancel)?;
            Ok(())
        }
        Operation::Mkdir(path) => Ok(sftp.mkdir(Path::new(path), 0o755)?),
        Operation::Rename { from, to } => {
            Ok(sftp.rename(Path::new(from), Path::new(to), Some(RenameFlags::empty()))?)
        }
        Operation::Remove {
            path,
            directory,
            recursive,
        } => {
            if *directory && *recursive {
                tree::remove(sftp, path, request, send, stop)?;
            } else if *directory {
                sftp.rmdir(Path::new(path))?;
            } else {
                sftp.unlink(Path::new(path))?;
            }
            Ok(())
        }
        Operation::Chmod { path, mode } => {
            if *mode > 0o7777 {
                bail!(crate::file_ops::LocalizedFileError("msg.6373ca481714831f"));
            }
            let mut stat = empty_stat();
            stat.perm = Some(*mode);
            Ok(sftp.setstat(Path::new(path), stat)?)
        }
        Operation::Upload {
            local,
            remote,
            directory,
            options,
            protocol,
        } => {
            let scp = (*protocol == FileProtocol::Scp)
                .then(|| scp::Transfer::new(transport, request, send, stop, *options));
            if *directory {
                let total = crate::file_ops::local_copy_size(
                    local, &|| cancelled_request(stop, request), 0,
                )?;
                send.send(Event::TransferSize { id: request.id, total })?;
                tree::Transfer {
                    sftp,
                    identity,
                    request,
                    send,
                    stop,
                    options: *options,
                    scp,
                }
                .upload(local, remote, 0)
            } else if let Some(scp) = scp {
                scp.upload(local, remote)
            } else {
                upload(sftp, identity, request, local, remote, *options, send, stop)
            }
        }
        Operation::BackupDownload { .. } => unreachable!("backup request was prepared"),
        Operation::Download {
            remote,
            local,
            directory,
            options,
            protocol,
        } => {
            let scp = (*protocol == FileProtocol::Scp)
                .then(|| scp::Transfer::new(transport, request, send, stop, *options));
            if *directory {
                let transfer = tree::Transfer {
                    sftp,
                    identity,
                    request,
                    send,
                    stop,
                    options: *options,
                    scp,
                };
                let total = transfer.download_size(remote, 0)?;
                send.send(Event::TransferSize { id: request.id, total })?;
                transfer.download(remote, local, 0)
            } else if let Some(scp) = scp {
                scp.download(remote, local)
            } else {
                download(sftp, identity, request, remote, local, *options, send, stop)
            }
        }
    }
}

fn copy_file(
    input: &mut impl Read,
    output: &mut impl Write,
    total: u64,
    offset: u64,
    request: &Request,
    send: &EventSender,
    stop: &AtomicBool,
) -> Result<()> {
    send.send(Event::Phase {
        id: request.id,
        label: Phase::Transfer,
    })?;
    send.send(Event::Progress {
        id: request.id,
        done: offset,
        total,
    })?;
    let mut buffer = vec![0; 64 * 1024];
    let mut done = offset;
    let mut last = Instant::now();
    loop {
        check_cancel(stop, &request.cancel)?;
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        if n as u64 > total.saturating_sub(done) {
            bail!(crate::file_ops::LocalizedFileError("msg.ed46121da714619a"));
        }
        output.write_all(&buffer[..n])?;
        done += n as u64;
        if last.elapsed() >= Duration::from_millis(100) {
            send.send(Event::Progress {
                id: request.id,
                done,
                total,
            })?;
            last = Instant::now();
        }
    }
    if done != total {
        bail!(crate::tr_format!(
            "msg.1eefe2ca713cb935",
            done = done,
            total = total
        ));
    }
    output.flush()?;
    check_cancel(stop, &request.cancel)?;
    send.send(Event::Progress {
        id: request.id,
        done,
        total,
    })?;
    Ok(())
}

fn verify_prefix(
    input: &mut impl Read,
    partial: &mut impl Read,
    length: u64,
    total: u64,
    request: &Request,
    send: &EventSender,
    stop: &AtomicBool,
) -> Result<()> {
    if length > total {
        bail!(crate::file_ops::LocalizedFileError("msg.fc0bf313884730be"));
    }
    if length == 0 {
        return Ok(());
    }
    send.send(Event::Phase {
        id: request.id,
        label: Phase::VerifyPrefix,
    })?;
    let mut source = vec![0; 64 * 1024];
    let mut existing = vec![0; 64 * 1024];
    let mut checked = 0;
    let mut last = Instant::now();
    while checked < length {
        check_cancel(stop, &request.cancel)?;
        let chunk = (length - checked).min(source.len() as u64) as usize;
        input.read_exact(&mut source[..chunk])?;
        partial.read_exact(&mut existing[..chunk])?;
        if source[..chunk] != existing[..chunk] {
            bail!(crate::file_ops::LocalizedFileError("msg.81ac7ec05097e101"));
        }
        checked += chunk as u64;
        if last.elapsed() >= Duration::from_millis(100) {
            send.send(Event::Progress {
                id: request.id,
                done: checked,
                total: length,
            })?;
            last = Instant::now();
        }
    }
    Ok(())
}

fn remote_metadata(sftp: &Sftp, path: &str) -> Result<Option<FileStat>> {
    match sftp.lstat(Path::new(path)) {
        Ok(stat) => Ok(Some(stat)),
        Err(error) if matches!(error.code(), ssh2::ErrorCode::SFTP(2 | 10)) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn remove_remote(sftp: &Sftp, path: &str) -> Result<()> {
    match sftp.unlink(Path::new(path)) {
        Ok(()) => Ok(()),
        Err(error) if matches!(error.code(), ssh2::ErrorCode::SFTP(2 | 10)) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn require_remote_destination(sftp: &Sftp, path: &str, overwrite: bool) -> Result<()> {
    if let Some(stat) = remote_metadata(sftp, path)? {
        if !stat.is_file() {
            bail!(crate::file_ops::LocalizedFileError("msg.7e6ccdcf3344844c"));
        }
        if !overwrite {
            bail!(crate::file_ops::LocalizedFileError("msg.0bf181e39a14daff"));
        }
    }
    Ok(())
}

fn remote_stamp(stat: &FileStat) -> Result<Stamp> {
    Ok(Stamp {
        size: stat
            .size
            .context(crate::file_ops::LocalizedFileError("msg.d5f2b7fe81fb3e42"))?,
        modified_ns: stat.mtime.map(|t| u128::from(t) * 1_000_000_000),
    })
}

fn finish_slot(slot: &Slot, send: &EventSender) {
    if let Err(error) = slot.clear() {
        let error = Arc::new(error);
        let original = NoticeKind::ClearTransfer.display(&error);
        let _ = send.send(Event::NoticeDetail {
            kind: NoticeKind::ClearTransfer,
            error: error.clone(),
            original: original.clone(),
        });
        let _ = send.send(Event::Notice(original));
    }
}

fn prepare_upload(
    sftp: &Sftp,
    slot: &Slot,
    remote: &str,
    stamp: Stamp,
    resume: bool,
) -> Result<(String, ssh2::File, u64)> {
    if let Some(previous) = slot.load()? {
        let part = previous.remote_path(remote);
        if resume {
            previous.verify_source(stamp)?;
            if let Some(stat) = remote_metadata(sftp, &part)? {
                if !stat.is_file() {
                    bail!(crate::file_ops::LocalizedFileError("msg.d72fa44de9b6bccb"));
                }
                let mut file = sftp.open_mode(
                    Path::new(&part),
                    OpenFlags::READ | OpenFlags::WRITE,
                    0,
                    OpenType::File,
                )?;
                let opened = file.stat()?;
                if !opened.is_file() || opened.size != stat.size {
                    bail!(crate::file_ops::LocalizedFileError("msg.d20e2471ee5eeb0b"));
                }
                return Ok((
                    part,
                    file,
                    opened
                        .size
                        .context(crate::file_ops::LocalizedFileError("msg.54d08310c2e4c15e"))?,
                ));
            }
        } else {
            remove_remote(sftp, &part)?;
            slot.clear()?;
        }
    }
    let checkpoint = Checkpoint::new(stamp)?;
    let part = checkpoint.remote_path(remote);
    let file = sftp.open_mode(
        Path::new(&part),
        OpenFlags::READ | OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUSIVE,
        0o600,
        OpenType::File,
    )?;
    if let Err(error) = slot.save(&checkpoint) {
        drop(file);
        let _ = remove_remote(sftp, &part);
        return Err(error);
    }
    Ok((part, file, 0))
}

fn upload(
    sftp: &Sftp,
    identity: &str,
    request: &Request,
    local: &Path,
    remote: &str,
    options: Options,
    send: &EventSender,
    stop: &AtomicBool,
) -> Result<()> {
    require_remote_destination(sftp, remote, options.overwrite)?;
    let source = std::fs::symlink_metadata(local)?;
    if local_link(&source) || !source.is_file() {
        bail!(crate::file_ops::LocalizedFileError("msg.079effccdec82473"));
    }
    let local = std::fs::canonicalize(local)?;
    let mut input = std::fs::File::open(&local)?;
    let before = input.metadata()?;
    if !before.is_file() {
        bail!(crate::file_ops::LocalizedFileError("msg.079effccdec82473"));
    }
    let stamp = stage::local_stamp(&before);
    let slot = Slot::open("sftp-upload", identity, remote, &local)?;
    let (part, mut output, offset) = prepare_upload(sftp, &slot, remote, stamp, options.resume)?;
    let mut mode_applied = false;
    let result = (|| -> Result<()> {
        verify_prefix(
            &mut input,
            &mut output,
            offset,
            stamp.size,
            request,
            send,
            stop,
        )?;
        input.seek(SeekFrom::Start(offset))?;
        output.seek(SeekFrom::Start(offset))?;
        copy_file(
            &mut input,
            &mut output,
            stamp.size,
            offset,
            request,
            send,
            stop,
        )?;
        if stage::local_stamp(&input.metadata()?) != stamp {
            bail!(crate::file_ops::LocalizedFileError("msg.763fd6231598b8cd"));
        }
        let mut attributes = empty_stat();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            attributes.perm = Some(before.permissions().mode() & 0o777);
        }
        #[cfg(not(unix))]
        {
            attributes.perm = Some(0o644);
        }
        if options.preserve_time {
            attributes.mtime = before
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|t| t.as_secs());
            attributes.atime = before
                .accessed()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|t| t.as_secs());
        }
        output.setstat(attributes)?;
        mode_applied = true;
        Ok(())
    })();
    drop(output);
    let result = result.and_then(|_| {
        require_remote_destination(sftp, remote, options.overwrite)?;
        check_cancel(stop, &request.cancel)?;
        send.send(Event::Phase {
            id: request.id,
            label: Phase::SaveFile,
        })?;
        let flags = if options.overwrite {
            RenameFlags::OVERWRITE | RenameFlags::ATOMIC | RenameFlags::NATIVE
        } else {
            RenameFlags::empty()
        };
        sftp.rename(Path::new(&part), Path::new(remote), Some(flags))
            .map_err(|error| {
                if transient_ssh(&error) {
                    anyhow::Error::new(error).context(UnconfirmedRename)
                } else {
                    error.into()
                }
            })
    });
    match result {
        Ok(()) => {
            finish_slot(&slot, send);
            Ok(())
        }
        Err(error) => {
            if mode_applied {
                let mut permissions = empty_stat();
                permissions.perm = Some(0o600);
                let _ = sftp.setstat(Path::new(&part), permissions);
            }
            if !options.resume {
                remove_remote(sftp, &part)
                    .and_then(|_| slot.clear())
                    .with_context(|| crate::tr_format!("msg.50059103ff5d1e68", error = error))?;
            }
            Err(error)
        }
    }
}

fn download(
    sftp: &Sftp,
    identity: &str,
    request: &Request,
    remote: &str,
    local: &Path,
    options: Options,
    send: &EventSender,
    stop: &AtomicBool,
) -> Result<()> {
    let local = stage::local_destination(local)?;
    stage::require_new_local_destination(&local, options.overwrite)?;
    if !remote_metadata(sftp, remote)?.is_some_and(|stat| stat.is_file()) {
        bail!(crate::file_ops::LocalizedFileError("msg.83955971c9cad5f9"));
    }
    let mut input = sftp.open(Path::new(remote))?;
    let before = input.stat()?;
    if !before.is_file() {
        bail!(crate::file_ops::LocalizedFileError("msg.83955971c9cad5f9"));
    }
    let stamp = remote_stamp(&before)?;
    let slot = Slot::open("sftp-download", identity, remote, &local)?;
    let (part, mut output, offset) = stage::prepare_download(&slot, &local, stamp, options.resume)?;
    let result = (|| -> Result<()> {
        verify_prefix(
            &mut input,
            &mut output,
            offset,
            stamp.size,
            request,
            send,
            stop,
        )?;
        input.seek(SeekFrom::Start(offset))?;
        output.seek(SeekFrom::Start(offset))?;
        copy_file(
            &mut input,
            &mut output,
            stamp.size,
            offset,
            request,
            send,
            stop,
        )?;
        if remote_stamp(&input.stat()?)? != stamp {
            bail!(crate::file_ops::LocalizedFileError("msg.a93a189db0a1a459"));
        }
        if options.preserve_time {
            let mtime = before
                .mtime
                .map(|t| filetime::FileTime::from_unix_time(t.min(i64::MAX as u64) as i64, 0));
            let atime = before
                .atime
                .map(|t| filetime::FileTime::from_unix_time(t.min(i64::MAX as u64) as i64, 0));
            filetime::set_file_handle_times(&output, atime, mtime)?;
        }
        #[cfg(unix)]
        if let Some(mode) = before.perm {
            use std::os::unix::fs::PermissionsExt;
            output.set_permissions(std::fs::Permissions::from_mode(mode & 0o777))?;
        }
        output.sync_all()?;
        stage::require_new_local_destination(&local, options.overwrite)?;
        check_cancel(stop, &request.cancel)?;
        send.send(Event::Phase {
            id: request.id,
            label: Phase::SaveFile,
        })?;
        stage::publish_local(&part, &local, options.overwrite)
    })();
    #[cfg(unix)]
    if result.is_err() {
        use std::os::unix::fs::PermissionsExt;
        let _ = output.set_permissions(std::fs::Permissions::from_mode(0o600));
    }
    drop(output);
    match result {
        Ok(()) => {
            finish_slot(&slot, send);
            Ok(())
        }
        Err(error) => {
            if !options.resume {
                stage::remove_local(&part)
                    .and_then(|_| slot.clear())
                    .with_context(|| crate::tr_format!("msg.50059103ff5d1e68", error = error))?;
            }
            Err(error)
        }
    }
}

#[path = "sftp_tree.rs"]
mod tree;
pub(crate) use tree::local_link;




