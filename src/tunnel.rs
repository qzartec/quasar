use crate::{session::Session, storage, terminal::Terminal};
use anyhow::{bail, Context, Result};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};
use zeroize::{Zeroize, Zeroizing};

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Direction {
    Local,
    Remote,
    Dynamic,
}

impl Direction {
    fn label(self) -> &'static str {
        match self {
            Self::Local => crate::i18n::text("msg.6bb303b8e5556f8d"),
            Self::Remote => crate::i18n::text("msg.ad00771a8e13ebc7"),
            Self::Dynamic => crate::i18n::text("msg.b9acfe6c20b5cf5f"),
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Definition {
    name: String,
    #[serde(default)]
    group: String,
    session: Session,
    direction: Direction,
    bind: String,
    port: u16,
    destination: String,
    destination_port: u16,
    #[serde(default)]
    reconnect: bool,
    #[serde(default = "default_retries")]
    reconnect_attempts: u16,
}

fn default_retries() -> u16 {
    5
}

impl Default for Definition {
    fn default() -> Self {
        Self {
            name: String::new(),
            group: String::new(),
            session: Session::default(),
            direction: Direction::Local,
            bind: "127.0.0.1".into(),
            port: 8080,
            destination: "127.0.0.1".into(),
            destination_port: 80,
            reconnect: false,
            reconnect_attempts: default_retries(),
        }
    }
}

fn address(value: &str) -> Result<String> {
    if value.is_empty()
        || value
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '[' | ']' | '/' | '\\'))
    {
        bail!(crate::i18n::text("msg.e040ebb662ec98e9"));
    }
    if value.contains(':') {
        value
            .parse::<std::net::Ipv6Addr>()
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.a222858f69183dae")))?;
        Ok(format!("[{value}]"))
    } else {
        if value.starts_with('-') {
            bail!(crate::i18n::text("msg.a76cb045b507c641"));
        }
        Ok(value.into())
    }
}

const MAX_UNIX_SOCKET_PATH_BYTES: usize = 107;

fn is_unix_socket_destination(value: &str) -> bool {
    value.starts_with('/')
}

pub(crate) fn validate_unix_socket_path(path: &str) -> Result<String> {
    if !path.starts_with('/') || path.len() < 2 || path.ends_with('/') {
        bail!("Unix domain socket path must be an absolute file path");
    }
    if path.len() > MAX_UNIX_SOCKET_PATH_BYTES {
        bail!(
            "Unix domain socket path exceeds sun_path limit of {MAX_UNIX_SOCKET_PATH_BYTES} bytes"
        );
    }
    if path.contains("..") {
        bail!("Unix domain socket path must not contain parent directory traversal");
    }
    if path
        .chars()
        .any(|c| c.is_control() || c.is_whitespace() || c == '\0')
    {
        bail!("Unix domain socket path must not contain control characters or whitespace");
    }
    Ok(path.to_owned())
}

impl Definition {
    fn command(&self) -> Result<portable_pty::CommandBuilder> {
        let unix_socket =
            self.direction == Direction::Local && is_unix_socket_destination(&self.destination);
        if self.port == 0
            || (self.direction != Direction::Dynamic && !unix_socket && self.destination_port == 0)
        {
            bail!(crate::i18n::text("msg.4b619fa83c913464"));
        }
        let listen = format!("{}:{}", address(&self.bind)?, self.port);
        let flag = match self.direction {
            Direction::Local => "-L",
            Direction::Remote => "-R",
            Direction::Dynamic => "-D",
        };
        let specification = if self.direction == Direction::Dynamic {
            listen
        } else if unix_socket {
            let socket_path = validate_unix_socket_path(&self.destination)?;
            format!("{listen}:{socket_path}")
        } else {
            format!(
                "{listen}:{}:{}",
                address(&self.destination)?,
                self.destination_port
            )
        };
        let interval = if self.session.keepalive_seconds == 0 {
            15
        } else {
            self.session.keepalive_seconds
        };
        self.session.command_with(&[
            "-N".into(),
            "-T".into(),
            "-o".into(),
            "ExitOnForwardFailure=yes".into(),
            "-o".into(),
            format!("ServerAliveInterval={interval}"),
            "-o".into(),
            "ServerAliveCountMax=3".into(),
            flag.into(),
            specification,
        ])
    }
}

const STABLE_TUNNEL_UPTIME: Duration = Duration::from_secs(60);

struct Entry {
    definition: Definition,
    process: Option<Terminal>,
    reply: Zeroizing<String>,
    desired: bool,
    retries: u16,
    started_at: Option<Instant>,
    reconnect_due: Option<Instant>,
    previous_log: String,
    last_error: String,
}

impl Entry {
    fn new(definition: Definition) -> Self {
        Self {
            definition,
            process: None,
            reply: Zeroizing::new(String::new()),
            desired: false,
            retries: 0,
            started_at: None,
            reconnect_due: None,
            previous_log: String::new(),
            last_error: String::new(),
        }
    }

    fn stop(&mut self) {
        self.desired = false;
        self.reconnect_due = None;
        self.retries = 0;
        self.started_at = None;
        self.archive_process();
        self.reply.zeroize();
    }

    fn reset_retries_if_stable(&mut self, now: Instant) {
        if self
            .started_at
            .is_some_and(|started| now.saturating_duration_since(started) >= STABLE_TUNNEL_UPTIME)
        {
            self.retries = 0;
            self.started_at = None;
        }
    }

    fn archive_process(&mut self) {
        if let Some(previous) = self.process.take() {
            self.previous_log
                .push_str(&previous.parser.screen().contents());
            self.previous_log
                .push_str(crate::i18n::text("msg.86400623d34a9a02"));
        }
        let retained: String = self.previous_log.chars().rev().take(16_384).collect();
        self.previous_log = retained.chars().rev().collect();
    }

    fn schedule_retry(&mut self) {
        if !self.desired || self.reconnect_due.is_some() {
            return;
        }
        if !self.definition.reconnect
            || self.retries >= self.definition.reconnect_attempts.clamp(1, 100)
        {
            self.desired = false;
            return;
        }
        let seconds = (1u64 << self.retries.min(5)).min(30);
        self.reconnect_due = Some(Instant::now() + Duration::from_secs(seconds));
    }

    fn launch(&mut self, agent_socket: Option<&std::path::Path>) -> Result<()> {
        self.reconnect_due = None;
        self.reply.zeroize();
        self.archive_process();
        let result = self.definition.command().and_then(|mut command| {
            if let Some(socket) = agent_socket {
                command.env("SSH_AUTH_SOCK", socket);
            }
            Terminal::spawn(self.definition.name.clone(), command)
        });
        match result {
            Ok(process) => {
                self.process = Some(process);
                self.started_at = Some(Instant::now());
                self.last_error.clear();
                Ok(())
            }
            Err(error) => {
                self.started_at = None;
                self.last_error = format!("{error:#}");
                self.schedule_retry();
                Err(error)
            }
        }
    }
}

fn save_definitions(entries: &[Entry], replacement: &[Definition]) -> Result<()> {
    let path = storage::path("tunnels.lock")?;
    std::fs::create_dir_all(
        path.parent()
            .context(crate::i18n::text("msg.5517d97b6495cfd9"))?,
    )?;
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    storage::lock_exclusive_with_timeout(&lock, Duration::from_secs(2))
        .context(crate::i18n::text("msg.8cb241044a26703c"))?;
    let saved: Vec<Definition> = storage::load("tunnels.json")?;
    if !saved
        .iter()
        .eq(entries.iter().map(|entry| &entry.definition))
    {
        bail!(crate::i18n::text("msg.b4a5f2d2c1dd3322"));
    }
    storage::save("tunnels.json", replacement)
}

pub struct Manager {
    pub visible: bool,
    entries: Vec<Entry>,
    draft: Definition,
    editing: Option<usize>,
    selected: usize,
    error: String,
}

impl Manager {
    pub fn new() -> Self {
        let (definitions, error) = match storage::load::<Vec<Definition>>("tunnels.json") {
            Ok(items) => (items, String::new()),
            Err(e) => (Vec::new(), e.to_string()),
        };
        Self {
            visible: false,
            entries: definitions.into_iter().map(Entry::new).collect(),
            draft: Definition::default(),
            editing: None,
            selected: 0,
            error,
        }
    }

    fn start(&mut self, index: usize, agent_socket: Option<&std::path::Path>) {
        let entry = &mut self.entries[index];
        if entry.process.as_ref().is_some_and(|p| !p.ended) {
            return;
        }
        entry.desired = true;
        entry.retries = 0;
        if let Err(error) = entry.launch(agent_socket) {
            self.error = format!("{error:#}");
        }
    }

    pub fn poll(&mut self, agent_socket: Option<&std::path::Path>) {
        for entry in &mut self.entries {
            if let Some(process) = &mut entry.process {
                process.poll();
                if !process.error.is_empty() {
                    entry.last_error = std::mem::take(&mut process.error);
                    self.error = entry.last_error.clone();
                }
            }
            let now = Instant::now();
            if entry.process.as_ref().is_some_and(|process| !process.ended) {
                entry.reset_retries_if_stable(now);
            }
            if entry.process.as_ref().is_some_and(|process| process.ended) {
                entry.reset_retries_if_stable(now);
                entry.schedule_retry();
            }
            if entry.desired && entry.reconnect_due.is_some_and(|due| now >= due) {
                entry.retries += 1;
                if let Err(error) = entry.launch(agent_socket) {
                    self.error = format!("{error:#}");
                }
            }
        }
    }

    pub fn next_reconnect_delay(&self, now: Instant) -> Option<Duration> {
        self.entries
            .iter()
            .filter(|entry| entry.desired)
            .filter_map(|entry| entry.reconnect_due)
            .map(|due| due.saturating_duration_since(now))
            .min()
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        sessions: &[Session],
        agent_socket: Option<&std::path::Path>,
    ) {
        if let Some(delay) = self.next_reconnect_delay(Instant::now()) {
            ctx.request_repaint_after(delay.min(Duration::from_secs(1)));
        }
        if !self.visible {
            return;
        }
        let mut open = true;
        crate::ui_dialogs::Window::new("msg.234f173aaf851294")
            .independent(true)
            .open(&mut open)
            .default_width(740.0)
            .show(ctx, |ui| {
                crate::ui_widgets::right_actions(ui, |ui| {
                    if ui
                        .add_enabled(
                            self.entries
                                .iter()
                                .any(|entry| entry.process.as_ref().is_none_or(|p| p.ended)),
                            egui::Button::new(crate::i18n::text("msg.dde213af4c21e95d")),
                        )
                        .clicked()
                    {
                        for i in 0..self.entries.len() {
                            self.start(i, agent_socket);
                        }
                    }
                    if ui
                        .add_enabled(
                            self.entries.iter().any(|entry| {
                                entry.desired || entry.process.as_ref().is_some_and(|p| !p.ended)
                            }),
                            egui::Button::new(crate::i18n::text("msg.38c95445a45bf5be")),
                        )
                        .clicked()
                    {
                        for entry in &mut self.entries {
                            entry.stop();
                        }
                    }
                });
                let mut start = None;
                let mut remove = None;
                let mut edit = None;
                for (i, entry) in self.entries.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        if ui
                            .selectable_label(i == self.selected, &entry.definition.name)
                            .clicked()
                        {
                            self.selected = i;
                        }
                        ui.label(entry.definition.direction.label());
                        let running = entry.process.as_ref().is_some_and(|p| !p.ended);
                        if let Some(due) = entry.reconnect_due {
                            ui.label(crate::tr_format!(
                                "msg.2789eae4afa7ce38",
                                entry.retries + 1,
                                entry.definition.reconnect_attempts.clamp(1, 100),
                                due.saturating_duration_since(Instant::now()).as_secs() + 1
                            ));
                        } else if running {
                            ui.label(crate::i18n::text("msg.91e4b12802baf08e"));
                        } else if entry.definition.reconnect
                            && entry.retries >= entry.definition.reconnect_attempts.clamp(1, 100)
                        {
                            ui.label(crate::i18n::text("msg.ad1bcb27247a6ea1"));
                        } else {
                            ui.label(crate::i18n::text("msg.39e74d43c11a72f1"));
                        }
                        if ui
                            .add_enabled(
                                !running,
                                egui::Button::new(crate::i18n::text("msg.099ae62f99444869")),
                            )
                            .clicked()
                        {
                            start = Some(i);
                        }
                        if ui
                            .add_enabled(
                                running || entry.desired,
                                egui::Button::new(crate::i18n::text("msg.44e56520e6c71027")),
                            )
                            .clicked()
                        {
                            entry.stop();
                        }
                        if ui
                            .add_enabled(
                                !running && !entry.desired,
                                egui::Button::new(crate::i18n::text("msg.b8b151d4174391f0")),
                            )
                            .clicked()
                        {
                            edit = Some(i);
                        }
                        if ui
                            .small_button(crate::i18n::text("msg.be99b13612015a48"))
                            .clicked()
                        {
                            remove = Some(i);
                        }
                    });
                }
                if let Some(i) = start {
                    self.start(i, agent_socket);
                }
                if let Some(i) = edit {
                    self.selected = i;
                    self.editing = Some(i);
                    self.draft = self.entries[i].definition.clone();
                    self.error.clear();
                }
                if let Some(i) = remove {
                    let definitions: Vec<_> = self
                        .entries
                        .iter()
                        .enumerate()
                        .filter(|(n, _)| *n != i)
                        .map(|(_, e)| e.definition.clone())
                        .collect();
                    match save_definitions(&self.entries, &definitions) {
                        Ok(()) => {
                            self.entries.remove(i);
                            if self.selected > i {
                                self.selected -= 1;
                            }
                            self.selected = self.selected.min(self.entries.len().saturating_sub(1));
                            if self.editing == Some(i) {
                                self.editing = None;
                                self.draft = Definition::default();
                            } else if let Some(index) = &mut self.editing {
                                if *index > i {
                                    *index -= 1;
                                }
                            }
                            self.error.clear();
                        }
                        Err(e) => self.error = e.to_string(),
                    }
                }
                if let Some(entry) = self.entries.get_mut(self.selected) {
                    crate::ui_widgets::error_notification(ui, &entry.last_error);
                    if !entry.previous_log.is_empty() {
                        egui::CollapsingHeader::new(crate::i18n::text("msg.7d3dd14232c4c790"))
                            .show(ui, |ui| {
                                egui::ScrollArea::vertical()
                                    .max_height(120.0)
                                    .show(ui, |ui| {
                                        ui.monospace(&entry.previous_log);
                                    });
                            });
                    }
                    if let Some(process) = &mut entry.process {
                        ui.separator();
                        ui.label(crate::i18n::text("msg.c4026e8847fdebe8"));
                        egui::ScrollArea::vertical()
                            .max_height(160.0)
                            .stick_to_bottom(true)
                            .show(ui, |ui| {
                                ui.monospace(process.parser.screen().contents());
                            });
                        ui.horizontal(|ui| {
                            let reply_size = egui::vec2(
                                ui.spacing().text_edit_width,
                                ui.spacing().interact_size.y,
                            );
                            let response = crate::ui_widgets::secret_text_edit_enabled(
                                ui,
                                true,
                                ui.make_persistent_id(("tunnel-reply", &entry.definition.name)),
                                Some(reply_size),
                                &mut *entry.reply,
                            );
                            let submit = ui
                                .add_enabled(
                                    !process.ended,
                                    egui::Button::new(crate::i18n::text("msg.ceb68a9287da00d8")),
                                )
                                .clicked()
                                || (response.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                            if submit && !process.ended {
                                let bytes = take_reply_payload(&mut entry.reply);
                                if let Err(e) = process.write(&bytes) {
                                    self.error = e.to_string();
                                }
                            }
                        });
                        ui.small(crate::i18n::text("msg.e674e85d68901305"));
                    }
                }
                ui.separator();
                let editor_title = if self.editing.is_some() {
                    crate::i18n::text("msg.089c13de0e6c11c1")
                } else {
                    crate::i18n::text("msg.9dcfd79db70ac820")
                };
                egui::CollapsingHeader::new(editor_title)
                    .id_salt("tunnel-editor")
                    .open(self.editing.map(|_| true))
                    .show(ui, |ui| {
                        egui::ComboBox::from_label(crate::i18n::text("msg.2dab168590922ff5"))
                            .selected_text(&self.draft.session.name)
                            .show_ui(ui, |ui| {
                                for profile in sessions {
                                    if ui.selectable_label(false, &profile.name).clicked() {
                                        self.draft.session = profile.clone();
                                    }
                                }
                            });
                        if self.draft.session.terminal_proxy {
                            ui.small(crate::i18n::text("msg.d5c8ae5fb5b829a0"));
                        }
                        egui::Grid::new("tunnel-draft").show(ui, |ui| {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.907efbd4ce48253b"),
                            );
                            crate::ui_widgets::pasteable_singleline_with_id(
                                ui,
                                ui.next_auto_id(),
                                egui::TextEdit::singleline(&mut self.draft.group),
                            );
                            ui.end_row();
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.1da7e9372e2f45a2"),
                            );
                            crate::ui_widgets::pasteable_singleline_with_id(
                                ui,
                                ui.next_auto_id(),
                                egui::TextEdit::singleline(&mut self.draft.name),
                            );
                            ui.end_row();
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.d4a6795c199fb461"),
                            );
                            ui.horizontal(|ui| {
                                for kind in
                                    [Direction::Local, Direction::Remote, Direction::Dynamic]
                                {
                                    ui.selectable_value(
                                        &mut self.draft.direction,
                                        kind,
                                        kind.label(),
                                    );
                                }
                            });
                            ui.end_row();
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.ca93b3d954873fe7"),
                            );
                            crate::ui_widgets::pasteable_singleline_with_id(
                                ui,
                                ui.next_auto_id(),
                                egui::TextEdit::singleline(&mut self.draft.bind),
                            );
                            ui.end_row();
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.83a03b679e8a3d5d"),
                            );
                            ui.add(egui::DragValue::new(&mut self.draft.port).range(1..=65535));
                            ui.end_row();
                            if self.draft.direction != Direction::Dynamic {
                                crate::ui_widgets::field_label(
                                    ui,
                                    crate::i18n::text("msg.1e23da26a79db29b"),
                                );
                                crate::ui_widgets::pasteable_singleline_with_id(
                                    ui,
                                    ui.next_auto_id(),
                                    egui::TextEdit::singleline(&mut self.draft.destination),
                                );
                                ui.end_row();
                                if !(self.draft.direction == Direction::Local
                                    && is_unix_socket_destination(&self.draft.destination))
                                {
                                    crate::ui_widgets::field_label(
                                        ui,
                                        crate::i18n::text("msg.2fbd0c9eee35a03d"),
                                    );
                                    ui.add(
                                        egui::DragValue::new(&mut self.draft.destination_port)
                                            .range(1..=65535),
                                    );
                                    ui.end_row();
                                }
                            }
                        });
                        if self.draft.direction == Direction::Remote {
                            ui.small(crate::i18n::text("msg.5d0ebc43d5d159f9"));
                        }
                        ui.checkbox(
                            &mut self.draft.reconnect,
                            crate::i18n::text("msg.54ea0e6bfa6b3c46"),
                        );
                        if self.draft.reconnect {
                            ui.horizontal(|ui| {
                                crate::ui_widgets::field_label(
                                    ui,
                                    crate::i18n::text("msg.78de4f98d37eb85a"),
                                );
                                ui.add(
                                    egui::DragValue::new(&mut self.draft.reconnect_attempts)
                                        .range(1..=100),
                                );
                            });
                            ui.small(crate::i18n::text("msg.2c08f2e50e2733b7"));
                        }
                        crate::ui_widgets::dialog_actions(ui, |ui| {
                            if self.editing.is_some()
                                && ui
                                    .button(crate::i18n::text("msg.9471b91e84bf81f9"))
                                    .clicked()
                            {
                                self.editing = None;
                                self.draft = Definition::default();
                                self.error.clear();
                            }
                            if crate::ui_widgets::save_button(
                                ui,
                                crate::i18n::text("msg.56adc1bf982d9c12"),
                                true,
                            ) {
                                if let Err(error) = self.save_draft() {
                                    self.error = format!("{error:#}");
                                }
                            }
                        });
                    });
                crate::ui_widgets::error_notification(ui, &self.error);
            });
        self.visible = open;
    }

    fn save_draft(&mut self) -> Result<()> {
        if let Some(index) = self.editing {
            if self.entries[index].desired
                || self.entries[index]
                    .process
                    .as_ref()
                    .is_some_and(|process| !process.ended)
            {
                bail!(crate::i18n::text("msg.57632eccac87848a"));
            }
        }
        self.draft.command()?;
        let mut definition = self.draft.clone();
        if definition.name.trim().is_empty() {
            definition.name = format!("{} :{}", definition.direction.label(), definition.port);
        }
        let index = self.editing.unwrap_or(self.entries.len());
        let mut definitions: Vec<_> = self
            .entries
            .iter()
            .map(|entry| entry.definition.clone())
            .collect();
        if index == definitions.len() {
            definitions.push(definition.clone());
        } else {
            definitions[index] = definition.clone();
        }
        save_definitions(&self.entries, &definitions)?;
        let entry = Entry::new(definition);
        if index == self.entries.len() {
            self.entries.push(entry);
        } else {
            self.entries[index] = entry;
        }
        self.selected = index;
        self.editing = None;
        self.draft = Definition::default();
        self.error.clear();
        Ok(())
    }
}





fn take_reply_payload(reply: &mut Zeroizing<String>) -> Zeroizing<Vec<u8>> {
    let mut bytes = Zeroizing::new(Vec::with_capacity(reply.len() + 1));
    bytes.extend_from_slice(reply.as_bytes());
    bytes.push(13);
    reply.zeroize();
    bytes
}




