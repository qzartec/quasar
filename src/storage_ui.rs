use crate::storage::{self, HomeMode, Location, LocationMode, ShellHome};
use eframe::egui;

#[derive(Default)]
enum StorageMessage {
    #[default]
    Empty,
    Phrase(&'static str),
    Backup(std::path::PathBuf),
    External(String),
}
impl StorageMessage {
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
            Self::Backup(path) => crate::tr_format!("msg.9c199a14dea7f735", path.display()),
            Self::External(value) => value.clone(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum JobKind {
    Load,
    SaveLocation,
    SaveHome,
    ResetHome,
}

enum JobOutcome {
    Loaded {
        location: Result<Location, String>,
        home: Result<ShellHome, String>,
    },
    SavedLocation(Result<Location, String>),
    SavedHome(Result<ShellHome, String>),
    ResetHome(Result<(ShellHome, Option<std::path::PathBuf>), String>),
}

struct JobResult {
    outcome: JobOutcome,
}

#[derive(Default)]
pub struct Settings {
    pub visible: bool,
    pub portable_override: bool,
    saved: Option<Location>,
    draft: Location,
    message: StorageMessage,
    error: StorageMessage,
    home_saved: ShellHome,
    home_draft: ShellHome,
    home_corrupt: bool,
    home_message: StorageMessage,
    home_error: StorageMessage,
    migration: MigrationPanel,
    loading: Option<(JobKind, std::sync::mpsc::Receiver<JobResult>)>,
    confirm_leave_vault: Option<Location>,
    attempted: bool,
    qa_migration: bool,
}

impl Settings {
    fn poll_loading(&mut self, ctx: Option<&egui::Context>) {
        let Some((kind, receiver)) = &self.loading else {
            return;
        };
        let kind = *kind;
        match receiver.try_recv() {
            Ok(result) => {
                self.loading = None;
                match result.outcome {
                    JobOutcome::Loaded { location, home } => {
                        match location {
                            Ok(location) => {
                                self.draft = location.clone();
                                self.saved = Some(location);
                                self.error.clear();
                            }
                            Err(error) => {
                                self.error = StorageMessage::External(error);
                            }
                        }
                        match home {
                            Ok(home) => {
                                self.home_draft = home.clone();
                                self.home_saved = home;
                                self.home_corrupt = false;
                                self.home_error.clear();
                            }
                            Err(error) => {
                                self.home_corrupt = true;
                                self.home_error = StorageMessage::External(error);
                            }
                        }
                    }
                    JobOutcome::SavedLocation(Ok(location)) => {
                        self.draft = location.clone();
                        self.saved = Some(location);
                        self.error.clear();
                        self.message = StorageMessage::Phrase("msg.0e90164585c8d696");
                    }
                    JobOutcome::SavedLocation(Err(error)) => {
                        self.message.clear();
                        self.error = StorageMessage::External(error);
                    }
                    JobOutcome::SavedHome(Ok(home)) => {
                        self.home_draft = home.clone();
                        self.home_saved = home;
                        self.home_corrupt = false;
                        self.home_error.clear();
                        self.home_message = StorageMessage::Phrase("msg.26b61c9cb337a406");
                    }
                    JobOutcome::SavedHome(Err(error)) => {
                        self.home_message.clear();
                        self.home_error = StorageMessage::External(error);
                    }
                    JobOutcome::ResetHome(Ok((home, backup))) => {
                        self.home_draft = home.clone();
                        self.home_saved = home;
                        self.home_corrupt = false;
                        self.home_error.clear();
                        self.home_message = match backup {
                            Some(path) => StorageMessage::Backup(path),
                            None => StorageMessage::Phrase("msg.26b61c9cb337a406"),
                        };
                    }
                    JobOutcome::ResetHome(Err(error)) => {
                        self.home_message.clear();
                        self.home_error = StorageMessage::External(error);
                    }
                }
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.loading = None;
                match kind {
                    JobKind::Load => {
                        self.error = StorageMessage::Phrase("msg.26e03e16c5d56366");
                    }
                    JobKind::SaveLocation => {
                        self.message.clear();
                        self.error = StorageMessage::Phrase("msg.26e03e16c5d56366");
                    }
                    JobKind::SaveHome | JobKind::ResetHome => {
                        self.home_message.clear();
                        self.home_error = StorageMessage::Phrase("msg.26e03e16c5d56366");
                    }
                }
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                if let Some(ctx) = ctx {
                    ctx.request_repaint_after(std::time::Duration::from_millis(50));
                }
            }
        }
    }

    
    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.visible {
            if self.loading.is_none() {
                self.attempted = false;
            }
            return;
        }
        self.poll_loading(Some(ctx));
        if !self.attempted {
            self.saved = None;
            self.error.clear();
            self.home_error.clear();
            self.home_corrupt = false;
            self.attempted = true;
            let (sender, receiver) = std::sync::mpsc::sync_channel(1);
            self.loading = Some((JobKind::Load, receiver));
            std::thread::spawn(move || {
                let location = Location::load().map_err(|error| format!("{error:#}"));
                let home = ShellHome::load().map_err(|error| format!("{error:#}"));
                let _ = sender.send(JobResult {
                    outcome: JobOutcome::Loaded { location, home },
                });
            });
        }
        let mut open = true;
        crate::ui_dialogs::Window::new("msg.db9b2d0e7b1695b9")
            .open(&mut open)
            .default_size([880.0, 495.0])
            .show(ctx, |ui| {
                if let Ok(current) = storage::path("") {
                    ui.label(crate::i18n::text("msg.d1d920ae70af31ce"));
                    crate::ui_widgets::copyable_monospace(ui, &current.display().to_string());
                }
                if self.portable_override {
                    ui.small(crate::i18n::text("msg.bd7db245bfd2532a"));
                }
                ui.separator();
                let columns = if ui.available_width() >= 720.0 { 2 } else { 1 };
                if self.loading.is_some() {
                    ui.spinner();
                }
                if self.saved.is_none() && !self.error.is_empty() {
                    crate::ui_widgets::error_notification(ui, self.error.display());
                    if storage_action(ui, self.loading.is_none(), "msg.6e64299a84d412e8") {
                        self.attempted = false;
                    }
                }
                ui.add_enabled_ui(self.loading.is_none(), |ui| {
                    crate::ui_widgets::resizable_columns(
                        ui,
                        "storage-settings",
                        columns,
                        |panels| {
                            let ui = &mut panels[0];
                            ui.add_enabled_ui(self.saved.is_some(), |ui| {
                                ui.heading(crate::i18n::text("msg.36556cc2f0280cb2"));
                                for (mode, label) in [
                                    (
                                        LocationMode::Profile,
                                        crate::i18n::text("msg.24b833397acea7db"),
                                    ),
                                    (
                                        LocationMode::Custom,
                                        crate::i18n::text("msg.edecb6dca9c722c1"),
                                    ),
                                ] {
                                    ui.radio_value(&mut self.draft.mode, mode, label);
                                }
                                if self.draft.mode == LocationMode::Custom {
                                    let mut text = self.draft.custom.to_string_lossy().into_owned();
                                    if crate::ui_widgets::pasteable_singleline(
                                        ui,
                                        egui::TextEdit::singleline(&mut text)
                                            .hint_text(crate::i18n::text("msg.b7bdbd70ed2ec045")),
                                    )
                                    .changed()
                                    {
                                        self.draft.custom = text.into();
                                    }
                                }
                                ui.small(crate::i18n::text("msg.7d85bfa0a5d51653"));
                                let dirty = self.saved.as_ref() != Some(&self.draft);
                                if storage_save_action(
                                    ui,
                                    (dirty || !self.error.is_empty())
                                        && self.loading.is_none()
                                        && self.saved.is_some(),
                                    "msg.b21da02044b6c4ca",
                                    "save-data-location",
                                ) {
                                    let location = self.draft.clone();
                                    let leaves_vault_behind = storage::path("credentials.vault.json")
                                        .is_ok_and(|p| p.is_file())
                                        && location
                                            .resolve()
                                            .ok()
                                            .is_some_and(|dest| {
                                                let current_dir = storage::path("credentials.vault.json")
                                                    .ok()
                                                    .and_then(|p| p.parent().map(std::path::Path::to_path_buf));
                                                current_dir.as_deref() != Some(dest.as_path())
                                                    && !dest.join("credentials.vault.json").is_file()
                                            });
                                    if leaves_vault_behind {
                                        self.confirm_leave_vault = Some(location);
                                    } else {
                                        self.start_save_location(location);
                                    }
                                }
                                if !self.message.is_empty() {
                                    ui.label(self.message.display());
                                }
                                crate::ui_widgets::error_notification(ui, self.error.display());
                            });
                            ui.separator();
                            let ui = if columns == 2 {
                                &mut panels[1]
                            } else {
                                &mut panels[0]
                            };
                            ui.heading(crate::i18n::text("msg.e957125364c44302"));
                            ui.add_enabled_ui(!self.home_corrupt, |ui| {
                                for (mode, label) in [
                                    (HomeMode::System, crate::i18n::text("msg.bb86915009ae3156")),
                                    (
                                        HomeMode::DataDirectory,
                                        crate::i18n::text("msg.35ca657801208b2a"),
                                    ),
                                    (HomeMode::Custom, crate::i18n::text("msg.de41dda0c768f3fc")),
                                ] {
                                    ui.radio_value(&mut self.home_draft.mode, mode, label);
                                }
                                if self.home_draft.mode == HomeMode::Custom {
                                    let mut text =
                                        self.home_draft.custom.to_string_lossy().into_owned();
                                    if crate::ui_widgets::pasteable_singleline(
                                        ui,
                                        egui::TextEdit::singleline(&mut text)
                                            .hint_text(crate::i18n::text("msg.9ec0912f56bb1105")),
                                    )
                                    .changed()
                                    {
                                        self.home_draft.custom = text.into();
                                    }
                                }
                                let dirty = self.home_saved != self.home_draft;
                                if storage_save_action(
                                    ui,
                                    (dirty || !self.home_error.is_empty())
                                        && self.loading.is_none()
                                        && !self.home_corrupt,
                                    "msg.70fd8abf16d04d45",
                                    "save-shell-home",
                                ) {
                                    self.home_message.clear();
                                    self.home_error.clear();
                                    let home = self.home_draft.clone();
                                    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
                                    self.loading = Some((JobKind::SaveHome, receiver));
                                    std::thread::spawn(move || {
                                        let outcome = home
                                            .save()
                                            .map(|()| home)
                                            .map_err(|error| format!("{error:#}"));
                                        let _ = sender.send(JobResult {
                                            outcome: JobOutcome::SavedHome(outcome),
                                        });
                                    });
                                }
                            });
                            if self.home_corrupt
                                && storage_action(ui, self.loading.is_none(), "msg.407f871778d31070")
                            {
                                self.home_message.clear();
                                self.home_error.clear();
                                let (sender, receiver) = std::sync::mpsc::sync_channel(1);
                                self.loading = Some((JobKind::ResetHome, receiver));
                                std::thread::spawn(move || {
                                    let outcome = (|| -> anyhow::Result<_> {
                                        let (mut snap, _) =
                                            storage::JsonSnapshot::load::<ShellHome>("shell-home.json");
                                        let reset = ShellHome::default();
                                        let backup =
                                            snap.replace_with_backup("shell-home.json", &reset)?;
                                        Ok((reset, backup))
                                    })()
                                    .map_err(|error| format!("{error:#}"));
                                    let _ = sender.send(JobResult {
                                        outcome: JobOutcome::ResetHome(outcome),
                                    });
                                });
                            }
                            if !self.home_message.is_empty() {
                                ui.label(self.home_message.display());
                            }
                            crate::ui_widgets::error_notification(ui, self.home_error.display());
                            ui.separator();
                        },
                    );
                });
                egui::CollapsingHeader::new(crate::i18n::text("msg.840c931b497bc91a"))
                    .default_open(self.qa_migration)
                    .show(ui, |ui| self.migration.show(ui));
            });
        if let Some(location) = self.confirm_leave_vault.clone() {
            let mut modal_open = true;
            let mut cancel = false;
            let mut confirm = false;
            crate::ui_dialogs::Window::new("msg.dd27b71fc9e3a127")
                .id(egui::Id::unique("storage-leave-vault-warning"))
                .modal(true)
                .open(&mut modal_open)
                .default_width(480.)
                .show(ctx, |ui| {
                    ui.add(egui::Label::new(crate::i18n::text("msg.10c29cd8e0035253")).wrap());
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        cancel = ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked();
                        confirm = crate::ui_widgets::primary_enabled(
                            ui,
                            crate::i18n::text("msg.71807cfb7a1b3121"),
                            self.loading.is_none(),
                        )
                        .clicked();
                    });
                });
            if !modal_open || cancel {
                self.confirm_leave_vault = None;
            } else if confirm {
                self.confirm_leave_vault = None;
                self.start_save_location(location);
            }
        }
        self.visible = open;
    }

    fn start_save_location(&mut self, location: Location) {
        self.message.clear();
        self.error.clear();
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        self.loading = Some((JobKind::SaveLocation, receiver));
        std::thread::spawn(move || {
            let outcome = location
                .save()
                .map(|()| location)
                .map_err(|error| format!("{error:#}"));
            let _ = sender.send(JobResult {
                outcome: JobOutcome::SavedLocation(outcome),
            });
        });
    }
}



fn storage_action(ui: &mut egui::Ui, enabled: bool, label: &str) -> bool {
    storage_action_impl(ui, enabled, label, None)
}

fn storage_save_action(ui: &mut egui::Ui, enabled: bool, label: &str, id: &'static str) -> bool {
    storage_action_impl(ui, enabled, label, Some(id))
}

fn storage_action_impl(
    ui: &mut egui::Ui,
    enabled: bool,
    label: &str,
    confirmation: Option<&'static str>,
) -> bool {
    ui.with_layout(
        egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(true),
        |ui| {
            let response =
                ui.add_enabled(enabled, egui::Button::new(crate::i18n::text(label)).wrap());
            
            if let Some(id) = confirmation {
                let id = ui.make_persistent_id(id);
                
                crate::ui_widgets::confirm_save(ui.ctx(), id, response.clicked())
            } else {
                response.clicked()
            }
        },
    )
    .inner
}

enum MigrationOutcome {
    Copied(storage::MigrationReady),
    Activated,
}

struct MigrationPanel {
    source: String,
    destination: String,
    result: Option<storage::MigrationReady>,
    receiver: Option<std::sync::mpsc::Receiver<Result<MigrationOutcome, String>>>,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    message: StorageMessage,
    activated: bool,
}
impl Default for MigrationPanel {
    fn default() -> Self {
        Self {
            source: std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|p| p.join("CodeBase-data")))
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            destination: storage::default_directory()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            result: None,
            receiver: None,
            cancel: Default::default(),
            message: StorageMessage::default(),
            activated: false,
        }
    }
}
impl Drop for MigrationPanel {
    fn drop(&mut self) {
        self.cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
}
impl MigrationPanel {
    fn start(
        &mut self,
        action: impl FnOnce(&std::sync::atomic::AtomicBool) -> anyhow::Result<MigrationOutcome>
            + Send
            + 'static,
    ) {
        self.message.clear();
        self.cancel = Default::default();
        let cancel = self.cancel.clone();
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        self.receiver = Some(receiver);
        std::thread::spawn(move || {
            let _ = sender.send(action(&cancel).map_err(|error| format!("{error:#}")));
        });
    }
    fn show(&mut self, ui: &mut egui::Ui) {
        if let Some(receiver) = &self.receiver {
            match receiver.try_recv() {
                Ok(result) => {
                    self.receiver = None;
                    match result {
                        Ok(MigrationOutcome::Copied(ready)) => {
                            self.message = StorageMessage::Backup(ready.backup.clone());
                            self.result = Some(ready);
                        }
                        Ok(MigrationOutcome::Activated) => {
                            self.activated = true;
                            self.result = None;
                            self.message = StorageMessage::Phrase("msg.84f07c3f15a258b0");
                        }
                        Err(error) => self.message = StorageMessage::External(error),
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.receiver = None;
                    self.message = StorageMessage::Phrase("msg.7a9afae6ab760270");
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(100));
                }
            }
        }
        let busy = self.receiver.is_some();
        let enabled = !busy && self.result.is_none() && !self.activated;
        let columns = if ui.available_width() >= 720.0 { 2 } else { 1 };
        crate::ui_widgets::resizable_columns(ui, "storage-migration", columns, |panels| {
            panels[0].label(crate::i18n::text("msg.3032b055a63c6887"));
            panels[0].add_enabled_ui(enabled, |ui| {
                crate::ui_widgets::pasteable_singleline(
                    ui,
                    egui::TextEdit::singleline(&mut self.source),
                );
            });
            let target = if columns == 2 {
                &mut panels[1]
            } else {
                &mut panels[0]
            };
            target.label(crate::i18n::text("msg.4f0a705833b330b9"));
            target.add_enabled_ui(enabled, |ui| {
                crate::ui_widgets::pasteable_singleline(
                    ui,
                    egui::TextEdit::singleline(&mut self.destination),
                );
            });
        });
        ui.small(crate::i18n::text("msg.b484405e3af2d916"));
        if busy {
            ui.spinner();
            if storage_action(ui, true, "msg.0c56fbd9536be674") {
                self.cancel
                    .store(true, std::sync::atomic::Ordering::Relaxed);
            }
        } else if !self.activated {
            if let Some(ready) = self.result.clone() {
                if storage_action(ui, true, "msg.b8fc287f83b40531") {
                    self.start(move |cancel| {
                        ready.activate(cancel)?;
                        Ok(MigrationOutcome::Activated)
                    });
                }
            } else {
                if storage_action(
                    ui,
                    !self.source.is_empty() && !self.destination.is_empty(),
                    "msg.ebe27b23dd0260c2",
                ) {
                    let source = std::path::PathBuf::from(&self.source);
                    let destination = std::path::PathBuf::from(&self.destination);
                    self.start(move |cancel| {
                        Ok(MigrationOutcome::Copied(storage::migrate_profile(
                            &source,
                            &destination,
                            cancel,
                        )?))
                    });
                }
                ui.small(crate::i18n::text("msg.43712f413e405757"));
                if storage_action(ui, !self.destination.is_empty(), "msg.80ab170af88f704d") {
                    let destination = std::path::PathBuf::from(&self.destination);
                    let source =
                        (!self.source.is_empty()).then(|| std::path::PathBuf::from(&self.source));
                    self.start(move |cancel| {
                        anyhow::ensure!(
                            !cancel.load(std::sync::atomic::Ordering::Relaxed),
                            crate::i18n::text("msg.23a2a9bfcf74c4a1")
                        );
                        storage::activate_external(&destination, source.as_deref())?;
                        Ok(MigrationOutcome::Activated)
                    });
                }
            }
        }
        if !self.message.is_empty() {
            ui.label(self.message.display());
        }
    }
}

struct Recovery {
    error: String,
    panel: MigrationPanel,
}
impl eframe::App for Recovery {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = &ui.ctx().clone();
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.heading(crate::i18n::text("msg.678b859effa94e78"));
                crate::ui_widgets::error_notification(ui, &self.error);
                self.panel.show(ui);
                ui.separator();
                if storage_action(ui, true, "msg.a7a4033657e89fc9") {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
        });
    }
}

pub fn recovery(error: anyhow::Error) -> eframe::Result<()> {
    let source = error
        .downcast_ref::<storage::RecoveryRequired>()
        .and_then(|error| error.source.clone());
    let mut panel = MigrationPanel::default();
    if let Some(source) = source {
        panel.source = source.display().to_string();
    }
    let app = Recovery {
        error: format!("{error:#}"),
        panel,
    };
    let options =
        crate::desktop_options(egui::ViewportBuilder::default().with_inner_size([880.0, 495.0]));
    eframe::run_native(
        crate::i18n::text("msg.2c0d0a88711047a3"),
        options,
        Box::new(move |cc| {
            crate::ui_fonts::install(&cc.egui_ctx);
            cc.egui_ctx.set_theme(egui::ThemePreference::Dark);
            cc.egui_ctx.global_style_mut(crate::theme::style_scrollbars);
            Ok(Box::new(app))
        }),
    )
}




