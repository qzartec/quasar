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

#[cfg_attr(not(test), allow(dead_code))]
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
    pub(crate) fn can_retry(&self) -> bool {
        matches!(
            self,
            Self::List(_)
                | Self::ReadText(_)
                | Self::SearchNames { .. }
                | Self::Upload {
                    options: Options { resume: true, .. },
                    protocol: FileProtocol::Sftp,
                    ..
                }
                | Self::Download {
                    options: Options { resume: true, .. },
                    protocol: FileProtocol::Sftp,
                    ..
                }
        )
    }
    #[cfg_attr(not(test), allow(dead_code))]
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
    #[allow(dead_code)]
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
#[allow(dead_code)]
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
#[derive(Debug)]
pub struct AuthFailure(pub String);

impl std::fmt::Display for AuthFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for AuthFailure {}

pub fn is_auth_failure(error: &anyhow::Error) -> bool {
    for cause in error.chain() {
        if cause.downcast_ref::<AuthFailure>().is_some() {
            return true;
        }
        if let Some(ssh_err) = cause.downcast_ref::<ssh2::Error>() {
            if matches!(
                ssh_err.code(),
                ssh2::ErrorCode::Session(-16 | -17 | -18 | -19)
            ) {
                return true;
            }
        }
        if let Some(localized) = cause.downcast_ref::<crate::file_ops::LocalizedFileError>() {
            if matches!(
                localized.0,
                "msg.114492657339a0cb" | "msg.2b2fc1f4ae1a5c4c" | "msg.2e4ddfc0eddf216e"
            ) {
                return true;
            }
        }
    }
    false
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
    PassphraseAccepted,
    AuthRejected {
        profile: Session,
    },
    Connected {
        home: String,
    },
    ConnectMethodResolved(crate::ssh_options::ConnectMethod),
    HostMetrics(crate::terminal_io::HostMetrics),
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
    ConflictSkipped { id: u64 },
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
    Diagnostic {
        message: String,
        is_error: bool,
    },
    SmartCardTouch(Option<String>),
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
    SmartCardPin,
}

static TOTP_SECRETS: std::sync::OnceLock<Mutex<HashMap<(String, u16, String), Zeroizing<String>>>> =
    std::sync::OnceLock::new();
static TOTP_CONFIGS: std::sync::OnceLock<Mutex<HashMap<(String, u16, String), crate::ssh_totp::TotpConfig>>> =
    std::sync::OnceLock::new();

fn totp_secrets() -> &'static Mutex<HashMap<(String, u16, String), Zeroizing<String>>> {
    TOTP_SECRETS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn totp_configs() -> &'static Mutex<HashMap<(String, u16, String), crate::ssh_totp::TotpConfig>> {
    TOTP_CONFIGS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn set_profile_totp_secret(
    host: &str,
    port: u16,
    user: &str,
    secret: Option<Zeroizing<String>>,
) {
    let key = (normalize_host(host), port, user.to_owned());
    if let Ok(mut map) = totp_secrets().lock() {
        match secret {
            Some(value) if !value.trim().is_empty() => {
                map.insert(key, value);
            }
            _ => {
                map.remove(&key);
            }
        }
    }
}

#[allow(dead_code)]
pub(crate) fn clear_profile_totp_secret(host: &str, port: u16, user: &str) {
    set_profile_totp_secret(host, port, user, None);
}

#[allow(dead_code)]
pub(crate) fn set_profile_totp_config(
    host: &str,
    port: u16,
    user: &str,
    config: crate::ssh_totp::TotpConfig,
) {
    let key = (normalize_host(host), port, user.to_owned());
    if let Ok(mut map) = totp_configs().lock() {
        map.insert(key, config.normalized());
    }
}

pub(crate) fn get_profile_totp_secret(profile: &Session) -> Option<Zeroizing<String>> {
    let key = (normalize_host(&profile.host), profile.port, profile.user.clone());
    totp_secrets()
        .lock()
        .ok()
        .and_then(|map| map.get(&key).cloned())
}

pub(crate) fn get_profile_totp_config(profile: &Session) -> crate::ssh_totp::TotpConfig {
    let key = (normalize_host(&profile.host), profile.port, profile.user.clone());
    totp_configs()
        .lock()
        .ok()
        .and_then(|map| map.get(&key).copied())
        .unwrap_or_default()
}

struct Interactive<'a> {
    host: String,
    source: AuthSource,
    send: &'a EventSender,
    stop: &'a AtomicBool,
    log: Option<&'a crate::terminal_io::Output>,
    failure: Option<&'static str>,
    rounds: usize,
    single_secret: Option<Zeroizing<String>>,
    secret_ineligible: bool,
    totp_enabled: bool,
    totp_secret: Option<Zeroizing<String>>,
    totp_config: crate::ssh_totp::TotpConfig,
    totp_attempted: bool,
    retry_notice: bool,
}

impl Interactive<'_> {
    fn try_auto_totp(&mut self, prompts: &[ssh2::Prompt<'_>], unix_secs: u64) -> Option<String> {
        if self.source == AuthSource::Password
            || !self.totp_enabled
            || self.totp_attempted
            || prompts.len() != 1
            || !crate::ssh_totp::is_otp_prompt(&prompts[0].text)
        {
            return None;
        }
        let secret = self.totp_secret.as_deref()?;
        self.totp_attempted = true;
        let code = self.totp_config.generate(secret, unix_secs).ok()?;
        self.single_secret = None;
        self.secret_ineligible = true;
        Some((*code).clone())
    }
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
        if prompts.is_empty() {
            if !instructions.is_empty() {
                log_connect(
                    self.log,
                    instructions
                        .chars()
                        .filter(|c| !c.is_control() || *c == '\n')
                        .take(512)
                        .collect::<String>(),
                );
            }
            return Vec::new();
        }
        let has_otp_prompt = prompts
            .iter()
            .any(|prompt| crate::ssh_totp::is_otp_prompt(&prompt.text));
        let now_unix = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        if let Some(code) = self.try_auto_totp(prompts, now_unix) {
            return vec![code];
        }
        let (answer, receive) = mpsc::channel();
        let effective_instructions = if instructions.trim().is_empty() && self.retry_notice {
            crate::i18n::text("msg.80fa428cb9f34ae4")
        } else {
            instructions
        };
        let event = Event::Authentication {
            source: self.source,
            host: self.host.clone(),
            username: username.chars().take(256).collect(),
            instructions: effective_instructions.chars().take(4096).collect(),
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
                    if !self.secret_ineligible
                        && !has_otp_prompt
                        && self.rounds == 1
                        && prompts.len() == 1
                        && !prompts[0].echo
                        && !answers[0].is_empty()
                    {
                        self.single_secret = Some(answers[0].clone());
                    } else {
                        self.single_secret = None;
                        self.secret_ineligible = true;
                    }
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

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteScope {
    #[default]
    Direct,
    Proxy(String),
    Jump(String),
}

impl RouteScope {
    pub(crate) fn from_profile(profile: &Session) -> Self {
        let jump = profile.jump.trim();
        if !jump.is_empty() && !jump.eq_ignore_ascii_case("none") {
            return Self::Jump(jump.to_owned());
        }
        if let Some(proxy) = &profile.file_proxy {
            return Self::Proxy(format!("{:?}:{}:{}", proxy.kind, proxy.host, proxy.port));
        }
        Self::Direct
    }

    pub(crate) fn to_scope_string(&self) -> Option<String> {
        match self {
            Self::Direct => None,
            Self::Proxy(v) => Some(format!("proxy:{v}")),
            Self::Jump(v) => Some(format!("jump:{v}")),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResumeVerifyConfig {
    pub tail_overlap_bytes: u64,
    pub stall_timeout_secs: u64,
}

impl Default for ResumeVerifyConfig {
    fn default() -> Self {
        Self {
            tail_overlap_bytes: 64 * 1024,
            stall_timeout_secs: 15,
        }
    }
}

#[derive(Debug)]
pub struct StallTimeout {
    pub elapsed_secs: u64,
}

impl std::fmt::Display for StallTimeout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "StallTimeout: transfer stalled for {}s without progress",
            self.elapsed_secs
        )
    }
}

impl std::error::Error for StallTimeout {}

#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum SshAuth {
    PublicKey,
    Password,
    KeyboardInteractive,
    Agent,
    Chain { first: String, next: Vec<String> },
}

#[derive(Serialize, Deserialize)]
struct HostKey {
    host: String,
    port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_scope: Option<String>,
    key: Vec<u8>,
}

fn host_key_verify_command(key_type: Option<&str>) -> &'static str {
    match key_type {
        Some("ecdsa-sha2-nistp256" | "ecdsa-sha2-nistp384" | "ecdsa-sha2-nistp521") => {
            "ssh-keygen -lf /etc/ssh/ssh_host_ecdsa_key.pub"
        }
        Some("ssh-rsa" | "rsa-sha2-256" | "rsa-sha2-512") => {
            "ssh-keygen -lf /etc/ssh/ssh_host_rsa_key.pub"
        }
        _ => "ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub",
    }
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

fn filter_supported_algs<'a>(
    method: ssh2::MethodType,
    supported: &[&'a str],
    allow_legacy: bool,
) -> Vec<&'a str> {
    if allow_legacy {
        return supported.to_vec();
    }
    let legacy: &[&str] = match method {
        ssh2::MethodType::Kex => crate::ssh_options::LEGACY_LIBSSH2_KEX,
        ssh2::MethodType::HostKey => crate::ssh_options::LEGACY_LIBSSH2_HOSTKEY,
        _ => return supported.to_vec(),
    };
    supported
        .iter()
        .copied()
        .filter(|alg| !legacy.contains(alg))
        .collect()
}

fn host_key_preference_list(
    saved_types: &[String],
    supported: &[&str],
    allow_legacy: bool,
) -> Option<String> {
    let filtered = filter_supported_algs(ssh2::MethodType::HostKey, supported, allow_legacy);
    if filtered.is_empty() {
        return None;
    }
    let mut ordered: Vec<&str> = Vec::new();
    let mut push_if_supported = |alg: &str| {
        if let Some(&matched) = filtered.iter().find(|&&item| item == alg) {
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
    for &alg in &filtered {
        if !ordered.contains(&alg) {
            ordered.push(alg);
        }
    }
    Some(ordered.join(","))
}

fn known_hosts_glob_matches(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_idx, mut match_idx) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi].eq_ignore_ascii_case(&t[ti])) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_idx = Some(pi);
            match_idx = ti;
            pi += 1;
        } else if let Some(star) = star_idx {
            pi = star + 1;
            match_idx += 1;
            ti = match_idx;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn known_hosts_token_matches(token: &str, normalized_host: &str, port: u16) -> bool {
    let token = token.trim();
    if token.is_empty() || token.starts_with('!') {
        return false;
    }
    if token.starts_with("|1|") {
        let lookup_host = if port == 22 {
            normalized_host.to_owned()
        } else {
            format!("[{normalized_host}]:{port}")
        };
        return crate::known_hosts_ui::matches_openssh_hashed_token(token, &lookup_host);
    }
    if let Some(rest) = token.strip_prefix('[') {
        if let Some((host_part, port_part)) = rest.split_once("]:") {
            return port_part.parse::<u16>().ok() == Some(port)
                && known_hosts_glob_matches(&normalize_host(host_part), normalized_host);
        }
        return false;
    }
    port == 22 && known_hosts_glob_matches(&normalize_host(token), normalized_host)
}

fn known_hosts_hosts_field_matches(hosts_field: &str, normalized_host: &str, port: u16) -> bool {
    let mut matched = false;
    for raw_token in hosts_field.split(',') {
        let token = raw_token.trim();
        if token.is_empty() {
            continue;
        }
        if let Some(negated) = token.strip_prefix('!') {
            if known_hosts_token_matches(negated, normalized_host, port) {
                return false;
            }
        } else if known_hosts_token_matches(token, normalized_host, port) {
            matched = true;
        }
    }
    matched
}

fn known_hosts_key_types(text: &str, normalized_host: &str, port: u16) -> Vec<String> {
    let mut types = Vec::new();
    for entry in crate::known_hosts_ui::parse_openssh_known_hosts(text) {
        if entry.marker.is_some() {
            continue;
        }
        if known_hosts_hosts_field_matches(&entry.host_raw, normalized_host, port)
            && !types.iter().any(|existing: &String| existing == &entry.algorithm)
        {
            types.push(entry.algorithm);
        }
    }
    types
}

enum KnownHostCheck {
    Match,
    Mismatch(String),
    NotFound,
}

fn is_host_key_revoked_in_known_hosts(text: &str, key: &[u8]) -> bool {
    crate::known_hosts_ui::parse_openssh_known_hosts(text)
        .iter()
        .any(|entry| entry.marker.as_deref() == Some("@revoked") && entry.raw_key.as_slice() == key)
}

fn check_known_hosts_entries(
    text: &str,
    normalized_host: &str,
    port: u16,
    key: &[u8],
    key_type: Option<&str>,
) -> Result<KnownHostCheck> {
    let mut mismatch_fp: Option<String> = None;
    let mut same_type_mismatch = false;
    for entry in crate::known_hosts_ui::parse_openssh_known_hosts(text) {
        if entry.marker.is_some() {
            continue;
        }
        if known_hosts_hosts_field_matches(&entry.host_raw, normalized_host, port) {
            if entry.raw_key.as_slice() == key {
                return Ok(KnownHostCheck::Match);
            }
            let is_same_type = key_type.is_none() || key_type == Some(entry.algorithm.as_str());
            if (is_same_type && !same_type_mismatch) || mismatch_fp.is_none() {
                mismatch_fp = Some(entry.fingerprint);
                same_type_mismatch = is_same_type;
            }
        }
    }
    if let Some(old_fp) = mismatch_fp {
        return Ok(KnownHostCheck::Mismatch(old_fp));
    }
    Ok(KnownHostCheck::NotFound)
}

fn saved_host_key_algorithms(profile: &Session, known_hosts_file: Option<&Path>) -> Vec<String> {
    let normalized = normalize_host(&profile.host);
    let allow_legacy = profile.options.allow_legacy_algorithms;
    let mut raw_types: Vec<String> = storage::load::<Vec<HostKey>>("sftp-hostkeys.json")
        .ok()
        .map(|hosts| {
            hosts
                .iter()
                .filter(|host| normalize_host(&host.host) == normalized && host.port == profile.port)
                .filter_map(HostKey::effective_key_type)
                .collect()
        })
        .unwrap_or_default();
    if let Some(known_file) = known_hosts_file {
        if let Ok(raw) = std::fs::read(known_file) {
            let text = String::from_utf8_lossy(&raw);
            for alg in known_hosts_key_types(&text, &normalized, profile.port) {
                if !raw_types.contains(&alg) {
                    raw_types.push(alg);
                }
            }
        }
    }
    let mut resolved = Vec::new();
    let mut push_alg = |alg: &str| {
        if !allow_legacy && crate::ssh_options::LEGACY_LIBSSH2_HOSTKEY.contains(&alg) {
            return;
        }
        if !resolved.iter().any(|existing: &String| existing == alg) {
            resolved.push(alg.to_owned());
        }
    };
    for kind in raw_types {
        if kind == "ssh-rsa" {
            push_alg("rsa-sha2-512");
            push_alg("rsa-sha2-256");
            push_alg("ssh-rsa");
        } else {
            push_alg(&kind);
        }
    }
    resolved
}

fn prioritize_saved_host_keys(profile: &Session, session: &ssh2::Session) {
    let known_file =
        directories::BaseDirs::new().map(|base| base.home_dir().join(".ssh").join("known_hosts"));
    let saved_types = saved_host_key_algorithms(profile, known_file.as_deref());
    if saved_types.is_empty() {
        return;
    }
    if let Ok(supported) = session.supported_algs(ssh2::MethodType::HostKey) {
        if let Some(prefs) =
            host_key_preference_list(&saved_types, &supported, profile.options.allow_legacy_algorithms)
        {
            let _ = session.method_pref(ssh2::MethodType::HostKey, &prefs);
        }
    }
}

pub(crate) struct SftpConflictContext {
    pub conflict_tx: Sender<crate::files::WorkerConflictRequest>,
    pub next_conflict_id: Arc<std::sync::atomic::AtomicU64>,
    pub batch_ids: Mutex<HashMap<u64, u64>>,
    pub remote_host: String,
    pub is_prod: bool,
    pub owner_tab: Option<u64>,
    pub endpoint: Option<crate::transfer_queue::Endpoint>,
}

impl SftpConflictContext {
    pub(crate) fn new(
        conflict_tx: Sender<crate::files::WorkerConflictRequest>,
        next_conflict_id: Arc<std::sync::atomic::AtomicU64>,
        remote_host: String,
        is_prod: bool,
        owner_tab: Option<u64>,
        endpoint: Option<crate::transfer_queue::Endpoint>,
    ) -> Arc<Self> {
        Arc::new(Self {
            conflict_tx,
            next_conflict_id,
            batch_ids: Mutex::new(HashMap::new()),
            remote_host,
            is_prod,
            owner_tab,
            endpoint,
        })
    }

    pub(crate) fn set_batch_id(&self, request_id: u64, batch_id: u64) {
        if let Ok(mut map) = self.batch_ids.lock() {
            if map.len() > 2048 {
                map.clear();
            }
            map.insert(request_id, batch_id);
        }
    }

    pub(crate) fn batch_id_for(&self, request_id: u64) -> u64 {
        self.batch_ids
            .lock()
            .ok()
            .and_then(|map| map.get(&request_id).copied())
            .unwrap_or(request_id)
    }
}

std::thread_local! {
    static ACTIVE_CONFLICT_CTX: std::cell::RefCell<Option<Arc<SftpConflictContext>>> =
        const { std::cell::RefCell::new(None) };
    static AUTO_RETRY_ACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

struct ActiveConflictGuard;

impl ActiveConflictGuard {
    fn install(ctx: Option<Arc<SftpConflictContext>>) -> Self {
        ACTIVE_CONFLICT_CTX.with(|slot| *slot.borrow_mut() = ctx);
        Self
    }
}

impl Drop for ActiveConflictGuard {
    fn drop(&mut self) {
        ACTIVE_CONFLICT_CTX.with(|slot| *slot.borrow_mut() = None);
    }
}

struct AutoRetryGuard(bool);

impl AutoRetryGuard {
    fn enter(is_retry: bool) -> Self {
        let previous = AUTO_RETRY_ACTIVE.with(|flag| {
            let prev = flag.get();
            flag.set(is_retry);
            prev
        });
        Self(previous)
    }
}

impl Drop for AutoRetryGuard {
    fn drop(&mut self) {
        AUTO_RETRY_ACTIVE.with(|flag| flag.set(self.0));
    }
}

pub(super) fn active_conflict_context() -> Option<Arc<SftpConflictContext>> {
    ACTIVE_CONFLICT_CTX.with(|slot| slot.borrow().clone())
}

pub(super) fn is_auto_retry() -> bool {
    AUTO_RETRY_ACTIVE.with(std::cell::Cell::get)
}

pub struct Connection {
    pub requests: SyncSender<Request>,
    pub events: Receiver<Event>,
    scan: Option<(crate::transfer_queue::Endpoint, live_scan::Client)>,
    stop: Arc<AtomicBool>,
    socket: Arc<Mutex<Option<TcpStream>>>,
    conflict_ctx: Option<Arc<SftpConflictContext>>,
}

pub(crate) struct WorkspacePort(workspace::Port);

pub(crate) fn new_workspace_terminal_channel() -> (crate::terminal_io::Connection, WorkspacePort) {
    let (terminal, port) = workspace::Port::new();
    (terminal, WorkspacePort(port))
}

pub(crate) fn workspace_send_forward_command(
    stop_token: &Arc<AtomicBool>,
    cmd: crate::ssh_port_forward::ForwardCommand,
) -> bool {
    workspace::send_forward_command(stop_token, cmd)
}

pub(crate) fn workspace_active_port_forwards(
    stop_token: &Arc<AtomicBool>,
) -> Vec<crate::ssh_port_forward::PortForwardRule> {
    workspace::active_port_forwards(stop_token)
}

pub(crate) use workspace::RemoteMonitorSnapshot;
pub(crate) use workspace::live_scan;

pub(crate) fn workspace_detected_remote_ports(
    stop_token: &Arc<AtomicBool>,
) -> Vec<crate::ssh_port_forward::DetectedRemotePort> {
    workspace::detected_remote_ports(stop_token)
}

pub(crate) fn workspace_forward_last_error(stop_token: &Arc<AtomicBool>) -> Option<String> {
    workspace::forward_last_error(stop_token)
}

#[allow(dead_code)]
pub(crate) fn workspace_forward_stats(
    stop_token: &Arc<AtomicBool>,
) -> HashMap<String, (usize, u64, u64)> {
    workspace::forward_stats(stop_token)
}

pub(crate) fn workspace_send_intake_upload(
    stop_token: &Arc<AtomicBool>,
    filename: String,
    bytes: Vec<u8>,
) -> bool {
    workspace::send_intake_upload(stop_token, filename, bytes)
}

pub(crate) fn workspace_take_intake_upload_results(
    stop_token: &Arc<AtomicBool>,
) -> Vec<std::result::Result<String, String>> {
    workspace::take_intake_upload_results(stop_token)
}

pub(crate) fn workspace_send_host_tools_exec(
    stop_token: &Arc<AtomicBool>,
    request_id: u64,
    command: String,
) -> bool {
    workspace::send_host_tools_exec(stop_token, request_id, command)
}

pub(crate) fn workspace_take_host_tools_results(
    stop_token: &Arc<AtomicBool>,
) -> Vec<(u64, std::result::Result<String, String>)> {
    workspace::take_host_tools_results(stop_token)
}

#[allow(dead_code)]
pub(crate) fn workspace_remote_monitor_metrics(
    stop_token: &Arc<AtomicBool>,
) -> Option<RemoteMonitorSnapshot> {
    workspace::remote_monitor_metrics(stop_token)
}

#[allow(dead_code)]
pub(crate) fn workspace_set_window_visible(visible: bool) {
    workspace::set_workspace_window_visible(visible);
}

#[allow(dead_code)]
pub(crate) fn workspace_set_monitoring_enabled(enabled: bool) {
    workspace::set_workspace_monitoring_enabled(enabled);
}

#[cfg_attr(not(test), allow(dead_code))]
impl Connection {
    pub(crate) fn scan_client(&self, profile: &Session) -> Option<live_scan::Client> {
        let (endpoint, client) = self.scan.as_ref()?;
        (!profile.options.shell_only
            && !self.stop.load(Ordering::Acquire)
            && endpoint == &crate::transfer_queue::Endpoint::from_profile(profile))
            .then(|| client.clone())
    }

    pub(crate) fn register_batch_id(&self, request_id: u64, batch_id: u64) {
        if let Some(ctx) = &self.conflict_ctx {
            ctx.set_batch_id(request_id, batch_id);
        }
    }

    #[allow(dead_code)]
    pub(crate) fn adapter(
        work: impl FnOnce(Receiver<Request>, EventSender, Arc<AtomicBool>) + Send + 'static,
    ) -> Self {
        Self::adapter_with_conflicts(None, work)
    }

    pub(crate) fn adapter_with_conflicts(
        conflict_ctx: Option<Arc<SftpConflictContext>>,
        work: impl FnOnce(Receiver<Request>, EventSender, Arc<AtomicBool>) + Send + 'static,
    ) -> Self {
        let (requests, receive) = mpsc::sync_channel(32);
        let (send, events) = mpsc::channel();
        let send = EventSender::new(send);
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let thread_ctx = conflict_ctx.clone();
        thread::spawn(move || {
            let _guard = ActiveConflictGuard::install(thread_ctx);
            work(receive, send, worker_stop);
        });
        Self {
            requests,
            events,
            scan: None,
            stop,
            socket: Arc::new(Mutex::new(None)),
            conflict_ctx,
        }
    }

    #[allow(dead_code)]
    pub fn workspace(
        profile: Session,
        agent_socket: Option<PathBuf>,
    ) -> (Self, crate::terminal_io::Connection) {
        Self::workspace_with_password(profile, agent_socket, Zeroizing::new(String::new()))
    }

    #[allow(dead_code)]
    pub fn workspace_with_password(
        profile: Session,
        agent_socket: Option<PathBuf>,
        password: Zeroizing<String>,
    ) -> (Self, crate::terminal_io::Connection) {
        let allow_openssh_fallback = profile.can_auto_fallback_to_openssh();
        Self::workspace_with_options(profile, agent_socket, password, allow_openssh_fallback)
    }

    #[allow(dead_code)]
    pub fn workspace_with_options(
        profile: Session,
        agent_socket: Option<PathBuf>,
        password: Zeroizing<String>,
        allow_openssh_fallback: bool,
    ) -> (Self, crate::terminal_io::Connection) {
        Self::workspace_with_options_and_conflicts(
            profile,
            agent_socket,
            password,
            allow_openssh_fallback,
            None,
        )
    }

    #[allow(dead_code)]
    pub(crate) fn workspace_with_options_and_conflicts(
        profile: Session,
        agent_socket: Option<PathBuf>,
        password: Zeroizing<String>,
        allow_openssh_fallback: bool,
        conflict_ctx: Option<Arc<SftpConflictContext>>,
    ) -> (Self, crate::terminal_io::Connection) {
        let (terminal, port) = new_workspace_terminal_channel();
        let conn = Self::workspace_with_port_and_conflicts(
            profile,
            agent_socket,
            password,
            allow_openssh_fallback,
            conflict_ctx,
            port,
        );
        (conn, terminal)
    }

    pub(crate) fn workspace_with_port_and_conflicts(
        mut profile: Session,
        agent_socket: Option<PathBuf>,
        password: Zeroizing<String>,
        allow_openssh_fallback: bool,
        conflict_ctx: Option<Arc<SftpConflictContext>>,
        WorkspacePort(mut port): WorkspacePort,
    ) -> Self {
        let policy = crate::enterprise_policy::current();
        if (profile.options.browser == crate::ssh_options::Browser::Sftp && !policy.allow_sftp)
            || (profile.options.browser == crate::ssh_options::Browser::Scp && !policy.allow_scp)
        {
            profile.options.browser = crate::ssh_options::Browser::Disabled;
        }
        let (requests, receive) = mpsc::sync_channel(32);
        let (send, events) = mpsc::channel();
        let send = EventSender::new(send);
        let stop = Arc::new(AtomicBool::new(false));
        let socket = Arc::new(Mutex::new(None));
        let thread_stop = stop.clone();
        let thread_socket = socket.clone();
        let thread_ctx = conflict_ctx.clone();
        let (client, mut pump) = live_scan::pair();
        let scan = Some((crate::transfer_queue::Endpoint::from_profile(&profile), client));
        thread::spawn(move || {
            let _guard = ActiveConflictGuard::install(thread_ctx);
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
                cached_passwords: HashMap::new(),
                cached_passphrases: HashMap::new(),
                compatibility: profile.options.browser == crate::ssh_options::Browser::Scp,
                prompt_password: true,
                allow_openssh_fallback,
                collect_metrics: true,
            };
            match worker.serve_workspace(&receive, &mut port, &mut pump) {
                Ok(()) => {}
                Err(error) if error.downcast_ref::<OpenSshFallbackNeeded>().is_some() => {
                    if !thread_stop.load(Ordering::Relaxed) {
                        let _ = send.send(Event::Diagnostic {
                            message: format!("Built-in SSH switching to OpenSSH fallback: {error:#}"),
                            is_error: false,
                        });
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
        Self {
            requests,
            events,
            scan,
            stop,
            socket,
            conflict_ctx,
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn start(
        profile: Session,
        password: Zeroizing<String>,
        passphrase: Zeroizing<String>,
        compatibility: bool,
        agent_socket: Option<PathBuf>,
    ) -> Self {
        Self::start_with_metrics(
            profile,
            password,
            passphrase,
            compatibility,
            agent_socket,
            true,
        )
    }

    #[allow(dead_code)]
    pub fn start_with_metrics(
        profile: Session,
        password: Zeroizing<String>,
        passphrase: Zeroizing<String>,
        compatibility: bool,
        agent_socket: Option<PathBuf>,
        collect_metrics: bool,
    ) -> Self {
        Self::start_with_metrics_and_conflicts(
            profile,
            password,
            passphrase,
            compatibility,
            agent_socket,
            collect_metrics,
            None,
        )
    }

    pub(crate) fn start_with_metrics_and_conflicts(
        profile: Session,
        password: Zeroizing<String>,
        passphrase: Zeroizing<String>,
        compatibility: bool,
        agent_socket: Option<PathBuf>,
        collect_metrics: bool,
        conflict_ctx: Option<Arc<SftpConflictContext>>,
    ) -> Self {
        let (requests, receive) = mpsc::sync_channel(32);
        let (send, events) = mpsc::channel();
        let send = EventSender::new(send);
        let stop = Arc::new(AtomicBool::new(false));
        let socket = Arc::new(Mutex::new(None));
        let thread_stop = stop.clone();
        let thread_socket = socket.clone();
        let thread_ctx = conflict_ctx.clone();
        let (client, mut pump) = live_scan::pair();
        let scan = Some((crate::transfer_queue::Endpoint::from_profile(&profile), client));
        thread::spawn(move || {
            let panic_send = send.clone();
            let panic_stop = thread_stop.clone();
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                let _guard = ActiveConflictGuard::install(thread_ctx);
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
                    cached_passwords: HashMap::new(),
                    cached_passphrases: HashMap::new(),
                    compatibility,
                    prompt_password: true,
                    allow_openssh_fallback: false,
                    collect_metrics,
                };
                if let Err(error) = worker.serve(&receive, &mut pump) {
                    if !thread_stop.load(Ordering::Relaxed) {
                        let error = Arc::new(error);
                        let _ = send.send(Event::ConnectionFailureDetail(error.clone()));
                        let _ = send.send(Event::ConnectionFailed(format!("{error:#}")));
                    }
                }
                let _ = send.send(Event::Disconnected);
            }));
            if let Err(payload) = outcome {
                if !panic_stop.load(Ordering::Relaxed) {
                    let message = if let Some(s) = payload.downcast_ref::<&str>() {
                        format!("SFTP worker panicked: {s}")
                    } else if let Some(s) = payload.downcast_ref::<String>() {
                        format!("SFTP worker panicked: {s}")
                    } else {
                        "SFTP worker panicked".to_owned()
                    };
                    let error = Arc::new(anyhow::anyhow!(message.clone()));
                    let _ = panic_send.send(Event::ConnectionFailureDetail(error));
                    let _ = panic_send.send(Event::ConnectionFailed(message));
                }
                let _ = panic_send.send(Event::Disconnected);
            }
        });
        Self {
            requests,
            events,
            scan,
            stop,
            socket,
            conflict_ctx,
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
    _session: &ssh2::Session,
    send: &EventSender,
    stop: &AtomicBool,
) -> Result<()> {
    let known_hosts_text = match known_hosts_file {
        Some(file) if file.try_exists()? => {
            let raw = std::fs::read(file)?;
            Some(String::from_utf8_lossy(&raw).into_owned())
        }
        _ => None,
    };
    if let Some(text) = known_hosts_text.as_deref() {
        if is_host_key_revoked_in_known_hosts(text, key) {
            bail!(crate::i18n::text(
                "msg.27eed18ccd99fca9"
            ));
        }
    }
    let fingerprint = key_fingerprint(key);
    let key_type = host_key_type(key);
    let normalized_host = normalize_host(&profile.host);
    let hosts: Vec<HostKey> = storage::load("sftp-hostkeys.json")?;
    if hosts.iter().any(|host| {
        host.matches_endpoint(&normalized_host, profile.port, None) && host.key.as_slice() == key
    }) {
        return Ok(());
    }
    let exact = hosts
        .iter()
        .find(|host| host.matches_endpoint(&normalized_host, profile.port, key_type.as_deref()));
    let previous = exact.or_else(|| {
        hosts
            .iter()
            .find(|host| host.matches_endpoint(&normalized_host, profile.port, None))
    });
    let mut known_hosts_previous_fp: Option<String> = None;
    if previous.is_none() {
        if let Some(text) = known_hosts_text.as_deref() {
            match check_known_hosts_entries(
                text,
                &normalized_host,
                profile.port,
                key,
                key_type.as_deref(),
            )? {
                KnownHostCheck::Match => return Ok(()),
                KnownHostCheck::Mismatch(old_fp) => {
                    known_hosts_previous_fp = Some(old_fp);
                }
                KnownHostCheck::NotFound => {}
            }
        }
    }
    let previous_fp = previous
        .map(|host| key_fingerprint(&host.key))
        .or(known_hosts_previous_fp);
    let has_previous = previous_fp.is_some();
    let (answer, receive) = mpsc::channel();
    send.send(Event::Trust {
        host: format!("{}:{}", profile.host, profile.port),
        fingerprint: fingerprint.clone(),
        previous_fingerprint: previous_fp,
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
        Trust::Reject => {
            if has_previous {
                bail!(
                    "{} ({})",
                    crate::i18n::text("msg.139a94726b3f090f"),
                    host_key_verify_command(key_type.as_deref())
                );
            }
            bail!(crate::file_ops::LocalizedFileError("msg.139a94726b3f090f"))
        }
        Trust::Once if !has_previous => Ok(()),
        Trust::Remember if !has_previous => save_host_key(profile, None, key),
        Trust::Replace(confirmed) if has_previous && confirmed.trim() == fingerprint => {
            save_host_key(profile, previous.map(|host| host.key.as_slice()), key)
        }
        _ => {
            if has_previous {
                bail!(
                    "{} ({})",
                    crate::i18n::text("msg.2032a1afb991ce4f"),
                    host_key_verify_command(key_type.as_deref())
                );
            }
            bail!(crate::file_ops::LocalizedFileError("msg.2032a1afb991ce4f"))
        }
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
    let route_scope = RouteScope::from_profile(profile).to_scope_string();
    let current = current_index.map(|idx| &mut hosts[idx]);
    match (current, previous) {
        (Some(host), _) if host.key.as_slice() == key => {
            if host.host != normalized_host
                || host.key_type != key_type
                || host.route_scope != route_scope
            {
                host.host = normalized_host;
                host.key_type = key_type;
                host.route_scope = route_scope;
                storage::save("sftp-hostkeys.json", &hosts)?;
            }
            return Ok(());
        }
        (Some(host), Some(expected)) if host.key.as_slice() == expected => {
            host.host = normalized_host;
            host.key_type = key_type;
            host.route_scope = route_scope;
            host.key = key.to_vec();
        }
        (None, None) => hosts.push(HostKey {
            host: normalized_host,
            port: profile.port,
            key_type,
            route_scope,
            key: key.to_vec(),
        }),
        _ => bail!(crate::file_ops::LocalizedFileError("msg.b61682603972e19b")),
    }
    storage::save("sftp-hostkeys.json", &hosts)
}

type HostKeys = HashMap<(String, u16), Vec<u8>>;
type CachedSecrets = HashMap<(String, u16, String), Zeroizing<String>>;

#[cfg_attr(not(test), allow(dead_code))]
fn load_known_hosts_text(known: &mut ssh2::KnownHosts, text: &str) {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    for raw_line in text.lines() {
        let line = raw_line.trim_end_matches('\r').trim();
        if line.is_empty()
            || line.starts_with('#')
            || line.starts_with("@cert-authority ")
            || line.starts_with("@cert-authority\t")
            || line.starts_with("@revoked ")
            || line.starts_with("@revoked\t")
            || line.len() > 4090
        {
            continue;
        }
        let _ = known.read_str(line, ssh2::KnownHostFileKind::OpenSSH);
    }
}

pub(super) struct BlockingGuard(ssh2::Session, bool);

impl BlockingGuard {
    pub(super) fn nonblocking(session: &ssh2::Session) -> Self {
        let previous = session.is_blocking();
        session.set_blocking(false);
        Self(session.clone(), previous)
    }
}

impl Drop for BlockingGuard {
    fn drop(&mut self) {
        self.0.set_blocking(self.1);
    }
}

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
    cached_passwords: CachedSecrets,
    cached_passphrases: CachedSecrets,
    compatibility: bool,
    prompt_password: bool,
    allow_openssh_fallback: bool,
    collect_metrics: bool,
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

pub(crate) fn test_ssh_connection(
    profile: &Session,
    password: Zeroizing<String>,
    agent_socket: Option<&Path>,
    stop: Arc<AtomicBool>,
) -> Result<()> {
    profile.validate_endpoint()?;
    if profile.user.trim().is_empty() {
        bail!(crate::i18n::text("msg.24cd35bc371d7c66"));
    }
    let (tx, rx) = mpsc::channel();
    let send = EventSender::new(tx);
    let socket = Mutex::new(None);
    let host_key_changed = Arc::new(AtomicBool::new(false));
    let auth_prompted = Arc::new(AtomicBool::new(false));
    let key_changed_flag = Arc::clone(&host_key_changed);
    let auth_prompted_flag = Arc::clone(&auth_prompted);
    let responder = std::thread::spawn(move || {
        while let Ok(event) = rx.recv() {
            match event {
                Event::Trust {
                    previous_fingerprint,
                    answer,
                    ..
                } => {
                    if previous_fingerprint.is_some() {
                        key_changed_flag.store(true, Ordering::Release);
                        let _ = answer.send(Trust::Reject);
                    } else {
                        let _ = answer.send(Trust::Once);
                    }
                }
                Event::Authentication { answer, .. } => {
                    auth_prompted_flag.store(true, Ordering::Release);
                    let _ = answer.send(None);
                }
                _ => {}
            }
        }
    });

    let result = {
        let mut worker = Worker {
            profile,
            password: password.as_str(),
            passphrase: "",
            send: &send,
            stop: &stop,
            socket: &socket,
            connect_log: None,
            agent_socket,
            keys: HashMap::new(),
            cached_passwords: HashMap::new(),
            cached_passphrases: HashMap::new(),
            compatibility: false,
            prompt_password: true,
            allow_openssh_fallback: false,
            collect_metrics: false,
        };
        match worker.connect(false, false) {
            Ok(transport) => {
                let _ = transport
                    .session
                    .disconnect(None, "QUASAR connection test succeeded", None);
                drop(transport);
                Ok(())
            }
            Err(error) => {
                if host_key_changed.load(Ordering::Acquire) {
                    Err(anyhow::anyhow!(crate::i18n::text("msg.d0b921cce941b217")))
                } else if auth_prompted.load(Ordering::Acquire) && password.is_empty() {
                    Err(anyhow::anyhow!(crate::i18n::text("msg.26d4848727741ce5")))
                } else {
                    Err(error)
                }
            }
        }
    };
    drop(send);
    let _ = responder.join();
    result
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
        cached_passwords: HashMap::new(),
        cached_passphrases: HashMap::new(),
        compatibility: true,
        prompt_password: true,
        allow_openssh_fallback: false,
        collect_metrics: false,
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ElevationStrategy {
    DirectRoot,
    SudoNoPass,
    SudoSessionPassword,
    SudoStdin,
    Doas,
    Su,
}

struct Transport {
    authentication: crate::ssh_session_info::Authentication,
    sftp: Option<Sftp>,
    session: ssh2::Session,
    next_keepalive: Option<Instant>,
    resolved_method: Option<crate::ssh_options::ConnectMethod>,
    session_password: Option<Zeroizing<String>>,
    session_sudo_rejected: bool,
    cached_elevation: Option<ElevationStrategy>,
    remote_uid_zero: Option<bool>,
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
        setsockopt, tcp_keepalive, WSAIoctl, IPPROTO_TCP, SIO_KEEPALIVE_VALS, SOCKET,
    };

    let idle_ms = u32::from(interval_seconds.max(2))
        .saturating_mul(1_000)
        .clamp(2_000, 3_600_000);
    let mut settings = tcp_keepalive {
        onoff: 1,
        keepalivetime: idle_ms,
        keepaliveinterval: 30_000,
    };
    let mut returned: u32 = 0;
    let sock = stream.as_raw_socket() as SOCKET;
    // SAFETY: `stream` holds a live WinSock socket for the duration of `WSAIoctl`, `settings` is a valid `tcp_keepalive` struct of exact byte size, and `returned` is writable.
    let rc = unsafe {
        WSAIoctl(
            sock,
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
        const TCP_MAXRT: i32 = 5;
        let max_rt_secs: u32 = 25;
        // SAFETY: `sock` is a live WinSock socket owned by `stream`, and `max_rt_secs` is a valid 4-byte `u32` buffer for `TCP_MAXRT`.
        let _ = unsafe {
            setsockopt(
                sock,
                IPPROTO_TCP as i32,
                TCP_MAXRT,
                (&max_rt_secs as *const u32).cast::<u8>(),
                std::mem::size_of::<u32>() as i32,
            )
        };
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
            #[cfg(any(target_os = "linux", target_os = "android"))]
            {
                let user_timeout_ms: libc::c_uint = u32::from(interval_seconds.max(2))
                    .saturating_mul(3_000)
                    .clamp(6_000, 180_000);
                let _ = libc::setsockopt(
                    fd,
                    libc::IPPROTO_TCP,
                    libc::TCP_USER_TIMEOUT,
                    (&user_timeout_ms as *const libc::c_uint).cast(),
                    std::mem::size_of::<libc::c_uint>() as libc::socklen_t,
                );
            }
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
        let policy = crate::enterprise_policy::current();
        if !policy.allow_ssh {
            bail!(crate::file_ops::LocalizedFileError("msg.c1412715ab2ece66"));
        }
        if require_sftp {
            if self.compatibility && !policy.allow_scp {
                bail!(crate::i18n::text(
                    "msg.ab540f544ac7ba34"
                ));
            }
            if !self.compatibility && !policy.allow_sftp {
                bail!(crate::i18n::text(
                    "msg.26ba1e0aa5abd635"
                ));
            }
        }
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
        let cached_passwords = &mut self.cached_passwords;
        let cached_passphrases = &mut self.cached_passphrases;
        let secret_key = |p: &Session| (normalize_host(&p.host), p.port, p.user.clone());
        let effective_password = |p: &Session, fallback: &str, cache: &CachedSecrets| -> Zeroizing<String> {
            if !fallback.is_empty() {
                Zeroizing::new(fallback.to_owned())
            } else {
                cache
                    .get(&secret_key(p))
                    .cloned()
                    .unwrap_or_else(|| Zeroizing::new(String::new()))
            }
        };
        let effective_passphrase = |p: &Session, fallback: &str, cache: &CachedSecrets| -> Zeroizing<String> {
            if !fallback.is_empty() {
                Zeroizing::new(fallback.to_owned())
            } else {
                cache
                    .get(&secret_key(p))
                    .cloned()
                    .unwrap_or_else(|| Zeroizing::new(String::new()))
            }
        };
        let resolved_config = crate::ssh_config::lookup(
            profile.host.trim().trim_matches(['[', ']']),
        );
        let effective_profile_owned = apply_ssh_config_overrides(profile, &resolved_config);
        let profile = &effective_profile_owned;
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
        let mut hops = jump::parse_for_target(&profile.jump, profile)?;
        for hop in &mut hops {
            hop.keepalive_seconds = profile.keepalive_seconds;
        }
        let mut route = jump::Route::default();
        let first = hops.first().unwrap_or(profile);
        let mut command_proxy = None;
        let mut resolved_method = None;
        let uses_global_proxy = crate::network_proxy::connection_uses_proxy(
            first.host.trim().trim_matches(['[', ']']),
        );
        let fallback_allowed = !reconnect
            && !is_ppk_key_path(&profile.key)
            && (self.allow_openssh_fallback
                || self.profile.can_auto_fallback_to_openssh()
                || profile.can_auto_fallback_to_openssh());
        let outcome = if profile.file_proxy.is_none()
            && hops.is_empty()
            && !uses_global_proxy
        {
            let (session, method) = match adaptive_handshake(profile, stop, socket, log) {
                Ok(pair) => pair,
                Err((error, transport_only))
                    if fallback_allowed && (transport_only || error_has_kex_failure(&error)) =>
                {
                    return Err(anyhow::Error::new(OpenSshFallbackNeeded(format!(
                        "{error:#}"
                    ))));
                }
                Err((error, _)) => return Err(error),
            };
            resolved_method = Some(method);
            let pw = effective_password(profile, password, cached_passwords);
            let pp = effective_passphrase(profile, passphrase, cached_passphrases);
            let out = authenticate_session(
                profile,
                session,
                pw.as_str(),
                pp.as_str(),
                self.prompt_password,
                send,
                stop,
                keys,
                reconnect,
                self.agent_socket,
                log,
            )?;
            if let Some(accepted) = &out.accepted_password {
                cached_passwords.insert(secret_key(profile), accepted.clone());
            }
            if let Some(accepted) = &out.accepted_passphrase {
                cached_passphrases.insert(secret_key(profile), accepted.clone());
            }
            out
        } else if profile.file_proxy.is_none()
            && hops.is_empty()
            && uses_global_proxy
        {
            let mut last_error: Option<anyhow::Error> = None;
            let mut established = None;
            for attempt in 0..MAX_HANDSHAKE_ATTEMPTS {
                if stop.load(Ordering::Relaxed) {
                    bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
                }
                log_connect(log, format!("Dialing {}:{} via proxy...", first.host, first.port));
                let stream = match direct_socket(
                    &first.host,
                    first.port,
                    profile.bind_interface.as_str(),
                    stop,
                ) {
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
                    let mut error = last_error.unwrap_or_else(|| {
                        anyhow::anyhow!(crate::tr_format!(
                            "msg.fda28e8396cf3484",
                            host = first.host,
                            port = first.port
                        ))
                    });
                    if error_has_kex_failure(&error) {
                        error = append_kex_probe_diagnostic_once(
                            profile,
                            error,
                            None,
                            false,
                            stop,
                            log,
                        );
                        if fallback_allowed {
                            return Err(anyhow::Error::new(OpenSshFallbackNeeded(format!(
                                "{error:#}"
                            ))));
                        }
                    }
                    return Err(error);
                }
            };
            let pw = effective_password(profile, password, cached_passwords);
            let pp = effective_passphrase(profile, passphrase, cached_passphrases);
            let out = authenticate_session(
                profile,
                session,
                pw.as_str(),
                pp.as_str(),
                self.prompt_password,
                send,
                stop,
                keys,
                reconnect,
                self.agent_socket,
                log,
            )?;
            if let Some(accepted) = &out.accepted_password {
                cached_passwords.insert(secret_key(profile), accepted.clone());
            }
            if let Some(accepted) = &out.accepted_passphrase {
                cached_passphrases.insert(secret_key(profile), accepted.clone());
            }
            out
        } else {
            let mut stream = if let Some(proxy) = &profile.file_proxy {
                if proxy.kind.is_ssh() {
                    let mut gateway = proxy.gateway()?;
                    gateway.keepalive_seconds = profile.keepalive_seconds;
                    log_connect(
                        log,
                        format!("Connecting via SSH gateway {}@{}:{}...", gateway.user, gateway.host, gateway.port),
                    );
                    let gateway_stream = direct_socket(
                        &gateway.host,
                        gateway.port,
                        profile.bind_interface.as_str(),
                        stop,
                    )?;
                    let gw_pw = effective_password(&gateway, "", cached_passwords);
                    let gw_pp = effective_passphrase(&gateway, "", cached_passphrases);
                    let gw_out = match authenticate(
                        &gateway,
                        gateway_stream,
                        gw_pw.as_str(),
                        gw_pp.as_str(),
                        true,
                        send,
                        stop,
                        socket,
                        keys,
                        reconnect,
                        self.agent_socket,
                        log,
                    )
                    .context(crate::file_ops::LocalizedFileError("msg.99604c25bdb9b5eb"))
                    {
                        Ok(out) => out,
                        Err(error) if fallback_allowed && error_has_kex_failure(&error) => {
                            return Err(anyhow::Error::new(OpenSshFallbackNeeded(format!(
                                "{error:#}"
                            ))));
                        }
                        Err(error) => return Err(error),
                    };
                    if let Some(accepted) = &gw_out.accepted_password {
                        cached_passwords.insert(secret_key(&gateway), accepted.clone());
                    }
                    if let Some(accepted) = &gw_out.accepted_passphrase {
                        cached_passphrases.insert(secret_key(&gateway), accepted.clone());
                    }
                    if proxy.kind == crate::ssh_proxy::Kind::SshForward {
                        route.forward(
                            gw_out.session,
                            first,
                            gateway.effective_keepalive_seconds(),
                            send,
                        )?
                    } else {
                        route.command(
                            gw_out.session,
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
                    let mut stream = direct_socket(
                        &proxy.host,
                        proxy.port,
                        profile.bind_interface.as_str(),
                        stop,
                    )?;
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
                direct_socket(&first.host, first.port, profile.bind_interface.as_str(), stop)?
            };
            for (index, hop) in hops.iter().enumerate() {
                let next = hops.get(index + 1).unwrap_or(profile);
                log_connect(
                    log,
                    format!("Connecting jump host {}@{}:{}...", hop.user, hop.host, hop.port),
                );
                let hop_pw = effective_password(hop, "", cached_passwords);
                let hop_pp = effective_passphrase(hop, "", cached_passphrases);
                let hop_out = match authenticate(
                    hop,
                    stream,
                    hop_pw.as_str(),
                    hop_pp.as_str(),
                    true,
                    send,
                    stop,
                    socket,
                    keys,
                    reconnect,
                    self.agent_socket,
                    log,
                )
                .with_context(|| crate::tr_format!("msg.500f3752bc3ba381", hop.host, hop.port))
                {
                    Ok(out) => out,
                    Err(error) if fallback_allowed && error_has_kex_failure(&error) => {
                        return Err(anyhow::Error::new(OpenSshFallbackNeeded(format!(
                            "{error:#}"
                        ))));
                    }
                    Err(error) => return Err(error),
                };
                if let Some(accepted) = &hop_out.accepted_password {
                    cached_passwords.insert(secret_key(hop), accepted.clone());
                }
                if let Some(accepted) = &hop_out.accepted_passphrase {
                    cached_passphrases.insert(secret_key(hop), accepted.clone());
                }
                stream = route.forward(
                    hop_out.session,
                    next,
                    hop.effective_keepalive_seconds(),
                    send,
                )?;
            }
            let pw = effective_password(profile, password, cached_passwords);
            let pp = effective_passphrase(profile, passphrase, cached_passphrases);
            let out = match authenticate(
                profile,
                stream,
                pw.as_str(),
                pp.as_str(),
                self.prompt_password,
                send,
                stop,
                socket,
                keys,
                reconnect,
                self.agent_socket,
                log,
            ) {
                Ok(out) => out,
                Err(error) if fallback_allowed && error_has_kex_failure(&error) => {
                    return Err(anyhow::Error::new(OpenSshFallbackNeeded(format!(
                        "{error:#}"
                    ))));
                }
                Err(error) => return Err(error),
            };
            if let Some(accepted) = &out.accepted_password {
                cached_passwords.insert(secret_key(profile), accepted.clone());
            }
            if let Some(accepted) = &out.accepted_passphrase {
                cached_passphrases.insert(secret_key(profile), accepted.clone());
            }
            out
        };
        let session = outcome.session;
        let authentication = outcome.authentication;
        let session_password = outcome.accepted_password;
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
            session_password,
            session_sudo_rejected: false,
            cached_elevation: None,
            remote_uid_zero: None,
            _route: route,
            _command_proxy: command_proxy,
        })
    }
}

fn dial_via_bind_interface(
    host: &str,
    port: u16,
    bind_interface: &str,
    stop: &AtomicBool,
) -> Result<TcpStream> {
    let available_nics = crate::ssh_connect::discover_all_network_interfaces();
    let selector = parse_bind_interface_selector(bind_interface, &available_nics);
    let _selected = crate::ssh_connect::resolve_selected_nic(&selector, &available_nics)
        .with_context(|| crate::tr_format!("msg.fda28e8396cf3484", host = host, port = port))?;
    let addresses = resolve_cancellable(host, port, Duration::from_secs(5), stop)
        .with_context(|| crate::tr_format!("msg.fda28e8396cf3484", host = host, port = port))?;
    let mut last_error: Option<std::io::Error> = None;
    for addr in addresses {
        if stop.load(Ordering::Relaxed) {
            bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
        }
        match crate::ssh_connect::dial_via_nic(
            addr,
            &selector,
            &available_nics,
            Duration::from_secs(10),
            stop,
        ) {
            Ok(stream) => return Ok(stream),
            Err(error) => last_error = Some(error),
        }
    }
    let err = last_error.unwrap_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::AddrNotAvailable,
            "no reachable address on selected network adapter",
        )
    });
    Err(anyhow::Error::from(err)
        .context(crate::tr_format!("msg.fda28e8396cf3484", host = host, port = port)))
}

fn direct_socket(
    host: &str,
    port: u16,
    bind_interface: &str,
    stop: &AtomicBool,
) -> Result<TcpStream> {
    let bare = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host);
    let bind_nic = bind_interface.trim();
    if !bind_nic.is_empty() {
        if crate::network_proxy::connection_uses_proxy(bare) {
            if let Some((route, password)) = crate::network_proxy::current_connection_route()? {
                let proxy_host = route
                    .host
                    .trim()
                    .strip_prefix('[')
                    .and_then(|h| h.strip_suffix(']'))
                    .unwrap_or(route.host.trim());
                let mut stream = dial_via_bind_interface(proxy_host, route.port, bind_nic, stop)?;
                let kind = match route.kind {
                    crate::network_proxy::Kind::Http => crate::ssh_proxy::Kind::Http,
                    crate::network_proxy::Kind::Socks4 => {
                        if route.remote_dns {
                            crate::ssh_proxy::Kind::Socks4a
                        } else {
                            crate::ssh_proxy::Kind::Socks4
                        }
                    }
                    crate::network_proxy::Kind::Socks5 => crate::ssh_proxy::Kind::Socks5,
                };
                let proxy = crate::ssh_proxy::Proxy {
                    kind,
                    host: proxy_host.to_owned(),
                    port: route.port,
                    username: route.user.clone(),
                    ..Default::default()
                };
                proxy.negotiate_with_credentials(&mut stream, bare, port, Some(password.as_str()))?;
                return Ok(stream);
            }
        }
        return dial_via_bind_interface(bare, port, bind_nic, stop);
    }
    if crate::network_proxy::connection_uses_proxy(bare) {
        return crate::network_proxy::connect(host, port, Duration::from_secs(10));
    }
    crate::network_proxy::dial_addresses((bare, port).to_socket_addrs()?, Duration::from_secs(10), || {
        if stop.load(Ordering::Relaxed) {
            bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
        }
        Ok(())
    }).with_context(|| crate::tr_format!("msg.fda28e8396cf3484", host = bare, port = port))
}

const DEFAULT_SESSION_TIMEOUT_MS: u32 = 20_000;
const TRANSFER_IO_SLICE_TIMEOUT_MS: u32 = 2_000;
const PROBE_SESSION_TIMEOUT_MS: u32 = 8_000;
const INTERACTIVE_AUTH_TIMEOUT_MS: u32 = 180_000;
const MAX_AUTH_ROUNDS: usize = 8;
const MAX_INTERACTIVE_AUTH_ATTEMPTS: u8 = 3;
const MAX_AUTO_AGENT_KEYS: usize = 4;
const MAX_HANDSHAKE_ATTEMPTS: usize = 4;

fn log_connect(log: Option<&crate::terminal_io::Output>, line: impl Into<String>) {
    if let Some(output) = log {
        let _ = output.try_send(crate::terminal_io::Event::ConnectLog(line.into()));
    }
}

fn is_retryable_handshake_error(error: &ssh2::Error) -> bool {
    matches!(
        error.code(),
        ssh2::ErrorCode::Session(-13 | -5 | -2 | -3 | -1 | -43 | -30 | -9 | -7 | -14)
    )
}

fn is_kex_failure(error: &ssh2::Error) -> bool {
    matches!(error.code(), ssh2::ErrorCode::Session(-5))
}

fn error_has_kex_failure(error: &anyhow::Error) -> bool {
    error
        .chain()
        .any(|cause| cause.downcast_ref::<ssh2::Error>().is_some_and(is_kex_failure))
}

fn prioritize_fixed_dh_before_gex<'a>(algs: Vec<&'a str>) -> Vec<&'a str> {
    let mut before_gex: Vec<&'a str> = Vec::with_capacity(algs.len());
    let mut fixed_dh: Vec<&'a str> = Vec::new();
    let mut gex_and_after: Vec<&'a str> = Vec::new();
    let mut saw_gex = false;
    for alg in algs {
        if matches!(
            alg,
            "diffie-hellman-group14-sha256" | "diffie-hellman-group16-sha512"
        ) {
            if !fixed_dh.contains(&alg) {
                fixed_dh.push(alg);
            }
            continue;
        }
        if alg.starts_with("diffie-hellman-group-exchange-") {
            saw_gex = true;
            gex_and_after.push(alg);
        } else if saw_gex {
            gex_and_after.push(alg);
        } else {
            before_gex.push(alg);
        }
    }
    before_gex.extend(fixed_dh);
    before_gex.extend(gex_and_after);
    before_gex
}

fn compute_effective_kex_and_hostkey_lists(
    profile: &Session,
    raw_kex: &[&str],
    raw_hostkey: &[&str],
    saved_hostkeys: &[String],
    compat: bool,
) -> (Vec<String>, Vec<String>) {
    let allow_legacy = profile.options.allow_legacy_algorithms;
    let base_kex: Vec<&str> = if compat || allow_legacy {
        let preferred = [
            "curve25519-sha256",
            "curve25519-sha256@libssh2.org",
            "ecdh-sha2-nistp256",
            "diffie-hellman-group14-sha256",
            "diffie-hellman-group16-sha512",
        ];
        let mut ordered: Vec<&str> = Vec::new();
        for alg in preferred {
            if raw_kex.contains(&alg) && !ordered.contains(&alg) {
                ordered.push(alg);
            }
        }
        for &alg in raw_kex {
            if !allow_legacy && crate::ssh_options::LEGACY_LIBSSH2_KEX.contains(&alg) {
                continue;
            }
            if !ordered.contains(&alg) {
                ordered.push(alg);
            }
        }
        if allow_legacy {
            for &alg in crate::ssh_options::LEGACY_LIBSSH2_KEX {
                if raw_kex.contains(&alg) && !ordered.contains(&alg) {
                    ordered.push(alg);
                }
            }
        }
        prioritize_fixed_dh_before_gex(ordered)
    } else {
        prioritize_fixed_dh_before_gex(filter_supported_algs(
            ssh2::MethodType::Kex,
            raw_kex,
            false,
        ))
    };

    let mut base_hk = filter_supported_algs(ssh2::MethodType::HostKey, raw_hostkey, allow_legacy);
    if !saved_hostkeys.is_empty() {
        if let Some(pref_str) = host_key_preference_list(saved_hostkeys, raw_hostkey, allow_legacy)
        {
            base_hk = pref_str
                .split(',')
                .filter_map(|name| raw_hostkey.iter().copied().find(|&item| item == name))
                .collect();
        }
    }

    let final_kex: Vec<String> = if !profile.algorithms.key_exchange.trim().is_empty() {
        let filtered = filter_supported_algs(ssh2::MethodType::Kex, raw_kex, allow_legacy);
        resolve_method_pref(&profile.algorithms.key_exchange, &filtered)
            .map(|s| s.split(',').map(str::to_owned).collect())
            .unwrap_or_else(|| base_kex.iter().map(|s| (*s).to_owned()).collect())
    } else {
        base_kex.iter().map(|s| (*s).to_owned()).collect()
    };

    let final_hk: Vec<String> = if !profile.algorithms.host_keys.trim().is_empty() {
        let filtered = filter_supported_algs(ssh2::MethodType::HostKey, raw_hostkey, allow_legacy);
        resolve_method_pref(&profile.algorithms.host_keys, &filtered)
            .map(|s| s.split(',').map(str::to_owned).collect())
            .unwrap_or_else(|| base_hk.iter().map(|s| (*s).to_owned()).collect())
    } else {
        base_hk.iter().map(|s| (*s).to_owned()).collect()
    };

    (final_kex, final_hk)
}

fn append_kex_probe_diagnostic_once(
    profile: &Session,
    error: anyhow::Error,
    uplink_target: Option<(std::net::SocketAddrV4, &crate::ssh_connect::PhysicalUplink)>,
    compat: bool,
    stop: &AtomicBool,
    log: Option<&crate::terminal_io::Output>,
) -> anyhow::Error {
    if stop.load(Ordering::Relaxed)
        || profile.file_proxy.is_some()
        || !profile.jump.trim().is_empty()
    {
        return error;
    }
    let policy = crate::enterprise_policy::current();
    if !policy.allow_ssh || policy.preset == crate::enterprise_policy::Preset::Airgapped {
        return error;
    }
    let probed = if let Some((dest, uplink)) = uplink_target {
        crate::ssh_connect::dial_via_uplink(dest, uplink, Duration::from_secs(2), stop)
            .map_err(anyhow::Error::from)
            .and_then(|stream| {
                crate::ssh_connect::probe_server_kexinit_on_stream(
                    stream,
                    Duration::from_secs(2),
                    stop,
                )
            })
    } else {
        crate::ssh_connect::probe_server_kexinit_with_stop(
            &profile.host,
            profile.port,
            Duration::from_secs(2),
            stop,
        )
    };
    let Ok(probed) = probed else {
        return error;
    };
    let Ok(session) = ssh2::Session::new() else {
        return error;
    };
    let raw_kex = session
        .supported_algs(ssh2::MethodType::Kex)
        .unwrap_or_default();
    let raw_hk = session
        .supported_algs(ssh2::MethodType::HostKey)
        .unwrap_or_default();
    let known_file =
        directories::BaseDirs::new().map(|base| base.home_dir().join(".ssh").join("known_hosts"));
    let saved_hk = saved_host_key_algorithms(profile, known_file.as_deref());
    let (eff_kex, eff_hk) =
        compute_effective_kex_and_hostkey_lists(profile, &raw_kex, &raw_hk, &saved_hk, compat);
    let c_kex: Vec<&str> = eff_kex.iter().map(String::as_str).collect();
    let c_hk: Vec<&str> = eff_hk.iter().map(String::as_str).collect();
    let diag = crate::ssh_connect::format_kex_mismatch_diagnostic(&probed, &c_kex, &c_hk);
    log_connect(log, diag.clone());
    anyhow::anyhow!("{error}; {diag}")
}

fn apply_compat_kex_preferences(session: &ssh2::Session, allow_legacy: bool) {
    if let Ok(supported) = session.supported_algs(ssh2::MethodType::Kex) {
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
            if !allow_legacy && crate::ssh_options::LEGACY_LIBSSH2_KEX.contains(&alg) {
                continue;
            }
            if !ordered.contains(&alg) {
                ordered.push(alg);
            }
        }
        if allow_legacy {
            for &alg in crate::ssh_options::LEGACY_LIBSSH2_KEX {
                if supported.contains(&alg) && !ordered.contains(&alg) {
                    ordered.push(alg);
                }
            }
        }
        if !ordered.is_empty() {
            let _ = session.method_pref(ssh2::MethodType::Kex, &ordered.join(","));
        }
    }
    if let Ok(supported_hk) = session.supported_algs(ssh2::MethodType::HostKey) {
        let mut ordered: Vec<&str> = Vec::new();
        for &alg in &supported_hk {
            if !allow_legacy && crate::ssh_options::LEGACY_LIBSSH2_HOSTKEY.contains(&alg) {
                continue;
            }
            if !ordered.contains(&alg) {
                ordered.push(alg);
            }
        }
        if allow_legacy {
            for &alg in crate::ssh_options::LEGACY_LIBSSH2_HOSTKEY {
                if supported_hk.contains(&alg) && !ordered.contains(&alg) {
                    ordered.push(alg);
                }
            }
        }
        if !ordered.is_empty() {
            let _ = session.method_pref(ssh2::MethodType::HostKey, &ordered.join(","));
        }
    }
}

fn filter_legacy_algorithms_by_default(session: &ssh2::Session) {
    for (method, legacy) in [
        (ssh2::MethodType::Kex, crate::ssh_options::LEGACY_LIBSSH2_KEX),
        (
            ssh2::MethodType::HostKey,
            crate::ssh_options::LEGACY_LIBSSH2_HOSTKEY,
        ),
    ] {
        if let Ok(supported) = session.supported_algs(method) {
            let mut filtered: Vec<&str> = supported
                .into_iter()
                .filter(|alg| !legacy.contains(alg))
                .collect();
            if matches!(method, ssh2::MethodType::Kex) {
                filtered = prioritize_fixed_dh_before_gex(filtered);
            }
            if !filtered.is_empty() {
                let _ = session.method_pref(method, &filtered.join(","));
            }
        }
    }
}

pub(crate) fn is_key_file_encrypted(path: &Path) -> Result<bool> {
    key_prompt::is_encrypted(path)
}

pub(crate) fn configure_ssh2_session_handshake(profile: &Session, session: &ssh2::Session) {
    session.set_compress(profile.compression);
    if profile.options.allow_legacy_algorithms {
        apply_compat_kex_preferences(session, true);
    } else {
        filter_legacy_algorithms_by_default(session);
    }
    prioritize_saved_host_keys(profile, session);
    apply_profile_algorithms(
        &profile.algorithms,
        profile.options.allow_legacy_algorithms,
        session,
    );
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
    let _ = stream.set_nodelay(true);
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
    if compat || profile.options.allow_legacy_algorithms {
        apply_compat_kex_preferences(&session, profile.options.allow_legacy_algorithms);
    } else {
        filter_legacy_algorithms_by_default(&session);
    }
    prioritize_saved_host_keys(profile, &session);
    apply_profile_algorithms(
        &profile.algorithms,
        profile.options.allow_legacy_algorithms,
        &session,
    );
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

fn resolve_cancellable(
    host: &str,
    port: u16,
    timeout: Duration,
    stop: &AtomicBool,
) -> std::io::Result<Vec<std::net::SocketAddr>> {
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        return Ok(vec![std::net::SocketAddr::new(ip, port)]);
    }
    let host_owned = host.to_owned();
    let (tx, rx) = mpsc::channel();
    let _ = thread::Builder::new()
        .name("quasar-ssh-dns".into())
        .spawn(move || {
            let res = (host_owned.as_str(), port)
                .to_socket_addrs()
                .map(|iter| crate::ssh_connect::order_addresses_ipv4_first(iter.take(8).collect()));
            let _ = tx.send(res);
        });
    let deadline = Instant::now() + timeout;
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "cancelled",
            ));
        }
        let now = Instant::now();
        if now >= deadline {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "DNS lookup timed out",
            ));
        }
        let step = deadline.saturating_duration_since(now).min(Duration::from_millis(25));
        match rx.recv_timeout(step) {
            Ok(result) => return result,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Other,
                    "DNS resolver thread disconnected",
                ));
            }
        }
    }
}

fn connect_tcp_cancellable(
    addr: std::net::SocketAddr,
    timeout: Duration,
    stop: &AtomicBool,
) -> std::io::Result<TcpStream> {
    if stop.load(Ordering::Relaxed) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Interrupted,
            "cancelled",
        ));
    }
    let (tx, rx) = mpsc::channel();
    let _ = thread::Builder::new()
        .name("quasar-ssh-dial".into())
        .spawn(move || {
            let _ = tx.send(TcpStream::connect_timeout(&addr, timeout));
        });
    let deadline = Instant::now() + timeout + Duration::from_millis(250);
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "cancelled",
            ));
        }
        let now = Instant::now();
        if now >= deadline {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "TCP connect timed out",
            ));
        }
        let step = deadline.saturating_duration_since(now).min(Duration::from_millis(25));
        match rx.recv_timeout(step) {
            Ok(result) => return result,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Other,
                    "TCP dial thread disconnected",
                ));
            }
        }
    }
}

fn interleave_ip_families(addrs: &[std::net::SocketAddr]) -> Vec<std::net::SocketAddr> {
    let mut v6: Vec<std::net::SocketAddr> = Vec::new();
    let mut v4: Vec<std::net::SocketAddr> = Vec::new();
    for &addr in addrs {
        if addr.is_ipv6() {
            v6.push(addr);
        } else {
            v4.push(addr);
        }
    }
    let mut out = Vec::with_capacity(addrs.len());
    let mut i6 = v6.into_iter();
    let mut i4 = v4.into_iter();
    loop {
        let a = i6.next();
        let b = i4.next();
        if a.is_none() && b.is_none() {
            break;
        }
        if let Some(addr) = a {
            out.push(addr);
        }
        if let Some(addr) = b {
            out.push(addr);
        }
    }
    out
}

fn connect_happy_eyeballs_cancellable(
    candidates: &[std::net::SocketAddr],
    attempt_timeout: Duration,
    total_deadline: Instant,
    stop: &AtomicBool,
    log: Option<&crate::terminal_io::Output>,
) -> std::io::Result<(TcpStream, std::net::SocketAddr)> {
    if stop.load(Ordering::Relaxed) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Interrupted,
            "cancelled",
        ));
    }
    let ordered = interleave_ip_families(candidates);
    if ordered.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "no target addresses",
        ));
    }
    if ordered.len() == 1 {
        let addr = ordered[0];
        let remaining = total_deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "TCP connect timed out",
            ));
        }
        log_connect(log, format!("Dialing {addr}..."));
        let stream = connect_tcp_cancellable(addr, attempt_timeout.min(remaining), stop)?;
        return Ok((stream, addr));
    }

    let (tx, rx) = mpsc::channel::<(std::net::SocketAddr, std::io::Result<TcpStream>)>();
    let mut next_idx = 0usize;
    let mut pending = 0usize;
    let mut last_error: Option<std::io::Error> = None;
    const STAGGER: Duration = Duration::from_millis(250);

    loop {
        if stop.load(Ordering::Relaxed) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "cancelled",
            ));
        }
        let now = Instant::now();
        if now >= total_deadline {
            return Err(last_error.unwrap_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::TimedOut, "TCP connect timed out")
            }));
        }
        if next_idx < ordered.len() {
            let addr = ordered[next_idx];
            next_idx += 1;
            pending += 1;
            log_connect(log, format!("Dialing {addr}..."));
            let per_attempt = attempt_timeout.min(total_deadline.saturating_duration_since(now));
            let tx_clone = tx.clone();
            let _ = thread::Builder::new()
                .name("quasar-ssh-he".into())
                .spawn(move || {
                    let res = TcpStream::connect_timeout(&addr, per_attempt);
                    let _ = tx_clone.send((addr, res));
                });
        }
        let stagger_deadline = Instant::now() + STAGGER;
        while pending > 0 {
            if stop.load(Ordering::Relaxed) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "cancelled",
                ));
            }
            let now = Instant::now();
            if now >= total_deadline {
                return Err(last_error.unwrap_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::TimedOut, "TCP connect timed out")
                }));
            }
            if next_idx < ordered.len() && now >= stagger_deadline {
                break;
            }
            let wait_until = if next_idx < ordered.len() {
                stagger_deadline.min(total_deadline)
            } else {
                total_deadline
            };
            let step = wait_until
                .saturating_duration_since(now)
                .min(Duration::from_millis(25));
            match rx.recv_timeout(step) {
                Ok((addr, Ok(stream))) => {
                    log_connect(log, format!("TCP connected to {addr}."));
                    return Ok((stream, addr));
                }
                Ok((addr, Err(error))) => {
                    log_connect(log, format!("TCP connect to {addr} failed: {error}"));
                    last_error = Some(error);
                    pending -= 1;
                    if pending == 0 && next_idx < ordered.len() {
                        break;
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    pending = 0;
                    break;
                }
            }
        }
        if pending == 0 && next_idx >= ordered.len() {
            return Err(last_error.unwrap_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::TimedOut, "TCP connect timed out")
            }));
        }
    }
}

fn parse_bind_interface_selector(
    bind_interface: &str,
    available: &[crate::ssh_connect::NetworkInterface],
) -> crate::ssh_connect::NicSelector {
    crate::ssh_connect::parse_nic_selector(bind_interface, available)
}

fn adaptive_handshake(
    profile: &Session,
    stop: &AtomicBool,
    socket: &Mutex<Option<TcpStream>>,
    log: Option<&crate::terminal_io::Output>,
) -> std::result::Result<(ssh2::Session, crate::ssh_options::ConnectMethod), (anyhow::Error, bool)> {
    use crate::{
        ssh_connect::{
            dial_via_nic, dial_via_system_proxy, dial_via_uplink, discover_system_proxies,
            discover_uplink_state, is_loopback_host, plan_builtin_methods, resolve_ipv4_for_uplink,
            resolve_selected_nic, NetworkInterface, ProbeEnvironment,
        },
        ssh_options::ConnectMethod,
    };

    let total_deadline = Instant::now() + Duration::from_secs(28);
    let host = profile
        .host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(&profile.host);
    let uplink_state = discover_uplink_state();
    let system_proxies = discover_system_proxies();
    let target_is_loopback = is_loopback_host(host);
    let raw_addresses = resolve_cancellable(host, profile.port, Duration::from_secs(5), stop);
    if stop.load(Ordering::Relaxed) {
        return Err((
            anyhow::Error::new(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04")),
            false,
        ));
    }
    let (addresses, dns_error) = match raw_addresses {
        Ok(list) => (list, None),
        Err(error) => (Vec::new(), Some(error)),
    };
    let bind_nic = profile.bind_interface.trim();
    if !bind_nic.is_empty() {
        let available_nics: Vec<NetworkInterface> =
            crate::ssh_connect::discover_all_network_interfaces();
        let selector = parse_bind_interface_selector(bind_nic, &available_nics);
        let selected_nic = match resolve_selected_nic(&selector, &available_nics) {
            Ok(nic) => nic,
            Err(error) => {
                log_connect(
                    log,
                    format!("Bind interface '{bind_nic}' unavailable: {error}"),
                );
                return Err((
                    anyhow::Error::from(error).context(crate::tr_format!(
                        "msg.fda28e8396cf3484",
                        host = host,
                        port = profile.port
                    )),
                    false,
                ));
            }
        };
        let mut nic_targets = addresses.clone();
        if nic_targets.is_empty() {
            if let Some(uplink) = uplink_state
                .uplinks
                .iter()
                .find(|u| u.index == selected_nic.index)
            {
                nic_targets.extend(
                    resolve_ipv4_for_uplink(host, profile.port, uplink, stop)
                        .into_iter()
                        .map(std::net::SocketAddr::V4),
                );
            }
        }
        let mut nic_error: Option<anyhow::Error> = None;
        for addr in nic_targets {
            if stop.load(Ordering::Relaxed) {
                return Err((
                    anyhow::Error::new(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04")),
                    false,
                ));
            }
            let remaining = total_deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            log_connect(
                log,
                format!("Dialing {addr} via interface {}...", selected_nic.name),
            );
            let stream = match dial_via_nic(
                addr,
                &selector,
                &available_nics,
                Duration::from_secs(10).min(remaining),
                stop,
            ) {
                Ok(stream) => stream,
                Err(error) => {
                    nic_error = Some(anyhow::Error::from(error).context(crate::tr_format!(
                        "msg.fda28e8396cf3484",
                        host = host,
                        port = profile.port
                    )));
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
                false,
            ) {
                Ok(session) => return Ok((session, ConnectMethod::Direct)),
                Err((error, _)) => nic_error = Some(error),
            }
        }
        return Err((
            nic_error.unwrap_or_else(|| {
                anyhow::anyhow!(crate::tr_format!(
                    "msg.fda28e8396cf3484",
                    host = host,
                    port = profile.port
                ))
            }),
            false,
        ));
    }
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
    let mut last_uplink_target: Option<(std::net::SocketAddrV4, usize)> = None;
    let mut last_was_compat = false;
    let mut saw_retryable = false;
    let mut tried_direct: std::collections::HashSet<(std::net::SocketAddr, bool)> =
        std::collections::HashSet::new();

    for (index, &method) in methods.iter().enumerate() {
        if stop.load(Ordering::Relaxed) {
            return Err((
                anyhow::Error::new(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04")),
                false,
            ));
        }
        let budget_left = total_deadline.saturating_duration_since(Instant::now());
        if budget_left.is_zero() {
            break;
        }
        let has_more = index + 1 < total;
        let base_connect_timeout =
            if multi_method && has_more && method != ConnectMethod::DirectCompat {
                Duration::from_secs(5)
            } else {
                Duration::from_secs(10)
            };
        let connect_timeout = base_connect_timeout.min(budget_left);
        let handshake_timeout_ms =
            if multi_method && has_more && method != ConnectMethod::DirectCompat {
                PROBE_SESSION_TIMEOUT_MS
            } else {
                DEFAULT_SESSION_TIMEOUT_MS
            }
            .min(budget_left.as_millis().min(u32::MAX as u128) as u32)
            .max(1_000);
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
                    .filter(|addr| tried_direct.insert((*addr, false)))
                    .collect();
                if candidates.is_empty() {
                    if addresses.is_empty() {
                        if let Some(error) = &dns_error {
                            log_connect(log, format!("DNS resolution failed for {host}: {error}"));
                            last_error = Some(anyhow::anyhow!("{error}").context(
                                crate::tr_format!(
                                    "msg.fda28e8396cf3484",
                                    host = host,
                                    port = profile.port
                                ),
                            ));
                        }
                    }
                    continue;
                }
                let mut remaining_candidates = interleave_ip_families(&candidates);
                while !remaining_candidates.is_empty() {
                    if stop.load(Ordering::Relaxed) {
                        return Err((
                            anyhow::Error::new(crate::file_ops::LocalizedFileError(
                                "msg.efdfb28539c04e04",
                            )),
                            false,
                        ));
                    }
                    let remaining = total_deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        break;
                    }
                    let (stream, addr) = match connect_happy_eyeballs_cancellable(
                        &remaining_candidates,
                        connect_timeout.min(remaining),
                        total_deadline,
                        stop,
                        log,
                    ) {
                        Ok(pair) => pair,
                        Err(error) => {
                            last_error = Some(anyhow::Error::from(error).context(
                                crate::tr_format!(
                                    "msg.fda28e8396cf3484",
                                    host = host,
                                    port = profile.port
                                ),
                            ));
                            break;
                        }
                    };
                    remaining_candidates.retain(|candidate| *candidate != addr);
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
                            last_uplink_target = None;
                            last_was_compat = false;
                            saw_retryable |= retryable;
                        }
                    }
                }
            }
            ConnectMethod::BypassVpn => {
                for (uplink_idx, uplink) in uplink_state.uplinks.iter().enumerate() {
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
                                last_uplink_target = Some((dest, uplink_idx));
                                last_was_compat = false;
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
                    if !tried_direct.insert((*addr, true)) {
                        continue;
                    }
                    if stop.load(Ordering::Relaxed) {
                        return Err((
                            anyhow::Error::new(crate::file_ops::LocalizedFileError(
                                "msg.efdfb28539c04e04",
                            )),
                            false,
                        ));
                    }
                    let remaining = total_deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        break;
                    }
                    log_connect(log, format!("Dialing {addr} (compatibility mode)..."));
                    let stream =
                        match connect_tcp_cancellable(*addr, connect_timeout.min(remaining), stop) {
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
                            last_uplink_target = None;
                            last_was_compat = true;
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
                                        last_uplink_target = Some((dest, 0));
                                        last_was_compat = true;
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
            if Instant::now() >= total_deadline {
                break;
            }
            if let Err(error) = sleep_cancellable(handshake_retry_delay(attempt), stop) {
                return Err((error, false));
            }
            log_connect(log, format!("Retrying SSH handshake ({}/3)...", attempt + 2));
            let retry_method = if profile.options.connect_method == ConnectMethod::DirectIpv4 {
                ConnectMethod::DirectIpv4
            } else {
                ConnectMethod::Direct
            };
            for addr in &addresses {
                if retry_method == ConnectMethod::DirectIpv4 && !addr.is_ipv4() {
                    continue;
                }
                let remaining = total_deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() || stop.load(Ordering::Relaxed) {
                    break;
                }
                if let Ok(stream) =
                    connect_tcp_cancellable(*addr, Duration::from_secs(10).min(remaining), stop)
                {
                    match handshake_stream_configured(
                        profile,
                        stream,
                        socket,
                        stop,
                        log,
                        DEFAULT_SESSION_TIMEOUT_MS,
                        false,
                    ) {
                        Ok(session) => return Ok((session, retry_method)),
                        Err((error, _)) => last_error = Some(error),
                    }
                }
            }
        }
    }

    let dns_only_nxdomain = addresses.is_empty()
        && dns_error.is_some()
        && !uplink_state.vpn_active
        && system_proxies.is_empty()
        && crate::ssh_config::lookup(host).hostname.is_none();
    let transport_only = !stop.load(Ordering::Relaxed) && !dns_only_nxdomain;
    let mut final_error = last_error.unwrap_or_else(|| {
        anyhow::anyhow!(crate::tr_format!(
            "msg.fda28e8396cf3484",
            host = host,
            port = profile.port
        ))
    });
    if error_has_kex_failure(&final_error) {
        let uplink_ref = last_uplink_target
            .and_then(|(dest, idx)| uplink_state.uplinks.get(idx).map(|u| (dest, u)));
        final_error = append_kex_probe_diagnostic_once(
            profile,
            final_error,
            uplink_ref,
            last_was_compat,
            stop,
            log,
        );
    }
    Err((final_error, transport_only))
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

struct AuthOutcome {
    session: ssh2::Session,
    authentication: crate::ssh_session_info::Authentication,
    accepted_password: Option<Zeroizing<String>>,
    accepted_passphrase: Option<Zeroizing<String>>,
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
) -> Result<AuthOutcome> {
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

pub(crate) fn is_ppk_key_path_or_header(path: &Path, prefix: &[u8]) -> bool {
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("ppk"))
    {
        return true;
    }
    let trimmed = prefix.trim_ascii_start();
    trimmed.starts_with(b"PuTTY-User-Key-File-2:") || trimmed.starts_with(b"PuTTY-User-Key-File-3:")
}

pub(crate) fn is_ppk_key_path(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    let expanded = crate::ssh_session_info::expand_user_path(trimmed);
    if is_ppk_key_path_or_header(&expanded, &[]) {
        return true;
    }
    let Ok(mut file) = std::fs::File::open(&expanded) else {
        return false;
    };
    let mut prefix = Zeroizing::new([0u8; 64]);
    let n = file.read(&mut prefix[..]).unwrap_or(0);
    is_ppk_key_path_or_header(&expanded, &prefix[..n])
}

fn read_bounded_key_text(path: &Path) -> Result<Zeroizing<String>> {
    const MAX_KEY_BYTES: u64 = 1024 * 1024;
    let mut bytes = Zeroizing::new(Vec::new());
    std::fs::File::open(path)
        .context(crate::i18n::text("msg.69d9620a2b6a1e0c"))?
        .take(MAX_KEY_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_KEY_BYTES {
        bail!(crate::i18n::text("msg.fda38de57d5df9f2"));
    }
    let text = std::str::from_utf8(&bytes)
        .context(crate::i18n::text("msg.1d4af5bf60a8fcdd"))?
        .to_owned();
    Ok(Zeroizing::new(text))
}

pub(crate) fn decode_ppk_key_in_memory(
    raw_ppk: &str,
    passphrase: Option<&str>,
) -> Result<Zeroizing<String>> {
    crate::ppk_decoder::decode_ppk_to_openssh_pem(raw_ppk, passphrase)
}

#[allow(dead_code)]
pub(crate) fn extract_formatted_userauth_banner(session: &ssh2::Session) -> Option<String> {
    let raw = session.userauth_banner().ok().flatten()?;
    crate::ssh_session_info::format_preauth_banner_for_terminal(raw)
}

fn emit_userauth_banner_once(
    session: &ssh2::Session,
    emitted: &mut bool,
    log: Option<&crate::terminal_io::Output>,
    send: &EventSender,
) {
    if *emitted {
        return;
    }
    let Some(formatted) = extract_formatted_userauth_banner(session) else {
        return;
    };
    let raw = session.userauth_banner().ok().flatten().unwrap_or_default();
    *emitted = true;
    let clean = crate::ssh_session_info::sanitize_userauth_banner(raw);
    for line in formatted.lines() {
        if !line.trim().is_empty() {
            log_connect(log, line);
        }
    }
    let urls = crate::ssh_session_info::extract_banner_urls(raw);
    if !urls.is_empty() {
        let _ = send.send(Event::Notice(format!("{clean}\n{}", urls.join("\n"))));
    } else if !clean.trim().is_empty() {
        let _ = send.send(Event::Notice(clean));
    }
}

fn ssh_blob_key_type(blob: &[u8]) -> String {
    if blob.len() < 4 {
        return String::new();
    }
    let len = u32::from_be_bytes([blob[0], blob[1], blob[2], blob[3]]) as usize;
    if len == 0 || len > 128 || blob.len() < 4 + len {
        return String::new();
    }
    String::from_utf8_lossy(&blob[4..4 + len]).into_owned()
}

pub(crate) fn smartcard_slot_code(slot: u8) -> String {
    format!("{slot:02X}")
}

pub(crate) fn smartcard_touch_message(slot: u8) -> String {
    crate::tr_format!("msg.2aa6a248e7c917d8", slot = smartcard_slot_code(slot))
}

fn ask_smartcard_pin(
    send: &EventSender,
    stop: &AtomicBool,
    host: &str,
    username: &str,
    slot: u8,
    remaining_attempts: Option<u8>,
) -> Result<Zeroizing<String>> {
    if stop.load(Ordering::Relaxed) {
        bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
    }
    let slot_code = smartcard_slot_code(slot);
    let base = crate::tr_format!("msg.0d116e38c54430e1", slot = slot_code.as_str());
    let instructions = match remaining_attempts {
        Some(count) => format!(
            "{}\n{base}",
            crate::tr_format!(
                "msg.45261dd3f7cb6265",
                slot = slot_code.as_str(),
                count = count
            )
        ),
        None => base,
    };
    let (answer, receive) = mpsc::channel();
    send.send(Event::Authentication {
        source: AuthSource::SmartCardPin,
        host: host.chars().take(512).collect(),
        username: username.chars().take(256).collect(),
        instructions,
        prompts: vec![AuthPrompt {
            text: crate::i18n::text("msg.e50700999ab433a8").into(),
            echo: false,
        }],
        answer,
    })
    .map_err(|_| anyhow::Error::new(crate::file_ops::LocalizedFileError("msg.8f7e1b76b9afbe31")))?;
    let deadline = Instant::now() + Duration::from_secs(180);
    while Instant::now() < deadline {
        if stop.load(Ordering::Relaxed) {
            bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
        }
        match receive.recv_timeout(Duration::from_millis(200)) {
            Ok(Some(mut answers)) if answers.len() == 1 => {
                if let Some(pin) = answers.pop() {
                    return Ok(pin);
                }
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            _ => break,
        }
    }
    if stop.load(Ordering::Relaxed) {
        bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
    }
    bail!(crate::file_ops::LocalizedFileError("msg.8f7e1b76b9afbe31"))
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
) -> Result<AuthOutcome> {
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
    use crate::ssh_session_info::Authentication;
    let mut authentication = if profile.prefer_agent {
        Authentication::Agent
    } else if !profile.key.is_empty() {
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
            if profile.prefer_agent {
                "agent"
            } else if !profile.key.is_empty() {
                "publickey"
            } else if !password.is_empty() {
                "password"
            } else {
                "agent"
            }
        ),
    );
    let mut accepted_password: Option<Zeroizing<String>> = None;
    let mut accepted_passphrase: Option<Zeroizing<String>> = None;
    let mut supplied_password_rejected = false;
    let mut banner_emitted = false;
    let initial_methods = session
        .auth_methods(&profile.user)
        .ok()
        .map(str::to_owned);
    emit_userauth_banner_once(&session, &mut banner_emitted, log, send);
    let server_offers = |method: &str, methods: Option<&str>| -> bool {
        methods
            .map(|list| list.split(',').any(|item| item.trim() == method))
            .unwrap_or(true)
    };
    let detect_auth_chain = |before: Option<&str>, after: Option<&str>| -> Option<SshAuth> {
        let after_str = after?;
        let next: Vec<String> = after_str
            .split(',')
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(str::to_owned)
            .collect();
        if next.is_empty() {
            return None;
        }
        let had_pubkey = before
            .map(|list| list.split(',').any(|item| item.trim() == "publickey"))
            .unwrap_or(false);
        let still_pubkey = next.iter().any(|m| m == "publickey");
        let offers_second_factor = next
            .iter()
            .any(|m| m == "password" || m == "keyboard-interactive");
        if had_pubkey && !still_pubkey && offers_second_factor {
            Some(SshAuth::Chain {
                first: "publickey".to_owned(),
                next,
            })
        } else {
            None
        }
    };
    let mut preferred_agent_tried = false;
    let mut preferred_agent_outcome: Option<std::result::Result<(), ssh2::Error>> = None;
    let mut preferred_agent_last_err: Option<ssh2::Error> = None;
    if profile.piv_smartcard && !reconnect && server_offers("publickey", initial_methods.as_deref())
    {
        log_connect(log, "Trying PIV smart card publickey authentication...");
        let auth_host = format!("{}:{}", profile.host, profile.port);
        let mut ask_pin = |slot: u8, remaining: Option<u8>| -> Result<Option<Zeroizing<String>>> {
            ask_smartcard_pin(send, stop, &auth_host, &profile.user, slot, remaining).map(Some)
        };
        let mut on_touch = |slot: Option<u8>| match slot {
            Some(slot) => {
                let message = smartcard_touch_message(slot);
                log_connect(
                    log,
                    format!(
                        "Waiting for PIV smart card touch (slot {}).",
                        smartcard_slot_code(slot)
                    ),
                );
                let _ = send.send(Event::SmartCardTouch(Some(message)));
            }
            None => {
                let _ = send.send(Event::SmartCardTouch(None));
            }
        };
        let piv_result = {
            let _timeout = SessionTimeoutGuard::new(
                &session,
                INTERACTIVE_AUTH_TIMEOUT_MS,
                DEFAULT_SESSION_TIMEOUT_MS,
            );
            crate::piv_ssh::sign_in(
                &session,
                &profile.user,
                profile.piv_slot,
                stop,
                log,
                &mut ask_pin,
                &mut on_touch,
            )
        };
        let _ = send.send(Event::SmartCardTouch(None));
        emit_userauth_banner_once(&session, &mut banner_emitted, log, send);
        if stop.load(Ordering::Relaxed) {
            bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
        }
        match piv_result? {
            crate::piv_ssh::SignInOutcome::Authenticated => {
                authentication = Authentication::Key;
                log_connect(log, "PIV smart card publickey accepted.");
                preferred_agent_outcome = Some(Ok(()));
            }
            crate::piv_ssh::SignInOutcome::PartialSuccess => {
                authentication = Authentication::Key;
                log_connect(log, "PIV smart card publickey partial success; continuing auth chain.");
                let after_piv_methods = session
                    .auth_methods(&profile.user)
                    .ok()
                    .map(str::to_owned);
                let mut res = Ok(());
                if !session.authenticated()
                    && !password.is_empty()
                    && server_offers("password", after_piv_methods.as_deref())
                {
                    authentication = Authentication::Password;
                    match session.userauth_password(&profile.user, password) {
                        Ok(()) if session.authenticated() => {
                            let pw = Zeroizing::new(password.to_owned());
                            accepted_password = Some(pw.clone());
                            let _ = send.send(Event::PasswordAccepted {
                                profile: profile.clone(),
                                password: pw,
                            });
                        }
                        Ok(()) => {}
                        Err(error) => {
                            supplied_password_rejected = true;
                            if !transient_ssh(&error) {
                                let _ = send.send(Event::AuthRejected {
                                    profile: profile.clone(),
                                });
                            }
                            res = Err(error);
                        }
                    }
                }
                preferred_agent_outcome = Some(res);
            }
            crate::piv_ssh::SignInOutcome::Fallback => {
                log_connect(log, "No matching PIV smart card key; continuing with other methods.");
            }
        }
    }
    if preferred_agent_outcome.is_none()
        && profile.prefer_agent
        && server_offers("publickey", initial_methods.as_deref())
    {
        preferred_agent_tried = true;
        let mut configured_keys = Vec::new();
        if !profile.key.is_empty() {
            configured_keys.push(crate::ssh_session_info::expand_user_path(&profile.key));
        }
        for path in crate::ssh_config::lookup(profile.host.trim().trim_matches(['[', ']'])).identity_files
        {
            if !configured_keys.contains(&path) {
                configured_keys.push(path);
            }
        }
        let mut res = authenticate_agent_capped(
            &session,
            &profile.user,
            agent_socket,
            &configured_keys,
            MAX_AUTO_AGENT_KEYS,
            send,
            log,
        );
        emit_userauth_banner_once(&session, &mut banner_emitted, log, send);
        if session.authenticated() {
            preferred_agent_outcome = Some(Ok(()));
        } else if res.as_ref().err().is_some_and(transient_ssh) {
            preferred_agent_outcome = Some(res);
        } else {
            let after_agent_methods = session
                .auth_methods(&profile.user)
                .ok()
                .map(str::to_owned);
            if detect_auth_chain(initial_methods.as_deref(), after_agent_methods.as_deref())
                .is_some()
            {
                res = Ok(());
                log_connect(log, "Agent publickey partial success; continuing auth chain.");
                if !password.is_empty()
                    && server_offers("password", after_agent_methods.as_deref())
                {
                    authentication = Authentication::Password;
                    match session.userauth_password(&profile.user, password) {
                        Ok(()) if session.authenticated() => {
                            let pw = Zeroizing::new(password.to_owned());
                            accepted_password = Some(pw.clone());
                            let _ = send.send(Event::PasswordAccepted {
                                profile: profile.clone(),
                                password: pw,
                            });
                            res = Ok(());
                        }
                        Ok(()) => {
                            res = Ok(());
                        }
                        Err(error) => {
                            supplied_password_rejected = true;
                            if !transient_ssh(&error) {
                                let _ = send.send(Event::AuthRejected {
                                    profile: profile.clone(),
                                });
                            }
                            res = Err(error);
                        }
                    }
                }
                preferred_agent_outcome = Some(res);
            } else {
                preferred_agent_last_err = res.err();
            }
        }
    }
    let prompted_passphrase = if preferred_agent_outcome.is_none() && !profile.key.is_empty() {
        let value = key_prompt::request(profile, passphrase, reconnect, send, stop)?;
        if stop.load(Ordering::Relaxed) {
            bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
        }
        value
    } else {
        None
    };
    let key_passphrase = prompted_passphrase
        .as_ref()
        .map(|value| value.as_str())
        .unwrap_or(passphrase);
    let initial = if let Some(outcome) = preferred_agent_outcome {
        outcome
    } else if !profile.key.is_empty() {
        authentication = Authentication::Key;
        let key_path = crate::ssh_session_info::expand_user_path(&profile.key);
        let mut current_passphrase = Zeroizing::new(key_passphrase.to_owned());
        let is_ppk = {
            let mut prefix = Zeroizing::new([0u8; 64]);
            let n = std::fs::File::open(&key_path)
                .and_then(|mut f| f.read(&mut prefix[..]))
                .unwrap_or(0);
            is_ppk_key_path_or_header(&key_path, &prefix[..n])
        };
        let mut attempt_result = if is_ppk {
            let raw_ppk = read_bounded_key_text(&key_path)?;
            let mut decoded_pem: Option<Zeroizing<String>> = None;
            let mut last_decode_err: Option<anyhow::Error> = None;
            for attempt in 0..3 {
                let pass_opt = (!current_passphrase.is_empty()).then_some(current_passphrase.as_str());
                match decode_ppk_key_in_memory(raw_ppk.as_str(), pass_opt) {
                    Ok(pem) => {
                        decoded_pem = Some(pem);
                        break;
                    }
                    Err(err) => {
                        last_decode_err = Some(err);
                        if attempt >= 2 || reconnect || stop.load(Ordering::Relaxed) {
                            break;
                        }
                        let next_prompt =
                            key_prompt::request_with_retry(profile, "", false, true, send, stop)?;
                        let Some(next_value) = next_prompt else {
                            break;
                        };
                        current_passphrase = next_value;
                    }
                }
            }
            let pem = match decoded_pem {
                Some(pem) => pem,
                None => {
                    return Err(last_decode_err
                        .unwrap_or_else(|| anyhow::anyhow!(crate::i18n::text("msg.1d4af5bf60a8fcdd"))));
                }
            };
            session.userauth_pubkey_memory(&profile.user, None, pem.as_str(), None)
        } else {
            if let Some(notice) = key_prompt::fido2_touch_notice_for_key(&key_path) {
                log_connect(log, notice);
                let _ = send.send(Event::Notice(notice.to_owned()));
            }
            let mut res = session.userauth_pubkey_file(
                &profile.user,
                None,
                &key_path,
                if current_passphrase.is_empty() {
                    None
                } else {
                    Some(current_passphrase.as_str())
                },
            );
            for _retry in 0..2 {
                if session.authenticated()
                    || reconnect
                    || stop.load(Ordering::Relaxed)
                    || !matches!(
                        res.as_ref().err().map(ssh2::Error::code),
                        Some(ssh2::ErrorCode::Session(-48 | -15))
                    )
                {
                    break;
                }
                let next_prompt =
                    key_prompt::request_with_retry(profile, "", false, true, send, stop)?;
                let Some(next_value) = next_prompt else {
                    break;
                };
                current_passphrase = next_value;
                res = session.userauth_pubkey_file(
                    &profile.user,
                    None,
                    &key_path,
                    if current_passphrase.is_empty() {
                        None
                    } else {
                        Some(current_passphrase.as_str())
                    },
                );
            }
            res
        };
        emit_userauth_banner_once(&session, &mut banner_emitted, log, send);
        let after_key_methods = if !session.authenticated() {
            session
                .auth_methods(&profile.user)
                .ok()
                .map(str::to_owned)
        } else {
            None
        };
        let is_partial_success = !session.authenticated()
            && (attempt_result.is_ok()
                || detect_auth_chain(initial_methods.as_deref(), after_key_methods.as_deref())
                    .is_some());
        if is_partial_success {
            if !current_passphrase.is_empty() {
                accepted_passphrase = Some(current_passphrase.clone());
                let _ = send.send(Event::PassphraseAccepted);
            }
            attempt_result = Ok(());
            log_connect(log, "Publickey partial success; continuing auth chain.");
        }
        if session.authenticated() && !current_passphrase.is_empty() {
            accepted_passphrase = Some(current_passphrase);
            let _ = send.send(Event::PassphraseAccepted);
        } else if !session.authenticated() && !password.is_empty() {
            if server_offers("password", after_key_methods.as_deref()) {
                authentication = Authentication::Password;
                match session.userauth_password(&profile.user, password) {
                    Ok(()) if session.authenticated() => {
                        let pw = Zeroizing::new(password.to_owned());
                        accepted_password = Some(pw.clone());
                        let _ = send.send(Event::PasswordAccepted {
                            profile: profile.clone(),
                            password: pw,
                        });
                        attempt_result = Ok(());
                    }
                    Ok(()) => {
                        attempt_result = Ok(());
                    }
                    Err(error) => {
                        supplied_password_rejected = true;
                        if !transient_ssh(&error) {
                            let _ = send.send(Event::AuthRejected {
                                profile: profile.clone(),
                            });
                        }
                        attempt_result = Err(error);
                    }
                }
            }
        }
        attempt_result
    } else if !password.is_empty() {
        authentication = Authentication::Password;
        let res = session.userauth_password(&profile.user, password);
        if res.is_ok() && session.authenticated() {
            let pw = Zeroizing::new(password.to_owned());
            accepted_password = Some(pw.clone());
            let _ = send.send(Event::PasswordAccepted {
                profile: profile.clone(),
                password: pw,
            });
        } else if let Err(error) = &res {
            supplied_password_rejected = true;
            if !transient_ssh(error) {
                let _ = send.send(Event::AuthRejected {
                    profile: profile.clone(),
                });
            }
        }
        res
    } else if server_offers("publickey", initial_methods.as_deref()) {
        let mut res = if preferred_agent_tried {
            Err(preferred_agent_last_err.unwrap_or_else(|| {
                ssh2::Error::new(
                    ssh2::ErrorCode::Session(-18),
                    crate::i18n::text("msg.ad39ee5715d9a0e0"),
                )
            }))
        } else {
            let configured_keys = crate::ssh_config::lookup(
                profile.host.trim().trim_matches(['[', ']']),
            )
            .identity_files;
            let res = authenticate_agent_capped(
                &session,
                &profile.user,
                agent_socket,
                &configured_keys,
                MAX_AUTO_AGENT_KEYS,
                send,
                log,
            );
            emit_userauth_banner_once(&session, &mut banner_emitted, log, send);
            res
        };
        if !session.authenticated() {
            let after_agent_methods = if preferred_agent_tried {
                None
            } else {
                session
                    .auth_methods(&profile.user)
                    .ok()
                    .map(str::to_owned)
            };
            if detect_auth_chain(initial_methods.as_deref(), after_agent_methods.as_deref())
                .is_some()
            {
                res = Ok(());
                log_connect(log, "Agent publickey partial success; continuing auth chain.");
            } else if !res.as_ref().err().is_some_and(transient_ssh) {
                if let Some(key_res) = try_default_pubkey_files(&session, profile, send, log) {
                    authentication = Authentication::Key;
                    let after_default_methods = session
                        .auth_methods(&profile.user)
                        .ok()
                        .map(str::to_owned);
                    if !session.authenticated()
                        && detect_auth_chain(
                            initial_methods.as_deref(),
                            after_default_methods.as_deref(),
                        )
                        .is_some()
                    {
                        res = Ok(());
                        log_connect(log, "Default key partial success; continuing auth chain.");
                    } else {
                        res = key_res;
                    }
                }
            }
        }
        res
    } else {
        Ok(())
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
        let mut password_attempts: u8 = 0;
        let mut interactive_attempts: u8 = 0;
        let mut totp_auto_attempted = false;
        let mut previous_methods = String::new();
        let mut last_error: Option<anyhow::Error> = None;
        for _round in 0..MAX_AUTH_ROUNDS {
            if session.authenticated() {
                break;
            }
            if stop.load(Ordering::Relaxed) {
                bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
            }
            let methods = match session.auth_methods(&profile.user) {
                Ok(methods) => methods,
                Err(error) if transient_ssh(&error) => return Err(error.into()),
                Err(_) => "",
            };
            emit_userauth_banner_once(&session, &mut banner_emitted, log, send);
            if !previous_methods.is_empty() && methods != previous_methods {
                password_attempts = 0;
                interactive_attempts = 0;
            }
            previous_methods = methods.to_string();
            match next_auth_step(
                &methods,
                hop,
                password_attempts >= MAX_INTERACTIVE_AUTH_ATTEMPTS,
                interactive_attempts >= MAX_INTERACTIVE_AUTH_ATTEMPTS,
            ) {
                AuthStep::KeyboardInteractive => {
                    authentication = Authentication::Interactive;
                    let mut prompt = Interactive {
                        source: AuthSource::Server,
                        host: format!("{}:{}", profile.host, profile.port),
                        send,
                        stop,
                        log,
                        failure: None,
                        rounds: 0,
                        single_secret: None,
                        secret_ineligible: false,
                        totp_enabled: profile.totp_enabled,
                        totp_secret: if profile.totp_enabled {
                            get_profile_totp_secret(profile)
                        } else {
                            None
                        },
                        totp_config: get_profile_totp_config(profile),
                        totp_attempted: totp_auto_attempted,
                        retry_notice: interactive_attempts > 0 || supplied_password_rejected,
                    };
                    let outcome = {
                        let _timeout = SessionTimeoutGuard::new(
                            &session,
                            INTERACTIVE_AUTH_TIMEOUT_MS,
                            DEFAULT_SESSION_TIMEOUT_MS,
                        );
                        session.userauth_keyboard_interactive(&profile.user, &mut prompt)
                    };
                    totp_auto_attempted = prompt.totp_attempted;
                    emit_userauth_banner_once(&session, &mut banner_emitted, log, send);
                    if let Some(message) = prompt.failure {
                        bail!("{message}");
                    }
                    match outcome {
                        Ok(()) => {
                            if session.authenticated() {
                                if let Some(secret) = prompt.single_secret.take() {
                                    accepted_password = Some(secret.clone());
                                    let _ = send.send(Event::PasswordAccepted {
                                        profile: profile.clone(),
                                        password: secret,
                                    });
                                }
                            } else {
                                interactive_attempts = interactive_attempts.saturating_add(1);
                            }
                        }
                        Err(error) => {
                            if transient_ssh(&error) {
                                return Err(error).context(crate::file_ops::LocalizedFileError(
                                    "msg.2b2fc1f4ae1a5c4c",
                                ));
                            }
                            let _ = send.send(Event::AuthRejected {
                                profile: profile.clone(),
                            });
                            interactive_attempts = interactive_attempts.saturating_add(1);
                            last_error = Some(
                                anyhow::Error::new(error).context(
                                    crate::file_ops::LocalizedFileError("msg.2b2fc1f4ae1a5c4c"),
                                ),
                            );
                        }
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
                        log,
                        failure: None,
                        rounds: 0,
                        single_secret: None,
                        secret_ineligible: false,
                        totp_enabled: false,
                        totp_secret: None,
                        totp_config: crate::ssh_totp::TotpConfig::default(),
                        totp_attempted: true,
                        retry_notice: false,
                    };
                    let instructions = if password_attempts > 0 || supplied_password_rejected {
                        crate::i18n::text("msg.80fa428cb9f34ae4")
                    } else {
                        crate::i18n::text("msg.761b074a58b74faf")
                    };
                    let mut answers = prompt.prompt(
                        &profile.user,
                        instructions,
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
                            accepted_password = Some(entered.clone());
                            send.send(Event::PasswordAccepted {
                                profile: profile.clone(),
                                password: entered,
                            })?;
                        }
                        Err(error) => {
                            if transient_ssh(&error) {
                                return Err(error.into());
                            }
                            let _ = send.send(Event::AuthRejected {
                                profile: profile.clone(),
                            });
                            password_attempts = password_attempts.saturating_add(1);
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
    session.set_keepalive(true, u32::from(keepalive));
    Ok(AuthOutcome {
        session,
        authentication,
        accepted_password,
        accepted_passphrase,
    })
}

fn apply_ssh_config_overrides(
    profile: &Session,
    resolved_config: &crate::ssh_config::HostConfig,
) -> Session {
    let mut effective = profile.clone();
    if let Some(hostname) = resolved_config.hostname.as_deref() {
        if !hostname.is_empty() && !hostname.starts_with('-') {
            effective.host = hostname.to_owned();
        }
    }
    if effective.user.is_empty() {
        if let Some(user) = resolved_config.user.as_deref() {
            effective.user = user.to_owned();
        }
    }
    if effective.jump.trim().is_empty() {
        if let Some(proxy_jump) = resolved_config.proxy_jump.as_deref() {
            let trimmed = proxy_jump.trim();
            if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("none") {
                effective.jump = trimmed.to_owned();
            }
        }
    }
    if effective.port == 22 || effective.port == 0 {
        if let Some(port) = resolved_config.port.filter(|&p| p > 0) {
            effective.port = port;
        }
    }
    effective
}

fn resolve_method_pref(configured: &str, supported: &[&str]) -> Option<String> {
    let configured = configured.trim();
    if configured.is_empty() || supported.is_empty() {
        return None;
    }
    let (prefix, list) = match configured.chars().next() {
        Some(ch @ ('+' | '-' | '^')) => (Some(ch), &configured[1..]),
        _ => (None, configured),
    };
    let names: Vec<&str> = list
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if names.is_empty() {
        return None;
    }
    let ordered: Vec<&str> = match prefix {
        Some('+') => {
            let mut out: Vec<&str> = supported.to_vec();
            for name in names {
                if supported.contains(&name) && !out.contains(&name) {
                    out.push(name);
                }
            }
            out
        }
        Some('^') => {
            let mut out = Vec::new();
            for name in names {
                if supported.contains(&name) && !out.contains(&name) {
                    out.push(name);
                }
            }
            for &alg in supported {
                if !out.contains(&alg) {
                    out.push(alg);
                }
            }
            out
        }
        Some('-') => supported
            .iter()
            .copied()
            .filter(|alg| !names.contains(alg))
            .collect(),
        _ => names
            .into_iter()
            .filter(|name| supported.contains(name))
            .collect(),
    };
    (!ordered.is_empty()).then(|| ordered.join(","))
}

fn apply_profile_algorithms(
    algorithms: &crate::session::Algorithms,
    allow_legacy: bool,
    session: &ssh2::Session,
) {
    for (methods, configured) in [
        (
            [ssh2::MethodType::CryptCs, ssh2::MethodType::CryptSc].as_slice(),
            &algorithms.ciphers,
        ),
        ([ssh2::MethodType::Kex].as_slice(), &algorithms.key_exchange),
        (
            [ssh2::MethodType::MacCs, ssh2::MethodType::MacSc].as_slice(),
            &algorithms.macs,
        ),
        (
            [ssh2::MethodType::HostKey].as_slice(),
            &algorithms.host_keys,
        ),
    ] {
        if configured.trim().is_empty() {
            continue;
        }
        for &method in methods {
            if let Ok(raw_supported) = session.supported_algs(method) {
                let supported = filter_supported_algs(method, &raw_supported, allow_legacy);
                if let Some(prefs) = resolve_method_pref(configured, &supported) {
                    let _ = session.method_pref(method, &prefs);
                }
            }
        }
    }
}

fn try_default_pubkey_files(
    session: &ssh2::Session,
    profile: &Session,
    send: &EventSender,
    log: Option<&crate::terminal_io::Output>,
) -> Option<std::result::Result<(), ssh2::Error>> {
    let mut candidates: Vec<PathBuf> = crate::ssh_config::lookup(
        profile.host.trim().trim_matches(['[', ']']),
    )
    .identity_files;
    if let Some(base) = directories::BaseDirs::new() {
        let ssh_dir = base.home_dir().join(".ssh");
        for name in ["id_ed25519", "id_ecdsa", "id_rsa"] {
            let path = ssh_dir.join(name);
            if !candidates.contains(&path) {
                candidates.push(path);
            }
        }
    }
    let mut last_result = None;
    for path in candidates.into_iter().filter(|p| p.is_file()).take(3) {
        if key_prompt::is_encrypted(&path).ok() != Some(false) {
            continue;
        }
        if let Some(notice) = key_prompt::fido2_touch_notice_for_key(&path) {
            log_connect(log, notice);
            let _ = send.send(Event::Notice(notice.to_owned()));
        }
        match session.userauth_pubkey_file(&profile.user, None, &path, None) {
            Ok(()) if session.authenticated() => return Some(Ok(())),
            Ok(()) => last_result = Some(Ok(())),
            Err(error) if transient_ssh(&error) => return Some(Err(error)),
            Err(error) => last_result = Some(Err(error)),
        }
    }
    last_result
}

#[cfg(windows)]
fn probe_windows_agent_pipe(path: Option<&Path>) -> std::result::Result<(), ssh2::Error> {
    #[link(name = "kernel32")]
    extern "system" {
        fn WaitNamedPipeW(lpNamedPipeName: *const u16, nTimeOut: u32) -> i32;
    }
    const NMPWAIT_NOWAIT: u32 = 1;
    const ERROR_FILE_NOT_FOUND: i32 = 2;
    const ERROR_SEM_TIMEOUT: i32 = 121;

    let pipe_name = match path {
        Some(custom) => {
            let text = custom.to_string_lossy();
            if !text.to_ascii_lowercase().starts_with(r"\\.\pipe\") {
                return Ok(());
            }
            text.into_owned()
        }
        None => r"\\.\pipe\openssh-ssh-agent".to_owned(),
    };
    let wide: Vec<u16> = pipe_name.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `wide` is a valid null-terminated UTF-16 pipe name buffer alive for the duration of `WaitNamedPipeW`.
    let rc = unsafe { WaitNamedPipeW(wide.as_ptr(), NMPWAIT_NOWAIT) };
    if rc != 0 {
        return Ok(());
    }
    match std::io::Error::last_os_error().raw_os_error() {
        Some(ERROR_SEM_TIMEOUT) => Ok(()),
        Some(ERROR_FILE_NOT_FOUND) => Err(ssh2::Error::new(
            ssh2::ErrorCode::Session(-39),
            "SSH agent pipe not found",
        )),
        _ => Ok(()),
    }
}

#[cfg(windows)]
pub(crate) fn windows_pageant_running() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;

    const PAGEANT_WIDE: [u16; 8] = [
        b'P' as u16,
        b'a' as u16,
        b'g' as u16,
        b'e' as u16,
        b'a' as u16,
        b'n' as u16,
        b't' as u16,
        0,
    ];
    // SAFETY: `PAGEANT_WIDE` is a static null-terminated UTF-16 string passed as read-only class and window title.
    let hwnd = unsafe { FindWindowW(PAGEANT_WIDE.as_ptr(), PAGEANT_WIDE.as_ptr()) };
    !hwnd.is_null()
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum AgentCandidate {
    Socket(Option<PathBuf>),
    #[cfg(any(windows, test))]
    WindowsPageant,
}

fn build_agent_candidates(
    path: Option<&Path>,
    discovered: &[crate::ssh_agent::DiscoveredAgent],
    windows_pageant_available: bool,
) -> Vec<AgentCandidate> {
    let mut candidates = Vec::new();
    if let Some(explicit) = path {
        candidates.push(AgentCandidate::Socket(Some(explicit.to_path_buf())));
        return candidates;
    }
    for entry in discovered {
        candidates.push(AgentCandidate::Socket(Some(entry.endpoint.clone())));
    }
    #[cfg(any(windows, test))]
    if windows_pageant_available {
        candidates.push(AgentCandidate::WindowsPageant);
    }
    #[cfg(not(any(windows, test)))]
    let _ = windows_pageant_available;
    if candidates.is_empty() {
        candidates.push(AgentCandidate::Socket(None));
    }
    candidates
}

fn authenticate_agent_capped(
    session: &ssh2::Session,
    username: &str,
    path: Option<&Path>,
    configured_keys: &[PathBuf],
    max_keys: usize,
    send: &EventSender,
    log: Option<&crate::terminal_io::Output>,
) -> std::result::Result<(), ssh2::Error> {
    let discovered = if path.is_none() {
        crate::ssh_agent::discover_agent_sockets(None)
    } else {
        Vec::new()
    };
    #[cfg(windows)]
    let pageant_available = path.is_none() && windows_pageant_running();
    #[cfg(not(windows))]
    let pageant_available = false;
    let candidates = build_agent_candidates(path, &discovered, pageant_available);

    let mut last_error = ssh2::Error::new(
        ssh2::ErrorCode::Session(-18),
        crate::i18n::text("msg.ad39ee5715d9a0e0"),
    );
    let mut tried_blobs: std::collections::HashSet<Vec<u8>> = std::collections::HashSet::new();
    let mut attempts = 0usize;

    for candidate in candidates {
        if attempts >= max_keys {
            break;
        }
        let identity_override: Option<PathBuf> = match candidate {
            AgentCandidate::Socket(socket_opt) => {
                #[cfg(windows)]
                if let Err(err) = probe_windows_agent_pipe(socket_opt.as_deref()) {
                    last_error = err;
                    continue;
                }
                socket_opt
            }
            #[cfg(any(windows, test))]
            AgentCandidate::WindowsPageant => {
                #[cfg(windows)]
                {
                    Some(PathBuf::new())
                }
                #[cfg(not(windows))]
                {
                    continue;
                }
            }
        };
        let mut agent = match session.agent() {
            Ok(agent) => agent,
            Err(err) => {
                last_error = err;
                continue;
            }
        };
        if let Some(sock) = identity_override.as_deref() {
            if let Err(err) = agent.set_identity_path(sock) {
                last_error = err;
                continue;
            }
        }
        if let Err(err) = agent.connect() {
            last_error = err;
            continue;
        }
        if let Err(err) = agent.list_identities() {
            last_error = err;
            continue;
        }
        let raw_identities = match agent.identities() {
            Ok(list) => list,
            Err(err) => {
                last_error = err;
                continue;
            }
        };
        let agent_entries: Vec<crate::ssh_agent::AgentIdentity> = raw_identities
            .iter()
            .map(|pk| crate::ssh_agent::AgentIdentity {
                key_type: ssh_blob_key_type(pk.blob()),
                wire_blob: pk.blob().to_vec(),
                comment: pk.comment().to_owned(),
                source_path: None,
            })
            .collect();
        let selected = crate::ssh_agent::select_identities(configured_keys, agent_entries, false);
        let ordered_blobs: Vec<Vec<u8>> = selected.into_iter().map(|id| id.wire_blob).collect();
        for blob in ordered_blobs {
            if attempts >= max_keys {
                break;
            }
            if !tried_blobs.insert(blob.clone()) {
                continue;
            }
            let Some(identity) = raw_identities.iter().find(|pk| pk.blob() == blob.as_slice()) else {
                continue;
            };
            let key_type = ssh_blob_key_type(identity.blob());
            if crate::ssh_agent::is_fido2_key_type(&key_type)
                || crate::ssh_agent::is_fido2_identity_line(identity.comment())
            {
                let notice = crate::ssh_agent::fido2_touch_notice();
                log_connect(log, notice);
                let _ = send.send(Event::Notice(notice.to_owned()));
            }
            attempts += 1;
            match agent.userauth(username, identity) {
                Ok(()) => return Ok(()),
                Err(error) if transient_ssh(&error) => return Err(error),
                Err(error) => last_error = error,
            }
        }
    }
    Err(last_error)
}

impl Worker<'_> {
    fn serve(&mut self, receive: &Receiver<Request>, scan: &mut live_scan::Pump) -> Result<()> {
        let initial = self.connect(false, true)?;
        if let Some(method) = initial.resolved_method {
            let _ = self.send.send(Event::ConnectMethodResolved(method));
        }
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
        let mut proc_poller = workspace::ProcMetricsPoller::new();
        if self.collect_metrics {
            if let Some(sftp) = transport.as_ref().and_then(|active| active.sftp.as_ref()) {
                if let Some(metrics) = proc_poller.poll_if_due(sftp, self.stop, false) {
                    let _ = self.send.send(Event::HostMetrics(metrics));
                }
            }
        }
        while !self.stop.load(Ordering::Relaxed) {
            let progress = scan.tick(transport.as_ref().map(|active| &active.session));
            let timeout = if progress {
                Duration::ZERO
            } else if scan.active() {
                Duration::from_millis(4)
            } else {
                Duration::from_millis(200)
            };
            let request = match receive.recv_timeout(timeout) {
                Ok(request) => request,
                Err(mpsc::RecvTimeoutError::Timeout) if scan.active() => continue,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if let Some(active) = &mut transport {
                        if active.keepalive_if_due().is_err() {
                            self.close_broken(&mut transport);
                        } else if self.collect_metrics {
                            if let Some(sftp) = active.sftp.as_ref() {
                                if let Some(metrics) =
                                    proc_poller.poll_if_due(sftp, self.stop, false)
                                {
                                    let _ = self.send.send(Event::HostMetrics(metrics));
                                }
                            }
                        }
                    }
                    continue;
                }
                Err(_) => break,
            };
            self.send.send(Event::Started(request.id))?;
            let mut reconnected = false;
            let result = self.run(&mut transport, &identity, &request, &mut reconnected);
            if reconnected {
                scan.disconnected();
                proc_poller.reset();
            }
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
        }
        Ok(())
    }

    fn run(
        &mut self,
        transport: &mut Option<Transport>,
        identity: &str,
        request: &Request,
        reconnected: &mut bool,
    ) -> Result<()> {
        const MAX_RETRIES: u8 = 5;
        for attempt in 0..=MAX_RETRIES {
            check_cancel(self.stop, &request.cancel)?;
            if transport.is_none() {
                if attempt > 1 {
                    let seconds = 1u8 << (attempt - 2).min(3);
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
                } else if attempt == 1 {
                    self.send.send(Event::Retrying {
                        id: request.id,
                        attempt,
                        seconds: 0,
                    })?;
                }
                match self.connect(true, true) {
                    Ok(connected) => {
                        *transport = Some(connected);
                        *reconnected = true;
                    }
                    Err(error) if attempt < MAX_RETRIES && transient(&error) => continue,
                    Err(error) => {
                        return Err(error
                            .context(crate::file_ops::LocalizedFileError("msg.2fa21fc970a72302")))
                    }
                }
                check_cancel(self.stop, &request.cancel)?;
            }
            let current = transport
                .as_mut()
                .context(crate::file_ops::LocalizedFileError("msg.de24698b323bc0a4"))?;
            let _retry_guard = AutoRetryGuard::enter(attempt > 0);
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
                        && attempt < MAX_RETRIES
                    {
                        continue;
                    }
                }
            }
            return result;
        }
        Err(anyhow::anyhow!(crate::file_ops::LocalizedFileError(
            "msg.2fa21fc970a72302"
        )))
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
        ssh2::ErrorCode::Session(-1 | -2 | -3 | -7 | -9 | -13 | -26 | -27 | -30 | -43 | -45)
            | ssh2::ErrorCode::SFTP(6 | 7)
    )
}

pub(crate) fn transient(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause.downcast_ref::<StallTimeout>().is_some()
            || cause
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
                        | UnexpectedEof
                        | NetworkUnreachable
                        | HostUnreachable
                        | NetworkDown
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

pub(crate) fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace("'", "'\"'\"'"))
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
    let lowered = String::from_utf8_lossy(stem).to_lowercase();
    lowered == "password"
        || lowered.ends_with(" password")
        || lowered.starts_with("password for ")
        || lowered.ends_with("'s password")
        || lowered.contains("пароль")
        || lowered.contains("passwort")
        || lowered.contains("mot de passe")
        || lowered.contains("contraseña")
        || lowered.contains("密码")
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

fn privileged_write_inner(path: &str, use_pty: bool) -> String {
    let stty_prefix = if use_pty { "stty -echo 2>/dev/null; " } else { "" };
    format!(
        "umask 077; \
         work=$(mktemp -d /tmp/.qz-save-XXXXXX 2>/dev/null || mktemp -d \"${{TMPDIR:-/tmp}}/.qz-save-XXXXXX\") || exit 74; \
         sibling=''; \
         trap 'rm -f -- \"$sibling\" \"$work/staged\" \"$work/expected\" \"$work/data\" 2>/dev/null; rmdir -- \"$work\" 2>/dev/null' EXIT; \
         recv() {{ \
           : > \"$work/data\" || return 1; \
           while IFS= read -r line; do \
             line=$(printf '%s' \"$line\" | tr -d '\\r'); \
             if [ \"$line\" = . ]; then \
               (base64 -d < \"$work/data\" > \"$1\" 2>/dev/null || base64 -D < \"$work/data\" > \"$1\" 2>/dev/null); \
               return $?; \
             fi; \
             printf '%s' \"$line\" >> \"$work/data\" || return 1; \
           done; \
           return 1; \
         }}; \
         {stty_prefix}printf '__QZ_SAVE_INPUT__'; \
         recv \"$work/staged\" && recv \"$work/expected\" || exit 74; \
         target={target}; \
         if [ -L \"$target\" ]; then \
           resolved=$(readlink -f -- \"$target\" 2>/dev/null); \
           [ -n \"$resolved\" ] || exit 74; \
           target=\"$resolved\"; \
         fi; \
         [ -f \"$target\" ] && [ ! -L \"$target\" ] || exit 74; \
         cmp -s -- \"$work/expected\" \"$target\" || exit 73; \
         owner=$(stat -c '%u:%g' -- \"$target\" 2>/dev/null || stat -f '%u:%g' -- \"$target\" 2>/dev/null || ls -nd -- \"$target\" 2>/dev/null | awk '{{print $3 \":\" $4}}'); \
         mode=$(stat -c '%a' -- \"$target\" 2>/dev/null || stat -f '%OLp' -- \"$target\" 2>/dev/null); \
         dir=$(dirname -- \"$target\"); \
         sibling=$(mktemp \"${{dir}}/.qz-edit-XXXXXX\" 2>/dev/null); \
         if [ -n \"$sibling\" ]; then \
           if cat -- \"$work/staged\" > \"$sibling\"; then \
             if [ -n \"$owner\" ]; then \
               current=$(stat -c '%u:%g' -- \"$sibling\" 2>/dev/null || stat -f '%u:%g' -- \"$sibling\" 2>/dev/null || ls -nd -- \"$sibling\" 2>/dev/null | awk '{{print $3 \":\" $4}}'); \
               if [ \"$owner\" != \"$current\" ]; then chown -- \"$owner\" \"$sibling\" 2>/dev/null || true; fi; \
             fi; \
             if [ -n \"$mode\" ]; then chmod -- \"$mode\" \"$sibling\" 2>/dev/null || true; fi; \
             chcon --reference=\"$target\" \"$sibling\" 2>/dev/null || true; \
             sync -- \"$sibling\" 2>/dev/null || sync 2>/dev/null || true; \
             cmp -s -- \"$work/expected\" \"$target\" || exit 73; \
             if mv -f -- \"$sibling\" \"$target\" 2>/dev/null; then \
               sibling=''; \
               exit 0; \
             fi; \
           fi; \
           rm -f -- \"$sibling\" 2>/dev/null; \
           sibling=''; \
         fi; \
         cmp -s -- \"$work/expected\" \"$target\" || exit 73; \
         cp -p -- \"$target\" \"$work/orig\" || exit 74; \
         if ! cat -- \"$work/staged\" > \"$target\"; then \
           cat -- \"$work/orig\" > \"$target\" 2>/dev/null || true; \
           exit 74; \
         fi; \
         sync -- \"$target\" 2>/dev/null || sync 2>/dev/null || true",
        stty_prefix = stty_prefix,
        target = shell_quote(path),
    )
}

pub(crate) fn privileged_write_command(
    path: &str,
    strategy: ElevationStrategy,
    account: &str,
) -> String {
    let use_pty = matches!(strategy, ElevationStrategy::Doas | ElevationStrategy::Su);
    let quoted_inner = shell_quote(&privileged_write_inner(path, use_pty));
    let account_arg = if account == "root" {
        "root".to_owned()
    } else {
        shell_quote(account)
    };
    match strategy {
        ElevationStrategy::DirectRoot => format!("/bin/sh -c {quoted_inner}"),
        ElevationStrategy::SudoNoPass => {
            if account == "root" {
                format!("/bin/sh -c {}", shell_quote(&format!("exec sudo -n /bin/sh -c {quoted_inner}")))
            } else {
                format!(
                    "/bin/sh -c {}",
                    shell_quote(&format!("exec sudo -n -u {account_arg} /bin/sh -c {quoted_inner}"))
                )
            }
        }
        ElevationStrategy::SudoSessionPassword | ElevationStrategy::SudoStdin => {
            if account == "root" {
                format!(
                    "/bin/sh -c {}",
                    shell_quote(&format!("exec sudo -k -S -p '' /bin/sh -c {quoted_inner}"))
                )
            } else {
                format!(
                    "/bin/sh -c {}",
                    shell_quote(&format!(
                        "exec sudo -k -S -p '' -u {account_arg} /bin/sh -c {quoted_inner}"
                    ))
                )
            }
        }
        ElevationStrategy::Doas => {
            let cmd = if account == "root" {
                format!("stty -echo 2>/dev/null; printf '__QZ_ROOT_READY__'; LC_ALL=C exec doas /bin/sh -c {quoted_inner}")
            } else {
                format!("stty -echo 2>/dev/null; printf '__QZ_ROOT_READY__'; LC_ALL=C exec doas -u {account_arg} /bin/sh -c {quoted_inner}")
            };
            format!("/bin/sh -c {}", shell_quote(&cmd))
        }
        ElevationStrategy::Su => {
            let cmd = format!(
                "stty -echo || exit 1; printf '__QZ_ROOT_READY__'; LC_ALL=C exec su -s /bin/sh {account_arg} -c {quoted_inner} 2>/dev/null || LC_ALL=C exec su {account_arg} -c {quoted_inner}"
            );
            format!("/bin/sh -c {}", shell_quote(&cmd))
        }
    }
}

pub(crate) fn privileged_read_inner(path: &str) -> String {
    format!(
        "target={target}; \
         if [ -L \"$target\" ]; then \
           resolved=$(readlink -f -- \"$target\" 2>/dev/null); \
           [ -n \"$resolved\" ] || exit 74; \
           target=\"$resolved\"; \
         fi; \
         [ -f \"$target\" ] && [ ! -L \"$target\" ] || exit 74; \
         size=$(wc -c < \"$target\" 2>/dev/null | tr -d ' '); \
         [ -n \"$size\" ] && [ \"$size\" -le 4194304 ] || exit 75; \
         cat -- \"$target\"",
        target = shell_quote(path),
    )
}



const ALTERNATE_RAW_CHUNK_BYTES: usize = 180;

pub(crate) fn write_alternate_payload(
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

pub(crate) fn short_sibling_path(path: &str, prefix: &str) -> Result<String> {
    let parent = crate::files::remote_parent(path);
    let mut random = [0u8; 6];
    rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut random);
    let hex: String = random.iter().map(|b| format!("{b:02x}")).collect();
    crate::files::remote_child(&parent, &format!("{prefix}{hex}"))
}

fn is_sftp_permission_denied(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<ssh2::Error>()
            .is_some_and(|e| matches!(e.code(), ssh2::ErrorCode::SFTP(3)))
    })
}

fn is_sftp_perm_or_failure(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<ssh2::Error>()
            .is_some_and(|e| matches!(e.code(), ssh2::ErrorCode::SFTP(3 | 4)))
    })
}

fn apply_best_effort_stat(file: &mut ssh2::File, attributes: &ssh2::FileStat) -> Result<()> {
    if let Some(perm) = attributes.perm {
        let mut mode_stat = empty_stat();
        mode_stat.perm = Some(perm & 0o7777);
        if let Err(err) = file.setstat(mode_stat) {
            if matches!(err.code(), ssh2::ErrorCode::SFTP(8)) {
                let mut basic = empty_stat();
                basic.perm = Some(perm & 0o777);
                let _ = file.setstat(basic);
            } else if (perm & 0o7000) != 0
                && matches!(err.code(), ssh2::ErrorCode::SFTP(3 | 4))
            {
                let mut basic = empty_stat();
                basic.perm = Some(perm & 0o777);
                file.setstat(basic)?;
            } else {
                return Err(err.into());
            }
        }
    }
    if let Ok(current) = file.stat() {
        if current.gid != attributes.gid && attributes.gid.is_some() {
            let mut gid_stat = empty_stat();
            gid_stat.gid = attributes.gid;
            let _ = file.setstat(gid_stat);
        }
        if current.uid != attributes.uid && attributes.uid.is_some() {
            let mut uid_stat = empty_stat();
            uid_stat.uid = attributes.uid;
            let _ = file.setstat(uid_stat);
        }
    }
    Ok(())
}

fn atomic_write_text(
    sftp: &Sftp,
    path: &str,
    text: &str,
    original: &str,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<()> {
    let attributes = sftp.lstat(Path::new(path))?;
    if !attributes.is_file() {
        bail!(crate::file_ops::LocalizedFileError("msg.582f2f916f8ef4f9"));
    }
    let temporary = short_sibling_path(path, ".qz-edit-")?;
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
        apply_best_effort_stat(&mut file, &attributes)?;
        let synced = file.fsync();
        let closed = file.close();
        if let Err(error) = synced {
            if error.code() != ssh2::ErrorCode::SFTP(8) {
                return Err(error.into());
            }
        }
        closed?;
        check_cancel(stop, cancel)?;
        if read_text_cancellable(sftp, path, stop, cancel)? != original {
            bail!(crate::file_ops::LocalizedFileError("msg.296add800f3c01e5"));
        }
        match sftp.rename(
            Path::new(&temporary),
            Path::new(path),
            Some(RenameFlags::OVERWRITE | RenameFlags::ATOMIC | RenameFlags::NATIVE),
        ) {
            Ok(()) => Ok(()),
            Err(err) if err.code() == ssh2::ErrorCode::SFTP(8) => {
                let backup = short_sibling_path(path, ".qz-bak-")?;
                sftp.rename(Path::new(path), Path::new(&backup), Some(RenameFlags::empty()))?;
                let publication = (|| -> Result<()> {
                    if !sftp.lstat(Path::new(&backup))?.is_file() {
                        bail!(crate::file_ops::LocalizedFileError("msg.296add800f3c01e5"));
                    }
                    if read_text_cancellable(sftp, &backup, stop, cancel)? != original {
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
                match publication {
                    Ok(()) => {
                        let _ = sftp.unlink(Path::new(&backup));
                        Ok(())
                    }
                    Err(error) => {
                        if sftp
                            .rename(Path::new(&backup), Path::new(path), Some(RenameFlags::empty()))
                            .is_err()
                        {
                            return Err(error
                                .context(crate::tr_format!("msg.0e772a52bcd66da9", path = backup)));
                        }
                        Err(error)
                    }
                }
            }
            Err(err) => Err(err.into()),
        }
    })();
    if result.is_err() {
        let _ = sftp.unlink(Path::new(&temporary));
    }
    result
}

#[allow(dead_code)]
fn inplace_write_text(
    sftp: &Sftp,
    path: &str,
    text: &str,
    original: &str,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<()> {
    check_cancel(stop, cancel)?;
    if read_text_cancellable(sftp, path, stop, cancel)? != original {
        bail!(crate::file_ops::LocalizedFileError("msg.402a437ce6a1ef86"));
    }
    let backup_dir = "/tmp/.qz-edit-backup";
    let _ = sftp.mkdir(Path::new(backup_dir), 0o700);
    let mut digest = Sha256::new();
    digest.update(path.as_bytes());
    let backup_path = format!("{backup_dir}/{:x}.bak", digest.finalize());
    {
        let mut bak = sftp.open_mode(
            Path::new(&backup_path),
            OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::TRUNCATE,
            0o600,
            OpenType::File,
        )?;
        for chunk in original.as_bytes().chunks(65536) {
            check_cancel(stop, cancel)?;
            bak.write_all(chunk)?;
        }
        let _ = bak.fsync();
        bak.close()?;
    }
    let write_res = (|| -> Result<()> {
        let mut file = sftp.open_mode(
            Path::new(path),
            OpenFlags::WRITE | OpenFlags::TRUNCATE,
            0o644,
            OpenType::File,
        )?;
        for chunk in text.as_bytes().chunks(65536) {
            check_cancel(stop, cancel)?;
            file.write_all(chunk)?;
        }
        let synced = file.fsync();
        let closed = file.close();
        if let Err(error) = synced {
            if error.code() != ssh2::ErrorCode::SFTP(8) {
                return Err(error.into());
            }
        }
        closed?;
        Ok(())
    })();
    if write_res.is_err() {
        if let Ok(mut restore) = sftp.open_mode(
            Path::new(path),
            OpenFlags::WRITE | OpenFlags::TRUNCATE,
            0o644,
            OpenType::File,
        ) {
            let _ = restore.write_all(original.as_bytes());
            let _ = restore.fsync();
            let _ = restore.close();
        }
        return write_res;
    }
    let _ = sftp.unlink(Path::new(&backup_path));
    Ok(())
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
    let _blocking = BlockingGuard::nonblocking(session);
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

fn read_text_cancellable(
    sftp: &Sftp,
    path: &str,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<String> {
    check_cancel(stop, cancel)?;
    let stat = sftp.stat(Path::new(path))?;
    if !stat.is_file() {
        bail!(crate::file_ops::LocalizedFileError("msg.582f2f916f8ef4f9"));
    }
    if stat.size.unwrap_or(0) > 4 * 1024 * 1024 {
        bail!(crate::file_ops::LocalizedFileError("msg.4d67a7eba3ad539d"));
    }
    let mut file = sftp.open(Path::new(path))?;
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 32 * 1024];
    loop {
        check_cancel(stop, cancel)?;
        let n = file.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        if bytes.len() + n > 4 * 1024 * 1024 {
            bail!(crate::file_ops::LocalizedFileError("msg.4d67a7eba3ad539d"));
        }
        if chunk[..n].contains(&0) {
            bail!(crate::file_ops::LocalizedFileError("msg.c0e59774d0316df6"));
        }
        bytes.extend_from_slice(&chunk[..n]);
    }
    let text = String::from_utf8(bytes)
        .map_err(|e| anyhow::Error::new(std::io::Error::new(std::io::ErrorKind::InvalidData, e)))?;
    Ok(text)
}

fn bounded_channel_output_with_stderr(
    session: &ssh2::Session,
    channel: &mut ssh2::Channel,
    stop: &AtomicBool,
    cancel: &AtomicBool,
    budget: usize,
    capture_stdout: bool,
) -> Result<(i32, Vec<u8>, String)> {
    let _blocking = BlockingGuard::nonblocking(session);
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut total = 0usize;
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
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
                        } else if stream == 1 && n > 0 {
                            stderr.extend_from_slice(&buffer[..n]);
                            if stderr.len() > 4096 {
                                let excess = stderr.len() - 4096;
                                stderr.drain(..excess);
                            }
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
    let stderr_text = String::from_utf8_lossy(&stderr).trim().to_owned();
    result.map(|status| (status, stdout, stderr_text))
}

fn bounded_channel_status_with_stderr(
    session: &ssh2::Session,
    channel: &mut ssh2::Channel,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<(i32, String)> {
    bounded_channel_output_with_stderr(session, channel, stop, cancel, 1024 * 1024, false)
        .map(|(status, _, stderr)| (status, stderr))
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
    let result = bounded_channel_output_with_stderr(session, &mut channel, stop, cancel, budget, true);
    if result.is_err() {
        let blocking = session.is_blocking();
        session.set_blocking(false);
        drop(channel);
        session.set_blocking(blocking);
        return result.map(|(_, bytes, _)| bytes);
    }
    let (status, bytes, stderr) = result?;
    if status != 0 {
        let base = crate::tr_format!("msg.8b6137cc717eb467", status = status);
        if stderr.is_empty() {
            bail!(base);
        }
        bail!("{base}: {stderr}");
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
    let result = bounded_channel_status_with_stderr(session, &mut channel, stop, cancel);
    if result.is_err() {
        let blocking = session.is_blocking();
        session.set_blocking(false);
        drop(channel);
        session.set_blocking(blocking);
        return result.map(|_| ());
    }
    let (status, stderr) = result?;
    if status != 0 {
        let base = crate::tr_format!("msg.4b9857360a1da0c7", status = status);
        if stderr.is_empty() {
            bail!(base);
        }
        bail!("{base}: {stderr}");
    }
    Ok(())
}

fn cancelled_request(stop: &AtomicBool, request: &Request) -> bool {
    stop.load(Ordering::Relaxed) || request.cancel.load(Ordering::Relaxed)
}

pub(crate) fn sanitize_stderr(raw: &str, secret: Option<&str>) -> String {
    let cleaned = if let Some(secret) = secret.filter(|s| !s.is_empty()) {
        raw.replace(secret, "***")
    } else {
        raw.to_owned()
    };
    cleaned
        .chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .collect::<String>()
        .trim()
        .chars()
        .take(512)
        .collect()
}

fn remote_is_uid_zero(
    transport: &mut Transport,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> bool {
    if let Some(cached) = transport.remote_uid_zero {
        return cached;
    }
    let is_root = read_file_command(&transport.session, "/bin/sh -c 'id -u'", stop, cancel, 1024)
        .ok()
        .is_some_and(|out| String::from_utf8_lossy(&out).trim() == "0");
    transport.remote_uid_zero = Some(is_root);
    is_root
}

pub(crate) fn validate_editor_bytes(bytes: Vec<u8>) -> Result<String> {
    if bytes.len() > 4 * 1024 * 1024 {
        bail!(crate::file_ops::LocalizedFileError("msg.4d67a7eba3ad539d"));
    }
    if bytes.contains(&0) {
        bail!(crate::file_ops::LocalizedFileError("msg.c0e59774d0316df6"));
    }
    String::from_utf8(bytes)
        .map_err(|e| anyhow::Error::new(std::io::Error::new(std::io::ErrorKind::InvalidData, e)))
}

fn run_nonblocking_stdin_command(
    session: &ssh2::Session,
    command: &str,
    stdin_payload: Option<&[u8]>,
    stop: &AtomicBool,
    cancel: &AtomicBool,
    budget: usize,
) -> Result<(i32, Vec<u8>, String)> {
    let mut channel = session.channel_session()?;
    channel.exec(command)?;
    let _blocking = BlockingGuard::nonblocking(session);
    let deadline = Instant::now() + Duration::from_secs(45);
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut total = 0usize;
    let mut buffer = [0u8; 8192];
    let mut write_offset = 0usize;
    let payload = stdin_payload.unwrap_or(&[]);
    let mut eof_sent = false;
    let result = (|| -> Result<i32> {
        loop {
            check_cancel(stop, cancel)?;
            if Instant::now() >= deadline {
                bail!(crate::file_ops::LocalizedFileError("msg.0c385e47419c1cc3"));
            }
            let mut progress = false;
            if write_offset < payload.len() {
                match channel.write(&payload[write_offset..]) {
                    Ok(0) => {}
                    Ok(n) => {
                        write_offset += n;
                        progress = true;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(e) => return Err(e.into()),
                }
            } else if !eof_sent {
                match channel.send_eof() {
                    Ok(()) => {
                        eof_sent = true;
                        progress = true;
                    }
                    Err(e) if e.code() == ssh2::ErrorCode::Session(-37) => {}
                    Err(_) => {
                        eof_sent = true;
                    }
                }
            }
            for stream in 0..=1 {
                let read = if stream == 0 {
                    channel.read(&mut buffer)
                } else {
                    channel.stderr().read(&mut buffer)
                };
                match read {
                    Ok(0) => {}
                    Ok(n) => {
                        total += n;
                        if total > budget {
                            bail!(crate::file_ops::LocalizedFileError("msg.4d67a7eba3ad539d"));
                        }
                        if stream == 0 {
                            stdout.extend_from_slice(&buffer[..n]);
                        } else {
                            stderr.extend_from_slice(&buffer[..n]);
                            if stderr.len() > 4096 {
                                let excess = stderr.len() - 4096;
                                stderr.drain(..excess);
                            }
                        }
                        progress = true;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(e) => return Err(e.into()),
                }
            }
            if channel.eof() && !progress {
                break;
            }
            if !progress {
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
                Err(e) if e.code() == ssh2::ErrorCode::Session(-37) => {
                    thread::sleep(Duration::from_millis(2));
                }
                Err(e) => return Err(e.into()),
            }
        }
        Ok(channel.exit_status()?)
    })();
    if result.is_err() {
        let _ = channel.close();
    }
    let stderr_text = String::from_utf8_lossy(&stderr).trim().to_owned();
    result.map(|status| (status, stdout, stderr_text))
}

fn read_text_privileged(
    transport: &mut Transport,
    path: &str,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<String> {
    let inner = shell_quote(&privileged_read_inner(path));
    let budget = 4 * 1024 * 1024 + 65536;
    if remote_is_uid_zero(transport, stop, cancel) {
        let cmd = format!("/bin/sh -c {inner}");
        let (status, stdout, stderr) =
            run_nonblocking_stdin_command(&transport.session, &cmd, None, stop, cancel, budget)?;
        if status == 0 {
            return validate_editor_bytes(stdout);
        }
        if status == 75 {
            bail!(crate::file_ops::LocalizedFileError("msg.4d67a7eba3ad539d"));
        }
        let detail = sanitize_stderr(&stderr, None);
        if !detail.is_empty() {
            bail!("{detail}");
        }
    }
    let sudo_n = format!("/bin/sh -c {}", shell_quote(&format!("exec sudo -n /bin/sh -c {inner}")));
    if let Ok((status, stdout, _)) =
        run_nonblocking_stdin_command(&transport.session, &sudo_n, None, stop, cancel, budget)
    {
        if status == 0 {
            return validate_editor_bytes(stdout);
        }
        if status == 75 {
            bail!(crate::file_ops::LocalizedFileError("msg.4d67a7eba3ad539d"));
        }
    }
    if let Some(session_pw) = transport.session_password.clone() {
        if !transport.session_sudo_rejected && !session_pw.contains(['\n', '\r', '\0']) {
            let sudo_s = format!(
                "/bin/sh -c {}",
                shell_quote(&format!("exec sudo -k -S -p '' /bin/sh -c {inner}"))
            );
            let mut input = Zeroizing::new(session_pw.as_bytes().to_vec());
            input.push(b'\n');
            if let Ok((status, stdout, _)) = run_nonblocking_stdin_command(
                &transport.session,
                &sudo_s,
                Some(&input),
                stop,
                cancel,
                budget,
            ) {
                if status == 0 {
                    return validate_editor_bytes(stdout);
                }
                if status == 75 {
                    bail!(crate::file_ops::LocalizedFileError("msg.4d67a7eba3ad539d"));
                }
                if status != 74 {
                    transport.session_sudo_rejected = true;
                }
            }
        }
    }
    bail!(crate::file_ops::LocalizedFileError("msg.e226a01936611c5e"))
}

fn write_all_nonblocking(
    channel: &mut ssh2::Channel,
    data: &[u8],
    stop: &AtomicBool,
    cancel: &AtomicBool,
    deadline: Instant,
    stderr_buf: &mut Vec<u8>,
    stdout_buf: &mut Vec<u8>,
) -> Result<()> {
    let mut offset = 0usize;
    let mut drain = [0u8; 4096];
    while offset < data.len() {
        check_cancel(stop, cancel)?;
        if Instant::now() >= deadline {
            bail!(crate::file_ops::LocalizedFileError("msg.0c385e47419c1cc3"));
        }
        loop {
            match channel.read(&mut drain) {
                Ok(0) => break,
                Ok(n) => {
                    stdout_buf.extend_from_slice(&drain[..n]);
                    if stdout_buf.len() > 8192 {
                        let excess = stdout_buf.len() - 8192;
                        stdout_buf.drain(..excess);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e.into()),
            }
        }
        loop {
            match channel.stderr().read(&mut drain) {
                Ok(0) => break,
                Ok(n) => {
                    stderr_buf.extend_from_slice(&drain[..n]);
                    if stderr_buf.len() > 4096 {
                        let excess = stderr_buf.len() - 4096;
                        stderr_buf.drain(..excess);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => break,
            }
        }
        match channel.write(&data[offset..]) {
            Ok(0) => thread::sleep(Duration::from_millis(2)),
            Ok(written) => offset += written,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(2));
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

fn run_privileged_write_attempt(
    session: &ssh2::Session,
    command: &str,
    use_pty: bool,
    password: Option<&str>,
    text: &str,
    original: &str,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<(i32, String)> {
    let mut channel = session.channel_session()?;
    if use_pty {
        channel.request_pty("xterm", None, Some((80, 24, 0, 0)))?;
    }
    channel.exec(command)?;
    let _blocking = BlockingGuard::nonblocking(session);
    let deadline = Instant::now() + Duration::from_secs(45);
    let mut stdout_buf = Vec::new();
    let mut stderr_buf = Vec::new();
    let mut read_buf = [0u8; 4096];

    let wait_for = |channel: &mut ssh2::Channel,
                    stdout_buf: &mut Vec<u8>,
                    stderr_buf: &mut Vec<u8>,
                    predicate: &dyn Fn(&[u8]) -> bool|
     -> Result<bool> {
        let mut chunk = [0u8; 256];
        loop {
            check_cancel(stop, cancel)?;
            if Instant::now() >= deadline {
                bail!(crate::file_ops::LocalizedFileError("msg.0c385e47419c1cc3"));
            }
            let mut got_data = false;
            match channel.read(&mut chunk) {
                Ok(0) => {}
                Ok(n) => {
                    stdout_buf.extend_from_slice(&chunk[..n]);
                    got_data = true;
                    if predicate(stdout_buf) {
                        return Ok(true);
                    }
                    if stdout_buf.len() > 64 * 1024 {
                        return Ok(false);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e.into()),
            }
            match channel.stderr().read(&mut chunk) {
                Ok(0) => {}
                Ok(n) => {
                    stderr_buf.extend_from_slice(&chunk[..n]);
                    if stderr_buf.len() > 4096 {
                        let excess = stderr_buf.len() - 4096;
                        stderr_buf.drain(..excess);
                    }
                    got_data = true;
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(_) => {}
            }
            if channel.eof() && !got_data {
                return Ok(false);
            }
            if !got_data {
                thread::sleep(Duration::from_millis(2));
            }
        }
    };

    let outcome = (|| -> Result<i32> {
        if use_pty {
            if let Some(pw) = password {
                if wait_for(&mut channel, &mut stdout_buf, &mut stderr_buf, &root_prompt_ready)? {
                    let mut line = Zeroizing::new(pw.as_bytes().to_vec());
                    line.push(b'\n');
                    write_all_nonblocking(
                        &mut channel,
                        &line,
                        stop,
                        cancel,
                        deadline,
                        &mut stderr_buf,
                        &mut stdout_buf,
                    )?;
                    stdout_buf.clear();
                }
            }
        } else if let Some(pw) = password {
            let mut line = Zeroizing::new(pw.as_bytes().to_vec());
            line.push(b'\n');
            write_all_nonblocking(
                &mut channel,
                &line,
                stop,
                cancel,
                deadline,
                &mut stderr_buf,
                &mut stdout_buf,
            )?;
        }

        let ready_for_payload = wait_for(&mut channel, &mut stdout_buf, &mut stderr_buf, &|buf| {
            buf.windows(b"__QZ_SAVE_INPUT__".len())
                .any(|w| w == b"__QZ_SAVE_INPUT__")
        })?;
        if ready_for_payload {
            write_alternate_payload([text, original], stop, cancel, |line| {
                write_all_nonblocking(
                    &mut channel,
                    line,
                    stop,
                    cancel,
                    deadline,
                    &mut stderr_buf,
                    &mut stdout_buf,
                )
            })?;
            if !use_pty {
                loop {
                    match channel.send_eof() {
                        Ok(()) => break,
                        Err(e) if e.code() == ssh2::ErrorCode::Session(-37) => {
                            check_cancel(stop, cancel)?;
                            thread::sleep(Duration::from_millis(2));
                        }
                        Err(_) => break,
                    }
                }
            }
        }

        let mut total = 0usize;
        loop {
            check_cancel(stop, cancel)?;
            if Instant::now() >= deadline {
                bail!(crate::file_ops::LocalizedFileError("msg.0c385e47419c1cc3"));
            }
            let mut got = false;
            match channel.read(&mut read_buf) {
                Ok(0) => {}
                Ok(n) => {
                    total += n;
                    if total > 1024 * 1024 {
                        bail!(crate::file_ops::LocalizedFileError("msg.9c542509774e0786"));
                    }
                    stdout_buf.extend_from_slice(&read_buf[..n]);
                    if stdout_buf.len() > 4096 {
                        let excess = stdout_buf.len() - 4096;
                        stdout_buf.drain(..excess);
                    }
                    got = true;
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e.into()),
            }
            match channel.stderr().read(&mut read_buf) {
                Ok(0) => {}
                Ok(n) => {
                    stderr_buf.extend_from_slice(&read_buf[..n]);
                    if stderr_buf.len() > 4096 {
                        let excess = stderr_buf.len() - 4096;
                        stderr_buf.drain(..excess);
                    }
                    got = true;
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(_) => {}
            }
            if channel.eof() && !got {
                break;
            }
            if !got {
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
                Err(e) if e.code() == ssh2::ErrorCode::Session(-37) => {
                    thread::sleep(Duration::from_millis(2));
                }
                Err(e) => return Err(e.into()),
            }
        }
        Ok(channel.exit_status()?)
    })();
    if outcome.is_err() {
        let _ = channel.close();
    }
    let diag_raw = if !stderr_buf.is_empty() {
        String::from_utf8_lossy(&stderr_buf).into_owned()
    } else if use_pty {
        let text = String::from_utf8_lossy(&stdout_buf);
        text.rsplit("__QZ_ROOT_READY__")
            .next()
            .unwrap_or(&text)
            .to_owned()
    } else {
        String::new()
    };
    let diag = sanitize_stderr(&diag_raw, password);
    outcome.map(|status| (status, diag))
}

fn execute_write_text(
    transport: &mut Transport,
    path: &str,
    text: &str,
    original: &str,
    password: Option<&(String, Zeroizing<String>)>,
    request_id: u64,
    send: &EventSender,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<()> {
    if text.len() > 4 * 1024 * 1024 {
        bail!(crate::file_ops::LocalizedFileError("msg.116cbc28dfd2b361"));
    }
    let mut target_path = path.to_owned();
    let mut try_sftp = false;
    if let Some(sftp) = transport.sftp.as_ref() {
        match sftp.lstat(Path::new(path)) {
            Ok(meta) if meta.is_file() => {
                try_sftp = true;
            }
            Ok(meta) if meta.file_type().is_symlink() => {
                let canonical = remote_string(sftp.realpath(Path::new(path))?)?;
                let target_meta = sftp.stat(Path::new(&canonical))?;
                if !target_meta.is_file() {
                    bail!(crate::file_ops::LocalizedFileError("msg.582f2f916f8ef4f9"));
                }
                target_path = canonical;
                try_sftp = true;
            }
            Ok(_) => {
                bail!(crate::file_ops::LocalizedFileError("msg.582f2f916f8ef4f9"));
            }
            Err(err) if matches!(err.code(), ssh2::ErrorCode::SFTP(3 | 4)) => {
                try_sftp = false;
            }
            Err(err) => return Err(err.into()),
        }
    }

    if try_sftp {
        let sftp = transport
            .sftp
            .as_ref()
            .context(crate::file_ops::LocalizedFileError("msg.407c000658e77010"))?;
        match read_text_cancellable(sftp, &target_path, stop, cancel) {
            Ok(current) if current != original => {
                bail!(crate::file_ops::LocalizedFileError("msg.402a437ce6a1ef86"));
            }
            Ok(_) => {
                match atomic_write_text(sftp, &target_path, text, original, stop, cancel) {
                    Ok(()) => {
                        send.send(Event::TextSaved(path.to_owned()))?;
                        return Ok(());
                    }
                    Err(err) if is_sftp_permission_denied(&err) => {}
                    Err(err) => return Err(err),
                }
            }
            Err(err) if is_sftp_perm_or_failure(&err) => {}
            Err(err) => return Err(err),
        }
    }

    if let Some((account, value)) = password {
        if !valid_save_account(account) || value.contains(['\n', '\r', '\0']) {
            bail!(crate::file_ops::LocalizedFileError("msg.e226a01936611c5e"));
        }
    }

    let mut last_diag = String::new();
    let run_strategy = |session: &ssh2::Session,
                        strategy: ElevationStrategy,
                        account: &str,
                        pw: Option<&str>|
     -> Result<(i32, String)> {
        let cmd = privileged_write_command(&target_path, strategy, account);
        let use_pty = matches!(strategy, ElevationStrategy::Doas | ElevationStrategy::Su);
        run_privileged_write_attempt(session, &cmd, use_pty, pw, text, original, stop, cancel)
    };

    if let Some((account, pw)) = password {
        if account == "root" && remote_is_uid_zero(transport, stop, cancel) {
            let (status, diag) =
                run_strategy(&transport.session, ElevationStrategy::DirectRoot, "root", None)?;
            match status {
                0 => {
                    transport.cached_elevation = Some(ElevationStrategy::DirectRoot);
                    send.send(Event::TextSaved(path.to_owned()))?;
                    return Ok(());
                }
                73 => bail!(crate::i18n::text("msg.402a437ce6a1ef86")),
                74 => {
                    if diag.is_empty() {
                        bail!(crate::file_ops::LocalizedFileError("msg.e226a01936611c5e"));
                    }
                    bail!("{diag}");
                }
                _ => {
                    last_diag = diag;
                }
            }
        }
        let mut strategies = vec![
            ElevationStrategy::SudoStdin,
            ElevationStrategy::Doas,
            ElevationStrategy::Su,
        ];
        if let Some(cached) = transport.cached_elevation {
            if let Some(pos) = strategies.iter().position(|&s| s == cached) {
                let s = strategies.remove(pos);
                strategies.insert(0, s);
            }
        }
        for strategy in strategies {
            let (status, diag) =
                run_strategy(&transport.session, strategy, account, Some(pw.as_str()))?;
            match status {
                0 => {
                    transport.cached_elevation = Some(strategy);
                    send.send(Event::TextSaved(path.to_owned()))?;
                    return Ok(());
                }
                73 => bail!(crate::i18n::text("msg.402a437ce6a1ef86")),
                74 => {
                    if diag.is_empty() {
                        bail!(crate::file_ops::LocalizedFileError("msg.e226a01936611c5e"));
                    }
                    bail!("{diag}");
                }
                _ => {
                    if !diag.is_empty() {
                        last_diag = diag;
                    }
                }
            }
        }
    } else {
        if remote_is_uid_zero(transport, stop, cancel) {
            let (status, diag) =
                run_strategy(&transport.session, ElevationStrategy::DirectRoot, "root", None)?;
            match status {
                0 => {
                    transport.cached_elevation = Some(ElevationStrategy::DirectRoot);
                    send.send(Event::TextSaved(path.to_owned()))?;
                    return Ok(());
                }
                73 => bail!(crate::i18n::text("msg.402a437ce6a1ef86")),
                74 => {
                    if diag.is_empty() {
                        bail!(crate::file_ops::LocalizedFileError("msg.e226a01936611c5e"));
                    }
                    bail!("{diag}");
                }
                _ => {
                    if !diag.is_empty() {
                        last_diag = diag;
                    }
                }
            }
        } else {
            let (status, diag) =
                run_strategy(&transport.session, ElevationStrategy::SudoNoPass, "root", None)?;
            match status {
                0 => {
                    transport.cached_elevation = Some(ElevationStrategy::SudoNoPass);
                    send.send(Event::TextSaved(path.to_owned()))?;
                    return Ok(());
                }
                73 => bail!(crate::i18n::text("msg.402a437ce6a1ef86")),
                74 => {
                    if diag.is_empty() {
                        bail!(crate::file_ops::LocalizedFileError("msg.e226a01936611c5e"));
                    }
                    bail!("{diag}");
                }
                _ => {
                    if !diag.is_empty() {
                        last_diag = diag;
                    }
                }
            }
            if let Some(session_pw) = transport.session_password.clone() {
                if !transport.session_sudo_rejected && !session_pw.contains(['\n', '\r', '\0']) {
                    let (status, diag) = run_strategy(
                        &transport.session,
                        ElevationStrategy::SudoSessionPassword,
                        "root",
                        Some(session_pw.as_str()),
                    )?;
                    match status {
                        0 => {
                            transport.cached_elevation =
                                Some(ElevationStrategy::SudoSessionPassword);
                            send.send(Event::TextSaved(path.to_owned()))?;
                            return Ok(());
                        }
                        73 => bail!(crate::i18n::text("msg.402a437ce6a1ef86")),
                        74 => {
                            if diag.is_empty() {
                                bail!(crate::file_ops::LocalizedFileError("msg.e226a01936611c5e"));
                            }
                            bail!("{diag}");
                        }
                        _ => {
                            transport.session_sudo_rejected = true;
                            if !diag.is_empty() {
                                last_diag = diag;
                            }
                        }
                    }
                }
            }
        }
    }

    send.send(Event::AdminRequired { id: request_id })?;
    if last_diag.is_empty() {
        bail!(crate::file_ops::LocalizedFileError("msg.e226a01936611c5e"));
    }
    bail!(
        "{}: {last_diag}",
        crate::file_ops::LocalizedFileError("msg.e226a01936611c5e")
    );
}

fn enforce_execute_enterprise_policy(transport: &Transport, request: &Request) -> Result<()> {
    let policy = crate::enterprise_policy::current();
    if !policy.allow_ssh {
        bail!(crate::file_ops::LocalizedFileError("msg.c1412715ab2ece66"));
    }
    let uses_scp = transport.sftp.is_none()
        || request.operation.compatibility_transfer()
        || matches!(
            &request.operation,
            Operation::Upload {
                protocol: FileProtocol::Scp | FileProtocol::ScpCompatibility,
                ..
            }
                | Operation::Download {
                    protocol: FileProtocol::Scp | FileProtocol::ScpCompatibility,
                    ..
                }
                | Operation::BackupDownload {
                    protocol: FileProtocol::Scp | FileProtocol::ScpCompatibility,
                    ..
                }
        );
    if uses_scp && !policy.allow_scp {
        bail!(crate::i18n::text(
            "msg.ab540f544ac7ba34"
        ));
    }
    if !uses_scp && !policy.allow_sftp {
        bail!(crate::i18n::text(
            "msg.26ba1e0aa5abd635"
        ));
    }
    Ok(())
}

pub(super) fn resolve_upload_conflict(
    sftp: &Sftp,
    request_id: u64,
    local: &Path,
    remote: &str,
    options: Options,
    verify_resume: impl FnOnce() -> Result<()>,
    send: &EventSender,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<Option<(String, Options)>> {
    if options.overwrite {
        return Ok(Some((remote.to_owned(), options)));
    }
    let Some(dst_stat) = remote_metadata(sftp, remote)? else {
        return Ok(Some((remote.to_owned(), options)));
    };
    if !dst_stat.is_file() {
        bail!(crate::file_ops::LocalizedFileError("msg.dc2b104550f0ff2a"));
    }
    let Some(ctx) = active_conflict_context() else {
        return Ok(Some((remote.to_owned(), options)));
    };
    if is_auto_retry() && options.resume && verify_resume().is_ok() {
        return Ok(None);
    }
    let src_meta = std::fs::symlink_metadata(local)?;
    let prompt = stage::ConflictPrompt {
        id: ctx.next_conflict_id.fetch_add(1, Ordering::Relaxed),
        batch_id: ctx.batch_id_for(request_id),
        source: stage::ConflictSideMeta {
            host: "local".to_owned(),
            path: local.to_string_lossy().into_owned(),
            size: Some(src_meta.len()),
            mtime: crate::files::system_time_secs(src_meta.modified().ok()),
        },
        target: stage::ConflictSideMeta {
            host: ctx.remote_host.clone(),
            path: remote.to_owned(),
            size: dst_stat.size,
            mtime: dst_stat.mtime,
        },
        is_prod: ctx.is_prod,
    };
    let decision = crate::files::request_worker_conflict_decision_scoped(
        &ctx.conflict_tx,
        prompt.clone(),
        ctx.owner_tab,
        ctx.endpoint.clone(),
        stop,
        cancel,
    )?;
    match prompt.evaluate(decision, |candidate| {
        remote_metadata(sftp, candidate).ok().flatten().is_some()
    })? {
        stage::ConflictResolution::Skip => {
            send.send(Event::ConflictSkipped { id: request_id })?;
            Ok(None)
        }
        stage::ConflictResolution::Overwrite => Ok(Some((
            remote.to_owned(),
            Options {
                overwrite: true,
                resume: false,
                ..options
            },
        ))),
        stage::ConflictResolution::RenameTo(new_remote) => Ok(Some((
            new_remote,
            Options {
                overwrite: false,
                resume: false,
                ..options
            },
        ))),
    }
}

pub(super) fn resolve_download_conflict(
    sftp: &Sftp,
    request_id: u64,
    remote: &str,
    local: &Path,
    options: Options,
    verify_resume: impl FnOnce() -> Result<()>,
    send: &EventSender,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<Option<(PathBuf, Options)>> {
    if options.overwrite {
        return Ok(Some((local.to_path_buf(), options)));
    }
    let dst_meta = match std::fs::symlink_metadata(local) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Some((local.to_path_buf(), options)));
        }
        Err(err) => return Err(err.into()),
    };
    if !dst_meta.is_file() || local_link(&dst_meta) {
        bail!(crate::file_ops::LocalizedFileError("msg.dc2b104550f0ff2a"));
    }
    let Some(ctx) = active_conflict_context() else {
        return Ok(Some((local.to_path_buf(), options)));
    };
    if is_auto_retry() && options.resume && verify_resume().is_ok() {
        return Ok(None);
    }
    let src_stat = remote_metadata(sftp, remote)?;
    let prompt = stage::ConflictPrompt {
        id: ctx.next_conflict_id.fetch_add(1, Ordering::Relaxed),
        batch_id: ctx.batch_id_for(request_id),
        source: stage::ConflictSideMeta {
            host: ctx.remote_host.clone(),
            path: remote.to_owned(),
            size: src_stat.as_ref().and_then(|s| s.size),
            mtime: src_stat.as_ref().and_then(|s| s.mtime),
        },
        target: stage::ConflictSideMeta {
            host: "local".to_owned(),
            path: local.to_string_lossy().into_owned(),
            size: Some(dst_meta.len()),
            mtime: crate::files::system_time_secs(dst_meta.modified().ok()),
        },
        is_prod: false,
    };
    let decision = crate::files::request_worker_conflict_decision_scoped(
        &ctx.conflict_tx,
        prompt.clone(),
        ctx.owner_tab,
        ctx.endpoint.clone(),
        stop,
        cancel,
    )?;
    match prompt.evaluate(decision, |candidate| Path::new(candidate).exists())? {
        stage::ConflictResolution::Skip => {
            send.send(Event::ConflictSkipped { id: request_id })?;
            Ok(None)
        }
        stage::ConflictResolution::Overwrite => Ok(Some((
            local.to_path_buf(),
            Options {
                overwrite: true,
                resume: false,
                ..options
            },
        ))),
        stage::ConflictResolution::RenameTo(new_local) => Ok(Some((
            PathBuf::from(new_local),
            Options {
                overwrite: false,
                resume: false,
                ..options
            },
        ))),
    }
}

fn execute(
    transport: &mut Transport,
    identity: &str,
    request: &Request,
    send: &EventSender,
    stop: &AtomicBool,
) -> Result<()> {
    enforce_execute_enterprise_policy(transport, request)?;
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
    match &request.operation {
        Operation::ReadText(path) => {
            let text = if let Some(sftp) = transport.sftp.as_ref() {
                match read_text_cancellable(sftp, path, stop, &request.cancel) {
                    Ok(text) => text,
                    Err(err) if is_sftp_perm_or_failure(&err) => {
                        read_text_privileged(transport, path, stop, &request.cancel)?
                    }
                    Err(err) => return Err(err),
                }
            } else {
                bail!(crate::file_ops::LocalizedFileError("msg.407c000658e77010"));
            };
            send.send(Event::Text {
                path: path.clone(),
                text,
            })?;
            return Ok(());
        }
        Operation::WriteText {
            path,
            text,
            original,
            password,
        } => {
            if transport.sftp.is_none() {
                bail!(crate::file_ops::LocalizedFileError("msg.407c000658e77010"));
            }
            return execute_write_text(
                transport,
                path,
                text,
                original,
                password.as_ref(),
                request.id,
                send,
                stop,
                &request.cancel,
            );
        }
        Operation::RemoveVerified {
            path,
            staged,
            directory,
        } => {
            let sftp = transport
                .sftp
                .as_ref()
                .context(crate::file_ops::LocalizedFileError("msg.407c000658e77010"))?;
            let token = Checkpoint::new(Stamp {
                size: 0,
                modified_ns: None,
            })?;
            let captured = format!("{}.move", token.remote_path(path));
            let before_stamp = if !*directory {
                let (_, staged_size) = crate::remote_external_edit::sha256_file_with_size(staged)?;
                let before = remote_metadata(sftp, path)?
                    .context(crate::file_ops::LocalizedFileError("msg.2c6f4c614124fbf5"))?;
                if !before.is_file() || before.size != Some(staged_size) {
                    bail!(crate::file_ops::LocalizedFileError("msg.70777488b7259898"));
                }
                Some(remote_stamp(&before)?)
            } else {
                None
            };
            sftp.rename(
                Path::new(path),
                Path::new(&captured),
                Some(RenameFlags::empty()),
            )?;
            let result = (|| -> Result<()> {
                check_cancel(stop, &request.cancel)?;
                if remote_metadata(sftp, path)?.is_some() {
                    bail!(crate::file_ops::LocalizedFileError("msg.70777488b7259898"));
                }
                if let Some(expected_stamp) = before_stamp {
                    let after = remote_metadata(sftp, &captured)?
                        .context(crate::file_ops::LocalizedFileError("msg.2c6f4c614124fbf5"))?;
                    if !after.is_file() || remote_stamp(&after)? != expected_stamp {
                        bail!(crate::file_ops::LocalizedFileError("msg.70777488b7259898"));
                    }
                    remove_remote(sftp, &captured)?;
                } else {
                    verify_remote_tree_matches_local(sftp, &captured, staged, stop, &request.cancel, 0)?;
                    tree::remove(sftp, &captured, request, send, stop)?;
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
            return result;
        }
        _ => {}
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
        Operation::ReadText(_)
        | Operation::RemoveVerified { .. }
        | Operation::WriteText { .. } => {
            unreachable!("handled before immutable sftp borrow")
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
            let _transfer_timeout = SessionTimeoutGuard::new(
                &transport.session,
                TRANSFER_IO_SLICE_TIMEOUT_MS,
                DEFAULT_SESSION_TIMEOUT_MS,
            );
            if *directory {
                let scp = (*protocol == FileProtocol::Scp)
                    .then(|| scp::Transfer::new(transport, request, send, stop, *options));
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
            } else {
                let Some((effective_remote, effective_options)) = resolve_upload_conflict(
                    sftp,
                    request.id,
                    local,
                    remote,
                    *options,
                    || bail!("single-file retry handled by slot"),
                    send,
                    stop,
                    &request.cancel,
                )?
                else {
                    return Ok(());
                };
                if *protocol == FileProtocol::Scp {
                    scp::Transfer::new(transport, request, send, stop, effective_options)
                        .upload(local, &effective_remote)
                } else {
                    upload(
                        sftp,
                        identity,
                        request,
                        local,
                        &effective_remote,
                        effective_options,
                        send,
                        stop,
                    )
                }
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
            let _transfer_timeout = SessionTimeoutGuard::new(
                &transport.session,
                TRANSFER_IO_SLICE_TIMEOUT_MS,
                DEFAULT_SESSION_TIMEOUT_MS,
            );
            if *directory {
                let scp = (*protocol == FileProtocol::Scp)
                    .then(|| scp::Transfer::new(transport, request, send, stop, *options));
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
            } else {
                let Some((effective_local, effective_options)) = resolve_download_conflict(
                    sftp,
                    request.id,
                    remote,
                    local,
                    *options,
                    || bail!("single-file retry handled by slot"),
                    send,
                    stop,
                    &request.cancel,
                )?
                else {
                    return Ok(());
                };
                if *protocol == FileProtocol::Scp {
                    scp::Transfer::new(transport, request, send, stop, effective_options)
                        .download(remote, &effective_local)
                } else {
                    download(
                        sftp,
                        identity,
                        request,
                        remote,
                        &effective_local,
                        effective_options,
                        send,
                        stop,
                    )
                }
            }
        }
    }
}

fn is_stall_retryable_io_error(error: &std::io::Error) -> bool {
    if matches!(
        error.kind(),
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
    ) {
        return true;
    }
    if let Some(ssh_err) = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<ssh2::Error>())
    {
        if matches!(ssh_err.code(), ssh2::ErrorCode::Session(-9 | -37)) {
            return true;
        }
    }
    if error.kind() == std::io::ErrorKind::Other {
        let lower = error.to_string().to_ascii_lowercase();
        if lower.contains("timed out")
            || lower.contains("timeout")
            || lower.contains("would block")
        {
            return true;
        }
    }
    false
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
    let stall_timeout = Duration::from_secs(ResumeVerifyConfig::default().stall_timeout_secs);
    copy_file_with_stall_timeout(input, output, total, offset, request, send, stop, stall_timeout)
}

#[allow(clippy::too_many_arguments)]
fn copy_file_with_stall_timeout(
    input: &mut impl Read,
    output: &mut impl Write,
    total: u64,
    offset: u64,
    request: &Request,
    send: &EventSender,
    stop: &AtomicBool,
    stall_timeout: Duration,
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
    let mut last_progress = Instant::now();
    loop {
        check_cancel(stop, &request.cancel)?;
        let n = match input.read(&mut buffer) {
            Ok(n) => n,
            Err(error) if is_stall_retryable_io_error(&error) => {
                if last_progress.elapsed() >= stall_timeout {
                    return Err(anyhow::Error::new(StallTimeout {
                        elapsed_secs: last_progress.elapsed().as_secs().max(stall_timeout.as_secs()),
                    }));
                }
                thread::sleep(Duration::from_millis(10));
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        if n == 0 {
            break;
        }
        if n as u64 > total.saturating_sub(done) {
            bail!(crate::file_ops::LocalizedFileError("msg.ed46121da714619a"));
        }
        let mut written = 0usize;
        while written < n {
            check_cancel(stop, &request.cancel)?;
            match output.write(&buffer[written..n]) {
                Ok(0) => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::WriteZero,
                        "failed to write whole buffer",
                    )
                    .into());
                }
                Ok(w) => {
                    written += w;
                    last_progress = Instant::now();
                }
                Err(error) if is_stall_retryable_io_error(&error) => {
                    if last_progress.elapsed() >= stall_timeout {
                        return Err(anyhow::Error::new(StallTimeout {
                            elapsed_secs: last_progress
                                .elapsed()
                                .as_secs()
                                .max(stall_timeout.as_secs()),
                        }));
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                Err(error) => return Err(error.into()),
            }
        }
        done += n as u64;
        last_progress = Instant::now();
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

fn verify_tail_streams(
    input: &mut (impl Read + Seek),
    partial: &mut (impl Read + Seek),
    offset: u64,
    total: u64,
    config: ResumeVerifyConfig,
) -> Result<()> {
    if offset > total {
        bail!(crate::file_ops::LocalizedFileError("msg.fc0bf313884730be"));
    }
    if offset == 0 {
        return Ok(());
    }
    let head_len = offset.min(4 * 1024);
    let tail_len = offset.min(config.tail_overlap_bytes);
    let tail_start = offset.saturating_sub(config.tail_overlap_bytes);

    fn hash_range<A: Read + Seek, B: Read + Seek>(
        reader_a: &mut A,
        reader_b: &mut B,
        start: u64,
        len: u64,
    ) -> Result<()> {
        if len == 0 {
            return Ok(());
        }
        reader_a.seek(SeekFrom::Start(start))?;
        reader_b.seek(SeekFrom::Start(start))?;
        let mut buf_a = vec![0u8; 64 * 1024];
        let mut buf_b = vec![0u8; 64 * 1024];
        let mut hasher_a = Sha256::new();
        let mut hasher_b = Sha256::new();
        let mut remaining = len;
        while remaining > 0 {
            let chunk = remaining.min(buf_a.len() as u64) as usize;
            reader_a.read_exact(&mut buf_a[..chunk])?;
            reader_b.read_exact(&mut buf_b[..chunk])?;
            hasher_a.update(&buf_a[..chunk]);
            hasher_b.update(&buf_b[..chunk]);
            remaining -= chunk as u64;
        }
        if hasher_a.finalize() != hasher_b.finalize() {
            bail!(crate::file_ops::LocalizedFileError("msg.81ac7ec05097e101"));
        }
        Ok(())
    }

    if tail_start > 0 {
        hash_range(input, partial, 0, head_len)?;
    }
    hash_range(input, partial, tail_start, tail_len)?;
    Ok(())
}

fn verify_tail(
    input: &mut (impl Read + Seek),
    partial: &mut (impl Read + Seek),
    offset: u64,
    total: u64,
    config: ResumeVerifyConfig,
    request: &Request,
    send: &EventSender,
    stop: &AtomicBool,
) -> Result<()> {
    if offset > total {
        bail!(crate::file_ops::LocalizedFileError("msg.fc0bf313884730be"));
    }
    if offset == 0 {
        return Ok(());
    }
    check_cancel(stop, &request.cancel)?;
    send.send(Event::Phase {
        id: request.id,
        label: Phase::VerifyPrefix,
    })?;
    verify_tail_streams(input, partial, offset, total, config)?;
    send.send(Event::Progress {
        id: request.id,
        done: offset,
        total: offset,
    })?;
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

pub(super) fn sftp_publish_part(
    sftp: &Sftp,
    part: &str,
    remote: &str,
    overwrite: bool,
) -> Result<()> {
    let target_exists = sftp.lstat(Path::new(remote)).is_ok();
    let flags = if overwrite && target_exists {
        RenameFlags::OVERWRITE | RenameFlags::ATOMIC | RenameFlags::NATIVE
    } else {
        RenameFlags::empty()
    };
    match sftp.rename(Path::new(part), Path::new(remote), Some(flags)) {
        Ok(()) => Ok(()),
        Err(err)
            if overwrite
                && target_exists
                && matches!(err.code(), ssh2::ErrorCode::SFTP(4 | 8)) =>
        {
            let backup = short_sibling_path(remote, ".qz-old-")?;
            sftp.rename(
                Path::new(remote),
                Path::new(&backup),
                Some(RenameFlags::empty()),
            )
            .map_err(|error| {
                if transient_ssh(&error) {
                    anyhow::Error::new(error).context(UnconfirmedRename)
                } else {
                    error.into()
                }
            })?;
            match sftp.rename(
                Path::new(part),
                Path::new(remote),
                Some(RenameFlags::empty()),
            ) {
                Ok(()) => {
                    let _ = sftp.unlink(Path::new(&backup));
                    Ok(())
                }
                Err(error) => {
                    let mapped: anyhow::Error = if transient_ssh(&error) {
                        anyhow::Error::new(error).context(UnconfirmedRename)
                    } else {
                        error.into()
                    };
                    if sftp
                        .rename(
                            Path::new(&backup),
                            Path::new(remote),
                            Some(RenameFlags::empty()),
                        )
                        .is_err()
                    {
                        return Err(mapped.context(crate::tr_format!(
                            "msg.0e772a52bcd66da9",
                            path = backup
                        )));
                    }
                    Err(mapped)
                }
            }
        }
        Err(error) => {
            if transient_ssh(&error) {
                Err(anyhow::Error::new(error).context(UnconfirmedRename))
            } else {
                Err(error.into())
            }
        }
    }
}

fn verify_remote_tree_matches_local(
    sftp: &Sftp,
    remote: &str,
    local: &Path,
    stop: &AtomicBool,
    cancel: &AtomicBool,
    depth: usize,
) -> Result<()> {
    check_cancel(stop, cancel)?;
    if depth >= 128 {
        bail!(crate::i18n::text("msg.49988e9f7b545d2b"));
    }
    let local_meta = std::fs::symlink_metadata(local)?;
    if local_link(&local_meta) {
        bail!(crate::file_ops::LocalizedFileError("msg.70777488b7259898"));
    }
    let remote_meta = remote_metadata(sftp, remote)?
        .context(crate::file_ops::LocalizedFileError("msg.2c6f4c614124fbf5"))?;
    if local_meta.is_file() {
        let (_, staged_size) = crate::remote_external_edit::sha256_file_with_size(local)?;
        if !remote_meta.is_file() || remote_meta.size != Some(staged_size) {
            bail!(crate::file_ops::LocalizedFileError("msg.70777488b7259898"));
        }
        return Ok(());
    }
    if !local_meta.is_dir() || !remote_meta.is_dir() {
        bail!(crate::file_ops::LocalizedFileError("msg.70777488b7259898"));
    }
    let mut remote_names = std::collections::BTreeSet::new();
    for (entry_path, _) in sftp.readdir(Path::new(remote))? {
        check_cancel(stop, cancel)?;
        let Some(name) = entry_path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name == "." || name == ".." {
            continue;
        }
        remote_names.insert(name.to_owned());
    }
    let mut local_names = std::collections::BTreeSet::new();
    for entry in std::fs::read_dir(local)? {
        check_cancel(stop, cancel)?;
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!(crate::file_ops::LocalizedFileError("msg.70777488b7259898")))?;
        local_names.insert(name);
    }
    if remote_names != local_names {
        bail!(crate::file_ops::LocalizedFileError("msg.70777488b7259898"));
    }
    for name in local_names {
        let child_remote = if remote == "/" {
            format!("/{name}")
        } else {
            format!("{}/{name}", remote.trim_end_matches('/'))
        };
        let child_local = local.join(&name);
        verify_remote_tree_matches_local(sftp, &child_remote, &child_local, stop, cancel, depth + 1)?;
    }
    Ok(())
}

fn prepare_upload(
    sftp: &Sftp,
    slot: &Slot,
    remote: &str,
    stamp: Stamp,
    resume: bool,
) -> Result<(String, ssh2::File, u64)> {
    if let Some(previous) = slot.load_or_clear_corrupt()? {
        let part = previous.remote_path(remote);
        if resume && previous.verify_source(stamp).is_ok() {
            if let Some(stat) = remote_metadata(sftp, &part)? {
                if stat.is_file() {
                    if let Ok(mut file) = sftp.open_mode(
                        Path::new(&part),
                        OpenFlags::READ | OpenFlags::WRITE,
                        0,
                        OpenType::File,
                    ) {
                        if let Ok(opened) = file.stat() {
                            if opened.is_file()
                                && opened.size == stat.size
                                && opened.size.is_some_and(|sz| sz <= stamp.size)
                            {
                                if let Some(sz) = opened.size {
                                    return Ok((part, file, sz));
                                }
                            }
                        }
                    }
                }
            }
            let _ = remove_remote(sftp, &part);
            let _ = slot.clear();
        } else {
            let _ = remove_remote(sftp, &part);
            let _ = slot.clear();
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
        verify_tail(
            &mut input,
            &mut output,
            offset,
            stamp.size,
            ResumeVerifyConfig::default(),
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
        sftp_publish_part(sftp, &part, remote, options.overwrite)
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
    let (part, output, offset) = stage::prepare_download(&slot, &local, stamp, options.resume)?;
    let mut output = Some(output);
    let result = (|| -> Result<()> {
        let mut deferred_times = None;
        let file = output
            .as_mut()
            .context(crate::file_ops::LocalizedFileError("msg.83955971c9cad5f9"))?;
        verify_tail(
            &mut input,
            file,
            offset,
            stamp.size,
            ResumeVerifyConfig::default(),
            request,
            send,
            stop,
        )?;
        input.seek(SeekFrom::Start(offset))?;
        file.seek(SeekFrom::Start(offset))?;
        copy_file(
            &mut input,
            file,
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
            if !crate::file_ops::apply_handle_times_best_effort(file, atime, mtime)? {
                deferred_times = Some((atime, mtime));
            }
        }
        #[cfg(unix)]
        if let Some(mode) = before.perm {
            crate::file_ops::apply_handle_permissions_best_effort(file, mode & 0o777)?;
        }
        file.sync_all()?;
        stage::require_new_local_destination(&local, options.overwrite)?;
        check_cancel(stop, &request.cancel)?;
        send.send(Event::Phase {
            id: request.id,
            label: Phase::SaveFile,
        })?;
        drop(output.take());
        stage::publish_local(&part, &local, options.overwrite)?;
        if let Some((atime, mtime)) = deferred_times {
            crate::file_ops::apply_path_times_best_effort(&local, atime, mtime)?;
        }
        Ok(())
    })();
    #[cfg(unix)]
    if result.is_err() {
        use std::os::unix::fs::PermissionsExt;
        if let Some(file) = output.as_ref() {
            let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
        } else {
            let _ = std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o600));
        }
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
pub(crate) use tree::{local_link, local_link_handle, local_link_path};




