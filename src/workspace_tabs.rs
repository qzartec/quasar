use crate::{session::Session, text_codec::TextEncoding};
use anyhow::{bail, Context, Result};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    time::{Duration, Instant},
};

const FILE_NAME: &str = "workspace-tabs.json";
const PINNED_FILE_NAME: &str = "pinned-tabs.json";
const LIMIT: usize = 128;


#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseGate {
    Ready,
    ReviewRequired,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShutdownDecision {
    Stay,
    Retry,
    CloseWithoutState,
}
struct ShutdownReview {
    snapshot: Snapshot,
    active: bool,
    error: String,
}
struct UnsavedShutdown {
    snapshot: Snapshot,
    generation: u64,
}
fn normalize(mut snapshot: Snapshot) -> Snapshot {
    snapshot.tabs.truncate(LIMIT);
    snapshot.tab_meta.truncate(snapshot.tabs.len());
    snapshot.selected = snapshot
        .selected
        .filter(|index| *index < snapshot.tabs.len());
    snapshot.split = snapshot
        .split
        .filter(|split| split.valid(snapshot.tabs.len()));
    if snapshot.tabs.is_empty() || !snapshot.tab_meta.iter().any(|meta| meta.pinned) {
        snapshot.sessions_collapsed = false;
    }
    snapshot
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub enum Tab {
    Local(TextEncoding),
    Ssh(Session),
    Port(crate::ports::Profile),
    Launcher(crate::launchers::Profile),
}

pub(crate) struct Restoration {
    pub pending: std::collections::VecDeque<(usize, Tab)>,
    pub opened: Vec<Option<u64>>,
    pub selected: Option<usize>,
    pub split: Option<Split>,
    pub tab_meta: Vec<TabMeta>,
    pub waiting: Option<usize>,
    pub failures: Vec<String>,
}

impl Restoration {
    pub fn new(snapshot: Snapshot) -> Self {
        Self {
            opened: vec![None; snapshot.tabs.len()],
            pending: snapshot.tabs.into_iter().enumerate().collect(),
            selected: snapshot.selected,
            split: snapshot.split,
            tab_meta: snapshot.tab_meta,
            waiting: None,
            failures: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SplitLayout {
    #[default]
    Auto,
    SideBySide,
    Stacked,
}

impl SplitLayout {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => crate::i18n::text("msg.8dca2f78313073c6"),
            Self::SideBySide => crate::i18n::text("msg.de5c415b1d45fd9f"),
            Self::Stacked => crate::i18n::text("msg.775c45dbe242aeba"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Split {
    pub tabs: [usize; 2],
    pub layout: SplitLayout,
}

impl Split {
    fn valid(self, count: usize) -> bool {
        self.tabs[0] != self.tabs[1] && self.tabs.into_iter().all(|index| index < count)
    }
}

fn save_pinned_preserving_corrupt(snapshot: &Snapshot) -> Result<()> {
    let normalized = normalize(snapshot.clone());
    let (mut existing, loaded) = crate::storage::JsonSnapshot::load::<Snapshot>(PINNED_FILE_NAME);
    if loaded.is_err() || existing.is_blocked() {
        existing.replace_with_backup(PINNED_FILE_NAME, &normalized)?;
        Ok(())
    } else {
        crate::storage::save(PINNED_FILE_NAME, &normalized)
    }
}

pub fn save_pinned(snapshot: &Snapshot) {
    let _ = save_pinned_preserving_corrupt(snapshot);
}

pub fn load_pinned_checked() -> Result<Option<Snapshot>> {
    let snapshot: Snapshot = crate::storage::load(PINNED_FILE_NAME)?;
    let snapshot = normalize(snapshot);
    Ok((!snapshot.tabs.is_empty()).then_some(snapshot))
}

pub fn load_pinned() -> Option<Snapshot> {
    load_pinned_checked().ok().flatten()
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabMeta {
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub custom_title: Option<String>,
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub tabs: Vec<Tab>,
    pub selected: Option<usize>,
    #[serde(default)]
    pub split: Option<Split>,
    #[serde(default)]
    pub tab_meta: Vec<TabMeta>,
    #[serde(default)]
    pub sessions_collapsed: bool,
}

struct SnapshotWriter {
    send: std::sync::mpsc::Sender<Snapshot>,
    receive: std::sync::mpsc::Receiver<Result<Snapshot, String>>,
    worker: Option<std::thread::JoinHandle<()>>,
    pending: bool,
    dead: bool,
}
impl SnapshotWriter {
    fn start() -> Result<Self> {
        Self::start_with(|snapshot| {
            crate::storage::save(FILE_NAME, snapshot).map_err(|error| format!("{error:#}"))
        })
    }
    fn start_with(save: impl Fn(&Snapshot) -> Result<(), String> + Send + 'static) -> Result<Self> {
        let (send, requests) = std::sync::mpsc::channel::<Snapshot>();
        let (results, receive) = std::sync::mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("workspace-save".into())
            .spawn(move || {
                while let Ok(snapshot) = requests.recv() {
                    let result = save(&snapshot).map(|()| snapshot);
                    if results.send(result).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self {
            send,
            receive,
            worker: Some(worker),
            pending: false,
            dead: false,
        })
    }
    fn poll(&mut self, wait: bool) -> Option<Result<Snapshot, String>> {
        if !self.pending {
            return None;
        }
        let result = if wait {
            match self.receive.recv() {
                Ok(value) => Ok(value),
                Err(error) => {
                    self.dead = true;
                    Err(error.to_string())
                }
            }
        } else {
            match self.receive.try_recv() {
                Ok(value) => Ok(value),
                Err(std::sync::mpsc::TryRecvError::Empty) => return None,
                Err(error) => {
                    self.dead = true;
                    Err(error.to_string())
                }
            }
        };
        self.pending = false;
        Some(result.unwrap_or_else(Err))
    }
}
impl Drop for SnapshotWriter {
    fn drop(&mut self) {
        let (replacement, _) = std::sync::mpsc::channel();
        drop(std::mem::replace(&mut self.send, replacement));
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct PinnedWriter {
    send: std::sync::mpsc::Sender<Snapshot>,
    receive: std::sync::mpsc::Receiver<Result<(), String>>,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl PinnedWriter {
    fn start() -> Result<Self> {
        Self::start_with(move |snapshot| {
            save_pinned_preserving_corrupt(snapshot).map_err(|error| format!("{error:#}"))
        })
    }
    fn start_with(save: impl Fn(&Snapshot) -> Result<(), String> + Send + 'static) -> Result<Self> {
        let (send, requests) = std::sync::mpsc::channel::<Snapshot>();
        let (results, receive) = std::sync::mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("pinned-tabs-save".into())
            .spawn(move || {
                while let Ok(mut snapshot) = requests.recv() {
                    while let Ok(newer) = requests.try_recv() {
                        snapshot = newer;
                    }
                    if results.send(save(&snapshot)).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self {
            send,
            receive,
            worker: Some(worker),
        })
    }
    fn poll_error(&mut self) -> Option<String> {
        let mut last_err = None;
        while let Ok(result) = self.receive.try_recv() {
            if let Err(err) = result {
                last_err = Some(err);
            }
        }
        last_err
    }
}
impl Drop for PinnedWriter {
    fn drop(&mut self) {
        let (replacement, _) = std::sync::mpsc::channel();
        drop(std::mem::replace(&mut self.send, replacement));
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[derive(Default)]
pub struct Manager {
    writer: Option<SnapshotWriter>,
    pinned_writer: Option<PinnedWriter>,
    pub visible: bool,
    lock: Option<File>,
    corrupt_on_disk: bool,
    secondary_instance: bool,
    previous: Option<Snapshot>,
    saved: Option<Snapshot>,
    staged: Option<(Snapshot, Instant)>,
    observed_open_tabs: bool,
    error: String,
    restoration_report: Vec<String>,
    shutdown_review: Option<ShutdownReview>,
    unsaved_shutdown: Option<UnsavedShutdown>,
    latest_observed: Option<Snapshot>,
    shutdown_serial: u64,
}

impl Manager {
    pub fn has_pending_restore(&self) -> bool {
        self.previous.is_some()
    }

    pub fn is_secondary_instance(&self) -> bool {
        self.secondary_instance
    }

    pub fn save_pinned_tabs(&mut self, snapshot: Snapshot) {
        let snapshot = normalize(snapshot);
        if self.pinned_writer.is_none() {
            match PinnedWriter::start() {
                Ok(writer) => self.pinned_writer = Some(writer),
                Err(error) => {
                    self.error = format!("{error:#}");
                    return;
                }
            }
        }
        if let Some(writer) = &self.pinned_writer {
            if let Err(error) = writer.send.send(snapshot) {
                self.error = error.to_string();
                self.pinned_writer = None;
            }
        }
    }

    pub fn poll_pinned_error(&mut self) -> Option<String> {
        let error = self.pinned_writer.as_mut()?.poll_error()?;
        self.error = error.clone();
        Some(error)
    }

    pub fn flush_pinned(&mut self) {
        if let Some(mut writer) = self.pinned_writer.take() {
            let (replacement, _) = std::sync::mpsc::channel();
            drop(std::mem::replace(&mut writer.send, replacement));
            if let Some(worker) = writer.worker.take() {
                let _ = worker.join();
            }
            if let Some(error) = writer.poll_error() {
                self.error = error;
            }
        }
    }

    
    
    fn track_shutdown_snapshot(&mut self, snapshot: &Snapshot) {
        if !snapshot.tabs.is_empty() {
            self.observed_open_tabs = true;
        }
        if self
            .unsaved_shutdown
            .as_ref()
            .is_some_and(|permit| permit.snapshot != *snapshot)
        {
            self.unsaved_shutdown = None;
        }
        self.latest_observed = Some(snapshot.clone());
    }
    pub fn guard_clean_exit(&mut self, generation: u64) -> CloseGate {
        if self.secondary_instance {
            return CloseGate::Ready;
        }
        self.observed_open_tabs |= self.lock.is_some();
        self.guard_shutdown(Snapshot::default(), generation)
    }

    pub fn guard_shutdown(&mut self, snapshot: Snapshot, generation: u64) -> CloseGate {
        if self.secondary_instance {
            return CloseGate::Ready;
        }
        let snapshot = normalize(snapshot);
        self.track_shutdown_snapshot(&snapshot);
        if self
            .unsaved_shutdown
            .as_ref()
            .is_some_and(|permit| permit.generation == generation && permit.snapshot == snapshot)
            && self.writer.as_ref().is_none_or(|writer| !writer.pending)
        {
            return CloseGate::Ready;
        }
        self.unsaved_shutdown = None;
        if self
            .shutdown_review
            .as_ref()
            .is_some_and(|review| review.active)
        {
            return CloseGate::ReviewRequired;
        }
        if !self.observed_open_tabs && snapshot.tabs.is_empty() {
            return CloseGate::Ready;
        }
        self.observe(snapshot.clone(), true);
        if self.saved.as_ref() == Some(&snapshot)
            && self.writer.as_ref().is_none_or(|writer| !writer.pending)
        {
            self.shutdown_review = None;
            return CloseGate::Ready;
        }
        if self.error.is_empty() {
            self.error = crate::i18n::text("msg.84ec8a5c3d7de003").into();
        }
        self.shutdown_serial = self.shutdown_serial.wrapping_add(1);
        self.shutdown_review = Some(ShutdownReview {
            snapshot,
            active: true,
            error: self.error.clone(),
        });
        CloseGate::ReviewRequired
    }
    pub fn allow_unsaved_shutdown(&mut self, generation: u64) -> Result<()> {
        let latest = self.latest_observed.clone();
        let valid = self
            .shutdown_review
            .as_ref()
            .is_some_and(|review| Some(&review.snapshot) == latest.as_ref())
            && self.writer.as_ref().is_none_or(|writer| !writer.pending);
        if !valid {
            self.unsaved_shutdown = None;
            let message = crate::i18n::text("msg.44195b4306ff327f").to_owned();
            if let Some(snapshot) = latest {
                self.shutdown_review = Some(ShutdownReview {
                    snapshot,
                    active: true,
                    error: message.clone(),
                });
            }
            bail!("{message}");
        }
        let review = self.shutdown_review.as_mut().unwrap();
        self.unsaved_shutdown = Some(UnsavedShutdown {
            snapshot: review.snapshot.clone(),
            generation,
        });
        review.active = false;
        Ok(())
    }
    pub fn show_shutdown_review(&mut self, ctx: &egui::Context) -> Option<ShutdownDecision> {
        let generation = crate::ui_dialogs::application_exit_generation(ctx);
        if self
            .unsaved_shutdown
            .as_ref()
            .is_some_and(|permit| permit.generation != generation)
        {
            self.unsaved_shutdown = None;
        }
        let review = self
            .shutdown_review
            .as_mut()
            .filter(|review| review.active)?;
        let mut open = true;
        let mut decision = None;
        crate::ui_dialogs::Window::new("msg.c9b0bd770ac34691")
            .id(egui::Id::new((
                "workspace-shutdown-review",
                self.shutdown_serial,
            )))
            .open(&mut open)
            .modal(true)
            .collapsible(false)
            .default_width(560.)
            .show(ctx, |ui| {
                ui.label(crate::i18n::text("msg.3c6d1885b48242b0"));
                ui.label(crate::i18n::text("msg.eebb317335f5f1c5"));
                crate::ui_widgets::error_notification(ui, &review.error);
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    let mut action_button =
                        |ui: &mut egui::Ui, action: &'static str, label: &str, value| {
                            let response = if value == ShutdownDecision::Stay {
                                crate::ui_widgets::primary_action(ui, label)
                            } else {
                                ui.add(egui::Button::new(label).wrap())
                            };
                            
                            #[cfg(not(all(test, windows)))]
                            let _ = action;
                            if response.clicked() {
                                decision = Some(value);
                            }
                        };
                    ui.vertical(|ui| {
                        crate::ui_widgets::right_actions(ui, |ui| {
                            action_button(
                                ui,
                                "stay",
                                crate::i18n::text("msg.3a5acd0245fe70cb"),
                                ShutdownDecision::Stay,
                            );
                            action_button(
                                ui,
                                "retry",
                                crate::i18n::text("msg.5189135a6110bd31"),
                                ShutdownDecision::Retry,
                            );
                        });
                        crate::ui_widgets::right_actions(ui, |ui| {
                            action_button(
                                ui,
                                "without-state",
                                crate::i18n::text("msg.3cdcbe9959f0bdcf"),
                                ShutdownDecision::CloseWithoutState,
                            );
                        });
                    });
                });
            });
        if !open {
            decision = Some(ShutdownDecision::Stay);
        }
        if let Some(value) = decision {
            self.resolve_shutdown_decision(value);
        }
        decision
    }
    fn resolve_shutdown_decision(&mut self, value: ShutdownDecision) {
        if let Some(review) = &mut self.shutdown_review {
            review.active = false;
        }
        self.unsaved_shutdown = None;
        if value == ShutdownDecision::Retry && self.corrupt_on_disk {
            let _ = self.recover_corrupt_snapshot();
        }
        if value != ShutdownDecision::CloseWithoutState {
            self.staged = None;
        }
    }

    pub fn is_corrupt_on_disk(&self) -> bool {
        self.corrupt_on_disk
    }

    pub fn recover_corrupt_snapshot(&mut self) -> Result<Option<std::path::PathBuf>> {
        let (mut existing, _) = crate::storage::JsonSnapshot::load::<Snapshot>(FILE_NAME);
        let backup = existing.replace_with_backup(FILE_NAME, &Snapshot::default())?;
        self.corrupt_on_disk = false;
        self.saved = Some(Snapshot::default());
        self.error.clear();
        Ok(backup)
    }
    
    pub(crate) fn report_restoration(&mut self, failures: Vec<String>) {
        self.restoration_report = failures;
        if !self.restoration_report.is_empty() {
            self.visible = true;
        }
    }
    pub fn open() -> Self {
        enum OpenOutcome {
            Primary(File, Snapshot),
            PrimaryCorrupt(File, anyhow::Error),
            Secondary,
        }
        let result = (|| -> Result<OpenOutcome> {
            let path = crate::storage::path("workspace-tabs.lock")?;
            fs::create_dir_all(
                path.parent()
                    .context(crate::i18n::text("msg.1ec41c5840057756"))?,
            )?;
            let lock = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(path)?;
            match fs2::FileExt::try_lock_exclusive(&lock) {
                Ok(()) => {}
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        || error.raw_os_error() == fs2::lock_contended_error().raw_os_error() =>
                {
                    return Ok(OpenOutcome::Secondary);
                }
                Err(error) => {
                    return Err(error).context(crate::i18n::text("msg.14a38628ff978435"));
                }
            }
            let loaded = (|| -> Result<Snapshot> {
                let mut snapshot: Snapshot = crate::storage::load(FILE_NAME)?;
                if snapshot.tabs.len() > LIMIT
                    || snapshot
                        .selected
                        .is_some_and(|index| index >= snapshot.tabs.len())
                {
                    bail!(crate::i18n::text("msg.4fa8d9befa0f7f1a"));
                }
                snapshot.split = snapshot
                    .split
                    .filter(|split| split.valid(snapshot.tabs.len()));
                Ok(snapshot)
            })();
            match loaded {
                Ok(snapshot) => Ok(OpenOutcome::Primary(lock, snapshot)),
                Err(error) => Ok(OpenOutcome::PrimaryCorrupt(lock, error)),
            }
        })();
        match result {
            Ok(OpenOutcome::Primary(lock, snapshot)) => Self {
                previous: (!snapshot.tabs.is_empty()).then(|| snapshot.clone()),
                saved: Some(snapshot),
                lock: Some(lock),
                ..Self::default()
            },
            Ok(OpenOutcome::PrimaryCorrupt(lock, error)) => Self {
                lock: Some(lock),
                corrupt_on_disk: true,
                error: crate::tr_format!("msg.4c97a643748bdba2", error = format!("{error:#}")),
                ..Self::default()
            },
            Ok(OpenOutcome::Secondary) => Self {
                secondary_instance: true,
                ..Self::default()
            },
            Err(error) => Self {
                error: crate::tr_format!("msg.4c97a643748bdba2", error = format!("{error:#}")),
                ..Self::default()
            },
        }
    }

    pub fn observe_open_tabs(&mut self, snapshot: Snapshot) {
        if self.shutdown_review.is_none() && self.unsaved_shutdown.is_none() {
            self.observe(snapshot, false);
        }
    }

    pub fn observe(&mut self, snapshot: Snapshot, flush: bool) {
        let snapshot = normalize(snapshot);
        self.track_shutdown_snapshot(&snapshot);
        if self
            .shutdown_review
            .as_ref()
            .is_some_and(|review| review.active)
            || self.unsaved_shutdown.is_some()
        {
            return;
        }
        if let Some(writer) = &mut self.writer {
            if let Some(result) = writer.poll(flush) {
                match result {
                    Ok(saved) => {
                        self.saved = Some(saved);
                        self.error.clear();
                    }
                    Err(error) => {
                        self.error = crate::tr_format!("msg.bb601b773dc18e93", error = error)
                    }
                }
            }
            if writer.dead {
                self.writer = None;
            }
        }
        if self.lock.is_none() || self.corrupt_on_disk {
            return;
        }
        if !self.observed_open_tabs {
            return;
        }
        if self.saved.as_ref() == Some(&snapshot) {
            self.staged = None;
            return;
        }
        let now = Instant::now();
        if self
            .staged
            .as_ref()
            .is_none_or(|(previous, _)| *previous != snapshot)
        {
            self.staged = Some((snapshot, now + Duration::from_millis(450)));
        }
        let Some((snapshot, after)) = &mut self.staged else {
            return;
        };
        if !flush && now < *after {
            return;
        }
        let next = snapshot.clone();
        if self.writer.is_none() {
            match SnapshotWriter::start() {
                Ok(writer) => self.writer = Some(writer),
                Err(error) => {
                    self.error = crate::tr_format!("msg.8bc64668cbc17702", error = error);
                    return;
                }
            }
        }
        let mut writer_dead = false;
        let writer = self.writer.as_mut().unwrap();
        if let Some(result) = writer.poll(flush) {
            match result {
                Ok(saved) => {
                    self.saved = Some(saved);
                    self.error.clear();
                }
                Err(error) => {
                    self.error = crate::tr_format!("msg.bb601b773dc18e93", error = error);
                }
            }
            writer_dead = writer.dead;
        }
        if writer_dead {
            self.writer = None;
            return;
        }
        if writer.pending {
            return;
        }
        if self.saved.as_ref() == Some(&next) {
            self.staged = None;
            return;
        }
        if writer.send.send(next).is_err() {
            self.writer = None;
            self.error = crate::i18n::text("msg.789f940e8946b422").into();
            return;
        }
        writer.pending = true;
        self.staged = None;
        if flush {
            if let Some(result) = writer.poll(true) {
                match result {
                    Ok(saved) => {
                        self.saved = Some(saved);
                        self.error.clear();
                    }
                    Err(error) => {
                        self.error = crate::tr_format!("msg.bb601b773dc18e93", error = error)
                    }
                }
                if writer.dead {
                    self.writer = None;
                }
            }
        }
    }

    pub fn available(&self) -> bool {
        self.previous.is_some()
    }

    pub fn show(&mut self, ctx: &egui::Context, can_restore: bool) -> Option<Snapshot> {
        if !self.visible {
            return None;
        }
        let mut visible = self.visible;
        let mut restore = false;
        let mut discard = false;
        crate::ui_dialogs::Window::new("msg.4bcb2b9785b87cd1")
            .open(&mut visible)
            .owner_modal(self.previous.is_some())
            .default_width(480.0)
            .show(ctx, |ui| {
                if let Some(previous) = &self.previous {
                    ui.label(crate::i18n::text("msg.28a9c9959f07bef6"));
                    if let Some(split) = previous.split {
                        ui.small(crate::tr_format!(
                            "msg.3021a1f3269c1e13",
                            split.layout.label()
                        ));
                    }
                    egui::ScrollArea::vertical()
                        .id_salt("workspace-tabs-preview")
                        .max_height(220.0)
                        .show(ui, |ui| {
                            for (index, tab) in previous.tabs.iter().enumerate() {
                                let label = match tab {
                                    Tab::Local(_) => {
                                        crate::i18n::text("msg.25e6167fd50c87a3").to_owned()
                                    }
                                    Tab::Ssh(profile) => format!(
                                        "{} · {}:{}",
                                        profile.name, profile.host, profile.port
                                    ),
                                    Tab::Port(profile) => profile.preview(),
                                    Tab::Launcher(profile) => profile.preview(),
                                };
                                if previous.selected == Some(index) {
                                    ui.strong(label);
                                } else {
                                    ui.label(label);
                                }
                            }
                        });
                    crate::ui_widgets::right_actions(ui, |ui| {
                        restore = ui
                            .add_enabled(
                                can_restore,
                                egui::Button::new(crate::i18n::text("msg.96833aaab7b78b58")),
                            )
                            .clicked();
                        discard = ui
                            .button(crate::i18n::text("msg.b62baa0cf2d69bee"))
                            .clicked();
                    });
                } else {
                    ui.label(crate::i18n::text("msg.18fc781d751512d7"));
                }
                if !self.restoration_report.is_empty() {
                    ui.separator();
                    ui.strong(crate::i18n::text("msg.f2e70a980dc2aecc"));
                    egui::ScrollArea::vertical()
                        .id_salt("workspace-restoration-report")
                        .max_height(180.0)
                        .show(ui, |ui| {
                            for message in &self.restoration_report {
                                ui.label(message);
                            }
                        });
                    if ui
                        .button(crate::i18n::text("msg.8ec2c58498ceb04e"))
                        .clicked()
                    {
                        ui.ctx().copy_text(self.restoration_report.join("\n"));
                    }
                }
                crate::ui_widgets::error_notification(ui, &self.error);
            });
        self.visible = visible;
        if restore {
            self.visible = false;
            self.previous.take()
        } else {
            if discard {
                if self.observed_open_tabs {
                    self.previous = None;
                } else {
                    match crate::storage::save(FILE_NAME, &Snapshot::default()) {
                        Ok(()) => {
                            self.previous = None;
                            self.saved = Some(Snapshot::default());
                        }
                        Err(error) => {
                            self.error = crate::tr_format!("msg.33fb02f02234e2d0", error = error)
                        }
                    }
                }
            }
            None
        }
    }
}


