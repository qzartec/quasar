use super::*;

pub(crate) fn factor_paths(inputs: &[String; 2]) -> Vec<PathBuf> {
    inputs.iter().map(|input| input.trim()).filter(|input| !input.is_empty())
        .map(PathBuf::from).collect()
}

pub(crate) fn transfer_factor_fields(
    ui: &mut egui::Ui,
    inputs: &mut [String; 2],
    min_caption_width: f32,
) {
    factor_fields(ui, "msg.cee5422289290e2b", inputs, min_caption_width);
}

fn factor_fields(
    ui: &mut egui::Ui,
    label: &str,
    [first, second]: &mut [String; 2],
    min_caption_width: f32,
) {
    let first_label = crate::i18n::text(label);
    let second_label = crate::i18n::text("msg.d0e36d5fc2f8a3d0");
    let caption_width = crate::ui_widgets::measure_caption_width(ui, &[first_label, second_label])
        .max(min_caption_width);
    for (text, input) in [(first_label, first), (second_label, second)] {
        crate::ui_widgets::connection_field_with_width(ui, text, caption_width, |ui| {
            ui.add(egui::TextEdit::singleline(input).desired_width(f32::INFINITY));
        });
    }
}

fn path_edit_with_browse(
    ui: &mut egui::Ui,
    input: &mut String,
    target: FactorPathTarget,
    save_mode: bool,
    can_browse: bool,
    picker_request: &mut Option<(FactorPathTarget, bool, egui::ViewportId)>,
) {
    if can_browse {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let tooltip = crate::i18n::text(if save_mode {
                "msg.c55183cb0aa97161"
            } else {
                "msg.cf7f568bb37d5fa5"
            });
            if crate::ui_widgets::icon_button(
                ui,
                crate::ui_widgets::Icon::Folder,
                tooltip,
                false,
                true,
            )
            .clicked()
            {
                *picker_request = Some((target, save_mode, ui.ctx().viewport_id()));
            }
            ui.add(egui::TextEdit::singleline(input).desired_width(f32::INFINITY));
        });
    } else {
        ui.add(egui::TextEdit::singleline(input).desired_width(f32::INFINITY));
    }
}

fn factor_fields_with_browse(
    ui: &mut egui::Ui,
    label: &str,
    [first, second]: &mut [String; 2],
    targets: [FactorPathTarget; 2],
    can_browse: bool,
    picker_request: &mut Option<(FactorPathTarget, bool, egui::ViewportId)>,
) {
    let first_label = crate::i18n::text(label);
    let second_label = crate::i18n::text("msg.d0e36d5fc2f8a3d0");
    let caption_width = crate::ui_widgets::measure_caption_width(ui, &[first_label, second_label]);
    for ((text, input), target) in [(first_label, first), (second_label, second)]
        .into_iter()
        .zip(targets)
    {
        crate::ui_widgets::connection_field_with_width(ui, text, caption_width, |ui| {
            path_edit_with_browse(ui, input, target, false, can_browse, picker_request);
        });
    }
}

const PASSWORD_CAPTIONS: [&str; 5] = [
    "msg.558c9165c7015dcd",
    "msg.975a3cdb9178d43e",
    "msg.fb22627cf996c16b",
    "msg.fbb75ea4f1f3e76c",
    "msg.3e315e887c83ff8a",
];

fn password_caption_width(ui: &egui::Ui) -> f32 {
    PASSWORD_CAPTIONS
        .iter()
        .map(|key| {
            ui.painter()
                .layout_no_wrap(
                    crate::i18n::text(*key).to_owned(),
                    egui::TextStyle::Body.resolve(ui.style()),
                    ui.visuals().text_color(),
                )
                .size()
                .x
        })
        .fold(0_f32, f32::max)
}

fn password_row(
    ui: &mut egui::Ui,
    caption_width: f32,
    right_edge: f32,
    caption: &str,
    input: impl FnOnce(&mut egui::Ui, f32) -> egui::Response,
) -> egui::Response {
    ui.horizontal(|ui| {
        ui.set_max_width((right_edge - ui.max_rect().left()).max(0.));
        ui.spacing_mut().item_spacing.x = crate::ui_widgets::GAP;
        ui.allocate_ui_with_layout(
            egui::vec2(caption_width, 28.),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_width(caption_width);
                crate::ui_widgets::field_label(ui, caption);
            },
        );
        let width = ui.available_width().max(crate::ui_widgets::CONTROL);
        
        let response = input(ui, width);
        
        response
    })
    .inner
}













impl Manager {
    pub(crate) fn window_id(&self) -> egui::Id {
        egui::Id::new(if self.is_unlocked() {
            "vault-window-unlocked"
        } else {
            "vault-window-locked"
        })
    }

    

    pub(crate) fn show_for_owner(
        &mut self,
        ctx: &egui::Context,
        profiles: &[Session],
        owner: egui::ViewportId,
    ) {
        self.show_for_owner_with_broker(ctx, profiles, owner, None);
    }

    pub(crate) fn show_for_owner_with_broker(
        &mut self,
        ctx: &egui::Context,
        profiles: &[Session],
        owner: egui::ViewportId,
        broker: Option<&mut crate::file_picker_broker::Broker>,
    ) {
        
        if let Some((ticket, picker_owner, target)) = &self.factor_picker {
            if let Some(reply) = ticket.try_take() {
                if crate::ui_dialogs::owner_identity_live(ctx, *picker_owner) {
                    match reply {
                        crate::file_picker_broker::Reply::Selected(selection) => {
                            if let Some(path) = selection.paths.into_iter().next() {
                                let text = path.display().to_string();
                                *self.factor_target_mut(*target) = text;
                            }
                        }
                        crate::file_picker_broker::Reply::Failed(error) => {
                            self.error = crate::i18n::phrase(
                                "msg.c6b9df78c0d73c03",
                                &[("error", error.to_string())],
                            );
                        }
                        crate::file_picker_broker::Reply::Cancelled => {}
                    }
                }
                self.factor_picker = None;
            }
        }
        if let Some(notice) = self.notice.take() {
            crate::ui_widgets::success_notification(ctx, notice);
        }
        if let Some(password) = self.copy_ready.take() {
            if self.clipboard.copy(ctx, password).is_err() {
                self.error = crate::i18n::text("msg.6354957ab37ef884").into();
            }
        }
        self.vault_store_confirmation(ctx);
        self.vault_key_migration_confirmation(ctx);
        if let Some(reply) = &self.ssh_store_reply {
            match reply.try_recv() {
                Ok(accepted) => {
                    if accepted {
                        self.credentials.zeroize();
                    }
                    self.ssh_store_reply = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.ssh_store_reply = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if !self.visible {
            self.focus_password = true;
            self.auto_unlock_checked = false;
            self.settings_checked = false;
            self.keep_open_on_unlock = false;
            self.factor_picker = None;
            return;
        }
        let can_browse = broker.is_some() && self.factor_picker.is_none();
        let mut picker_request: Option<(FactorPathTarget, bool, egui::ViewportId)> = None;
        let unlocked = self.state.unlocked;
        if self.allow_auto_unlock && !unlocked && !self.auto_unlock_checked && !self.busy {
            self.auto_unlock_checked = true;
            if matches!(self.state.location, VaultLocation::Present) {
                self.auto_unlock_pending = self.submit(Command::TryAutoUnlock);
            }
        }
        if self.auto_unlock_pending
            || (!unlocked && !self.auto_unlock_checked && self.allow_auto_unlock && self.busy)
            || (!unlocked && matches!(self.state.location, VaultLocation::Unknown) && self.busy)
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(25));
            return;
        }
        if unlocked && !self.settings_checked && !self.busy {
            self.settings_checked = true;
            if self.allow_auto_unlock && self.error.is_empty() {
                self.submit(Command::RefreshRemembered);
            }
        }
        let mut open = true;
        let mut close_requested = false;
        let embedded_cancel = !unlocked
            && ctx.embed_viewports()
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        let window = crate::ui_dialogs::Window::new("msg.860617d56d94edd8");
        let width = if unlocked { 960. } else { 520. };
        let available_height = ctx.screen_rect().height();
        let measured_height = ctx
            .data(|data| data.get_temp::<f32>(egui::Id::new("vault-content-height")))
            .unwrap_or(0.0);
        let content_overflows = unlocked && measured_height > (available_height - 56.0).max(0.0);
        let body_scroll =
            available_height < if unlocked { 580. } else { 430. } || content_overflows;
        let window = if body_scroll {
            window.default_size([width, available_height])
        } else {
            window.default_width(width)
        };
        
        window
            .collapsible(false)
            .owner(owner)
            .owner_modal(!unlocked)
            .open(&mut open)
            .id(self.window_id())
            .resizable(true)
            .body_scroll(body_scroll)
            .show(ctx, |ui| {
                if unlocked {
                    ui.heading(crate::i18n::text("msg.3e23c9d59f3f62a3"));
                    ui.separator();
                    self.vault_activity_error(ui);
                    if self.state.pending_factor_cleanup {
                        ui.label(crate::i18n::text("msg.351987c4ebc67679"));
                        ui.horizontal_wrapped(|ui| {
                            if crate::ui_widgets::primary_enabled(
                                ui, crate::i18n::text("msg.5189135a6110bd31"), self.available(),
                            ).clicked() {
                                self.submit(Command::RetryFactorCleanup);
                            }
                            if ui
                                .add_enabled(
                                    self.available(),
                                    egui::Button::new(crate::i18n::text("msg.beb186a353de74f4")),
                                )
                                .clicked()
                            {
                                self.forget_cleanup_confirm = true;
                            }
                        });
                    }
                    ui.scope(|ui| {
                        if ui.available_width() >= 760. {
                            crate::ui_widgets::resizable_columns(ui, "vault", 2, |columns| {
                                self.vault_unlocked_controls(
                                    &mut columns[0],
                                    profiles,
                                    can_browse,
                                    &mut picker_request,
                                );
                                self.vault_saved_records(&mut columns[1]);
                            });
                        } else {
                            self.vault_unlocked_controls(ui, profiles, can_browse, &mut picker_request);
                            ui.separator();
                            self.vault_saved_records(ui);
                        }
                    });
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        let lock = ui.button(crate::i18n::text("msg.6ca68541c3a9208f"));
                        
                        if lock.clicked() {
                            self.lock();
                            close_requested = true;
                        }
                        if ui
                            .button(crate::i18n::text("msg.a7a4033657e89fc9"))
                            .clicked()
                        {
                            close_requested = true;
                        }
                    });
                    if !close_requested {
                        self.vault_delete_confirmation(ui.ctx());
                        self.vault_password_confirmation(ui.ctx());
                        self.vault_protect_confirmation(ui.ctx());
                        self.vault_forget_cleanup_confirmation(ui.ctx());
                    }
                } else {
                    let create = matches!(self.state.location, VaultLocation::Missing);
                    let readable = self.state.inspection_error().is_empty();
                    let mut enter = false;
                    ui.scope(|ui| {
                        if !readable {
                            ui.add(egui::Label::new(
                                egui::RichText::new(self.state.inspection_error())
                                    .color(ui.visuals().error_fg_color),
                            ).wrap());
                        }
                        if readable {
                            ui.label(crate::i18n::text("msg.71bab099884dc06d"));
                            let password_id = egui::Id::new("vault-master-password-input");
                            let password_focused = ui.memory(|memory| memory.has_focus(password_id));
                            let enter_pressed = ui.input(|input| input.key_pressed(egui::Key::Enter));
                            let password_hint = if self.remembered_for_factors {
                                "msg.5f6e840c821afc25"
                            } else {
                                "msg.5b2cb1425470711a"
                            };
                            let response = ui.add(
                                egui::TextEdit::singleline(&mut self.master)
                                    .id(password_id)
                                    .password(true)
                                    .hint_text(crate::i18n::text(password_hint))
                                    .desired_width(f32::INFINITY),
                            );
                            enter = enter_pressed
                                && (password_focused
                                    || response.has_focus()
                                    || response.lost_focus()
                                    || !ui.memory(|memory| memory.focused().is_some()));
                            if self.focus_password && response.enabled() {
                                response.request_focus();
                                if response.has_focus() && ui.input(|input| input.raw.focused) {
                                    self.focus_password = false;
                                }
                            } else if response.enabled()
                                && ui.input(|input| input.raw.focused)
                                && !ui.memory(|memory| memory.focused().is_some())
                            {
                                response.request_focus();
                            }
                            
                            if create {
                                let confirmation = ui.add(
                                    egui::TextEdit::singleline(&mut self.confirmation)
                                        .password(true)
                                        .hint_text(crate::i18n::text("msg.8d193c070b9588ec"))
                                        .desired_width(f32::INFINITY),
                                );
                                
                                enter |= enter_pressed && (confirmation.has_focus() || confirmation.lost_focus());
                            }
                            if enter && self.master.is_empty() && !self.remembered_for_factors {
                                response.request_focus();
                            }
                            if self.remembered_for_factors && self.master.is_empty() {
                                let mut checked = true;
                                ui.add_enabled(
                                    false,
                                    egui::Checkbox::new(
                                        &mut checked,
                                        crate::i18n::text("msg.973ce73e539546e5"),
                                    ),
                                );
                            } else {
                                ui.add_enabled(
                                    !self.busy && super::master_keyring::supported(),
                                    egui::Checkbox::new(
                                        &mut self.remember_on_unlock,
                                        crate::i18n::text("msg.973ce73e539546e5"),
                                    ),
                                );
                            }
                        }
                        if self.state.key_files {
                            ui.add_enabled_ui(readable, |ui| {
                                let primary_label = crate::i18n::text("msg.cee5422289290e2b");
                                let second_label = crate::i18n::text("msg.6e77a6dfddad5213");
                                #[cfg(target_os = "linux")]
                                let pin_label = crate::i18n::text("msg.e50700999ab433a8");
                                #[cfg(target_os = "linux")]
                                let caption_width = crate::ui_widgets::measure_caption_width(
                                    ui,
                                    &[primary_label, second_label, pin_label],
                                );
                                #[cfg(not(target_os = "linux"))]
                                let caption_width = crate::ui_widgets::measure_caption_width(
                                    ui,
                                    &[primary_label, second_label],
                                );
                                crate::ui_widgets::connection_field_with_width(
                                    ui,
                                    primary_label,
                                    caption_width,
                                    |ui| {
                                        path_edit_with_browse(
                                            ui,
                                            &mut self.key_file_input,
                                            FactorPathTarget::UnlockPrimary,
                                            false,
                                            can_browse,
                                            &mut picker_request,
                                        );
                                    },
                                );
                                crate::ui_widgets::connection_field_with_width(
                                    ui,
                                    second_label,
                                    caption_width,
                                    |ui| {
                                        path_edit_with_browse(
                                            ui,
                                            &mut self.second_share_input,
                                            FactorPathTarget::UnlockSecond,
                                            false,
                                            can_browse,
                                            &mut picker_request,
                                        );
                                    },
                                );
                                #[cfg(target_os = "linux")]
                                crate::ui_widgets::connection_field_with_width(
                                    ui,
                                    pin_label,
                                    caption_width,
                                    |ui| {
                                        ui.add(
                                            egui::TextEdit::singleline(&mut *self.smartcard_pin)
                                                .password(true)
                                                .desired_width(f32::INFINITY),
                                        );
                                    },
                                );
                            });
                        }
                        self.vault_policy(ui);
                        self.vault_activity_error(ui);
                    });
                    let valid = !self.busy
                        && readable
                        && if create {
                            !self.master.is_empty() && self.master == self.confirmation
                        } else {
                            (!self.master.is_empty() || self.remembered_for_factors)
                                && (!self.state.key_files || !self.key_file_input.trim().is_empty())
                        };
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if ui.button(crate::i18n::text("msg.8fbe9b75cbdfbfa6")).clicked() {
                            close_requested = true;
                        }
                        if !readable {
                            if self.state.backup_available
                                && ui
                                    .add_enabled(
                                        !self.busy,
                                        egui::Button::new(crate::i18n::text("msg.d5ca36909d7604f8")),
                                    )
                                    .clicked()
                            {
                                self.restore_backup_confirm = true;
                            }
                            if crate::ui_widgets::primary_enabled(
                                ui,
                                crate::i18n::text("msg.5189135a6110bd31"),
                                !self.busy,
                            ).clicked() {
                                self.submit(Command::Status);
                            }
                        } else if ui
                            .add_enabled(
                                valid,
                                crate::ui_widgets::primary_button(
                                    ui,
                                    if create {
                                        crate::i18n::text("msg.131a1af1b6c122fc")
                                    } else {
                                        crate::i18n::text("msg.c57a3d4ad3156de6")
                                    },
                                )
                                .shortcut_text("Enter"),
                            )
                            .on_hover_text(crate::i18n::text("msg.faf9402c02973e02"))
                            .clicked()
                            || (enter && valid)
                        {
                            let remember = self.remember_on_unlock && !self.master.is_empty();
                            let password = Zeroizing::new(std::mem::take(&mut self.master));
                            let pin = std::mem::replace(
                                &mut self.smartcard_pin,
                                Zeroizing::new(String::new()),
                            );
                            self.confirmation.zeroize();
                            self.submit(if create {
                                Command::Create(password, remember)
                            } else if self.state.key_files {
                                let mut paths = vec![PathBuf::from(self.key_file_input.trim())];
                                if !self.second_share_input.trim().is_empty() {
                                    paths.push(PathBuf::from(self.second_share_input.trim()));
                                }
                                if pin.is_empty() {
                                    Command::UnlockWithFiles(password, paths, remember)
                                } else {
                                    Command::UnlockWithFilesPin(password, paths, remember, pin)
                                }
                            } else {
                                Command::Unlock(password, remember)
                            });
                        }
                    });
                    if !close_requested {
                        self.vault_restore_backup_confirmation(ui.ctx());
                    }
                }
                let content_height = ui.min_rect().height();
                let next_overflows = unlocked && content_height > (available_height - 56.0).max(0.0);
                ui.ctx().data_mut(|data| {
                    data.insert_temp(egui::Id::new("vault-content-height"), content_height);
                });
                if next_overflows != content_overflows {
                    ui.ctx().request_repaint();
                }
            });
        if close_requested || embedded_cancel {
            open = false;
        }
        if !open {
            if !self.state.unlocked && self.has_pending_writes() {
                crate::ui_widgets::notify(
                    ctx,
                    egui::Id::new("vault-pending-save-cancelled"),
                    crate::i18n::text("msg.3ffacd251fce75e2"),
                );
            }
            self.close_window();
        }
        self.visible = open;
        if let Some((target, save_mode, viewport)) = picker_request.filter(|_| self.visible) {
            if let (Some(picker_owner), Some(broker)) =
                (crate::ui_dialogs::owner_identity(ctx, viewport), broker)
            {
                broker.activate_owner(picker_owner);
                let current = self.factor_target_mut(target).trim().to_owned();
                let current_path = PathBuf::from(&current);
                let directory = current_path
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty() && p.is_dir())
                    .map(Path::to_path_buf)
                    .or_else(|| {
                        directories::BaseDirs::new().map(|dirs| dirs.home_dir().to_path_buf())
                    })
                    .unwrap_or_default();
                let suggested_name = if save_mode {
                    current_path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("vault.key")
                        .to_owned()
                } else {
                    String::new()
                };
                let request = crate::file_picker::Request {
                    id: egui::Id::new("vault-factor-file-picker"),
                    owner: viewport,
                    title: Some(if save_mode {
                        "msg.c55183cb0aa97161"
                    } else {
                        "msg.cf7f568bb37d5fa5"
                    }),
                    mode: if save_mode {
                        crate::file_picker::Mode::SaveFile
                    } else {
                        crate::file_picker::Mode::OpenFile
                    },
                    directory,
                    suggested_name: suggested_name.into(),
                    filters: Vec::new(),
                };
                match broker.client().submit(request, picker_owner) {
                    Ok(ticket) => {
                        self.factor_picker = Some((ticket, picker_owner, target));
                    }
                    Err(_) => {
                        self.error = crate::i18n::text("msg.cc993a7d4be5ccd4").into();
                    }
                }
            }
        }
    }

    fn factor_target_mut(&mut self, target: FactorPathTarget) -> &mut String {
        match target {
            FactorPathTarget::UnlockPrimary => &mut self.key_file_input,
            FactorPathTarget::UnlockSecond => &mut self.second_share_input,
            FactorPathTarget::RememberFirst => &mut self.remember_factors[0],
            FactorPathTarget::RememberSecond => &mut self.remember_factors[1],
            FactorPathTarget::CurrentFirst => &mut self.current_factors[0],
            FactorPathTarget::CurrentSecond => &mut self.current_factors[1],
            FactorPathTarget::OtherFirst => &mut self.other_factors[0],
            FactorPathTarget::OtherSecond => &mut self.other_factors[1],
            FactorPathTarget::NewPrimary => &mut self.new_key_file,
            FactorPathTarget::NewRecovery => &mut self.recovery_file,
            FactorPathTarget::NewExtra0 => &mut self.extra_recovery_files[0],
            FactorPathTarget::NewExtra1 => &mut self.extra_recovery_files[1],
        }
    }

    pub(crate) fn close_window(&mut self) {
        self.cancel_pending_requests();
        self.clear_fields();
        self.key_file_input.clear();
        self.second_share_input.clear();
        self.new_key_file.clear();
        self.recovery_file.clear();
        self.extra_recovery_files.iter_mut().for_each(String::clear);
        self.hardware_key.clear();
        self.auto_unlock_checked = false;
        self.settings_checked = false;
        self.keep_open_on_unlock = false;
        self.visible = false;
    }

    fn vault_store_confirmation(&mut self, ctx: &egui::Context) {
        let Some(request) = self.store_requests.front() else { return };
        if ctx.embed_viewports()
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.resolve_store_request(false);
            return;
        }
        let mut open = true;
        let mut cancel = false;
        let mut confirm = false;
        crate::ui_dialogs::Window::new("msg.4c8e9dcca24f4cd5")
            .id(egui::Id::new("vault-merge-credentials"))
            .modal(true)
            .open(&mut open)
            .default_size(egui::vec2(460., 180.))
            .show(ctx, |ui| {
                ui.add(egui::Label::new(&request.record.label).wrap());
                ui.label(crate::i18n::text("msg.4ddd714aae2433e6"));
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    cancel = ui.button(crate::i18n::text("msg.8fbe9b75cbdfbfa6")).clicked();
                    confirm = crate::ui_widgets::primary_enabled(
                        ui, crate::i18n::text("msg.27bca309f5f89bc6"),
                        !self.worker_dead && !self.locking,
                    ).clicked();
                });
            });
        if !open || cancel || confirm {
            self.resolve_store_request(open && !cancel && confirm);
        }
    }

    fn vault_delete_confirmation(&mut self, ctx: &egui::Context) {
        let Some(request) = self.delete.clone() else { return };
        let field_label = match &request {
            DeleteRequest::Field(key, field) => Some(field.label(key)),
            _ => None,
        };
        let (dialog_id, message, label, command) = match request {
            DeleteRequest::Credential(key) => {
                let label = self.state.entries.iter().find(|record| record.key == key)
                    .map(|record| record.label.clone());
                ("vault-delete-credential", "msg.f578e10494ff0328", label, Command::Remove(key))
            }
            DeleteRequest::Field(key, field) => {
                let label = self.state.entries.iter().find(|record| record.key == key)
                    .map(|record| record.label.clone());
                ("vault-clear-field", "msg.e595a01b6d4f3b7b", label, Command::ClearField(key, field))
            }
            DeleteRequest::Certificate(id) => {
                let label = self.state.ssh_certificates.iter().find(|item| item.id == id)
                    .map(|item| item.display_name().to_owned());
                ("vault-delete-certificate", "msg.f84107309115b393", label, Command::RemoveSshCertificate(id))
            }
        };
        let Some(label) = label else {
            self.delete = None;
            return;
        };
        let mut open = true;
        let mut confirm = false;
        let mut cancel = false;
        let (title, action) = if field_label.is_some() {
            ("msg.bf8154ff44d0fc4f", "msg.8965271d3c97c79d")
        } else {
            ("msg.5ee9ed6ac78faa73", "msg.5f3a315499cbb8cf")
        };
        crate::ui_dialogs::Window::new(title)
            .id(egui::Id::new(dialog_id))
            .modal(true)
            .collapsible(false)
            .resizable(true)
            .open(&mut open)
            .default_width(460.)
            .show(ctx, |ui| {
                ui.add(egui::Label::new(label).wrap());
                if let Some(field_label) = field_label {
                    ui.label(field_label);
                }
                ui.label(crate::i18n::text(message));
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    cancel = ui.button(crate::i18n::text("msg.8fbe9b75cbdfbfa6")).clicked();
                    confirm = crate::ui_widgets::primary_enabled(
                        ui, crate::i18n::text(action), self.available(),
                    ).clicked();
                });
            });
        if !open || cancel || (confirm && self.submit(command)) {
            self.delete = None;
        }
    }
    fn vault_activity_error(&mut self, ui: &mut egui::Ui) {
        if self.busy {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(crate::i18n::text("msg.79e1b445ed55f476"));
            });
        }
        if self.state.inspection_error().is_empty() {
            crate::ui_widgets::error_notification(ui, &self.error);
        }
        let mut dismissed = Vec::new();
        let mut retry_key = None;
        let available = self.available();
        for (key, (label, error, retry)) in &self.write_errors {
            ui.group(|ui| {
                ui.horizontal(|ui| {
                    ui.label(label);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if crate::ui_widgets::icon_button(
                            ui,
                            crate::ui_widgets::Icon::Close,
                            crate::i18n::text("msg.4fd65ea80ba41d12"),
                            false,
                            true,
                        )
                        .clicked()
                        {
                            dismissed.push(key.clone());
                        }
                        if retry.is_some()
                            && crate::ui_widgets::primary_enabled(
                                ui,
                                crate::i18n::text("msg.5189135a6110bd31"),
                                available,
                            )
                            .clicked()
                        {
                            retry_key = Some(key.clone());
                        }
                    });
                });
                crate::ui_widgets::error_notification(ui, error);
            });
        }
        for key in dismissed {
            self.write_errors.remove(&key);
        }
        if let Some(key) = retry_key {
            if let Some((_, _, Some(retry))) = self.write_errors.remove(&key) {
                match retry {
                    RetryWrite::Put(record) => {
                        self.submit(Command::Put(record));
                    }
                    RetryWrite::ReplaceKey { old_key, record } => {
                        self.submit(Command::ReplaceKey { old_key, record });
                    }
                }
            }
        }
    }
    fn vault_policy(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.with_layout(
                egui::Layout::right_to_left(egui::Align::Min).with_main_wrap(true),
                |ui| {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(crate::i18n::text("msg.bf3f8d3c79ac8581"))
                                .small()
                                .italics(),
                        )
                        .wrap(),
                    );
                },
            );
        });
    }
    fn vault_unlocked_controls(
        &mut self,
        ui: &mut egui::Ui,
        profiles: &[Session],
        can_browse: bool,
        picker_request: &mut Option<(FactorPathTarget, bool, egui::ViewportId)>,
    ) {
        let password_right_edge = ui.max_rect().right();
        ui.heading(crate::i18n::text("msg.ffecc533e896383d"));
        self.vault_policy(ui);
        self.vault_remember_controls(ui, password_right_edge, can_browse, picker_request);
        ui.separator();
        self.vault_protection_controls(ui, password_right_edge, can_browse, picker_request);
        ui.separator();
        egui::CollapsingHeader::new(crate::i18n::text("msg.4c8e9dcca24f4cd5"))
            .default_open(true)
            .show(ui, |ui| {
                let profile_name = self.selected_credential_profile(profiles).map(|profile| profile.name.as_str());
                let old = self.selected_profile.clone();
                ui.add_enabled_ui(!self.busy && !profiles.is_empty(), |ui| {
                    egui::ComboBox::from_id_salt("vault-profile")
                        .width(ui.available_width())
                        .selected_text(
                            profile_name.unwrap_or(crate::i18n::text("msg.735a6417216f49c1")),
                        )
                        .show_ui(ui, |ui| {
                            for profile in profiles {
                                ui.selectable_value(
                                    &mut self.selected_profile,
                                    Some(profile_key(profile)),
                                    &profile.name,
                                );
                            }
                        });
                });
                if old != self.selected_profile {
                    self.credentials.zeroize();
                }
                let selected_profile = self.selected_credential_profile(profiles);
                let caption_width = password_caption_width(ui);
                for (_name, key, input) in [
                    ("connection-password", "msg.fbb75ea4f1f3e76c", &mut self.credentials.password),
                    ("connection-passphrase", "msg.3e315e887c83ff8a", &mut self.credentials.passphrase),
                ] {
                    let response = password_row(ui, caption_width, password_right_edge, crate::i18n::text(key), |ui, width| {
                        ui.add(egui::TextEdit::singleline(input).password(true).desired_width(width))
                    });
                    
                }
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    if crate::ui_widgets::save_button(
                        ui,
                        crate::i18n::text("msg.89b581a887ef9f52"),
                        !self.busy
                            && self.ssh_store_reply.is_none()
                            && !self.credentials.is_empty()
                            && selected_profile.is_some(),
                    ) {
                        if let Some(profile) = selected_profile {
                            self.request_ssh_store(profile);
                        }
                    }
                });
            });
    }

    fn vault_remember_controls(
        &mut self,
        ui: &mut egui::Ui,
        password_right_edge: f32,
        can_browse: bool,
        picker_request: &mut Option<(FactorPathTarget, bool, egui::ViewportId)>,
    ) {
        let mut enabled = self.state.auto || self.remember_password.is_some();
        if ui.add_enabled(
            !self.busy && self.remember_password.is_none() && super::master_keyring::supported(),
            egui::Checkbox::new(&mut enabled, crate::i18n::text("msg.973ce73e539546e5")),
        ).changed() {
            if enabled {
                self.remember_password = Some(Zeroizing::new(String::new()));
                self.focus_remember_password = true;
            } else {
                self.submit(Command::Remember(None));
            }
        }
        let Some(password) = self.remember_password.as_mut() else {
            self.focus_remember_password = false;
            return;
        };
        let caption_width = password_caption_width(ui);
        let password_response = password_row(
            ui,
            caption_width,
            password_right_edge,
            crate::i18n::text("msg.558c9165c7015dcd"),
            |ui, width| ui.add(egui::TextEdit::singleline(&mut **password).password(true).desired_width(width)),
        );
        if self.focus_remember_password && password_response.enabled() {
            password_response.request_focus();
            if password_response.has_focus() && ui.input(|input| input.raw.focused) {
                self.focus_remember_password = false;
            }
        }
        if self.state.key_files {
            factor_fields_with_browse(
                ui,
                "msg.cee5422289290e2b",
                &mut self.remember_factors,
                [
                    FactorPathTarget::RememberFirst,
                    FactorPathTarget::RememberSecond,
                ],
                can_browse,
                picker_request,
            );
        }
        let valid = !self.busy && !password.is_empty()
            && (!self.state.key_files || !self.remember_factors[0].trim().is_empty());
        let enter_submit = valid
            && ui.input(|input| input.key_pressed(egui::Key::Enter))
            && (password_response.has_focus() || password_response.lost_focus());
        let mut save = enter_submit;
        let mut cancel = false;
        crate::ui_widgets::dialog_actions(ui, |ui| {
            cancel = ui.button(crate::i18n::text("msg.8fbe9b75cbdfbfa6")).clicked();
            save |= crate::ui_widgets::save_button(ui, crate::i18n::text("msg.b4d30cae52894cf0"), valid);
        });
        if save {
            let password = std::mem::replace(password, Zeroizing::new(String::new()));
            let factors = factor_paths(&self.remember_factors);
            if self.submit(Command::Remember(Some((password, factors)))) {
                self.remember_password = None;
                self.focus_remember_password = false;
            }
        }
        if cancel || self.remember_password.is_none() {
            self.remember_password = None;
            self.focus_remember_password = false;
            self.remember_factors.iter_mut().for_each(String::clear);
        }
    }

    fn vault_protection_controls(
        &mut self,
        ui: &mut egui::Ui,
        password_right_edge: f32,
        can_browse: bool,
        picker_request: &mut Option<(FactorPathTarget, bool, egui::ViewportId)>,
    ) {
        let protection = egui::CollapsingHeader::new(crate::i18n::text("msg.aca388dbff398a6e"))
            .id_salt("vault-protection-settings");
        
        protection.show(ui, |ui| {
            let caption_width = password_caption_width(ui);
            for (_name, key, input) in [
                ("current-master", "msg.558c9165c7015dcd", &mut *self.current_master),
                ("new-master", "msg.975a3cdb9178d43e", &mut self.new_master),
                ("new-confirmation", "msg.fb22627cf996c16b", &mut self.new_confirmation),
            ] {
                let response = password_row(ui, caption_width, password_right_edge, crate::i18n::text(key), |ui, width| {
                    ui.add(egui::TextEdit::singleline(input).password(true).desired_width(width))
                });
                
            }
            if self.state.key_files {
                ui.label(crate::i18n::text("msg.bda710fbf7cf24ee"));
                factor_fields_with_browse(
                    ui,
                    "msg.40901672c3eceac0",
                    &mut self.current_factors,
                    [
                        FactorPathTarget::CurrentFirst,
                        FactorPathTarget::CurrentSecond,
                    ],
                    can_browse,
                    picker_request,
                );
                factor_fields_with_browse(
                    ui,
                    "msg.46d7d2f290f8474d",
                    &mut self.other_factors,
                    [FactorPathTarget::OtherFirst, FactorPathTarget::OtherSecond],
                    can_browse,
                    picker_request,
                );
            }
            let valid = self.protection_ready();
            crate::ui_widgets::dialog_actions(ui, |ui| {
                if ui.add_enabled(
                    valid && (!self.state.key_files || !self.other_factors[0].trim().is_empty()),
                    egui::Button::new(crate::i18n::text("msg.2282a4ac74081619")),
                ).clicked() {
                    self.protect_confirmation = Some(ProtectionChange::Rotate(factor_paths(&self.other_factors)));
                }
                if self.state.key_files && ui.add_enabled(
                    valid, egui::Button::new(crate::i18n::text("msg.efe0d42b936ede85")),
                ).clicked() {
                    self.protect_confirmation = Some(ProtectionChange::PasswordOnly);
                }
            });
            egui::CollapsingHeader::new(crate::i18n::text("msg.353807b0f1da305a"))
                .id_salt("vault-new-factor-paths")
                .show(ui, |ui| {
                    self.vault_new_factor_files(ui, valid, can_browse, picker_request)
                });
        });
    }

    fn protection_ready(&self) -> bool {
        self.available() && !self.current_master.is_empty()
            && !self.new_master.is_empty() && self.new_master == self.new_confirmation
            && (!self.state.key_files || !self.current_factors[0].trim().is_empty())
    }

    fn vault_new_factor_files(
        &mut self,
        ui: &mut egui::Ui,
        valid: bool,
        can_browse: bool,
        picker_request: &mut Option<(FactorPathTarget, bool, egui::ViewportId)>,
    ) {
        let protect_label = crate::i18n::text(if self.state.key_files {
            "msg.91db8c975db11551"
        } else {
            "msg.b7010606660a9028"
        });
        #[cfg(any(windows, target_os = "linux"))]
        let hw_caption_width = {
            let mut hw_labels = vec![crate::i18n::text("msg.c3d7d0899d1f6803")];
            if self.hardware_provider.is_some() {
                hw_labels.push(crate::i18n::text("msg.6337aa18ddf1f8a8"));
            }
            crate::ui_widgets::measure_caption_width(ui, &hw_labels)
        };
        #[cfg(any(windows, target_os = "linux"))]
        {
            let plain = crate::i18n::text("msg.83de4b34c8a21798");
            crate::ui_widgets::connection_field_with_width(
                ui,
                crate::i18n::text("msg.c3d7d0899d1f6803"),
                hw_caption_width,
                |ui| {
                    egui::ComboBox::from_id_salt("vault-primary-factor")
                        .width(ui.available_width())
                        .selected_text(match self.hardware_provider {
                            None => plain,
                            Some(hardware::Provider::SmartCard) => "PIV / YubiKey",
                            Some(hardware::Provider::Tpm) => "TPM",
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.hardware_provider, None, plain);
                            ui.selectable_value(
                                &mut self.hardware_provider,
                                Some(hardware::Provider::SmartCard),
                                "PIV / YubiKey",
                            );
                            ui.selectable_value(
                                &mut self.hardware_provider,
                                Some(hardware::Provider::Tpm),
                                "TPM",
                            );
                        });
                },
            );
            if self.hardware_provider.is_some() {
                crate::ui_widgets::connection_field_with_width(
                    ui,
                    crate::i18n::text("msg.6337aa18ddf1f8a8"),
                    hw_caption_width,
                    |ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.hardware_key)
                                .char_limit(256)
                                .desired_width(f32::INFINITY),
                        );
                    },
                );
                ui.label(crate::i18n::text("msg.2c4f911791e23d45"));
            }
        }
        ui.checkbox(&mut self.threshold_recovery, crate::i18n::text("msg.fdbaaf494593a602"));
        ui.label(crate::i18n::text(if self.threshold_recovery { "msg.9d86f91b59978635" } else { "msg.40ddeef21bd89eed" }));
        let primary_label = crate::i18n::text("msg.88dda94798d60d29");
        let recovery_label = crate::i18n::text("msg.d2e72efe81adfc35");
        let share_labels: Vec<String> = if self.threshold_recovery {
            (1..=3)
                .map(|number| crate::tr_format!("msg.a29659f4584bc277", number = number))
                .collect()
        } else {
            Vec::new()
        };
        let mut group_labels: Vec<&str> = vec![primary_label];
        if self.threshold_recovery {
            group_labels.extend(share_labels.iter().map(String::as_str));
        } else {
            group_labels.push(recovery_label);
        }
        let caption_width = crate::ui_widgets::measure_caption_width(ui, &group_labels);
        crate::ui_widgets::connection_field_with_width(ui, primary_label, caption_width, |ui| {
            path_edit_with_browse(
                ui,
                &mut self.new_key_file,
                FactorPathTarget::NewPrimary,
                true,
                can_browse,
                picker_request,
            );
        });
        if self.threshold_recovery {
            let [second, third] = &mut self.extra_recovery_files;
            let targets = [
                FactorPathTarget::NewRecovery,
                FactorPathTarget::NewExtra0,
                FactorPathTarget::NewExtra1,
            ];
            for (index, (value, target)) in [&mut self.recovery_file, second, third]
                .into_iter()
                .zip(targets)
                .enumerate()
            {
                let label = &share_labels[index];
                crate::ui_widgets::connection_field_with_width(ui, label, caption_width, |ui| {
                    path_edit_with_browse(ui, value, target, true, can_browse, picker_request);
                });
            }
        } else {
            crate::ui_widgets::connection_field_with_width(
                ui,
                recovery_label,
                caption_width,
                |ui| {
                    path_edit_with_browse(
                        ui,
                        &mut self.recovery_file,
                        FactorPathTarget::NewRecovery,
                        true,
                        can_browse,
                        picker_request,
                    );
                },
            );
        }
        crate::ui_widgets::dialog_actions(ui, |ui| {
            if ui.add_enabled(
                valid && !self.new_key_file.trim().is_empty() && !self.recovery_file.trim().is_empty()
                    && (!self.threshold_recovery || self.extra_recovery_files.iter().all(|path| !path.trim().is_empty()))
                    && (self.hardware_provider.is_none() || !self.hardware_key.trim().is_empty()),
                egui::Button::new(protect_label),
            ).clicked() {
                let mut recovery = vec![PathBuf::from(self.recovery_file.trim())];
                if self.threshold_recovery {
                    recovery.extend(self.extra_recovery_files.iter().map(|path| PathBuf::from(path.trim())));
                }
                self.protect_confirmation = Some(ProtectionChange::ReplaceFiles(key_files::Protection {
                    primary: PathBuf::from(self.new_key_file.trim()),
                    recovery,
                    hardware: self.hardware_provider.map(|provider| (provider, self.hardware_key.trim().to_owned())),
                }));
            }
        });
    }
    fn vault_protect_confirmation(&mut self, ctx: &egui::Context) {
        let Some(change) = &self.protect_confirmation else { return };
        let (title, explanation) = match change {
            ProtectionChange::Rotate(_) => (
                "msg.2282a4ac74081619",
                self.state.key_files.then_some("msg.0bcb7c4550f6f96d"),
            ),
            ProtectionChange::ReplaceFiles(_) => (
                if self.state.key_files { "msg.91db8c975db11551" } else { "msg.b7010606660a9028" },
                Some("msg.c666752ea8b6fee1"),
            ),
            ProtectionChange::PasswordOnly => ("msg.efe0d42b936ede85", Some("msg.ccf9d3661b29ec53")),
        };
        let mut open = true;
        let mut confirm = false;
        let mut cancel = false;
        crate::ui_dialogs::Window::new(title)
            .id(egui::Id::new("vault-protect-confirmation"))
            .modal(true)
            .open(&mut open)
            .show(ctx, |ui| {
                if let Some(key) = explanation {
                    ui.label(crate::i18n::text(key));
                }
                if let ProtectionChange::ReplaceFiles(options) = change {
                    for path in std::iter::once(&options.primary).chain(&options.recovery) {
                        ui.add(egui::Label::new(path.display().to_string()).wrap());
                    }
                }
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    cancel = ui.button(crate::i18n::text("msg.8fbe9b75cbdfbfa6")).clicked();
                    confirm = crate::ui_widgets::primary_enabled(
                        ui, crate::i18n::text("msg.27bca309f5f89bc6"), self.protection_ready(),
                    ).clicked();
                });
            });
        if !open || cancel {
            self.protect_confirmation = None;
        } else if confirm && self.submit(Command::ChangeProtection {
            current: self.current_master.clone(),
            factors: factor_paths(&self.current_factors),
            password: Zeroizing::new(self.new_master.clone()),
            change: change.clone(),
        }) {
            self.protect_confirmation = None;
            self.current_master.zeroize();
            self.new_master.zeroize();
            self.new_confirmation.zeroize();
        }
    }

    fn vault_forget_cleanup_confirmation(&mut self, ctx: &egui::Context) {
        if !self.forget_cleanup_confirm {
            return;
        }
        let mut open = true;
        let mut confirm = false;
        let mut cancel = false;
        crate::ui_dialogs::Window::new("msg.5ba8adb48b9cf474")
            .id(egui::Id::new("vault-forget-factor-cleanup"))
            .modal(true)
            .open(&mut open)
            .default_width(460.)
            .show(ctx, |ui| {
                ui.add(egui::Label::new(crate::i18n::text("msg.81471b506bb5fcb9")).wrap());
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    cancel = ui.button(crate::i18n::text("msg.8fbe9b75cbdfbfa6")).clicked();
                    confirm = crate::ui_widgets::primary_enabled(
                        ui,
                        crate::i18n::text("msg.27bca309f5f89bc6"),
                        self.available(),
                    )
                    .clicked();
                });
            });
        if !open || cancel {
            self.forget_cleanup_confirm = false;
        } else if confirm && self.submit(Command::ForgetFactorCleanup) {
            self.forget_cleanup_confirm = false;
        }
    }

    fn vault_restore_backup_confirmation(&mut self, ctx: &egui::Context) {
        if !self.restore_backup_confirm {
            return;
        }
        let mut open = true;
        let mut confirm = false;
        let mut cancel = false;
        crate::ui_dialogs::Window::new("msg.e55c9c55a9967bfe")
            .id(egui::Id::new("vault-restore-backup"))
            .modal(true)
            .open(&mut open)
            .default_width(460.)
            .show(ctx, |ui| {
                ui.add(egui::Label::new(crate::i18n::text("msg.a1a719ff37e56f18")).wrap());
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    cancel = ui.button(crate::i18n::text("msg.8fbe9b75cbdfbfa6")).clicked();
                    confirm = crate::ui_widgets::primary_enabled(
                        ui,
                        crate::i18n::text("msg.d5ca36909d7604f8"),
                        !self.busy,
                    )
                    .clicked();
                });
            });
        if !open || cancel {
            self.restore_backup_confirm = false;
        } else if confirm && self.submit(Command::RestoreFromBackup) {
            self.restore_backup_confirm = false;
        }
    }

    fn vault_key_migration_confirmation(&mut self, ctx: &egui::Context) {
        let Some(migration) = self.key_migration_prompt.clone() else {
            return;
        };
        let mut open = true;
        let mut confirm = false;
        let mut skip = false;
        let body_key = if migration.clone_source {
            "msg.73cd1fd68c3527e9"
        } else {
            "msg.0c46ac572efb1950"
        };
        let action_key = if migration.clone_source {
            "msg.f02956c16588a718"
        } else {
            "msg.758cc605c3217be5"
        };
        crate::ui_dialogs::Window::new("msg.2e8cfa0724082522")
            .id(egui::Id::new("vault-key-migration"))
            .modal(true)
            .open(&mut open)
            .default_width(480.)
            .show(ctx, |ui| {
                ui.add(egui::Label::new(&migration.new_label).wrap());
                ui.add(egui::Label::new(crate::i18n::text(body_key)).wrap());
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    skip = ui
                        .button(crate::i18n::text("msg.100d535dc0d7089d"))
                        .clicked();
                    confirm = crate::ui_widgets::primary_enabled(
                        ui,
                        crate::i18n::text(action_key),
                        !self.worker_dead && !self.locking,
                    )
                    .clicked();
                });
            });
        if !open || skip {
            self.key_migration_prompt = self.queued_migration_prompts.pop_front();
        } else if confirm {
            self.key_migration_prompt = self.queued_migration_prompts.pop_front();
            self.migrate_key_now(
                migration.old_key,
                migration.new_key,
                migration.new_label,
                migration.clone_source,
            );
        }
    }

    fn vault_password_confirmation(&mut self, ctx: &egui::Context) {
        if !self.record_save_confirm {
            return;
        }
        let Some((key, label, field, password)) = &self.record_edit else {
            self.record_save_confirm = false;
            return;
        };
        let (key, label, field, password) = (key.clone(), label.clone(), *field, password.clone());
        let mut open = true;
        let mut save = false;
        let mut cancel = false;
        crate::ui_dialogs::Window::new("msg.f3f2fac8748d70df")
            .id(egui::Id::new("vault-change-record-password"))
            .modal(true)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label(&label);
                ui.label(field.label(&key));
                ui.label(crate::i18n::text("msg.9d2cc4d12041ecd9"));
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    cancel = ui
                        .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                        .clicked();

                    save = crate::ui_widgets::primary_enabled(
                        ui,
                        crate::i18n::text("msg.917e92f5b61c4ece"),
                        self.available(),
                    )
                    .clicked();
                });
            });
        if save && self.store_credential_field(key, label, field, password) {
            self.record_edit = None;
            self.record_save_confirm = false;
        } else if cancel || !open {
            self.record_save_confirm = false;
        }
    }
    fn vault_saved_certificates(&mut self, ui: &mut egui::Ui) {
        if self.state.ssh_certificates.is_empty() && !self.state.pending_certificate_cleanup {
            return;
        }
        ui.heading(crate::i18n::text("msg.845fee8e0cc44ce3"));
        if self.state.pending_certificate_cleanup
            && crate::ui_widgets::primary_enabled(
                ui, crate::i18n::text("msg.5189135a6110bd31"), self.available(),
            ).clicked()
        {
            self.submit(Command::RetryCertificateCleanup);
        }
        let available = self.available();
        for certificate in &self.state.ssh_certificates {
            let (delete, _name) = ui
                .push_id(&certificate.id, |ui| {
                    ui.horizontal(|ui| {
                        let delete = crate::ui_widgets::icon_button(
                            ui, crate::ui_widgets::Icon::Delete,
                            crate::i18n::text("msg.5f3a315499cbb8cf"),
                            false, available,
                        );
                        let name = ui
                            .add(egui::Label::new(certificate.display_name()).truncate())
                            .on_hover_text(&certificate.id);
                        (delete, name)
                    })
                    .inner
                })
                .inner;
            if delete.clicked() {
                self.delete = Some(DeleteRequest::Certificate(certificate.id.clone()));
            }
            
        }
        ui.separator();
    }

    fn vault_saved_records(&mut self, ui: &mut egui::Ui) {
        use crate::ui_widgets::{icon_button, Icon};
        self.vault_saved_certificates(ui);
        ui.heading(crate::i18n::phrase(
            "msg.4739c6f85bf25a0d",
            &[("count", self.state.entries.len().to_string())],
        ));
        let footer = crate::ui_widgets::CONTROL + 2. * crate::ui_widgets::GAP;
        let list_height = (ui.available_height() - footer)
            .clamp(3. * crate::ui_widgets::CONTROL, 420.);
        ui.scope(|ui| {
            ui.spacing_mut().scroll.floating = false;
            let row_width = (ui.available_width() - ui.spacing().scroll.allocated_width())
                .max(crate::ui_widgets::CONTROL);
            
            let output = egui::ScrollArea::vertical()
                .id_salt("vault-record-list")
                .max_height(list_height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    if self.state.entries.is_empty() {
                        ui.weak(crate::i18n::text("msg.d471bd95deae94ae"));
                    }
                    for SavedRecord { key, label, fields, .. } in self.state.entries.clone() {
                        let default_field = fields.first().copied().unwrap_or(CredentialField::Password);
                        ui.push_id(&key, |ui| {
                            ui.horizontal(|ui| {
                                let editing = self
                                    .record_edit
                                    .as_ref()
                                    .is_some_and(|(id, _, _, _)| id == &key);
                                let width = (row_width
                                    - 3. * (crate::ui_widgets::CONTROL + crate::ui_widgets::GAP))
                                    .max(24.);
                                if editing {
                                    let mut cancel = false;
                                    if let Some((_, _, edited_field, password)) = &mut self.record_edit {
                                        let hint = if matches!(edited_field, CredentialField::Password)
                                            && !key.starts_with("s3:")
                                        {
                                            crate::i18n::text("msg.f104cf99dcdb5ddf")
                                        } else {
                                            edited_field.label(&key)
                                        };
                                        let field = ui.add(
                                            egui::TextEdit::singleline(&mut **password)
                                                .password(true)
                                                .margin(egui::Margin::ZERO)
                                                .desired_width(width)
                                                .hint_text(hint),
                                        );
                                        
                                        let focus_id = egui::Id::new(("vault-record-edit-focus", &key));
                                        if ui
                                            .ctx()
                                            .data_mut(|data| data.remove_temp::<bool>(focus_id))
                                            .unwrap_or(false)
                                        {
                                            field.request_focus();
                                        }
                                        let save = icon_button(
                                            ui,
                                            Icon::File,
                                            crate::i18n::text("msg.4a13b77b437904af"),
                                            false,
                                            !self.busy && !password.is_empty(),
                                        );
                                        if save.clicked()
                                            || (field.lost_focus()
                                                && ui
                                                    .input(|input| input.key_pressed(egui::Key::Enter))
                                                && !self.busy
                                                && !password.is_empty())
                                        {
                                            self.record_save_confirm = true;
                                        }
                                        cancel = icon_button(
                                            ui,
                                            Icon::Close,
                                            crate::i18n::text("msg.aecab43503276727"),
                                            false,
                                            !self.busy,
                                        )
                                        .clicked();
                                    }
                                    ui.allocate_space(egui::vec2(
                                        crate::ui_widgets::CONTROL,
                                        crate::ui_widgets::CONTROL,
                                    ));
                                    if cancel {
                                        self.record_edit = None;
                                    }
                                } else {
                                    let name = ui.add_sized(
                                        [width, crate::ui_widgets::CONTROL],
                                        egui::Label::new(&label).truncate(),
                                    )
                                    .on_hover_text(&label);
                                    let _ = name.context_menu(|ui| {
                                        if fields.len() > 1 {
                                            ui.menu_button(crate::i18n::text("msg.38fdd16c00e52f1c"), |ui| {
                                                for field in &fields {
                                                    if ui
                                                        .add_enabled(
                                                            self.available(),
                                                            egui::Button::new(field.label(&key)),
                                                        )
                                                        .clicked()
                                                    {
                                                        if self.submit(Command::CopyPassword(
                                                            key.clone(),
                                                            *field,
                                                        )) {
                                                            self.copy_pending = Some(key.clone());
                                                        }
                                                        ui.close_menu();
                                                    }
                                                }
                                            });
                                        } else if ui
                                            .add_enabled(
                                                self.available(),
                                                egui::Button::new(crate::i18n::text("msg.38fdd16c00e52f1c"))
                                                    .shortcut_text("Ctrl+C"),
                                            )
                                            .clicked()
                                        {
                                            if self.submit(Command::CopyPassword(key.clone(), default_field)) {
                                                self.copy_pending = Some(key.clone());
                                            }
                                            ui.close_menu();
                                        }
                                        ui.separator();
                                        if fields.len() > 1 {
                                            ui.menu_button(crate::i18n::text("msg.ce56529561074048"), |ui| {
                                                for field in &fields {
                                                    if ui
                                                        .add_enabled(
                                                            self.available(),
                                                            egui::Button::new(field.label(&key)),
                                                        )
                                                        .clicked()
                                                    {
                                                        self.record_edit = Some((
                                                            key.clone(),
                                                            label.clone(),
                                                            *field,
                                                            Zeroizing::new(String::new()),
                                                        ));
                                                        ui.ctx().data_mut(|data| {
                                                            data.insert_temp(
                                                                egui::Id::new(("vault-record-edit-focus", &key)),
                                                                true,
                                                            )
                                                        });
                                                        ui.close_menu();
                                                    }
                                                }
                                            });
                                        } else if ui
                                            .add_enabled(
                                                self.available(),
                                                egui::Button::new(crate::i18n::text("msg.ce56529561074048"))
                                                    .shortcut_text("F2"),
                                            )
                                            .clicked()
                                        {
                                            self.record_edit = Some((
                                                key.clone(),
                                                label.clone(),
                                                default_field,
                                                Zeroizing::new(String::new()),
                                            ));
                                            ui.ctx().data_mut(|data| {
                                                data.insert_temp(
                                                    egui::Id::new(("vault-record-edit-focus", &key)),
                                                    true,
                                                )
                                            });
                                            ui.close_menu();
                                        }
                                        ui.separator();
                                        ui.menu_button(crate::i18n::text("msg.bf8154ff44d0fc4f"), |ui| {
                                            for field in &fields {
                                                if ui.add_enabled(self.available(), egui::Button::new(field.label(&key))).clicked() {
                                                    self.delete = Some(DeleteRequest::Field(key.clone(), *field));
                                                    ui.close_menu();
                                                }
                                            }
                                        });
                                        if ui
                                            .add_enabled(
                                                self.available(),
                                                egui::Button::new(crate::i18n::text("msg.5f3a315499cbb8cf"))
                                                    .shortcut_text("Del"),
                                            )
                                            .clicked()
                                        {
                                            self.delete = Some(DeleteRequest::Credential(key.clone()));
                                            ui.close_menu();
                                        }
                                    });
                                    
                                    let copy_btn = icon_button(
                                        ui,
                                        Icon::Copy,
                                        crate::i18n::text("msg.38fdd16c00e52f1c"),
                                        false,
                                        self.available(),
                                    );
                                    let copy_popup_id = ui.make_persistent_id(("vault-copy-field", &key));
                                    if copy_btn.clicked() {
                                        if fields.len() > 1 {
                                            ui.memory_mut(|m| m.toggle_popup(copy_popup_id));
                                        } else if self.submit(Command::CopyPassword(key.clone(), default_field)) {
                                            self.copy_pending = Some(key.clone());
                                        }
                                    }
                                    if fields.len() > 1 {
                                        egui::popup_below_widget(
                                            ui,
                                            copy_popup_id,
                                            &copy_btn,
                                            egui::PopupCloseBehavior::CloseOnClick,
                                            |ui| {
                                                ui.set_min_width(140.0);
                                                for field in &fields {
                                                    if ui
                                                        .add_enabled(
                                                            self.available(),
                                                            egui::Button::new(field.label(&key)),
                                                        )
                                                        .clicked()
                                                    {
                                                        if self.submit(Command::CopyPassword(
                                                            key.clone(),
                                                            *field,
                                                        )) {
                                                            self.copy_pending = Some(key.clone());
                                                        }
                                                        ui.memory_mut(|m| m.close_popup());
                                                    }
                                                }
                                            },
                                        );
                                    }
                                    let edit_btn = icon_button(
                                        ui,
                                        Icon::Edit,
                                        crate::i18n::text("msg.ce56529561074048"),
                                        false,
                                        self.available(),
                                    );
                                    let edit_popup_id = ui.make_persistent_id(("vault-edit-field", &key));
                                    if edit_btn.clicked() {
                                        if fields.len() > 1 {
                                            ui.memory_mut(|m| m.toggle_popup(edit_popup_id));
                                        } else {
                                            self.record_edit = Some((
                                                key.clone(),
                                                label.clone(),
                                                default_field,
                                                Zeroizing::new(String::new()),
                                            ));
                                            ui.ctx().data_mut(|data| {
                                                data.insert_temp(
                                                    egui::Id::new(("vault-record-edit-focus", &key)),
                                                    true,
                                                )
                                            });
                                        }
                                    }
                                    if fields.len() > 1 {
                                        egui::popup_below_widget(
                                            ui,
                                            edit_popup_id,
                                            &edit_btn,
                                            egui::PopupCloseBehavior::CloseOnClick,
                                            |ui| {
                                                ui.set_min_width(140.0);
                                                for field in &fields {
                                                    if ui
                                                        .add_enabled(
                                                            self.available(),
                                                            egui::Button::new(field.label(&key)),
                                                        )
                                                        .clicked()
                                                    {
                                                        self.record_edit = Some((
                                                            key.clone(),
                                                            label.clone(),
                                                            *field,
                                                            Zeroizing::new(String::new()),
                                                        ));
                                                        ui.ctx().data_mut(|data| {
                                                            data.insert_temp(
                                                                egui::Id::new(("vault-record-edit-focus", &key)),
                                                                true,
                                                            )
                                                        });
                                                        ui.memory_mut(|m| m.close_popup());
                                                    }
                                                }
                                            },
                                        );
                                    }
                                    let delete = icon_button(
                                        ui,
                                        Icon::Delete,
                                        crate::i18n::text("msg.5f3a315499cbb8cf"),
                                        false,
                                        self.available(),
                                    );
                                    
                                    if delete.clicked() {
                                        self.delete = Some(DeleteRequest::Credential(key.clone()));
                                    }
                                }
                            });
                        });
                        ui.separator();
                    }
                });
            
            #[cfg(not(test))]
            drop(output);
        });
    }
}


