use crate::ai_legacy_migration::{self, Applied, Prepared};
use eframe::egui;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};
enum Outcome {
    Preview(Prepared),
    Applied(Applied),
}
#[derive(Default)]
pub struct Manager {
    visible: bool,
    prepared: Option<Prepared>,
    pending: Option<mpsc::Receiver<Result<Outcome, &'static str>>>,
    cancel: Arc<AtomicBool>,
    applying: bool,
    reviewed: bool,
    copy_key: bool,
    confirm: bool,
    error: Option<&'static str>,
    message: Option<(String, bool, std::path::PathBuf)>,
}
impl Manager {
    
    pub fn open(&mut self) {
        self.visible = true;
        if self.pending.is_some() {
            return;
        }
        self.prepared = None;
        self.reviewed = false;
        self.copy_key = false;
        self.confirm = false;
        self.error = None;
        self.message = None;
        let (send, receive) = mpsc::sync_channel(1);
        self.pending = Some(receive);
        std::thread::spawn(move || {
            let _ = send.send(
                ai_legacy_migration::load_preview()
                    .map(Outcome::Preview)
                    .map_err(|_| "msg.2ca43ebc8b65e891"),
            );
        });
    }
    pub fn reset(&mut self) {
        self.cancel.store(true, Ordering::Release);
        self.visible = false;
        self.prepared = None;
        self.confirm = false;
        self.reviewed = false;
        self.copy_key = false;
        if !self.applying {
            self.pending = None;
        }
    }
    pub fn show(&mut self, ctx: &egui::Context) -> bool {
        let mut changed = false;
        if let Some(receiver) = &self.pending {
            match receiver.try_recv() {
                Ok(result) => {
                    self.pending = None;
                    self.applying = false;
                    match result {
                        Ok(Outcome::Preview(prepared)) => self.prepared = Some(prepared),
                        Ok(Outcome::Applied(applied)) => {
                            changed = true;
                            self.message = Some((
                                applied.profile.name,
                                applied.key_copied,
                                applied.backup_directory,
                            ));
                        }
                        Err(error) => self.error = Some(error),
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.pending = None;
                    self.applying = false;
                    self.error = Some("msg.75545684af6dbc24");
                }
                _ => {}
            }
        }
        if !self.visible {
            return changed;
        }
        let mut open = true;
        let mut ask = false;
        let mut cancel = false;
        let mut owner = ctx.viewport_id();
        crate::ui_dialogs::Window::new("msg.352ecfded29aa181")
            .id(egui::Id::new("ai-legacy-migration"))
            .open(&mut open)
            .default_size([960., 540.])
            .show(ctx, |ui| {
                owner = ui.ctx().viewport_id();
                ui.label(crate::i18n::text("msg.bf14bb0ab48d613c"));
                if self.pending.is_some() {
                    ui.spinner();
                }
                if self.applying {
                    ui.label(crate::i18n::text("msg.c4d6301084a13bf2"));
                }
                crate::ui_widgets::error_notification(
                    ui,
                    self.error.map(crate::i18n::text).unwrap_or(""),
                );
                if let Some((name, key_copied, backup_directory)) = &self.message {
                    ui.label(crate::tr_format!(
                        "msg.79e560747927502d",
                        name,
                        if *key_copied {
                            crate::i18n::text("msg.65f3343ef19d89ab")
                        } else {
                            crate::i18n::text("msg.473e7737ad7ad2b1")
                        },
                        backup_directory.display()
                    ));
                }
                if let Some(prepared) = &self.prepared {
                    let columns = if ui.available_width() >= 780. { 2 } else { 1 };
                    crate::ui_widgets::resizable_columns(ui, "ai-migration", columns, |panes| {
                        let ui = &mut panes[0];
                        ui.heading(crate::i18n::text("msg.1770ea4ae6d1db09"));
                        ui.label(&prepared.plan.profile.name);
                        ui.monospace(&prepared.plan.profile.provider_id);
                        ui.label(&prepared.plan.profile.endpoint);
                        ui.monospace(&prepared.plan.model_binding.wire_model_id);
                        ui.monospace(format!("ID: {}", prepared.plan.profile.id));
                        let ui = &mut panes[columns - 1];
                        if columns == 1 {
                            ui.separator();
                        }
                        ui.heading(crate::i18n::text("msg.f66494379185ad46"));
                        ui.label(crate::i18n::text("msg.018dd4d603076c29"));
                        ui.label(crate::i18n::text("msg.062c42dcb8b66c07"));
                        ui.add_enabled_ui(prepared.plan.can_copy_key && cfg!(windows), |ui| {
                            ui.checkbox(
                                &mut self.copy_key,
                                crate::i18n::text("msg.6eb39735a8b44a27"),
                            );
                        });
                        if !prepared.plan.can_copy_key {
                            ui.small(crate::i18n::text("msg.0d64a09c785bad39"));
                        }
                    });
                    ui.checkbox(
                        &mut self.reviewed,
                        crate::i18n::text("msg.03d7481c76619697"),
                    );
                    crate::ui_widgets::right_actions(ui, |ui| {
                        ask = crate::ui_widgets::primary_enabled(
                            ui,
                            crate::i18n::text("msg.81e9892f6c155b70"),
                            self.reviewed && self.pending.is_none(),
                        )
                        .clicked();
                    });
                }
                crate::ui_widgets::right_actions(ui, |ui| {
                    cancel = ui
                        .button(if self.applying {
                            crate::i18n::text("msg.5fa36dd3ac58de72")
                        } else {
                            crate::i18n::text("msg.a7a4033657e89fc9")
                        })
                        .clicked();
                });
            });
        if ask {
            self.confirm = true;
        }
        if self.confirm {
            let mut confirm_open = true;
            let mut allow = false;
            let mut refuse = false;
            crate::ui_dialogs::Window::new("msg.3d31252b9a80c446")
                .id(egui::Id::new("ai-legacy-migration-confirm"))
                .owner(owner)
                .open(&mut confirm_open)
                .modal(true)
                .show(ctx, |ui| {
                    if let Some(prepared) = &self.prepared {
                        ui.label(format!(
                            "{} · {} · {}",
                            prepared.plan.profile.name,
                            prepared.plan.profile.endpoint,
                            prepared.plan.model_binding.wire_model_id
                        ));
                    }
                    ui.label(if self.copy_key {
                        crate::i18n::text("msg.2280956f6bc9d59f")
                    } else {
                        crate::i18n::text("msg.2a22f89867f55f82")
                    });
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        refuse = ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked();

                        allow = crate::ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.3dca9f1c00ac664d"),
                        )
                        .clicked();
                    });
                });
            if allow {
                self.confirm = false;
                if let Some(prepared) = self.prepared.take() {
                    self.cancel = Arc::new(AtomicBool::new(false));
                    let cancel = self.cancel.clone();
                    let copy_key = self.copy_key;
                    let (send, receive) = mpsc::sync_channel(1);
                    self.pending = Some(receive);
                    self.applying = true;
                    std::thread::spawn(move || {
                        let _ = send.send(
                            ai_legacy_migration::apply(prepared, copy_key, &cancel)
                                .map(Outcome::Applied)
                                .map_err(|_| "msg.e1db90ae30d780e8"),
                        );
                    });
                }
            } else if refuse || !confirm_open {
                self.confirm = false;
            }
        }
        if !open || cancel {
            self.reset();
        }
        if self.pending.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        changed
    }
}
