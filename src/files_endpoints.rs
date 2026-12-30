use super::*;
use crate::files::ftp_adapter::{self, Profile as FtpProfile};
use anyhow::ensure;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
struct NetworkShareBinding {
    label: String,
    mount_root: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(default)]
struct SavedNetworkShare {
    name: String,
    group: String,
    protocol: crate::network_shares::Protocol,
    host: String,
    share: String,
}

impl Default for SavedNetworkShare {
    fn default() -> Self {
        Self {
            name: String::new(),
            group: String::new(),
            protocol: crate::network_shares::Protocol::Smb,
            host: String::new(),
            share: String::new(),
        }
    }
}

impl SavedNetworkShare {
    fn display_label(&self) -> String {
        let prefix = match self.protocol {
            crate::network_shares::Protocol::Smb => "SMB",
            crate::network_shares::Protocol::Nfs => "NFS",
        };
        let name = self.name.trim();
        if name.is_empty() {
            format!("{prefix} · {}", self.host.trim())
        } else {
            format!("{prefix} · {name}")
        }
    }
}

fn infer_network_mount_root(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    for marker in ["/gvfs/", "/quasar-shares/"] {
        if let Some(pos) = text.find(marker) {
            let prefix_len = pos + marker.len();
            let rest = &text[prefix_len..];
            if let Some(share_seg) = rest.split('/').next().filter(|s| !s.is_empty()) {
                return PathBuf::from(&text[..prefix_len + share_seg.len()]);
            }
        }
    }
    path.to_path_buf()
}

fn infer_network_share_label(mount_root: &Path) -> String {
    let fallback = mount_root
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| mount_root.to_string_lossy().into_owned());
    format!("SMB · {fallback}")
}

#[derive(Clone, PartialEq)]
enum Choice {
    Computer,
    NetworkShare(NetworkShareBinding),
    ActiveSsh,
    Ssh(Session),
    Ftp(FtpProfile),
}
fn file_profile_choice(profile: &FtpProfile) -> Choice {
    if profile.protocol == crate::ftp_ui::Protocol::Sftp {
        Choice::Ssh(profile.ssh_profile())
    } else {
        Choice::Ftp(profile.clone())
    }
}

fn choice_policy_block_key(
    choice: &Choice,
    policy: &crate::enterprise_policy::Policy,
) -> Option<&'static str> {
    match choice {
        Choice::Computer | Choice::NetworkShare(_) => None,
        Choice::ActiveSsh => (!policy.allow_ssh).then_some("msg.c1412715ab2ece66"),
        Choice::Ssh(profile) => {
            if !policy.allow_ssh {
                return Some("msg.c1412715ab2ece66");
            }
            let explorer = profile.explorer_profile();
            let is_scp = explorer.options.browser == crate::ssh_options::Browser::Scp;
            if is_scp && !policy.allow_scp {
                Some("msg.596ebff47c93b467")
            } else if !is_scp && !policy.allow_sftp {
                Some("msg.596ebff47c93b467")
            } else {
                None
            }
        }
        Choice::Ftp(_) => (!policy.allow_ftp).then_some("msg.596ebff47c93b467"),
    }
}

struct Pane {
    choice: Choice,
    manager: Option<Box<Manager>>,
    generation: u64,
}

impl Pane {
    fn new(choice: Choice, index: usize, socket: Option<&Path>) -> Self {
        let mut pane = Self {
            choice: Choice::ActiveSsh,
            manager: None,
            generation: 0,
        };
        pane.select(choice, index, socket);
        pane
    }
    fn select(&mut self, choice: Choice, index: usize, socket: Option<&Path>) {
        self.select_password(choice, index, socket, Zeroizing::new(String::new()));
    }
    fn select_password(
        &mut self,
        choice: Choice,
        index: usize,
        socket: Option<&Path>,
        password: Zeroizing<String>,
    ) {
        self.generation = self.generation.wrapping_add(1);
        self.manager = None;
        if choice != Choice::ActiveSsh {
            let mut manager = Box::new(Manager::new());
            manager.journal = None;
            manager.journal_warning.clear();
            manager.jobs.clear();
            manager.ui_namespace = if index == 0 {
                "files-left"
            } else {
                "files-right"
            };
            manager.local_editor = crate::text_editor::Editor::for_file_pane(index);
            manager.follow_terminal = false;
            match &choice {
                Choice::Computer => {
                    manager.panels.active = Side::Local;
                    manager.panels.local.local_mount_root = None;
                    manager.panels.local.mount_label = None;
                }
                Choice::NetworkShare(binding) => {
                    manager.panels.active = Side::Local;
                    manager.panels.local.local_mount_root = Some(binding.mount_root.clone());
                    manager.panels.local.mount_label = Some(binding.label.clone());
                }
                Choice::Ssh(profile) => {
                    let policy = crate::enterprise_policy::current();
                    if let Some(block_key) = choice_policy_block_key(&choice, &policy) {
                        manager.panels.active = Side::Remote;
                        manager.set_file_error_phrase(block_key);
                    } else {
                        let normalized =
                            crate::ssh_session_info::normalize_profile(profile.clone())
                                .unwrap_or_else(|_| profile.clone());
                        let explorer = normalized.explorer_profile().into_owned();
                        let compatibility =
                            explorer.options.browser == crate::ssh_options::Browser::Scp;
                        let needs_openssh = profile_needs_openssh_sftp(&explorer);
                        let (ssh_password, ssh_passphrase) = if !explorer.key.trim().is_empty() {
                            (Zeroizing::new(String::new()), password)
                        } else {
                            (password, Zeroizing::new(String::new()))
                        };
                        manager.configure_ssh_browser(&explorer);
                        if explorer.port != profile.port {
                            manager.credential_scope = Some(vault::profile_key(profile));
                        }
                        manager.active_profile = Some(explorer.clone());
                        manager.is_openssh_sftp = needs_openssh;
                        let is_prod = manager.is_profile_prod(&explorer);
                        let conflict_ctx =
                            Some(manager.make_sftp_conflict_context(&explorer, is_prod));
                        manager.connection = Some(if needs_openssh {
                            manager.start_openssh_sftp(
                                explorer,
                                ssh_password,
                                ssh_passphrase,
                                is_prod,
                            )
                        } else {
                            Connection::start_with_metrics_and_conflicts(
                                explorer,
                                ssh_password,
                                ssh_passphrase,
                                compatibility,
                                socket.map(Path::to_owned),
                                false,
                                conflict_ctx,
                            )
                        });
                        manager.connecting = true;
                        manager.status = FileStatus::Phrase("msg.4728c8072e97f02e");
                        manager.panels.active = Side::Remote;
                        manager.push_connection_log(
                            false,
                            format!(
                                "Connecting {} to {}:{} (user={})",
                                if needs_openssh {
                                    "OpenSSH SFTP"
                                } else if compatibility {
                                    "SCP"
                                } else {
                                    "SFTP"
                                },
                                profile.host,
                                profile.port,
                                profile.user
                            ),
                        );
                    }
                }
                Choice::Ftp(profile) => {
                    let policy = crate::enterprise_policy::current();
                    if let Some(block_key) = choice_policy_block_key(&choice, &policy) {
                        manager.panels.active = Side::Remote;
                        manager.ftp_mode = true;
                        manager.set_file_error_phrase(block_key);
                    } else {
                        let scope_key = profile.credential_key();
                        manager.credential_scope = Some(scope_key.clone());
                        manager.legacy_credential_scope = Some(profile.legacy_credential_key());
                        if !password.is_empty() {
                            manager.login_secret = Some((scope_key, password.clone()));
                        }
                        manager.active_profile = Some(Session {
                            name: profile.name.clone(),
                            environment: profile.environment.clone(),
                            credential_id: profile.credential_id.clone(),
                            host: profile.host.clone(),
                            user: profile.user.clone(),
                            port: profile.port,
                            jump: format!("ftp:{}", profile.port),
                            ..Default::default()
                        });
                        manager.connection = Some(ftp_adapter::start(profile.clone(), password));
                        manager.connecting = true;
                        manager.status = FileStatus::Phrase("msg.d497ec17a7fdd413");
                        manager.panels.active = Side::Remote;
                        manager.ftp_mode = true;
                        manager.ftp_security = profile.security;
                        manager.ftp_encrypted = profile.security != crate::ftp::Security::Plain;
                        manager.ftp_auth_tls_rejected = false;
                        let sec = match profile.security {
                            crate::ftp::Security::Plain => "Plain FTP",
                            crate::ftp::Security::Explicit => "Explicit FTPS",
                            crate::ftp::Security::Implicit => "Implicit FTPS",
                        };
                        manager.push_connection_log(
                            false,
                            format!(
                                "Opening {sec} connection to {}:{} (user={})",
                                profile.host, profile.port, profile.user
                            ),
                        );
                    }
                }
                Choice::ActiveSsh => unreachable!(),
            }
            manager.transport_endpoint =
                manager.active_profile.as_ref().map(Endpoint::from_profile);
            self.manager = Some(manager);
        }
        self.choice = choice;
    }
    fn side(&self) -> Side {
        if matches!(self.choice, Choice::Computer | Choice::NetworkShare(_)) {
            Side::Local
        } else {
            Side::Remote
        }
    }
    fn manager<'a>(&'a mut self, parent: &'a mut Manager) -> &'a mut Manager {
        self.manager.as_deref_mut().unwrap_or(parent)
    }
    fn binding(&mut self, parent: &mut Manager) -> String {
        let generation = self.generation;
        let side = self.side();
        let manager = self.manager(parent);
        format!(
            "{generation}:{}",
            if side == Side::Local {
                "computer".to_owned()
            } else {
                manager.endpoint()
            }
        )
    }
    fn ready(&mut self, parent: &mut Manager) -> bool {
        self.side() == Side::Local || self.manager(parent).connected
    }
    fn title(&self, parent: &Manager) -> String {
        match &self.choice {
            Choice::Computer => crate::i18n::text("msg.9329c3a242fdaae8").into(),
            Choice::NetworkShare(binding) => binding.label.clone(),
            Choice::ActiveSsh => parent
                .active_profile
                .as_ref()
                .filter(|_| parent.connected || parent.connecting)
                .map(|profile| format!("SSH · {}", profile.name))
                .unwrap_or_else(|| crate::i18n::text("msg.ab930ee1feb83789").into()),
            Choice::Ssh(profile) => format!("SFTP · {}", profile.name),
            Choice::Ftp(profile) => format!("FTP · {}", profile.name),
        }
    }
}

enum Work {
    Local(mpsc::Receiver<Result<()>>),
    Remote {
        pane: usize,
        id: u64,
        binding: String,
        completion: Arc<AtomicBool>,
        cancel: Arc<AtomicBool>,
    },
}
#[derive(Clone, Copy)]
enum ConflictNextPhase {
    Read,
    Write,
    Relay,
}
#[derive(Default)]
struct RelayProgress {
    done: std::sync::atomic::AtomicU64,
    total: std::sync::atomic::AtomicU64,
}
impl RelayProgress {
    fn amounts(&self) -> (u64, u64) {
        (
            self.done.load(Ordering::Relaxed),
            self.total.load(Ordering::Relaxed),
        )
    }
    fn set(&self, done: u64, total: u64) {
        self.done.store(done, Ordering::Relaxed);
        self.total.store(total, Ordering::Relaxed);
    }
}
enum RelayOutcome {
    Completed(u64),
    TargetExists {
        size: Option<u64>,
        mtime: Option<u64>,
    },
    FallbackToStaged,
}
struct RelayWork {
    receive: mpsc::Receiver<Result<RelayOutcome>>,
    progress: Arc<RelayProgress>,
}
enum Phase {
    Read,
    Reading(Work),
    Relay,
    Relaying(RelayWork),
    Write,
    Writing(Work),
    ResolvingConflict {
        prompt: crate::transfer_stage::ConflictPrompt,
        rx: mpsc::Receiver<Option<crate::transfer_stage::ConflictDecision>>,
        next: ConflictNextPhase,
    },
    Remove,
    Removing(Work),
}
#[cfg_attr(not(test), allow(dead_code))]
struct Transfer {
    source: usize,
    source_side: Side,
    target: usize,
    source_binding: Option<String>,
    target_binding: String,
    entry: Entry,
    destination: String,
    #[allow(dead_code)]
    temporary: Option<tempfile::TempDir>,
    staged: PathBuf,
    moving: bool,
    options: Options,
    batch_id: u64,
    conflict_resolved: bool,
    skipped: Arc<AtomicBool>,
    force_staged: bool,
    cancel: Arc<AtomicBool>,
    phase: Phase,
    read_progress: Arc<crate::file_ops::CopyProgress>,
    publish_progress: Arc<crate::file_ops::CopyProgress>,
    batch_done: Arc<std::sync::atomic::AtomicU64>,
    published_bytes: u64,
}

impl Transfer {
    fn direct_download(&self, target_side: Side) -> bool {
        !self.force_staged
            && self.source_side == Side::Remote
            && target_side == Side::Local
            && (!self.moving || !self.entry.directory)
    }

    fn direct_upload(&self, target_side: Side) -> bool {
        self.source_side == Side::Local && target_side == Side::Remote && !self.moving
    }
}

struct Comparison {
    cancel: Arc<AtomicBool>,
    receive: mpsc::Receiver<Option<([Vec<Entry>; 2], [HashSet<String>; 2])>>,
    bindings: [String; 2],
    roots: [String; 2],
}
enum ProfileReloadFailure {
    Spawn(String),
    Load(anyhow::Error),
    Interrupted,
}
impl ProfileReloadFailure {
    fn display(&self) -> String {
        match self {
            Self::Spawn(error) => crate::tr_format!("msg.e4dbf7a20d6d8086", error = error),
            Self::Load(error) => crate::tr_format!("msg.a6b19cc014f416ab", error = error),
            Self::Interrupted => {
                let error = crate::i18n::text("msg.e1b4a362e077ea90");
                crate::tr_format!("msg.a6b19cc014f416ab", error = error)
            }
        }
    }
}
struct ProfileReloadError {
    original: String,
    failure: ProfileReloadFailure,
}
impl Drop for Comparison {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}
struct PendingFtpOverwrite {
    source: usize,
    source_side: Side,
    target: usize,
    entries: Vec<Entry>,
    moving: bool,
    directory: Option<String>,
}

pub(in crate::files) struct Commander {
    panes: [Pane; 2],
    active: usize,
    queue: VecDeque<Transfer>,
    current: Option<Transfer>,
    ftp_profiles: Vec<FtpProfile>,
    ftp_reload: Option<mpsc::Receiver<Result<Vec<FtpProfile>>>>,
    profile_reload_error: Option<ProfileReloadError>,
    error: String,
    error_phrase: Option<(&'static str, String)>,
    error_detail: Option<(String, CommanderError)>,
    batch_failures: usize,
    result: String,
    confirm_move: Option<(usize, Vec<Entry>)>,
    confirm_ftp_overwrite: Option<PendingFtpOverwrite>,
    comparison: Option<Comparison>,
    compare_equal_next: bool,
    clipboard: Option<FileClipboard>,
    pending_cut_clipboard_epoch: Option<u64>,
    network_shares: Vec<SavedNetworkShare>,
    network_shares_reload: Option<mpsc::Receiver<Vec<SavedNetworkShare>>>,
    pending_network_share_pane: Option<usize>,
    pending_network_share_launch: Option<super::super::NetworkShareLaunchRequest>,
    wsl_places: Vec<crate::file_picker::WslDistroPlace>,
    wsl_reload: Option<mpsc::Receiver<Vec<crate::file_picker::WslDistroPlace>>>,
    workflows: DualPaneWorkflows,
    workflows_loaded: bool,
    workflows_load_rx: Option<mpsc::Receiver<PersistedWorkflows>>,
    compare_key: Option<(u64, String, u64, String, u64)>,
    compare_diff_cache: Option<Arc<HashMap<String, CompareDiffKind>>>,
    last_sync_cwds: [String; 2],
    sync_expecting: [Option<String>; 2],
}

enum CommanderError {
    FindFtpProfiles(String),
    StartComparison(String),
    UnsupportedEntry(String),
    Operation(anyhow::Error),
    Transfer { name: String, error: anyhow::Error },
}
#[derive(Debug)]
struct SharedTransferError(Arc<anyhow::Error>);
impl std::fmt::Display for SharedTransferError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:#}", self.0)
    }
}
impl std::error::Error for SharedTransferError {}
impl CommanderError {
    fn display(&self) -> String {
        match self {
            Self::FindFtpProfiles(error) => {
                crate::tr_format!("msg.35a2dd07d448ce71", error = error)
            }
            Self::StartComparison(e) => crate::tr_format!("msg.336d05eeebe23fba", e = e),
            Self::UnsupportedEntry(name) => crate::tr_format!("msg.65b43476c645bd06", name),
            Self::Operation(error) => format!("{error:#}"),
            Self::Transfer { name, error } => format!("{name}: {error:#}"),
        }
    }
}



impl Commander {
    pub(in crate::files) fn set_env_registry(&mut self, registry: &crate::env_labels::Registry) {
        for pane in &mut self.panes {
            if let Some(manager) = &mut pane.manager {
                manager.set_env_registry(registry);
            }
        }
    }

    pub(in crate::files) fn take_rejected_credential_ids(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        for pane in &mut self.panes {
            if let Some(manager) = &mut pane.manager {
                for cid in manager.take_rejected_credential_ids() {
                    if !out.contains(&cid) {
                        out.push(cid);
                    }
                }
            }
        }
        out
    }

    pub(in crate::files) fn collect_errors(
        &mut self,
        journal: &mut crate::connection_error_log::Journal,
    ) {
        for pane in &mut self.panes {
            if let Some(manager) = &mut pane.manager {
                manager.collect_errors(journal);
            }
        }
    }

    pub(in crate::files) fn has_active_connection(&self) -> bool {
        self.current.is_some()
            || self.panes.iter().any(|pane| {
                pane.manager.as_ref().is_some_and(|manager| manager.connection.is_some())
            })
    }

    pub(in crate::files) fn poll_native_exports(&mut self, ctx: &egui::Context) {
        for pane in &mut self.panes {
            if let Some(manager) = &mut pane.manager {
                manager.poll_native_export(ctx);
            }
        }
    }

    pub(in crate::files) fn has_active_transfer(&self) -> bool {
        self.current.is_some()
            || !self.queue.is_empty()
            || self.panes.iter().any(|pane| {
                pane.manager
                    .as_ref()
                    .is_some_and(|manager| manager.has_active_transfer())
            })
    }

    fn clear_error(&mut self) {
        self.error.clear();
        self.error_phrase = None;
        self.error_detail = None;
    }

    fn set_error_phrase(&mut self, key: &'static str) {
        self.error_detail = None;
        self.error = crate::i18n::text(key).to_owned();
        self.error_phrase = Some((key, self.error.clone()));
    }
    fn set_error_detail(&mut self, detail: CommanderError) {
        self.error_phrase = None;
        self.error = detail.display();
        self.error_detail = Some((self.error.clone(), detail));
    }
    pub(super) fn process_panel_pickers(
        &mut self,
        parent: &mut Manager,
        ctx: &egui::Context,
        broker: &mut crate::file_picker_broker::Broker,
    ) {
        for (index, pane) in self.panes.iter_mut().enumerate() {
            if let Some(manager) = &mut pane.manager {
                manager.local_editor.process_file_picker(ctx, broker);
                if index == self.active {
                    manager.process_panel_picker(ctx, broker);
                } else {
                    manager.panels.picker = None;
                    manager.panels.picker_request = None;
                    manager.panels.picker_entries = None;
                }
            }
        }
        if self.panes[self.active].manager.is_none() {
            parent.process_panel_picker(ctx, broker);
        } else {
            parent.panels.picker = None;
            parent.panels.picker_request = None;
            parent.panels.picker_entries = None;
        }
    }
    pub(in crate::files) fn open_network_folder_labeled(
        &mut self,
        parent: &mut Manager,
        path: PathBuf,
        mount_root: Option<PathBuf>,
        label: Option<String>,
    ) -> Result<()> {
        ensure!(
            path.is_absolute(),
            crate::i18n::text("msg.283a1b04cc966e10")
        );
        ensure!(
            self.current.is_none() && self.queue.is_empty(),
            crate::i18n::text("msg.f35c809845592ec1")
        );
        let target = self.pending_network_share_pane.take().unwrap_or_else(|| {
            if self.active == 1
                || matches!(self.panes[0].choice, Choice::NetworkShare(_))
                || !matches!(self.panes[1].choice, Choice::ActiveSsh)
                || parent.connected
            {
                self.active
            } else {
                1
            }
        });
        let manager = self.panes[target].manager(parent);
        ensure!(
            manager.editor.saving.is_none()
                && manager.editor.opening.is_none()
                && manager.editor.text == manager.editor.original
                && !manager.local_editor.has_unsaved_work(),
            crate::i18n::text("msg.1acc79719f0dfce8")
        );
        let root = mount_root.unwrap_or_else(|| infer_network_mount_root(&path));
        let display_label = label
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| infer_network_share_label(&root));
        self.panes[target].select(
            Choice::NetworkShare(NetworkShareBinding {
                label: display_label,
                mount_root: root,
            }),
            target,
            None,
        );
        self.panes[target].manager(parent).local_list(path);
        self.active = target;
        Ok(())
    }
    pub(in crate::files) fn open_file_connection(
        &mut self,
        parent: &mut Manager,
        profile: &FtpProfile,
        password: &mut Zeroizing<String>,
        socket: Option<&Path>,
    ) -> Result<()> {
        let target_choice = file_profile_choice(profile);
        let policy = crate::enterprise_policy::current();
        if let Some(block_key) = choice_policy_block_key(&target_choice, &policy) {
            self.set_error_phrase(block_key);
            bail!(crate::i18n::text(block_key));
        }
        ensure!(
            self.current.is_none() && self.queue.is_empty(),
            crate::i18n::text("msg.f35c809845592ec1")
        );
        let manager = self.panes[1].manager(parent);
        ensure!(
            manager.editor.saving.is_none()
                && manager.editor.opening.is_none()
                && manager.editor.text == manager.editor.original
                && !manager.local_editor.has_unsaved_work(),
            crate::i18n::text("msg.1acc79719f0dfce8")
        );
        let password = std::mem::replace(password, Zeroizing::new(String::new()));
        self.panes[1].select_password(file_profile_choice(profile), 1, socket, password);
        if let Some(manager) = &mut self.panes[1].manager {
            manager.set_env_registry(&parent.env_registry);
            manager.credential_scope = Some(profile.credential_key());
            manager.legacy_credential_scope = Some(profile.legacy_credential_key());
            if !profile.initial_path.is_empty() {
                manager.pending_initial_path = Some(profile.initial_path.clone());
            }
        }
        self.active = 1;
        Ok(())
    }
    pub(in crate::files) fn inherit_local(&mut self, parent: &Manager) {
        if let Some(manager) = &mut self.panes[0].manager {
            manager.local_cwd = parent.local_cwd.clone();
            manager.local_edit = parent.local_edit.clone();
            manager.local_entries = parent.local_entries.clone();
            manager.panels.local = parent.panels.local.clone();
            manager.panels.local_tree = parent.panels.local_tree.clone();
            manager.local_generation = manager.local_generation.max(parent.local_generation) + 1;
            manager.panels.root_request = manager.local_generation;
        }
    }
    pub(in crate::files) fn open_local_folder(&mut self, path: PathBuf) {
        if self.current.is_some() || !self.queue.is_empty() {
            self.error = crate::i18n::text("msg.f35c809845592ec1").into();
            return;
        }
        if self.panes[0].choice != Choice::Computer {
            if self.panes[0]
                .manager
                .as_ref()
                .is_some_and(|manager| manager.has_unsaved_editor_work())
            {
                self.error = crate::i18n::text("msg.1acc79719f0dfce8").into();
                return;
            }
            self.panes[0].select(Choice::Computer, 0, None);
        }
        if let Some(manager) = &mut self.panes[0].manager {
            manager.local_list(path);
        }
        self.active = 0;
    }
    pub(in crate::files) fn new() -> Self {
        let mut commander = Self {
            panes: [
                Pane::new(Choice::Computer, 0, None),
                Pane::new(Choice::ActiveSsh, 1, None),
            ],
            active: 0,
            queue: VecDeque::new(),
            current: None,
            ftp_profiles: Vec::new(),
            ftp_reload: None,
            profile_reload_error: None,
            error: String::new(),
            error_phrase: None,
            error_detail: None,
            batch_failures: 0,
            result: String::new(),
            confirm_move: None,
            confirm_ftp_overwrite: None,
            comparison: None,
            compare_equal_next: false,
            clipboard: None,
            pending_cut_clipboard_epoch: None,
            network_shares: Vec::new(),
            network_shares_reload: None,
            pending_network_share_pane: None,
            pending_network_share_launch: None,
            wsl_places: Vec::new(),
            wsl_reload: None,
            workflows: DualPaneWorkflows::default(),
            workflows_loaded: false,
            workflows_load_rx: None,
            compare_key: None,
            compare_diff_cache: None,
            last_sync_cwds: [String::new(), String::new()],
            sync_expecting: [None, None],
        };
        commander.start_workflows_load();
        commander
    }

    fn start_workflows_load(&mut self) {
        if self.workflows_loaded || self.workflows_load_rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        if thread::Builder::new()
            .name("file-workflows-load".into())
            .spawn(move || {
                let loaded = crate::storage::load::<PersistedWorkflows>("file-workflows.json")
                    .unwrap_or_default();
                let _ = tx.send(loaded);
                crate::ui_widgets::wake_ui();
            })
            .is_ok()
        {
            self.workflows_load_rx = Some(rx);
        }
    }

    fn poll_workflows_load(&mut self) {
        let Some(rx) = &self.workflows_load_rx else {
            return;
        };
        match rx.try_recv() {
            Ok(loaded) => {
                self.workflows_load_rx = None;
                self.workflows_loaded = true;
                for bm in loaded.bookmarks {
                    if !self
                        .workflows
                        .bookmarks
                        .iter()
                        .any(|existing| existing.scope == bm.scope && existing.path == bm.path)
                    {
                        self.workflows.bookmarks.push(bm);
                    }
                }
                for pair in loaded.saved_pairs {
                    if !self
                        .workflows
                        .saved_pairs
                        .iter()
                        .any(|existing| existing.id == pair.id)
                    {
                        self.workflows.saved_pairs.push(pair);
                    }
                }
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.workflows_load_rx = None;
                self.workflows_loaded = true;
            }
        }
    }

    fn save_workflows_async(&self) {
        let snapshot = PersistedWorkflows {
            saved_pairs: self.workflows.saved_pairs.clone(),
            bookmarks: self.workflows.bookmarks.clone(),
        };
        let _ = thread::Builder::new()
            .name("file-workflows-save".into())
            .spawn(move || {
                let _ = crate::storage::save("file-workflows.json", &snapshot);
            });
    }

    fn reload_wsl_places(&mut self) {
        if self.wsl_reload.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        if thread::Builder::new()
            .name("endpoint-wsl-places".into())
            .spawn(move || {
                let places = crate::file_picker::enumerate_wsl_places_from_registry();
                let _ = tx.send(places);
                crate::ui_widgets::wake_ui();
            })
            .is_ok()
        {
            self.wsl_reload = Some(rx);
        }
    }

    fn poll_wsl_places(&mut self) {
        let Some(rx) = &self.wsl_reload else {
            return;
        };
        match rx.try_recv() {
            Ok(places) => {
                self.wsl_places = places;
                self.wsl_reload = None;
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.wsl_reload = None;
            }
        }
    }

    fn pane_cwd(&mut self, parent: &mut Manager, index: usize) -> String {
        let side = self.panes[index].side();
        let manager = self.panes[index].manager(parent);
        if side == Side::Local {
            manager.local_cwd.to_string_lossy().into_owned()
        } else if !manager.explorer_root.is_empty() {
            manager.explorer_root.clone()
        } else {
            manager.remote_cwd.clone()
        }
    }

    fn pane_revision(&mut self, parent: &mut Manager, index: usize) -> u64 {
        let side = self.panes[index].side();
        let manager = self.panes[index].manager(parent);
        if side == Side::Local {
            manager.local_revision
        } else {
            manager.remote_revision
        }
    }

    fn pane_entries(&mut self, parent: &mut Manager, index: usize) -> Vec<Entry> {
        let side = self.panes[index].side();
        let root = self.pane_cwd(parent, index);
        let manager = self.panes[index].manager(parent);
        if side == Side::Local {
            manager
                .panels
                .local_tree
                .get(&root)
                .cloned()
                .unwrap_or_default()
        } else {
            manager.tree.get(&root).cloned().unwrap_or_default()
        }
    }

    fn pane_endpoint_spec(&mut self, parent: &mut Manager, index: usize) -> String {
        match &self.panes[index].choice {
            Choice::Computer => "local".to_owned(),
            Choice::NetworkShare(binding) => format!("share:{}", binding.label),
            Choice::Ssh(profile) => {
                format!("sftp:{}@{}:{}", profile.user, profile.host, profile.port)
            }
            Choice::Ftp(profile) => {
                format!("ftp:{}@{}:{}", profile.user, profile.host, profile.port)
            }
            Choice::ActiveSsh => {
                let manager = self.panes[index].manager(parent);
                manager
                    .active_profile
                    .as_ref()
                    .map(|p| format!("sftp:{}@{}:{}", p.user, p.host, p.port))
                    .unwrap_or_else(|| "active-ssh".to_owned())
            }
        }
    }

    fn pane_bookmark_scope(&mut self, parent: &mut Manager, index: usize) -> String {
        let side = self.panes[index].side();
        if side == Side::Local {
            bookmark_scope(Side::Local, None)
        } else {
            let spec = self.pane_endpoint_spec(parent, index);
            bookmark_scope(Side::Remote, Some(&spec))
        }
    }

    fn navigate_pane(&mut self, parent: &mut Manager, index: usize, path: String) {
        if path.is_empty() {
            return;
        }
        let side = self.panes[index].side();
        let manager = self.panes[index].manager(parent);
        if side == Side::Local {
            manager.panels.local.address = path.clone();
            manager.panels.local.selection = Default::default();
            manager.local_list(PathBuf::from(path));
        } else if manager.connected {
            manager.navigate_explorer(path, false);
        } else {
            manager.pending_initial_path = Some(path);
        }
    }

    fn apply_saved_pair_endpoint(
        &mut self,
        parent: &mut Manager,
        index: usize,
        endpoint_spec: &str,
        path: String,
        sessions: &[Session],
        socket: Option<&Path>,
    ) {
        let current_spec = self.pane_endpoint_spec(parent, index);
        if current_spec == endpoint_spec {
            self.navigate_pane(parent, index, path);
            return;
        }
        if endpoint_spec == "local" {
            self.select_pane_choice(parent, index, Choice::Computer, socket);
            self.navigate_pane(parent, index, path);
            return;
        }
        let target_key = endpoint_spec
            .strip_prefix("sftp:")
            .or_else(|| endpoint_spec.strip_prefix("ftp:"))
            .unwrap_or(endpoint_spec);
        let matched_choice = if endpoint_spec.starts_with("ftp:") {
            self.ftp_profiles
                .iter()
                .find(|p| format!("{}@{}:{}", p.user, p.host, p.port) == target_key)
                .map(file_profile_choice)
        } else {
            sessions
                .iter()
                .find(|p| format!("{}@{}:{}", p.user, p.host, p.port) == target_key)
                .cloned()
                .map(Choice::Ssh)
                .or_else(|| {
                    self.ftp_profiles
                        .iter()
                        .find(|p| format!("{}@{}:{}", p.user, p.host, p.port) == target_key)
                        .map(file_profile_choice)
                })
        };
        if let Some(choice) = matched_choice {
            self.select_pane_choice(parent, index, choice, socket);
            let manager = self.panes[index].manager(parent);
            if manager.connected {
                manager.navigate_explorer(path, false);
            } else {
                manager.pending_initial_path = Some(path);
            }
        } else {
            self.navigate_pane(parent, index, path);
        }
    }

    fn poll_sync_browsing(&mut self, parent: &mut Manager) {
        let cwd0 = self.pane_cwd(parent, 0);
        let cwd1 = self.pane_cwd(parent, 1);
        if !self.workflows.sync_browsing.enabled {
            self.last_sync_cwds = [cwd0, cwd1];
            self.sync_expecting = [None, None];
            return;
        }
        let mut left_user_changed = false;
        let mut right_user_changed = false;
        if cwd0 != self.last_sync_cwds[0] {
            self.last_sync_cwds[0] = cwd0.clone();
            if self.sync_expecting[0].take().as_deref() != Some(cwd0.as_str()) {
                left_user_changed = true;
            }
        }
        if cwd1 != self.last_sync_cwds[1] {
            self.last_sync_cwds[1] = cwd1.clone();
            if self.sync_expecting[1].take().as_deref() != Some(cwd1.as_str()) {
                right_user_changed = true;
            }
        }
        if left_user_changed {
            let target_side = self.panes[1].side();
            if self.panes[1].ready(parent) {
                if let Some(target_path) = compute_synced_target_path(
                    &self.workflows.sync_browsing.left_root,
                    &cwd0,
                    &self.workflows.sync_browsing.right_root,
                    target_side,
                ) {
                    if target_path != cwd1 {
                        self.sync_expecting[1] = Some(target_path.clone());
                        self.navigate_pane(parent, 1, target_path);
                    }
                }
            }
        } else if right_user_changed {
            let target_side = self.panes[0].side();
            if self.panes[0].ready(parent) {
                if let Some(target_path) = compute_synced_target_path(
                    &self.workflows.sync_browsing.right_root,
                    &cwd1,
                    &self.workflows.sync_browsing.left_root,
                    target_side,
                ) {
                    if target_path != cwd0 {
                        self.sync_expecting[0] = Some(target_path.clone());
                        self.navigate_pane(parent, 0, target_path);
                    }
                }
            }
        }
    }

    fn sync_folder_compare(&mut self, parent: &mut Manager) {
        if !self.workflows.compare.active {
            self.compare_key = None;
            self.compare_diff_cache = None;
            for index in 0..2 {
                let side = self.panes[index].side();
                let manager = self.panes[index].manager(parent);
                let view = if side == Side::Local {
                    &mut manager.panels.local
                } else {
                    &mut manager.panels.remote
                };
                view.compare_diffs = None;
                view.compare_hide_identical = false;
            }
            return;
        }
        let left_rev = self.pane_revision(parent, 0);
        let right_rev = self.pane_revision(parent, 1);
        let left_root = self.pane_cwd(parent, 0);
        let right_root = self.pane_cwd(parent, 1);
        let key = (
            left_rev,
            left_root,
            right_rev,
            right_root,
            self.workflows.compare.tolerance_secs,
        );
        if self.compare_key.as_ref() != Some(&key) {
            let left_entries = self.pane_entries(parent, 0);
            let right_entries = self.pane_entries(parent, 1);
            self.workflows.compare.recompute(&left_entries, &right_entries);
            self.compare_diff_cache = Some(Arc::new(self.workflows.compare.diff_map()));
            self.compare_key = Some(key);
        }
        let hide_identical = self.workflows.compare.hide_identical;
        for index in 0..2 {
            let side = self.panes[index].side();
            let manager = self.panes[index].manager(parent);
            let view = if side == Side::Local {
                &mut manager.panels.local
            } else {
                &mut manager.panels.remote
            };
            view.compare_diffs = self.compare_diff_cache.clone();
            view.compare_hide_identical = hide_identical;
        }
    }

    fn show_workflows_bar(
        &mut self,
        ui: &mut egui::Ui,
        parent: &mut Manager,
        sessions: &[Session],
        socket: Option<&Path>,
    ) {
        let left_cwd = self.pane_cwd(parent, 0);
        let right_cwd = self.pane_cwd(parent, 1);
        let left_ready = self.panes[0].ready(parent) && !left_cwd.is_empty();
        let right_ready = self.panes[1].ready(parent) && !right_cwd.is_empty();
        let left_scope = self.pane_bookmark_scope(parent, 0);
        let right_scope = self.pane_bookmark_scope(parent, 1);
        let left_ep_spec = self.pane_endpoint_spec(parent, 0);
        let right_ep_spec = self.pane_endpoint_spec(parent, 1);
        let left_title = self.panes[0].title(parent);
        let right_title = self.panes[1].title(parent);

        let mut nav_pane: Option<(usize, String)> = None;
        let mut apply_pair: Option<SavedSftpPair> = None;
        let mut changed = false;

        ui.horizontal_wrapped(|ui| {
            let compare_active = self.workflows.compare.active;
            if ui
                .add(
                    egui::Button::new(crate::i18n::text("msg.b28808f8ef685044"))
                        .selected(compare_active),
                )
                .clicked()
            {
                self.workflows.compare.active = !compare_active;
                self.compare_key = None;
            }
            if self.workflows.compare.active {
                ui.checkbox(
                    &mut self.workflows.compare.hide_identical,
                    crate::i18n::text("msg.3324ef77a591172e"),
                );
            }

            let sync_enabled = self.workflows.sync_browsing.enabled;
            if ui
                .add(
                    egui::Button::new(crate::i18n::text("msg.9994e71d358b63c8"))
                        .selected(sync_enabled),
                )
                .clicked()
            {
                let next = !sync_enabled;
                self.workflows.sync_browsing.enabled = next;
                if next {
                    self.workflows.sync_browsing.left_root = left_cwd.clone();
                    self.workflows.sync_browsing.right_root = right_cwd.clone();
                    self.last_sync_cwds = [left_cwd.clone(), right_cwd.clone()];
                }
                self.sync_expecting = [None, None];
            }

            ui.menu_button(crate::i18n::text("msg.2f9306ea939c2745"), |ui| {
                crate::ui_widgets::configure_singleline_menu(ui);
                if ui
                    .add_enabled(
                        left_ready,
                        egui::Button::new(crate::i18n::text("msg.2e3f33f0e598aaee")),
                    )
                    .clicked()
                {
                    let label = left_cwd
                        .rsplit(['/', '\\'])
                        .find(|s| !s.is_empty())
                        .unwrap_or(&left_cwd)
                        .to_owned();
                    self.workflows
                        .add_bookmark(left_scope.clone(), label, left_cwd.clone());
                    changed = true;
                    ui.close();
                }
                if ui
                    .add_enabled(
                        right_ready,
                        egui::Button::new(crate::i18n::text("msg.cec4681805e8dacb")),
                    )
                    .clicked()
                {
                    let label = right_cwd
                        .rsplit(['/', '\\'])
                        .find(|s| !s.is_empty())
                        .unwrap_or(&right_cwd)
                        .to_owned();
                    self.workflows
                        .add_bookmark(right_scope.clone(), label, right_cwd.clone());
                    changed = true;
                    ui.close();
                }
                let left_items: Vec<(String, String)> = self
                    .workflows
                    .bookmarks_for_scope(&left_scope)
                    .into_iter()
                    .map(|b| (b.label.clone(), b.path.clone()))
                    .collect();
                let right_items: Vec<(String, String)> = self
                    .workflows
                    .bookmarks_for_scope(&right_scope)
                    .into_iter()
                    .map(|b| (b.label.clone(), b.path.clone()))
                    .collect();
                if !left_items.is_empty() || !right_items.is_empty() {
                    ui.separator();
                }
                for (_label, path) in left_items {
                    ui.horizontal(|ui| {
                        let caption = crate::tr_format!("msg.0fcc290e0533927f", path = &path);
                        if ui.button(caption).clicked() {
                            nav_pane = Some((0, path.clone()));
                            ui.close();
                        }
                        if icon_button(
                            ui,
                            Icon::Close,
                            crate::i18n::text("msg.49d393ecb153faa2"),
                            false,
                            true,
                        )
                        .clicked()
                        {
                            if self.workflows.remove_bookmark(&left_scope, &path) {
                                changed = true;
                            }
                        }
                    });
                }
                for (_label, path) in right_items {
                    ui.horizontal(|ui| {
                        let caption = crate::tr_format!("msg.c903a2d9c462fa56", path = &path);
                        if ui.button(caption).clicked() {
                            nav_pane = Some((1, path.clone()));
                            ui.close();
                        }
                        if icon_button(
                            ui,
                            Icon::Close,
                            crate::i18n::text("msg.49d393ecb153faa2"),
                            false,
                            true,
                        )
                        .clicked()
                        {
                            if self.workflows.remove_bookmark(&right_scope, &path) {
                                changed = true;
                            }
                        }
                    });
                }
            });

            ui.menu_button(crate::i18n::text("msg.1191961920076466"), |ui| {
                crate::ui_widgets::configure_singleline_menu(ui);
                if ui
                    .add_enabled(
                        left_ready && right_ready,
                        egui::Button::new(crate::i18n::text("msg.3a3504169574b4c8")),
                    )
                    .clicked()
                {
                    let pair_id =
                        format!("{left_ep_spec}:{left_cwd}::{right_ep_spec}:{right_cwd}");
                    let label = format!(
                        "{} · {} <-> {} · {}",
                        left_title,
                        left_cwd,
                        right_title,
                        right_cwd
                    );
                    self.workflows.save_pair(SavedSftpPair {
                        id: pair_id,
                        label,
                        left_endpoint: left_ep_spec.clone(),
                        left_path: left_cwd.clone(),
                        right_endpoint: right_ep_spec.clone(),
                        right_path: right_cwd.clone(),
                    });
                    changed = true;
                    ui.close();
                }
                let pairs = self.workflows.saved_pairs.clone();
                if !pairs.is_empty() {
                    ui.separator();
                }
                for pair in pairs {
                    ui.horizontal(|ui| {
                        if ui.button(&pair.label).clicked() {
                            apply_pair = Some(pair.clone());
                            ui.close();
                        }
                        if icon_button(
                            ui,
                            Icon::Close,
                            crate::i18n::text("msg.9694f75eb55b9fa5"),
                            false,
                            true,
                        )
                        .clicked()
                        {
                            if self.workflows.remove_pair(&pair.id) {
                                changed = true;
                            }
                        }
                    });
                }
            });
        });

        if changed {
            self.save_workflows_async();
        }
        if let Some((pane_idx, path)) = nav_pane {
            self.navigate_pane(parent, pane_idx, path);
        }
        if let Some(pair) = apply_pair {
            self.apply_saved_pair_endpoint(
                parent,
                0,
                &pair.left_endpoint,
                pair.left_path,
                sessions,
                socket,
            );
            self.apply_saved_pair_endpoint(
                parent,
                1,
                &pair.right_endpoint,
                pair.right_path,
                sessions,
                socket,
            );
        }
    }
    fn sync_clipboard_to_pane(&mut self, index: usize, parent: &mut Manager) -> Option<u64> {
        let before = self.clipboard.as_ref().map(|clip| clip.epoch);
        let clip = self.clipboard.clone();
        let manager = self.panes[index].manager(parent);
        manager.panels.clipboard = clip;
        before
    }
    fn sync_clipboard_from_pane(
        &mut self,
        index: usize,
        parent: &mut Manager,
        before_epoch: Option<u64>,
    ) {
        let manager = self.panes[index].manager(parent);
        if let Some(cleared) = manager.panels.cleared_clipboard_epoch.take() {
            if self.clipboard.as_ref().is_some_and(|c| c.epoch == cleared) {
                self.clipboard = None;
            }
        }
        let after = manager.panels.clipboard.as_ref().map(|clip| clip.epoch);
        if after != before_epoch {
            self.clipboard = manager.panels.clipboard.clone();
        }
    }
    pub(in crate::files) fn enqueue_explorer_move(
        &mut self,
        parent: &mut Manager,
        side: Side,
        entries: Vec<Entry>,
        directory: String,
    ) {
        self.inherit_local(parent);
        let source = usize::from(side == Side::Remote);
        self.enqueue(
            parent,
            source,
            side,
            1 - source,
            entries,
            true,
            Some(directory),
        );
    }

    pub(in crate::files) fn poll_explorer(&mut self, parent: &mut Manager) {
        self.poll(parent);
        if !self.error.is_empty() {
            parent.error = std::mem::take(&mut self.error);
            parent.error_phrase = None;
            parent.error_detail = None;
            self.error_phrase = None;
            self.error_detail = None;
        }
        if !self.result.is_empty() {
            parent.status = FileStatus::External(std::mem::take(&mut self.result));
        }
    }
    fn reload_profiles(&mut self, path: PathBuf) {
        if self.ftp_reload.is_some() {
            return;
        }
        let (send, receive) = mpsc::channel();
        match thread::Builder::new()
            .name("endpoint-profiles".into())
            .spawn(move || {
                use std::io::Read;
                let result = (|| -> Result<Vec<FtpProfile>> {
                    let file = match std::fs::File::open(&path) {
                        Ok(file) => file,
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                            return Ok(Vec::new())
                        }
                        Err(error) => return Err(error.into()),
                    };
                    let mut bytes = Vec::new();
                    file.take(4 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
                    if bytes.len() > 4 * 1024 * 1024 {
                        bail!(crate::file_ops::LocalizedFileError("msg.8a8ef9da64532efd"));
                    }
                    Ok(serde_json::from_slice(&bytes)?)
                })();
                let _ = send.send(result);
            }) {
            Ok(_) => self.ftp_reload = Some(receive),
            Err(error) => {
                self.set_profile_reload_error(ProfileReloadFailure::Spawn(error.to_string()))
            }
        }
    }
    fn reload_network_shares(&mut self) {
        if self.network_shares_reload.is_some() {
            return;
        }
        let Ok(path) = crate::storage::path("network-shares.json") else {
            return;
        };
        let (send, receive) = mpsc::channel();
        if thread::Builder::new()
            .name("endpoint-shares".into())
            .spawn(move || {
                use std::io::Read;
                let shares = (|| -> Result<Vec<SavedNetworkShare>> {
                    let file = match std::fs::File::open(&path) {
                        Ok(file) => file,
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                            return Ok(Vec::new())
                        }
                        Err(error) => return Err(error.into()),
                    };
                    let mut bytes = Vec::new();
                    file.take(4 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
                    if bytes.len() > 4 * 1024 * 1024 {
                        return Ok(Vec::new());
                    }
                    Ok(serde_json::from_slice(&bytes)?)
                })()
                .unwrap_or_default();
                let _ = send.send(shares);
            })
            .is_ok()
        {
            self.network_shares_reload = Some(receive);
        }
    }
    fn poll_network_shares_reload(&mut self) {
        let Some(receive) = &self.network_shares_reload else {
            return;
        };
        match receive.try_recv() {
            Ok(shares) => {
                self.network_shares = shares;
                self.network_shares_reload = None;
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(_) => {
                self.network_shares_reload = None;
            }
        }
    }
    fn poll_profile_reload(&mut self) {
        self.poll_network_shares_reload();
        let Some(receive) = &self.ftp_reload else {
            return;
        };
        let result = match receive.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => {
                self.ftp_reload = None;
                self.set_profile_reload_error(ProfileReloadFailure::Interrupted);
                return;
            }
        };
        self.ftp_reload = None;
        match result {
            Ok(profiles) => {
                self.ftp_profiles = profiles;
                if self
                    .profile_reload_error
                    .take()
                    .is_some_and(|previous| previous.original == self.error)
                {
                    self.error.clear();
                }
            }
            Err(error) => self.set_profile_reload_error(ProfileReloadFailure::Load(error)),
        }
    }
    fn set_profile_reload_error(&mut self, failure: ProfileReloadFailure) {
        let original = failure.display();
        self.error.clone_from(&original);
        self.profile_reload_error = Some(ProfileReloadError { original, failure });
    }
    fn selector(
        &mut self,
        ui: &mut egui::Ui,
        index: usize,
        parent: &mut Manager,
        sessions: &[Session],
        socket: Option<&Path>,
    ) {
        let policy = crate::enterprise_policy::current();
        let mut entries: Vec<(String, String, Choice)> = sessions
            .iter()
            .map(|p| (p.group.clone(), p.name.clone(), Choice::Ssh(p.clone())))
            .filter(|(_, _, c)| {
                !policy.hide_disabled_ui || choice_policy_block_key(c, &policy).is_none()
            })
            .collect();
        for profile in &self.ftp_profiles {
            let choice = file_profile_choice(profile);
            if policy.hide_disabled_ui && choice_policy_block_key(&choice, &policy).is_some() {
                continue;
            }
            if !entries.iter().any(|(_, _, existing)| *existing == choice) {
                entries.push((profile.group.clone(), profile.name.clone(), choice));
            }
        }
        entries.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
        let mut choice = self.panes[index].choice.clone();
        let mut picked = false;
        let mut picked_wsl: Option<PathBuf> = None;
        let mut picked_share: Option<SavedNetworkShare> = None;
        let popup_id = ui.make_persistent_id(("endpoint-popup", index));
        let width = ui.available_width().max(40.0);
        let button_text = format!("{}  ▾", self.panes[index].title(parent));
        let button_response = ui.add_sized(
            [width, ui.spacing().interact_size.y],
            egui::Button::new(egui::RichText::new(button_text)).truncate(),
        );
        if button_response.clicked() {
            egui::Popup::toggle_id(ui.ctx(), popup_id);
            self.active = index;
            self.reload_wsl_places();
            self.reload_network_shares();
            match crate::storage::path("ftp-profiles.json") {
                Ok(path) => self.reload_profiles(path),
                Err(error) => {
                    self.set_error_detail(CommanderError::FindFtpProfiles(format!("{error:#}")))
                }
            }
        }
        egui::Popup::from_response(&button_response)
            .id(popup_id)
            .open_memory(None)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_min_width(width.clamp(160.0, 360.0));
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .show(ui, |ui| {
                        if ui
                            .selectable_value(
                                &mut choice,
                                Choice::Computer,
                                crate::i18n::text("msg.9b71c02defb967c3"),
                            )
                            .clicked()
                        {
                            picked = true;
                            egui::Popup::close_all(ui.ctx());
                        }
                        if !self.wsl_places.is_empty() {
                            ui.collapsing("WSL", |ui| {
                                for place in &self.wsl_places {
                                    if ui.selectable_label(false, &place.name).clicked() {
                                        picked_wsl = Some(place.unc_root.clone());
                                        egui::Popup::close_all(ui.ctx());
                                    }
                                }
                            });
                        }
                        if !self.network_shares.is_empty() {
                            ui.collapsing("SMB / NFS", |ui| {
                                for share in &self.network_shares {
                                    let label = share.display_label();
                                    let selected = matches!(
                                        &self.panes[index].choice,
                                        Choice::NetworkShare(binding) if binding.label == label
                                    );
                                    if ui.selectable_label(selected, &label).clicked() {
                                        picked_share = Some(share.clone());
                                        egui::Popup::close_all(ui.ctx());
                                    }
                                }
                            });
                        }
                        let groups: std::collections::BTreeSet<_> =
                            entries.iter().map(|(group, _, _)| group.clone()).collect();
                        for group in groups {
                            let mut items = |ui: &mut egui::Ui| {
                                for (_, name, value) in
                                    entries.iter().filter(|(g, _, _)| g == &group)
                                {
                                    let allowed =
                                        choice_policy_block_key(value, &policy).is_none();
                                    let resp = ui.add_enabled_ui(allowed, |ui| {
                                        ui.selectable_value(&mut choice, value.clone(), name)
                                    });
                                    let item_resp = if allowed {
                                        resp.inner
                                    } else {
                                        resp.inner.on_disabled_hover_text(crate::i18n::text(
                                            "msg.7f4038cdff214ba3",
                                        ))
                                    };
                                    if allowed && item_resp.clicked() {
                                        picked = true;
                                        egui::Popup::close_all(ui.ctx());
                                    }
                                }
                            };
                            if group.is_empty() {
                                items(ui);
                            } else {
                                ui.collapsing(&group, items);
                            }
                        }
                    });
            });
        if let Some(share) = picked_share {
            self.pending_network_share_pane = Some(index);
            self.pending_network_share_launch = Some(super::super::NetworkShareLaunchRequest {
                name: share.name,
                group: share.group,
                protocol: share.protocol,
            });
            self.active = index;
            return;
        }
        if let Some(wsl_root) = picked_wsl {
            let manager = self.panes[index].manager(parent);
            if manager.has_unsaved_editor_work() {
                self.error = crate::i18n::text("msg.1acc79719f0dfce8").into();
                return;
            }
            if !matches!(
            self.panes[index].choice,
            Choice::Computer | Choice::NetworkShare(_)
        ) {
                self.panes[index].select(Choice::Computer, index, None);
            }
            self.panes[index].manager(parent).local_list(wsl_root);
            self.active = index;
            return;
        }
        let disconnected_remote = self.panes[index].side() == Side::Remote && {
            let manager = self.panes[index].manager(parent);
            !manager.connected && !manager.connecting
        };
        if choice != self.panes[index].choice || (picked && disconnected_remote) {
            self.select_pane_choice(parent, index, choice, socket);
        }
    }
    fn select_pane_choice(
        &mut self,
        parent: &mut Manager,
        index: usize,
        choice: Choice,
        socket: Option<&Path>,
    ) {
        let policy = crate::enterprise_policy::current();
        if let Some(block_key) = choice_policy_block_key(&choice, &policy) {
            self.set_error_phrase(block_key);
            return;
        }
        let manager = self.panes[index].manager(parent);
        if manager.has_unsaved_editor_work() {
            self.error = crate::i18n::text("msg.1acc79719f0dfce8").into();
            return;
        }
        let scopes = self
            .ftp_profiles
            .iter()
            .find(|profile| file_profile_choice(profile) == choice)
            .map(|profile| (profile.credential_key(), profile.legacy_credential_key()));
        let existing_scopes = (choice == self.panes[index].choice)
            .then(|| {
                self.panes[index].manager.as_ref().map(|manager| {
                    (
                        manager.credential_scope.clone(),
                        manager.legacy_credential_scope.clone(),
                    )
                })
            })
            .flatten();
        self.panes[index].select(choice, index, socket);
        if let Some(manager) = &mut self.panes[index].manager {
            manager.set_env_registry(&parent.env_registry);
            if let Some((scope, legacy_scope)) = scopes {
                manager.credential_scope = Some(scope);
                manager.legacy_credential_scope = Some(legacy_scope);
            } else if let Some((scope, legacy_scope)) = existing_scopes {
                if manager.credential_scope.is_none() {
                    manager.credential_scope = scope;
                }
                if manager.legacy_credential_scope.is_none() {
                    manager.legacy_credential_scope = legacy_scope;
                }
            }
        }
        self.active = index;
    }
    fn reconnect_pane_plain_ftp(
        &mut self,
        parent: &mut Manager,
        index: usize,
        socket: Option<&Path>,
    ) {
        if let Choice::Ftp(mut profile) = self.panes[index].choice.clone() {
            profile.security = crate::ftp::Security::Plain;
            let cached_password = self.panes[index]
                .manager
                .as_ref()
                .and_then(|m| m.login_secret.as_ref().map(|(_, pw)| pw.clone()))
                .unwrap_or_else(|| Zeroizing::new(String::new()));
            let existing_scopes = self.panes[index].manager.as_ref().map(|manager| {
                (
                    manager.credential_scope.clone(),
                    manager.legacy_credential_scope.clone(),
                )
            });
            self.panes[index].select_password(
                Choice::Ftp(profile.clone()),
                index,
                socket,
                cached_password,
            );
            if let Some(manager) = &mut self.panes[index].manager {
                manager.set_env_registry(&parent.env_registry);
                if let Some((scope, legacy_scope)) = existing_scopes {
                    if let Some(scope) = scope {
                        manager.credential_scope = Some(scope);
                    }
                    if let Some(legacy_scope) = legacy_scope {
                        manager.legacy_credential_scope = Some(legacy_scope);
                    }
                }
            }
            self.active = index;
        }
    }
    fn reconnect_pane(&mut self, parent: &mut Manager, index: usize, socket: Option<&Path>) {
        let choice = self.panes[index].choice.clone();
        if !matches!(
            choice,
            Choice::Computer | Choice::NetworkShare(_) | Choice::ActiveSsh
        ) {
            self.select_pane_choice(parent, index, choice, socket);
        }
    }
    
    

    
    
    
    
    
    
    pub(in crate::files) fn show_dialogs(&mut self, ctx: &egui::Context) {
        for pane in &mut self.panes {
            if let Some(manager) = &mut pane.manager {
                manager.editor_ui(ctx);
                manager.local_editor.show(ctx);
                manager.panel_dialogs(ctx);
                manager.show_external_edit_conflict_dialog(ctx);
                manager.smartcard_touch_windows(ctx);
            }
        }
    }
    #[cfg_attr(not(test), allow(dead_code))]
    pub(in crate::files) fn take_markdown_action(
        &mut self,
    ) -> Option<crate::document_reader::MarkdownAction> {
        for pane in &mut self.panes {
            if let Some(manager) = &mut pane.manager {
                if let Some(action) = manager.take_local_and_remote_markdown_action() {
                    return Some(action);
                }
            }
        }
        None
    }
    pub(in crate::files) fn take_pending_image_open(&mut self) -> Option<PathBuf> {
        for pane in &mut self.panes {
            if let Some(manager) = &mut pane.manager {
                if let Some(path) = manager.pending_image_open.take() {
                    return Some(path);
                }
            }
        }
        None
    }
    pub(in crate::files) fn take_pending_network_share_launch(
        &mut self,
    ) -> Option<super::super::NetworkShareLaunchRequest> {
        self.pending_network_share_launch.take()
    }
    pub(in crate::files) fn cancel_comparison(&mut self) {
        self.comparison = None;
    }
    fn compare_panels(&mut self, parent: &mut Manager) {
        let mut listings = Vec::new();
        let mut roots = Vec::new();
        let mut bindings = Vec::new();
        for pane in &mut self.panes {
            bindings.push(pane.binding(parent));
            let side = pane.side();
            let manager = pane.manager(parent);
            let root = if side == Side::Local {
                manager.local_cwd.to_string_lossy().to_string()
            } else {
                manager.explorer_root.clone()
            };
            let entries = if side == Side::Local {
                manager.panels.local_tree.get(&root)
            } else {
                manager.tree.get(&root)
            };
            let Some(entries) = entries else {
                self.set_error_phrase("msg.72a6e1f28c1e649a");
                return;
            };
            roots.push(root);
            listings.push(entries.clone());
        }
        let listings: [Vec<Entry>; 2] = listings.try_into().ok().unwrap();
        let equal = self.compare_equal_next;
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let (send, receive) = mpsc::channel();
        match std::thread::Builder::new()
            .name("file-panels-compare".into())
            .spawn(move || {
                let result = compare_entries_mode(&listings[0], &listings[1], &stop, equal)
                    .map(|selection| (listings, selection));
                let _ = send.send(result);
            }) {
            Ok(_) => {
                self.compare_equal_next = !equal;
                self.error.clear();
                self.comparison = Some(Comparison {
                    cancel,
                    receive,
                    bindings: bindings.try_into().ok().unwrap(),
                    roots: roots.try_into().ok().unwrap(),
                });
            }
            Err(e) => self.set_error_detail(CommanderError::StartComparison(e.to_string())),
        }
    }
    fn poll_comparison(&mut self, parent: &mut Manager) {
        let Some(comparison) = self.comparison.take() else {
            return;
        };
        let result = match comparison.receive.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => {
                self.comparison = Some(comparison);
                return;
            }
            Err(_) => {
                self.set_error_phrase("msg.0628ff9df6ad5000");
                return;
            }
        };
        let Some((snapshots, selections)) = result else {
            return;
        };
        if comparison.cancel.load(Ordering::Relaxed) {
            return;
        }
        for index in 0..2 {
            let binding = self.panes[index].binding(parent);
            let side = self.panes[index].side();
            let manager = self.panes[index].manager(parent);
            let root = if side == Side::Local {
                manager.local_cwd.to_string_lossy().to_string()
            } else {
                manager.explorer_root.clone()
            };
            let entries = if side == Side::Local {
                manager.panels.local_tree.get(&root)
            } else {
                manager.tree.get(&root)
            };
            if binding != comparison.bindings[index]
                || root != comparison.roots[index]
                || !entries.is_some_and(|entries| same_listing(entries, &snapshots[index]))
            {
                self.set_error_phrase("msg.583a8927371609ac");
                return;
            }
        }
        for (index, selected) in selections.into_iter().enumerate() {
            let side = self.panes[index].side();
            let manager = self.panes[index].manager(parent);
            let view = if side == Side::Local {
                &mut manager.panels.local
            } else {
                &mut manager.panels.remote
            };
            view.selection.paths = selected.into_iter().collect();
        }
    }
    pub(in crate::files) fn show(
        &mut self,
        ui: &mut egui::Ui,
        parent: &mut Manager,
        sessions: &[Session],
        vault: &mut vault::Manager,
        socket: Option<&Path>,
    ) {
        let ctx = ui.ctx().clone();
        self.poll_profile_reload();
        self.poll_wsl_places();
        self.poll_workflows_load();
        self.poll_sync_browsing(parent);
        self.sync_folder_compare(parent);
        self.poll_comparison(parent);
        if self.comparison.is_some() {
            ctx.request_repaint_after(Duration::from_millis(25));
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(crate::i18n::text("msg.8a3fdc52a907e01f"));
                if ui
                    .button(crate::i18n::text("msg.0095afa3051266f8"))
                    .clicked()
                {
                    self.comparison = None;
                }
            });
        }
        if self.ftp_reload.is_some() {
            ctx.request_repaint_after(Duration::from_millis(25));
        }
        for pane in &mut self.panes {
            if let Some(manager) = &mut pane.manager {
                manager.transfer_options = parent.transfer_options;
                manager.env_registry = parent.env_registry.clone();
                manager.begin_file_frame(&ctx);
            }
        }
        if parent.has_pending_conflict() {
            ctx.request_repaint_after(Duration::from_millis(30));
        }
        let list_focus = parent.has_panel_focus(&ctx)
            || self.panes.iter().any(|pane| {
                pane.manager
                    .as_ref()
                    .is_some_and(|manager| manager.has_panel_focus(&ctx))
            });
        if (!ctx.egui_wants_keyboard_input() || list_focus)
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Tab))
        {
            self.active = 1 - self.active;
            let side = self.panes[self.active].side();
            self.panes[self.active]
                .manager(parent)
                .focus_panel(&ctx, side);
        }
        let source_side = self.panes[self.active].side();
        let toolbar_source = self.active;
        let target_ready = self.panes[1 - self.active].ready(parent);
        let toolbar_clip_before = self.sync_clipboard_to_pane(self.active, parent);
        let manager = self.panes[self.active].manager(parent);
        manager.panels.active = source_side;
        manager.external_target = target_ready;
        manager.external_mode = true;
        manager.commander_toolbar(ui);
        let toolbar_action = manager.external_action.take();
        manager.external_target = false;
        manager.external_mode = false;
        self.sync_clipboard_from_pane(self.active, parent, toolbar_clip_before);
        let mut transfer_options_changed = false;
        ui.horizontal_wrapped(|ui| {
            transfer_options_changed |= ui
                .checkbox(
                    &mut parent.transfer_options.overwrite,
                    crate::i18n::text("msg.9d944a463a3a5379"),
                )
                .changed();
            transfer_options_changed |= ui
                .checkbox(
                    &mut parent.transfer_options.resume,
                    crate::i18n::text("msg.7e77ad42847ab785"),
                )
                .changed();
        });
        if transfer_options_changed {
            for pane in &mut self.panes {
                if let Some(manager) = &mut pane.manager {
                    manager.transfer_options = parent.transfer_options;
                }
            }
        }
        self.show_workflows_bar(ui, parent, sessions, socket);
        self.sync_folder_compare(parent);
        if ctx
            .data_mut(|d| d.remove_temp::<bool>(egui::Id::unique("commander-compare-request")))
            .unwrap_or(false)
        {
            self.compare_panels(parent);
        }
        let has_error = !self.error.is_empty()
            || !parent.error.is_empty()
            || self
                .panes
                .iter()
                .any(|pane| pane.manager.as_ref().is_some_and(|m| !m.error.is_empty()));
        let footer_height =
            if self.current.is_some() { 88.0 } else { 0.0 } + if has_error { 46.0 } else { 0.0 };
        let height = (ui.available_height() - footer_height).max(20.0);
        let pointer_pos = ctx
            .input(|i| {
                i.events
                    .iter()
                    .rev()
                    .find_map(|event| match event {
                        egui::Event::PointerMoved(pos) => Some(*pos),
                        egui::Event::PointerGone => {
                            Some(egui::Pos2::new(f32::INFINITY, f32::INFINITY))
                        }
                        _ => None,
                    })
            })
            .or_else(|| ctx.pointer_hover_pos());
        let mut reconnect_panes = Vec::new();
        let mut reconnect_plain_ftp_panes = Vec::new();
        crate::ui_widgets::resizable_columns(ui, "file-endpoints", 2, |columns| {
            for (index, column) in columns.iter_mut().enumerate() {
                column.set_max_height(height);
                self.selector(column, index, parent, sessions, socket);
                column.push_id(("endpoint-pane", index), |ui| {
                    let side = self.panes[index].side();
                    let choice_can_reconnect = !matches!(
                        self.panes[index].choice,
                        Choice::Computer | Choice::NetworkShare(_) | Choice::ActiveSsh
                    );
                    let choice_is_ftp = matches!(self.panes[index].choice, Choice::Ftp(_));
                    let target_ready = self.panes[1 - index].ready(parent);
                    let clip_before = self.sync_clipboard_to_pane(index, parent);
                    let manager = self.panes[index].manager(parent);
                    let zoom_key = if side == Side::Local {
                        "local".to_string()
                    } else if let Some(profile) = manager.active_profile.as_ref() {
                        format!("profile:{}", crate::ssh_view_zoom::profile_key(profile))
                    } else {
                        let ep = manager.endpoint();
                        if ep.is_empty() {
                            format!("remote-pane-{index}")
                        } else {
                            format!("remote:{ep}")
                        }
                    };
                    let pane_rect_id = egui::Id::unique(("file-manager-pane-rect", index));
                    let prev_rect = ctx.data(|d| d.get_temp::<egui::Rect>(pane_rect_id));
                    let wheel = prev_rect
                        .is_some_and(|r| pointer_pos.is_some_and(|p| r.contains(p)));
                    let keys = self.active == index && manager.panel_has_focus(&ctx, side);
                    let (zoom_steps, zoom_reset) = ctx.input_mut(|input| {
                        crate::terminal_input::take_font_zoom_with_reset_for(
                            &mut input.events,
                            keys,
                            wheel,
                        )
                    });
                    if zoom_reset || zoom_steps != 0.0 {
                        let default_size = egui::TextStyle::Body.resolve(&ctx.global_style()).size;
                        if zoom_reset {
                            let _ = quasar_base::panel_zoom::reset_file_panel_zoom(
                                &zoom_key,
                                default_size,
                            );
                        } else {
                            let next = crate::ssh_view_zoom::file_panel_zoom(&zoom_key)
                                .unwrap_or(default_size)
                                + zoom_steps;
                            crate::ssh_view_zoom::record_file_panel_zoom(&zoom_key, next);
                        }
                    }
                    let panel_zoom = crate::ssh_view_zoom::file_panel_zoom(&zoom_key);
                    manager.external_target = target_ready;
                    manager.external_mode = true;
                    if side == Side::Remote {
                        manager.show_unsynced_external_edits_bar(ui);
                        if manager.active_terminal.is_none() {
                            manager.poll_authentication_vault(&ctx, vault);
                            manager.trust_ui(ui);
                            manager.authentication_ui(ui, vault);
                        }
                        if manager.connecting {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(manager.status.display());
                            });
                        } else if !manager.connected
                            && choice_can_reconnect
                            && manager.challenge.is_none()
                            && manager.authentication.is_none()
                        {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(manager.status.display());
                                if crate::ui_widgets::primary_action(
                                    ui,
                                    crate::i18n::text("msg.f5f84b959a73999f"),
                                )
                                .clicked()
                                {
                                    reconnect_panes.push(index);
                                }
                                if manager.ftp_mode
                                    && manager.ftp_auth_tls_rejected
                                    && choice_is_ftp
                                {
                                    if ui
                                        .button(crate::i18n::text("msg.4a24951256ea8622"))
                                        .on_hover_text(crate::i18n::text("msg.4b535d923326e807"))
                                        .clicked()
                                    {
                                        reconnect_plain_ftp_panes.push(index);
                                    }
                                }
                            });
                        }
                    }
                    let start = ui.next_widget_position();
                    ui.scope(|ui| {
                        if let Some(size) = panel_zoom {
                            crate::ssh_view_zoom::apply_panel_zoom(ui, size);
                        }
                        manager.panel_body(ui, side, false);
                    });
                    let pane_rect = egui::Rect::from_min_max(start, ui.min_rect().max);
                    ctx.data_mut(|d| d.insert_temp(pane_rect_id, pane_rect));
                    if ui.input(|i| {
                        i.pointer.any_pressed()
                            && i.pointer.interact_pos().is_some_and(|p| pane_rect.contains(p))
                    }) {
                        self.active = index;
                    }
                    manager.external_target = false;
                    manager.external_mode = false;
                    self.sync_clipboard_from_pane(index, parent, clip_before);
                    let manager = self.panes[index].manager(parent);
                    crate::ui_widgets::error_notification(
                        ui,
                        &manager.display_described_file_error(),
                    );
                });
            }
        });
        for index in reconnect_panes {
            self.reconnect_pane(parent, index, socket);
        }
        for index in reconnect_plain_ftp_panes {
            self.reconnect_pane_plain_ftp(parent, index, socket);
        }
        if let Some((moving, entries)) = toolbar_action {
            self.request_transfer(parent, toolbar_source, entries, moving);
        }
        let transfer_active = self.current.is_some();
        for index in 0..2 {
            let (external_action, cross_paste) = {
                let manager = self.panes[index].manager(parent);
                manager.external_transfer_active = transfer_active;
                (
                    manager.external_action.take(),
                    manager.panels.pending_cross_paste.take(),
                )
            };
            if let Some((moving, entries)) = external_action {
                self.request_transfer(parent, index, entries, moving);
            }
            if let Some((clip, target_dir)) = cross_paste {
                let source_index = 1 - index;
                let source_matches = self.panes[source_index].side() == clip.side
                    && (clip.side == Side::Local
                        || self.panes[source_index].manager(parent).endpoint() == clip.endpoint);
                if source_matches
                    && self.panes[source_index].ready(parent)
                    && self.panes[index].ready(parent)
                {
                    let epoch = clip.epoch;
                    let cut = clip.cut;
                    self.enqueue(
                        parent,
                        source_index,
                        clip.side,
                        index,
                        clip.items,
                        cut,
                        Some(target_dir),
                    );
                    if cut && self.clipboard.as_ref().is_some_and(|c| c.epoch == epoch) {
                        self.pending_cut_clipboard_epoch = Some(epoch);
                    }
                }
            }
        }
        if self.current.is_none() && self.queue.is_empty() {
            if let Some(epoch) = self.pending_cut_clipboard_epoch.take() {
                if self.batch_failures == 0
                    && self.clipboard.as_ref().is_some_and(|c| c.epoch == epoch)
                {
                    self.clipboard = None;
                }
            }
        }
        self.drops(parent);
        for pane in &mut self.panes {
            if let Some(manager) = &mut pane.manager {
                manager.finish_file_drag();
            }
        }
        if let Some(transfer) = &self.current {
            let (done, active_total, file_done, file_total) =
                Self::publish_amounts(&mut self.panes, parent, transfer);
            let finished = transfer.batch_done.load(Ordering::Relaxed);
            let queued_bytes: u64 = self
                .queue
                .iter()
                .filter(|pending| Arc::ptr_eq(&pending.batch_done, &transfer.batch_done))
                .filter(|pending| !pending.cancel.load(Ordering::Relaxed))
                .filter_map(|pending| pending.entry.size.filter(|_| !pending.entry.directory))
                .sum();
            let total = active_total
                .map(|t| t.saturating_add(queued_bytes))
                .or((queued_bytes > 0).then_some(queued_bytes));
            super::copy_progress(
                ui,
                finished.saturating_add(done),
                total.map_or(0, |total| finished.saturating_add(total)),
                file_done,
                file_total,
            );
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                ui.label(crate::tr_format!(
                    "msg.81d5f17ecbad58df",
                    if transfer.moving {
                        crate::i18n::text("msg.0d11f99989650e11")
                    } else {
                        crate::i18n::text("msg.cde00b19a4f7e08b")
                    },
                    transfer.entry.name,
                    self.queue.len()
                ));
                if icon_button(ui, Icon::Stop, crate::i18n::text("msg.178af1e3448b4721"), false,
                    !matches!(transfer.phase, Phase::Removing(_)) && !transfer.cancel.load(Ordering::Relaxed))
                    .clicked()
                {
                    transfer.cancel.store(true, Ordering::Relaxed);
                }
                if icon_button(ui, Icon::Close, crate::i18n::text("msg.4fd65ea80ba41d12"), false,
                    !self.queue.is_empty())
                    .clicked()
                {
                    if !matches!(transfer.phase, Phase::Removing(_)) {
                        transfer.cancel.store(true, Ordering::Relaxed);
                    }
                    for pending in &self.queue {
                        pending.cancel.store(true, Ordering::Relaxed);
                    }
                }
            });
            ctx.request_repaint_after(Duration::from_millis(30));
        }
        let pane_error = (0..2).find_map(|index| {
            let manager = self.panes[index].manager(parent);
            if manager.error.is_empty() {
                None
            } else {
                Some(manager.display_described_file_error())
            }
        });
        let shown_error = self
            .profile_reload_error
            .as_ref()
            .filter(|reload| reload.original == self.error)
            .map(|reload| reload.failure.display())
            .or_else(|| {
                self.error_detail
                    .as_ref()
                    .filter(|(original, _)| *original == self.error)
                    .map(|(_, detail)| detail.display())
            })
            .or_else(|| {
                self.error_phrase
                    .as_ref()
                    .filter(|(_, original)| *original == self.error)
                    .map(|(key, _)| crate::i18n::text(key).to_owned())
            })
            .unwrap_or_else(|| self.error.clone());
        crate::ui_widgets::error_notification(ui, &shown_error);
        let banner_text = if !shown_error.is_empty() {
            shown_error
        } else {
            pane_error.unwrap_or_default()
        };
        if super::error_banner(ui, &banner_text) {
            self.clear_error();
            for index in 0..2 {
                self.panes[index].manager(parent).clear_file_error();
            }
        }
        if let Some((source, entries)) = self.confirm_move.take() {
            let mut decision = None;
            let mut dialog_open = true;
            crate::ui_dialogs::Window::new("msg.c60c962fc21b369a")
                .open(&mut dialog_open)
                .id(egui::Id::unique("endpoint-move-confirmation"))
                .collapsible(false)
                .modal(true)
                .resizable(false)
                .show(&ctx, |ui| {
                    ui.label(crate::tr_format!("msg.3cfe35c37a4f8aee", entries.len()));
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked()
                        {
                            decision = Some(false);
                        }
                        if crate::ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.af45ec8c56b7c7d5"),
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
            match decision {
                Some(true) => self.enqueue_or_confirm_ftp(
                    parent,
                    source,
                    self.panes[source].side(),
                    1 - source,
                    entries,
                    true,
                    None,
                ),
                Some(false) => {}
                None => self.confirm_move = Some((source, entries)),
            }
        }
        if let Some(pending) = self.confirm_ftp_overwrite.take() {
            let mut decision = None;
            let mut dialog_open = true;
            crate::ui_dialogs::Window::new("msg.190e2d85be75a4a4")
                .open(&mut dialog_open)
                .id(egui::Id::unique("endpoint-ftp-overwrite-confirmation"))
                .collapsible(false)
                .modal(true)
                .resizable(false)
                .show(&ctx, |ui| {
                    ui.label(crate::i18n::text("msg.bc2865e70abb3352"));
                    ui.label(
                        egui::RichText::new(crate::tr_format!(
                            "msg.6e698153260426b5",
                            count = pending.entries.len()
                        ))
                        .weak(),
                    );
                    for entry in pending.entries.iter().take(6) {
                        ui.label(&entry.name);
                    }
                    if pending.entries.len() > 6 {
                        ui.label(
                            egui::RichText::new(crate::tr_format!(
                                "msg.a1575e90e8e50e3b",
                                pending.entries.len() - 6
                            ))
                            .weak(),
                        );
                    }
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked()
                        {
                            decision = Some(false);
                        }
                        if crate::ui_widgets::destructive_enabled(
                            ui,
                            true,
                            crate::i18n::text("msg.c20163fda1931290"),
                        )
                        .clicked()
                        {
                            decision = Some(true);
                        }
                    });
                    if decision.is_none()
                        && ui.input_mut(|input| {
                            input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                        })
                    {
                        decision = Some(false);
                    }
                });
            if !dialog_open {
                decision = Some(false);
            }
            match decision {
                Some(true) => self.enqueue_with_overwrite(
                    parent,
                    pending.source,
                    pending.source_side,
                    pending.target,
                    pending.entries,
                    pending.moving,
                    pending.directory,
                    true,
                ),
                Some(false) => {}
                None => self.confirm_ftp_overwrite = Some(pending),
            }
        }
    }
    fn request_transfer(
        &mut self,
        parent: &mut Manager,
        source: usize,
        entries: Vec<Entry>,
        moving: bool,
    ) {
        if moving {
            self.confirm_move = Some((source, entries));
        } else {
            self.enqueue_or_confirm_ftp(
                parent,
                source,
                self.panes[source].side(),
                1 - source,
                entries,
                false,
                None,
            );
        }
    }
    fn enqueue_or_confirm_ftp(
        &mut self,
        parent: &mut Manager,
        source: usize,
        source_side: Side,
        target: usize,
        entries: Vec<Entry>,
        moving: bool,
        directory: Option<String>,
    ) {
        if !self.panes[target].ready(parent)
            || (source_side == Side::Remote && !self.panes[source].ready(parent))
        {
            self.enqueue_with_overwrite(
                parent,
                source,
                source_side,
                target,
                entries,
                moving,
                directory,
                false,
            );
            return;
        }
        let needs_ftp_overwrite_confirm = self.panes[target].side() == Side::Remote && {
            let manager = self.panes[target].manager(parent);
            manager.ftp_mode && !manager.transfer_options.overwrite
        };
        if needs_ftp_overwrite_confirm {
            self.confirm_ftp_overwrite = Some(PendingFtpOverwrite {
                source,
                source_side,
                target,
                entries,
                moving,
                directory,
            });
        } else {
            self.enqueue_with_overwrite(
                parent,
                source,
                source_side,
                target,
                entries,
                moving,
                directory,
                false,
            );
        }
    }
    fn enqueue(
        &mut self,
        parent: &mut Manager,
        source: usize,
        source_side: Side,
        target: usize,
        entries: Vec<Entry>,
        moving: bool,
        directory: Option<String>,
    ) {
        self.enqueue_with_overwrite(
            parent,
            source,
            source_side,
            target,
            entries,
            moving,
            directory,
            false,
        );
    }
    fn enqueue_with_overwrite(
        &mut self,
        parent: &mut Manager,
        source: usize,
        source_side: Side,
        target: usize,
        entries: Vec<Entry>,
        moving: bool,
        directory: Option<String>,
        force_overwrite: bool,
    ) {
        if !self.panes[target].ready(parent) {
            self.set_error_phrase("msg.52184ddac53fdc05");
            return;
        }
        if source_side == Side::Remote && !self.panes[source].ready(parent) {
            self.set_error_phrase("msg.69a807f100799264");
            return;
        }
        let source_binding = if source_side == self.panes[source].side() {
            Some(self.panes[source].binding(parent))
        } else {
            None
        };
        let target_binding = self.panes[target].binding(parent);
        let target_side = self.panes[target].side();
        let target_manager = self.panes[target].manager(parent);
        let directory = directory.unwrap_or_else(|| {
            if target_side == Side::Local {
                target_manager.local_cwd.to_string_lossy().into_owned()
            } else {
                target_manager.explorer_root.clone()
            }
        });
        let mut options = target_manager.transfer_options;
        if force_overwrite {
            options.overwrite = true;
        }
        let target_profile = target_manager.active_endpoint();
        let target_is_sftp = !target_manager.ftp_mode
            && !target_manager.compatibility
            && target_manager.active_profile.is_some();
        let source_manager = self.panes[source].manager(parent);
        let source_profile = source_manager.active_endpoint();
        let source_is_sftp = !source_manager.ftp_mode
            && !source_manager.compatibility
            && source_manager.active_profile.is_some();
        let can_direct_relay = source_side == Side::Remote
            && target_side == Side::Remote
            && source_is_sftp
            && target_is_sftp;
        let paths = crate::file_ops::reduced_paths(
            &entries.iter().map(|e| e.path.clone()).collect::<Vec<_>>(),
            source_side == Side::Remote,
        );
        let batch_done = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let batch_id = parent.alloc_conflict_batch_id();
        for entry in entries
            .into_iter()
            .filter(|entry| paths.contains(&entry.path))
        {
            if !entry.directory && !entry.regular {
                self.set_error_detail(CommanderError::UnsupportedEntry(entry.name.clone()));
                continue;
            }
            let result = (|| -> Result<Transfer> {
                let destination = child(target_side, &directory, &entry.name)?;
                if source_side == Side::Remote
                    && target_side == Side::Remote
                    && source_profile == target_profile
                    && (destination == entry.path
                        || entry.directory
                            && crate::files::within_directory(&entry.path, &destination))
                {
                    bail!(crate::file_ops::LocalizedFileError("msg.523524b28a56f8af"));
                }
                let force_staged = source_side == Side::Remote
                    && target_side == Side::Local
                    && entry.directory
                    && !options.overwrite
                    && self.panes[target]
                        .manager(parent)
                        .local_path_exists_in_tree(&destination);
                let direct_download = !force_staged
                    && source_side == Side::Remote
                    && target_side == Side::Local
                    && (!moving || !entry.directory);
                let direct_upload =
                    source_side == Side::Local && target_side == Side::Remote && !moving;
                let direct_relay = can_direct_relay && !entry.directory && entry.regular;
                let (temporary, staged) = if direct_download || direct_upload || direct_relay {
                    (None, PathBuf::new())
                } else {
                    let temporary = tempfile::Builder::new()
                        .prefix("qzartec-endpoint-copy-")
                        .tempdir()?;
                    let staged = local_child(temporary.path(), &entry.name)?;
                    (Some(temporary), staged)
                };
                Ok(Transfer {
                    source,
                    source_side,
                    target,
                    source_binding: source_binding.clone(),
                    target_binding: target_binding.clone(),
                    entry,
                    destination,
                    temporary,
                    staged,
                    moving,
                    options,
                    batch_id,
                    conflict_resolved: false,
                    skipped: Arc::new(AtomicBool::new(false)),
                    force_staged,
                    cancel: Arc::new(AtomicBool::new(false)),
                    phase: if direct_relay {
                        Phase::Relay
                    } else if direct_upload {
                        Phase::Write
                    } else {
                        Phase::Read
                    },
                    read_progress: Default::default(),
                    publish_progress: Default::default(),
                    batch_done: batch_done.clone(),
                    published_bytes: 0,
                })
            })();
            match result {
                Ok(transfer) => self.queue.push_back(transfer),
                Err(error) => self.set_error_detail(CommanderError::Operation(error)),
            }
        }
    }
    fn drops(&mut self, parent: &mut Manager) {
        for source in 0..2 {
            let (release, release_vp, restrict_vp, is_external) = {
                let manager = self.panes[source].manager(parent);
                let is_external = manager.panels.drag.as_ref().is_some_and(|d| d.external);
                (
                    manager.panels.release,
                    manager.panels.release_viewport,
                    is_external || manager.panels.windows.is_empty(),
                    is_external,
                )
            };
            let Some(point) = release else { continue };
            let mut pick_target = |enforce_vp: bool| {
                (0..2)
                    .filter_map(|index| {
                        self.panes[index]
                            .manager(parent)
                            .panels
                            .zones
                            .iter()
                            .filter(|zone| {
                                (!enforce_vp || release_vp.is_none_or(|vp| zone.viewport == vp))
                                    && zone.rect.contains(point)
                            })
                            .min_by(|a, b| a.rect.area().total_cmp(&b.rect.area()))
                            .map(|zone| (index, zone.path.clone(), zone.rect.area(), zone.ready))
                    })
                    .min_by(|a, b| a.2.total_cmp(&b.2))
            };
            let target = pick_target(true)
                .or_else(|| (!restrict_vp).then(|| pick_target(false)).flatten());
            let Some((target, directory, _, ready)) = target else {
                continue;
            };
            let manager = self.panes[source].manager(parent);
            manager.panels.release = None;
            manager.panels.release_viewport = None;
            let Some(drag) = manager.panels.drag.take() else {
                continue;
            };
            let external = drag.external || is_external;
            if external {
                let other = self.panes[1 - source].manager(parent);
                if other.panels.drag.as_ref().is_some_and(|d| d.external) {
                    other.panels.drag = None;
                    other.panels.release = None;
                    other.panels.release_viewport = None;
                }
            }
            if !ready {
                self.set_error_phrase("msg.eb004ffc691a631f");
                continue;
            }
            if drag.side == Side::Remote && drag.endpoint != self.panes[source].manager(parent).endpoint() {
                self.set_error_phrase("msg.bca925b7dbe3fe92");
                continue;
            }
            self.clear_error();
            self.enqueue_or_confirm_ftp(
                parent,
                source,
                drag.side,
                target,
                drag.items,
                false,
                Some(directory),
            );
        }
    }
    fn queue_remote(
        manager: &mut Manager,
        pane: usize,
        operation: Operation,
        label: String,
        batch_id: Option<u64>,
    ) -> Result<Option<Work>> {
        if !manager.connected {
            bail!(crate::file_ops::LocalizedFileError("msg.6d19a4cf38193c71"));
        }
        let connection = manager
            .connection
            .as_ref()
            .context(crate::file_ops::LocalizedFileError("msg.0f457867d8d8c840"))?;
        let id = manager.next_job;
        let mut job = Job::new(id, label, true, None);
        job.batch_id = batch_id;
        job.copying = operation.is_transfer()
            || matches!(
                &operation,
                Operation::BackupDownload { .. } | Operation::CopyRemote { .. }
            );
        if let Some(bid) = batch_id {
            connection.register_batch_id(id, bid);
        }
        let completion = Arc::new(AtomicBool::new(false));
        let work = Work::Remote {
            pane,
            id,
            binding: manager.endpoint(),
            completion: completion.clone(),
            cancel: job.cancel.clone(),
        };
        let request = Request {
            id,
            operation,
            cancel: job.cancel.clone(),
            completion: Some(completion),
        };
        match connection.requests.try_send(request) {
            Ok(()) => {
                manager.next_job += 1;
                manager.jobs.push(job);
                manager.sync_transfer_keepawake();
                Ok(Some(work))
            }
            Err(mpsc::TrySendError::Full(_)) => Ok(None),
            Err(mpsc::TrySendError::Disconnected(_)) => {
                bail!(crate::file_ops::LocalizedFileError("msg.ae942834a33a9406"))
            }
        }
    }
    fn local(work: impl FnOnce() -> Result<()> + Send + 'static) -> Result<Work> {
        let (send, receive) = mpsc::channel();
        thread::Builder::new()
            .name("endpoint-local-copy".into())
            .spawn(move || {
                let _ = send.send(work());
            })?;
        Ok(Work::Local(receive))
    }
    fn publish_amounts(
        panes: &mut [Pane; 2],
        parent: &mut Manager,
        transfer: &Transfer,
    ) -> (u64, Option<u64>, u64, u64) {
        let ((done, total), (file_done, file_total)) = match &transfer.phase {
            Phase::Reading(Work::Local(_)) => (
                transfer.read_progress.amounts(),
                transfer.read_progress.file_amounts(),
            ),
            Phase::Reading(Work::Remote { pane, id, .. }) => panes[*pane]
                .manager(parent)
                .jobs
                .iter()
                .find(|job| job.id == *id)
                .map(|job| (job.copy_amounts(), job.file_amounts()))
                .unwrap_or_default(),
            Phase::Relaying(work) => {
                let amounts = work.progress.amounts();
                (amounts, amounts)
            }
            Phase::Writing(Work::Local(_)) => (
                transfer.publish_progress.amounts(),
                transfer.publish_progress.file_amounts(),
            ),
            Phase::Writing(Work::Remote { pane, id, .. }) => panes[*pane]
                .manager(parent)
                .jobs
                .iter()
                .find(|job| job.id == *id)
                .map(|job| (job.copy_amounts(), job.file_amounts()))
                .unwrap_or_default(),
            _ => ((0, 0), (0, 0)),
        };
        let known_total = (total > 0)
            .then_some(total)
            .or(transfer.entry.size.filter(|_| !transfer.entry.directory));
        let known_file_total = if file_total > 0 {
            file_total
        } else {
            known_total.unwrap_or(0)
        };
        (done, known_total, file_done, known_file_total)
    }
    fn work_result(
        &mut self,
        parent: &mut Manager,
        work: &Work,
        cancel: &AtomicBool,
    ) -> Option<Result<()>> {
        match work {
            Work::Local(receive) => match receive.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(_) => Some(Err(anyhow::anyhow!(crate::file_ops::LocalizedFileError(
                    "msg.1fbe70d79d88be2e"
                )))),
            },
            Work::Remote {
                pane,
                id,
                binding,
                completion,
                cancel: worker_cancel,
            } => {
                let manager = self.panes[*pane].manager(parent);
                if cancel.load(Ordering::Relaxed) {
                    worker_cancel.store(true, Ordering::Relaxed);
                }
                if manager.endpoint() != *binding {
                    return completion.load(Ordering::Acquire).then(|| {
                        Err(anyhow::anyhow!(crate::file_ops::LocalizedFileError(
                            "msg.53e52bba7d7fb8ed"
                        )))
                    });
                }
                if !completion.load(Ordering::Acquire) {
                    return None;
                }
                match manager.jobs.iter().find(|job| job.id == *id) {
                    Some(job) if !job.finished => {
                        if cancel.load(Ordering::Relaxed) {
                            job.cancel.store(true, Ordering::Relaxed);
                        }
                        None
                    }
                    Some(job) if job.succeeded => Some(Ok(())),
                    Some(job) => Some(Err(match &job.state {
                        JobState::Failure(error) => {
                            anyhow::anyhow!(SharedTransferError(error.clone()))
                        }
                        _ => anyhow::anyhow!(job.state.display()),
                    })),
                    None if completion.load(Ordering::Acquire) => Some(Err(anyhow::anyhow!(
                        crate::file_ops::LocalizedFileError("msg.dcf695dd4063cf74")
                    ))),
                    None => None,
                }
            }
        }
    }
    fn remote_work_skipped(&mut self, parent: &mut Manager, work: &Work) -> bool {
        let Work::Remote { pane, id, .. } = work else {
            return false;
        };
        self.panes[*pane]
            .manager(parent)
            .jobs
            .iter()
            .find(|job| job.id == *id)
            .is_some_and(|job| job.skipped)
    }
    fn valid(&mut self, parent: &mut Manager, transfer: &Transfer) -> bool {
        transfer.target_binding == self.panes[transfer.target].binding(parent)
            && transfer
                .source_binding
                .as_ref()
                .is_none_or(|binding| *binding == self.panes[transfer.source].binding(parent))
            && self.panes[transfer.target].ready(parent)
            && (transfer.source_side == Side::Local || self.panes[transfer.source].ready(parent))
    }
    pub(in crate::files) fn poll(&mut self, parent: &mut Manager) {
        self.poll_profile_reload();
        self.poll_wsl_places();
        self.poll_workflows_load();
        for pane in &mut self.panes {
            if let Some(manager) = &mut pane.manager {
                while let Ok(request) = manager.worker_conflict_rx.try_recv() {
                    parent.enqueue_worker_conflict(request);
                }
                manager.poll();
                manager.poll_local_work();
                if let Some(open_req) = manager.take_pending_terminal_open() {
                    if parent.pending_terminal_open.is_none() {
                        parent.pending_terminal_open = Some(open_req);
                    }
                }
                for cid in manager.take_rejected_credential_ids() {
                    parent.record_rejected_credential(&cid);
                }
                if let Some(cleared) = manager.panels.cleared_clipboard_epoch.take() {
                    if self.clipboard.as_ref().is_some_and(|c| c.epoch == cleared) {
                        self.clipboard = None;
                    }
                }
            }
        }
        parent.poll_local_work();
        self.poll_sync_browsing(parent);
        if let Some(cleared) = parent.panels.cleared_clipboard_epoch.take() {
            if self.clipboard.as_ref().is_some_and(|c| c.epoch == cleared) {
                self.clipboard = None;
            }
        }
        let Some(mut transfer) = self.current.take().or_else(|| self.queue.pop_front()) else {
            return;
        };
        if !self.valid(parent, &transfer) {
            transfer.cancel.store(true, Ordering::Relaxed);
        }
        let cancelled = transfer.cancel.load(Ordering::Relaxed);
        let running = matches!(
            transfer.phase,
            Phase::Reading(_) | Phase::Relaying(_) | Phase::Writing(_) | Phase::Removing(_)
        );
        if cancelled && !running {
            self.finish(
                parent,
                transfer,
                Err(anyhow::anyhow!(crate::file_ops::LocalizedFileError(
                    "msg.545c6de56b891d13"
                ))),
            );
            return;
        }
        let target_side = self.panes[transfer.target].side();
        let result = (|| -> Result<bool> {
            match &transfer.phase {
                Phase::ResolvingConflict { .. } => {
                    let Phase::ResolvingConflict { prompt, rx, next } =
                        std::mem::replace(&mut transfer.phase, Phase::Read)
                    else {
                        unreachable!()
                    };
                    match rx.try_recv() {
                        Err(mpsc::TryRecvError::Empty) => {
                            transfer.phase = Phase::ResolvingConflict { prompt, rx, next };
                            return Ok(false);
                        }
                        Ok(None) | Err(mpsc::TryRecvError::Disconnected) => {
                            bail!(crate::file_ops::LocalizedFileError("msg.545c6de56b891d13"));
                        }
                        Ok(Some(decision)) => {
                            let manager = self.panes[transfer.target].manager(parent);
                            let resolution = if target_side == Side::Local {
                                prompt.evaluate(decision, |candidate| {
                                    manager.local_path_exists_in_tree(candidate)
                                })?
                            } else {
                                prompt.evaluate(decision, |candidate| {
                                    manager.remote_path_exists_in_tree(candidate)
                                })?
                            };
                            match resolution {
                                crate::transfer_stage::ConflictResolution::Skip => {
                                    transfer.skipped.store(true, Ordering::Release);
                                    return Ok(true);
                                }
                                crate::transfer_stage::ConflictResolution::Overwrite => {
                                    transfer.options.overwrite = true;
                                    transfer.conflict_resolved = true;
                                    transfer.phase = match next {
                                        ConflictNextPhase::Read => Phase::Read,
                                        ConflictNextPhase::Write => Phase::Write,
                                        ConflictNextPhase::Relay => Phase::Relay,
                                    };
                                }
                                crate::transfer_stage::ConflictResolution::RenameTo(new_path) => {
                                    transfer.destination = new_path;
                                    transfer.options.overwrite = false;
                                    transfer.conflict_resolved = true;
                                    transfer.phase = match next {
                                        ConflictNextPhase::Read => Phase::Read,
                                        ConflictNextPhase::Write => Phase::Write,
                                        ConflictNextPhase::Relay => Phase::Relay,
                                    };
                                }
                            }
                            return Ok(false);
                        }
                    }
                }
                Phase::Relay => {
                    if !transfer.options.overwrite && !transfer.conflict_resolved {
                        let existing_target = {
                            let target_manager = self.panes[transfer.target].manager(parent);
                            target_manager
                                .remote_entry_in_tree(&transfer.destination)
                                .map(|existing| {
                                    let host = target_manager
                                        .active_profile
                                        .as_ref()
                                        .map(|p| p.host.clone())
                                        .unwrap_or_else(|| "sftp".to_owned());
                                    (existing, host, target_manager.is_remote_prod())
                                })
                        };
                        if let Some((existing, target_host, is_prod)) = existing_target {
                            let src_host = self.panes[transfer.source]
                                .manager(parent)
                                .active_profile
                                .as_ref()
                                .map(|p| p.host.clone())
                                .unwrap_or_else(|| "sftp".to_owned());
                            let prompt = crate::transfer_stage::ConflictPrompt {
                                id: parent.next_conflict_prompt_id(),
                                batch_id: transfer.batch_id,
                                source: crate::transfer_stage::ConflictSideMeta {
                                    host: src_host,
                                    path: transfer.entry.path.clone(),
                                    size: transfer.entry.size,
                                    mtime: transfer.entry.modified,
                                },
                                target: crate::transfer_stage::ConflictSideMeta {
                                    host: target_host,
                                    path: transfer.destination.clone(),
                                    size: existing.size,
                                    mtime: existing.modified,
                                },
                                is_prod,
                            };
                            let rx = parent.push_conflict_prompt_scoped(prompt.clone(), None, None);
                            transfer.phase = Phase::ResolvingConflict {
                                prompt,
                                rx,
                                next: ConflictNextPhase::Relay,
                            };
                            return Ok(false);
                        }
                    }
                    let (src_profile, src_pw, src_pp) = {
                        let m = self.panes[transfer.source].manager(parent);
                        (
                            m.active_profile.clone(),
                            m.relay_password(),
                            Zeroizing::new(m.passphrase.clone()),
                        )
                    };
                    let (dst_profile, dst_pw, dst_pp) = {
                        let m = self.panes[transfer.target].manager(parent);
                        (
                            m.active_profile.clone(),
                            m.relay_password(),
                            Zeroizing::new(m.passphrase.clone()),
                        )
                    };
                    let (Some(src_profile), Some(dst_profile)) = (src_profile, dst_profile) else {
                        let temporary = tempfile::Builder::new()
                            .prefix("qzartec-endpoint-copy-")
                            .tempdir()?;
                        let staged = local_child(temporary.path(), &transfer.entry.name)?;
                        transfer.temporary = Some(temporary);
                        transfer.staged = staged;
                        transfer.phase = Phase::Read;
                        return Ok(false);
                    };
                    let src_path = transfer.entry.path.clone();
                    let dst_path = transfer.destination.clone();
                    let overwrite = transfer.options.overwrite;
                    let moving = transfer.moving;
                    let cancel = Arc::clone(&transfer.cancel);
                    let progress = Arc::new(RelayProgress::default());
                    let worker_progress = Arc::clone(&progress);
                    let expected_size = transfer.entry.size.unwrap_or(0);
                    let (tx, rx) = mpsc::channel();
                    thread::Builder::new()
                        .name("sftp-commander-relay".into())
                        .spawn(move || {
                            let res = run_commander_sftp_relay(
                                &src_profile,
                                &src_pw,
                                &src_pp,
                                &src_path,
                                &dst_profile,
                                &dst_pw,
                                &dst_pp,
                                &dst_path,
                                overwrite,
                                moving,
                                expected_size,
                                &cancel,
                                &worker_progress,
                            );
                            let _ = tx.send(res);
                            crate::ui_widgets::wake_ui();
                        })?;
                    transfer.phase = Phase::Relaying(RelayWork {
                        receive: rx,
                        progress,
                    });
                }
                Phase::Relaying(work) => {
                    let received = match work.receive.try_recv() {
                        Ok(res) => Some(res),
                        Err(mpsc::TryRecvError::Empty) => None,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            Some(Err(anyhow::anyhow!(crate::file_ops::LocalizedFileError(
                                "msg.1fbe70d79d88be2e"
                            ))))
                        }
                    };
                    if let Some(outcome) = received {
                        match outcome? {
                            RelayOutcome::Completed(bytes) => {
                                transfer.published_bytes = bytes;
                                if cancelled {
                                    bail!(crate::file_ops::LocalizedFileError(
                                        "msg.545c6de56b891d13"
                                    ));
                                }
                                return Ok(true);
                            }
                            RelayOutcome::TargetExists { size, mtime } => {
                                let (target_host, is_prod) = {
                                    let target_manager =
                                        self.panes[transfer.target].manager(parent);
                                    let host = target_manager
                                        .active_profile
                                        .as_ref()
                                        .map(|p| p.host.clone())
                                        .unwrap_or_else(|| "sftp".to_owned());
                                    (host, target_manager.is_remote_prod())
                                };
                                let src_host = self.panes[transfer.source]
                                    .manager(parent)
                                    .active_profile
                                    .as_ref()
                                    .map(|p| p.host.clone())
                                    .unwrap_or_else(|| "sftp".to_owned());
                                let prompt = crate::transfer_stage::ConflictPrompt {
                                    id: parent.next_conflict_prompt_id(),
                                    batch_id: transfer.batch_id,
                                    source: crate::transfer_stage::ConflictSideMeta {
                                        host: src_host,
                                        path: transfer.entry.path.clone(),
                                        size: transfer.entry.size,
                                        mtime: transfer.entry.modified,
                                    },
                                    target: crate::transfer_stage::ConflictSideMeta {
                                        host: target_host,
                                        path: transfer.destination.clone(),
                                        size,
                                        mtime,
                                    },
                                    is_prod,
                                };
                                let rx =
                                    parent.push_conflict_prompt_scoped(prompt.clone(), None, None);
                                transfer.phase = Phase::ResolvingConflict {
                                    prompt,
                                    rx,
                                    next: ConflictNextPhase::Relay,
                                };
                                return Ok(false);
                            }
                            RelayOutcome::FallbackToStaged => {
                                if cancelled {
                                    bail!(crate::file_ops::LocalizedFileError(
                                        "msg.545c6de56b891d13"
                                    ));
                                }
                                let temporary = tempfile::Builder::new()
                                    .prefix("qzartec-endpoint-copy-")
                                    .tempdir()?;
                                let staged =
                                    local_child(temporary.path(), &transfer.entry.name)?;
                                transfer.temporary = Some(temporary);
                                transfer.staged = staged;
                                transfer.phase = Phase::Read;
                            }
                        }
                    }
                }
                Phase::Read => {
                    if transfer.source_side == Side::Remote
                        && target_side == Side::Local
                        && !transfer.options.overwrite
                        && !transfer.entry.directory
                        && !transfer.conflict_resolved
                    {
                        let existing_local = self.panes[transfer.target]
                            .manager(parent)
                            .local_entry_in_tree(&transfer.destination);
                        if let Some(existing) = existing_local {
                            if existing.regular && !existing.directory {
                                let source_host = self.panes[transfer.source]
                                    .manager(parent)
                                    .active_profile
                                    .as_ref()
                                    .map(|p| p.host.clone())
                                    .unwrap_or_else(|| "sftp".to_owned());
                                let prompt = crate::transfer_stage::ConflictPrompt {
                                    id: parent.next_conflict_prompt_id(),
                                    batch_id: transfer.batch_id,
                                    source: crate::transfer_stage::ConflictSideMeta {
                                        host: source_host,
                                        path: transfer.entry.path.clone(),
                                        size: transfer.entry.size,
                                        mtime: transfer.entry.modified,
                                    },
                                    target: crate::transfer_stage::ConflictSideMeta {
                                        host: "local".to_owned(),
                                        path: transfer.destination.clone(),
                                        size: existing.size,
                                        mtime: existing.modified,
                                    },
                                    is_prod: false,
                                };
                                let rx = parent.push_conflict_prompt_scoped(prompt.clone(), None, None);
                                transfer.phase = Phase::ResolvingConflict {
                                    prompt,
                                    rx,
                                    next: ConflictNextPhase::Read,
                                };
                                return Ok(false);
                            }
                        }
                    }
                    let work = if transfer.source_side == Side::Local {
                        let source = PathBuf::from(&transfer.entry.path);
                        let destination = transfer.staged.clone();
                        let cancel = transfer.cancel.clone();
                        let read_progress = transfer.read_progress.clone();
                        let local_target = if target_side == Side::Local {
                            Some(PathBuf::from(&transfer.destination))
                        } else {
                            None
                        };
                        Some(Self::local(move || {
                            if cancel.load(Ordering::Relaxed) {
                                bail!(crate::file_ops::LocalizedFileError("msg.23a2a9bfcf74c4a1"));
                            }
                            if let Some(target) = local_target {
                                let canonical_source = source.canonicalize()?;
                                if target.exists() && target.canonicalize()? == canonical_source {
                                    bail!(crate::file_ops::LocalizedFileError(
                                        "msg.50675c6dc6af8d45"
                                    ));
                                }
                                let parent = target
                                    .parent()
                                    .context(crate::file_ops::LocalizedFileError(
                                        "msg.19d11a1a74494250",
                                    ))?
                                    .canonicalize()?;
                                if parent.starts_with(&canonical_source) {
                                    bail!(crate::file_ops::LocalizedFileError(
                                        "msg.a4158a9a7f9da8fc"
                                    ));
                                }
                            }
                            crate::file_ops::copy_local_with_progress(
                                &source,
                                &destination,
                                false,
                                true,
                                &cancel,
                                Some(&read_progress),
                            )
                        })?)
                    } else {
                        let manager = self.panes[transfer.source].manager(parent);
                        let direct = transfer.direct_download(target_side);
                        let (local, options) = if direct {
                            (PathBuf::from(&transfer.destination), transfer.options)
                        } else {
                            (
                                transfer.staged.clone(),
                                Options {
                                    resume: false,
                                    overwrite: false,
                                    ..transfer.options
                                },
                            )
                        };
                        Self::queue_remote(
                            manager,
                            transfer.source,
                            Operation::Download {
                                remote: transfer.entry.path.clone(),
                                local,
                                directory: transfer.entry.directory,
                                options,
                                protocol: manager.file_protocol,
                            },
                            crate::tr_format!("msg.a3601a485efc96cd", transfer.entry.name),
                            Some(transfer.batch_id),
                        )?
                    };
                    if let Some(work) = work {
                        transfer.phase = Phase::Reading(work);
                    }
                }
                Phase::Reading(work) => {
                    if let Some(result) = self.work_result(parent, work, &transfer.cancel) {
                        result?;
                        if self.remote_work_skipped(parent, work) {
                            transfer.skipped.store(true, Ordering::Release);
                        }
                        if transfer.direct_download(target_side) {
                            let (bytes, _, _, _) =
                                Self::publish_amounts(&mut self.panes, parent, &transfer);
                            transfer.published_bytes = bytes;
                            if cancelled {
                                bail!(crate::file_ops::LocalizedFileError("msg.545c6de56b891d13"));
                            }
                            if transfer.moving && !transfer.skipped.load(Ordering::Acquire) {
                                transfer.phase = Phase::Remove;
                            } else {
                                return Ok(true);
                            }
                        } else {
                            if cancelled {
                                bail!(crate::file_ops::LocalizedFileError("msg.545c6de56b891d13"));
                            }
                            transfer.phase = Phase::Write;
                        }
                    }
                }
                Phase::Write => {
                    if target_side == Side::Remote
                        && !transfer.options.overwrite
                        && !transfer.entry.directory
                        && !transfer.conflict_resolved
                    {
                        let conflict_info = {
                            let target_manager = self.panes[transfer.target].manager(parent);
                            if !target_manager.ftp_mode && !target_manager.is_openssh_sftp {
                                target_manager
                                    .remote_entry_in_tree(&transfer.destination)
                                    .map(|existing| {
                                        let host = target_manager
                                            .active_profile
                                            .as_ref()
                                            .map(|p| p.host.clone())
                                            .unwrap_or_else(|| "sftp".to_owned());
                                        (existing, host, target_manager.is_remote_prod())
                                    })
                            } else {
                                None
                            }
                        };
                        if let Some((existing, target_host, is_prod)) = conflict_info {
                            let (src_host, src_size, src_mtime) = if transfer.source_side == Side::Local
                            {
                                (
                                    "local".to_owned(),
                                    transfer.entry.size,
                                    transfer.entry.modified,
                                )
                            } else {
                                let host = self.panes[transfer.source]
                                    .manager(parent)
                                    .active_profile
                                    .as_ref()
                                    .map(|p| p.host.clone())
                                    .unwrap_or_else(|| "sftp".to_owned());
                                (host, transfer.entry.size, transfer.entry.modified)
                            };
                            let prompt = crate::transfer_stage::ConflictPrompt {
                                id: parent.next_conflict_prompt_id(),
                                batch_id: transfer.batch_id,
                                source: crate::transfer_stage::ConflictSideMeta {
                                    host: src_host,
                                    path: transfer.entry.path.clone(),
                                    size: src_size,
                                    mtime: src_mtime,
                                },
                                target: crate::transfer_stage::ConflictSideMeta {
                                    host: target_host,
                                    path: transfer.destination.clone(),
                                    size: existing.size,
                                    mtime: existing.modified,
                                },
                                is_prod,
                            };
                            let rx = parent.push_conflict_prompt_scoped(prompt.clone(), None, None);
                            transfer.phase = Phase::ResolvingConflict {
                                prompt,
                                rx,
                                next: ConflictNextPhase::Write,
                            };
                            return Ok(false);
                        }
                    }
                    let work = if target_side == Side::Local {
                        let source = transfer.staged.clone();
                        let destination = PathBuf::from(&transfer.destination);
                        let overwrite = transfer.options.overwrite;
                        let preserve_time = transfer.options.preserve_time;
                        let cancel = transfer.cancel.clone();
                        let progress = transfer.publish_progress.clone();
                        let use_conflicts = !overwrite
                            && (!transfer.moving || transfer.source_side == Side::Remote);
                        if use_conflicts {
                            let batch_id = transfer.batch_id;
                            let source_host = if transfer.source_side == Side::Local {
                                "local".to_owned()
                            } else {
                                self.panes[transfer.source]
                                    .manager(parent)
                                    .active_profile
                                    .as_ref()
                                    .map(|p| p.host.clone())
                                    .unwrap_or_else(|| "sftp".to_owned())
                            };
                            let conflict_tx = parent.worker_conflict_tx.clone();
                            let next_conflict_id = Arc::clone(&parent.next_conflict_id);
                            let skipped = Arc::clone(&transfer.skipped);
                            Some(Self::local(move || {
                                if cancel.load(Ordering::Relaxed) {
                                    bail!(crate::file_ops::LocalizedFileError(
                                        "msg.23a2a9bfcf74c4a1"
                                    ));
                                }
                                copy_local_with_conflicts(
                                    &source,
                                    &destination,
                                    overwrite,
                                    preserve_time,
                                    batch_id,
                                    &source_host,
                                    &conflict_tx,
                                    &next_conflict_id,
                                    &cancel,
                                    &cancel,
                                    Some(&progress),
                                    Some(&skipped),
                                )
                            })?)
                        } else {
                            Some(Self::local(move || {
                                if cancel.load(Ordering::Relaxed) {
                                    bail!(crate::file_ops::LocalizedFileError(
                                        "msg.23a2a9bfcf74c4a1"
                                    ));
                                }
                                crate::file_ops::copy_local_with_progress(
                                    &source,
                                    &destination,
                                    overwrite,
                                    preserve_time,
                                    &cancel,
                                    Some(&progress),
                                )
                            })?)
                        }
                    } else {
                        let manager = self.panes[transfer.target].manager(parent);
                        let direct = transfer.direct_upload(target_side);
                        let (local, options) = if direct {
                            (PathBuf::from(&transfer.entry.path), transfer.options)
                        } else {
                            (
                                transfer.staged.clone(),
                                Options {
                                    resume: false,
                                    ..transfer.options
                                },
                            )
                        };
                        Self::queue_remote(
                            manager,
                            transfer.target,
                            Operation::Upload {
                                local,
                                remote: transfer.destination.clone(),
                                directory: transfer.entry.directory,
                                options,
                                protocol: manager.file_protocol,
                            },
                            crate::tr_format!("msg.d74e77c1082fdef9", transfer.entry.name),
                            Some(transfer.batch_id),
                        )?
                    };
                    if let Some(work) = work {
                        transfer.phase = Phase::Writing(work);
                    }
                }
                Phase::Writing(work) => {
                    if let Some(result) = self.work_result(parent, work, &transfer.cancel) {
                        if result.is_ok() && self.remote_work_skipped(parent, work) {
                            transfer.skipped.store(true, Ordering::Release);
                        }
                        if let Err(error) = result {
                            let retry_as_conflict = target_side == Side::Remote
                                && !transfer.options.overwrite
                                && !transfer.entry.directory
                                && !transfer.conflict_resolved
                                && is_already_exists_transfer_error(&error)
                                && {
                                    let manager = self.panes[transfer.target].manager(parent);
                                    !manager.ftp_mode && !manager.is_openssh_sftp
                                };
                            if retry_as_conflict {
                                let (target_host, is_prod, existing) = {
                                    let manager = self.panes[transfer.target].manager(parent);
                                    let host = manager
                                        .active_profile
                                        .as_ref()
                                        .map(|p| p.host.clone())
                                        .unwrap_or_else(|| "sftp".to_owned());
                                    (
                                        host,
                                        manager.is_remote_prod(),
                                        manager.remote_entry_in_tree(&transfer.destination),
                                    )
                                };
                                let (src_host, src_size, src_mtime) =
                                    if transfer.source_side == Side::Local {
                                        (
                                            "local".to_owned(),
                                            transfer.entry.size,
                                            transfer.entry.modified,
                                        )
                                    } else {
                                        let host = self.panes[transfer.source]
                                            .manager(parent)
                                            .active_profile
                                            .as_ref()
                                            .map(|p| p.host.clone())
                                            .unwrap_or_else(|| "sftp".to_owned());
                                        (host, transfer.entry.size, transfer.entry.modified)
                                    };
                                let prompt = crate::transfer_stage::ConflictPrompt {
                                    id: parent.next_conflict_prompt_id(),
                                    batch_id: transfer.batch_id,
                                    source: crate::transfer_stage::ConflictSideMeta {
                                        host: src_host,
                                        path: transfer.entry.path.clone(),
                                        size: src_size,
                                        mtime: src_mtime,
                                    },
                                    target: crate::transfer_stage::ConflictSideMeta {
                                        host: target_host,
                                        path: transfer.destination.clone(),
                                        size: existing.as_ref().and_then(|e| e.size),
                                        mtime: existing.as_ref().and_then(|e| e.modified),
                                    },
                                    is_prod,
                                };
                                let rx = parent.push_conflict_prompt_scoped(prompt.clone(), None, None);
                                transfer.phase = Phase::ResolvingConflict {
                                    prompt,
                                    rx,
                                    next: ConflictNextPhase::Write,
                                };
                                return Ok(false);
                            }
                            return Err(error);
                        }
                        let (bytes, _, _, _) = Self::publish_amounts(&mut self.panes, parent, &transfer);
                        transfer.published_bytes = bytes;
                        if cancelled {
                            bail!(crate::file_ops::LocalizedFileError("msg.545c6de56b891d13"));
                        }
                        if transfer.moving && !transfer.skipped.load(Ordering::Acquire) {
                            transfer.phase = Phase::Remove;
                        } else {
                            return Ok(true);
                        }
                    }
                }
                Phase::Remove => {
                    let work = if transfer.source_side == Side::Local {
                        let source = PathBuf::from(&transfer.entry.path);
                        let staged = transfer.staged.clone();
                        let cancel = transfer.cancel.clone();
                        Some(Self::local(move || {
                            crate::file_ops::remove_verified_local(&source, &staged, &cancel)
                        })?)
                    } else {
                        let manager = self.panes[transfer.source].manager(parent);
                        let staged = if transfer.direct_download(target_side) {
                            PathBuf::from(&transfer.destination)
                        } else {
                            transfer.staged.clone()
                        };
                        Self::queue_remote(
                            manager,
                            transfer.source,
                            Operation::RemoveVerified {
                                path: transfer.entry.path.clone(),
                                staged,
                                directory: transfer.entry.directory,
                            },
                            crate::tr_format!("msg.5bb26f9ca3f786f1", transfer.entry.name),
                            None,
                        )?
                    };
                    if let Some(work) = work {
                        transfer.phase = Phase::Removing(work);
                    }
                }
                Phase::Removing(work) => {
                    if let Some(result) = self.work_result(parent, work, &transfer.cancel) {
                        result?;
                        return Ok(true);
                    }
                }
            }
            Ok(false)
        })();
        match result {
            Ok(false) => self.current = Some(transfer),
            Ok(true) => self.finish(parent, transfer, Ok(())),
            Err(error) => self.finish(parent, transfer, Err(error)),
        }
    }
    fn finish(&mut self, parent: &mut Manager, transfer: Transfer, result: Result<()>) {
        let mut touched_local = false;
        for index in [transfer.source, transfer.target] {
            let side = self.panes[index].side();
            let manager = self.panes[index].manager(parent);
            if side == Side::Local {
                touched_local = true;
                manager.panels.local_tree.clear();
                manager.local_list(manager.local_cwd.clone());
            } else if manager.connected {
                manager.tree.clear();
                manager.remote_list(manager.explorer_root.clone());
            }
        }
        if touched_local {
            parent.panels.local_tree.clear();
            parent.local_list(parent.local_cwd.clone());
        }
        match result {
            Ok(()) => {
                transfer.batch_done.fetch_add(transfer.published_bytes, Ordering::Relaxed);
                self.result = format!(
                    "{}: {}",
                    if transfer.moving {
                        crate::i18n::text("msg.bb53171b3f4d44ba")
                    } else {
                        crate::i18n::text("msg.d2d08c715ee66cbd")
                    },
                    transfer.entry.name
                );
                if self.batch_failures == 0 {
                    self.error.clear();
                    self.error_phrase = None;
                    self.error_detail = None;
                }
            }
            Err(error) => {
                self.batch_failures += 1;
                self.set_error_detail(CommanderError::Transfer {
                    name: transfer.entry.name.clone(),
                    error,
                });
            }
        }
        if !self.queue.iter().any(|pending| pending.batch_id == transfer.batch_id) {
            parent.clear_conflict_batch_policy(transfer.batch_id);
        }
        if self.queue.is_empty() {
            self.batch_failures = 0;
        }
        thread::spawn(move || drop(transfer));
    }
    pub(in crate::files) fn fill_saved(
        &mut self,
        key: &str,
        credentials: &mut vault::Credentials,
        sessions: &[Session],
    ) {
        for pane in &mut self.panes {
            if let Some(manager) = &mut pane.manager {
                let mut copy = credentials.clone();
                manager.fill_saved(key, &mut copy, sessions);
            }
        }
    }
}

fn relay_file_with_verified_move<
    S: crate::openssh_sftp::SftpRelayClient,
    D: crate::openssh_sftp::SftpRelayClient,
>(
    src: &mut S,
    src_path: &str,
    dst: &mut D,
    dst_path: &str,
    overwrite: bool,
    moving: bool,
    expected_size: u64,
    cancel: &AtomicBool,
    progress: &RelayProgress,
) -> Result<RelayOutcome> {
    if cancel.load(Ordering::Relaxed) {
        bail!(crate::file_ops::LocalizedFileError("msg.545c6de56b891d13"));
    }
    if !overwrite {
        if let Some(existing_size) = dst.relay_stat_size(dst_path) {
            return Ok(RelayOutcome::TargetExists {
                size: Some(existing_size),
                mtime: None,
            });
        }
    }
    let src_size = src.relay_stat_size(src_path);
    let total_size = src_size.unwrap_or(expected_size);
    progress.set(0, total_size);
    let copied = crate::files::relay_sftp_file_direct(
        src,
        src_path,
        dst,
        dst_path,
        0,
        cancel,
        |done| {
            progress.set(done, total_size.max(done));
            crate::ui_widgets::wake_ui();
        },
    )?;
    if cancel.load(Ordering::Relaxed) {
        bail!(crate::file_ops::LocalizedFileError("msg.545c6de56b891d13"));
    }
    if let Some(verified_dst_size) = dst.relay_stat_size(dst_path) {
        if verified_dst_size != copied {
            bail!(crate::file_ops::LocalizedFileError("msg.70777488b7259898"));
        }
    } else {
        bail!(crate::file_ops::LocalizedFileError("msg.70777488b7259898"));
    }
    if moving {
        if let Some(expected_src_size) = src_size {
            if copied != expected_src_size {
                bail!(crate::file_ops::LocalizedFileError("msg.70777488b7259898"));
            }
        }
        src.relay_remove(src_path)?;
    }
    Ok(RelayOutcome::Completed(copied))
}

#[allow(clippy::too_many_arguments)]
fn run_commander_sftp_relay(
    src_profile: &Session,
    src_pw: &Zeroizing<String>,
    src_pp: &Zeroizing<String>,
    src_path: &str,
    dst_profile: &Session,
    dst_pw: &Zeroizing<String>,
    dst_pp: &Zeroizing<String>,
    dst_path: &str,
    overwrite: bool,
    moving: bool,
    expected_size: u64,
    cancel: &AtomicBool,
    progress: &RelayProgress,
) -> Result<RelayOutcome> {
    if cancel.load(Ordering::Relaxed) {
        bail!(crate::file_ops::LocalizedFileError("msg.545c6de56b891d13"));
    }
    let _keep_awake = crate::transfer_keepawake::KeepAwakeGuard::acquire("sftp-transfer");
    let src_pw_opt = (!src_pw.is_empty()).then_some(src_pw.as_str());
    let src_pp_opt = (!src_pp.is_empty()).then_some(src_pp.as_str());
    let dst_pw_opt = (!dst_pw.is_empty()).then_some(dst_pw.as_str());
    let dst_pp_opt = (!dst_pp.is_empty()).then_some(dst_pp.as_str());
    let Ok(mut src_client) = crate::openssh_sftp::OpenSshSftpClient::connect_with_stop(
        src_profile,
        src_pw_opt,
        src_pp_opt,
        Some(cancel),
    ) else {
        return Ok(RelayOutcome::FallbackToStaged);
    };
    let Ok(mut dst_client) = crate::openssh_sftp::OpenSshSftpClient::connect_with_stop(
        dst_profile,
        dst_pw_opt,
        dst_pp_opt,
        Some(cancel),
    ) else {
        return Ok(RelayOutcome::FallbackToStaged);
    };
    if !overwrite {
        if let Ok(dst_attrs) = dst_client.stat(dst_path) {
            return Ok(RelayOutcome::TargetExists {
                size: dst_attrs.size,
                mtime: dst_attrs.mtime.map(u64::from),
            });
        }
    }
    relay_file_with_verified_move(
        &mut src_client,
        src_path,
        &mut dst_client,
        dst_path,
        overwrite,
        moving,
        expected_size,
        cancel,
        progress,
    )
}

const DROP_CLEANUP_TIMEOUT: Duration = Duration::from_secs(30);

fn wait_for_completion(completion: &AtomicBool, timeout: Duration) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    while !completion.load(Ordering::Acquire) {
        if std::time::Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(10));
    }
    true
}

impl Drop for Commander {
    fn drop(&mut self) {
        let mut pending = self.queue.drain(..).collect::<Vec<_>>();
        if let Some(current) = self.current.take() {
            pending.push(current);
        }
        for transfer in &pending {
            transfer.cancel.store(true, Ordering::Relaxed);
            if let Phase::Reading(Work::Remote { cancel, .. })
            | Phase::Writing(Work::Remote { cancel, .. })
            | Phase::Removing(Work::Remote { cancel, .. }) = &transfer.phase
            {
                cancel.store(true, Ordering::Relaxed);
            }
        }
        thread::spawn(move || {
            for transfer in pending {
                match &transfer.phase {
                    Phase::Reading(Work::Remote { completion, .. })
                    | Phase::Writing(Work::Remote { completion, .. })
                    | Phase::Removing(Work::Remote { completion, .. }) => {
                        let _ = wait_for_completion(completion, DROP_CLEANUP_TIMEOUT);
                    }
                    Phase::Reading(Work::Local(receive))
                    | Phase::Writing(Work::Local(receive))
                    | Phase::Removing(Work::Local(receive)) => {
                        let _ = receive.recv_timeout(DROP_CLEANUP_TIMEOUT);
                    }
                    Phase::Relaying(work) => {
                        let _ = work.receive.recv_timeout(DROP_CLEANUP_TIMEOUT);
                    }
                    _ => {}
                }
                drop(transfer);
            }
        });
    }
}






fn same_listing(left: &[Entry], right: &[Entry]) -> bool {
    left.len() == right.len()
        && left.iter().zip(right).all(|(a, b)| {
            a.path == b.path
                && a.name == b.name
                && a.directory == b.directory
                && a.regular == b.regular
                && a.size == b.size
                && a.modified == b.modified
        })
}
#[cfg_attr(not(test), allow(dead_code))]
fn compare_entries(
    left: &[Entry],
    right: &[Entry],
    stop: &AtomicBool,
) -> Option<[HashSet<String>; 2]> {
    compare_entries_mode(left, right, stop, false)
}
fn compare_entries_mode(
    left: &[Entry],
    right: &[Entry],
    stop: &AtomicBool,
    equal: bool,
) -> Option<[HashSet<String>; 2]> {
    let mut result = [HashSet::new(), HashSet::new()];
    for (side, (entries, other)) in [(left, right), (right, left)].into_iter().enumerate() {
        let mut index = std::collections::HashMap::with_capacity(other.len());
        for entry in other {
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            index.entry(entry.name.as_str()).or_insert(entry);
        }
        for entry in entries {
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            let peer = index.get(entry.name.as_str()).copied();
            let different = match peer {
                None => true,
                Some(peer)
                    if peer.directory != entry.directory || peer.regular != entry.regular =>
                {
                    true
                }
                Some(_) if entry.directory => false,
                Some(peer) => match (entry.modified, peer.modified) {
                    (Some(a), Some(b)) if a != b => true,
                    _ => entry.size != peer.size,
                },
            };
            if different != equal {
                result[side].insert(entry.path.clone());
            }
        }
    }
    Some(result)
}




