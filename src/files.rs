#[path = "files_ftp_adapter.rs"]
mod ftp_adapter;
#[path = "files_native_drag.rs"]
mod native_drag;
#[path = "files_panel.rs"]
mod panel;
use crate::transfer_queue::{Endpoint, Entry as SavedTransfer, Journal};
use crate::transfer_stage::Options;
use crate::ui_widgets::{icon_button, Icon};
use crate::{
    session::Session,
    sftp::{self, Connection, Event, FileProtocol, Operation, Request, Trust},
    vault,
};
use anyhow::{bail, Context, Result};
use eframe::egui::{self, Color32};
use std::{
    path::{Path, PathBuf},
    time::Duration,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
};
use zeroize::{Zeroize, Zeroizing};

pub(crate) const MANAGER_WINDOW_ID: &str = "Файлы · SSH";

#[derive(Clone)]
struct LocalEntry {
    name: String,
    path: PathBuf,
    directory: bool,
    regular: bool,
    size: u64,
    modified: Option<u64>,
}
struct LocalListing {
    id: u64,
    path: PathBuf,
    result: Result<Vec<LocalEntry>>,
}
enum JobState {
    Phrase(&'static str),
    Retrying { attempt: u8, seconds: u8 },
    External(String),
    Failure(Arc<anyhow::Error>),
}
impl JobState {
    fn display(&self) -> String {
        match self {
            Self::Phrase(key) => crate::i18n::text(key).to_owned(),
            Self::Retrying { attempt, seconds } => {
                crate::tr_format!("msg.c76eaad5ef45a962", seconds = seconds, attempt = attempt)
            }
            Self::External(message) => message.clone(),
            Self::Failure(error) => format!("{error:#}"),
        }
    }
}

struct Job {
    id: u64,
    label: String,
    item: Option<String>,
    state: JobState,
    deleting_tree: bool,
    done: u64,
    total: u64,
    transfer_total: Option<u64>,
    completed_bytes: u64,
    expected_bytes: u64,
    batch_id: Option<u64>,
    copying: bool,
    finished: bool,
    succeeded: bool,
    cancel: Arc<AtomicBool>,
    refresh: bool,
    retry: Option<SavedTransfer>,
}

impl Job {
    fn new(id: u64, label: String, refresh: bool, retry: Option<SavedTransfer>) -> Self {
        Self {
            id,
            label,
            item: None,
            state: JobState::Phrase("msg.b22a2454bd69d992"),
            deleting_tree: false,
            done: 0,
            total: 0,
            transfer_total: None,
            completed_bytes: 0,
            expected_bytes: 0,
            batch_id: None,
            copying: false,
            finished: false,
            succeeded: false,
            cancel: Arc::new(AtomicBool::new(false)),
            refresh,
            retry,
        }
    }

    fn copy_amounts(&self) -> (u64, u64) {
        (
            self.completed_bytes.saturating_add(self.done),
            self.transfer_total.unwrap_or(if self.item.is_none() { self.total } else { 0 }),
        )
    }

    fn file_amounts(&self) -> (u64, u64) {
        (self.done, self.total)
    }
}
struct Challenge {
    host: String,
    fingerprint: String,
    previous_fingerprint: Option<String>,
    answer: mpsc::Sender<Trust>,
}
struct Authentication {
    source: sftp::AuthSource,
    focus_prompt: bool,
    host: String,
    username: String,
    instructions: String,
    prompts: Vec<sftp::AuthPrompt>,
    responses: Vec<Zeroizing<String>>,
    answer: mpsc::Sender<Option<Vec<Zeroizing<String>>>>,
    saved_requested: bool,
    vault_unlock_epoch: Option<u64>,
    vault_fetching: bool,
    confirm_username: bool,
}

struct PendingVaultStore {
    key: String,
    label: String,
    secret: Zeroizing<String>,
    is_passphrase: bool,
}

fn auth_vault_key(
    active_profile: Option<&Session>,
    credential_scope: Option<&str>,
    legacy_credential_scope: Option<&str>,
    username: &str,
    vault: &vault::Manager,
) -> Option<String> {
    let profile = active_profile?;
    let mut requested = profile.clone();
    requested.user = username.to_owned();
    let profile_legacy = vault::profile_key(&requested);
    let same_user = username == profile.user;
    if same_user {
        if let Some(key) = credential_scope.filter(|key| vault.has_key(key)) {
            return Some(key.to_owned());
        }
        if let Some(key) = legacy_credential_scope.filter(|key| vault.has_key(key)) {
            return Some(key.to_owned());
        }
    }
    if vault.has_key(&profile_legacy) {
        return Some(profile_legacy);
    }
    if same_user {
        if let Some(key) = credential_scope {
            return Some(key.to_owned());
        }
    }
    Some(profile_legacy)
}
fn auth_vault_key_for_host(
    active_profile: Option<&Session>,
    credential_scope: Option<&str>,
    legacy_credential_scope: Option<&str>,
    auth_host: &str,
    username: &str,
    vault: &vault::Manager,
) -> Option<String> {
    if let Some(profile) = active_profile {
        if auth_host == format!("{}:{}", profile.host, profile.port) {
            return auth_vault_key(
                Some(profile),
                credential_scope,
                legacy_credential_scope,
                username,
                vault,
            );
        }
    }
    let (host, port_str) = auth_host.rsplit_once(':')?;
    let port = port_str.parse::<u16>().ok()?;
    let hop_profile = Session {
        host: host.trim_matches(['[', ']']).to_owned(),
        port,
        user: username.to_owned(),
        ..Session::default()
    };
    let key = vault::profile_key(&hop_profile);
    vault.has_key(&key).then_some(key)
}

impl Authentication {
    fn is_retry(&self) -> bool {
        self.instructions
            .contains(crate::i18n::text("msg.80fa428cb9f34ae4"))
            || self
                .instructions
                .contains(crate::i18n::text("msg.bdb4db3b943eb9ef"))
    }

    fn accepts_password(&self) -> bool {
        match self.source {
            sftp::AuthSource::Password => true,
            sftp::AuthSource::Server | sftp::AuthSource::PrivateKey => {
                self.prompts.len() == 1 && !self.prompts.first().is_some_and(|prompt| prompt.echo)
            }
        }
    }

    fn matches_profile(&self, profile: &Session) -> bool {
        self.accepts_password()
            && self.host == format!("{}:{}", profile.host, profile.port)
            && self.username == profile.user
    }
}

enum Edit {
    Mkdir(String),
    Rename(String, String),
    Chmod(String, String),
    Remove {
        path: String,
        directory: bool,
        recursive: bool,
    },
}

#[derive(Clone)]
struct FileDrag {
    remote: bool,
    path: PathBuf,
    name: String,
    directory: bool,
}
#[derive(Default)]
struct RemoteEditor {
    visible: bool,
    read_only: bool,
    path: String,
    text: String,
    original: String,
    original_raw: String,
    crlf: bool,
    bom: bool,
    generation: u64,
    pending_saved_text: Option<(String, String)>,
    saving: Option<u64>,
    owner_tab: Option<u64>,
    just_saved: bool,
    saved_at: Option<f64>,
    opening: Option<u64>,
    admin: bool,
    admin_attempt_sent: bool,
    admin_error: String,
    admin_account: String,
    password: Zeroizing<String>,
    password_focus: bool,
    confirm_close: bool,
    confirm_exit: bool,
    exit_generation: u64,
    exit_confirmed: bool,
    confirm_save: bool,
    endpoint: Option<Endpoint>,
    tools: crate::text_editor::TextTools,
}

fn normalize_remote_text(raw: &str) -> (String, bool, bool) {
    let (bom, content) = match raw.strip_prefix('\u{FEFF}') {
        Some(rest) => (true, rest),
        None => (false, raw),
    };
    let crlf = content.contains("\r\n")
        && !content
            .as_bytes()
            .windows(2)
            .any(|pair| pair[1] == b'\n' && pair[0] != b'\r')
        && !content.starts_with('\n');
    let normalized = if crlf {
        content.replace("\r\n", "\n")
    } else {
        content.to_owned()
    };
    (normalized, bom, crlf)
}

fn format_remote_text(text: &str, bom: bool, crlf: bool) -> String {
    let body = if crlf {
        text.replace("\r\n", "\n").replace('\n', "\r\n")
    } else {
        text.to_owned()
    };
    if bom {
        let mut out = String::with_capacity(body.len() + 3);
        out.push('\u{FEFF}');
        out.push_str(&body);
        out
    } else {
        body
    }
}

struct SavedRemote {
    connection: Connection,
    profile: Session,
    transport_endpoint: Option<Endpoint>,
    connected: bool,
    compatibility: bool,
    file_protocol: FileProtocol,
    follow_terminal: bool,
    connecting: bool,
    cwd: String,
    entries: Vec<sftp::Entry>,
    latest_list: u64,
    explorer_root: String,
    terminal_path: Option<String>,
    reveal_path: Option<String>,
    panel_view: panel::View,
    challenge: Option<Challenge>,
    authentication: Option<Authentication>,
    tree: std::collections::HashMap<String, Vec<sftp::Entry>>,
    tree_loading: std::collections::HashSet<String>,
    tree_requests: std::collections::HashMap<u64, String>,
    status: FileStatus,
    error: String,
    saved_credentials: bool,
    credential_profile: Option<String>,
}

pub struct Manager {
    pub pending_reauthentication: Option<(u64, Session, Session, Zeroizing<String>, bool)>,
    pub auth_prefill: Option<(String, Zeroizing<String>)>,
    pub visible: bool,
    commander: Option<panel::Commander>,
    explorer_moves: Option<panel::Commander>,
    connection_epoch: u64,
    external_target: bool,
    external_mode: bool,
    external_transfer_active: bool,
    external_action: Option<(bool, Vec<sftp::Entry>)>,
    ui_namespace: &'static str,
    ftp_mode: bool,
    credential_scope: Option<String>,
    legacy_credential_scope: Option<String>,
    pending_vault_store: Option<PendingVaultStore>,
    ready_vault_store: Option<PendingVaultStore>,
    panels: panel::State,
    local_editor: crate::text_editor::Editor,
    active_terminal: Option<u64>,
    terminal_passwords: std::collections::HashMap<u64, Zeroizing<String>>,
    native_terminals: std::collections::HashSet<u64>,
    parked: std::collections::HashMap<u64, SavedRemote>,
    editor: RemoteEditor,
    tree: std::collections::HashMap<String, Vec<sftp::Entry>>,
    tree_loading: std::collections::HashSet<String>,
    tree_requests: std::collections::HashMap<u64, String>,
    connection: Option<Connection>,
    connected: bool,
    connecting: bool,
    profile: usize,
    password: String,
    passphrase: String,
    saved_credentials: bool,
    credential_profile: Option<String>,
    active_profile: Option<Session>,
    transport_endpoint: Option<Endpoint>,
    auto_profile: Option<(u64, Endpoint, crate::ssh_options::Browser)>,
    password_offer: Option<(Session, Zeroizing<String>)>,
    login_secret: Option<(String, Zeroizing<String>)>,
    challenge: Option<Challenge>,
    authentication: Option<Authentication>,
    local_cwd: PathBuf,
    local_edit: String,
    local_entries: Vec<LocalEntry>,
    local_selected: Option<PathBuf>,
    local_send: mpsc::Sender<LocalListing>,
    local_receive: mpsc::Receiver<LocalListing>,
    local_generation: u64,
    local_revision: u64,
    local_loading: bool,
    remote_cwd: String,
    explorer_root: String,
    recent_directories: crate::ssh_recent::Recent,
    recent_navigation: Option<u64>,
    terminal_path: Option<String>,
    reveal_path: Option<String>,
    remote_edit: String,
    remote_entries: Vec<sftp::Entry>,
    remote_selected: Option<String>,
    latest_list: u64,
    remote_revision: u64,
    follow_terminal: bool,
    followed: Option<(u64, String)>,
    follow_request: Option<u64>,
    sync_terminal_on_list: Option<(u64, u64)>,
    pending_terminal_cd: Option<(u64, String)>,
    pending_host_metrics: Vec<(u64, crate::terminal_io::HostMetrics)>,
    next_job: u64,
    jobs: Vec<Job>,
    journal: Option<Journal>,
    journal_warning: String,
    journal_warning_detail: Option<(bool, String)>,
    transfer_options: Options,
    file_protocol: FileProtocol,
    compatibility: bool,
    edit: Option<Edit>,
    error: String,
    error_phrase: Option<(&'static str, String)>,
    error_detail: Option<(String, FileError)>,
    pending_failures: std::collections::HashMap<u64, Arc<anyhow::Error>>,
    pending_connection_failure: Option<Arc<anyhow::Error>>,
    pending_connection_errors: Vec<(crate::connection_error_log::Protocol, String, String, String)>,
    pending_notice: Option<(sftp::NoticeKind, Arc<anyhow::Error>, String)>,
    pending_resolved_connect_method: Option<(Session, crate::ssh_options::ConnectMethod)>,
    status: FileStatus,
}

#[derive(Default)]
enum FileStatus {
    #[default]
    Empty,
    Phrase(&'static str),
    Connected(&'static str),
    SavedPath(String),
    External(String),
    Notice(sftp::NoticeKind, Arc<anyhow::Error>),
}

enum FileError {
    QueueSave(String),
    QueueAdd(String),
    TransferSettings(String),
    LocalDirectory(String),
    LocalOperation(anyhow::Error),
    RemoteOperation(Arc<anyhow::Error>),
}
impl FileError {
    fn display(&self) -> String {
        match self {
            Self::QueueSave(error) => crate::tr_format!("msg.f98f11e90eb9f545", error = error),
            Self::QueueAdd(e) => crate::tr_format!("msg.5f75c3cb12863641", e = e),
            Self::TransferSettings(error) => {
                crate::tr_format!("msg.858e823ad41fcb6b", error = error)
            }
            Self::LocalDirectory(error) => crate::tr_format!("msg.b9aac4263a50e6b5", error = error),
            Self::LocalOperation(error) => format!("{error:#}"),
            Self::RemoteOperation(error) => format!("{error:#}"),
        }
    }
}

impl FileStatus {
    fn display(&self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Phrase(key) => crate::i18n::text(key).to_owned(),
            Self::Connected(protocol) => {
                crate::tr_format!("msg.2bd87be10c728366", protocol = protocol)
            }
            Self::SavedPath(path) => crate::tr_format!("msg.338f3f4526b70333", path = path),
            Self::External(value) => value.clone(),
            Self::Notice(kind, error) => kind.display(error),
        }
    }
}

fn is_local_non_transport_remote_error(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<crate::file_ops::LocalizedFileError>()
            .is_some_and(|localized| {
                matches!(
                    localized.0,
                    "msg.00cbde2e74dd1cfc"
                        | "msg.efdfb28539c04e04"
                        | "msg.16a549eb1277b86f"
                        | "msg.d815ab723d838080"
                        | "msg.30deccce21ce231a"
                        | "msg.f973d790624e1a63"
                        | "msg.8a84d0fca0ad8a6c"
                        | "msg.dbacfd4ba0355676"
                        | "msg.ed82a130456c56a9"
                        | "msg.5c83977c844334a0"
                        | "msg.1d758251cfa13c78"
                        | "msg.1c9315d9c85cc6fa"
                        | "msg.3253e91a2f498ec7"
                        | "msg.9c2939b961b3a547"
                        | "msg.545c6de56b891d13"
                        | "msg.23a2a9bfcf74c4a1"
                        | "msg.523524b28a56f8af"
                        | "msg.50675c6dc6af8d45"
                        | "msg.a4158a9a7f9da8fc"
                )
            })
    })
}

impl Manager {
    fn clear_file_error(&mut self) {
        self.error.clear();
        self.error_phrase = None;
        self.error_detail = None;
    }
    fn set_file_error_detail(&mut self, detail: FileError) {
        self.error_phrase = None;
        self.error = detail.display();
        self.error_detail = Some((self.error.clone(), detail));
    }
    fn set_file_error_phrase(&mut self, key: &'static str) {
        self.error_detail = None;
        self.error = crate::i18n::text(key).to_owned();
        self.error_phrase = Some((key, self.error.clone()));
    }
    fn display_file_error(&self) -> String {
        self.error_detail
            .as_ref()
            .filter(|(original, _)| *original == self.error)
            .map(|(_, detail)| detail.display())
            .or_else(|| {
                self.error_phrase
                    .as_ref()
                    .filter(|(_, original)| *original == self.error)
                    .map(|(key, _)| crate::i18n::text(key).to_owned())
            })
            .unwrap_or_else(|| self.error.clone())
    }
    pub(in crate::files) fn display_described_file_error(&self) -> String {
        let message = self.display_file_error();
        if message.is_empty() {
            return message;
        }
        if self
            .error_phrase
            .as_ref()
            .is_some_and(|(_, original)| *original == self.error)
        {
            return message;
        }
        let mut remote_detail = false;
        if let Some((_, detail)) = self
            .error_detail
            .as_ref()
            .filter(|(original, _)| *original == self.error)
        {
            match detail {
                FileError::QueueSave(_)
                | FileError::QueueAdd(_)
                | FileError::TransferSettings(_)
                | FileError::LocalDirectory(_)
                | FileError::LocalOperation(_) => return message,
                FileError::RemoteOperation(error) if is_local_non_transport_remote_error(error) => {
                    return message;
                }
                FileError::RemoteOperation(_) => {
                    remote_detail = true;
                }
            }
        }
        if self.active_profile.is_none() && !remote_detail && !self.ftp_mode {
            return message;
        }
        crate::connection_errors::describe(
            if self.ftp_mode { "FTP" } else { "SSH / SFTP" },
            &message,
        )
    }
    
    pub fn new() -> Self {
        let (local_send, local_receive) = mpsc::channel();
        let home = directories::BaseDirs::new()
            .map(|b| b.home_dir().to_owned())
            .unwrap_or_else(|| PathBuf::from("."));
        let (journal, saved, journal_warning, journal_warning_detail) = match Journal::open() {
            Ok((journal, saved)) => (Some(journal), saved, String::new(), None),
            Err(error) => (
                None,
                Vec::new(),
                crate::tr_format!("msg.1eb87433fb4e9b53", error = error),
                Some((true, format!("{error:#}"))),
            ),
        };
        let next_job = saved.iter().map(|entry| entry.id).max().unwrap_or(0) + 1;
        let jobs = saved
            .into_iter()
            .map(|entry| {
                let mut job = Job::new(entry.id, entry.label.clone(), true, Some(entry));
                job.state = JobState::Phrase("msg.6cf6cd50d26da919");
                job.finished = true;
                job
            })
            .collect();
        let mut manager = Self {
            error_phrase: None,
            error_detail: None,
            pending_failures: Default::default(),
            pending_connection_failure: None,
            pending_connection_errors: Vec::new(),
            pending_notice: None,
            pending_resolved_connect_method: None,
            journal_warning_detail,
            visible: false,
            commander: None,
            explorer_moves: None,
            pending_reauthentication: None,
            auth_prefill: None,
            connection_epoch: 0,
            external_target: false,
            external_mode: false,
            external_transfer_active: false,
            external_action: None,
            ui_namespace: "files-main",
            ftp_mode: false,
            credential_scope: None,
            legacy_credential_scope: None,
            pending_vault_store: None,
            ready_vault_store: None,
            panels: Default::default(),
            local_editor: crate::text_editor::Editor::for_files(),
            active_terminal: None,
            terminal_passwords: Default::default(),
            native_terminals: Default::default(),
            parked: Default::default(),
            editor: RemoteEditor::default(),
            tree: Default::default(),
            tree_loading: Default::default(),
            tree_requests: Default::default(),
            connection: None,
            connected: false,
            connecting: false,
            profile: 0,
            password: String::new(),
            passphrase: String::new(),
            saved_credentials: false,
            credential_profile: None,
            active_profile: None,
            transport_endpoint: None,
            auto_profile: None,
            password_offer: None,
            login_secret: None,
            challenge: None,
            authentication: None,
            local_edit: home.to_string_lossy().into_owned(),
            local_cwd: home.clone(),
            local_entries: Vec::new(),
            local_selected: None,
            local_send,
            local_receive,
            local_generation: 0,
            local_revision: 0,
            local_loading: false,
            remote_cwd: String::new(),
            recent_directories: crate::ssh_recent::Recent::default(),
            recent_navigation: None,
            explorer_root: String::new(),
            terminal_path: None,
            reveal_path: None,
            remote_edit: String::new(),
            remote_entries: Vec::new(),
            remote_selected: None,
            latest_list: 0,
            remote_revision: 0,
            follow_terminal: true,
            followed: None,
            follow_request: None,
            sync_terminal_on_list: None,
            pending_terminal_cd: None,
            pending_host_metrics: Vec::new(),
            next_job,
            jobs,
            journal,
            journal_warning,
            transfer_options: Options::default(),
            file_protocol: FileProtocol::default(),
            compatibility: false,
            edit: None,
            error: String::new(),
            status: FileStatus::Phrase("msg.09caf6618138041e"),
        };
        manager.local_list(home);
        manager
    }

    fn park_workspace(&mut self) {
        self.connection_epoch = self.connection_epoch.wrapping_add(1);
        if let Some(id) = self.active_terminal.take() {
            if let (Some(connection), Some(profile)) =
                (self.connection.take(), self.active_profile.take())
            {
                self.parked.insert(
                    id,
                    SavedRemote {
                        connection,
                        profile,
                        transport_endpoint: self.transport_endpoint.take(),
                        connected: self.connected,
                        compatibility: self.compatibility,
                        file_protocol: self.file_protocol,
                        follow_terminal: self.follow_terminal,
                        connecting: self.connecting,
                        cwd: std::mem::take(&mut self.remote_cwd),
                        explorer_root: std::mem::take(&mut self.explorer_root),
                        terminal_path: self.terminal_path.take(),
                        reveal_path: self.reveal_path.take(),
                        panel_view: self.panels.take_remote(),
                        entries: std::mem::take(&mut self.remote_entries),
                        latest_list: self.latest_list,
                        challenge: self.challenge.take(),
                        authentication: self.authentication.take(),
                        tree: std::mem::take(&mut self.tree),
                        tree_loading: std::mem::take(&mut self.tree_loading),
                        tree_requests: std::mem::take(&mut self.tree_requests),
                        status: std::mem::take(&mut self.status),
                        error: std::mem::take(&mut self.error),
                        saved_credentials: self.saved_credentials,
                        credential_profile: self.credential_profile.take(),
                    },
                );
            }
        } else if self.connection.is_some() {
            self.disconnect();
        }
        self.connected = false;
        self.transport_endpoint = None;
        self.connecting = false;
        self.latest_list = 0;
        self.remote_cwd.clear();
        self.explorer_root.clear();
        self.terminal_path = None;
        self.reveal_path = None;
        self.remote_edit.clear();
        self.remote_entries.clear();
        self.remote_selected = None;
        self.followed = None;
        self.follow_request = None;
        self.sync_terminal_on_list = None;
        self.pending_terminal_cd = None;
        self.editor.password.zeroize();
        self.saved_credentials = false;
        self.credential_profile = None;
        self.pending_vault_store = None;
        self.ready_vault_store = None;
    }

    pub fn ssh_terminal(
        &mut self,
        profile: Session,
        socket: Option<&Path>,
    ) -> Result<crate::terminal::Terminal> {
        let password = self.login_password(&profile);
        let allow_openssh_fallback = profile.can_auto_fallback_to_openssh();
        self.start_ssh_terminal_with_options(profile, socket, password, allow_openssh_fallback)
    }

    pub fn ssh_terminal_with_options(
        &mut self,
        profile: Session,
        socket: Option<&Path>,
        explicit_password: Option<Zeroizing<String>>,
        allow_openssh_fallback: bool,
    ) -> Result<crate::terminal::Terminal> {
        let password = explicit_password.unwrap_or_else(|| self.login_password(&profile));
        self.start_ssh_terminal_with_options(profile, socket, password, allow_openssh_fallback)
    }

    pub fn terminal_password(&self, tab_id: u64) -> Option<Zeroizing<String>> {
        self.terminal_passwords.get(&tab_id).cloned()
    }

    pub fn set_terminal_password(&mut self, tab_id: u64, password: Zeroizing<String>) {
        if !password.is_empty() {
            self.terminal_passwords.insert(tab_id, password);
        }
    }

    pub fn parked_needs_attention(&self, tab_id: u64) -> bool {
        self.parked
            .get(&tab_id)
            .is_some_and(|saved| saved.challenge.is_some() || saved.authentication.is_some())
    }

    pub fn collect_errors(&mut self, journal: &mut crate::connection_error_log::Journal) {
        for (protocol, name, endpoint, error) in self.pending_connection_errors.drain(..) {
            journal.record(protocol, &name, &endpoint, &error);
        }
        if let Some(commander) = &mut self.commander {
            commander.collect_errors(journal);
        }
    }

    pub fn duplicate_native_ssh(
        &mut self,
        source: u64,
        profile: Session,
        socket: Option<&Path>,
    ) -> Option<Result<crate::terminal::Terminal>> {
        let password = self.terminal_passwords.get(&source)?.clone();
        let allow_openssh_fallback = profile.can_auto_fallback_to_openssh();
        let result = self.start_ssh_terminal_with_options(
            profile,
            socket,
            password.clone(),
            allow_openssh_fallback,
        );
        if let Ok(terminal) = &result {
            self.terminal_passwords.insert(terminal.id, password);
        }
        Some(result)
    }

    fn start_ssh_terminal_with_options(
        &mut self,
        profile: Session,
        socket: Option<&Path>,
        password: Zeroizing<String>,
        allow_openssh_fallback: bool,
    ) -> Result<crate::terminal::Terminal> {
        profile.validate_endpoint()?;
        let mut terminal_profile = profile.clone();
        if profile.separate_explorer() {
            terminal_profile.options.browser = crate::ssh_options::Browser::Disabled;
        }
        let (connection, io) = Connection::workspace_with_options(
            terminal_profile,
            socket.map(Path::to_owned),
            password,
            allow_openssh_fallback,
        );
        let mut terminal = crate::terminal::Terminal::from_io(profile.name.clone(), io, None);
        terminal.set_encoding(profile.encoding)?;
        terminal.track_ssh_directory(profile.clone());
        self.park_workspace();
        self.native_terminals.insert(terminal.id);
        self.active_terminal = Some(terminal.id);
        self.connection = Some(connection);
        self.transport_endpoint = Some(Endpoint::from_profile(&profile));
        self.configure_ssh_browser(&profile);
        self.active_profile = Some(profile);
        self.connecting = true;
        self.status = FileStatus::Phrase("msg.32a0382277defca4");
        self.error.clear();
        Ok(terminal)
    }

    pub fn retain_ssh(&mut self, tabs: &[u64]) {
        self.parked.retain(|id, _| tabs.contains(id));
        self.native_terminals.retain(|id| tabs.contains(id));
        self.terminal_passwords.retain(|id, _| tabs.contains(id));
        if self.editor.owner_tab.is_some_and(|tab| !tabs.contains(&tab)) {
            if self.editor.saving.is_some() || self.editor.opening.is_some() {
                self.editor.saving = None;
                self.editor.opening = None;
                self.editor.pending_saved_text = None;
                self.editor.admin = false;
                self.editor.admin_attempt_sent = false;
                self.editor.admin_error.clear();
                self.editor.confirm_save = false;
                self.set_file_error_phrase("msg.f60fc92b2f4245b3");
            }
            self.editor.owner_tab = None;
        }
        if self.active_terminal.is_some_and(|id| !tabs.contains(&id)) {
            self.disconnect();
        }
    }

    pub(super) fn has_unsaved_editor_work(&self) -> bool {
        self.editor.saving.is_some()
            || self.editor.opening.is_some()
            || self.editor.text != self.editor.original
            || self.local_editor.has_unsaved_work()
    }

    pub fn ensure_ssh(
        &mut self,
        tab: u64,
        profile: &Session,
        profiles: &[Session],
        socket: Option<&Path>,
        attach_explorer: bool,
    ) {
        let use_native_slot =
            self.native_terminals.contains(&tab) && !(attach_explorer && profile.separate_explorer());
        if use_native_slot || self.parked.contains_key(&tab) {
            if self.active_terminal == Some(tab) {
                return;
            }
            self.park_workspace();
            self.active_terminal = Some(tab);
            if let Some(saved) = self.parked.remove(&tab) {
                self.connection = Some(saved.connection);
                self.transport_endpoint = saved.transport_endpoint;
                self.active_profile = Some(saved.profile);
                self.connected = saved.connected;
                self.compatibility = saved.compatibility;
                self.file_protocol = saved.file_protocol;
                self.follow_terminal = saved.follow_terminal;
                self.connecting = saved.connecting;
                self.remote_cwd = saved.cwd;
                self.explorer_root = saved.explorer_root;
                self.terminal_path = saved.terminal_path;
                self.reveal_path = saved.reveal_path;
                self.panels.remote = saved.panel_view;
                self.remote_edit = self.remote_cwd.clone();
                self.remote_entries = saved.entries;
                self.latest_list = saved.latest_list;
                self.challenge = saved.challenge;
                self.authentication = saved.authentication;
                self.tree = saved.tree;
                self.tree_loading = saved.tree_loading;
                self.tree_requests = saved.tree_requests;
                self.status = saved.status;
                self.error = saved.error;
                self.saved_credentials = saved.saved_credentials;
                self.credential_profile = saved.credential_profile;
            } else {
                self.status = FileStatus::Phrase("msg.6f75f67d1a4cc4cb");
            }
            return;
        }
        if profile.options.browser == crate::ssh_options::Browser::Disabled {
            return;
        }
        if profile.vault_certificate.is_some()
            || !profile.certificate.is_empty()
            || (profile.gssapi && profile.key.is_empty())
        {
            if self.active_terminal == Some(tab) {
                return;
            }
            if self.active_terminal.is_some() {
                self.park_workspace();
            } else if self.connection.is_some() {
                self.disconnect();
            }
            self.active_terminal = Some(tab);
            self.active_profile = Some(profile.clone());
            self.transport_endpoint = Some(Endpoint::from_profile(profile));
            self.connected = false;
            self.connecting = false;
            self.status = FileStatus::Phrase("msg.4a4d396ebc14c5de");
            return;
        }
        let profile = profile.explorer_profile();
        let endpoint = Endpoint::from_profile(profile.as_ref());
        if self.active_terminal == Some(tab)
            && self.active_endpoint().as_ref() == Some(&endpoint)
            && self.active_profile.as_ref().is_some_and(|active| {
                active.options.browser == profile.options.browser
            })
        {
            return;
        }
        if self.active_terminal.is_some_and(|active| {
            active != tab && !self.native_terminals.contains(&active)
        }) && self.active_endpoint().as_ref() == Some(&endpoint)
            && self.active_profile.as_ref().is_some_and(|active| {
                active.options.browser == profile.options.browser
            })
        {
            self.active_terminal = Some(tab);
            self.auto_profile = Some((tab, endpoint, profile.options.browser));
            return;
        }
        if self.active_terminal.is_some_and(|active| self.native_terminals.contains(&active)) {
            self.park_workspace();
        }
        if self.connection.is_none()
            && self.auto_profile.as_ref().is_some_and(|(last_tab, last_endpoint, last_browser)| {
                *last_tab == tab && *last_endpoint == endpoint && *last_browser == profile.options.browser
            })
        {
            return;
        }
        self.disconnect();
        self.profile = profiles
            .iter()
            .position(|item| Endpoint::from_profile(item.explorer_profile().as_ref()) == endpoint)
            .unwrap_or(self.profile);
        self.active_terminal = Some(tab);
        self.active_profile = Some(profile.as_ref().clone());
        self.transport_endpoint = Some(endpoint.clone());
        self.auto_profile = Some((tab, endpoint, profile.options.browser));
        self.configure_ssh_browser(profile.as_ref());
        let password = self.login_password(profile.as_ref());
        self.connection = Some(Connection::start(
            profile.into_owned(),
            password,
            Zeroizing::new(String::new()),
            self.compatibility,
            socket.map(Path::to_owned),
        ));
        self.connecting = true;
        self.status = FileStatus::Phrase("msg.4728c8072e97f02e");
    }

    fn configure_ssh_browser(&mut self, profile: &Session) {
        self.compatibility = profile.options.browser == crate::ssh_options::Browser::Scp;
        self.file_protocol = if self.compatibility {
            FileProtocol::ScpCompatibility
        } else {
            FileProtocol::Sftp
        };
        self.follow_terminal = profile.options.follow_directory;
    }

    fn file_action(&mut self, path: String, action: u8) {
        if action == 0 {
            if self.editor.saving.is_some()
                || self.editor.opening.is_some()
                || self.editor.text != self.editor.original
            {
                self.editor.visible = true;
                self.set_file_error_phrase("msg.04dff64be0bf34e8");
                return;
            }
            self.editor.opening = self.queue(
                Operation::ReadText(path),
                crate::i18n::text("msg.ef75cabd4f4e0cc8").into(),
                false,
            );
            if self.editor.opening.is_some() {
                self.editor.owner_tab = self.active_terminal;
            }
        } else if action == 3 {
            if let Some(entry) = self
                .remote_entries
                .iter()
                .find(|entry| entry.path == path)
                .or_else(|| {
                    self.tree
                        .values()
                        .flatten()
                        .find(|entry| entry.path == path)
                })
            {
                self.edit = Some(Edit::Rename(path, entry.name.clone()));
            }
        } else if action == 4 {
            if let Some(entry) = self
                .tree
                .values()
                .flatten()
                .find(|entry| entry.path == path)
            {
                self.edit = Some(Edit::Remove {
                    path,
                    directory: entry.directory,
                    recursive: false,
                });
            }
        } else if action == 5 {
            if let Some(entry) = self
                .tree
                .values()
                .flatten()
                .find(|entry| entry.path == path)
            {
                self.edit = Some(Edit::Chmod(
                    path,
                    format!("{:o}", entry.mode.unwrap_or(0) & 0o7777),
                ));
            }
        } else if action == 6 {
            if let Some(entry) = self
                .tree
                .values()
                .flatten()
                .find(|entry| entry.path == path)
                .cloned()
            {
                if let Ok(local) = local_child(&self.local_cwd, &entry.name) {
                    self.queue(
                        Operation::Download {
                            remote: path,
                            local,
                            directory: entry.directory,
                            options: self.transfer_options,
                            protocol: self.file_protocol,
                        },
                        crate::i18n::text("msg.71720d31ebbf002a").into(),
                        true,
                    );
                }
            }
        } else {
            self.queue(
                Operation::Archive {
                    path,
                    extract: action == 2,
                },
                if action == 2 {
                    crate::i18n::text("msg.9c3d4d800c11b1ce")
                } else {
                    crate::i18n::text("msg.813b17a9db48d4f6")
                }
                .into(),
                true,
            );
        }
    }

    fn transfer_drag(&mut self, payload: &FileDrag, remote_target: bool) {
        if payload.remote == remote_target {
            return;
        }
        let operation = if remote_target {
            remote_child(&self.remote_cwd, &payload.name).map(|remote| Operation::Upload {
                local: payload.path.clone(),
                remote,
                directory: payload.directory,
                options: self.transfer_options,
                protocol: self.file_protocol,
            })
        } else {
            local_child(&self.local_cwd, &payload.name).map(|local| Operation::Download {
                remote: payload.path.to_string_lossy().into_owned(),
                local,
                directory: payload.directory,
                options: self.transfer_options,
                protocol: self.file_protocol,
            })
        };
        match operation {
            Ok(op) => {
                self.queue(
                    op,
                    crate::tr_format!("msg.49d15c5fbda0a372", payload.name),
                    true,
                );
            }
            Err(error) => self.error = error.to_string(),
        }
    }

    pub fn explorer(&mut self, ui: &mut egui::Ui) {
        if !self.connected {
            ui.horizontal_wrapped(|ui| {
                if self.connecting {
                    ui.spinner();
                }
                ui.add(egui::Label::new(egui::RichText::new(self.status.display()).small()).wrap());
                if self.connection.is_none() && self.auto_profile.is_some()
                    && ui.button(crate::i18n::text("msg.5189135a6110bd31")).clicked()
                {
                    self.auto_profile = None;
                    ui.ctx().request_repaint();
                }
            });
        }
        let described = if self.error.is_empty() {
            String::new()
        } else {
            crate::connection_errors::describe("SSH / SFTP", &self.display_file_error())
        };
        crate::ui_widgets::error_notification(ui, &described);
        if panel::error_banner(ui, &described) {
            self.clear_file_error();
        }
        self.panel_body(ui, panel::Side::Remote, true);
    }

    fn editor_ui(&mut self, ctx: &egui::Context) {
        let generation = crate::ui_dialogs::application_exit_generation(ctx);
        if self.editor.exit_generation != generation {
            self.editor.exit_generation = generation;
            self.editor.confirm_exit = false;
            self.editor.exit_confirmed = false;
        }
        if !self.editor.exit_confirmed
            && ctx.input(|input| input.viewport().close_requested())
            && (self.editor.text != self.editor.original || self.editor.saving.is_some())
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.editor.visible = true;
            self.editor.confirm_exit = true;
        }
        if !self.editor.visible {
            self.editor.password.zeroize();
            self.editor.admin = false;
            self.editor.read_only = false;
            return;
        }
        let editor_viewport = egui::ViewportId::from_hash_of((
            "codebase-dialog",
            egui::Id::new(("ssh-text-editor", self.ui_namespace)),
        ));
        let busy = self.editor.saving.is_some();
        let read_only = self.editor.read_only;
        let modified = !read_only && self.editor.text != self.editor.original;
        let mut open = true;
        let mut save = false;
        crate::ui_dialogs::Window::new_display(crate::tr_format!(
            "msg.192b9aac06e36142",
            self.editor.path,
            if modified { " *" } else { "" }
        ))
        .id(egui::Id::new(("ssh-text-editor", self.ui_namespace)))
        .open(&mut open)
        .default_size([crate::text_editor::initial_width(ctx), 600.0])
        .body_scroll(false)
        .show(ctx, |ui| {
            if self.editor.just_saved {
                self.editor.just_saved = false;
                self.editor.saved_at = Some(ui.input(|i| i.time));
            }
            if modified {
                self.editor.saved_at = None;
            }
            ui.horizontal(|ui| {
                if busy || self.editor.saved_at.is_some() {
                    crate::ui_widgets::editor_save_badge(ui, busy, self.editor.saved_at);
                } else {
                    ui.label(if read_only {
                        crate::i18n::text("msg.26935312bfbf24bd")
                    } else if modified {
                        crate::i18n::text("msg.b1364c3063013bef")
                    } else {
                        crate::i18n::text("msg.2fe8f2fd72439d26")
                    });
                }
            });
            if read_only {
                egui::Frame::none()
                    .fill(egui::Color32::from_rgb(56, 44, 18))
                    .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(176, 134, 48)))
                    .rounding(4.0)
                    .inner_margin(egui::Margin::symmetric(8.0, 6.0))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(
                            egui::Label::new(
                                crate::i18n::text("msg.e0deaa0e2b90643d"),
                            )
                            .wrap(),
                        );
                    });
            }
            let document_id = egui::Id::new((
                "ssh-editor-document",
                self.ui_namespace,
                &self.editor.path,
                self.editor.generation,
            ));
            crate::ui_widgets::error_notification(ui, &self.display_described_file_error());
            let has_structural_footer = ui.ctx().data(|data| {
                data.get_temp::<egui::Rect>(egui::Id::new((
                    "dialog-footer-rect",
                    ui.ctx().viewport_id(),
                )))
                .is_some()
            });
            let footer_height = ctx
                .data(|data| data.get_temp::<f32>(document_id.with("footer-height")))
                .unwrap_or(crate::ui_widgets::CONTROL);
            ctx.data_mut(|data| {
                data.insert_temp(
                    document_id.with("footer-reserve"),
                    if has_structural_footer {
                        0.0
                    } else {
                        footer_height + crate::ui_widgets::GAP
                    },
                )
            });
            let response = crate::text_editor::show_text(
                ui,
                &mut self.editor.text,
                &self.editor.path,
                document_id,
                !busy && !read_only && !self.editor.confirm_save && !self.editor.admin,
                &mut self.editor.tools,
            );
            if !read_only
                && response.has_focus()
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::S))
                && modified
                && !busy
                && self.connected
            {
                save = true;
            }
            let editor_target_ready = (self.connected
                && self.editor.endpoint == self.active_endpoint())
                || self.editor.owner_tab.is_some_and(|tab| {
                    self.parked.get(&tab).is_some_and(|saved| {
                        saved.connected && saved.transport_endpoint == self.editor.endpoint
                    })
                });
            let mut footer_height = crate::ui_widgets::CONTROL;
            crate::ui_widgets::bottom_actions(ui, |ui| {
                let response = ui.add_enabled(
                    !read_only && modified && !busy && editor_target_ready,
                    crate::ui_widgets::primary_button(
                        ui,
                        crate::i18n::text("msg.f21674a331ddcf69"),
                    ),
                );
                footer_height = response.rect.height().max(crate::ui_widgets::CONTROL);
                save |= !read_only && response.clicked();
            });
            ctx.data_mut(|data| data.insert_temp(document_id.with("footer-height"), footer_height));
        });
        let editor_target_ready = (self.connected
            && self.editor.endpoint == self.active_endpoint())
            || self.editor.owner_tab.is_some_and(|tab| {
                self.parked.get(&tab).is_some_and(|saved| {
                    saved.connected && saved.transport_endpoint == self.editor.endpoint
                })
            });
        if save && !editor_target_ready {
            self.set_file_error_phrase("msg.3b564401d6083146");
            save = false;
        }
        if save {
            self.editor.confirm_save = true;
        }
        if self.editor.confirm_save || (self.editor.admin && !busy && !read_only) {
            let admin = self.editor.admin;
            let mut decision = None;
            let mut dialog_open = true;
            crate::ui_dialogs::Window::new("msg.5c091f8ea6b0f854")
                .open(&mut dialog_open)
                .id(egui::Id::new((
                    "remote-file-save-confirmation",
                    self.ui_namespace,
                )))
                .owner(editor_viewport)
                .collapsible(false)
                .modal(true)
                .resizable(true)
                .show(ctx, |ui| {
                    let mut account_response = None;
                    let mut password_response = None;
                    if admin {
                        ui.label(crate::i18n::text("msg.0c72fbcdc91f2a34"));
                        if !self.editor.admin_error.is_empty() {
                            crate::ui_widgets::error_notification(
                                ui,
                                &crate::connection_errors::describe(
                                    "SSH / SFTP",
                                    &self.editor.admin_error,
                                ),
                            );
                        }
                        let account_label = crate::i18n::text("msg.2a5c42af7c00743b");
                        let password_label = crate::i18n::text("msg.8f786f5b38e2ffed");
                        let caption_width =
                            crate::ui_widgets::measure_caption_width(ui, &[account_label, password_label]);
                        crate::ui_widgets::connection_field_with_width(
                            ui,
                            account_label,
                            caption_width,
                            |ui| {
                                account_response = Some(ui.add(
                                    egui::TextEdit::singleline(&mut self.editor.admin_account)
                                        .desired_width(f32::INFINITY),
                                ));
                            },
                        );
                        crate::ui_widgets::connection_field_with_width(
                            ui,
                            password_label,
                            caption_width,
                            |ui| {
                                password_response = Some(
                                    ui.add(
                                        egui::TextEdit::singleline(&mut *self.editor.password)
                                            .password(true)
                                            .hint_text(crate::i18n::text("msg.8f786f5b38e2ffed"))
                                            .desired_width(f32::INFINITY),
                                    ),
                                );
                            },
                        );
                        if self.editor.password_focus {
                            if let Some(password) = &password_response {
                                password.request_focus();
                            }
                            self.editor.password_focus = false;
                        }
                        ui.small(crate::i18n::text("msg.985ad3cd5c35aab9"));
                    } else {
                        ui.label(crate::tr_format!("msg.69eee77d4683f483", self.editor.path));
                    }
                    let can_confirm = !busy
                        && (!admin
                            || (!self.editor.password.is_empty()
                                && sftp::valid_save_account(self.editor.admin_account.trim())))
                        && editor_target_ready;
                    let enter_pressed = ui.input(|i| i.key_pressed(egui::Key::Enter))
                        || account_response.as_ref().is_some_and(|r| {
                            r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
                        })
                        || password_response.as_ref().is_some_and(|r| {
                            r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
                        });
                    if can_confirm && enter_pressed {
                        decision = Some(true);
                    }
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked()
                        {
                            decision = Some(false);
                        }

                        if ui
                            .add_enabled(
                                can_confirm,
                                crate::ui_widgets::primary_button(
                                    ui,
                                    crate::i18n::text("msg.b4d30cae52894cf0"),
                                ),
                            )
                            .clicked()
                        {
                            decision = Some(true);
                        }
                    });
                });
            if !dialog_open {
                decision = Some(false);
            }
            if let Some(confirmed) = decision {
                self.editor.confirm_save = false;
                self.editor.admin = false;
                if !confirmed {
                    self.editor.admin_error.clear();
                    self.editor.admin_attempt_sent = false;
                    if admin {
                        self.editor.password.zeroize();
                    }
                }
                if confirmed {
                    let saved_normalized = self.editor.text.clone();
                    let saved_encoded =
                        format_remote_text(&saved_normalized, self.editor.bom, self.editor.crlf);
                    let original_encoded = if self.editor.original_raw.is_empty()
                        && !self.editor.original.is_empty()
                    {
                        format_remote_text(&self.editor.original, self.editor.bom, self.editor.crlf)
                    } else {
                        self.editor.original_raw.clone()
                    };
                    let has_password = !self.editor.password.is_empty();
                    let operation = Operation::WriteText {
                        path: self.editor.path.clone(),
                        text: saved_encoded.clone(),
                        original: original_encoded,
                        password: has_password.then(|| {
                            let account = self.editor.admin_account.trim();
                            (
                                if account.is_empty() { "root" } else { account }.to_owned(),
                                self.editor.password.clone(),
                            )
                        }),
                    };
                    self.editor.admin_attempt_sent = has_password;
                    self.editor.admin_error.clear();
                    self.editor.pending_saved_text = Some((saved_normalized, saved_encoded));
                    let save_label: String = crate::i18n::text("msg.69024748c0a9f52b").into();
                    if self.connected && self.editor.endpoint == self.active_endpoint() {
                        self.editor.saving = self.queue(operation, save_label, true);
                        if self.editor.saving.is_some() {
                            self.editor.owner_tab = self.active_terminal;
                        }
                    } else if let Some(owner_tab) = self.editor.owner_tab {
                        if let Some(saved) = self.parked.get(&owner_tab) {
                            if saved.connected && saved.transport_endpoint == self.editor.endpoint {
                                let id = self.next_job;
                                self.next_job += 1;
                                let request = Request {
                                    id,
                                    operation,
                                    cancel: Arc::new(AtomicBool::new(false)),
                                    completion: None,
                                };
                                if saved.connection.requests.try_send(request).is_ok() {
                                    self.editor.saving = Some(id);
                                } else {
                                    self.editor.pending_saved_text = None;
                                    self.set_file_error_phrase("msg.f60fc92b2f4245b3");
                                }
                            }
                        }
                    }
                }
            }
        }
        if !open && !busy {
            if modified {
                self.editor.confirm_close = true;
            } else {
                self.editor.visible = false;
                self.editor.password.zeroize();
            }
        }
        if self.editor.confirm_exit {
            let mut confirmation_open = true;
            let mut escape_cancel = false;
            crate::ui_dialogs::Window::new("msg.7a0a4baef2a4b3b5")
                .id(egui::Id::new(("remote-file-exit", self.ui_namespace)))
                .open(&mut confirmation_open)
                .owner(editor_viewport)
                .collapsible(false)
                .modal(true)
                .show(ctx, |ui| {
                    ui.label(if busy {
                        crate::i18n::text("msg.19dce678020c58ac")
                    } else {
                        crate::i18n::text("msg.612c119caf824165")
                    });
                    if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                        escape_cancel = true;
                    }
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if crate::ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.3a5acd0245fe70cb"),
                        )
                        .clicked()
                        {
                            self.editor.confirm_exit = false;
                            crate::ui_dialogs::cancel_application_close(ctx);
                        }
                        if ui
                            .add_enabled(
                                !busy,
                                egui::Button::new(crate::i18n::text("msg.baff142147366926")),
                            )
                            .clicked()
                        {
                            self.editor.exit_confirmed = true;
                            self.editor.confirm_exit = false;
                            crate::ui_dialogs::request_application_close(ctx);
                        }
                    });
                });
            if !confirmation_open || escape_cancel {
                self.editor.confirm_exit = false;
                crate::ui_dialogs::cancel_application_close(ctx);
            }
        }
        if self.editor.confirm_close {
            let mut dialog_open = true;
            crate::ui_dialogs::Window::new("msg.136a3a98b9be3f97")
                .open(&mut dialog_open)
                .id(egui::Id::new(("remote-file-close", self.ui_namespace)))
                .owner(editor_viewport)
                .collapsible(false)
                .modal(true)
                .show(ctx, |ui| {
                    ui.label(crate::i18n::text("msg.eb0817295db59203"));
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if crate::ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.ef3b0ed3ecec513b"),
                        )
                        .clicked()
                        {
                            self.editor.confirm_close = false;
                        }
                        if ui
                            .button(crate::i18n::text("msg.74f4e22caf07c857"))
                            .clicked()
                        {
                            self.editor.text.clone_from(&self.editor.original);
                            self.editor.visible = false;
                            self.editor.password.zeroize();
                            self.editor.confirm_close = false;
                        }
                    });
                });
            if !dialog_open {
                self.editor.confirm_close = false;
            }
        }
    }

    pub fn open_local_folder(&mut self, path: PathBuf) {
        self.visible = true;
        if let Some(commander) = &mut self.commander {
            commander.open_local_folder(path.clone());
        }
        self.local_list(path);
    }

    fn local_list(&mut self, path: PathBuf) {
        self.local_request(path, true);
    }

    fn local_request(&mut self, path: PathBuf, root: bool) {
        self.local_generation += 1;
        let id = self.local_generation;
        if root {
            self.panels.root_request = id;
            self.local_loading = true;
        }
        let sender = self.local_send.clone();
        thread::spawn(move || {
            let result = (|| -> Result<Vec<LocalEntry>> {
                let mut entries = Vec::new();
                for entry in std::fs::read_dir(&path)? {
                    let entry = match entry {
                        Ok(entry) => entry,
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                        Err(err) => return Err(err.into()),
                    };
                    let metadata = match std::fs::symlink_metadata(entry.path()) {
                        Ok(metadata) => metadata,
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                        Err(err) => return Err(err.into()),
                    };
                    let link = sftp::local_link(&metadata);
                    entries.push(LocalEntry {
                        name: entry.file_name().to_string_lossy().into_owned(),
                        path: entry.path(),
                        directory: !link && metadata.is_dir(),
                        regular: !link && metadata.is_file(),
                        size: metadata.len(),
                        modified: metadata
                            .modified()
                            .ok()
                            .and_then(|stamp| stamp.duration_since(std::time::UNIX_EPOCH).ok())
                            .map(|duration| duration.as_secs()),
                    });
                }
                entries.sort_by(|a, b| {
                    b.directory
                        .cmp(&a.directory)
                        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                });
                Ok(entries)
            })();
            let _ = sender.send(LocalListing { id, path, result });
        });
    }

    fn queue(&mut self, operation: Operation, label: String, refresh: bool) -> Option<u64> {
        if !self.connected {
            self.set_file_error_phrase(if self.connecting {
                "msg.6c250b5a423f3a4a"
            } else {
                "msg.3958cbca8a077f84"
            });
            return None;
        }
        let Some(connection) = &self.connection else {
            return None;
        };
        let id = self.next_job;
        self.next_job += 1;
        let retry = if operation.is_transfer() {
            let endpoint = self.active_endpoint()?;
            Some(SavedTransfer {
                id,
                endpoint,
                label: label.clone(),
                operation: operation.clone(),
            })
        } else {
            None
        };
        let mut job = Job::new(id, label, refresh, retry);
        job.copying = operation.is_transfer()
            || matches!(&operation, Operation::BackupDownload { .. } | Operation::CopyRemote { .. });
        if let (Some(journal), Some(entry)) = (&self.journal, &job.retry) {
            if let Err(error) =
                journal.save(self.saved_transfers().chain(std::iter::once(entry.clone())))
            {
                self.set_file_error_detail(FileError::QueueSave(format!("{error:#}")));
                return None;
            }
        }
        let request = Request {
            id,
            operation,
            cancel: job.cancel.clone(),
            completion: None,
        };
        match connection.requests.try_send(request) {
            Ok(()) => {
                self.jobs.push(job);
                Some(id)
            }
            Err(_) if job.retry.is_some() => {
                job.finished = true;
                job.state = JobState::Phrase("msg.d0c9dde08bf4e951");
                self.jobs.push(job);
                Some(id)
            }
            Err(e) => {
                self.set_file_error_detail(FileError::QueueAdd(e.to_string()));
                None
            }
        }
    }

    fn saved_transfers(&self) -> impl Iterator<Item = SavedTransfer> + '_ {
        self.jobs.iter().filter_map(|job| job.retry.clone())
    }

    fn sync_journal(&mut self) {
        let Some(journal) = &self.journal else {
            return;
        };
        self.journal_warning = match journal.save(self.saved_transfers()) {
            Ok(()) => {
                self.journal_warning_detail = None;
                String::new()
            }
            Err(error) => {
                self.journal_warning_detail = Some((false, format!("{error:#}")));
                crate::tr_format!("msg.fc5de9a20e63f00c", error = error)
            }
        };
    }

    fn resume_transfer(&mut self, id: u64, options: Option<Options>) -> bool {
        let Some(connection) = &self.connection else {
            return false;
        };
        let Some(job) = self.jobs.iter().find(|job| job.id == id && job.finished) else {
            return false;
        };
        let Some(mut entry) = job.retry.clone() else {
            return false;
        };
        if !self.connected
            || entry.operation.compatibility_transfer() != self.compatibility
            || self.active_endpoint().as_ref() != Some(&entry.endpoint)
        {
            return false;
        }
        if let Some(options) = options {
            entry.operation = entry.operation.with_options(options);
            if let Some(journal) = &self.journal {
                let entries =
                    self.saved_transfers()
                        .map(|old| if old.id == id { entry.clone() } else { old });
                if let Err(error) = journal.save(entries) {
                    self.set_file_error_detail(FileError::TransferSettings(format!("{error:#}")));
                    return false;
                }
            }
        }
        let job = self
            .jobs
            .iter_mut()
            .find(|job| job.id == id)
            .expect("transfer exists");
        let cancel = Arc::new(AtomicBool::new(false));
        let request = Request {
            id,
            operation: entry.operation.clone(),
            cancel: cancel.clone(),
            completion: None,
        };
        job.retry = Some(entry);
        if connection.requests.try_send(request).is_err() {
            return false;
        }
        job.state = JobState::Phrase("msg.b22a2454bd69d992");
        job.finished = false;
        job.succeeded = false;
        job.item = None;
        job.completed_bytes = 0;
        job.done = 0;
        job.total = 0;
        job.transfer_total = None;
        job.cancel = cancel;
        true
    }

    pub(crate) fn flush_recent_directories(&self) {
        self.recent_directories.flush();
    }

    fn recent_endpoint(&self) -> Option<String> {
        if !self.connected || self.external_mode || self.ftp_mode {
            return None;
        }
        self.active_profile
            .as_ref()
            .map(crate::ssh_recent::endpoint)
    }

    pub fn take_pending_terminal_cd(&mut self) -> Option<(u64, String)> {
        self.pending_terminal_cd.take()
    }

    pub fn take_host_metrics(&mut self) -> Vec<(u64, crate::terminal_io::HostMetrics)> {
        std::mem::take(&mut self.pending_host_metrics)
    }

    fn navigate_recent(&mut self, path: String) {
        self.follow_terminal = false;
        self.followed = None;
        self.sync_terminal_on_list = None;
        let before = self.latest_list;
        self.remote_list(path);
        if self.latest_list != before {
            self.recent_navigation = Some(self.latest_list);
        }
    }

    fn navigate_explorer(&mut self, path: String, sync_terminal: bool) {
        let track_recent = self.recent_endpoint().is_some();
        if sync_terminal && self.follow_terminal {
            if let (None, Some(tab), Some(current)) = (
                &self.followed,
                self.active_terminal,
                self.terminal_path.as_ref(),
            ) {
                self.followed = Some((tab, current.clone()));
            }
            let before = self.latest_list;
            self.remote_list(path);
            if self.latest_list != before {
                if track_recent {
                    self.recent_navigation = Some(self.latest_list);
                }
                if let Some(tab) = self.active_terminal {
                    self.sync_terminal_on_list = Some((self.latest_list, tab));
                }
            }
        } else if track_recent {
            self.navigate_recent(path);
        } else {
            self.sync_terminal_on_list = None;
            self.explorer_root = path.clone();
            self.panels.remote.address = path.clone();
            self.panels.remote.selection = Default::default();
            self.remote_list(path);
        }
    }

    fn remote_list(&mut self, path: String) {
        if let Some(id) = self.queue(
            Operation::List(path),
            crate::i18n::text("msg.9f5eed081e5ca2e8").into(),
            false,
        ) {
            self.latest_list = id;
        }
    }

    pub fn follow_ssh_directory(&mut self, directory: Option<(u64, &Session, &str)>) {
        let matching = directory.filter(|(_, profile, _)| {
            self.connected
                && profile.options.browser != crate::ssh_options::Browser::Disabled
                && profile.options.follow_directory
                && self.transport_endpoint.as_ref().is_some_and(|endpoint| {
                    *endpoint == Endpoint::from_profile(profile.explorer_profile().as_ref())
                })
        });
        let Some((tab, _, path)) = matching else {
            self.followed = None;
            return;
        };
        let changed = self.terminal_path.as_deref() != Some(path);
        self.terminal_path = Some(path.into());
        if !self.follow_terminal {
            return;
        }
        if changed || self.followed.is_none() {
            self.explorer_root = path.into();
            self.panels.remote.address = path.into();
            self.reveal_path = Some(path.into());
        }
        if self
            .followed
            .as_ref()
            .is_some_and(|(last_tab, last_path)| *last_tab == tab && last_path == path)
            || self.follow_request.is_some()
        {
            return;
        }
        if path == self.remote_cwd {
            self.followed = Some((tab, path.into()));
            return;
        }
        let Some(connection) = &self.connection else {
            return;
        };
        let id = self.next_job;
        let request = Request {
            id,
            operation: Operation::List(path.into()),
            cancel: Arc::new(AtomicBool::new(false)),
            completion: None,
        };
        if connection.requests.try_send(request).is_ok() {
            self.next_job += 1;
            self.latest_list = id;
            self.follow_request = Some(id);
            self.followed = Some((tab, path.into()));
        }
    }

    fn disconnect(&mut self) {
        self.pending_failures.clear();
        self.pending_notice = None;
        self.pending_connection_failure = None;
        self.connection_epoch = self.connection_epoch.wrapping_add(1);
        self.panels.take_remote();
        self.panels.pending_remote_cut_clear = None;
        self.active_terminal = None;
        self.editor.password.zeroize();
        self.editor.opening = None;
        self.editor.saving = None;
        self.editor.owner_tab = None;
        self.editor.pending_saved_text = None;
        self.editor.confirm_save = false;
        self.editor.admin = false;
        self.editor.admin_attempt_sent = false;
        self.editor.admin_error.clear();
        self.tree.clear();
        self.tree_loading.clear();
        self.tree_requests.clear();
        self.connection = None;
        self.connected = false;
        self.connecting = false;
        self.challenge = None;
        self.authentication = None;
        self.pending_vault_store = None;
        self.ready_vault_store = None;
        self.followed = None;
        self.follow_request = None;
        self.sync_terminal_on_list = None;
        self.pending_terminal_cd = None;
        self.remote_entries.clear();
        self.remote_selected = None;
        self.edit = None;
        self.latest_list = 0;
        self.remote_cwd.clear();
        self.remote_edit.clear();
        self.password.zeroize();
        self.passphrase.zeroize();
        self.saved_credentials = false;
        self.active_profile = None;
        self.transport_endpoint = None;
        for job in &mut self.jobs {
            if !job.finished {
                job.cancel.store(true, Ordering::Relaxed);
                job.finished = true;
                job.state = JobState::Phrase("msg.f60fc92b2f4245b3");
            }
        }
        self.status = FileStatus::Phrase("msg.09caf6618138041e");
    }

    pub fn poll(&mut self) {
        if let Some(mut moves) = self.explorer_moves.take() {
            moves.poll_explorer(self);
            self.explorer_moves = Some(moves);
        }
        if let Some(mut commander) = self.commander.take() {
            commander.poll(self);
            self.commander = Some(commander);
        }
        self.local_editor.poll();
        while let Ok(listing) = self.local_receive.try_recv() {
            let path = listing.path.to_string_lossy().into_owned();
            self.panels.local.pending.remove(&path);
            if listing.id == self.panels.root_request {
                self.local_loading = false;
            }
            match listing.result {
                Ok(entries) => {
                    self.panels.local_tree.insert(
                        path.clone(),
                        entries
                            .iter()
                            .map(|entry| sftp::Entry {
                                path: entry.path.to_string_lossy().into_owned(),
                                name: entry.name.clone(),
                                directory: entry.directory,
                                regular: entry.regular,
                                size: Some(entry.size),
                                mode: None,
                                modified: entry.modified,
                            })
                            .collect(),
                    );
                    if listing.id == self.panels.root_request {
                        self.local_revision = listing.id;
                        self.local_cwd = listing.path;
                        self.local_edit = path.clone();
                        self.panels.local.address = path;
                        self.local_entries = entries;
                        self.local_selected = None;
                    }
                }
                Err(error) => {
                    self.panels.local_tree.insert(path, Vec::new());
                    self.set_file_error_detail(FileError::LocalDirectory(format!("{error:#}")));
                }
            }
        }
        let parked_ids: Vec<u64> = self.parked.keys().copied().collect();
        for tab_id in parked_ids {
            let parked_events: Vec<_> = self
                .parked
                .get(&tab_id)
                .map(|saved| saved.connection.events.try_iter().take(64).collect())
                .unwrap_or_default();
            if parked_events.is_empty() {
                continue;
            }
            let is_editor_owner = self.editor.owner_tab == Some(tab_id);
            for event in parked_events {
                match event {
                    Event::Trust {
                        host,
                        fingerprint,
                        previous_fingerprint,
                        answer,
                    } => {
                        if let Some(saved) = self.parked.get_mut(&tab_id) {
                            saved.status = FileStatus::Phrase("msg.f265fc6b57b15a22");
                            saved.challenge = Some(Challenge {
                                host,
                                fingerprint,
                                previous_fingerprint,
                                answer,
                            });
                        }
                    }
                    Event::Authentication {
                        source,
                        host,
                        username,
                        instructions,
                        prompts,
                        answer,
                    } => {
                        if let Some(saved) = self.parked.get_mut(&tab_id) {
                            saved.status = FileStatus::Phrase(
                                if source == sftp::AuthSource::PrivateKey {
                                    "msg.c62ccf52390239df"
                                } else {
                                    "msg.44fcf062434a42bc"
                                },
                            );
                            let responses = (0..prompts.len())
                                .map(|_| Zeroizing::new(String::new()))
                                .collect();
                            saved.authentication = Some(Authentication {
                                source,
                                focus_prompt: true,
                                host,
                                username,
                                instructions,
                                prompts,
                                responses,
                                answer,
                                saved_requested: false,
                                vault_unlock_epoch: None,
                                vault_fetching: false,
                                confirm_username: false,
                            });
                        }
                    }
                    Event::PasswordAccepted { profile, password } => {
                        let matches = self.parked.get(&tab_id).is_some_and(|saved| {
                            vault::profile_key(&saved.profile) == vault::profile_key(&profile)
                        });
                        if matches {
                            self.terminal_passwords.insert(tab_id, password);
                        }
                    }
                    Event::ConnectMethodResolved(method) => {
                        if let Some(saved) = self.parked.get_mut(&tab_id) {
                            let origin = saved.profile.clone();
                            saved.profile.options.connect_method = method;
                            self.pending_resolved_connect_method = Some((origin, method));
                        }
                    }
                    Event::Connected { home } => {
                        if let Some(saved) = self.parked.get_mut(&tab_id) {
                            saved.connected = true;
                            saved.connecting = false;
                            saved.status = FileStatus::External(format!(
                                "SSH · {}@{}:{}",
                                saved.profile.user, saved.profile.host, saved.profile.port
                            ));
                            saved.explorer_root = home.clone();
                            saved.panel_view.address = home.clone();
                            saved.terminal_path = Some(home.clone());
                            saved.reveal_path = Some(home.clone());
                            saved.cwd = home;
                        }
                    }
                    Event::HostMetrics(metrics) => {
                        self.pending_host_metrics.push((tab_id, metrics));
                    }
                    Event::Listed { id, path, entries } => {
                        if let Some(saved) = self.parked.get_mut(&tab_id) {
                            if let Some(requested) = saved.tree_requests.remove(&id) {
                                saved.tree_loading.remove(&requested);
                                saved.tree.insert(requested, entries.clone());
                            }
                            if id == 0 || id >= saved.latest_list {
                                saved.latest_list = id;
                                saved.cwd = path.clone();
                                saved.panel_view.address = path.clone();
                                saved.entries = entries.clone();
                                saved.tree.insert(path, entries);
                            }
                        }
                    }
                    Event::TerminalOnly => {
                        if let Some(saved) = self.parked.get_mut(&tab_id) {
                            saved.connecting = false;
                            saved.connected = false;
                        }
                    }
                    Event::Text { path, text } if is_editor_owner && self.editor.opening.is_some() => {
                        self.editor.opening = None;
                        let (normalized, bom, crlf) = normalize_remote_text(&text);
                        self.editor.tools.reset();
                        self.editor.admin = false;
                        self.editor.admin_attempt_sent = false;
                        self.editor.admin_error.clear();
                        self.editor.read_only = self.ftp_mode;
                        self.editor.path = path;
                        self.editor.original_raw = text;
                        self.editor.text = normalized.clone();
                        self.editor.original = normalized;
                        self.editor.bom = bom;
                        self.editor.crlf = crlf;
                        self.editor.generation = self.editor.generation.wrapping_add(1);
                        self.editor.saved_at = None;
                        self.editor.just_saved = false;
                        self.editor.confirm_save = false;
                        self.editor.confirm_close = false;
                        self.editor.confirm_exit = false;
                        self.editor.pending_saved_text = None;
                        self.editor.visible = true;
                    }
                    Event::TextSaved(path) if is_editor_owner && self.editor.saving.is_some() => {
                        if self.editor.path == path {
                            if let Some((norm, raw)) = self.editor.pending_saved_text.take() {
                                self.editor.original = norm;
                                self.editor.original_raw = raw;
                            } else {
                                self.editor.original.clone_from(&self.editor.text);
                                self.editor.original_raw = format_remote_text(
                                    &self.editor.text,
                                    self.editor.bom,
                                    self.editor.crlf,
                                );
                            }
                            self.editor.admin = false;
                            self.editor.admin_attempt_sent = false;
                            self.editor.admin_error.clear();
                            self.editor.just_saved = true;
                        }
                    }
                    Event::AdminRequired { id } if is_editor_owner && self.editor.saving == Some(id) => {
                        self.editor.admin = true;
                        if self.editor.admin_account.is_empty() {
                            self.editor.admin_account = "root".into();
                        }
                        self.editor.password.zeroize();
                        self.editor.password_focus = true;
                        self.editor.visible = true;
                    }
                    Event::Finished { id } if is_editor_owner => {
                        if self.editor.saving == Some(id) {
                            self.editor.saving = None;
                        }
                    }
                    Event::Failed { id, message } if is_editor_owner => {
                        let waiting_for_account =
                            self.editor.saving == Some(id) && self.editor.admin;
                        if self.editor.opening == Some(id) {
                            self.editor.opening = None;
                        }
                        if self.editor.saving == Some(id) {
                            self.editor.saving = None;
                            self.editor.pending_saved_text = None;
                            if waiting_for_account && self.editor.admin_attempt_sent {
                                self.editor.admin_error = message.clone();
                            }
                            self.editor.admin_attempt_sent = false;
                        }
                        if !waiting_for_account {
                            self.error = message;
                        }
                    }
                    Event::ConnectionFailed(message) => {
                        if let Some(saved) = self.parked.get_mut(&tab_id) {
                            saved.connecting = false;
                            saved.challenge = None;
                            saved.authentication = None;
                            saved.error = message;
                            saved.status = FileStatus::Phrase("msg.119f4ad16eeb9188");
                        }
                    }
                    Event::Disconnected => {
                        if let Some(saved) = self.parked.get_mut(&tab_id) {
                            saved.connected = false;
                            saved.connecting = false;
                            saved.challenge = None;
                            saved.authentication = None;
                        }
                        if is_editor_owner
                            && (self.editor.saving.is_some() || self.editor.opening.is_some())
                        {
                            self.editor.saving = None;
                            self.editor.opening = None;
                            self.editor.pending_saved_text = None;
                            self.editor.admin = false;
                            self.editor.admin_attempt_sent = false;
                            self.editor.admin_error.clear();
                            self.set_file_error_phrase("msg.f60fc92b2f4245b3");
                        }
                    }
                    _ => {}
                }
            }
        }
        let events: Vec<_> = self
            .connection
            .as_ref()
            .map(|c| c.events.try_iter().take(256).collect())
            .unwrap_or_default();
        let mut refresh = false;
        let mut journal_changed = false;
        for event in events {
            match event {
                Event::Trust {
                    host,
                    fingerprint,
                    previous_fingerprint,
                    answer,
                } => {
                    self.status = FileStatus::Phrase("msg.f265fc6b57b15a22");

                    self.challenge = Some(Challenge {
                        host,
                        fingerprint,
                        previous_fingerprint,
                        answer,
                    });
                }
                Event::Authentication {
                    source,
                    host,
                    username,
                    instructions,
                    prompts,
                    answer,
                } => {
                    self.pending_vault_store = None;
                    self.status = FileStatus::Phrase(if source == sftp::AuthSource::PrivateKey {
                        "msg.c62ccf52390239df"
                    } else {
                        "msg.44fcf062434a42bc"
                    });

                    let responses = (0..prompts.len())
                        .map(|_| Zeroizing::new(String::new()))
                        .collect();
                    self.authentication = Some(Authentication {
                        source,
                        focus_prompt: true,
                        host,
                        username,
                        instructions,
                        prompts,
                        responses,
                        answer,
                        saved_requested: false,
                        vault_unlock_epoch: None,
                        vault_fetching: false,
                        confirm_username: false,
                    });
                }
                Event::PasswordAccepted { profile, password } => {
                    let same_endpoint = self.active_profile.as_ref().is_some_and(|active| {
                        vault::profile_key(active) == vault::profile_key(&profile)
                    });
                    if same_endpoint {
                        if let Some(tab) = self.active_terminal {
                            self.terminal_passwords.insert(tab, password);
                        }
                    }
                }
                Event::ConnectMethodResolved(method) => {
                    if let Some(profile) = &mut self.active_profile {
                        let origin = profile.clone();
                        profile.options.connect_method = method;
                        self.pending_resolved_connect_method = Some((origin, method));
                    }
                }
                Event::Connected { home } => {
                    self.connected = true;
                    self.connecting = false;
                    if let Some(pending) = self.pending_vault_store.take() {
                        self.ready_vault_store = Some(pending);
                    }
                    let protocol = if self.active_terminal.is_some() {
                        "SSH"
                    } else if self.ftp_mode {
                        "FTP"
                    } else if self.compatibility {
                        "SCP"
                    } else {
                        "SFTP"
                    };
                    self.status = self
                        .active_profile
                        .as_ref()
                        .map(|p| {
                            FileStatus::External(format!(
                                "{protocol} · {}@{}:{}",
                                p.user, p.host, p.port
                            ))
                        })
                        .unwrap_or(FileStatus::Connected(protocol));
                    self.explorer_root = home.clone();
                    self.panels.remote.address = home.clone();
                    self.panels.remote.selection = Default::default();
                    self.terminal_path = Some(home.clone());
                    self.reveal_path = Some(home.clone());
                    self.remote_cwd = home.clone();
                    self.remote_edit = home.clone();
                    self.recent_navigation = None;
                    self.follow_terminal = self
                        .active_profile
                        .as_ref()
                        .is_none_or(|profile| profile.options.follow_directory);
                    self.recent_directories.load();
                    if let Some(path) = self
                        .recent_endpoint()
                        .and_then(|key| self.recent_directories.get(&key).first().cloned())
                        .filter(|path| path != &home)
                    {
                        self.navigate_recent(path);
                    }
                }
                Event::HostMetrics(metrics) => {
                    if let Some(tab_id) = self.active_terminal {
                        self.pending_host_metrics.push((tab_id, metrics));
                    }
                }
                Event::TerminalOnly => {
                    self.connecting = false;
                    self.connected = false;
                    if self.active_profile.as_ref().is_some_and(|profile| {
                        profile.options.browser == crate::ssh_options::Browser::Disabled
                    }) {
                        self.status = FileStatus::Phrase("msg.46bb01d8ec67b806");
                    }
                }
                Event::Text { path, text } => {
                    self.editor.opening = None;
                    self.editor.owner_tab = self.active_terminal;
                    let new_endpoint = self.active_endpoint();
                    if self.editor.endpoint != new_endpoint {
                        self.editor.password.zeroize();
                    }
                    self.editor.endpoint = new_endpoint;
                    let (normalized, bom, crlf) = normalize_remote_text(&text);
                    self.editor.tools.reset();
                    self.editor.admin = false;
                    self.editor.admin_attempt_sent = false;
                    self.editor.admin_error.clear();
                    self.editor.read_only = self.ftp_mode;
                    self.editor.path = path;
                    self.editor.original_raw = text;
                    self.editor.text = normalized.clone();
                    self.editor.original = normalized;
                    self.editor.bom = bom;
                    self.editor.crlf = crlf;
                    self.editor.generation = self.editor.generation.wrapping_add(1);
                    self.editor.saved_at = None;
                    self.editor.just_saved = false;
                    self.editor.confirm_save = false;
                    self.editor.confirm_close = false;
                    self.editor.confirm_exit = false;
                    self.editor.pending_saved_text = None;
                    self.editor.visible = true;
                }
                Event::TextSaved(path) => {
                    self.error.clear();
                    if self.editor.path == path {
                        if let Some((saved_norm, saved_raw)) = self.editor.pending_saved_text.take() {
                            self.editor.original = saved_norm;
                            self.editor.original_raw = saved_raw;
                        } else {
                            self.editor.original.clone_from(&self.editor.text);
                            self.editor.original_raw = format_remote_text(
                                &self.editor.text,
                                self.editor.bom,
                                self.editor.crlf,
                            );
                        }
                        self.editor.admin = false;
                        self.editor.admin_attempt_sent = false;
                        self.editor.admin_error.clear();
                        self.editor.just_saved = true;
                    }
                    self.status = FileStatus::SavedPath(path);
                }
                Event::AdminRequired { id } => {
                    if self.editor.saving == Some(id) {
                        self.editor.admin = true;
                        if self.editor.admin_account.is_empty() {
                            self.editor.admin_account = "root".into();
                        }
                        self.editor.password.zeroize();
                        self.editor.password_focus = true;
                        self.editor.visible = true;
                    }
                }
                Event::SearchResults {
                    id,
                    entries,
                    warnings,
                } => self.accept_name_search(id, entries, warnings),
                Event::Listed { id, path, entries } => {
                    if let Some(requested) = self.tree_requests.remove(&id) {
                        self.tree_loading.remove(&requested);
                        self.tree.insert(requested, entries.clone());
                    }
                    self.tree_loading.remove(&path);
                    self.tree.insert(path.clone(), entries.clone());
                    if id == self.latest_list {
                        let synced_tab = self
                            .sync_terminal_on_list
                            .filter(|(list_id, _)| *list_id == id)
                            .map(|(_, tab)| tab);
                        if synced_tab.is_some() {
                            self.sync_terminal_on_list = None;
                            self.explorer_root.clone_from(&path);
                            self.reveal_path = Some(path.clone());
                            self.panels.remote.selection = Default::default();
                        }
                        if self.recent_navigation.take() == Some(id) {
                            self.explorer_root.clone_from(&path);
                            self.reveal_path = Some(path.clone());
                            self.panels.remote.selection = Default::default();
                            if let Some(key) = self.recent_endpoint() {
                                self.recent_directories.record(key, &path);
                            }
                        }
                        if let Some(tab) = synced_tab {
                            if self.follow_terminal
                                && self.active_terminal == Some(tab)
                                && !self
                                    .terminal_path
                                    .as_deref()
                                    .is_some_and(|cur| same_remote_path(cur, &path))
                            {
                                self.pending_terminal_cd = Some((tab, path.clone()));
                            }
                        }
                        self.remote_revision = id;
                        self.remote_cwd = path.clone();
                        self.remote_edit = path.clone();
                        self.panels.remote.address = self.explorer_root.clone();
                        self.remote_entries = entries;
                        self.remote_selected = None;
                    }
                }
                Event::Started(id) => {
                    if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
                        job.state = JobState::Phrase("msg.599ca07b8dd27529");
                    }
                }
                Event::Item { id, path } => {
                    if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
                        job.completed_bytes = job.completed_bytes.saturating_add(job.done);
                        job.item = Some(path);
                        job.done = 0;
                        job.total = 0;
                        if !job.deleting_tree {
                            job.state = JobState::Phrase("msg.5ea5c68f20d4860a");
                        }
                    }
                }
                Event::Phase { id, label } => {
                    if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
                        job.deleting_tree = label == sftp::Phase::DeleteTree;
                        job.state = JobState::Phrase(label.display_key());
                        if label == sftp::Phase::VerifyPrefix {
                            job.done = 0;
                            job.total = 0;
                        }
                    }
                }
                Event::Retrying {
                    id,
                    attempt,
                    seconds,
                } => {
                    if let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) {
                        job.completed_bytes = 0;
                        job.done = 0;
                        job.total = 0;
                        job.transfer_total = None;
                        job.state = JobState::Retrying { attempt, seconds };
                    }
                }
                Event::TransferSize { id, total } => {
                    if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
                        job.transfer_total = Some(total);
                    }
                }
                Event::Progress { id, done, total } => {
                    if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
                        job.done = done;
                        job.total = total;
                    }
                }
                Event::Finished { id } => {
                    if self.editor.saving == Some(id) {
                        self.editor.saving = None;
                        self.editor.owner_tab = None;
                    }
                    if self.follow_request == Some(id) {
                        self.follow_request = None;
                    }
                    if let Some((epoch, ids)) = self.panels.pending_remote_cut_clear.as_mut() {
                        if let Some(pos) = ids.iter().position(|&job_id| job_id == id) {
                            ids.swap_remove(pos);
                            if ids.is_empty() {
                                let epoch = *epoch;
                                self.panels.pending_remote_cut_clear = None;
                                if self
                                    .panels
                                    .clipboard
                                    .as_ref()
                                    .is_some_and(|clip| clip.epoch == epoch)
                                {
                                    self.panels.clipboard = None;
                                    self.panels.cleared_clipboard_epoch = Some(epoch);
                                }
                            }
                        }
                    }
                    if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
                        job.finished = true;
                        job.succeeded = true;
                        job.state = JobState::Phrase("msg.ef05d57959cfde50");
                        journal_changed |= job.retry.take().is_some();
                        refresh |= job.refresh;
                    }
                }
                Event::FailureDetail { id, error } => {
                    self.pending_failures.insert(id, error);
                }
                Event::ConnectionFailureDetail(error) => {
                    self.pending_connection_failure = Some(error);
                }
                Event::NoticeDetail {
                    kind,
                    error,
                    original,
                } => {
                    self.pending_notice = Some((kind, error, original));
                }
                Event::Failed { id, message } => {
                    let detail = self.pending_failures.remove(&id);
                    let waiting_for_account = self.editor.saving == Some(id) && self.editor.admin;
                    if self.editor.opening == Some(id) {
                        self.editor.opening = None;
                        self.editor.owner_tab = None;
                    }
                    if let Some(requested) = self.tree_requests.remove(&id) {
                        self.tree_loading.remove(&requested);
                        self.tree.insert(requested, Vec::new());
                    }
                    if self.editor.saving == Some(id) {
                        self.editor.saving = None;
                        self.editor.owner_tab = None;
                        self.editor.pending_saved_text = None;
                        if waiting_for_account && self.editor.admin_attempt_sent {
                            self.editor.admin_error = message.clone();
                        }
                        self.editor.admin_attempt_sent = false;
                    }
                    if let Some((_, ids)) = self.panels.pending_remote_cut_clear.as_ref() {
                        if ids.contains(&id) {
                            self.panels.pending_remote_cut_clear = None;
                        }
                    }
                    if self.follow_request == Some(id) {
                        self.follow_request = None;
                    }
                    if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
                        job.finished = true;
                        job.state = match &detail {
                            Some(error) => JobState::Failure(error.clone()),
                            None => JobState::External(message.clone()),
                        };
                        refresh |= job.refresh;
                    }
                    if !waiting_for_account {
                        self.error = message;
                        self.error_phrase = None;
                        self.error_detail =
                            detail.map(|error| (self.error.clone(), FileError::RemoteOperation(error)));
                    }
                }
                Event::ConnectionFailed(message) => {
                    self.connecting = false;
                    self.challenge = None;
                    self.authentication = None;
                    self.pending_vault_store = None;
                    self.ready_vault_store = None;
                    let is_native_terminal = self
                        .active_terminal
                        .is_some_and(|tab| self.native_terminals.contains(&tab));
                    if !is_native_terminal {
                        let protocol = if self.ftp_mode {
                            crate::connection_error_log::Protocol::Ftp
                        } else {
                            crate::connection_error_log::Protocol::Sftp
                        };
                        let (name, endpoint) = self
                            .active_profile
                            .as_ref()
                            .map(|p| {
                                (
                                    p.name.clone(),
                                    format!("{}@{}:{}", p.user, p.host, p.port),
                                )
                            })
                            .unwrap_or_else(|| (String::new(), String::new()));
                        self.pending_connection_errors
                            .push((protocol, name, endpoint, message.clone()));
                    }
                    self.error = message;
                    self.error_phrase = None;
                    self.error_detail = self
                        .pending_connection_failure
                        .take()
                        .map(|error| (self.error.clone(), FileError::RemoteOperation(error)));
                    self.status = FileStatus::Phrase("msg.119f4ad16eeb9188");
                }
                Event::Notice(message) => {
                    self.status = if self
                        .pending_notice
                        .as_ref()
                        .is_some_and(|(_, _, original)| *original == message)
                    {
                        let (kind, error, _) =
                            self.pending_notice.take().expect("matching notice exists");
                        FileStatus::Notice(kind, error)
                    } else {
                        FileStatus::External(message)
                    };
                }
                Event::Disconnected => {
                    let failed = matches!(&self.status, FileStatus::Phrase("msg.119f4ad16eeb9188"));
                    self.disconnect();
                    if failed {
                        self.status = FileStatus::Phrase("msg.119f4ad16eeb9188");
                    }
                }
            }
        }
        if journal_changed {
            self.sync_journal();
        }
        if refresh {
            self.refresh_local_in_place();
            if self.connected {
                self.refresh_remote_in_place();
            }
        }
    }

    pub fn take_resolved_connect_method(
        &mut self,
    ) -> Option<(Session, crate::ssh_options::ConnectMethod)> {
        self.pending_resolved_connect_method.take()
    }

    pub fn clear_saved_credentials(&mut self) {
        if self.saved_credentials {
            self.password.zeroize();
            self.passphrase.zeroize();
            self.saved_credentials = false;
        }
    }

    pub fn fill_saved(
        &mut self,
        key: &str,
        credentials: &mut vault::Credentials,
        profiles: &[Session],
    ) {
        if let Some(commander) = &mut self.commander {
            commander.fill_saved(key, credentials, profiles);
        }
        for saved in self.parked.values_mut() {
            let Some(auth) = &mut saved.authentication else {
                continue;
            };
            if !auth.accepts_password() || auth.is_retry() {
                continue;
            }
            let auth_key_matches = if auth.host == format!("{}:{}", saved.profile.host, saved.profile.port) {
                let mut requested = saved.profile.clone();
                requested.user = auth.username.clone();
                vault::profile_key(&requested) == key
            } else if let Some((h, p_str)) = auth.host.rsplit_once(':') {
                p_str.parse::<u16>().ok().is_some_and(|port| {
                    let hop = Session {
                        host: h.trim_matches(['[', ']']).to_owned(),
                        port,
                        user: auth.username.clone(),
                        ..Session::default()
                    };
                    vault::profile_key(&hop) == key
                })
            } else {
                false
            };
            if auth_key_matches && auth.responses.iter().all(|r| r.is_empty()) {
                let secret = if auth.source == sftp::AuthSource::PrivateKey {
                    credentials.passphrase.clone()
                } else {
                    credentials.password.clone()
                };
                if auth.responses.len() == 1
                    && auth.prompts.len() == 1
                    && !auth.prompts[0].echo
                    && !secret.is_empty()
                {
                    if let Some(authentication) = saved.authentication.take() {
                        let _ = authentication
                            .answer
                            .send(Some(vec![Zeroizing::new(secret)]));
                        saved.status = FileStatus::Phrase("msg.ce62c108cf9a39c1");
                    }
                }
            }
        }
        if let (Some(profile), Some(auth)) = (&self.active_profile, &mut self.authentication) {
            let main_matches = auth.host == format!("{}:{}", profile.host, profile.port) && {
                let mut requested = profile.clone();
                requested.user = auth.username.clone();
                self.credential_scope.as_deref() == Some(key)
                    || self.legacy_credential_scope.as_deref() == Some(key)
                    || vault::profile_key(&requested) == key
            };
            let jump_matches = !main_matches
                && auth.host.rsplit_once(':').is_some_and(|(h, p_str)| {
                    p_str.parse::<u16>().ok().is_some_and(|port| {
                        let hop = Session {
                            host: h.trim_matches(['[', ']']).to_owned(),
                            port,
                            user: auth.username.clone(),
                            ..Session::default()
                        };
                        vault::profile_key(&hop) == key
                    })
                });
            if auth.accepts_password() && !auth.is_retry() && (main_matches || jump_matches) {
                if auth.responses.iter().any(|response| !response.is_empty()) {
                    return;
                }
                let secret_field = if auth.source == sftp::AuthSource::PrivateKey {
                    if !credentials.passphrase.is_empty() {
                        &mut credentials.passphrase
                    } else if self.credential_scope.is_some() {
                        &mut credentials.password
                    } else {
                        &mut credentials.passphrase
                    }
                } else {
                    &mut credentials.password
                };
                if (jump_matches || auth.username == profile.user)
                    && auth.responses.len() == 1
                    && auth.prompts.len() == 1
                    && !auth.prompts[0].echo
                    && !secret_field.is_empty()
                {
                    let secret = Zeroizing::new(std::mem::take(secret_field));
                    if let Some(authentication) = self.authentication.take() {
                        if main_matches {
                            self.saved_credentials = true;
                            self.credential_profile = Some(key.to_owned());
                        }
                        let _ = authentication.answer.send(Some(vec![secret]));
                        self.status = FileStatus::Phrase("msg.ce62c108cf9a39c1");
                    }
                    return;
                }
                if let Some(response) = auth.responses.first_mut() {
                    if !secret_field.is_empty() {
                        **response = std::mem::take(secret_field);
                    }
                    auth.vault_fetching = false;
                    auth.focus_prompt = true;
                    if main_matches && auth.username == profile.user {
                        self.saved_credentials = true;
                        self.credential_profile = Some(key.to_owned());
                    }
                }
                return;
            }
        }
        if let (Some(profile), Some(authentication)) = (&self.active_profile, &mut self.authentication)
        {
            let key_matches = self.credential_scope.as_deref() == Some(key)
                || self.legacy_credential_scope.as_deref() == Some(key)
                || vault::profile_key(profile) == key;
            if key_matches && authentication.matches_profile(profile) {
                let secret_field = if authentication.source == sftp::AuthSource::PrivateKey {
                    if !credentials.passphrase.is_empty() {
                        &mut credentials.passphrase
                    } else if self.credential_scope.is_some()
                        || self.legacy_credential_scope.is_some()
                    {
                        &mut credentials.password
                    } else {
                        &mut credentials.passphrase
                    }
                } else {
                    &mut credentials.password
                };
                if !secret_field.is_empty()
                    && authentication.responses.iter().all(|r| r.is_empty())
                {
                    if let Some(response) = authentication.responses.first_mut() {
                        **response = std::mem::take(secret_field);
                        authentication.vault_fetching = false;
                        authentication.focus_prompt = true;
                    }
                }
                return;
            }
        }
        if self.connecting || self.connected {
            return;
        }
        if profiles
            .get(self.profile)
            .is_some_and(|p| vault::profile_key(p) == key)
        {
            self.password.zeroize();
            self.passphrase.zeroize();
            self.password = std::mem::take(&mut credentials.password);
            self.passphrase = std::mem::take(&mut credentials.passphrase);
            self.saved_credentials = true;
            self.credential_profile = Some(key.to_owned());
        }
    }

    fn login_password(&self, profile: &Session) -> Zeroizing<String> {
        let key = vault::profile_key(profile);
        if let Some((stored, password)) = &self.login_secret {
            if stored == &key && !password.is_empty() {
                return password.clone();
            }
        }
        if self.saved_credentials
            && self.credential_profile.as_deref() == Some(key.as_str())
            && !self.password.is_empty()
        {
            return Zeroizing::new(self.password.clone());
        }
        Zeroizing::new(String::new())
    }

    pub fn offer_password(&mut self, profile: Session, password: Zeroizing<String>) {
        if !password.is_empty() {
            self.login_secret = Some((vault::profile_key(&profile), password.clone()));
            self.password_offer = Some((profile, password));
        }
    }

    pub(crate) fn open_file_connection(
        &mut self,
        profile: &crate::ftp_ui::Profile,
        password: &mut Zeroizing<String>,
        socket: Option<&std::path::Path>,
    ) -> Result<()> {
        let mut commander = self.commander.take().unwrap_or_else(|| {
            let mut commander = panel::Commander::new();
            commander.inherit_local(self);
            commander
        });
        let result = commander.open_file_connection(self, profile, password, socket);
        self.commander = Some(commander);
        if result.is_ok() {
            self.visible = true;
        }
        result
    }
    pub(crate) fn open_network_folder(&mut self, path: PathBuf) -> Result<()> {
        let mut commander = self.commander.take().unwrap_or_else(|| {
            let mut commander = panel::Commander::new();
            commander.inherit_local(self);
            commander
        });
        let result = commander.open_network_folder(self, path);
        self.commander = Some(commander);
        if result.is_ok() {
            self.visible = true;
        }
        result
    }
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        sessions: &[Session],
        vault: &mut vault::Manager,
        agent_socket: Option<&std::path::Path>,
        _motion: crate::motion::Style,
    ) {
        self.editor_ui(ctx);
        self.local_editor.show(ctx);
        let mut password_decision = None;
        if let Some((profile, _)) = &self.password_offer {
            let mut dialog_open = true;
            crate::ui_dialogs::Window::new("msg.682d5af35b5433c0")
                .open(&mut dialog_open)
                .id(egui::Id::new("ssh-password-consent"))
                .collapsible(false)
                .modal(true)
                .resizable(true)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label(crate::tr_format!("msg.0e844050e12a3f73", profile.name));
                    ui.small(crate::i18n::text("msg.fb856b05ca0b8fbd"));
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.735b1ef6b77e2c19"))
                            .clicked()
                        {
                            password_decision = Some(false);
                        }
                        if crate::ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.b4d30cae52894cf0"),
                        )
                        .clicked()
                        {
                            password_decision = Some(true);
                        }
                    });
                });
            if !dialog_open {
                password_decision = Some(false);
            }
        }
        if let Some(save) = password_decision {
            if let Some((profile, password)) = self.password_offer.take() {
                if save {
                    vault.store_password(&profile, password);
                }
            }
        }
        if vault.is_unlocked() {
            for saved in self.parked.values_mut() {
                if let Some(auth) = &mut saved.authentication {
                    if auth.accepts_password() && !auth.is_retry() && !auth.saved_requested {
                        if let Some(key) = auth_vault_key_for_host(
                            Some(&saved.profile),
                            None,
                            None,
                            &auth.host,
                            &auth.username,
                            vault,
                        )
                        .filter(|k| vault.has_key(k))
                        {
                            if vault.request_key(key) {
                                auth.saved_requested = true;
                                auth.vault_fetching = true;
                                ctx.request_repaint_after(Duration::from_millis(16));
                            }
                        } else {
                            auth.saved_requested = true;
                        }
                    }
                }
            }
        }
        self.poll_authentication_vault(ctx, vault);
        let auth_waiting_for_vault = self
            .authentication
            .as_ref()
            .is_some_and(|auth| auth.vault_unlock_epoch.is_some() || auth.vault_fetching);
        if self.challenge.is_some() || (self.authentication.is_some() && !auth_waiting_for_vault) {
            let mut dialog_open = true;
            crate::ui_dialogs::Window::new("msg.d8f6f8f02a55145d")
                .open(&mut dialog_open)
                .id(egui::Id::new(("workspace-ssh-auth", self.ui_namespace, self.active_terminal)))
                .collapsible(false)
                .owner_modal(true)
                .resizable(true)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .show(ctx, |ui| {
                    self.trust_ui(ui);
                    self.authentication_ui(ui, vault);
                });
            if !dialog_open {
                if let Some(challenge) = self.challenge.take() {
                    let _ = challenge.answer.send(Trust::Reject);
                }
                if let Some(auth) = self.authentication.take() {
                    let _ = auth.answer.send(None);
                }
            }
        }
        if !self.visible {
            if let Some(commander) = &mut self.commander {
                commander.show_dialogs(ctx);
            }
            self.finish_file_drag();
            self.panel_dialogs(ctx);
            return;
        }
        let mut open = true;
        crate::ui_dialogs::Window::new("msg.39f4cacf5bc9a21c")
            .id(egui::Id::new(MANAGER_WINDOW_ID))
            .open(&mut open)
            .default_size([1000.0, 700.0])
            .resizable(true)
            .body_scroll(false)
            .show(ctx, |ui| {
                let mut commander = self.commander.take().unwrap_or_else(|| {
                    let mut commander = panel::Commander::new();
                    commander.inherit_local(self);
                    commander
                });
                commander.show(ui, self, sessions, vault, agent_socket);
                self.commander = Some(commander);
                let journal_warning = match &self.journal_warning_detail {
                    Some((true, error)) => crate::tr_format!("msg.1eb87433fb4e9b53", error = error),
                    Some((false, error)) => {
                        crate::tr_format!("msg.fc5de9a20e63f00c", error = error)
                    }
                    None => self.journal_warning.clone(),
                };
                crate::ui_widgets::error_notification(ui, &journal_warning);
                crate::ui_widgets::error_notification(ui, &self.display_described_file_error());
            });
        if !open {
            if let Some(commander) = &mut self.commander {
                commander.cancel_comparison();
            }
            if self.active_terminal.is_none() {
                if let Some(challenge) = self.challenge.take() {
                    let _ = challenge.answer.send(Trust::Reject);
                }
                if let Some(authentication) = self.authentication.take() {
                    let _ = authentication.answer.send(None);
                }
            }
        }
        self.visible = open;
        if let Some(commander) = &mut self.commander {
            commander.show_dialogs(ctx);
        }
        self.finish_file_drag();
        self.panel_dialogs(ctx);
    }

    pub(in crate::files) fn poll_authentication_vault(
        &mut self,
        ctx: &egui::Context,
        vault: &mut vault::Manager,
    ) {
        if let Some(mut store) = self.ready_vault_store.take() {
            let secret = std::mem::take(&mut *store.secret);
            let credentials = if store.is_passphrase {
                crate::vault::Credentials {
                    password: String::new(),
                    passphrase: secret,
                    gateway_password: String::new(),
                }
            } else {
                crate::vault::Credentials::password_only(secret)
            };
            let _ = vault.request_store(store.key, store.label, credentials);
        }
        if let (Some(profile), Some(authentication)) =
            (&self.active_profile, &mut self.authentication)
        {
            if authentication.accepts_password()
                && !authentication.is_retry()
                && !authentication.saved_requested
                && self.auth_prefill.is_none()
            {
                if vault.is_unlocked() {
                    let key = auth_vault_key_for_host(
                        Some(profile),
                        self.credential_scope.as_deref(),
                        self.legacy_credential_scope.as_deref(),
                        &authentication.host,
                        &authentication.username,
                        vault,
                    );
                    if let Some(key) = key.filter(|k| vault.has_key(k)) {
                        authentication.saved_requested = vault.request_key(key);
                        if authentication.saved_requested {
                            authentication.vault_fetching = true;
                            ctx.request_repaint_after(Duration::from_millis(16));
                        }
                    } else {
                        authentication.saved_requested = true;
                    }
                } else if vault.may_have_vault() {
                    vault.visible = true;
                    authentication.saved_requested = true;
                    authentication.vault_unlock_epoch = Some(vault.cancellation_epoch());
                } else {
                    authentication.saved_requested = true;
                }
            }
        }
        if let Some(authentication) = &mut self.authentication {
            if let Some(epoch) = authentication.vault_unlock_epoch {
                if vault.is_unlocked() {
                    authentication.vault_unlock_epoch = None;
                    let key = auth_vault_key_for_host(
                        self.active_profile.as_ref(),
                        self.credential_scope.as_deref(),
                        self.legacy_credential_scope.as_deref(),
                        &authentication.host,
                        &authentication.username,
                        vault,
                    );
                    if let Some(key) = key.filter(|k| vault.has_key(k)) {
                        if vault.request_key(key) {
                            authentication.vault_fetching = true;
                            ctx.request_repaint_after(Duration::from_millis(16));
                        } else {
                            authentication.focus_prompt = true;
                        }
                    } else {
                        authentication.focus_prompt = true;
                    }
                } else if epoch != vault.cancellation_epoch()
                    || (!vault.visible && !vault.is_busy())
                {
                    authentication.vault_unlock_epoch = None;
                    authentication.vault_fetching = false;
                    authentication.focus_prompt = true;
                } else {
                    ctx.request_repaint_after(Duration::from_millis(33));
                }
            } else if authentication.vault_fetching {
                if !vault.is_unlocked() || !vault.is_busy() {
                    authentication.vault_fetching = false;
                    authentication.focus_prompt = true;
                } else {
                    ctx.request_repaint_after(Duration::from_millis(16));
                }
            }
        }
    }

    fn trust_ui(&mut self, ui: &mut egui::Ui) {
        let mut trust = None;
        if let Some(challenge) = &mut self.challenge {
            ui.group(|ui| {
                ui.set_min_width(ui.available_width());
                if let Some(previous) = &challenge.previous_fingerprint {
                    ui.colored_label(
                        Color32::LIGHT_RED,
                        crate::tr_format!("msg.290cf6c87ed8fa55", challenge.host),
                    );
                    ui.label(crate::i18n::text("msg.1bb5cf1d3ce4d1a4"));
                    ui.monospace(previous);
                    ui.label(crate::i18n::text("msg.eca9bf6d9c5a1154"));
                    ui.monospace(&challenge.fingerprint);
                    ui.label(crate::i18n::text("msg.9de500025a5bb146"));
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.899c5d6de8917aac"))
                            .clicked()
                        {
                            trust = Some(Trust::Reject);
                        }
                        if crate::ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.d3f7eb2f1b10b1bf"),
                        )
                        .clicked()
                        {
                            trust = Some(Trust::Replace(challenge.fingerprint.clone()));
                        }
                    });
                } else {
                    ui.label(crate::tr_format!("msg.c4cf6b078a82e798", challenge.host));
                    ui.monospace(&challenge.fingerprint);
                    ui.label(crate::i18n::text("msg.b8c060566ae1f83e"));
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.899c5d6de8917aac"))
                            .clicked()
                        {
                            trust = Some(Trust::Reject);
                        }
                        if ui
                            .button(crate::i18n::text("msg.37e5b821950cb89b"))
                            .clicked()
                        {
                            trust = Some(Trust::Once);
                        }
                        if crate::ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.19aa9a878ef5ebcc"),
                        )
                        .clicked()
                        {
                            trust = Some(Trust::Remember);
                        }
                    });
                }
            });
            if trust.is_none()
                && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
            {
                trust = Some(Trust::Reject);
            }
        }
        if let Some(decision) = trust {
            if let Some(challenge) = self.challenge.take() {
                self.status = FileStatus::Phrase(if matches!(&decision, Trust::Reject) {
                    "msg.786c4b9851d4b094"
                } else {
                    "msg.ea3608574671134b"
                });
                let _ = challenge.answer.send(decision);
            }
        }
    }

    fn authentication_ui(&mut self, ui: &mut egui::Ui, vault: &mut vault::Manager) {
        if let Some(authentication) = &mut self.authentication {
            if authentication.accepts_password()
                && !authentication.is_retry()
                && authentication
                    .responses
                    .iter()
                    .all(|response| response.is_empty())
                && !authentication.saved_requested
                && vault.is_unlocked()
            {
                if let Some(key) = auth_vault_key_for_host(
                    self.active_profile.as_ref(),
                    self.credential_scope.as_deref(),
                    self.legacy_credential_scope.as_deref(),
                    &authentication.host,
                    &authentication.username,
                    vault,
                )
                .filter(|key| vault.has_key(key))
                {
                    authentication.saved_requested = vault.request_key(key);
                }
            }
        }

        let Some(authentication) = &mut self.authentication else {
            return;
        };
        if authentication.accepts_password() {
            if self.auth_prefill.as_ref().is_some_and(|(key, _)| {
                self.active_profile.as_ref().is_some_and(|profile| {
                    vault::profile_key(profile) == *key
                        && profile.user == authentication.username
                        && authentication.host == format!("{}:{}", profile.host, profile.port)
                })
            }) {
                if let Some((_, password)) = self.auth_prefill.take() {
                    if let Some(response) = authentication.responses.first_mut() {
                        *response = password;
                    }
                    authentication.saved_requested = true;
                }
            }
        }
        let identity_editable = self.active_terminal.is_some()
            && self.active_profile.as_ref().is_some_and(|profile| {
                authentication.host == format!("{}:{}", profile.host, profile.port)
            });
        let mut submitted = None;
        let mut update_identity = false;
        let mut enter = false;
        ui.group(|ui| {
            let title = if authentication.source == sftp::AuthSource::PrivateKey {
                crate::i18n::text("msg.8d10596ba7cc98fe")
            } else {
                crate::i18n::text("msg.e4d557ef8fa947ba")
            };
            ui.strong(format!("{title} · {}", authentication.host));
            if authentication.source == sftp::AuthSource::Password {
                ui.horizontal(|ui| {
                    crate::ui_widgets::field_label(ui, crate::i18n::text("msg.b757e0dbb7f943fc"));
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut authentication.username)
                                .interactive(identity_editable)
                                .desired_width(ui.available_width())
                                .char_limit(256),
                        )
                        .changed()
                    {
                        for response in &mut authentication.responses {
                            response.zeroize();
                        }
                        authentication.saved_requested = true;
                    }
                });
            } else {
                ui.label(&authentication.username);
            }
            if (authentication.source != sftp::AuthSource::Password || authentication.is_retry())
                && !authentication.instructions.is_empty()
            {
                if authentication.is_retry() {
                    ui.colored_label(Color32::LIGHT_RED, &authentication.instructions);
                } else {
                    ui.label(&authentication.instructions);
                }
            }
            let mut next_focus: Option<usize> = None;
            egui::ScrollArea::vertical()
                .id_salt("ssh-auth-prompts")
                .max_height(200.0)
                .show(ui, |ui| {
                    let count = authentication.prompts.len();
                    for (index, (prompt, response)) in authentication
                        .prompts
                        .iter()
                        .zip(&mut authentication.responses)
                        .enumerate()
                    {
                        let field = ui
                            .horizontal(|ui| {
                                crate::ui_widgets::field_label(
                                    ui,
                                    if authentication.source == sftp::AuthSource::Password {
                                        crate::i18n::text("msg.ef0bd3590ecd08e1")
                                    } else {
                                        &prompt.text
                                    },
                                );
                                let button_width =
                                    if authentication.source == sftp::AuthSource::Password {
                                        crate::ui_widgets::CONTROL + ui.spacing().item_spacing.x
                                    } else {
                                        0.
                                    };
                                let field = ui.add(
                                    egui::TextEdit::singleline(&mut **response)
                                        .password(!prompt.echo)
                                        .desired_width(
                                            (ui.available_width() - button_width).max(40.),
                                        )
                                        .char_limit(4096),
                                );
                                if authentication.source == sftp::AuthSource::Password {
                                    let button = crate::ui_widgets::icon_button(
                                        ui,
                                        crate::ui_widgets::Icon::Vault,
                                        crate::i18n::text("msg.21ad6639e17daf9c"),
                                        false,
                                        true,
                                    );
                                    
                                    if button.clicked() {
                                        if let Some(key) = auth_vault_key_for_host(
                                            self.active_profile.as_ref(),
                                            self.credential_scope.as_deref(),
                                            self.legacy_credential_scope.as_deref(),
                                            &authentication.host,
                                            &authentication.username,
                                            vault,
                                        ) {
                                            response.zeroize();
                                            if vault.is_unlocked() {
                                                if vault.request_key(key) {
                                                    authentication.saved_requested = true;
                                                    authentication.vault_fetching = true;
                                                    ui.ctx().request_repaint_after(
                                                        Duration::from_millis(16),
                                                    );
                                                }
                                            } else if vault.may_have_vault() {
                                                vault.visible = true;
                                                authentication.saved_requested = true;
                                                authentication.vault_unlock_epoch =
                                                    Some(vault.cancellation_epoch());
                                            }
                                        }
                                    }
                                }
                                field
                            })
                            .inner;
                        if (index == 0 && authentication.focus_prompt) || next_focus == Some(index) {
                            field.request_focus();
                        }
                        if field.lost_focus()
                            && ui.input(|input| input.key_pressed(egui::Key::Enter))
                        {
                            if index + 1 < count {
                                next_focus = Some(index + 1);
                            } else {
                                enter = true;
                            }
                        }
                    }
                });
            if authentication.prompts.is_empty()
                && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
            {
                enter = true;
            }
            authentication.focus_prompt = false;
            crate::ui_widgets::dialog_actions(ui, |ui| {
                let cancel = ui.button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"));

                let proceed = crate::ui_widgets::primary_action(
                    ui,
                    crate::i18n::text("msg.a42aee58d60a7d2a"),
                );

                if (proceed.clicked() || enter) && !authentication.username.trim().is_empty() {
                    if identity_editable
                        && authentication.source == sftp::AuthSource::Password
                        && self
                            .active_profile
                            .as_ref()
                            .is_some_and(|profile| profile.user != authentication.username)
                    {
                        authentication.confirm_username = true;
                    } else {
                        submitted = Some(true);
                    }
                }
                if cancel.clicked() {
                    submitted = Some(false);
                }
            });
            if authentication.confirm_username {
                ui.label(crate::i18n::text("msg.9a569045b2377217"));
                crate::ui_widgets::right_actions(ui, |ui| {
                    if ui
                        .button(crate::i18n::text("msg.908db67155a3a51f"))
                        .clicked()
                    {
                        authentication.confirm_username = false;
                    }
                    if ui
                        .button(crate::i18n::text("msg.5647f5905f12a5a4"))
                        .clicked()
                    {
                        submitted = Some(true);
                    }
                    if crate::ui_widgets::primary_action(
                        ui,
                        crate::i18n::text("msg.932c512051e3ba5f"),
                    )
                    .clicked()
                    {
                        update_identity = true;
                        submitted = Some(true);
                    }
                });
            }
        });
        if submitted.is_none()
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            submitted = Some(false);
        }
        if let Some(submit) = submitted {
            if let Some(authentication) = self.authentication.take() {
                if submit
                    && identity_editable
                    && authentication.source == sftp::AuthSource::Password
                {
                    if let Some((target, old)) =
                        self.active_terminal.zip(self.active_profile.clone())
                    {
                        if old.user != authentication.username {
                            let mut profile = old.clone();
                            profile.user = authentication.username;
                            let password = authentication
                                .responses
                                .into_iter()
                                .next()
                                .unwrap_or_default();
                            let _ = authentication.answer.send(None);
                            self.pending_reauthentication =
                                Some((target, old, profile, password, update_identity));
                            return;
                        }
                    }
                }
                self.pending_vault_store = None;
                if submit
                    && matches!(
                        authentication.source,
                        sftp::AuthSource::Password | sftp::AuthSource::PrivateKey
                    )
                    && authentication.responses.len() == 1
                {
                    if let Some(key) = &self.credential_scope {
                        let secret = authentication.responses[0].clone();
                        if !secret.is_empty() {
                            let label = self
                                .active_profile
                                .as_ref()
                                .map(|p| {
                                    crate::tr_format!(
                                        "msg.7b4da790bd535a1c",
                                        p.name,
                                        p.user,
                                        p.host
                                    )
                                })
                                .unwrap_or_else(|| {
                                    crate::i18n::text("msg.e4d9656cf0492122").into()
                                });
                            self.pending_vault_store = Some(PendingVaultStore {
                                key: key.clone(),
                                label,
                                secret,
                                is_passphrase: authentication.source
                                    == sftp::AuthSource::PrivateKey,
                            });
                        }
                    }
                }
                let _ = authentication
                    .answer
                    .send(submit.then_some(authentication.responses));
                self.status = FileStatus::Phrase(if submit {
                    "msg.ea3608574671134b"
                } else {
                    "msg.5b7b44047877229a"
                });
            }
        }
    }

    fn edit_ui(&mut self, ui: &mut egui::Ui) {
        let Some(edit) = &mut self.edit else {
            return;
        };
        let mut submit = false;
        let mut cancel = false;
        ui.group(|ui| {
            match edit {
                Edit::Mkdir(name) => {
                    crate::ui_widgets::field_label(ui, crate::i18n::text("msg.7c7c627277b0109c"));
                    ui.text_edit_singleline(name);
                }
                Edit::Rename(from, name) => {
                    ui.label(crate::tr_format!("msg.54915664424efbb9", from = from));
                    ui.text_edit_singleline(name);
                }
                Edit::Chmod(path, mode) => {
                    ui.label(crate::tr_format!("msg.a99f3a20757e729a", path = path));
                    ui.text_edit_singleline(mode);
                }
                Edit::Remove {
                    path,
                    directory,
                    recursive,
                } => {
                    ui.label(if *directory {
                        crate::tr_format!("msg.1650bd659eeeac33", path = path)
                    } else {
                        crate::tr_format!("msg.9f16b33ebcb5fc92", path = path)
                    });
                    if *directory {
                        ui.checkbox(recursive, crate::i18n::text("msg.f0b366bbd9758e7a"));
                        if *recursive {
                            ui.colored_label(
                                Color32::LIGHT_RED,
                                crate::i18n::text("msg.e3b76e31cfbb689c"),
                            );
                        }
                    }
                }
            }
            let button = match edit {
                Edit::Remove {
                    recursive: true, ..
                } => crate::i18n::text("msg.32514ca9154ed31d"),
                Edit::Remove {
                    directory: true, ..
                } => crate::i18n::text("msg.9ffd9dcf140f9907"),
                Edit::Remove { .. } => crate::i18n::text("msg.e64c2d1687e342dc"),
                _ => crate::i18n::text("msg.e15f960d93eb4ee8"),
            };
            crate::ui_widgets::dialog_actions(ui, |ui| {
                cancel = ui
                    .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                    .clicked();
                submit = crate::ui_widgets::primary_action(ui, button).clicked();
            });
        });
        if cancel {
            self.edit = None;
            return;
        }
        if submit {
            let operation = match self.edit.as_ref().unwrap() {
                Edit::Mkdir(name) => remote_child(&self.remote_cwd, name).map(Operation::Mkdir),
                Edit::Rename(from, name) => {
                    remote_child(&remote_parent(from), name).map(|to| Operation::Rename {
                        from: from.clone(),
                        to,
                    })
                }
                Edit::Chmod(path, mode) => u32::from_str_radix(mode.trim(), 8)
                    .context(crate::i18n::text("msg.418c994abe766cb0"))
                    .and_then(|mode| {
                        if mode > 0o7777 {
                            bail!(crate::i18n::text("msg.d97bb758bb3196b3"));
                        }
                        Ok(Operation::Chmod {
                            path: path.clone(),
                            mode,
                        })
                    }),
                Edit::Remove {
                    path,
                    directory,
                    recursive,
                } => Ok(Operation::Remove {
                    path: path.clone(),
                    directory: *directory,
                    recursive: *recursive,
                }),
            };
            match operation {
                Ok(operation) => {
                    if self
                        .queue(
                            operation,
                            crate::i18n::text("msg.dbff94b4bdc78606").into(),
                            true,
                        )
                        .is_some()
                    {
                        self.edit = None;
                    }
                }
                Err(e) => self.error = e.to_string(),
            }
        }
    }
}

impl Drop for Manager {
    fn drop(&mut self) {
        self.password.zeroize();
        self.passphrase.zeroize();
    }
}



fn bytes(value: u64) -> String {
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



pub(crate) fn remote_parent(path: &str) -> String {
    path.trim_end_matches('/')
        .rsplit_once('/')
        .map(|(p, _)| if p.is_empty() { "/".into() } else { p.into() })
        .unwrap_or_else(|| "/".into())
}

pub(crate) fn remote_child(parent: &str, name: &str) -> Result<String> {
    if name.is_empty()
        || matches!(name, "." | "..")
        || name.contains('/')
        || name.contains('\\')
        || name.contains('\0')
    {
        bail!(crate::i18n::text("msg.26458df8786df00b"));
    }
    Ok(format!("{}/{}", parent.trim_end_matches('/'), name))
}

pub(crate) fn local_child(parent: &Path, name: &str) -> Result<PathBuf> {
    if name.is_empty()
        || matches!(name, "." | "..")
        || name.chars().any(|c| {
            c.is_control() || matches!(c, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*')
        })
        || name.ends_with('.')
        || name.ends_with(' ')
    {
        bail!(crate::i18n::text("msg.0655176851103f5d"));
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    let device_port = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"));
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || device_port.is_some_and(|port| {
        matches!(
            port,
            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
        )
    }) {
        bail!(crate::i18n::text("msg.8899ab9ba30f7745"));
    }
    Ok(parent.join(name))
}



fn explorer_tree(
    ui: &mut egui::Ui,
    path: &str,
    cache: &std::collections::HashMap<String, Vec<sftp::Entry>>,
    loading: &std::collections::HashSet<String>,
    selected: &mut Option<String>,
    requests: &mut Vec<String>,
    action: &mut Option<(String, u8)>,
    current: Option<&str>,
    reveal: Option<&str>,
    revealed: &mut bool,
    depth: usize,
) {
    if depth > 32 {
        return;
    }
    let Some(entries) = cache.get(path) else {
        ui.small(crate::i18n::text("msg.6aa67bce7b5da224"));
        if !loading.contains(path) {
            requests.push(path.into());
        }
        return;
    };
    let mut entries: Vec<_> = entries.iter().collect();
    entries.sort_by(|a, b| {
        b.directory
            .cmp(&a.directory)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    for entry in entries {
        let response = if entry.directory {
            let mut clicked = false;
            let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(
                ui.ctx(),
                ui.id().with(("ssh-tree-directory", &entry.path)),
                false,
            );
            if reveal.is_some_and(|path| within_directory(&entry.path, path)) {
                state.set_open(true);
            }
            let mut header = state.show_header(ui, |ui| {
                let response = directory_row(
                    ui,
                    Icon::Folder,
                    &entry.name,
                    selected.as_ref() == Some(&entry.path),
                    current == Some(entry.path.as_str()),
                );
                if reveal == Some(entry.path.as_str()) {
                    response.scroll_to_me(Some(egui::Align::Center));
                    *revealed = true;
                }
                clicked = response.clicked();
                response
            });
            if clicked {
                header.toggle();
            }
            let (_, response, _) = header.body(|ui| {
                explorer_tree(
                    ui,
                    &entry.path,
                    cache,
                    loading,
                    selected,
                    requests,
                    action,
                    current,
                    reveal,
                    revealed,
                    depth + 1,
                )
            });
            response.inner
        } else {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.add_space(ui.spacing().indent);
                crate::ui_widgets::icon_label_height(
                    ui,
                    Icon::File,
                    &entry.name,
                    selected.as_ref() == Some(&entry.path),
                    ui.spacing().interact_size.y,
                )
            })
            .inner
        };
        let response = response.interact(egui::Sense::click_and_drag());
        if response.clicked() {
            *selected = Some(entry.path.clone());
        }
        if response.double_clicked() && entry.regular {
            *action = Some((entry.path.clone(), 0));
        }
        response.dnd_set_drag_payload(FileDrag {
            remote: true,
            path: PathBuf::from(&entry.path),
            name: entry.name.clone(),
            directory: entry.directory,
        });
        response.context_menu(|ui| {
            if ui
                .add_enabled(
                    entry.regular,
                    egui::Button::new(crate::i18n::text("msg.ea1f40824607e0d1"))
                        .shortcut_text("Enter"),
                )
                .clicked()
            {
                *action = Some((entry.path.clone(), 0));
                ui.close_menu();
            }
            if ui
                .add(
                    egui::Button::new(crate::i18n::text("msg.94a38117f5e59648"))
                        .shortcut_text("Del"),
                )
                .clicked()
            {
                *action = Some((entry.path.clone(), 4));
                ui.close_menu();
            }
            ui.separator();
            if ui
                .button(crate::i18n::text("msg.8a7bdec19dc2f57a"))
                .clicked()
            {
                *action = Some((entry.path.clone(), 6));
                ui.close_menu();
            }
            ui.separator();
            if ui
                .button(crate::i18n::text("msg.bbe72e9c444ebdf2"))
                .clicked()
            {
                *action = Some((entry.path.clone(), 1));
                ui.close_menu();
            }
            if ui
                .add_enabled(
                    entry.regular,
                    egui::Button::new(crate::i18n::text("msg.f4d3777d558b8f8b")),
                )
                .clicked()
            {
                *action = Some((entry.path.clone(), 2));
                ui.close_menu();
            }
            ui.separator();
            if ui
                .add(
                    egui::Button::new(crate::i18n::text("msg.194306e20807e8a7"))
                        .shortcut_text("F2"),
                )
                .clicked()
            {
                *action = Some((entry.path.clone(), 3));
                ui.close_menu();
            }
            ui.separator();
            if ui
                .add(
                    egui::Button::new(crate::i18n::text("msg.94cb2e28c3d22d94"))
                        .shortcut_text("Alt+Enter"),
                )
                .clicked()
            {
                *action = Some((entry.path.clone(), 5));
                ui.close_menu();
            }
        });
    }
}

pub(crate) fn within_directory(root: &str, path: &str) -> bool {
    root == "/"
        || path == root
        || path
            .strip_prefix(root.trim_end_matches('/'))
            .is_some_and(|suffix| suffix.starts_with('/'))
}

fn directory_row(
    ui: &mut egui::Ui,
    icon: Icon,
    name: &str,
    selected: bool,
    current: bool,
) -> egui::Response {
    directory_row_elided(ui, icon, name, selected, current).0
}

fn directory_row_elided(
    ui: &mut egui::Ui,
    icon: Icon,
    name: &str,
    selected: bool,
    current: bool,
) -> (egui::Response, bool) {
    ui.scope(|ui| {
        let accent = ui.visuals().selection.stroke.color;
        if current {
            ui.visuals_mut().selection.bg_fill = accent.gamma_multiply(0.45);
            ui.visuals_mut().selection.stroke = egui::Stroke::new(1.5_f32, accent);
        }
        let (response, elided) = crate::ui_widgets::icon_label_elided(
            ui,
            icon,
            name,
            selected || current,
            ui.spacing().interact_size.y,
        );
        if current {
            let rect = response.rect.shrink(0.75);
            ui.painter()
                .rect_stroke(rect, 3.0, egui::Stroke::new(1.5_f32, accent));
            ui.painter().line_segment(
                [
                    egui::pos2(rect.left() + 1.5, rect.top() + 2.0),
                    egui::pos2(rect.left() + 1.5, rect.bottom() - 2.0),
                ],
                egui::Stroke::new(3.0_f32, accent),
            );
        }
        (response, elided)
    })
    .inner
}

pub(crate) fn posix_cd_command(path: &str) -> Option<String> {
    if path.is_empty() || path.contains('\0') || path.contains('\r') || path.contains('\n') {
        return None;
    }
    let escaped = path.replace('\'', "'\"'\"'");
    Some(format!("cd -- '{escaped}'\r"))
}

fn same_remote_path(a: &str, b: &str) -> bool {
    fn normalize(value: &str) -> &str {
        let trimmed = value.trim_end_matches('/');
        if trimmed.is_empty() && value.starts_with('/') {
            "/"
        } else {
            trimmed
        }
    }
    normalize(a) == normalize(b)
}


