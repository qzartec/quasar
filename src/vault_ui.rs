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
            crate::ui_widgets::pasteable_singleline(ui, egui::TextEdit::singleline(input));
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
            crate::ui_widgets::pasteable_singleline(ui, egui::TextEdit::singleline(input));
        });
    } else {
        crate::ui_widgets::pasteable_singleline(ui, egui::TextEdit::singleline(input));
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













#[derive(Clone, Default)]
struct VaultRecordsUiState {
    search: String,
    selected_record: Option<String>,
    cursor: crate::ui_widgets::ListCursorState,
}

fn vault_records_ui_state_id() -> egui::Id {
    egui::Id::unique("vault-records-ui-state")
}

impl Manager {
    pub(crate) fn window_id(&self) -> egui::Id {
        egui::Id::unique(if self.is_unlocked() {
            "vault-window-unlocked"
        } else {
            "vault-window-locked"
        })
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
        let available_height = ctx.content_rect().height();
        let measured_height = ctx
            .data(|data| data.get_temp::<f32>(egui::Id::unique("vault-content-height")))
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
            .security_class(quasar_base::ui_automation::WindowSecurityClass::SecretVault)
            .resizable(true)
            .body_scroll(body_scroll)
            .close_on_escape(
                self.record_edit.is_none()
                    && !self.record_save_confirm
                    && !ctx.memory(|memory| {
                        memory.has_focus(egui::Id::unique("vault-record-search-input"))
                    }),
            )
            .show(ctx, |ui| {
                if unlocked {
                    ui.heading(crate::i18n::text("msg.3e23c9d59f3f62a3"));
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(
                            &mut self.active_tab,
                            VaultTab::Standard,
                            crate::i18n::text("msg.465b78f9138fda52"),
                        );
                        ui.selectable_value(
                            &mut self.active_tab,
                            VaultTab::NamedCredentials,
                            crate::i18n::text("msg.e41e73414f047ba2"),
                        );
                    });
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
                        match self.active_tab {
                            VaultTab::Standard => {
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
                            }
                            VaultTab::NamedCredentials => {
                                self.ensure_named_credentials_loaded();
                                if ui.available_width() >= 760. {
                                    crate::ui_widgets::resizable_columns(ui, "vault-named", 2, |columns| {
                                        self.vault_named_form(&mut columns[0]);
                                        self.vault_named_list(&mut columns[1]);
                                    });
                                } else {
                                    self.vault_named_form(ui);
                                    ui.separator();
                                    self.vault_named_list(ui);
                                }
                            }
                        }
                    });
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        let lock = ui
                            .button(crate::i18n::text("msg.6ca68541c3a9208f"))
                            .on_hover_text(crate::ui_widgets::tooltip_with_shortcut(
                                crate::i18n::text("msg.6ca68541c3a9208f"),
                                "Ctrl+Shift+L",
                            ));
                        
                        let lock_shortcut = self.delete.is_none()
                            && self.named_delete_confirm.is_none()
                            && !self.record_save_confirm
                            && self.protect_confirmation.is_none()
                            && !self.forget_cleanup_confirm
                            && ui.input_mut(|input| {
                                input.consume_shortcut(&egui::KeyboardShortcut::new(
                                    egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                                    egui::Key::L,
                                ))
                            });
                        if lock.clicked() || lock_shortcut {
                            self.lock();
                            ui.ctx().data_mut(|data| {
                                data.remove_temp::<VaultRecordsUiState>(vault_records_ui_state_id());
                            });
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
                        self.vault_named_delete_confirmation(ui.ctx());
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
                            let master_label = crate::i18n::text("msg.5b2cb1425470711a");
                            let confirm_label = crate::i18n::text("msg.8d193c070b9588ec");
                            let primary_factor_label = crate::i18n::text("msg.cee5422289290e2b");
                            let second_factor_label = crate::i18n::text("msg.6e77a6dfddad5213");
                            let mut caption_labels = vec![master_label];
                            if create {
                                caption_labels.push(confirm_label);
                            }
                            if self.state.key_files {
                                caption_labels.push(primary_factor_label);
                                caption_labels.push(second_factor_label);
                                #[cfg(target_os = "linux")]
                                caption_labels.push(crate::i18n::text("msg.e50700999ab433a8"));
                            }
                            let locked_caption_width =
                                crate::ui_widgets::measure_caption_width(ui, &caption_labels);
                            let password_id = egui::Id::unique("vault-master-password-input");
                            let password_focused = ui.memory(|memory| memory.has_focus(password_id));
                            let enter_pressed = ui.input(|input| input.key_pressed(egui::Key::Enter))
                                || crate::ui_widgets::modal_enter_pressed(ui);
                            let mut response_opt = None;
                            crate::ui_widgets::connection_field_with_width(
                                ui,
                                master_label,
                                locked_caption_width,
                                |ui| {
                                    let mut resp = crate::ui_widgets::secret_text_edit_enabled(
                                        ui,
                                        ui.is_enabled(),
                                        password_id,
                                        None,
                                        &mut self.master,
                                    );
                                    if self.remembered_for_factors {
                                        resp = resp
                                            .on_hover_text(crate::i18n::text("msg.5f6e840c821afc25"));
                                    }
                                    response_opt = Some(resp);
                                },
                            );
                            let response = response_opt.expect("master password field rendered");
                            crate::ui_dialogs::focus_first_field_if_new(ui, &response);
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
                                let mut confirm_opt = None;
                                crate::ui_widgets::connection_field_with_width(
                                    ui,
                                    confirm_label,
                                    locked_caption_width,
                                    |ui| {
                                        confirm_opt = Some(
                                            crate::ui_widgets::secret_text_edit_enabled(
                                                ui,
                                                ui.is_enabled(),
                                                egui::Id::unique("vault-master-confirmation-input"),
                                                None,
                                                &mut self.confirmation,
                                            ),
                                        );
                                    },
                                );
                                let confirmation =
                                    confirm_opt.expect("master password confirmation rendered");
                                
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
                                        crate::ui_widgets::secret_text_edit_enabled(
                                            ui,
                                            ui.is_enabled(),
                                            egui::Id::unique("vault-smartcard-pin-input"),
                                            None,
                                            &mut *self.smartcard_pin,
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
                    data.insert_temp(egui::Id::unique("vault-content-height"), content_height);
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
                    egui::Id::unique("vault-pending-save-cancelled"),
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
                    id: egui::Id::unique("vault-factor-file-picker"),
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
        self.cancel_window_close_requests();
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
            .id(egui::Id::unique("vault-merge-credentials"))
            .modal(true)
            .security_class(quasar_base::ui_automation::WindowSecurityClass::SecretVault)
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
                if !cancel
                    && !self.worker_dead
                    && !self.locking
                    && crate::ui_widgets::modal_enter_pressed(ui)
                {
                    confirm = true;
                }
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
            .id(egui::Id::unique(dialog_id))
            .modal(true)
            .security_class(quasar_base::ui_automation::WindowSecurityClass::SecretVault)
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
                    confirm = crate::ui_widgets::destructive_enabled(
                        ui,
                        self.available(),
                        crate::i18n::text(action),
                    )
                    .clicked();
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
                    RetryWrite::PutNamed { record, meta } => {
                        self.submit(Command::PutNamed { record, meta });
                    }
                    RetryWrite::UpdateHint {
                        key,
                        label,
                        hint,
                        named_meta,
                    } => {
                        self.submit(Command::UpdateHint {
                            key,
                            label,
                            hint,
                            named_meta,
                        });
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
                    let _response = password_row(ui, caption_width, password_right_edge, crate::i18n::text(key), |ui, width| {
                        crate::ui_widgets::secret_text_edit_enabled(
                            ui,
                            ui.is_enabled(),
                            ui.make_persistent_id(("vault-cred", key)),
                            Some(egui::vec2(width, ui.spacing().interact_size.y)),
                            input,
                        )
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
            |ui, width| {
                crate::ui_widgets::secret_text_edit_enabled(
                    ui,
                    ui.is_enabled(),
                    egui::Id::unique("vault-remember-master-input"),
                    Some(egui::vec2(width, ui.spacing().interact_size.y)),
                    &mut **password,
                )
            },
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
                let _response = password_row(ui, caption_width, password_right_edge, crate::i18n::text(key), |ui, width| {
                    crate::ui_widgets::secret_text_edit_enabled(
                        ui,
                        ui.is_enabled(),
                        ui.make_persistent_id(("vault-protect", key)),
                        Some(egui::vec2(width, ui.spacing().interact_size.y)),
                        input,
                    )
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
                            Some(hardware::Provider::SmartCard) => "PIV",
                            Some(hardware::Provider::Tpm) => "TPM",
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.hardware_provider, None, plain);
                            ui.selectable_value(
                                &mut self.hardware_provider,
                                Some(hardware::Provider::SmartCard),
                                "PIV",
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
                        crate::ui_widgets::pasteable_singleline(
                            ui,
                            egui::TextEdit::singleline(&mut self.hardware_key).char_limit(256),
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
            .id(egui::Id::unique("vault-protect-confirmation"))
            .modal(true)
            .security_class(quasar_base::ui_automation::WindowSecurityClass::SecretVault)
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
            .id(egui::Id::unique("vault-forget-factor-cleanup"))
            .modal(true)
            .security_class(quasar_base::ui_automation::WindowSecurityClass::SecretVault)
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
            .id(egui::Id::unique("vault-restore-backup"))
            .modal(true)
            .security_class(quasar_base::ui_automation::WindowSecurityClass::SecretVault)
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
            .id(egui::Id::unique("vault-key-migration"))
            .modal(true)
            .security_class(quasar_base::ui_automation::WindowSecurityClass::SecretVault)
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
            .id(egui::Id::unique("vault-change-record-password"))
            .modal(true)
            .security_class(quasar_base::ui_automation::WindowSecurityClass::SecretVault)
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
                if !cancel && self.available() && crate::ui_widgets::modal_enter_pressed(ui) {
                    save = true;
                }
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

    fn vault_named_form(&mut self, ui: &mut egui::Ui) {
        let editing = self.named_edit_id.is_some();
        ui.heading(crate::i18n::text(if editing {
            "msg.35818fb2756b88db"
        } else {
            "msg.3046e0f3b744c1a8"
        }));
        let labels = [
            crate::i18n::text("msg.046a09d412fe5165"),
            crate::i18n::text("msg.a7d134db88c49ba9"),
            crate::i18n::text("msg.095b05fe1449adfd"),
            crate::i18n::text("msg.fbb75ea4f1f3e76c"),
            crate::i18n::text("msg.3e315e887c83ff8a"),
        ];
        let caption_width = crate::ui_widgets::measure_caption_width(ui, &labels);
        crate::ui_widgets::connection_field_with_width(ui, labels[0], caption_width, |ui| {
            crate::ui_widgets::pasteable_singleline(
                ui,
                egui::TextEdit::singleline(&mut self.named_draft_label).char_limit(128),
            );
        });
        crate::ui_widgets::connection_field_with_width(ui, labels[1], caption_width, |ui| {
            crate::ui_widgets::pasteable_singleline(
                ui,
                egui::TextEdit::singleline(&mut self.named_draft_username).char_limit(128),
            );
        });
        crate::ui_widgets::connection_field_with_width(ui, labels[2], caption_width, |ui| {
            crate::ui_widgets::pasteable_singleline(
                ui,
                egui::TextEdit::singleline(&mut self.named_draft_patterns)
                    .hint_text("*.prod.corp, 10.10.*")
                    .char_limit(512),
            );
        });
        crate::ui_widgets::connection_field_with_width(ui, labels[3], caption_width, |ui| {
            let mut resp = crate::ui_widgets::secret_text_edit_enabled(
                ui,
                ui.is_enabled(),
                egui::Id::unique("vault-named-draft-password"),
                None,
                &mut *self.named_draft_password,
            );
            if editing {
                resp = resp.on_hover_text(crate::i18n::text("msg.6d4a9292c6d5ecc8"));
            }
            let _ = resp;
        });
        crate::ui_widgets::connection_field_with_width(ui, labels[4], caption_width, |ui| {
            crate::ui_widgets::secret_text_edit_enabled(
                ui,
                ui.is_enabled(),
                egui::Id::unique("vault-named-draft-passphrase"),
                None,
                &mut *self.named_draft_passphrase,
            );
        });
        ui.checkbox(
            &mut self.named_draft_allow_unencrypted,
            crate::i18n::text(
                "msg.22aace565980fb3f",
            ),
        );
        let patterns = parse_host_patterns(&self.named_draft_patterns);
        let has_secret =
            !self.named_draft_password.is_empty() || !self.named_draft_passphrase.is_empty();
        let can_save = self.available()
            && !self.named_draft_label.trim().is_empty()
            && !patterns.is_empty()
            && (has_secret || editing);
        crate::ui_widgets::dialog_actions(ui, |ui| {
            if editing
                && ui
                    .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                    .clicked()
            {
                self.reset_named_draft();
            }
            if crate::ui_widgets::save_button(
                ui,
                crate::i18n::text("msg.89b581a887ef9f52"),
                can_save,
            ) {
                let meta = NamedCredentialMeta {
                    id: self.named_edit_id.clone().unwrap_or_default(),
                    label: self.named_draft_label.clone(),
                    username: self.named_draft_username.clone(),
                    host_patterns: patterns,
                    allow_unencrypted: self.named_draft_allow_unencrypted,
                };
                let credentials = Credentials {
                    password: std::mem::take(&mut *self.named_draft_password),
                    passphrase: std::mem::take(&mut *self.named_draft_passphrase),
                    gateway_password: String::new(),
                };
                match self.save_named_credential(meta, credentials) {
                    Ok(_) => self.reset_named_draft(),
                    Err(error) => self.error = format!("{error:#}"),
                }
            }
        });
    }

    fn vault_named_list(&mut self, ui: &mut egui::Ui) {
        use crate::ui_widgets::{icon_button, Icon};
        ui.heading(crate::tr_format!(
            "msg.f54bcbc18303ba41",
            count = self.named_credentials.len()
        ));
        let footer = crate::ui_widgets::CONTROL + 2. * crate::ui_widgets::GAP;
        let list_height = (ui.available_height() - footer)
            .clamp(3. * crate::ui_widgets::CONTROL, 420.);
        let items = self.named_credentials.clone();
        let mut edit_item: Option<NamedCredentialMeta> = None;
        let mut clear_reject_id: Option<String> = None;
        let mut delete_id: Option<String> = None;
        egui::ScrollArea::vertical()
            .id_salt("vault-named-record-list")
            .max_height(list_height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if items.is_empty() {
                    ui.weak(crate::i18n::text("msg.c2bb9141aed14cd0"));
                }
                for item in items {
                    let rejected = self.is_rejected(&item.id);
                    let integrity_ok = self.named_credential_integrity_ok(&item);
                    ui.push_id(&item.id, |ui| {
                        ui.group(|ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.strong(&item.label);
                                if !item.username.is_empty() {
                                    ui.weak(format!("({})", item.username));
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if icon_button(
                                            ui,
                                            Icon::Delete,
                                            crate::i18n::text("msg.5f3a315499cbb8cf"),
                                            false,
                                            self.available(),
                                        )
                                        .clicked()
                                        {
                                            delete_id = Some(item.id.clone());
                                        }
                                        if icon_button(
                                            ui,
                                            Icon::Edit,
                                            crate::i18n::text("msg.ce56529561074048"),
                                            false,
                                            self.available(),
                                        )
                                        .clicked()
                                        {
                                            edit_item = Some(item.clone());
                                        }
                                    },
                                );
                            });
                            ui.small(crate::tr_format!(
                                "msg.e415eb052364b7c3",
                                patterns = item.host_patterns.join(", ")
                            ));
                            ui.horizontal_wrapped(|ui| {
                                if item.allow_unencrypted {
                                    ui.colored_label(
                                        Color32::from_rgb(235, 185, 75),
                                        crate::i18n::text("msg.cc0f4b2092a65c78"),
                                    );
                                } else {
                                    ui.colored_label(
                                        Color32::from_rgb(100, 200, 130),
                                        crate::i18n::text("msg.c28b38b3f1a3bf26"),
                                    );
                                }
                                if rejected {
                                    ui.colored_label(
                                        Color32::LIGHT_RED,
                                        crate::i18n::text("msg.fbb2cdeebb417c04"),
                                    );
                                    if ui
                                        .button(crate::i18n::text("msg.f6d265286f8d9b6e"))
                                        .clicked()
                                    {
                                        clear_reject_id = Some(item.id.clone());
                                    }
                                }
                                if !integrity_ok {
                                    ui.colored_label(
                                        Color32::LIGHT_RED,
                                        crate::i18n::text("msg.8381e6172c221516"),
                                    );
                                }
                            });
                        });
                    });
                }
            });
        if let Some(id) = clear_reject_id {
            self.clear_rejected(&id);
        }
        if let Some(item) = edit_item {
            self.named_edit_id = Some(item.id);
            self.named_draft_label = item.label;
            self.named_draft_username = item.username;
            self.named_draft_patterns = item.host_patterns.join(", ");
            self.named_draft_allow_unencrypted = item.allow_unencrypted;
            self.named_draft_password.zeroize();
            self.named_draft_passphrase.zeroize();
        }
        if let Some(id) = delete_id {
            self.named_delete_confirm = Some(id);
        }
    }

    fn vault_named_delete_confirmation(&mut self, ctx: &egui::Context) {
        let Some(id) = self.named_delete_confirm.clone() else {
            return;
        };
        let label = self
            .named_credential(&id)
            .map(|item| item.label.clone())
            .unwrap_or_else(|| id.clone());
        let mut open = true;
        let mut cancel = false;
        let mut confirm = false;
        crate::ui_dialogs::Window::new("msg.5ee9ed6ac78faa73")
            .id(egui::Id::unique("vault-delete-named-credential"))
            .modal(true)
            .security_class(quasar_base::ui_automation::WindowSecurityClass::SecretVault)
            .collapsible(false)
            .open(&mut open)
            .default_width(460.)
            .show(ctx, |ui| {
                ui.add(egui::Label::new(&label).wrap());
                ui.label(crate::i18n::text("msg.f578e10494ff0328"));
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    cancel = ui
                        .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                        .clicked();
                    confirm = crate::ui_widgets::destructive_enabled(
                        ui,
                        self.available(),
                        crate::i18n::text("msg.5f3a315499cbb8cf"),
                    )
                    .clicked();
                });
            });
        if !open || cancel {
            self.named_delete_confirm = None;
        } else if confirm {
            if let Err(error) = self.remove_named_credential(&id) {
                self.error = format!("{error:#}");
            }
            if self.named_edit_id.as_deref() == Some(id.as_str()) {
                self.reset_named_draft();
            }
            self.named_delete_confirm = None;
        }
    }

    fn vault_saved_records(&mut self, ui: &mut egui::Ui) {
        use crate::ui_widgets::{icon_button, Icon, ListKeyAction};
        self.vault_saved_certificates(ui);
        let all_standard_entries: Vec<SavedRecord> = self
            .state
            .entries
            .iter()
            .filter(|record| named_credential_id(&record.key).is_none())
            .cloned()
            .collect();
        let mut ui_state = ui
            .ctx()
            .data(|data| data.get_temp::<VaultRecordsUiState>(vault_records_ui_state_id()))
            .unwrap_or_default();
        ui.heading(crate::i18n::phrase(
            "msg.4739c6f85bf25a0d",
            &[("count", all_standard_entries.len().to_string())],
        ));
        let search_id = egui::Id::unique("vault-record-search-input");
        let search_hint = crate::ui_widgets::tooltip_with_shortcut(
            crate::i18n::text("msg.be6156b8e4de367a"),
            "Ctrl+F",
        );
        let no_modal_open = self.delete.is_none()
            && self.named_delete_confirm.is_none()
            && !self.record_save_confirm
            && self.protect_confirmation.is_none()
            && !self.forget_cleanup_confirm;
        let mut focus_search = false;
        if no_modal_open
            && ui.input_mut(|input| {
                input.consume_shortcut(&egui::KeyboardShortcut::new(
                    egui::Modifiers::COMMAND,
                    egui::Key::F,
                ))
            })
        {
            ui.memory_mut(|memory| memory.request_focus(search_id));
            focus_search = true;
        }
        let search_response = crate::ui_widgets::pasteable_singleline_with_id(
            ui,
            search_id,
            egui::TextEdit::singleline(&mut ui_state.search)
                .desired_width(f32::INFINITY)
                .hint_text(search_hint),
        );
        if search_response.has_focus() || focus_search {
            crate::ui_dialogs::suppress_escape_close(ui.ctx());
        }
        let query = ui_state.search.trim().to_lowercase();
        let standard_entries: Vec<SavedRecord> = if query.is_empty() {
            all_standard_entries
        } else {
            all_standard_entries
                .into_iter()
                .filter(|record| {
                    record.label.to_lowercase().contains(&query)
                        || record.key.to_lowercase().contains(&query)
                })
                .collect()
        };
        if let Some(selected_key) = ui_state.selected_record.as_deref() {
            if let Some(idx) = standard_entries.iter().position(|r| r.key == selected_key) {
                ui_state.cursor.index = Some(idx);
            } else {
                ui_state.selected_record = None;
                ui_state.cursor.index = None;
            }
        } else {
            ui_state.cursor.index = None;
        }
        let mut scroll_to_idx: Option<usize> = None;
        if self.record_edit.is_some() && !self.record_save_confirm {
            crate::ui_dialogs::suppress_escape_close(ui.ctx());
            if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                self.record_edit = None;
            }
        } else if no_modal_open && self.record_edit.is_none() {
            match ui_state
                .cursor
                .handle_keys(ui, standard_entries.len(), 6, |idx| {
                    standard_entries[idx].label.clone()
                }) {
                ListKeyAction::Moved(idx) | ListKeyAction::Activate(idx) => {
                    ui_state.selected_record = Some(standard_entries[idx].key.clone());
                    scroll_to_idx = Some(idx);
                }
                ListKeyAction::None => {}
            }
            let text_edit_focused = ui
                .ctx()
                .memory(|memory| memory.focused())
                .is_some_and(|id| egui::TextEdit::load_state(ui.ctx(), id).is_some());
            if !text_edit_focused && self.available() {
                if let Some(selected) = ui_state
                    .selected_record
                    .as_deref()
                    .and_then(|key| standard_entries.iter().find(|entry| entry.key == key))
                {
                    let default_field = selected
                        .fields
                        .first()
                        .copied()
                        .unwrap_or(CredentialField::Password);
                    let copy_pressed = ui.input_mut(|input| {
                        let shortcut = input.consume_shortcut(&egui::KeyboardShortcut::new(
                            egui::Modifiers::COMMAND,
                            egui::Key::C,
                        ));
                        let before = input.events.len();
                        input
                            .events
                            .retain(|event| !matches!(event, egui::Event::Copy));
                        shortcut || input.events.len() != before
                    });
                    if copy_pressed {
                        if self.submit(Command::CopyPassword(selected.key.clone(), default_field)) {
                            self.copy_pending = Some(selected.key.clone());
                        }
                    } else if ui.input_mut(|input| {
                        input.consume_key(egui::Modifiers::NONE, egui::Key::F2)
                    }) {
                        self.record_edit = Some((
                            selected.key.clone(),
                            selected.label.clone(),
                            default_field,
                            Zeroizing::new(String::new()),
                        ));
                        ui.ctx().data_mut(|data| {
                            data.insert_temp(
                                egui::Id::unique(("vault-record-edit-focus", &selected.key)),
                                true,
                            );
                        });
                    } else if ui.input_mut(|input| {
                        input.consume_key(egui::Modifiers::NONE, egui::Key::Delete)
                    }) {
                        self.delete = Some(DeleteRequest::Credential(selected.key.clone()));
                    }
                }
            }
        }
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
                    if standard_entries.is_empty() {
                        ui.weak(crate::i18n::text("msg.d471bd95deae94ae"));
                    }
                    for (row_index, SavedRecord { key, label, fields, .. }) in
                        standard_entries.into_iter().enumerate()
                    {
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
                                        let field_id = ui.make_persistent_id(("vault-record-edit", &key));
                                        let field = crate::ui_widgets::secret_text_edit_enabled(
                                            ui,
                                            !self.busy,
                                            field_id,
                                            Some(egui::vec2(width, crate::ui_widgets::CONTROL)),
                                            &mut **password,
                                        )
                                        .on_hover_text(hint);
                                        
                                        let focus_id = egui::Id::unique(("vault-record-edit-focus", &key));
                                        if ui
                                            .ctx()
                                            .data_mut(|data| data.remove_temp::<bool>(focus_id))
                                            .unwrap_or(false)
                                        {
                                            field.request_focus();
                                        }
                                        let save = icon_button(
                                            ui,
                                            Icon::Save,
                                            crate::i18n::text("msg.4a13b77b437904af"),
                                            false,
                                            !self.busy && !password.is_empty(),
                                        );
                                        if save.clicked()
                                            || ((field.lost_focus() || field.has_focus())
                                                && !self.busy
                                                && !password.is_empty()
                                                && ui.input_mut(|input| {
                                                    input.consume_key(
                                                        egui::Modifiers::NONE,
                                                        egui::Key::Enter,
                                                    )
                                                }))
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
                                    let is_selected =
                                        ui_state.selected_record.as_deref() == Some(key.as_str());
                                    let name = ui
                                        .add_sized(
                                            [width, crate::ui_widgets::CONTROL],
                                            egui::Label::new(&label)
                                                .truncate()
                                                .sense(egui::Sense::click()),
                                        )
                                        .on_hover_text(&label);
                                    if is_selected {
                                        ui.painter().rect_filled(
                                            name.rect,
                                            3.0,
                                            ui.visuals().selection.bg_fill.gamma_multiply(0.28),
                                        );
                                        ui.painter().rect_stroke(
                                            name.rect,
                                            3.0,
                                            ui.visuals().selection.stroke, egui::StrokeKind::Inside,);
                                    }
                                    if name.clicked() || name.secondary_clicked() {
                                        ui_state.selected_record = Some(key.clone());
                                        ui_state.cursor.index = Some(row_index);
                                        if let Some(focused) = ui.memory(|memory| memory.focused())
                                        {
                                            if egui::TextEdit::load_state(ui.ctx(), focused)
                                                .is_some()
                                            {
                                                ui.memory_mut(|memory| {
                                                    memory.surrender_focus(focused)
                                                });
                                            }
                                        }
                                    }
                                    if scroll_to_idx == Some(row_index) {
                                        name.scroll_to_me(Some(egui::Align::Center));
                                    }
                                    let _ = name.context_menu(|ui| {
                                        crate::ui_widgets::configure_singleline_menu(ui);
                                        if fields.len() > 1 {
                                            ui.menu_button(crate::i18n::text("msg.38fdd16c00e52f1c"), |ui| {
                                                crate::ui_widgets::configure_singleline_menu(ui);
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
                                                        ui.close();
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
                                            ui.close();
                                        }
                                        ui.separator();
                                        if fields.len() > 1 {
                                            ui.menu_button(crate::i18n::text("msg.ce56529561074048"), |ui| {
                                                crate::ui_widgets::configure_singleline_menu(ui);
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
                                                                egui::Id::unique(("vault-record-edit-focus", &key)),
                                                                true,
                                                            )
                                                        });
                                                        ui.close();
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
                                                    egui::Id::unique(("vault-record-edit-focus", &key)),
                                                    true,
                                                )
                                            });
                                            ui.close();
                                        }
                                        ui.separator();
                                        ui.menu_button(crate::i18n::text("msg.bf8154ff44d0fc4f"), |ui| {
                                            crate::ui_widgets::configure_singleline_menu(ui);
                                            for field in &fields {
                                                if ui.add_enabled(self.available(), egui::Button::new(field.label(&key))).clicked() {
                                                    self.delete = Some(DeleteRequest::Field(key.clone(), *field));
                                                    ui.close();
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
                                            ui.close();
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
                                            egui::Popup::toggle_id(ui.ctx(), copy_popup_id);
                                        } else if self.submit(Command::CopyPassword(key.clone(), default_field)) {
                                            self.copy_pending = Some(key.clone());
                                        }
                                    }
                                    if fields.len() > 1 {
                                        egui::Popup::from_response(&copy_btn)
                                            .id(copy_popup_id)
                                            .open_memory(None)
                                            .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
                                            .show(|ui| {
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
                                                        egui::Popup::close_all(ui.ctx());
                                                    }
                                                }
                                            });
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
                                            egui::Popup::toggle_id(ui.ctx(), edit_popup_id);
                                        } else {
                                            self.record_edit = Some((
                                                key.clone(),
                                                label.clone(),
                                                default_field,
                                                Zeroizing::new(String::new()),
                                            ));
                                            ui.ctx().data_mut(|data| {
                                                data.insert_temp(
                                                    egui::Id::unique(("vault-record-edit-focus", &key)),
                                                    true,
                                                )
                                            });
                                        }
                                    }
                                    if fields.len() > 1 {
                                        egui::Popup::from_response(&edit_btn)
                                            .id(edit_popup_id)
                                            .open_memory(None)
                                            .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
                                            .show(|ui| {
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
                                                                egui::Id::unique(("vault-record-edit-focus", &key)),
                                                                true,
                                                            )
                                                        });
                                                        egui::Popup::close_all(ui.ctx());
                                                    }
                                                }
                                            });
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
        ui.ctx()
            .data_mut(|data| data.insert_temp(vault_records_ui_state_id(), ui_state));
    }
}


