use anyhow::{bail, Context, Result};
use eframe::egui;
use portable_pty::CommandBuilder;
use base64::{engine::general_purpose::STANDARD, Engine};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};



enum Event {
    Identities(Vec<String>),
}

#[derive(Default)]
pub struct Manager {
    pub visible: bool,
    identities: Option<Vec<String>>,
    pending: Option<Receiver<Result<Event>>>,
    key: String,
    lifetime: u16,
    error: String,
    error_phrase: Option<(&'static str, String)>,
    picker_request: Option<egui::ViewportId>,
    picker: Option<(
        crate::file_picker_broker::Ticket,
        crate::ui_dialogs::OwnerIdentity,
        String,
        Option<PathBuf>,
        bool,
    )>,
    
    #[cfg(target_os = "linux")]
    private: Option<PrivateAgent>,
}

#[cfg_attr(not(test), allow(dead_code))]
impl Manager {
    fn set_phrase_error(&mut self, key: &'static str) {
        self.error = crate::i18n::text(key).to_owned();
        self.error_phrase = Some((key, self.error.clone()));
    }
    fn display_error(&self) -> &str {
        self.error_phrase
            .as_ref()
            .filter(|(_, original)| original == &self.error)
            .map(|(key, _)| crate::i18n::text(key))
            .unwrap_or(&self.error)
    }
    
    
    
    fn background(&mut self, operation: impl FnOnce() -> Result<Event> + Send + 'static) {
        if self.pending.is_some() {
            return;
        }
        self.error.clear();
        let (sender, receiver) = mpsc::channel();
        match thread::Builder::new()
            .name("codebase-ssh-agent".into())
            .spawn(move || {
                let _ = sender.send(operation());
            }) {
            Ok(_) => self.pending = Some(receiver),
            Err(error) => self.error = error.to_string(),
        }
    }

    pub fn socket(&self) -> Option<&Path> {
        #[cfg(target_os = "linux")]
        if let Some(agent) = self.private.as_ref().filter(|agent| agent.ready) {
            return Some(&agent.socket);
        }
        None
    }

    pub fn effective_socket(&self) -> Option<PathBuf> {
        if let Some(private) = self.socket() {
            return Some(private.to_path_buf());
        }
        discover_agent_sockets(None)
            .into_iter()
            .next()
            .map(|discovered| discovered.endpoint)
    }

    pub fn refresh(&mut self) {
        let socket = self.effective_socket();
        self.background(move || identities(socket.as_deref()).map(Event::Identities));
    }

    fn poll(&mut self) {
        let Some(receiver) = &self.pending else {
            return;
        };
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.pending = None;
                self.identities = None;
                self.set_phrase_error("msg.9a550bb82b7173c1");
                return;
            }
        };
        self.pending = None;
        match result {
            Ok(Event::Identities(keys)) => self.identities = Some(keys),
            Err(error) => {
                self.identities = None;
                self.error = format!("{error:#}");
            }
        }
    }

    fn identities_ui(&mut self, ui: &mut egui::Ui) {
        ui.group(|ui| {
            ui.set_width(ui.available_width());
            ui.strong(crate::i18n::text("msg.9a8f7881125389e5"));
            
            
            let filter_state_id = egui::Id::unique("ssh-agent-identities-filter-state");
            let filter_input_id = egui::Id::unique("ssh-agent-identities-filter-input");
            let mut filter = ui
                .ctx()
                .data(|data| data.get_temp::<String>(filter_state_id))
                .unwrap_or_default();
            let can_refresh = !self.starting() && self.pending.is_none();
            if !crate::ui_dialogs::modal_is_open(ui.ctx()) {
                if ui.input_mut(|input| {
                    input.consume_shortcut(&egui::KeyboardShortcut::new(
                        egui::Modifiers::COMMAND,
                        egui::Key::F,
                    ))
                }) {
                    ui.memory_mut(|memory| memory.request_focus(filter_input_id));
                }
                if can_refresh
                    && ui.input_mut(|input| {
                        input.consume_key(egui::Modifiers::NONE, egui::Key::F5)
                            || input.consume_shortcut(&egui::KeyboardShortcut::new(
                                egui::Modifiers::COMMAND,
                                egui::Key::R,
                            ))
                    })
                {
                    self.refresh();
                }
            }
            let filter_hint = crate::ui_widgets::tooltip_with_shortcut(
                crate::i18n::text("msg.be6156b8e4de367a"),
                "Ctrl+F",
            );
            let filter_resp = crate::ui_widgets::pasteable_singleline_with_id(
                ui,
                filter_input_id,
                egui::TextEdit::singleline(&mut filter)
                    .hint_text(filter_hint)
                    .desired_width(f32::INFINITY),
            );
            if filter_resp.has_focus() {
                crate::ui_dialogs::suppress_escape_close(ui.ctx());
                if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
                {
                    if !filter.is_empty() {
                        filter.clear();
                    } else {
                        filter_resp.surrender_focus();
                    }
                }
            }
            crate::ui_widgets::right_actions(ui, |ui| {
                let refresh_label = crate::i18n::text("msg.163a016f3df71adc");
                let refresh = ui
                    .add_enabled(can_refresh, egui::Button::new(refresh_label))
                    .on_hover_text(crate::ui_widgets::tooltip_with_shortcut(
                        refresh_label,
                        "F5 / Ctrl+R",
                    ));
                
                if refresh.clicked() {
                    self.refresh();
                }
                if self.pending.is_some() {
                    let spinner = ui.spinner();
                    
                    #[cfg(not(test))]
                    let _ = &spinner;
                }
            });
            let needle = filter.trim().to_lowercase();
            if let Some(keys) = &self.identities {
                if keys.is_empty() {
                    ui.label(crate::i18n::text("msg.59f6eb709406b22e"));
                }
                egui::ScrollArea::both().max_height(180.0).show(ui, |ui| {
                    for key in keys {
                        if !needle.is_empty() && !key.to_lowercase().contains(&needle) {
                            continue;
                        }
                        let row = crate::ui_widgets::copyable_monospace(ui, key);
                        
                        #[cfg(not(test))]
                        let _ = &row;
                    }
                });
                if keys.iter().any(|line| is_fido2_identity_line(line)) {
                    ui.colored_label(
                        egui::Color32::from_rgb(255, 196, 86),
                        fido2_touch_notice(),
                    );
                }
            }
            ui.ctx()
                .data_mut(|data| data.insert_temp(filter_state_id, filter));
            crate::ui_widgets::error_notification(ui, self.display_error());
            
            
        });
    }
    fn key_controls(
        &mut self,
        ui: &mut egui::Ui,
        operation_active: bool,
        command: &mut Option<CommandBuilder>,
    ) {
        ui.group(|ui| {
            ui.set_width(ui.available_width());
            ui.strong(crate::i18n::text("msg.11b95096788f21cb"));
            ui.horizontal_wrapped(|ui| {
                crate::ui_widgets::pasteable_singleline_with_id(
                    ui,
                    ui.make_persistent_id("ssh-agent-key-path"),
                    egui::TextEdit::singleline(&mut self.key)
                        .hint_text(crate::i18n::text("msg.4bd44db4e51ae703"))
                        .desired_width((ui.available_width() - 100.0).max(90.0)),
                );
                if ui
                    .add_enabled(
                        self.pending.is_none() && self.picker.is_none(),
                        egui::Button::new(crate::i18n::text("msg.a413d0a1c6ad9bde")),
                    )
                    .clicked()
                {
                    self.picker_request = Some(ui.ctx().viewport_id());
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(crate::i18n::text("msg.f76a9d087cc9f2f5"));
                let response = ui
                    .add(egui::DragValue::new(&mut self.lifetime).range(0..=1440))
                    .on_hover_text(crate::i18n::text("msg.c649e48264447632"));
                
                #[cfg(not(all(test, windows)))]
                let _ = &response;
            });
            crate::ui_widgets::right_actions(ui, |ui| {
                ui.add_enabled_ui(
                    !operation_active
                        && !self.starting()
                        && !self.key.is_empty()
                        && self.pending.is_none()
                        && self.picker.is_none(),
                    |ui| {
                        for (remove, label) in [
                            (false, crate::i18n::text("msg.ecbceec84c45e729")),
                            (true, crate::i18n::text("msg.d3499469e84f9564")),
                        ] {
                            if ui.button(label).clicked() {
                                let raw_key = self.key.trim().trim_matches('"');
                                let expanded_key = crate::ssh_session_info::expand_user_path(raw_key);
                                match std::path::absolute(expanded_key) {
                                    Ok(path) => {
                                        let mut ssh_add = CommandBuilder::new("ssh-add");
                                        if let Some(socket) = self.effective_socket() {
                                            ssh_add.env("SSH_AUTH_SOCK", socket);
                                        }
                                        if remove {
                                            ssh_add.arg("-d");
                                        } else if self.lifetime > 0 {
                                            ssh_add.args(["-t", &format!("{}m", self.lifetime)]);
                                        }
                                        ssh_add.arg(path);
                                        *command = Some(ssh_add);
                                    }
                                    Err(error) => {
                                        self.error =
                                            crate::tr_format!("msg.d334ffeb108b4ce7", error = error)
                                    }
                                }
                            }
                        }
                    },
                );
            });
        });
    }
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn show(&mut self, ctx: &egui::Context, operation_active: bool) -> Option<CommandBuilder> {
        self.show_with_broker(ctx, operation_active, None)
    }

    pub fn show_with_broker(
        &mut self,
        ctx: &egui::Context,
        operation_active: bool,
        broker: Option<&mut crate::file_picker_broker::Broker>,
    ) -> Option<CommandBuilder> {
        self.show_with_picker_directory(ctx, operation_active, broker, || {
            directories::BaseDirs::new()
                .map(|dirs| dirs.home_dir().to_path_buf())
                .unwrap_or_default()
        })
    }

    fn show_with_picker_directory(
        &mut self,
        ctx: &egui::Context,
        operation_active: bool,
        broker: Option<&mut crate::file_picker_broker::Broker>,
        directory: impl FnOnce() -> PathBuf,
    ) -> Option<CommandBuilder> {
        #[cfg(target_os = "linux")]
        self.poll_private();
        self.poll();
        if !self.visible {
            self.picker = None;
            self.picker_request = None;
            return None;
        }
        if let Some((ticket, owner, original_key, socket, starting)) = self.picker.take() {
            if crate::ui_dialogs::owner_identity_live(ctx, owner)
                && original_key == self.key
                && socket.as_deref() == self.socket()
                && starting == self.starting()
            {
                match ticket.try_take() {
                    None => self.picker = Some((ticket, owner, original_key, socket, starting)),
                    Some(crate::file_picker_broker::Reply::Selected(selection)) => {
                        if let Some(path) = selection.paths.into_iter().next() {
                            self.key = path.to_string_lossy().into_owned();
                        }
                    }
                    Some(crate::file_picker_broker::Reply::Failed(error)) => {
                        self.error = crate::i18n::phrase(
                            "msg.c6b9df78c0d73c03",
                            &[("error", error.to_string())],
                        )
                    }
                    Some(crate::file_picker_broker::Reply::Cancelled) => {}
                }
            }
        }
        let agent_starting = self.starting();
        if !agent_starting && self.identities.is_none() && self.error.is_empty() {
            self.refresh();
        }
        let mut visible = true;
        let mut command = None;
        let mut close = false;
        crate::ui_dialogs::Window::new("msg.ec942199fad7c98b")
            .open(&mut visible)
            .default_width(820.0)
            .show(ctx, |ui| {
                #[cfg(target_os = "linux")]
                ui.horizontal_wrapped(|ui| {
                    if self.private.is_some() {
                        ui.label(if agent_starting {
                            crate::i18n::text("msg.fb5e85526ce5c5fd")
                        } else {
                            crate::i18n::text("msg.3aae3cfa6975aea7")
                        });
                        if ui
                            .add_enabled(
                                !operation_active,
                                egui::Button::new(crate::i18n::text("msg.a1f76607772a674a")),
                            )
                            .clicked()
                        {
                            self.private = None;
                            self.identities = None;
                            self.pending = None;
                            self.error.clear();
                        }
                    } else if ui
                        .add_enabled(
                            !operation_active,
                            egui::Button::new(crate::i18n::text("msg.0ae6f6ff6b861f9c")),
                        )
                        .clicked()
                    {
                        self.identities = None;
                        self.pending = None;
                        self.error.clear();
                        match PrivateAgent::start() {
                            Ok(agent) => self.private = Some(agent),
                            Err(error) => self.error = format!("{error:#}"),
                        }
                    }
                });
                if ui.available_width() >= 720.0 {
                    crate::ui_widgets::resizable_columns(ui, "ssh-agent", 2, |columns| {
                        self.identities_ui(&mut columns[0]);
                        self.key_controls(&mut columns[1], operation_active, &mut command);
                    });
                } else {
                    self.identities_ui(ui);
                    self.key_controls(ui, operation_active, &mut command);
                }
                #[cfg(windows)]
                ui.small(crate::i18n::text("msg.b595a4ba7e9a7b98"));
                #[cfg(not(windows))]
                if self.socket().is_none() && !self.starting() {
                    ui.small(crate::i18n::text("msg.7a5928c2ecb62215"));
                }
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    let response = ui.button(crate::i18n::text("msg.a7a4033657e89fc9"));
                    
                    close = response.clicked();
                });
            });
        self.visible = visible && !close && command.is_none();
        if !self.visible {
            self.picker = None;
            self.picker_request = None;
        }
        if let Some(viewport) = self.picker_request.take().filter(|_| self.visible) {
            if let (Some(owner), Some(broker)) =
                (crate::ui_dialogs::owner_identity(ctx, viewport), broker)
            {
                broker.activate_owner(owner);
                let request = crate::file_picker::Request {
                    id: egui::Id::unique("ssh-agent-key-picker"),
                    owner: viewport,
                    title: Some("msg.8cda72ac445d58f3"),
                    mode: crate::file_picker::Mode::OpenFile,
                    directory: directory(),
                    suggested_name: Default::default(),
                    filters: Vec::new(),
                };
                match broker.client().submit(request, owner) {
                    Ok(ticket) => {
                        self.picker = Some((
                            ticket,
                            owner,
                            self.key.clone(),
                            self.socket().map(Path::to_path_buf),
                            self.starting(),
                        ))
                    }
                    Err(_) => self.error = crate::i18n::text("msg.cc993a7d4be5ccd4").into(),
                }
            } else {
                self.error = crate::i18n::text("msg.cc993a7d4be5ccd4").into();
            }
        }
        command
    }

    fn starting(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.private.as_ref().is_some_and(|agent| !agent.ready)
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }

    #[cfg(target_os = "linux")]
    fn poll_private(&mut self) {
        let Some(agent) = &mut self.private else {
            return;
        };
        let failure = match agent.child.try_wait() {
            Ok(Some(status)) => {
                let mut detail = Vec::new();
                if let Ok(file) = std::fs::File::open(&agent.log) {
                    use std::io::Read;
                    let _ = file.take(4096).read_to_end(&mut detail);
                }
                let stderr = String::from_utf8_lossy(&detail);
                let stderr = stderr.trim();
                let message = if stderr.is_empty() {
                    crate::tr_format!("msg.3be3f5ef714f3eb5", status = status)
                } else {
                    format!(
                        "{}: {stderr}",
                        crate::tr_format!("msg.3be3f5ef714f3eb5", status = status)
                    )
                };
                Some((message, None))
            }
            Ok(None) if !agent.ready => {
                if std::os::unix::net::UnixStream::connect(&agent.socket).is_ok() {
                    agent.ready = true;
                    None
                } else if agent.started.elapsed() >= std::time::Duration::from_secs(3) {
                    const AGENT_TIMEOUT: &str = "msg.b0ff19ca2f8631b5";
                    Some((
                        crate::i18n::text(AGENT_TIMEOUT).to_owned(),
                        Some(AGENT_TIMEOUT),
                    ))
                } else {
                    None
                }
            }
            Ok(None) => None,
            Err(error) => Some((
                crate::tr_format!("msg.a474378f3d9cc15a", error = error),
                None,
            )),
        };
        if let Some((error, key)) = failure {
            self.private = None;
            self.identities = None;
            self.pending = None;
            self.error = error;
            self.error_phrase = key.map(|key| (key, self.error.clone()));
        }
    }
}

#[cfg(target_os = "linux")]
struct PrivateAgent {
    child: std::process::Child,
    socket: PathBuf,
    log: PathBuf,
    ready: bool,
    started: std::time::Instant,
    _directory: tempfile::TempDir,
}

#[cfg(target_os = "linux")]
impl PrivateAgent {
    fn start() -> Result<Self> {
        let directory = tempfile::Builder::new()
            .prefix("codebase-agent-")
            .tempdir_in("/tmp")?;
        let socket = directory.path().join("agent.sock");
        let log = directory.path().join("agent.log");
        let stderr = std::fs::File::create(&log)
            .map(Stdio::from)
            .unwrap_or_else(|_| Stdio::null());
        let mut cmd = Command::new("ssh-agent");
        cmd.args(["-D", "-a"])
            .arg(&socket)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(stderr);
        {
            use std::os::unix::process::CommandExt;
            let parent_pid = unsafe { libc::getpid() };
            unsafe {
                cmd.pre_exec(move || {
                    let _ = libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                    if libc::getppid() != parent_pid {
                        libc::_exit(1);
                    }
                    Ok(())
                });
            }
        }
        let child = cmd
            .spawn()
            .context(crate::i18n::text("msg.bae696e707e7c53c"))?;
        Ok(Self {
            child,
            socket,
            log,
            ready: false,
            started: std::time::Instant::now(),
            _directory: directory,
        })
    }
}

#[cfg(target_os = "linux")]
impl Drop for PrivateAgent {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn identities(socket: Option<&Path>) -> Result<Vec<String>> {
    let mut command = Command::new("ssh-add");
    command.arg("-l");
    read_identities(command, socket)
}

fn read_identities(mut command: Command, socket: Option<&Path>) -> Result<Vec<String>> {
    use std::io::Read;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("LC_ALL", "C");
    if let Some(socket) = socket {
        command.env("SSH_AUTH_SOCK", socket);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let mut child = command
        .spawn()
        .context(crate::i18n::text("msg.6ef73a9cf6016ae3"))?;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_reader = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(pipe) = stdout_pipe {
            let _ = pipe.take(256 * 1024).read_to_end(&mut buf);
        }
        buf
    });
    let stderr_reader = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(pipe) = stderr_pipe {
            let _ = pipe.take(64 * 1024).read_to_end(&mut buf);
        }
        buf
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    bail!(crate::i18n::text("msg.a69cc1fd00d602e9"));
                }
                thread::sleep(std::time::Duration::from_millis(25));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error).context(crate::i18n::text("msg.6ef73a9cf6016ae3"));
            }
        }
    };
    let stdout = stdout_reader.join().unwrap_or_default();
    let stderr = stderr_reader.join().unwrap_or_default();
    parse_identities(Output {
        status,
        stdout,
        stderr,
    })
}

fn parse_identities(output: Output) -> Result<Vec<String>> {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if output.status.success() {
        return Ok(stdout
            .lines()
            .take(256)
            .map(|line| {
                line.chars()
                    .filter(|ch| !ch.is_control())
                    .take(512)
                    .collect()
            })
            .collect());
    }
    if output.status.code() == Some(1)
        && (stdout.contains("The agent has no identities.")
            || stderr.contains("The agent has no identities."))
    {
        return Ok(Vec::new());
    }
    if output.status.code() == Some(2) {
        bail!(crate::i18n::text("msg.e9853c9e6bf3eacf"));
    }
    let raw_detail = if !stderr.trim().is_empty() {
        stderr.trim()
    } else {
        stdout.trim()
    };
    let detail: String = raw_detail.chars().take(512).collect();
    bail!(crate::tr_format!("msg.83ad6b8b74f3fdb3", detail = detail));
}

pub fn fido2_touch_notice() -> &'static str {
    crate::i18n::text("msg.5874029d06c76c01")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentProvider {
    Explicit,
    Environment,
    OnePassword,
    BitwardenNative,
    BitwardenFlatpak,
    BitwardenSnap,
    KeePassXc,
    WindowsNamedPipe,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveredAgent {
    pub provider: AgentProvider,
    pub endpoint: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentIdentity {
    pub key_type: String,
    pub wire_blob: Vec<u8>,
    pub comment: String,
    pub source_path: Option<PathBuf>,
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForwardAgentTarget {
    EndHostShell,
    JumpHost,
    Sftp,
    Metrics,
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForwardAgentDecision {
    Disabled,
    Allowed,
    RequiresProdConfirmation,
    Forbidden(&'static str),
}

pub fn is_fido2_key_type(key_type: &str) -> bool {
    let lower = key_type.trim().to_ascii_lowercase();
    lower.starts_with("sk-")
        || lower.contains("sk-ssh-ed25519")
        || lower.contains("sk-ecdsa-sha2-nistp256")
}

pub fn is_fido2_identity_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.contains("sk-ssh-ed25519")
        || lower.contains("sk-ecdsa-sha2-nistp256")
        || lower.contains("(ed25519-sk)")
        || lower.contains("(ecdsa-sk)")
}

#[allow(dead_code)]
pub fn evaluate_forward_agent(
    requested: bool,
    target: ForwardAgentTarget,
    environment: &str,
) -> ForwardAgentDecision {
    evaluate_forward_agent_with_registry(requested, target, environment, None)
}

#[allow(dead_code)]
pub fn evaluate_forward_agent_with_registry(
    requested: bool,
    target: ForwardAgentTarget,
    environment: &str,
    registry: Option<&crate::env_labels::Registry>,
) -> ForwardAgentDecision {
    if !requested {
        return ForwardAgentDecision::Disabled;
    }
    match target {
        ForwardAgentTarget::JumpHost => {
            return ForwardAgentDecision::Forbidden("ForwardAgent is forbidden on jump hosts");
        }
        ForwardAgentTarget::Sftp => {
            return ForwardAgentDecision::Forbidden("ForwardAgent is forbidden on SFTP channels");
        }
        ForwardAgentTarget::Metrics => {
            return ForwardAgentDecision::Forbidden(
                "ForwardAgent is forbidden on metrics channels",
            );
        }
        ForwardAgentTarget::EndHostShell => {}
    }
    let env_lower = environment.trim().to_ascii_lowercase();
    if crate::env_labels::is_prod_environment(environment, registry)
        || env_lower.contains("prod")
    {
        ForwardAgentDecision::RequiresProdConfirmation
    } else {
        ForwardAgentDecision::Allowed
    }
}

#[allow(dead_code)]
pub fn forward_agent_openssh_args(
    decision: ForwardAgentDecision,
    prod_confirmed: bool,
) -> &'static [&'static str] {
    match decision {
        ForwardAgentDecision::Allowed => &["-A"],
        ForwardAgentDecision::RequiresProdConfirmation if prod_confirmed => &["-A"],
        _ => &["-o", "ForwardAgent=no"],
    }
}

fn expand_agent_path(raw: &str, home: Option<&Path>) -> PathBuf {
    let trimmed = raw.trim().trim_matches('"');
    if let Some(home_dir) = home {
        if trimmed == "~" {
            return home_dir.to_path_buf();
        }
        if let Some(rest) = trimmed
            .strip_prefix("~/")
            .or_else(|| trimmed.strip_prefix("~\\"))
        {
            return home_dir.join(rest);
        }
    }
    PathBuf::from(trimmed)
}

fn is_windows_pipe_path(path: &Path) -> bool {
    let s = path.to_string_lossy();
    s.starts_with(r"\\.\pipe\") || s.starts_with("//./pipe/")
}

pub fn discover_agent_sockets_in(
    home: Option<&Path>,
    xdg_runtime_dir: Option<&Path>,
    env_auth_sock: Option<&str>,
    identity_agent: Option<&str>,
    windows_pipe_present: bool,
) -> Vec<DiscoveredAgent> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut push_unique = |provider: AgentProvider, endpoint: PathBuf| {
        if seen.insert(endpoint.clone()) {
            out.push(DiscoveredAgent { provider, endpoint });
        }
    };

    if let Some(raw_agent) = identity_agent.map(str::trim).filter(|s| !s.is_empty()) {
        if raw_agent.eq_ignore_ascii_case("none") {
            return out;
        }
        if raw_agent.eq_ignore_ascii_case("SSH_AUTH_SOCK") {
            if let Some(sock) = env_auth_sock.map(str::trim).filter(|s| !s.is_empty()) {
                push_unique(AgentProvider::Environment, PathBuf::from(sock));
            }
            return out;
        }
        push_unique(AgentProvider::Explicit, expand_agent_path(raw_agent, home));
        return out;
    }

    if let Some(sock) = env_auth_sock.map(str::trim).filter(|s| !s.is_empty()) {
        let path = PathBuf::from(sock);
        if is_windows_pipe_path(&path) || path.exists() {
            push_unique(AgentProvider::Environment, path);
        }
    }

    if let Some(home_dir) = home {
        let candidates = [
            (
                AgentProvider::OnePassword,
                home_dir.join(".1password").join("agent.sock"),
            ),
            (
                AgentProvider::OnePassword,
                home_dir
                    .join("Library")
                    .join("Group Containers")
                    .join("2BUA8C4S2C.com.1password")
                    .join("t")
                    .join("agent.sock"),
            ),
            (
                AgentProvider::BitwardenNative,
                home_dir.join(".bitwarden-ssh-agent.sock"),
            ),
            (
                AgentProvider::BitwardenFlatpak,
                home_dir
                    .join(".var")
                    .join("app")
                    .join("com.bitwarden.desktop")
                    .join("data")
                    .join(".bitwarden-ssh-agent.sock"),
            ),
            (
                AgentProvider::BitwardenSnap,
                home_dir
                    .join("snap")
                    .join("bitwarden")
                    .join("current")
                    .join(".bitwarden-ssh-agent.sock"),
            ),
            (
                AgentProvider::BitwardenNative,
                home_dir
                    .join("Library")
                    .join("Containers")
                    .join("com.bitwarden.desktop")
                    .join("Data")
                    .join(".bitwarden-ssh-agent.sock"),
            ),
            (
                AgentProvider::KeePassXc,
                home_dir
                    .join(".cache")
                    .join("keepassxc")
                    .join("ssh-agent.sock"),
            ),
        ];
        for (provider, path) in candidates {
            if path.exists() {
                push_unique(provider, path);
            }
        }
    }

    if let Some(runtime_dir) = xdg_runtime_dir {
        let kpxc = runtime_dir.join("kpxc-ssh-agent.sock");
        if kpxc.exists() {
            push_unique(AgentProvider::KeePassXc, kpxc);
        }
    }

    if windows_pipe_present {
        push_unique(
            AgentProvider::WindowsNamedPipe,
            PathBuf::from(r"\\.\pipe\openssh-ssh-agent"),
        );
    }

    out
}

pub fn is_live_agent_socket(path: &Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::net::UnixStream::connect(path).is_ok()
    }
    #[cfg(windows)]
    {
        if is_windows_pipe_path(path) {
            match std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(path)
            {
                Ok(_) => true,
                Err(err) => err.raw_os_error() == Some(231), // ERROR_PIPE_BUSY => server is alive
            }
        } else {
            path.exists()
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        path.exists()
    }
}

pub fn discover_agent_sockets(identity_agent: Option<&str>) -> Vec<DiscoveredAgent> {
    let home = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf());
    let xdg = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    let env_sock = std::env::var("SSH_AUTH_SOCK").ok();
    let windows_pipe = cfg!(windows);
    let mut found = discover_agent_sockets_in(
        home.as_deref(),
        xdg.as_deref(),
        env_sock.as_deref(),
        identity_agent,
        windows_pipe,
    );
    found.retain(|agent| {
        agent.provider == AgentProvider::Explicit || is_live_agent_socket(&agent.endpoint)
    });
    found
}

pub fn parse_authorized_key_line(line: &str, source_path: Option<PathBuf>) -> Option<AgentIdentity> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let mut parts = trimmed.split_whitespace();
    let key_type = parts.next()?.to_owned();
    let blob_b64 = parts.next()?;
    let wire_blob = STANDARD.decode(blob_b64).ok()?;
    if wire_blob.is_empty() {
        return None;
    }
    let comment = parts.collect::<Vec<_>>().join(" ");
    Some(AgentIdentity {
        key_type,
        wire_blob,
        comment,
        source_path,
    })
}

pub fn load_public_identities_without_decryption(configured_keys: &[PathBuf]) -> Vec<AgentIdentity> {
    let mut out = Vec::new();
    for path in configured_keys {
        let pub_path = if path.extension().is_some_and(|ext| ext == "pub") {
            path.clone()
        } else {
            let mut candidate = path.as_os_str().to_os_string();
            candidate.push(".pub");
            PathBuf::from(candidate)
        };
        if let Ok(text) = std::fs::read_to_string(&pub_path) {
            for line in text.lines() {
                if let Some(identity) = parse_authorized_key_line(line, Some(pub_path.clone())) {
                    out.push(identity);
                }
            }
        }
    }
    deduplicate_identities_by_blob(out)
}

pub fn deduplicate_identities_by_blob(identities: Vec<AgentIdentity>) -> Vec<AgentIdentity> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(identities.len());
    for identity in identities {
        if seen.insert(identity.wire_blob.clone()) {
            out.push(identity);
        }
    }
    out
}

pub fn select_identities(
    configured_keys: &[PathBuf],
    agent_identities: Vec<AgentIdentity>,
    identities_only: bool,
) -> Vec<AgentIdentity> {
    let prioritized = load_public_identities_without_decryption(configured_keys);
    if identities_only {
        if prioritized.is_empty() {
            return Vec::new();
        }
        let allowed: HashSet<Vec<u8>> = prioritized.iter().map(|i| i.wire_blob.clone()).collect();
        let mut combined = prioritized;
        combined.extend(
            agent_identities
                .into_iter()
                .filter(|item| allowed.contains(&item.wire_blob)),
        );
        return deduplicate_identities_by_blob(combined);
    }
    let mut combined = prioritized;
    combined.extend(agent_identities);
    deduplicate_identities_by_blob(combined)
}


