use eframe::egui;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::mpsc;

const FILE: &str = "connection-error-log.json";
const LIMIT: usize = 512;

#[derive(Clone, Copy, Debug, Hash, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) enum Protocol {
    Ssh,
    Rdp,
    Vnc,
    Ftp,
    Sftp,
    Smb,
    Nfs,
    S3,
}

impl Protocol {
    const ALL: [Self; 8] = [
        Self::Ssh,
        Self::Rdp,
        Self::Vnc,
        Self::Ftp,
        Self::Sftp,
        Self::Smb,
        Self::Nfs,
        Self::S3,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Ssh => "SSH",
            Self::Rdp => "RDP",
            Self::Vnc => "VNC",
            Self::Ftp => "FTP/FTPS",
            Self::Sftp => "SFTP",
            Self::Smb => "SMB",
            Self::Nfs => "NFS",
            Self::S3 => "S3",
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    id: u64,
    at: i64,
    protocol: Protocol,
    profile: String,
    endpoint: String,
    details: String,
}

impl Entry {
    fn new(protocol: Protocol, profile: &str, endpoint: &str, details: &str) -> Self {
        let scrub = |text: &str, limit| {
            crate::ai_security::redact_text(text)
                .chars()
                .take(limit)
                .collect::<String>()
        };
        Self {
            id: 0,
            at: chrono::Utc::now().timestamp_millis(),
            protocol,
            profile: scrub(profile, 256),
            endpoint: scrub(endpoint, 256),
            details: scrub(details, 4096),
        }
    }

    fn matches(&self, protocol: Option<Protocol>, from: i64, search: &str) -> bool {
        self.at >= from
            && protocol.is_none_or(|protocol| protocol == self.protocol)
            && (search.is_empty()
                || [
                    self.profile.as_str(),
                    &self.endpoint,
                    &self.details,
                    self.protocol.label(),
                ]
                .iter()
                .any(|text| text.to_lowercase().contains(search)))
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct History {
    next: u64,
    entries: VecDeque<Entry>,
    #[serde(default)]
    active_rdp: HashMap<u32, Vec<Entry>>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    rdp_instances: HashMap<u32, u64>,
}

#[derive(PartialEq, Eq)]
pub(crate) struct RdpCheckpoint {
    pub profile: String,
    pub endpoint: String,
    pub details: String,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Period {
    #[default]
    All,
    Hour,
    Day,
    Week,
}

impl Period {
    const ALL: [Self; 4] = [Self::All, Self::Hour, Self::Day, Self::Week];

    fn label(self) -> &'static str {
        crate::i18n::text(match self {
            Self::All => "msg.4d61f975636864f1",
            Self::Hour => "msg.0c3c068b288d1549",
            Self::Day => "msg.c92caa909ec794f8",
            Self::Week => "msg.8dde234eeef23df5",
        })
    }

    fn from(self, now: i64) -> i64 {
        match self {
            Self::All => i64::MIN,
            Self::Hour => now.saturating_sub(3600_000),
            Self::Day => now.saturating_sub(24 * 3600_000),
            Self::Week => now.saturating_sub(7 * 24 * 3600_000),
        }
    }
}

enum Change {
    Refresh,
    Push(Entry),
    Clear { from: i64, through: i64 },
    ActiveRdp(Vec<Entry>),
    ExitRdp,
}

impl History {
    fn append(&mut self, entry: Entry) {
        self.next = self.next.saturating_add(1);
        self.entries.push_back(Entry {
            id: self.next,
            ..entry
        });
        while self.entries.len() > LIMIT {
            self.entries.pop_front();
        }
    }

    fn recover_rdp(&mut self, stopped: impl Fn(u32) -> bool) -> bool {
        let previous: Vec<_> = self
            .active_rdp
            .keys()
            .copied()
            .filter(|pid| {
                stopped(*pid)
                    || self.rdp_instances.get(pid).is_some_and(|&previous| {
                        process_instance(*pid).is_some_and(|current| previous != current)
                    })
            })
            .collect();
        for pid in &previous {
            self.rdp_instances.remove(pid);
            if let Some(entries) = self.active_rdp.remove(pid) {
                for mut entry in entries {
                    entry.details = format!(
                        "{}\n{}",
                        crate::i18n::text("msg.8118449421281559"),
                        entry.details
                    );
                    self.append(entry);
                }
            }
        }
        !previous.is_empty()
    }

    fn apply(&mut self, changes: &[Change]) {
        for change in changes {
            match change {
                Change::Refresh => {}
                Change::Push(entry) => self.append(entry.clone()),
                Change::ActiveRdp(entries) if !entries.is_empty() => {
                    let pid = std::process::id();
                    self.active_rdp.insert(pid, entries.clone());
                    if let Some(instance) = process_instance(pid) {
                        self.rdp_instances.insert(pid, instance);
                    }
                }
                Change::ActiveRdp(_) | Change::ExitRdp => {
                    self.active_rdp.remove(&std::process::id());
                    self.rdp_instances.remove(&std::process::id());
                }
                Change::Clear { from, through } => {
                    self.entries
                        .retain(|entry| entry.at < *from || entry.at > *through);
                }
            }
        }
    }
}

#[cfg(windows)]
fn stopped_process(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_INVALID_PARAMETER, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
    };
    unsafe {
        let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if handle.is_null() {
            return GetLastError() == ERROR_INVALID_PARAMETER;
        }
        let exited = WaitForSingleObject(handle, 0) == WAIT_OBJECT_0;
        CloseHandle(handle);
        exited
    }
}

#[cfg(windows)]
fn process_instance(pid: u32) -> Option<u64> {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut creation = std::mem::zeroed::<FILETIME>();
        let mut exit = std::mem::zeroed::<FILETIME>();
        let mut kernel = std::mem::zeroed::<FILETIME>();
        let mut user = std::mem::zeroed::<FILETIME>();
        let result = GetProcessTimes(process, &mut creation, &mut exit, &mut kernel, &mut user);
        CloseHandle(process);
        (result != 0).then(|| {
            (u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime)
        })
    }
}

#[cfg(target_os = "linux")]
fn process_instance(pid: u32) -> Option<u64> {
    let stat = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
    let name_end = stat.iter().rposition(|&byte| byte == b')')?;
    let start_time = stat[name_end + 1..].split(|byte| byte.is_ascii_whitespace())
        .filter(|field| !field.is_empty()).nth(19)?;
    std::str::from_utf8(start_time).ok()?.parse().ok()
}

#[cfg(not(any(windows, target_os = "linux")))]
fn process_instance(_: u32) -> Option<u64> {
    None
}

#[cfg(unix)]
fn stopped_process(pid: u32) -> bool {
    i32::try_from(pid).is_ok_and(|pid| {
        pid > 0 && unsafe { libc::kill(pid, 0) } == -1
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
    })
}

#[cfg(not(any(windows, unix)))]
fn stopped_process(_: u32) -> bool {
    false
}

fn stored(changes: &[Change]) -> anyhow::Result<History> {
    for _ in 0..8 {
        let (mut snapshot, loaded) = crate::storage::JsonSnapshot::load::<History>(FILE);
        let mut history = loaded?;
        let recovered = changes
            .iter()
            .any(|change| matches!(change, Change::Refresh))
            && history.recover_rdp(stopped_process);
        history.apply(changes);
        if !recovered
            && changes
                .iter()
                .all(|change| matches!(change, Change::Refresh))
        {
            return Ok(history);
        }
        match snapshot.save(FILE, &history) {
            Ok(()) => return Ok(history),
            Err(error) => {
                if !snapshot.is_blocked()
                    && !error.downcast_ref::<std::io::Error>().is_some_and(|e| {
                        e.kind() == std::io::ErrorKind::WouldBlock || e.raw_os_error() == Some(33)
                    })
                {
                    return Err(error);
                }
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
        }
    }
    anyhow::bail!("connection error log is busy")
}

pub(crate) struct Journal {
    pub visible: bool,
    observed: HashMap<(Protocol, u64), (u64, u64)>,
    frame: u64,
    history: History,
    send: Option<mpsc::SyncSender<Change>>,
    exit: mpsc::Sender<mpsc::Sender<bool>>,
    replies: mpsc::Receiver<(History, bool)>,
    disk_error: bool,
    search: String,
    protocol: Option<Protocol>,
    filter: Period,
    clear: Period,
    confirm: bool,
    selected: Option<u64>,
    was_visible: bool,
    last_rdp: Vec<RdpCheckpoint>,
}

impl Journal {
    pub(crate) fn entry_count(&self) -> usize {
        self.history.entries.len()
    }

    pub(crate) fn new(ctx: &egui::Context) -> Self {
        let (send, queue) = mpsc::sync_channel(128);
        let (reply, replies) = mpsc::channel();
        let (exit, exit_request) = mpsc::channel::<mpsc::Sender<bool>>();
        let repaint = ctx.clone();
        let worker = std::thread::Builder::new()
            .name("connection-error-log".into())
            .spawn(move || {
                let mut memory = History::default();
                let mut pending = Vec::new();
                while let Ok(first) = queue.recv() {
                    let mut changes = std::mem::take(&mut pending);
                    let waiting = changes.len();
                    changes.push(first);
                    changes.extend(queue.try_iter());
                    let failed = match stored(&changes) {
                        Ok(history) => {
                            memory = history;
                            false
                        }
                        Err(_) => {
                            changes[waiting..]
                                .iter()
                                .filter_map(|change| match change {
                                    Change::Push(entry) => Some(Change::Push(entry.clone())),
                                    _ => None,
                                })
                                .for_each(|change| memory.apply(&[change]));
                            let checkpoint = changes
                                .iter()
                                .rposition(|change| matches!(change, Change::ActiveRdp(_)));
                            let mut index = 0;
                            changes.retain(|change| {
                                let keep =
                                    matches!(change, Change::Push(_)) || checkpoint == Some(index);
                                index += 1;
                                keep
                            });
                            let keep = changes.len().saturating_sub(LIMIT);
                            pending = changes.split_off(keep);
                            true
                        }
                    };
                    if reply.send((memory.clone(), failed)).is_err() {
                        break;
                    }
                    repaint.request_repaint();
                }
                if let Ok(ack) = exit_request.try_recv() {
                    pending.push(Change::ExitRdp);
                    let _ = ack.send(stored(&pending).is_ok());
                }
            });
        let mut journal = Self {
            visible: false,
            observed: HashMap::new(),
            frame: 0,
            history: History::default(),
            send: Some(send),
            exit,
            replies,
            disk_error: worker.is_err(),
            search: String::new(),
            protocol: None,
            filter: Period::All,
            clear: Period::All,
            confirm: false,
            selected: None,
            was_visible: false,
            last_rdp: Vec::new(),
        };
        journal.submit(Change::Refresh);
        journal
    }

    fn submit(&mut self, change: Change) {
        if self.send.as_ref().is_none_or(|send| send.try_send(change).is_err()) {
            self.disk_error = true;
        }
    }

    pub(crate) fn checkpoint_rdp(&mut self, checkpoints: Vec<RdpCheckpoint>) {
        if checkpoints == self.last_rdp {
            return;
        }
        let entries = checkpoints
            .iter()
            .map(|item| Entry::new(Protocol::Rdp, &item.profile, &item.endpoint, &item.details))
            .collect();
        if self.send.as_ref().is_some_and(|send| send.try_send(Change::ActiveRdp(entries)).is_ok()) {
            self.last_rdp = checkpoints;
        } else {
            self.disk_error = true;
        }
    }

    pub(crate) fn finish_rdp(&mut self) -> bool {
        let (ack, reply) = mpsc::channel();
        let requested = self.exit.send(ack).is_ok();
        self.send.take();
        requested && reply.recv_timeout(std::time::Duration::from_secs(3)) == Ok(true)
    }

    pub(crate) fn observe(
        &mut self,
        protocol: Protocol,
        id: u64,
        profile: &str,
        endpoint: &str,
        details: &str,
    ) {
        self.observe_details(protocol, id, profile, endpoint, details, false);
    }

    pub(crate) fn observe_details(
        &mut self,
        protocol: Protocol,
        id: u64,
        profile: &str,
        endpoint: &str,
        details: &str,
        classified: bool,
    ) {
        if details.trim().is_empty() || endpoint.trim().is_empty() {
            self.observed.remove(&(protocol, id));
            return;
        }
        let mut hash = DefaultHasher::new();
        (profile, endpoint, details, classified).hash(&mut hash);
        let fingerprint = hash.finish();
        let old = self
            .observed
            .insert((protocol, id), (fingerprint, self.frame));
        if old.is_none_or(|(previous, _)| previous != fingerprint) {
            if classified {
                self.submit(Change::Push(Entry::new(protocol, profile, endpoint, details)));
            } else {
                self.record(protocol, profile, endpoint, details);
            }
        }
    }

    pub(crate) fn record(
        &mut self,
        protocol: Protocol,
        profile: &str,
        endpoint: &str,
        details: &str,
    ) {
        if details.trim().is_empty() {
            return;
        }
        self.submit(Change::Push(Entry::new(
            protocol,
            profile,
            endpoint,
            &crate::connection_errors::describe(protocol.label(), details),
        )));
    }

    pub(crate) fn show(&mut self, ctx: &egui::Context) {
        self.observed.retain(|_, (_, frame)| *frame == self.frame);
        self.frame = self.frame.wrapping_add(1);
        for (history, failed) in self.replies.try_iter() {
            self.history = history;
            self.disk_error = failed;
        }
        if self.visible && !self.was_visible {
            self.submit(Change::Refresh);
        }
        self.was_visible = self.visible;
        if !self.visible {
            self.confirm = false;
            return;
        }
        let now = chrono::Utc::now().timestamp_millis();
        let from = self.filter.from(now);
        let search = self.search.to_lowercase();
        let mut open = true;
        let mut owner = egui::ViewportId::ROOT;
        crate::ui_dialogs::Window::new("msg.7a388eee87a7e5ed")
            .open(&mut open)
            .default_size([950., 620.])
            .body_scroll(false)
            .show(ctx, |ui| {
                owner = ui.ctx().viewport_id();
                ui.horizontal_wrapped(|ui| {
                    egui::ComboBox::from_id_salt("error-log-protocol")
                        .selected_text(
                            self.protocol
                                .map_or(crate::i18n::text("msg.c6d3c5f672bea33e"), Protocol::label),
                        )
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.protocol,
                                None,
                                crate::i18n::text("msg.c6d3c5f672bea33e"),
                            );
                            for protocol in Protocol::ALL {
                                ui.selectable_value(
                                    &mut self.protocol,
                                    Some(protocol),
                                    protocol.label(),
                                );
                            }
                        });
                    period_picker(ui, "error-log-period", &mut self.filter);
                    let clear_text = crate::i18n::text("msg.2362f548ebe00eaa");
                    let clear_w =
                        crate::ui_widgets::measure_caption_width(ui, &[clear_text]) + 28.0;
                    let search_w = (ui.available_width() - clear_w - ui.spacing().item_spacing.x)
                        .max(120.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.search)
                            .hint_text(crate::i18n::text("msg.f859a812a1fdd863"))
                            .desired_width(if ui.available_width() >= clear_w + 130.0 {
                                search_w
                            } else {
                                f32::INFINITY
                            }),
                    );
                    if ui
                        .add_enabled(
                            !self.history.entries.is_empty(),
                            egui::Button::new(clear_text),
                        )
                        .clicked()
                    {
                        self.clear = self.filter;
                        self.confirm = true;
                    }
                });
                if self.disk_error {
                    ui.colored_label(
                        egui::Color32::LIGHT_RED,
                        crate::i18n::text("msg.fd517834c491a5f2"),
                    );
                }
                ui.separator();
                let rows: Vec<_> = self
                    .history
                    .entries
                    .iter()
                    .rev()
                    .filter(|entry| entry.matches(self.protocol, from, &search))
                    .collect();
                if self
                    .selected
                    .is_none_or(|id| !rows.iter().any(|entry| entry.id == id))
                {
                    self.selected = rows.first().map(|entry| entry.id);
                }
                crate::ui_widgets::resizable_columns(ui, "connection-error-log", 2, |panels| {
                    egui::ScrollArea::vertical()
                        .id_salt("error-log-entries")
                        .show(&mut panels[0], |ui| {
                            for entry in &rows {
                                let name = if entry.profile.is_empty() {
                                    &entry.endpoint
                                } else {
                                    &entry.profile
                                };
                                let label = format!("{} \u{00b7} {}", entry.protocol.label(), name);
                                let date = timestamp(entry.at);
                                if ui
                                    .selectable_label(
                                        self.selected == Some(entry.id),
                                        format!("{label}\n{date}"),
                                    )
                                    .on_hover_text(&entry.endpoint)
                                    .clicked()
                                {
                                    self.selected = Some(entry.id);
                                }
                            }
                            if rows.is_empty() {
                                ui.label(crate::i18n::text("msg.3d86c1f204b26395"));
                            }
                        });
                    egui::ScrollArea::vertical()
                        .id_salt("error-log-details")
                        .show(&mut panels[1], |ui| {
                            if let Some(entry) =
                                rows.iter().find(|entry| self.selected == Some(entry.id))
                            {
                                ui.strong(format!(
                                    "{} \u{00b7} {}",
                                    entry.protocol.label(),
                                    entry.endpoint
                                ));
                                ui.small(timestamp(entry.at));
                                ui.separator();
                                ui.add(egui::Label::new(&entry.details).selectable(true).wrap());
                            }
                        });
                });
            });
        self.visible = open;
        if open && self.confirm {
            let mut confirm_open = true;
            let mut delete = false;
            let mut cancel = false;
            crate::ui_dialogs::Window::new("msg.2362f548ebe00eaa")
                .owner(owner)
                .modal(true)
                .open(&mut confirm_open)
                .show(ctx, |ui| {
                    ui.label(crate::i18n::text("msg.d5be4fa0c89d8bf2"));
                    period_picker(ui, "error-log-clear-period", &mut self.clear);
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        cancel = ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked();
                        delete = crate::ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.2362f548ebe00eaa"),
                        )
                        .clicked();
                    });
                    cancel |= ui.input(|input| input.key_pressed(egui::Key::Escape));
                });
            if delete {
                self.submit(Change::Clear {
                    from: self.clear.from(now),
                    through: now,
                });
            }
            self.confirm = confirm_open && !cancel && !delete;
        }
    }
}

fn period_picker(ui: &mut egui::Ui, id: &str, period: &mut Period) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(period.label())
        .show_ui(ui, |ui| {
            for option in Period::ALL {
                ui.selectable_value(period, option, option.label());
            }
        });
}

fn timestamp(at: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(at)
        .map(|time| {
            time.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_default()
}


