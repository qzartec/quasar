use super::*;
use crate::files::ftp_adapter::{self, Profile as FtpProfile};
use anyhow::ensure;
use std::time::Duration;

#[derive(Clone, PartialEq)]
enum Choice {
    Computer,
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
                }
                Choice::Ssh(profile) => {
                    let normalized = crate::ssh_session_info::normalize_profile(profile.clone())
                        .unwrap_or_else(|_| profile.clone());
                    let explorer = normalized.explorer_profile().into_owned();
                    let compatibility = explorer.options.browser == crate::ssh_options::Browser::Scp;
                    let (ssh_password, ssh_passphrase) = if !explorer.key.trim().is_empty() {
                        (Zeroizing::new(String::new()), password)
                    } else {
                        (password, Zeroizing::new(String::new()))
                    };
                    manager.active_profile = Some(explorer.clone());
                    manager.connection = Some(Connection::start_with_metrics(
                        explorer,
                        ssh_password,
                        ssh_passphrase,
                        compatibility,
                        socket.map(Path::to_owned),
                        false,
                    ));
                    manager.connecting = true;
                    manager.status = FileStatus::Phrase("msg.4728c8072e97f02e");
                    manager.panels.active = Side::Remote;
                }
                Choice::Ftp(profile) => {
                    manager.credential_scope = Some(profile.credential_key());
                    manager.legacy_credential_scope = Some(profile.legacy_credential_key());
                    manager.active_profile = Some(Session {
                        name: profile.name.clone(),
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
        if self.choice == Choice::Computer {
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
enum Phase {
    Read,
    Reading(Work),
    Write,
    Writing(Work),
    Remove,
    Removing(Work),
}
struct Transfer {
    source: usize,
    source_side: Side,
    target: usize,
    source_binding: Option<String>,
    target_binding: String,
    entry: Entry,
    destination: String,
    temporary: Option<tempfile::TempDir>,
    staged: PathBuf,
    moving: bool,
    options: Options,
    cancel: Arc<AtomicBool>,
    phase: Phase,
    read_progress: Arc<crate::file_ops::CopyProgress>,
    publish_progress: Arc<crate::file_ops::CopyProgress>,
    batch_done: Arc<std::sync::atomic::AtomicU64>,
    published_bytes: u64,
}

impl Transfer {
    fn direct_download(&self, target_side: Side) -> bool {
        self.source_side == Side::Remote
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
    pub(in crate::files) fn open_network_folder(
        &mut self,
        parent: &mut Manager,
        path: PathBuf,
    ) -> Result<()> {
        ensure!(
            path.is_absolute(),
            crate::i18n::text("msg.283a1b04cc966e10")
        );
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
        self.panes[1].select(Choice::Computer, 1, None);
        self.panes[1].manager(parent).local_list(path);
        self.active = 1;
        Ok(())
    }
    pub(in crate::files) fn open_file_connection(
        &mut self,
        parent: &mut Manager,
        profile: &FtpProfile,
        password: &mut Zeroizing<String>,
        socket: Option<&Path>,
    ) -> Result<()> {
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
            manager.credential_scope = Some(profile.credential_key());
            manager.legacy_credential_scope = Some(profile.legacy_credential_key());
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
        Self {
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
    fn poll_profile_reload(&mut self) {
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
        let mut entries: Vec<(String, String, Choice)> = sessions
            .iter()
            .map(|p| (p.group.clone(), p.name.clone(), Choice::Ssh(p.clone())))
            .collect();
        for profile in &self.ftp_profiles {
            let choice = file_profile_choice(profile);
            if !entries.iter().any(|(_, _, existing)| *existing == choice) {
                entries.push((profile.group.clone(), profile.name.clone(), choice));
            }
        }
        entries.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
        let mut choice = self.panes[index].choice.clone();
        let mut picked = false;
        let popup_id = ui.make_persistent_id(("endpoint-popup", index));
        let width = ui.available_width().max(40.0);
        let button_text = format!("{}  ▾", self.panes[index].title(parent));
        let button_response = ui.add_sized(
            [width, ui.spacing().interact_size.y],
            egui::Button::new(egui::RichText::new(button_text)).truncate(),
        );
        if button_response.clicked() {
            ui.memory_mut(|m| m.toggle_popup(popup_id));
            self.active = index;
            match crate::storage::path("ftp-profiles.json") {
                Ok(path) => self.reload_profiles(path),
                Err(error) => {
                    self.set_error_detail(CommanderError::FindFtpProfiles(format!("{error:#}")))
                }
            }
        }
        egui::popup_below_widget(
            ui,
            popup_id,
            &button_response,
            egui::popup::PopupCloseBehavior::CloseOnClickOutside,
            |ui| {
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
                            ui.memory_mut(|m| m.close_popup());
                        }
                        let groups: std::collections::BTreeSet<_> =
                            entries.iter().map(|(group, _, _)| group.clone()).collect();
                        for group in groups {
                            let mut items = |ui: &mut egui::Ui| {
                                for (_, name, value) in
                                    entries.iter().filter(|(g, _, _)| g == &group)
                                {
                                    if ui
                                        .selectable_value(&mut choice, value.clone(), name)
                                        .clicked()
                                    {
                                        picked = true;
                                        ui.memory_mut(|m| m.close_popup());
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
            },
        );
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
    fn reconnect_pane(&mut self, parent: &mut Manager, index: usize, socket: Option<&Path>) {
        let choice = self.panes[index].choice.clone();
        if choice != Choice::Computer && choice != Choice::ActiveSsh {
            self.select_pane_choice(parent, index, choice, socket);
        }
    }
    fn ssh_choices(index: usize, sessions: &[Session]) -> Vec<Choice> {
        std::iter::once(Choice::ActiveSsh)
            .filter(|_| index == 1)
            .chain(sessions.iter().cloned().map(Choice::Ssh))
            .collect()
    }
    

    
    
    
    
    
    
    pub(in crate::files) fn show_dialogs(&mut self, ctx: &egui::Context) {
        for pane in &mut self.panes {
            if let Some(manager) = &mut pane.manager {
                manager.editor_ui(ctx);
                manager.local_editor.show(ctx);
                manager.panel_dialogs(ctx);
            }
        }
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
                manager.begin_file_frame(&ctx);
            }
        }
        let list_focus = parent.has_panel_focus(&ctx)
            || self.panes.iter().any(|pane| {
                pane.manager
                    .as_ref()
                    .is_some_and(|manager| manager.has_panel_focus(&ctx))
            });
        if (!ctx.wants_keyboard_input() || list_focus)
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
        if ctx
            .data_mut(|d| d.remove_temp::<bool>(egui::Id::new("commander-compare-request")))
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
        crate::ui_widgets::resizable_columns(ui, "file-endpoints", 2, |columns| {
            for (index, column) in columns.iter_mut().enumerate() {
                column.set_max_height(height);
                self.selector(column, index, parent, sessions, socket);
                column.push_id(("endpoint-pane", index), |ui| {
                    let side = self.panes[index].side();
                    let choice_can_reconnect = !matches!(
                        self.panes[index].choice,
                        Choice::Computer | Choice::ActiveSsh
                    );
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
                    let pane_rect_id = egui::Id::new(("file-manager-pane-rect", index));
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
                        let default_size = egui::TextStyle::Body.resolve(&ctx.style()).size;
                        let next = if zoom_reset {
                            default_size
                        } else {
                            crate::ssh_view_zoom::file_panel_zoom(&zoom_key)
                                .unwrap_or(default_size)
                                + zoom_steps
                        };
                        crate::ssh_view_zoom::record_file_panel_zoom(&zoom_key, next);
                    }
                    let panel_zoom = crate::ssh_view_zoom::file_panel_zoom(&zoom_key);
                    manager.external_target = target_ready;
                    manager.external_mode = true;
                    if side == Side::Remote {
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
        if let Some((moving, entries)) = toolbar_action {
            self.request_transfer(parent, toolbar_source, entries, moving);
        }
        let transfer_active = self.current.is_some();
        for index in 0..2 {
            let manager = self.panes[index].manager(parent);
            manager.external_transfer_active = transfer_active;
            if let Some((moving, entries)) = manager.external_action.take() {
                self.request_transfer(parent, index, entries, moving);
            }
        }
        self.drops(parent);
        for pane in &mut self.panes {
            if let Some(manager) = &mut pane.manager {
                manager.finish_file_drag();
            }
        }
        if let Some(transfer) = &self.current {
            if !transfer.moving {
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
            }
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
                .id(egui::Id::new("endpoint-move-confirmation"))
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
                .id(egui::Id::new("endpoint-ftp-overwrite-confirmation"))
                .collapsible(false)
                .modal(true)
                .resizable(false)
                .show(&ctx, |ui| {
                    ui.label(crate::i18n::text("msg.bc2865e70abb3352"));
                    for entry in pending.entries.iter().take(6) {
                        ui.label(&entry.name);
                    }
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked()
                        {
                            decision = Some(false);
                        }
                        if crate::ui_widgets::primary_action(
                            ui,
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
        let source_profile = self.panes[source].manager(parent).active_endpoint();
        let paths = crate::file_ops::reduced_paths(
            &entries.iter().map(|e| e.path.clone()).collect::<Vec<_>>(),
            source_side == Side::Remote,
        );
        let batch_done = Arc::new(std::sync::atomic::AtomicU64::new(0));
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
                let direct_download = source_side == Side::Remote
                    && target_side == Side::Local
                    && (!moving || !entry.directory);
                let direct_upload =
                    source_side == Side::Local && target_side == Side::Remote && !moving;
                let (temporary, staged) = if direct_download || direct_upload {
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
                    cancel: Arc::new(AtomicBool::new(false)),
                    phase: if direct_upload {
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
    ) -> Result<Option<Work>> {
        if !manager.connected {
            bail!(crate::file_ops::LocalizedFileError("msg.6d19a4cf38193c71"));
        }
        let connection = manager
            .connection
            .as_ref()
            .context(crate::file_ops::LocalizedFileError("msg.0f457867d8d8c840"))?;
        let id = manager.next_job;
        let job = Job::new(id, label, true, None);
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
        for pane in &mut self.panes {
            if let Some(manager) = &mut pane.manager {
                manager.poll();
                manager.poll_local_work();
                if let Some(cleared) = manager.panels.cleared_clipboard_epoch.take() {
                    if self.clipboard.as_ref().is_some_and(|c| c.epoch == cleared) {
                        self.clipboard = None;
                    }
                }
            }
        }
        parent.poll_local_work();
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
            Phase::Reading(_) | Phase::Writing(_) | Phase::Removing(_)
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
                Phase::Read => {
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
                        )?
                    };
                    if let Some(work) = work {
                        transfer.phase = Phase::Reading(work);
                    }
                }
                Phase::Reading(work) => {
                    if let Some(result) = self.work_result(parent, work, &transfer.cancel) {
                        result?;
                        if transfer.direct_download(target_side) {
                            let (bytes, _, _, _) =
                                Self::publish_amounts(&mut self.panes, parent, &transfer);
                            transfer.published_bytes = bytes;
                            if cancelled {
                                bail!(crate::file_ops::LocalizedFileError("msg.545c6de56b891d13"));
                            }
                            if transfer.moving {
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
                    let work = if target_side == Side::Local {
                        let source = transfer.staged.clone();
                        let destination = PathBuf::from(&transfer.destination);
                        let overwrite = transfer.options.overwrite;
                        let preserve_time = transfer.options.preserve_time;
                        let cancel = transfer.cancel.clone();
                        let progress = transfer.publish_progress.clone();
                        Some(Self::local(move || {
                            if cancel.load(Ordering::Relaxed) {
                                bail!(crate::file_ops::LocalizedFileError("msg.23a2a9bfcf74c4a1"));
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
                        )?
                    };
                    if let Some(work) = work {
                        transfer.phase = Phase::Writing(work);
                    }
                }
                Phase::Writing(work) => {
                    if let Some(result) = self.work_result(parent, work, &transfer.cancel) {
                        result?;
                        let (bytes, _, _, _) = Self::publish_amounts(&mut self.panes, parent, &transfer);
                        transfer.published_bytes = bytes;
                        if cancelled {
                            bail!(crate::file_ops::LocalizedFileError("msg.545c6de56b891d13"));
                        }
                        if transfer.moving {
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




