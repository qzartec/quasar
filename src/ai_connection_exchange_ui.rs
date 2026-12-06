use crate::ai_connections::{exchange, ConnectionProfile, ConnectionStore};
use eframe::egui;
use std::sync::mpsc;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
enum PickPurpose {
    Import,
    Export(ConnectionProfile, Vec<String>),
}
enum Outcome {
    Preview(exchange::ImportPreview),
    Imported(ConnectionStore),
    Exported(bool),
}
#[derive(Default)]
enum ExchangeError {
    #[default]
    Empty,
    Phrase(&'static str),
    Picker(String),
    External(String),
}
impl ExchangeError {
    fn display(&self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Phrase(key) => crate::i18n::text(key).to_owned(),
            Self::Picker(error) => {
                crate::i18n::phrase("msg.c6b9df78c0d73c03", &[("error", error.clone())])
            }
            Self::External(error) => error.clone(),
        }
    }
}
#[derive(Default)]
pub(super) struct Manager {
    visible: bool,
    pending: Option<mpsc::Receiver<Result<Outcome, &'static str>>>,
    picker: Option<(
        crate::file_picker_broker::Ticket,
        crate::ui_dialogs::OwnerIdentity,
        PickPurpose,
    )>,
    file_cancel: Option<Arc<AtomicBool>>,
    file_owner: Option<crate::ui_dialogs::OwnerIdentity>,
    preview: Option<exchange::ImportPreview>,
    accepted: bool,
    committing: bool,
    error: ExchangeError,
    message: Option<&'static str>,
}
impl Manager {
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some() || self.picker.is_some()
    }
    
    pub(super) fn reset(&mut self) {
        self.visible = false;
        self.preview = None;
        self.accepted = false;
        if !self.committing {
            self.picker = None;
            if let Some(cancel) = self.file_cancel.take() {
                cancel.store(true, Ordering::Release);
            }
            self.file_owner = None;
            self.pending = None;
        }
    }
    pub(super) fn open_import(
        &mut self,
        ctx: &egui::Context,
        owner: egui::ViewportId,
        broker: &mut crate::file_picker_broker::Broker,
    ) {
        if self.busy() {
            return;
        }
        self.visible = true;
        self.preview = None;
        self.accepted = false;
        self.error = ExchangeError::Empty;
        self.message = None;
        self.start_picker(ctx, owner, broker, PickPurpose::Import);
    }
    pub(super) fn export(
        &mut self,
        ctx: &egui::Context,
        owner: egui::ViewportId,
        broker: &mut crate::file_picker_broker::Broker,
        profile: ConnectionProfile,
        models: Vec<String>,
    ) {
        if self.busy() {
            return;
        }
        self.visible = true;
        self.error = ExchangeError::Empty;
        self.message = None;
        self.start_picker(ctx, owner, broker, PickPurpose::Export(profile, models));
    }
    fn start_picker(
        &mut self,
        ctx: &egui::Context,
        viewport: egui::ViewportId,
        broker: &mut crate::file_picker_broker::Broker,
        purpose: PickPurpose,
    ) {
        let Some(owner) = crate::ui_dialogs::owner_identity(ctx, viewport) else {
            self.error = ExchangeError::Phrase("msg.cc993a7d4be5ccd4");
            return;
        };
        broker.activate_owner(owner);
        let export = matches!(&purpose, PickPurpose::Export(..));
        let request = crate::file_picker::Request {
            id: egui::Id::new("ai-connection-exchange-picker"),
            owner: viewport,
            title: Some(if export {
                "msg.6abb8a3f6e87fae0"
            } else {
                "msg.cefa01e832d5bb1f"
            }),
            mode: if export {
                crate::file_picker::Mode::SaveFile
            } else {
                crate::file_picker::Mode::OpenFile
            },
            directory: directories::BaseDirs::new()
                .map(|dirs| dirs.home_dir().to_path_buf())
                .unwrap_or_default(),
            suggested_name: if export {
                "providers.json".into()
            } else {
                Default::default()
            },
            filters: vec![crate::file_picker::Filter {
                label: "JSON",
                extensions: vec!["json".into()],
            }],
        };
        match broker.client().submit(request, owner) {
            Ok(ticket) => self.picker = Some((ticket, owner, purpose)),
            Err(_) => self.error = ExchangeError::Phrase("msg.cc993a7d4be5ccd4"),
        }
    }
    fn poll_picker(&mut self, ctx: &egui::Context) {
        let Some((ticket, _, _)) = &self.picker else {
            return;
        };
        let Some(result) = ticket.try_take() else {
            return;
        };
        let Some((_, owner, purpose)) = self.picker.take() else {
            return;
        };
        if !self.visible || !crate::ui_dialogs::owner_identity_live(ctx, owner) {
            return;
        }
        let (path, overwrite_confirmed) = match result {
            crate::file_picker_broker::Reply::Selected(value) => {
                (value.paths.into_iter().next(), value.overwrite_confirmed)
            }
            crate::file_picker_broker::Reply::Cancelled => (None, false),
            crate::file_picker_broker::Reply::Failed(error) => {
                self.error = ExchangeError::Picker(error.to_string());
                (None, false)
            }
        };
        let Some(path) = path else {
            return;
        };
        let (send, receive) = mpsc::sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let repaint = ctx.clone();
        let spawn = std::thread::Builder::new()
            .name("ai-exchange-file".into())
            .spawn(move || {
                let importing = matches!(&purpose, PickPurpose::Import);
                let result = (|| -> anyhow::Result<Outcome> {
                    if worker_cancel.load(Ordering::Acquire) {
                        return Ok(Outcome::Exported(false));
                    }
                    match purpose {
                        PickPurpose::Import => {
                            use std::io::Read;
                            let mut bytes = zeroize::Zeroizing::new(Vec::new());
                            std::fs::File::open(path)?
                                .take(1024 * 1024 + 1)
                                .read_to_end(&mut bytes)?;
                            if worker_cancel.load(Ordering::Acquire) {
                                return Ok(Outcome::Exported(false));
                            }
                            let store = ConnectionStore::load()?;
                            Ok(Outcome::Preview(exchange::preview_import(&bytes, &store)?))
                        }
                        PickPurpose::Export(profile, models) => {
                            let bytes = exchange::export_provider(&profile, &models)?;
                            if worker_cancel.load(Ordering::Acquire) {
                                return Ok(Outcome::Exported(false));
                            }
                            if overwrite_confirmed {
                                crate::export_file::write(&path, &bytes)?;
                            } else {
                                use std::io::Write;
                                let mut file = tempfile::NamedTempFile::new_in(
                                    path.parent().unwrap_or_else(|| std::path::Path::new(".")),
                                )?;
                                file.write_all(&bytes)?;
                                file.as_file().sync_all()?;
                                file.persist_noclobber(&path).map_err(|error| error.error)?;
                                crate::export_file::success();
                            }
                            Ok(Outcome::Exported(true))
                        }
                    }
                })();
                let _ = send.send(result.map_err(|_| {
                    if importing {
                        "msg.cc46fd6f0095f759"
                    } else {
                        "msg.92ddaa07ac1d44c6"
                    }
                }));
                repaint.request_repaint();
            });
        match spawn {
            Ok(_) => {
                self.pending = Some(receive);
                self.file_cancel = Some(cancel);
                self.file_owner = Some(owner);
            }
            Err(error) => self.error = ExchangeError::External(error.to_string()),
        }
    }
    pub(super) fn show(&mut self, ctx: &egui::Context) -> Option<ConnectionStore> {
        self.poll_picker(ctx);
        if self
            .file_owner
            .is_some_and(|owner| !crate::ui_dialogs::owner_identity_live(ctx, owner))
        {
            if let Some(cancel) = self.file_cancel.take() {
                cancel.store(true, Ordering::Release);
            }
            self.file_owner = None;
            if !self.committing {
                self.pending = None;
            }
        }
        let mut imported = None;
        if let Some(receiver) = &self.pending {
            match receiver.try_recv() {
                Ok(result) => {
                    self.pending = None;
                    self.file_cancel = None;
                    self.file_owner = None;
                    self.committing = false;
                    match result {
                        Ok(Outcome::Preview(preview)) => {
                            self.preview = Some(preview);
                            self.accepted = false;
                        }
                        Ok(Outcome::Imported(store)) => {
                            imported = Some(store);
                            self.preview = None;
                            self.accepted = false;
                            self.message = Some("msg.29b8ea48d23296dd");
                        }
                        Ok(Outcome::Exported(saved)) => {
                            self.message = Some(if saved {
                                "msg.d974d1e897f227da"
                            } else {
                                "msg.1616141d5176dcae"
                            })
                        }
                        Err(error) => self.error = ExchangeError::Phrase(error),
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.pending = None;
                    self.file_cancel = None;
                    self.file_owner = None;
                    self.committing = false;
                    self.error = ExchangeError::Phrase("msg.a1a2a32999f489aa");
                }
                _ => {}
            }
        }
        if !self.visible {
            return imported;
        }
        let mut open = true;
        let mut apply = false;
        let mut cancel = false;
        crate::ui_dialogs::Window::new("msg.34640162403cce0b")
            .id(egui::Id::new("ai-declarative-exchange"))
            .open(&mut open)
            .default_size([960., 540.])
            .show(ctx, |ui| {
                ui.label(crate::i18n::text("msg.88a4042aed3cf692"));
                if self.pending.is_some() {
                    ui.spinner();
                }
                if self.committing {
                    ui.label(crate::i18n::text("msg.ac4b2c05216b919a"));
                }
                crate::ui_widgets::error_notification(ui, self.error.display());
                if let Some(message) = self.message {
                    ui.label(crate::i18n::text(message));
                }
                if let Some(preview) = &self.preview {
                    ui.vertical(|ui| {
                            let columns = if ui.available_width() >= 780. { 2 } else { 1 };
                            crate::ui_widgets::resizable_columns(
                                ui,
                                "ai-import-preview",
                                columns,
                                |panes| {
                                    for (index, provider) in
                                        preview.document.providers.iter().enumerate()
                                    {
                                        let ui = &mut panes[index % columns];
                                        ui.push_id(index, |ui| {
                                            ui.group(|ui| {
                                                ui.heading(&provider.name);
                                                ui.label(format!(
                                                    "{} · {} · {}",
                                                    provider.endpoint,
                                                    provider.protocol.as_str(),
                                                    super::auth_label(&provider.auth)
                                                ));
                                                ui.collapsing(
                                                    crate::tr_format!(
                                                        "msg.3008cf6384c931ad",
                                                        provider.models.len()
                                                    ),
                                                    |ui| {
                                                        for id in &provider.models {
                                                            ui.monospace(id);
                                                        }
                                                    },
                                                );
                                            });
                                        });
                                    }
                                },
                            );
                        });
                    ui.checkbox(
                        &mut self.accepted,
                        crate::i18n::text("msg.847ffb9513291f42"),
                    );
                    crate::ui_widgets::right_actions(ui, |ui| {
                        cancel = ui
                            .add_enabled(
                                !self.committing,
                                egui::Button::new(crate::i18n::text("msg.8fbe9b75cbdfbfa6")),
                            )
                            .clicked();
                        apply = crate::ui_widgets::primary_enabled(
                            ui,
                            crate::i18n::text("msg.9999aa152050dea7"),
                            self.accepted && self.pending.is_none(),
                        )
                        .clicked();
                    });
                }
            });
        if apply {
            if let Some(preview) = self.preview.take() {
                let (send, receive) = mpsc::sync_channel(1);
                self.pending = Some(receive);
                self.committing = true;
                std::thread::spawn(move || {
                    let _ = send.send(
                        exchange::apply_reviewed_import(&preview)
                            .map(Outcome::Imported)
                            .map_err(|_| "msg.8df56417c0e8810c"),
                    );
                });
            }
        }
        if !open || cancel {
            self.visible = false;
            self.preview = None;
            self.accepted = false;
            if !self.committing {
                self.picker = None;
                if let Some(cancel) = self.file_cancel.take() {
                    cancel.store(true, Ordering::Release);
                }
                self.file_owner = None;
                self.pending = None;
            }
        }
        if self.pending.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        imported
    }
}
