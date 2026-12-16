#![cfg_attr(not(test), allow(dead_code))]
use crate::{storage, terminal::Terminal, text_codec::TextEncoding};
use anyhow::{bail, Context, Result};
use eframe::egui;
use portable_pty::CommandBuilder;
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
};

#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
enum Kind {
    #[default]
    Shell,
    Wsl,
    Mosh,
    Rsh,
    Associated,
    Browser,
}
impl Kind {
    fn label(self) -> &'static str {
        match self {
            Self::Shell => crate::i18n::text("msg.ab47239fbd1b99c4"),
            Self::Wsl => "WSL",
            Self::Mosh => "Mosh",
            Self::Rsh => "RSH",
            Self::Associated => crate::i18n::text("msg.42f2da59acba78d5"),
            Self::Browser => crate::i18n::text("msg.4a3b61fd8130e4ba"),
        }
    }
}
#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
enum Shell {
    #[default]
    System,
    Powershell,
    Pwsh,
    Cmd,
    Bash,
    Zsh,
    Custom,
}
impl Shell {
    fn label(self) -> &'static str {
        match self {
            Self::System => crate::i18n::text("msg.3860f5977042bcec"),
            Self::Powershell => "Windows PowerShell",
            Self::Pwsh => "PowerShell 7",
            Self::Cmd => "Cmd",
            Self::Bash => "Bash",
            Self::Zsh => "Zsh",
            Self::Custom => crate::i18n::text("msg.3d1eaaf6543fce16"),
        }
    }
    fn program(self) -> String {
        match self {
            Self::System => {
                if cfg!(windows) {
                    "powershell.exe".into()
                } else {
                    std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".into())
                }
            }
            Self::Powershell => "powershell.exe".into(),
            Self::Pwsh => "pwsh".into(),
            Self::Cmd => "cmd.exe".into(),
            Self::Bash => "bash".into(),
            Self::Zsh => "zsh".into(),
            Self::Custom => String::new(),
        }
    }
}
#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
enum Prediction {
    #[default]
    Adaptive,
    Always,
    Never,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Profile {
    name: String,
    group: String,
    kind: Kind,
    shell: Shell,
    executable: String,
    arguments: String,
    directory: String,
    distribution: String,
    host: String,
    username: String,
    ssh_port: u16,
    udp: String,
    prediction: Prediction,
    run_in_wsl: bool,
    remote_command: String,
    target: String,
    encoding: TextEncoding,
    offer_reconnect: bool,
}
impl Default for Profile {
    fn default() -> Self {
        Self {
            name: crate::i18n::text("msg.aaed1e96af70cfe3").into(),
            group: String::new(),
            kind: Kind::Shell,
            shell: Shell::System,
            executable: String::new(),
            arguments: String::new(),
            directory: String::new(),
            distribution: String::new(),
            host: String::new(),
            username: String::new(),
            ssh_port: 22,
            udp: String::new(),
            prediction: Prediction::Adaptive,
            run_in_wsl: cfg!(windows),
            remote_command: String::new(),
            target: String::new(),
            encoding: TextEncoding::Utf8,
            offer_reconnect: true,
        }
    }
}
impl Profile {
    pub(crate) fn requires_utf8(&self) -> bool {
        self.kind == Kind::Mosh
    }

    pub(crate) fn workspace_copy(&self, encoding: TextEncoding) -> Self {
        let mut profile = self.clone();
        profile.encoding = if self.requires_utf8() {
            TextEncoding::Utf8
        } else {
            encoding
        };
        profile
    }

    pub(crate) fn reconnect_copy(&self, encoding: TextEncoding) -> Option<Self> {
        self.offer_reconnect.then(|| self.workspace_copy(encoding))
    }

    pub(crate) fn preview(&self) -> String {
        let detail = match self.kind {
            Kind::Shell => {
                if self.executable.is_empty() {
                    self.shell.label().into()
                } else {
                    self.executable.clone()
                }
            }
            Kind::Wsl => {
                if self.distribution.is_empty() {
                    crate::i18n::text("msg.d9ead8f6f560e5c4").into()
                } else {
                    self.distribution.clone()
                }
            }
            Kind::Mosh | Kind::Rsh => format!("{}@{}", self.username, self.host),
            Kind::Associated | Kind::Browser => self.target.clone(),
        };
        format!("{} · {} · {detail}", self.name, self.kind.label())
    }

    pub(crate) fn ended_label(&self) -> &'static str {
        match self.kind {
            Kind::Wsl => crate::i18n::text("msg.0d6be77996b574a8"),
            Kind::Mosh => crate::i18n::text("msg.e0408fda12d1a067"),
            Kind::Rsh => crate::i18n::text("msg.6d584b9889a29e07"),
            _ => crate::i18n::text("msg.162f0fe2a496e828"),
        }
    }
    fn validate(&self) -> Result<()> {
        if self.kind == Kind::Associated {
            if self.target.is_empty() || self.target.contains('\0') {
                bail!(crate::i18n::text("msg.e72f4432504e50cf"));
            }
            return Ok(());
        }
        if self.kind == Kind::Browser {
            crate::browser::web_url(&self.target)?;
            return Ok(());
        }
        if (self.kind == Kind::Wsl
            || (matches!(self.kind, Kind::Mosh | Kind::Rsh) && self.run_in_wsl))
            && !cfg!(windows)
        {
            bail!(crate::i18n::text("msg.f495b887b94b1f7c"));
        }
        if self.kind == Kind::Shell && self.shell == Shell::Custom && self.executable.is_empty() {
            bail!(crate::i18n::text("msg.a88e354ce123b24c"));
        }
        if matches!(self.kind, Kind::Mosh | Kind::Rsh) {
            if self.host.is_empty()
                || self.host.starts_with('-')
                || !self
                    .host
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-._:[]".contains(&b))
            {
                bail!(crate::i18n::text("msg.5d4eb178e91bfc29"));
            }
            if !self
                .username
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            {
                bail!(crate::i18n::text("msg.e739daca3b38981b"));
            }
        }
        if self.kind == Kind::Mosh {
            if self.ssh_port == 0 {
                bail!(crate::i18n::text("msg.fcaa86f14cf572d0"));
            }
            if !self.udp.is_empty() {
                let ports = self
                    .udp
                    .split(':')
                    .map(str::parse::<u16>)
                    .collect::<std::result::Result<Vec<_>, _>>()
                    .context(crate::i18n::text("msg.8ab77df72eda9452"))?;
                if ports.is_empty()
                    || ports.len() > 2
                    || ports.contains(&0)
                    || (ports.len() == 2 && ports[0] > ports[1])
                {
                    bail!(crate::i18n::text("msg.28b94d49d4e45ad6"));
                }
            }
        }
        if self.kind == Kind::Rsh
            && (self.remote_command.is_empty() || self.remote_command.contains('\0'))
        {
            bail!(crate::i18n::text("msg.7920b2681f7f0447"));
        }
        Ok(())
    }
    fn wsl_prefix(&self) -> CommandBuilder {
        let mut command = CommandBuilder::new("wsl.exe");
        if !self.distribution.is_empty() {
            command.args(["--distribution", self.distribution.as_str()]);
        }
        command
    }
    fn command(&self) -> Result<CommandBuilder> {
        self.validate()?;
        if matches!(self.kind, Kind::Mosh | Kind::Rsh) {
            crate::network_proxy::require_direct_transport(&self.host, self.kind.label())?;
        }
        let mut command = match self.kind {
            Kind::Shell => {
                let program = if self.executable.is_empty() {
                    self.shell.program()
                } else {
                    self.executable.clone()
                };
                let mut command = CommandBuilder::new(program);
                if self.arguments.is_empty() {
                    match self.shell {
                        Shell::Bash | Shell::Zsh => {
                            command.arg("-l");
                        }
                        Shell::Powershell | Shell::Pwsh => {
                            command.arg("-NoLogo");
                        }
                        _ => {}
                    }
                }
                command.args(self.arguments.lines().filter(|line| !line.is_empty()));
                command
            }
            Kind::Wsl => {
                let mut command = self.wsl_prefix();
                if !self.executable.is_empty() {
                    command.args(["--exec", self.executable.as_str()]);
                    command.args(self.arguments.lines().filter(|line| !line.is_empty()));
                }
                command
            }
            Kind::Mosh => {
                let mut command = if self.run_in_wsl {
                    let mut command = self.wsl_prefix();
                    command.args(["--exec", "env", "LC_ALL=C.UTF-8", "mosh"]);
                    command
                } else {
                    let mut command = CommandBuilder::new(if self.executable.is_empty() {
                        "mosh"
                    } else {
                        &self.executable
                    });
                    command.env("LC_ALL", "C.UTF-8");
                    command
                };
                command.arg(format!("--ssh=ssh -p {}", self.ssh_port));
                if !self.udp.is_empty() {
                    command.arg(format!("--port={}", self.udp));
                }
                command.arg(match self.prediction {
                    Prediction::Adaptive => "--predict=adaptive",
                    Prediction::Always => "--predict=always",
                    Prediction::Never => "--predict=never",
                });
                command.arg("--");
                command.arg(if self.username.is_empty() {
                    self.host.clone()
                } else {
                    format!("{}@{}", self.username, self.host)
                });
                command
            }
            Kind::Rsh => {
                let mut command = if self.run_in_wsl {
                    let mut command = self.wsl_prefix();
                    command.args(["--exec", "rsh"]);
                    command
                } else {
                    CommandBuilder::new(if self.executable.is_empty() {
                        "rsh"
                    } else {
                        &self.executable
                    })
                };
                if !self.username.is_empty() {
                    command.args(["-l", &self.username]);
                }
                command.arg(&self.host);
                command.arg(&self.remote_command);
                command
            }
            Kind::Associated => bail!(crate::i18n::text("msg.86c10e4427fb2938")),
            Kind::Browser => bail!(crate::i18n::text("msg.2ffbaa683d381e0d")),
        };
        if !self.directory.is_empty() {
            command.cwd(&self.directory);
        }
        if self.kind == Kind::Shell {
            crate::terminal::apply_local_home(&mut command, !self.directory.is_empty())?;
        }
        command.env("TERM", "xterm-256color");
        Ok(command)
    }
    pub(crate) fn terminal(&self) -> Result<Terminal> {
        let title = if self.name.trim().is_empty() {
            self.kind.label().to_owned()
        } else {
            self.name.clone()
        };
        let mut terminal = Terminal::spawn(title, self.command()?)?;
        terminal.track_launcher_profile(self.clone());
        terminal.set_encoding(if self.kind == Kind::Mosh {
            TextEncoding::Utf8
        } else {
            self.encoding
        })?;
        Ok(terminal)
    }
}

#[cfg(windows)]
fn list_wsl(stop: Arc<AtomicBool>) -> Result<Vec<String>> {
    use std::{
        io::Read,
        os::windows::process::CommandExt,
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    let mut child = Command::new("wsl.exe")
        .args(["--list", "--quiet"])
        .creation_flags(0x0800_0000)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context(crate::i18n::text("msg.ca6a37527b69fdac"))?;
    let stdout = child
        .stdout
        .take()
        .context(crate::i18n::text("msg.cf6bec413b98ba8e"))?;
    let stderr = child
        .stderr
        .take()
        .context(crate::i18n::text("msg.c18635d6f994f66f"))?;
    let (sender, output) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = stdout
            .take(256 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map(|_| bytes);
        let _ = sender.send(result);
    });
    let (sender, errors) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = stderr
            .take(64 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map(|_| bytes);
        let _ = sender.send(result);
    });
    let started = Instant::now();
    let status = loop {
        if stop.load(Ordering::Relaxed) || started.elapsed() >= Duration::from_secs(20) {
            let _ = child.kill();
            let _ = child.wait();
            bail!(crate::i18n::text("msg.dd4118cd33ea3bb9"));
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => thread::park_timeout(Duration::from_millis(30)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error.into());
            }
        }
    };
    let bytes = output.recv_timeout(Duration::from_secs(2))??;
    let errors = errors.recv_timeout(Duration::from_secs(2))??;
    if bytes.len() > 256 * 1024 || errors.len() > 64 * 1024 {
        bail!(crate::i18n::text("msg.5389d6ae59d54566"));
    }
    fn decode(bytes: &[u8]) -> Result<String> {
        if bytes.contains(&0) || bytes.starts_with(&[255, 254]) {
            if bytes.len() % 2 != 0 {
                bail!(crate::i18n::text("msg.def87de5471cb21b"));
            }
            Ok(String::from_utf16(
                &bytes
                    .chunks_exact(2)
                    .map(|b| u16::from_le_bytes([b[0], b[1]]))
                    .collect::<Vec<_>>(),
            )?
            .trim_start_matches('\u{feff}')
            .to_owned())
        } else {
            Ok(String::from_utf8(bytes.to_vec())?)
        }
    }
    if !status.success() {
        bail!(
            "WSL: {}",
            decode(if errors.is_empty() { &bytes } else { &errors })
                .unwrap_or_else(|_| crate::i18n::text("msg.1bfeb79ccdf0960f").into())
        );
    }
    Ok(decode(&bytes)?
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect())
}
#[cfg(not(windows))]
fn list_wsl(_: Arc<AtomicBool>) -> Result<Vec<String>> {
    bail!(crate::i18n::text("msg.f495b887b94b1f7c"));
}

#[derive(Default)]
enum LauncherMessage {
    #[default]
    Empty,
    Phrase(&'static str),
    External(String),
}
impl LauncherMessage {
    fn clear(&mut self) {
        *self = Self::Empty;
    }
    fn is_empty(&self) -> bool {
        matches!(self, Self::Empty) || matches!(self, Self::External(value) if value.is_empty())
    }
    fn display(&self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Phrase(key) => crate::i18n::text(key).to_owned(),
            Self::External(value) => value.clone(),
        }
    }
}

pub struct Manager {
    pub visible: bool,
    profiles: Vec<Profile>,
    selected: usize,
    draft: Profile,
    distributions: Vec<String>,
    wsl_rx: Option<mpsc::Receiver<Result<Vec<String>>>>,
    wsl_stop: Arc<AtomicBool>,
    open_rx: Option<mpsc::Receiver<Result<()>>>,
    error: LauncherMessage,
    status: LauncherMessage,
    browsers: Vec<crate::browser::Process>,
}
impl Manager {
    pub fn open_browser(&mut self, target: &str) {
        if !crate::network_proxy::credentials_ready() || self.browsers.len() >= 16 {
            self.error = LauncherMessage::Phrase(if self.browsers.len() >= 16 {
                "msg.a6b21bf938f718e2"
            } else {
                "msg.037277c3740c2126"
            });
            self.visible = true;
            return;
        }
        match crate::browser::Process::start(target) {
            Ok(browser) => {
                self.browsers.push(browser);
                self.error.clear();
                self.status = LauncherMessage::Phrase("msg.119cd9b4488dd836");
            }
            Err(error) => {
                self.error = LauncherMessage::External(format!("{error:#}"));
                self.visible = true;
            }
        }
    }

    pub fn new() -> Self {
        let (profiles, error) = match storage::load::<Vec<Profile>>("launcher-profiles.json") {
            Ok(profiles) => (profiles, String::new()),
            Err(error) => (Vec::new(), error.to_string()),
        };
        let mut manager = Self::browser_only();
        manager.profiles = profiles;
        manager.error = LauncherMessage::External(error);
        manager
    }
    pub fn browser_only() -> Self {
        Self {
            visible: false,
            profiles: Vec::new(),
            selected: 0,
            draft: Profile::default(),
            distributions: Vec::new(),
            wsl_rx: None,
            wsl_stop: Arc::new(AtomicBool::new(false)),
            open_rx: None,
            error: LauncherMessage::default(),
            status: LauncherMessage::default(),
            browsers: Vec::new(),
        }
    }
    pub fn take_error(&mut self) -> Option<String> {
        let text = self.error.display();
        if text.is_empty() {
            return None;
        }
        self.error.clear();
        Some(text)
    }

    pub fn poll(&mut self) {
        self.browsers
            .retain_mut(|browser| match browser.finished() {
                Ok(finished) => !finished,
                Err(error) => {
                    self.error = LauncherMessage::External(format!("{error:#}"));
                    false
                }
            });
        if let Some(result) = self.wsl_rx.as_ref().map(|rx| rx.try_recv()) {
            match result {
                Ok(Ok(distributions)) => {
                    self.distributions = distributions;
                    self.wsl_rx = None;
                    self.status = LauncherMessage::Phrase("msg.c5e626d730da9ff6");
                }
                Ok(Err(error)) => {
                    self.error = LauncherMessage::External(error.to_string());
                    self.wsl_rx = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.error = LauncherMessage::Phrase("msg.f6a151f9034bcb0e");
                    self.wsl_rx = None;
                }
                _ => {}
            }
        }
        if let Some(result) = self.open_rx.as_ref().map(|rx| rx.try_recv()) {
            match result {
                Ok(Ok(())) => {
                    self.status = LauncherMessage::Phrase("msg.02c66d902efbd22b");
                    self.open_rx = None;
                }
                Ok(Err(error)) => {
                    self.error = LauncherMessage::External(error.to_string());
                    self.open_rx = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.error = LauncherMessage::Phrase("msg.ac1621a799be12d1");
                    self.open_rx = None;
                }
                _ => {}
            }
        }
    }
    fn query_wsl(&mut self) {
        if self.wsl_rx.is_some() {
            return;
        }
        self.wsl_stop = Arc::new(AtomicBool::new(false));
        let stop = self.wsl_stop.clone();
        let (sender, receiver) = mpsc::channel();
        self.wsl_rx = Some(receiver);
        thread::spawn(move || {
            let _ = sender.send(list_wsl(stop));
        });
    }
    pub fn show(&mut self, ctx: &egui::Context) -> Option<Terminal> {
        if !self.visible {
            return None;
        }
        if !cfg!(windows) && matches!(self.draft.kind, Kind::Mosh | Kind::Rsh) {
            self.draft.run_in_wsl = false;
        }
        let mut open = true;
        let mut terminal = None;
        crate::ui_dialogs::Window::new("msg.9408725e4ff9452d")
            .open(&mut open)
            .default_width(720.0)
            .show(ctx, |ui| {
                egui::ComboBox::from_id_salt("launcher-profiles")
                    .selected_text(
                        self.profiles
                            .get(self.selected)
                            .map(|p| p.name.as_str())
                            .unwrap_or(crate::i18n::text("msg.4cce40991e3a9b9d")),
                    )
                    .show_ui(ui, |ui| {
                        for (index, profile) in self.profiles.iter().enumerate() {
                            if ui
                                .selectable_label(self.selected == index, &profile.name)
                                .clicked()
                            {
                                self.selected = index;
                                self.draft = profile.clone();
                            }
                        }
                    });
                ui.horizontal_wrapped(|ui| {
                    let kinds: &[Kind] = if cfg!(windows) {
                        &[
                            Kind::Shell,
                            Kind::Wsl,
                            Kind::Mosh,
                            Kind::Rsh,
                            Kind::Associated,
                            Kind::Browser,
                        ]
                    } else {
                        &[
                            Kind::Shell,
                            Kind::Mosh,
                            Kind::Rsh,
                            Kind::Associated,
                            Kind::Browser,
                        ]
                    };
                    for &kind in kinds {
                        ui.selectable_value(&mut self.draft.kind, kind, kind.label());
                    }
                });
                crate::saved_connections::metadata(ui, &mut self.draft.group, &mut self.draft.name);
                match self.draft.kind {
                    Kind::Shell => {
                        ui.horizontal_wrapped(|ui| {
                            let shells: &[Shell] = if cfg!(windows) {
                                &[
                                    Shell::System,
                                    Shell::Powershell,
                                    Shell::Pwsh,
                                    Shell::Cmd,
                                    Shell::Bash,
                                    Shell::Zsh,
                                    Shell::Custom,
                                ]
                            } else {
                                &[
                                    Shell::System,
                                    Shell::Pwsh,
                                    Shell::Bash,
                                    Shell::Zsh,
                                    Shell::Custom,
                                ]
                            };
                            for &shell in shells {
                                ui.selectable_value(&mut self.draft.shell, shell, shell.label());
                            }
                        });
                        crate::ui_widgets::pasteable_singleline_with_id(
                            ui,
                            ui.next_auto_id(),
                            egui::TextEdit::singleline(&mut self.draft.executable)
                                .hint_text(crate::i18n::text("msg.2f8becb6bb28fbf5")),
                        );
                        ui.label(crate::i18n::text("msg.0b150c45c820f575"));
                        crate::ui_widgets::pasteable_multiline(
                            ui,
                            egui::TextEdit::multiline(&mut self.draft.arguments).desired_rows(3),
                        );
                    }
                    Kind::Wsl => {
                        ui.label(crate::i18n::text("msg.ef53e8b867179001"));
                        crate::ui_widgets::pasteable_singleline_with_id(
                            ui,
                            ui.next_auto_id(),
                            egui::TextEdit::singleline(&mut self.draft.distribution),
                        );
                        self.wsl_ui(ui);
                        crate::ui_widgets::pasteable_singleline_with_id(
                            ui,
                            ui.next_auto_id(),
                            egui::TextEdit::singleline(&mut self.draft.executable)
                                .hint_text(crate::i18n::text("msg.94e5177618673b7c")),
                        );
                        crate::ui_widgets::field_label(
                            ui,
                            crate::i18n::text("msg.537cb8beca374502"),
                        );
                        crate::ui_widgets::pasteable_multiline(
                            ui,
                            egui::TextEdit::multiline(&mut self.draft.arguments).desired_rows(2),
                        );
                    }
                    Kind::Mosh | Kind::Rsh => {
                        ui.horizontal(|ui| {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.5a03382f1926059f"),
                            );
                            crate::ui_widgets::pasteable_singleline_with_id(
                                ui,
                                ui.next_auto_id(),
                                egui::TextEdit::singleline(&mut self.draft.host),
                            );
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.2a5c42af7c00743b"),
                            );
                            crate::ui_widgets::pasteable_singleline_with_id(
                                ui,
                                ui.next_auto_id(),
                                egui::TextEdit::singleline(&mut self.draft.username),
                            );
                        });
                        ui.add_enabled(
                            cfg!(windows),
                            egui::Checkbox::new(
                                &mut self.draft.run_in_wsl,
                                crate::i18n::text("msg.e2f76fc62861d552"),
                            ),
                        );
                        if self.draft.run_in_wsl {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.1c2f9e509a2a523e"),
                            );
                            crate::ui_widgets::pasteable_singleline_with_id(
                                ui,
                                ui.next_auto_id(),
                                egui::TextEdit::singleline(&mut self.draft.distribution),
                            );
                            self.wsl_ui(ui);
                        } else {
                            crate::ui_widgets::pasteable_singleline_with_id(
                                ui,
                                ui.next_auto_id(),
                                egui::TextEdit::singleline(&mut self.draft.executable)
                                    .hint_text(crate::i18n::text("msg.3f2e44d2ed6726b7")),
                            );
                        }
                        if self.draft.kind == Kind::Mosh {
                            ui.horizontal(|ui| {
                                crate::ui_widgets::field_label(
                                    ui,
                                    crate::i18n::text("msg.2c30a4e36b8493aa"),
                                );
                                ui.add(
                                    egui::DragValue::new(&mut self.draft.ssh_port).range(1..=65535),
                                );
                                crate::ui_widgets::field_label(
                                    ui,
                                    crate::i18n::text("msg.cd8386dd06871c6c"),
                                );
                                crate::ui_widgets::pasteable_singleline_with_id(
                                    ui,
                                    ui.next_auto_id(),
                                    egui::TextEdit::singleline(&mut self.draft.udp),
                                );
                            });
                            ui.horizontal(|ui| {
                                ui.label(crate::i18n::text("msg.ebd47751bebb2974"));
                                for (mode, label) in [
                                    (
                                        Prediction::Adaptive,
                                        crate::i18n::text("msg.8dca2f78313073c6"),
                                    ),
                                    (
                                        Prediction::Always,
                                        crate::i18n::text("msg.22f51c4c12bfb9e6"),
                                    ),
                                    (Prediction::Never, crate::i18n::text("msg.d2dceadce37c65a8")),
                                ] {
                                    ui.selectable_value(&mut self.draft.prediction, mode, label);
                                }
                            });
                            ui.small(crate::i18n::text("msg.b33090032be6aad9"));
                        } else {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.c89bb22e102ad335"),
                            );
                            crate::ui_widgets::pasteable_singleline_with_id(
                                ui,
                                ui.next_auto_id(),
                                egui::TextEdit::singleline(&mut self.draft.remote_command),
                            );
                            ui.small(crate::i18n::text("msg.483e4c1f6871166c"));
                        }
                    }
                    Kind::Associated => {
                        crate::ui_widgets::field_label(
                            ui,
                            crate::i18n::text("msg.42f2da59acba78d5"),
                        );
                        crate::ui_widgets::pasteable_singleline_with_id(
                            ui,
                            ui.next_auto_id(),
                            egui::TextEdit::singleline(&mut self.draft.target),
                        );
                        ui.small(crate::i18n::text("msg.c504ab1a7f41e345"));
                    }
                    Kind::Browser => {
                        crate::ui_widgets::pasteable_singleline_with_id(
                            ui,
                            ui.next_auto_id(),
                            egui::TextEdit::singleline(&mut self.draft.target)
                                .hint_text("https://")
                                .desired_width(f32::INFINITY),
                        );
                        ui.small(crate::i18n::text("msg.ba7efd00873c3688"));
                    }
                }
                if !matches!(self.draft.kind, Kind::Associated | Kind::Browser) {
                    crate::ui_widgets::pasteable_singleline_with_id(
                        ui,
                        ui.next_auto_id(),
                        egui::TextEdit::singleline(&mut self.draft.directory)
                            .hint_text(crate::i18n::text("msg.cceea69961b683a3")),
                    );
                    ui.checkbox(
                        &mut self.draft.offer_reconnect,
                        crate::i18n::text("msg.81cb635eae2f7a51"),
                    );
                    if self.draft.kind != Kind::Mosh {
                        egui::ComboBox::from_id_salt("launcher-codec")
                            .selected_text(self.draft.encoding.label())
                            .show_ui(ui, |ui| {
                                for choice in TextEncoding::ALL {
                                    ui.selectable_value(
                                        &mut self.draft.encoding,
                                        choice,
                                        choice.label(),
                                    );
                                }
                            });
                    }
                }
                crate::ui_widgets::right_actions(ui, |ui| {
                    if crate::ui_widgets::save_button(
                        ui,
                        crate::i18n::text("msg.1e62f28f434d7625"),
                        true,
                    ) {
                        if let Err(error) = self.save_named_profile() {
                            self.error = LauncherMessage::External(error.to_string());
                        }
                    }

                    if ui
                        .add_enabled(
                            self.open_rx.is_none(),
                            egui::Button::new(crate::i18n::text("msg.ea1f40824607e0d1")),
                        )
                        .clicked()
                    {
                        if let Err(error) = self.save_named_profile() {
                            self.error = LauncherMessage::External(error.to_string());
                        } else if self.draft.kind == Kind::Associated {
                            match self.draft.validate() {
                                Err(error) => {
                                    self.error = LauncherMessage::External(error.to_string())
                                }
                                Ok(()) => {
                                    let target = self.draft.target.clone();
                                    let (sender, receiver) = mpsc::channel();
                                    self.open_rx = Some(receiver);
                                    self.status = LauncherMessage::Phrase("msg.ad97b763f85fe0b6");
                                    thread::spawn(move || {
                                        let _ = sender
                                            .send(open::that(target).map_err(anyhow::Error::from));
                                    });
                                }
                            }
                        } else if self.draft.kind == Kind::Browser {
                            self.open_browser(&self.draft.target.clone());
                        } else {
                            match self.draft.terminal() {
                                Ok(tab) => {
                                    terminal = Some(tab);
                                    self.error.clear();
                                }
                                Err(error) => {
                                    self.error = LauncherMessage::External(format!("{error:#}"))
                                }
                            }
                        }
                    }
                });
                if !self.status.is_empty() {
                    ui.label(self.status.display());
                }
                crate::ui_widgets::error_notification(ui, self.error.display());
            });
        if terminal.is_some() {
            open = false;
        }
        self.visible = open;
        terminal
    }
    fn wsl_ui(&mut self, ui: &mut egui::Ui) {
        crate::ui_widgets::right_actions(ui, |ui| {
            if ui
                .add_enabled(
                    cfg!(windows) && self.wsl_rx.is_none(),
                    egui::Button::new(crate::i18n::text("msg.97936b9e988cbda4")),
                )
                .clicked()
            {
                self.query_wsl();
            }
            if self.wsl_rx.is_some() {
                ui.spinner();
                if ui
                    .button(crate::i18n::text("msg.df656427765c9540"))
                    .clicked()
                {
                    self.wsl_stop.store(true, Ordering::Relaxed);
                }
            }
        });
        for distribution in &self.distributions {
            if ui
                .selectable_label(self.draft.distribution == *distribution, distribution)
                .clicked()
            {
                self.draft.distribution = distribution.clone();
            }
        }
    }
}
impl Drop for Manager {
    fn drop(&mut self) {
        self.wsl_stop.store(true, Ordering::Relaxed);
    }
}




crate::saved_profile_manager!(
    Manager,
    Profile,
    crate::saved_connections::Kind::Launcher,
    "launcher-profiles.json",
    |p: &Profile| format!(
        "{} · {}",
        p.kind.label(),
        match p.kind {
            Kind::Mosh | Kind::Rsh => &p.host,
            Kind::Wsl => &p.distribution,
            Kind::Shell => &p.executable,
            Kind::Associated | Kind::Browser => &p.target,
        }
    ),
    |m: &mut Manager, p: Profile, index: usize| {
        m.selected = index;
        m.draft = p;
    }
);
