
use crate::session::Session;
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::{Duration, Instant},
};

const FILE: &str = "shared-sessions.json";
const REFRESH: Duration = Duration::from_secs(30);
const WORKER_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_ENTRIES: usize = 4096;

type LocationId = PathBuf;

struct CachedCatalog {
    label: String,
    entries: Vec<Session>,
    #[allow(dead_code)]
    last_ok_at: Instant,
    stale_error: Option<String>,
}

struct LocationLoadResult {
    id: LocationId,
    label: String,
    outcome: Result<Vec<Session>, String>,
}

struct Loaded {
    results: Vec<LocationLoadResult>,
}

struct PendingRefresh {
    receiver: Receiver<Loaded>,
    started_at: Instant,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Location {
    pub path: PathBuf,
    pub label: String,
    pub enabled: bool,
}

impl Default for Location {
    fn default() -> Self {
        Self {
            path: PathBuf::new(),
            label: String::new(),
            enabled: true,
        }
    }
}

impl Location {
    fn display_label(&self) -> String {
        let label = self.label.trim();
        if !label.is_empty() {
            return label.to_owned();
        }
        self.path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.display().to_string())
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct File {
    locations: Vec<Location>,
}

#[derive(Default)]
pub struct Manager {
    pub visible: bool,
    locations: Vec<Location>,
    cache: HashMap<LocationId, CachedCatalog>,
    entries: Vec<(String, Session)>,
    errors: Vec<String>,
    pending: Option<PendingRefresh>,
    last_refresh: Option<Instant>,
    refresh_again: bool,
    message: String,
    persist_error: String,
    error: String,
    picker: Option<(
        crate::file_picker_broker::Ticket,
        crate::ui_dialogs::OwnerIdentity,
        u64,
        Option<usize>,
    )>,
    picker_generation: u64,
}

impl Manager {
    pub fn new() -> Self {
        let (locations, persist_error) = match crate::storage::load::<File>(FILE) {
            Ok(file) => (file.locations, String::new()),
            Err(error) => (
                Vec::new(),
                crate::tr_format!("msg.38fd21a595ac27ea", error = error),
            ),
        };
        let mut manager = Self {
            locations,
            persist_error,
            ..Self::default()
        };
        manager.refresh();
        manager
    }

    fn persist(&mut self) {
        match crate::storage::save(
            FILE,
            &File {
                locations: self.locations.clone(),
            },
        ) {
            Ok(()) => self.persist_error.clear(),
            Err(error) => {
                self.persist_error = crate::tr_format!("msg.e2d9c6b9732651e4", error = error)
            }
        }
    }

    pub fn refresh(&mut self) {
        if self.pending.is_some() {
            self.refresh_again = true;
            return;
        }
        let locations: Vec<(String, PathBuf)> = self
            .locations
            .iter()
            .filter(|location| location.enabled && !location.path.as_os_str().is_empty())
            .map(|location| (location.display_label(), location.path.clone()))
            .collect();
        if locations.is_empty() {
            self.cache.clear();
            self.entries.clear();
            self.errors.clear();
            self.last_refresh = Some(Instant::now());
            self.refresh_again = false;
            return;
        }
        self.error.clear();
        let (send, receive) = mpsc::channel();
        match thread::Builder::new()
            .name("codebase-shared-sessions".into())
            .spawn(move || {
                let deadline = Instant::now() + WORKER_TIMEOUT;
                let total = locations.len();
                let (loc_tx, loc_rx) = mpsc::channel();
                let mut slots: Vec<Option<LocationLoadResult>> = (0..total).map(|_| None).collect();
                let mut meta: Vec<(LocationId, String)> = Vec::with_capacity(total);
                for (index, (label, path)) in locations.into_iter().enumerate() {
                    meta.push((path.clone(), label.clone()));
                    let tx = loc_tx.clone();
                    let worker_label = label.clone();
                    let worker_path = path.clone();
                    if thread::Builder::new()
                        .name("codebase-shared-catalog".into())
                        .spawn(move || {
                            let outcome = crate::session_catalog::read_catalog(&worker_path)
                                .map_err(|error| format!("{worker_label}: {error:#}"));
                            let _ = tx.send((
                                index,
                                LocationLoadResult {
                                    id: worker_path,
                                    label: worker_label,
                                    outcome,
                                },
                            ));
                        })
                        .is_err()
                    {
                        slots[index] = Some(LocationLoadResult {
                            id: path,
                            label: label.clone(),
                            outcome: Err(format!("{label}: worker spawn failed")),
                        });
                    }
                }
                drop(loc_tx);
                let mut remaining = slots.iter().filter(|slot| slot.is_none()).count();
                while remaining > 0 {
                    let wait = deadline.saturating_duration_since(Instant::now());
                    if wait.is_zero() {
                        break;
                    }
                    match loc_rx.recv_timeout(wait) {
                        Ok((index, result)) => {
                            if let Some(slot) = slots.get_mut(index) {
                                if slot.is_none() {
                                    *slot = Some(result);
                                    remaining -= 1;
                                }
                            }
                        }
                        Err(_) => break,
                    }
                }
                let mut results = Vec::with_capacity(total);
                for (slot, (id, label)) in slots.into_iter().zip(meta) {
                    match slot {
                        Some(result) => results.push(result),
                        None => results.push(LocationLoadResult {
                            id,
                            label: label.clone(),
                            outcome: Err(format!(
                                "{label}: catalog read timed out ({}s)",
                                WORKER_TIMEOUT.as_secs()
                            )),
                        }),
                    }
                }
                let _ = send.send(Loaded { results });
            }) {
            Ok(_) => {
                self.pending = Some(PendingRefresh {
                    receiver: receive,
                    started_at: Instant::now(),
                });
            }
            Err(error) => {
                self.error = crate::tr_format!("msg.890841e4f6f33ace", error = error);
                self.last_refresh = Some(Instant::now());
            }
        }
    }

    fn rebuild_entries(&mut self, mut errors: Vec<String>) {
        let mut entries = Vec::new();
        for location in &self.locations {
            if !location.enabled || location.path.as_os_str().is_empty() {
                continue;
            }
            let Some(cached) = self.cache.get(&location.path) else {
                continue;
            };
            for profile in &cached.entries {
                if entries.len() >= MAX_ENTRIES {
                    errors.push(crate::tr_format!(
                        "msg.ba81e73740cb3cc4",
                        MAX_ENTRIES = MAX_ENTRIES,
                        label = cached.label
                    ));
                    break;
                }
                entries.push((cached.label.clone(), profile.clone()));
            }
        }
        self.entries = entries;
        self.errors = errors;
    }

    fn apply_loaded(&mut self, loaded: Loaded) {
        let active_ids: HashSet<LocationId> = self
            .locations
            .iter()
            .filter(|location| location.enabled && !location.path.as_os_str().is_empty())
            .map(|location| location.path.clone())
            .collect();
        self.cache.retain(|id, _| active_ids.contains(id));

        let now = Instant::now();
        let mut errors = Vec::new();
        for result in loaded.results {
            if !active_ids.contains(&result.id) {
                continue;
            }
            match result.outcome {
                Ok(profiles) => {
                    self.cache.insert(
                        result.id,
                        CachedCatalog {
                            label: result.label,
                            entries: profiles,
                            last_ok_at: now,
                            stale_error: None,
                        },
                    );
                }
                Err(err) => {
                    errors.push(err.clone());
                    if let Some(cached) = self.cache.get_mut(&result.id) {
                        cached.label = result.label;
                        cached.stale_error = Some(err);
                    }
                }
            }
        }
        self.rebuild_entries(errors);
    }

    pub fn poll(&mut self) {
        if let Some(pending) = &self.pending {
            match pending.receiver.try_recv() {
                Ok(loaded) => {
                    self.pending = None;
                    self.apply_loaded(loaded);
                    self.last_refresh = Some(Instant::now());
                    self.message = crate::tr_format!("msg.7ad493a252937d2e", self.entries.len());
                    if self.refresh_again {
                        self.refresh_again = false;
                        self.refresh();
                    }
                }
                Err(TryRecvError::Empty) => {
                    if pending.started_at.elapsed() >= WORKER_TIMEOUT {
                        self.pending = None;
                        self.last_refresh = Some(Instant::now());
                        let timeout_msg = format!(
                            "Shared catalog refresh timed out ({}s)",
                            WORKER_TIMEOUT.as_secs()
                        );
                        for cached in self.cache.values_mut() {
                            cached.stale_error = Some(timeout_msg.clone());
                        }
                        self.error = timeout_msg;
                        if self.refresh_again {
                            self.refresh_again = false;
                            self.refresh();
                        }
                        return;
                    }
                }
                Err(TryRecvError::Disconnected) => {
                    self.pending = None;
                    self.last_refresh = Some(Instant::now());
                    self.error = crate::i18n::text("msg.34f415d61e850202").into();
                    return;
                }
            }
        }
        if self.pending.is_none()
            && self
                .last_refresh
                .is_none_or(|last| last.elapsed() >= REFRESH)
        {
            self.refresh();
        }
    }

    pub fn grouped(&self, filter: &str) -> Vec<(&str, Vec<&Session>)> {
        let mut groups: std::collections::BTreeMap<&str, Vec<&Session>> =
            std::collections::BTreeMap::new();
        for (label, profile) in &self.entries {
            if !filter.is_empty()
                && ![&profile.name, &profile.host, &profile.group, &profile.user]
                    .iter()
                    .any(|value| value.to_lowercase().contains(filter))
            {
                continue;
            }
            groups.entry(label.as_str()).or_default().push(profile);
        }
        groups.into_iter().collect()
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        broker: Option<&mut crate::file_picker_broker::Broker>,
    ) {
        if !self.visible {
            self.picker = None;
            return;
        }
        let mut selected_changed = false;
        if let Some((ticket, owner, generation, index)) = &self.picker {
            if let Some(result) = ticket.try_take() {
                if crate::ui_dialogs::owner_identity_live(ctx, *owner)
                    && *generation == self.picker_generation
                {
                    match result {
                        crate::file_picker_broker::Reply::Selected(selection) => {
                            if let Some(path) = selection.paths.into_iter().next() {
                                match index {
                                    Some(index) => {
                                        if let Some(location) = self.locations.get_mut(*index) {
                                            location.path = path;
                                            selected_changed = true;
                                        }
                                    }
                                    None => {
                                        if self.locations.len() < 16 {
                                            self.locations.push(Location {
                                                path,
                                                ..Location::default()
                                            });
                                            selected_changed = true;
                                        }
                                    }
                                }
                            }
                        }
                        crate::file_picker_broker::Reply::Failed(error) => {
                            self.error = crate::i18n::phrase(
                                "msg.c6b9df78c0d73c03",
                                &[("error", error.to_string())],
                            )
                        }
                        crate::file_picker_broker::Reply::Cancelled => {}
                    }
                }
                self.picker = None;
            }
        }
        if selected_changed {
            self.picker_generation = self.picker_generation.wrapping_add(1);
            self.persist();
            self.refresh();
        }
        let mut open = true;
        let mut picker_request = None;
        let picker_idle = self.picker.is_none();
        crate::ui_dialogs::Window::new("msg.dd15c906b1a757ac")
            .open(&mut open)
            .default_width(560.0)
            .show(ctx, |ui| {
                ui.small(crate::i18n::text("msg.65ae05a80e4314a2"));
                let mut changed = false;
                let mut label_committed = false;
                let mut remove = None;
                for (index, location) in self.locations.iter_mut().enumerate() {
                    ui.push_id(index, |ui| {
                        ui.horizontal(|ui| {
                            changed |= ui.checkbox(&mut location.enabled, "").changed();
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if crate::ui_widgets::icon_button(
                                    ui,
                                    crate::ui_widgets::Icon::Close,
                                    crate::i18n::text("msg.15bcf6c84ff4ecc5"),
                                    false,
                                    true,
                                )
                                .on_hover_text(crate::i18n::text("msg.15bcf6c84ff4ecc5"))
                                .clicked()
                                {
                                    remove = Some(index);
                                }
                                if ui
                                    .add_enabled(
                                        picker_idle,
                                        egui::Button::new(crate::i18n::text(
                                            "msg.a413d0a1c6ad9bde",
                                        )),
                                    )
                                    .clicked()
                                {
                                    picker_request = Some((ui.ctx().viewport_id(), Some(index)));
                                }
                                let label_resp = crate::ui_widgets::pasteable_singleline_with_id(
                                    ui,
                                    ui.next_auto_id(),
                                    egui::TextEdit::singleline(&mut location.label)
                                        .hint_text(crate::i18n::text("msg.d45e66ab5535c3a6"))
                                        .desired_width(f32::INFINITY)
                                        .char_limit(64),
                                );
                                if label_resp.lost_focus() {
                                    label_committed = true;
                                }
                            });
                        });
                        ui.small(location.path.display().to_string());
                    });
                }
                if let Some(index) = remove {
                    self.locations.remove(index);
                    changed = true;
                }
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            picker_idle && self.locations.len() < 16,
                            egui::Button::new(crate::i18n::text("msg.db8f7a0c4fba7f41")),
                        )
                        .clicked()
                    {
                        picker_request = Some((ui.ctx().viewport_id(), None));
                    }
                    if ui
                        .add_enabled(
                            self.pending.is_none(),
                            egui::Button::new(crate::i18n::text("msg.eb3c6de3f4ba09b7")),
                        )
                        .clicked()
                    {
                        self.refresh();
                    }
                    if self.pending.is_some() {
                        ui.spinner();
                    }
                });
                if changed {
                    self.picker_generation = self.picker_generation.wrapping_add(1);
                    self.picker = None;
                    self.persist();
                    self.refresh();
                } else if label_committed {
                    self.persist();
                }
                ui.separator();
                ui.label(crate::tr_format!(
                    "msg.2b00071380864ba4",
                    self.entries.len()
                ));
                crate::ui_widgets::error_notification(ui, self.errors.join("\n"));
                if !self.message.is_empty() {
                    ui.label(&self.message);
                }
                crate::ui_widgets::error_notification(ui, &self.persist_error);
                crate::ui_widgets::error_notification(ui, &self.error);
            });
        self.visible = open;
        if !self.visible {
            self.picker = None;
            return;
        }
        if let Some((viewport, index)) = picker_request {
            if let (Some(owner), Some(broker)) =
                (crate::ui_dialogs::owner_identity(ctx, viewport), broker)
            {
                broker.activate_owner(owner);
                let request = crate::file_picker::Request {
                    id: egui::Id::unique("shared-sessions-picker"),
                    owner: viewport,
                    title: Some("msg.5375f6942e037803"),
                    mode: crate::file_picker::Mode::OpenFile,
                    directory: directories::BaseDirs::new()
                        .map(|dirs| dirs.home_dir().to_path_buf())
                        .unwrap_or_default(),
                    suggested_name: Default::default(),
                    filters: vec![crate::file_picker::Filter {
                        label: "JSON",
                        extensions: vec!["json".into()],
                    }],
                };
                match broker.client().submit(request, owner) {
                    Ok(ticket) => {
                        self.picker = Some((ticket, owner, self.picker_generation, index))
                    }
                    Err(_) => self.error = crate::i18n::text("msg.cc993a7d4be5ccd4").into(),
                }
            } else {
                self.error = crate::i18n::text("msg.cc993a7d4be5ccd4").into();
            }
        }
    }
}


