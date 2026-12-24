use crate::{i18n, ui_dialogs, ui_widgets};
use eframe::egui::{self, Color32, RichText};

pub(crate) const WINDOW_TITLE_KEY: &str = "msg.e2bb46bef1718064";
pub(crate) const WINDOW_ID_SALT: &str = "remembered-decisions-window";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum DecisionTopic {
    AppClose,
    TabClose,
    PasteNewlines,
    MouseAndMenus,
    SshMonitoring,
    TransferConflicts,
    ExternalEditor,
    AiPermissions,
    TrustedCerts,
    Updates,
    VaultMasterPassword,
    ZoomAndLayout,
}

impl DecisionTopic {
    

    pub(crate) fn title_key(self) -> &'static str {
        match self {
            Self::AppClose => "msg.07cc57a6580d87d3",
            Self::TabClose => "msg.21bbfc57ce0ccf54",
            Self::PasteNewlines => "msg.057fedd6092ea8f9",
            Self::MouseAndMenus => "msg.e890fd3e5ac08e4a",
            Self::SshMonitoring => "msg.d3a270a8ea8e41e2",
            Self::TransferConflicts => "msg.3caba10e04b2cc84",
            Self::ExternalEditor => "msg.7ec37a457118f981",
            Self::AiPermissions => "msg.103a83d754281585",
            Self::TrustedCerts => "msg.541e43a99aa2bc20",
            Self::Updates => "msg.455471db0cfb8950",
            Self::VaultMasterPassword => "msg.868fc04a26865f77",
            Self::ZoomAndLayout => "msg.f7db1917846fde3b",
        }
    }

    pub(crate) fn synonyms(self) -> &'static str {
        match self {
            Self::AppClose => "спрашивать запомнить закрытие приложение трей выйти сбросить ask remember close exit tray reset fragen merken schließen beenden zurücksetzen preguntar recordar cerrar salir restablecer demander mémoriser fermer quitter réinitialiser 询问 记住 关闭 退出 托盘 重置",
            Self::TabClose => "спрашивать запомнить закрытие вкладка сессия сбросить ask remember close tab session reset fragen merken tab schließen zurücksetzen preguntar recordar cerrar pestaña restablecer demander mémoriser fermer onglet réinitialiser 询问 记住 关闭 标签页 重置",
            Self::PasteNewlines => "спрашивать вставка перенос строка терминал буфер сбросить ask paste newline multiline clipboard terminal reset fragen einfügen zeilenumbruch zwischenablage zurücksetzen preguntar pegar salto línea portapapeles restablecer demander coller saut ligne presse-papiers réinitialiser 询问 粘贴 换行 剪贴板 终端 重置",
            Self::MouseAndMenus => "мышь выделение копирование быстрые меню ssh клавиатура mouse selection copy quick menu keyboard maus auswahl kopieren menü ratón selección menú souris sélection menu 鼠标 选择 复制 快捷菜单",
            Self::SshMonitoring => "мониторинг ssh процессор cpu нагрузка память диск время работы опрос monitoring load memory disk uptime polling überwachung last speicher datenträger laufzeit monitorización carga memoria disco surveillance charge mémoire disque 监控 负载 内存 磁盘 运行时间",
            Self::TransferConflicts => "конфликт передача файлы пакет пропуск перезапись спрашивать сбросить transfer conflict batch skip overwrite ask reset übertragung konflikt überspringen zurücksetzen transferencia conflicto omitir restablecer transfert conflit ignorer réinitialiser 传输 冲突 跳过 覆盖 重置",
            Self::ExternalEditor => "внешний редактор несинхронизированные изменения файлы копия повторить external editor unsynced files copy retry externer editor nicht synchronisiert editor externo cambios sin sincronizar éditeur externe non synchronisé 外部编辑器 未同步 文件",
            Self::AiPermissions => "ии помощник разрешения согласие команды контекст отзыв сбросить ai assistant permissions consent commands revoke reset ki berechtigungen widerrufen ia permisos revocar ia autorisations révoquer 人工智能 权限 撤销 重置",
            Self::TrustedCerts => "доверенные ключи сертификаты ssh rdp vnc ftps known_hosts отзыв trusted keys certificates revoke vertrauenswürdige zertifikate widerrufen certificados de confianza revocar certificats de confiance révoquer 受信任 密钥 证书 撤销",
            Self::Updates => "обновления пропуск отложить напоминание версия показать сбросить updates skip snooze remind version show again reset aktualisierungen überspringen erinnern zurücksetzen actualizaciones omitir posponer restablecer mises à jour ignorer reporter réinitialiser 更新 跳过 推迟 提醒 重置",
            Self::VaultMasterPassword => "мастер пароль хранилище сейф запомнить vault master password remember tresor hauptpasswort merken bóveda contraseña maestra coffre mot de passe maître 密码库 主密码 记住",
            Self::ZoomAndLayout => "масштаб компоновка расположение окно шрифт сбросить zoom layout window position font reset vergrößerung fensterlayout zurücksetzen escala diseño ventana restablecer zoom disposition fenêtre réinitialiser 缩放 布局 窗口位置 重置",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DecisionScope {
    Profile,
    Connection,
    Operation,
}

impl DecisionScope {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Profile => i18n::text("msg.359497aff53e7d5d"),
            Self::Connection => i18n::text("msg.85a65020eb1f8ace"),
            Self::Operation => i18n::text("msg.d8e6805bbfcf5eaf"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AppCloseChoice {
    Ask,
    Tray,
    Exit,
}

impl AppCloseChoice {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Ask => i18n::text("msg.ff0c41fccb647be9"),
            Self::Tray => i18n::text("msg.61c58a9ff4770f81"),
            Self::Exit => i18n::text("msg.5690c2e63b9da5a0"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PastePolicyChoice {
    AskOnAnyNewline,
    AskOnMultipleLines,
    SkipOrdinaryPrompt,
}

impl PastePolicyChoice {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::AskOnAnyNewline => i18n::text("msg.bf992583501e93c3"),
            Self::AskOnMultipleLines => i18n::text("msg.6cac61b6c53cf325"),
            Self::SkipOrdinaryPrompt => i18n::text("msg.2efcd436d7e2ebb2"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConflictPolicyKind {
    Skip,
    Overwrite,
    Rename,
    OverwriteIfNewer,
}

impl ConflictPolicyKind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Skip => i18n::text("msg.aaad0ccf0ddfc1b5"),
            Self::Overwrite => i18n::text("msg.82760624a963dca2"),
            Self::Rename => i18n::text("msg.b667d7f74dfe1aa2"),
            Self::OverwriteIfNewer => i18n::text("msg.f514c82a849a0e99"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TransferBatchItem {
    pub batch_id: u64,
    pub host_label: String,
    pub kind: ConflictPolicyKind,
    pub is_prod: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ExternalEditItem {
    pub edit_id: u64,
    pub remote_path: String,
    pub host_label: String,
    pub status_label: String,
    pub error_detail: String,
    pub endpoint_active: bool,
    pub can_reopen_dialog: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AiPermissionTargetKind {
    ContextSend,
    TerminalCommand,
    Both,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AiPermissionItem {
    pub scope: String,
    pub label: String,
    pub send: Option<bool>,
    pub terminal: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DecisionsSnapshot {
    pub app_close: AppCloseChoice,
    pub tray_available: bool,
    pub skip_tab_close_confirmation: bool,
    pub paste_policy: PastePolicyChoice,
    pub mouse_summary: String,
    pub mouse_modified: bool,
    pub ssh_quick_menus_enabled: bool,
    pub ssh_monitoring_enabled: bool,
    pub transfer_batches: Vec<TransferBatchItem>,
    pub external_edits: Vec<ExternalEditItem>,
    pub ai_enabled: bool,
    pub ai_policy_allowed: bool,
    pub ai_permissions: Vec<AiPermissionItem>,
    pub ai_permissions_error: Option<String>,
    pub trusted_cert_count: usize,
    pub update_policy_allowed: bool,
    pub update_skipped_version: Option<String>,
    pub update_snoozed_until: Option<String>,
    pub update_error: Option<String>,
    pub active_connection_label: Option<String>,
    pub active_connection_has_custom_zoom: bool,
    pub has_saved_window_layout: bool,
}

impl Default for DecisionsSnapshot {
    fn default() -> Self {
        Self {
            app_close: AppCloseChoice::Ask,
            tray_available: true,
            skip_tab_close_confirmation: false,
            paste_policy: PastePolicyChoice::AskOnAnyNewline,
            mouse_summary: String::new(),
            mouse_modified: false,
            ssh_quick_menus_enabled: true,
            ssh_monitoring_enabled: true,
            transfer_batches: Vec::new(),
            external_edits: Vec::new(),
            ai_enabled: false,
            ai_policy_allowed: true,
            ai_permissions: Vec::new(),
            ai_permissions_error: None,
            trusted_cert_count: 0,
            update_policy_allowed: true,
            update_skipped_version: None,
            update_snoozed_until: None,
            update_error: None,
            active_connection_label: None,
            active_connection_has_custom_zoom: false,
            has_saved_window_layout: false,
        }
    }
}

impl DecisionsSnapshot {
    pub(crate) fn update_has_suppression(&self) -> bool {
        self.update_skipped_version.is_some() || self.update_snoozed_until.is_some()
    }

    pub(crate) fn is_topic_modified(&self, topic: DecisionTopic) -> bool {
        match topic {
            DecisionTopic::AppClose => self.app_close != AppCloseChoice::Ask,
            DecisionTopic::TabClose => self.skip_tab_close_confirmation,
            DecisionTopic::PasteNewlines => self.paste_policy != PastePolicyChoice::AskOnAnyNewline,
            DecisionTopic::MouseAndMenus => self.mouse_modified || !self.ssh_quick_menus_enabled,
            DecisionTopic::SshMonitoring => !self.ssh_monitoring_enabled,
            DecisionTopic::TransferConflicts => !self.transfer_batches.is_empty(),
            DecisionTopic::ExternalEditor => !self.external_edits.is_empty(),
            DecisionTopic::AiPermissions => !self.ai_permissions.is_empty(),
            DecisionTopic::TrustedCerts => self.trusted_cert_count > 0,
            DecisionTopic::Updates => self.update_has_suppression(),
            DecisionTopic::VaultMasterPassword => false,
            DecisionTopic::ZoomAndLayout => {
                self.active_connection_has_custom_zoom || self.has_saved_window_layout
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OrdinaryResetEntry {
    pub topic: DecisionTopic,
    pub title: String,
    pub current_value: String,
}

pub(crate) fn ordinary_reset_preview(snapshot: &DecisionsSnapshot) -> Vec<OrdinaryResetEntry> {
    let mut items = Vec::new();
    if snapshot.app_close != AppCloseChoice::Ask {
        items.push(OrdinaryResetEntry {
            topic: DecisionTopic::AppClose,
            title: i18n::text(DecisionTopic::AppClose.title_key()).to_owned(),
            current_value: snapshot.app_close.label().to_owned(),
        });
    }
    if snapshot.skip_tab_close_confirmation {
        items.push(OrdinaryResetEntry {
            topic: DecisionTopic::TabClose,
            title: i18n::text(DecisionTopic::TabClose.title_key()).to_owned(),
            current_value: i18n::text("msg.05a5897197e70dee").to_owned(),
        });
    }
    if snapshot.paste_policy != PastePolicyChoice::AskOnAnyNewline {
        items.push(OrdinaryResetEntry {
            topic: DecisionTopic::PasteNewlines,
            title: i18n::text(DecisionTopic::PasteNewlines.title_key()).to_owned(),
            current_value: snapshot.paste_policy.label().to_owned(),
        });
    }
    if snapshot.update_policy_allowed && snapshot.update_has_suppression() {
        let mut parts = Vec::new();
        if let Some(version) = &snapshot.update_skipped_version {
            parts.push(crate::tr_format!("msg.75f75f0fcd53463c", version = version));
        }
        if let Some(date) = &snapshot.update_snoozed_until {
            parts.push(crate::tr_format!("msg.d389897a3944f82c", date = date));
        }
        items.push(OrdinaryResetEntry {
            topic: DecisionTopic::Updates,
            title: i18n::text(DecisionTopic::Updates.title_key()).to_owned(),
            current_value: parts.join(" · "),
        });
    }
    items
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DecisionAction {
    SetAppClose(AppCloseChoice),
    SetSkipTabClose(bool),
    SetPastePolicy(PastePolicyChoice),
    SetSshMonitoring(bool),
    OpenAppearanceTerminalSettings,
    ResetTransferBatch(u64),
    ReopenExternalEditDialog(u64),
    RecheckExternalEdit(u64),
    SaveExternalEditCopy(u64),
    DiscardExternalEdit(u64),
    RevokeAiPermission {
        scope: String,
        kind: AiPermissionTargetKind,
    },
    OpenAiSettings,
    OpenKnownHosts,
    ResetUpdateSuppression,
    CheckUpdatesNow,
    OpenVaultSettings,
    ResetActiveConnectionZoom,
    ResetWindowLayout,
    RestoreOrdinaryPrompts,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UndoKind {
    AppClose,
    TabClose,
}

#[derive(Clone, Debug)]
pub(crate) struct DecisionUndoBanner {
    pub kind: UndoKind,
    pub created_at: std::time::Instant,
}

impl DecisionUndoBanner {
    pub(crate) fn new(kind: UndoKind) -> Self {
        Self {
            kind,
            created_at: std::time::Instant::now(),
        }
    }

    pub(crate) fn message_key(&self) -> &'static str {
        match self.kind {
            UndoKind::AppClose => "msg.825ccf0d29719ae9",
            UndoKind::TabClose => "msg.9e6d4f7811cc8551",
        }
    }

    pub(crate) fn topic(&self) -> DecisionTopic {
        match self.kind {
            UndoKind::AppClose => DecisionTopic::AppClose,
            UndoKind::TabClose => DecisionTopic::TabClose,
        }
    }

    pub(crate) fn is_expired(&self) -> bool {
        self.created_at.elapsed() > std::time::Duration::from_secs(12)
    }
}

#[derive(Default)]
pub(crate) struct WindowState {
    pub visible: bool,
    pub only_modified: bool,
    pub focus_topic: Option<DecisionTopic>,
    pub highlighted_topic: Option<DecisionTopic>,
    pub confirm_restore_ordinary: bool,
    pub pending_discard_external_edit: Option<(u64, String)>,
    pub status_message: Option<String>,
    pub error_message: Option<String>,
}

impl WindowState {
    pub(crate) fn open(&mut self, topic: Option<DecisionTopic>) {
        self.visible = true;
        if let Some(topic) = topic {
            self.only_modified = false;
            self.focus_topic = Some(topic);
            self.highlighted_topic = Some(topic);
        }
    }

    pub(crate) fn window<'a>() -> ui_dialogs::Window<'a> {
        ui_dialogs::Window::new(WINDOW_TITLE_KEY).id(egui::Id::unique(WINDOW_ID_SALT))
    }

    pub(crate) fn show(
        &mut self,
        ctx: &egui::Context,
        snapshot: &DecisionsSnapshot,
        mut render_trusted_certs: impl FnMut(&mut egui::Ui),
    ) -> Vec<DecisionAction> {
        let mut actions = Vec::new();
        if !self.visible {
            self.confirm_restore_ordinary = false;
            self.pending_discard_external_edit = None;
            return actions;
        }
        let mut open = self.visible;
        let mut close_clicked = false;
        let owner_vp = Self::window().viewport_id();
        Self::window()
            .default_size([720.0, 560.0])
            .open(&mut open)
            .show(ctx, |ui| {
                self.render_body(
                    ui,
                    snapshot,
                    &mut actions,
                    &mut close_clicked,
                    &mut render_trusted_certs,
                );
            });
        self.visible = open && !close_clicked;
        if !self.visible {
            self.confirm_restore_ordinary = false;
            self.pending_discard_external_edit = None;
            self.focus_topic = None;
            return actions;
        }
        self.show_restore_ordinary_modal(ctx, owner_vp, snapshot, &mut actions);
        self.show_discard_external_edit_modal(ctx, owner_vp, &mut actions);
        actions
    }

    pub(crate) fn render_body(
        &mut self,
        ui: &mut egui::Ui,
        snapshot: &DecisionsSnapshot,
        actions: &mut Vec<DecisionAction>,
        close_clicked: &mut bool,
        render_trusted_certs: &mut dyn FnMut(&mut egui::Ui),
    ) {
        let ordinary_preview = ordinary_reset_preview(snapshot);
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.only_modified, i18n::text("msg.9ac51fa611b4f623"));
            if ui
                .add_enabled(
                    !ordinary_preview.is_empty(),
                    egui::Button::new(i18n::text("msg.819c1acd4581f2ee")),
                )
                .on_disabled_hover_text(i18n::text("msg.3b31bd188bef41b5"))
                .clicked()
            {
                self.confirm_restore_ordinary = true;
            }
        });
        if let Some(error) = &self.error_message {
            ui_widgets::error_notification(ui, error);
        }
        if let Some(status) = &self.status_message {
            ui.colored_label(Color32::from_rgb(120, 210, 150), status);
        }
        ui.separator();

        let focus_target = self.focus_topic.take();
        let mut any_shown = false;
        let footer_reserve =
            ui.spacing().interact_size.y + ui.spacing().item_spacing.y * 4.0 + 24.0;
        let scroll_height = (ui.available_height() - footer_reserve).max(80.0);
        egui::ScrollArea::vertical()
            .id_salt("remembered-decisions-scroll")
            .max_height(scroll_height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let show_topic = |topic: DecisionTopic| {
                    !self.only_modified
                        || snapshot.is_topic_modified(topic)
                        || focus_target == Some(topic)
                };

                if show_topic(DecisionTopic::AppClose) {
                    any_shown = true;
                    self.render_card(
                        ui,
                        DecisionTopic::AppClose,
                        i18n::text("msg.16141825862a60ee"),
                        i18n::text(DecisionTopic::AppClose.title_key()),
                        snapshot.app_close.label(),
                        DecisionScope::Profile,
                        None,
                        focus_target,
                        |ui| {
                            ui.horizontal_wrapped(|ui| {
                                for choice in [
                                    AppCloseChoice::Ask,
                                    AppCloseChoice::Tray,
                                    AppCloseChoice::Exit,
                                ] {
                                    let enabled =
                                        choice != AppCloseChoice::Tray || snapshot.tray_available;
                                    let selected = snapshot.app_close == choice;
                                    let resp = ui.add_enabled(
                                        enabled,
                                        egui::Button::selectable(selected, choice.label()),
                                    );
                                    if resp.clicked() && !selected {
                                        actions.push(DecisionAction::SetAppClose(choice));
                                    }
                                }
                                if snapshot.app_close != AppCloseChoice::Ask
                                    && ui.button(i18n::text("msg.4db9a7e53c67efba")).clicked()
                                {
                                    actions.push(DecisionAction::SetAppClose(AppCloseChoice::Ask));
                                }
                            });
                            if !snapshot.tray_available {
                                ui.small(i18n::text("msg.688587526e5df3de"));
                            }
                            ui.small(i18n::text("msg.5be9e4fc162c4af9"));
                        },
                    );
                }

                if show_topic(DecisionTopic::TabClose) {
                    any_shown = true;
                    let value = if snapshot.skip_tab_close_confirmation {
                        i18n::text("msg.05a5897197e70dee")
                    } else {
                        i18n::text("msg.ff0c41fccb647be9")
                    };
                    self.render_card(
                        ui,
                        DecisionTopic::TabClose,
                        i18n::text("msg.d9a4b1120c4c27ee"),
                        i18n::text(DecisionTopic::TabClose.title_key()),
                        value,
                        DecisionScope::Profile,
                        None,
                        focus_target,
                        |ui| {
                            ui.horizontal_wrapped(|ui| {
                                let mut ask = !snapshot.skip_tab_close_confirmation;
                                if ui
                                    .checkbox(&mut ask, i18n::text("msg.21bbfc57ce0ccf54"))
                                    .changed()
                                {
                                    actions.push(DecisionAction::SetSkipTabClose(!ask));
                                }
                                if snapshot.skip_tab_close_confirmation
                                    && ui.button(i18n::text("msg.4db9a7e53c67efba")).clicked()
                                {
                                    actions.push(DecisionAction::SetSkipTabClose(false));
                                }
                            });
                        },
                    );
                }

                if show_topic(DecisionTopic::PasteNewlines) {
                    any_shown = true;
                    self.render_card(
                        ui,
                        DecisionTopic::PasteNewlines,
                        i18n::text("msg.516ede92fd1e6e4b"),
                        i18n::text(DecisionTopic::PasteNewlines.title_key()),
                        snapshot.paste_policy.label(),
                        DecisionScope::Profile,
                        None,
                        focus_target,
                        |ui| {
                            ui.horizontal_wrapped(|ui| {
                                for mode in [
                                    PastePolicyChoice::AskOnAnyNewline,
                                    PastePolicyChoice::AskOnMultipleLines,
                                    PastePolicyChoice::SkipOrdinaryPrompt,
                                ] {
                                    let selected = snapshot.paste_policy == mode;
                                    if ui.selectable_label(selected, mode.label()).clicked()
                                        && !selected
                                    {
                                        actions.push(DecisionAction::SetPastePolicy(mode));
                                    }
                                }
                            });
                            ui.horizontal_wrapped(|ui| {
                                if snapshot.paste_policy != PastePolicyChoice::AskOnAnyNewline
                                    && ui.button(i18n::text("msg.fd0560ebbf83d2d5")).clicked()
                                {
                                    actions.push(DecisionAction::SetPastePolicy(
                                        PastePolicyChoice::AskOnAnyNewline,
                                    ));
                                }
                                if ui.button(i18n::text("msg.7c8ef82d31bc926e")).clicked() {
                                    actions.push(DecisionAction::OpenAppearanceTerminalSettings);
                                }
                            });
                            ui.small(i18n::text("msg.991641d47ea7b0b4"));
                        },
                    );
                }

                if show_topic(DecisionTopic::MouseAndMenus) {
                    any_shown = true;
                    let value = if snapshot.mouse_summary.is_empty() {
                        i18n::text("msg.fd0560ebbf83d2d5")
                    } else {
                        snapshot.mouse_summary.as_str()
                    };
                    self.render_card(
                        ui,
                        DecisionTopic::MouseAndMenus,
                        i18n::text("msg.516ede92fd1e6e4b"),
                        i18n::text(DecisionTopic::MouseAndMenus.title_key()),
                        value,
                        DecisionScope::Profile,
                        None,
                        focus_target,
                        |ui| {
                            ui.small(i18n::text("msg.edc22854cce96612"));
                            if !snapshot.ssh_quick_menus_enabled {
                                ui.small(i18n::text("msg.5b5afed8ca8b7668"));
                            }
                            if ui.button(i18n::text("msg.7c8ef82d31bc926e")).clicked() {
                                actions.push(DecisionAction::OpenAppearanceTerminalSettings);
                            }
                        },
                    );
                }

                if show_topic(DecisionTopic::SshMonitoring) {
                    any_shown = true;
                    let value = if snapshot.ssh_monitoring_enabled {
                        i18n::text("msg.4d1d43042e73c2dc")
                    } else {
                        i18n::text("msg.20494f41aba31c1b")
                    };
                    self.render_card(
                        ui,
                        DecisionTopic::SshMonitoring,
                        i18n::text("msg.01c4d3c21642b217"),
                        i18n::text(DecisionTopic::SshMonitoring.title_key()),
                        value,
                        DecisionScope::Profile,
                        None,
                        focus_target,
                        |ui| {
                            ui.horizontal_wrapped(|ui| {
                                let mut enabled = snapshot.ssh_monitoring_enabled;
                                if ui
                                    .checkbox(&mut enabled, i18n::text("msg.1a2471f491dfb8f0"))
                                    .changed()
                                {
                                    actions.push(DecisionAction::SetSshMonitoring(enabled));
                                }
                                if !snapshot.ssh_monitoring_enabled
                                    && ui.button(i18n::text("msg.fd0560ebbf83d2d5")).clicked()
                                {
                                    actions.push(DecisionAction::SetSshMonitoring(true));
                                }
                            });
                            ui.small(i18n::text("msg.bf818de725fcebe4"));
                        },
                    );
                }

                if show_topic(DecisionTopic::TransferConflicts) {
                    any_shown = true;
                    let summary = if snapshot.transfer_batches.is_empty() {
                        i18n::text("msg.ff0c41fccb647be9").to_owned()
                    } else {
                        snapshot
                            .transfer_batches
                            .iter()
                            .map(|b| format!("{}: {}", b.host_label, b.kind.label()))
                            .collect::<Vec<_>>()
                            .join(" · ")
                    };
                    self.render_card(
                        ui,
                        DecisionTopic::TransferConflicts,
                        i18n::text("msg.9088ca9c0de94ffd"),
                        i18n::text(DecisionTopic::TransferConflicts.title_key()),
                        &summary,
                        DecisionScope::Operation,
                        None,
                        focus_target,
                        |ui| {
                            if snapshot.transfer_batches.is_empty() {
                                ui.small(i18n::text("msg.741de0abafddc919"));
                            } else {
                                for batch in &snapshot.transfer_batches {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.strong(&batch.host_label);
                                        ui.label(batch.kind.label());
                                        if ui.button(i18n::text("msg.4db9a7e53c67efba")).clicked()
                                        {
                                            actions.push(DecisionAction::ResetTransferBatch(
                                                batch.batch_id,
                                            ));
                                        }
                                    });
                                }
                                ui.small(i18n::text("msg.e97357e77a5ebc76"));
                            }
                        },
                    );
                }

                if show_topic(DecisionTopic::ExternalEditor) {
                    any_shown = true;
                    let summary = if snapshot.external_edits.is_empty() {
                        i18n::text("msg.ea4bc99012d90872").to_owned()
                    } else {
                        crate::tr_format!(
                            "msg.b92f11fc7f467ff5",
                            count = snapshot.external_edits.len()
                        )
                    };
                    let mut discard_request: Option<(u64, String)> = None;
                    self.render_card(
                        ui,
                        DecisionTopic::ExternalEditor,
                        i18n::text("msg.9088ca9c0de94ffd"),
                        i18n::text(DecisionTopic::ExternalEditor.title_key()),
                        &summary,
                        DecisionScope::Connection,
                        None,
                        focus_target,
                        |ui| {
                            if snapshot.external_edits.is_empty() {
                                ui.small(i18n::text("msg.ea4bc99012d90872"));
                            } else {
                                for edit in &snapshot.external_edits {
                                    ui.push_id(("ext-edit-decision", edit.edit_id), |ui| {
                                        ui.horizontal_wrapped(|ui| {
                                            ui.strong(&edit.remote_path);
                                            ui.small(&edit.host_label);
                                            ui.small(&edit.status_label);
                                        });
                                        if !edit.error_detail.is_empty() {
                                            ui.colored_label(
                                                Color32::from_rgb(230, 120, 120),
                                                &edit.error_detail,
                                            );
                                        }
                                        ui.horizontal_wrapped(|ui| {
                                            if edit.can_reopen_dialog
                                                && ui
                                                    .button(i18n::text("msg.83f95066c36e2157"))
                                                    .clicked()
                                            {
                                                actions.push(
                                                    DecisionAction::ReopenExternalEditDialog(
                                                        edit.edit_id,
                                                    ),
                                                );
                                            }
                                            if ui
                                                .add_enabled(
                                                    edit.endpoint_active,
                                                    egui::Button::new(i18n::text(
                                                        "msg.a6d3aac8eb14f480",
                                                    )),
                                                )
                                                .clicked()
                                            {
                                                actions.push(DecisionAction::RecheckExternalEdit(
                                                    edit.edit_id,
                                                ));
                                            }
                                            if ui
                                                .button(i18n::text("msg.6bce19179e86db4f"))
                                                .clicked()
                                            {
                                                actions.push(DecisionAction::SaveExternalEditCopy(
                                                    edit.edit_id,
                                                ));
                                            }
                                            if ui
                                                .button(i18n::text("msg.0c0d6a9c50521f19"))
                                                .clicked()
                                            {
                                                discard_request = Some((
                                                    edit.edit_id,
                                                    edit.remote_path.clone(),
                                                ));
                                            }
                                        });
                                    });
                                }
                            }
                        },
                    );
                    if let Some(req) = discard_request {
                        self.pending_discard_external_edit = Some(req);
                    }
                }

                if show_topic(DecisionTopic::AiPermissions) {
                    any_shown = true;
                    let lock_reason = (!snapshot.ai_policy_allowed)
                        .then(|| i18n::text("msg.7f4038cdff214ba3").to_owned());
                    let summary = if snapshot.ai_permissions.is_empty() {
                        i18n::text("msg.eec4ea6f9f4cf648").to_owned()
                    } else {
                        snapshot.ai_permissions.len().to_string()
                    };
                    self.render_card(
                        ui,
                        DecisionTopic::AiPermissions,
                        i18n::text("msg.fc063eb6eb515902"),
                        i18n::text(DecisionTopic::AiPermissions.title_key()),
                        &summary,
                        DecisionScope::Connection,
                        lock_reason.as_deref(),
                        focus_target,
                        |ui| {
                            if !snapshot.ai_enabled && snapshot.ai_policy_allowed {
                                ui.small(i18n::text("msg.5c45980d3b367ebd"));
                            }
                            if let Some(err) = &snapshot.ai_permissions_error {
                                ui_widgets::error_notification(ui, err);
                            }
                            if snapshot.ai_permissions.is_empty() {
                                ui.small(i18n::text("msg.eec4ea6f9f4cf648"));
                            } else {
                                for entry in &snapshot.ai_permissions {
                                    ui.push_id(("ai-perm-row", &entry.scope), |ui| {
                                        ui.strong(&entry.label);
                                        ui.horizontal_wrapped(|ui| {
                                            if let Some(send) = entry.send {
                                                let state = if send {
                                                    i18n::text("msg.160fc361fba9b2aa")
                                                } else {
                                                    i18n::text("msg.efadb7664a4c2dfc")
                                                };
                                                ui.small(format!(
                                                    "{}: {state}",
                                                    i18n::text("msg.5d7d4d9acb3c7b46")
                                                ));
                                                if ui
                                                    .small_button(i18n::text(
                                                        "msg.a152317ae85de7b1",
                                                    ))
                                                    .clicked()
                                                {
                                                    actions.push(
                                                        DecisionAction::RevokeAiPermission {
                                                            scope: entry.scope.clone(),
                                                            kind: AiPermissionTargetKind::ContextSend,
                                                        },
                                                    );
                                                }
                                            }
                                            if let Some(term) = entry.terminal {
                                                let state = if term {
                                                    i18n::text("msg.160fc361fba9b2aa")
                                                } else {
                                                    i18n::text("msg.efadb7664a4c2dfc")
                                                };
                                                ui.small(format!(
                                                    "{}: {state}",
                                                    i18n::text("msg.18f8c742bf9f196c")
                                                ));
                                                if ui
                                                    .small_button(i18n::text(
                                                        "msg.a152317ae85de7b1",
                                                    ))
                                                    .clicked()
                                                {
                                                    actions.push(
                                                        DecisionAction::RevokeAiPermission {
                                                            scope: entry.scope.clone(),
                                                            kind: AiPermissionTargetKind::TerminalCommand,
                                                        },
                                                    );
                                                }
                                            }
                                            if entry.send.is_some() && entry.terminal.is_some()
                                                && ui
                                                    .small_button(i18n::text(
                                                        "msg.878f9f76c06ad87f",
                                                    ))
                                                    .clicked()
                                            {
                                                actions.push(
                                                    DecisionAction::RevokeAiPermission {
                                                        scope: entry.scope.clone(),
                                                        kind: AiPermissionTargetKind::Both,
                                                    },
                                                );
                                            }
                                        });
                                    });
                                }
                            }
                            ui.small(i18n::text("msg.55e46e32c50a9311"));
                            if snapshot.ai_policy_allowed
                                && ui.button(i18n::text("msg.7c8ef82d31bc926e")).clicked()
                            {
                                actions.push(DecisionAction::OpenAiSettings);
                            }
                        },
                    );
                }

                if show_topic(DecisionTopic::TrustedCerts) {
                    any_shown = true;
                    let summary = if snapshot.trusted_cert_count == 0 {
                        i18n::text("msg.b3b2b8f5205cdb03").to_owned()
                    } else {
                        snapshot.trusted_cert_count.to_string()
                    };
                    self.render_card(
                        ui,
                        DecisionTopic::TrustedCerts,
                        i18n::text("msg.541e43a99aa2bc20"),
                        i18n::text("msg.57541cbd58660d45"),
                        &summary,
                        DecisionScope::Profile,
                        None,
                        focus_target,
                        |ui| {
                            if ui.button(i18n::text("msg.45c0ac83a98580ef")).clicked() {
                                actions.push(DecisionAction::OpenKnownHosts);
                            }
                            ui.add_space(4.0);
                            render_trusted_certs(ui);
                        },
                    );
                }

                if show_topic(DecisionTopic::Updates) {
                    any_shown = true;
                    let lock_reason = (!snapshot.update_policy_allowed)
                        .then(|| i18n::text("msg.7f4038cdff214ba3").to_owned());
                    let mut status_parts = Vec::new();
                    if let Some(version) = &snapshot.update_skipped_version {
                        status_parts.push(crate::tr_format!(
                            "msg.75f75f0fcd53463c",
                            version = version
                        ));
                    }
                    if let Some(date) = &snapshot.update_snoozed_until {
                        status_parts.push(crate::tr_format!("msg.d389897a3944f82c", date = date));
                    }
                    let summary = if status_parts.is_empty() {
                        i18n::text("msg.5159984659362177").to_owned()
                    } else {
                        status_parts.join(" · ")
                    };
                    self.render_card(
                        ui,
                        DecisionTopic::Updates,
                        i18n::text("msg.455471db0cfb8950"),
                        i18n::text("msg.455471db0cfb8950"),
                        &summary,
                        DecisionScope::Profile,
                        lock_reason.as_deref(),
                        focus_target,
                        |ui| {
                            if let Some(err) = &snapshot.update_error {
                                ui_widgets::error_notification(ui, err);
                            }
                            ui.horizontal_wrapped(|ui| {
                                if snapshot.update_has_suppression()
                                    && ui
                                        .add_enabled(
                                            snapshot.update_policy_allowed,
                                            egui::Button::new(i18n::text("msg.51a234858eb89c61")),
                                        )
                                        .clicked()
                                {
                                    actions.push(DecisionAction::ResetUpdateSuppression);
                                }
                                if ui
                                    .add_enabled(
                                        snapshot.update_policy_allowed,
                                        egui::Button::new(i18n::text("msg.3ac5a5671b397025")),
                                    )
                                    .clicked()
                                {
                                    actions.push(DecisionAction::CheckUpdatesNow);
                                }
                            });
                        },
                    );
                }

                if show_topic(DecisionTopic::VaultMasterPassword) {
                    any_shown = true;
                    self.render_card(
                        ui,
                        DecisionTopic::VaultMasterPassword,
                        i18n::text("msg.860617d56d94edd8"),
                        i18n::text(DecisionTopic::VaultMasterPassword.title_key()),
                        i18n::text("msg.860617d56d94edd8"),
                        DecisionScope::Profile,
                        None,
                        focus_target,
                        |ui| {
                            ui.small(i18n::text("msg.bb245df6fabb7dcb"));
                            if ui.button(i18n::text("msg.7c8ef82d31bc926e")).clicked() {
                                actions.push(DecisionAction::OpenVaultSettings);
                            }
                        },
                    );
                }

                if show_topic(DecisionTopic::ZoomAndLayout) {
                    any_shown = true;
                    ui.separator();
                    let zoom_value = snapshot
                        .active_connection_label
                        .as_deref()
                        .unwrap_or_else(|| i18n::text("msg.f214d7153877ff9a"));
                    self.render_card(
                        ui,
                        DecisionTopic::ZoomAndLayout,
                        i18n::text(DecisionTopic::ZoomAndLayout.title_key()),
                        i18n::text(DecisionTopic::ZoomAndLayout.title_key()),
                        zoom_value,
                        DecisionScope::Connection,
                        None,
                        focus_target,
                        |ui| {
                            ui.small(i18n::text("msg.a15c5e9abffd28a4"));
                            ui.horizontal_wrapped(|ui| {
                                if ui
                                    .add_enabled(
                                        snapshot.active_connection_label.is_some(),
                                        egui::Button::new(i18n::text("msg.b18017b08a2a5807")),
                                    )
                                    .on_disabled_hover_text(i18n::text("msg.f214d7153877ff9a"))
                                    .clicked()
                                {
                                    actions.push(DecisionAction::ResetActiveConnectionZoom);
                                }
                                if ui.button(i18n::text("msg.33f304c9b69ee03e")).clicked() {
                                    actions.push(DecisionAction::ResetWindowLayout);
                                }
                            });
                        },
                    );
                }

                if !any_shown {
                    ui.label(i18n::text("msg.5c00fc1fac5409c6"));
                }
            });

        ui.separator();
        ui_widgets::dialog_actions(ui, |ui| {
            *close_clicked = ui.button(i18n::text("msg.a7a4033657e89fc9")).clicked();
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn render_card(
        &self,
        ui: &mut egui::Ui,
        topic: DecisionTopic,
        group_heading: &str,
        title: &str,
        current_value: &str,
        scope: DecisionScope,
        policy_lock_reason: Option<&str>,
        focus_target: Option<DecisionTopic>,
        content: impl FnOnce(&mut egui::Ui),
    ) {
        let highlighted = self.highlighted_topic == Some(topic);
        let stroke = if highlighted {
            egui::Stroke::new(1.5_f32, ui.visuals().selection.stroke.color)
        } else {
            ui.visuals().widgets.noninteractive.bg_stroke
        };
        let resp = egui::Frame::group(ui.style())
            .stroke(stroke)
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.small(RichText::new(group_heading).weak());
                    ui.strong(title);
                    ui.small(
                        RichText::new(crate::tr_format!(
                            "msg.2b6945b0d3245e7b",
                            scope = scope.label()
                        ))
                        .weak(),
                    );
                });
                ui.label(crate::tr_format!(
                    "msg.9000add81978a4d1",
                    value = current_value
                ));
                if let Some(reason) = policy_lock_reason {
                    ui.colored_label(
                        Color32::from_rgb(245, 190, 90),
                        crate::tr_format!("msg.e100cc7214ef5c2a", reason = reason),
                    );
                }
                content(ui);
            })
            .response;
        if focus_target == Some(topic) {
            resp.scroll_to_me(Some(egui::Align::TOP));
        }
        ui.add_space(4.0);
    }

    fn show_restore_ordinary_modal(
        &mut self,
        ctx: &egui::Context,
        owner_vp: egui::ViewportId,
        snapshot: &DecisionsSnapshot,
        actions: &mut Vec<DecisionAction>,
    ) {
        if !self.confirm_restore_ordinary {
            return;
        }
        let items = ordinary_reset_preview(snapshot);
        if items.is_empty() {
            self.confirm_restore_ordinary = false;
            return;
        }
        let mut open = true;
        let mut confirmed = false;
        let mut cancelled = false;
        ui_dialogs::Window::new("msg.819c1acd4581f2ee")
            .id(egui::Id::unique("restore-ordinary-prompts-confirm"))
            .owner(owner_vp)
            .open(&mut open)
            .modal(true)
            .collapsible(false)
            .resizable(true)
            .default_width(480.0)
            .show(ctx, |ui| {
                ui.label(i18n::text("msg.82cc2bd963bb8ddd"));
                ui.add_space(4.0);
                for item in &items {
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(format!("• {}", item.title));
                        ui.small(format!("({})", item.current_value));
                    });
                }
                ui.add_space(6.0);
                ui.small(i18n::text("msg.38758fa1d1597b1e"));
                ui.add_space(6.0);
                ui_widgets::dialog_actions(ui, |ui| {
                    cancelled = ui.button(i18n::text("msg.8fbe9b75cbdfbfa6")).clicked();
                    confirmed = ui_widgets::primary_action(ui, i18n::text("msg.407f871778d31070"))
                        .clicked();
                });
                if ui.ctx().input(|i| i.key_pressed(egui::Key::Escape)) {
                    cancelled = true;
                }
            });
        if confirmed {
            self.confirm_restore_ordinary = false;
            actions.push(DecisionAction::RestoreOrdinaryPrompts);
        } else if cancelled || !open {
            self.confirm_restore_ordinary = false;
        }
    }

    fn show_discard_external_edit_modal(
        &mut self,
        ctx: &egui::Context,
        owner_vp: egui::ViewportId,
        actions: &mut Vec<DecisionAction>,
    ) {
        let Some((edit_id, name)) = self.pending_discard_external_edit.clone() else {
            return;
        };
        let mut open = true;
        let mut confirmed = false;
        let mut cancelled = false;
        ui_dialogs::Window::new("msg.0c0d6a9c50521f19")
            .id(egui::Id::unique("discard-external-edit-confirm"))
            .owner(owner_vp)
            .open(&mut open)
            .modal(true)
            .collapsible(false)
            .resizable(false)
            .default_width(440.0)
            .show(ctx, |ui| {
                ui.label(crate::tr_format!("msg.80fc054ed0dee9df", name = &name));
                ui.add_space(6.0);
                ui_widgets::dialog_actions(ui, |ui| {
                    cancelled = ui.button(i18n::text("msg.8fbe9b75cbdfbfa6")).clicked();
                    confirmed =
                        ui_widgets::primary_action(ui, i18n::text("msg.27bca309f5f89bc6"))
                            .clicked();
                });
                if ui.ctx().input(|i| i.key_pressed(egui::Key::Escape)) {
                    cancelled = true;
                }
            });
        if confirmed {
            self.pending_discard_external_edit = None;
            actions.push(DecisionAction::DiscardExternalEdit(edit_id));
        } else if cancelled || !open {
            self.pending_discard_external_edit = None;
        }
    }
}


