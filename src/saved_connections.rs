
use eframe::egui;
pub use quasar_base::saved_profile::*;
use serde::Serialize;
use sha2::{Digest, Sha256};

pub(crate) fn register_cert_backends() {
    quasar_rdp::register_rdp_cert_backend();
    register_cert_backend(
        CertProtocol::Vnc,
        CertBackend {
            list: || {
                crate::vnc_tls::list_trusted_certs().map(|list| {
                    list.into_iter()
                        .map(|cert| TrustedCertRecord {
                            key: cert.key,
                            endpoint: cert.endpoint,
                            route: cert.route,
                            fingerprint: cert.fingerprint,
                        })
                        .collect()
                })
            },
            revoke: crate::vnc_tls::revoke_trusted_cert,
        },
    );
    register_cert_backend(
        CertProtocol::Ftps,
        CertBackend {
            list: || {
                crate::ftp::list_trusted_certs().map(|list| {
                    list.into_iter()
                        .map(|cert| TrustedCertRecord {
                            key: cert.key,
                            endpoint: cert.endpoint,
                            route: cert.route,
                            fingerprint: cert.fingerprint,
                        })
                        .collect()
                })
            },
            revoke: crate::ftp::revoke_trusted_cert,
        },
    );
}



pub fn collect(
    ftp: &crate::ftp_ui::Manager,
    s3: &crate::s3_browser::Browser,
    rdp: &crate::rdp::Manager,
    vnc: &crate::vnc::Manager,
    ports: &crate::ports::Manager,
) -> Vec<Entry> {
    let mut entries = ftp.saved_entries();
    entries.extend(s3.saved_entries());
    entries.extend(rdp.saved_entries());
    entries.extend(vnc.saved_entries());
    entries.extend(ports.saved_entries());
    entries
}



#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CardAction {
    Connect,
    Disconnect,
    Edit,
    Duplicate,
    Remove,
    Shortcut,
    Trace,
    RunOnHosts,
    DeployPublicKey,
    TrustedCerts,
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) trait EntryExt {
    fn card(&self, ui: &mut egui::Ui, selected: bool) -> Card;
    fn card_with_registry(
        &self,
        ui: &mut egui::Ui,
        selected: bool,
        registry: Option<&crate::env_labels::Registry>,
    ) -> Card;
}

#[cfg_attr(not(test), allow(dead_code))]
impl EntryExt for Entry {
    fn card(&self, ui: &mut egui::Ui, selected: bool) -> Card {
        self.card_with_registry(ui, selected, None)
    }

    fn card_with_registry(
        &self,
        ui: &mut egui::Ui,
        selected: bool,
        registry: Option<&crate::env_labels::Registry>,
    ) -> Card {
        let policy = crate::enterprise_policy::current();
        let resolved = registry.map(|reg| reg.resolve(&self.environment));
        let mut card = card_with_env_and_policy(
            ui,
            &self.name,
            &self.detail,
            self.kind.label(),
            selected,
            resolved.as_ref().filter(|e| !e.is_none()),
            self.allowed_by_policy(&policy),
        );
        card.rdp = self.kind == Kind::Rdp;
        card.cert_trust = self.cert_trust;
        card
    }
}

pub(crate) struct Card {
    rdp: bool,
    cert_trust: bool,
    predefined: bool,
    pub(crate) ssh: bool,
    pub(crate) disconnectable: bool,
    pub(crate) selection_has_ssh: bool,
    pub(crate) policy_allowed: bool,
    pub(crate) response: egui::Response,
    edit: Option<egui::Response>,
    remove: Option<egui::Response>,
}

impl Card {
    #[allow(dead_code)]
    pub(crate) fn with_selection_ssh(mut self, has_ssh: bool) -> Self {
        self.selection_has_ssh = has_ssh;
        self
    }

    #[allow(dead_code)]
    pub(crate) fn with_policy_allowed(mut self, allowed: bool) -> Self {
        self.policy_allowed = allowed;
        if !allowed {
            self.edit = None;
        }
        self
    }

    pub(crate) fn action(&self, shortcut: Option<bool>) -> Option<CardAction> {
        let mut action = if !self.predefined
            && self.policy_allowed
            && self.edit.as_ref().is_some_and(egui::Response::clicked)
        {
            Some(CardAction::Edit)
        } else if !self.predefined && self.remove.as_ref().is_some_and(egui::Response::clicked) {
            Some(CardAction::Remove)
        } else {
            None
        };
        self.response.context_menu(|ui| {
            crate::ui_widgets::configure_singleline_menu(ui);
            let mut prev_group: Option<u8> = None;
            let policy = crate::enterprise_policy::current();
            let card_item_enabled = if self.policy_allowed {
                Some(true)
            } else if policy.hide_disabled_ui {
                None
            } else {
                Some(false)
            };
            let run_on_hosts_enabled = if !(self.ssh || self.selection_has_ssh) {
                None
            } else if policy.allow_ssh {
                Some(true)
            } else if policy.hide_disabled_ui {
                None
            } else {
                Some(false)
            };
            let deploy_key_enabled = if !self.ssh {
                None
            } else if policy.allow_ssh && self.policy_allowed {
                Some(true)
            } else if policy.hide_disabled_ui {
                None
            } else {
                Some(false)
            };
            let trace_enabled = if !self.rdp { None } else { card_item_enabled };
            let cert_trust_enabled = self.cert_trust.then_some(true);
            let shortcut_enabled = shortcut.and_then(|s| {
                if self.policy_allowed {
                    Some(s)
                } else if policy.hide_disabled_ui {
                    None
                } else {
                    Some(false)
                }
            });
            let disconnect_enabled = self.disconnectable.then_some(true);
            let editable_enabled = if self.predefined { None } else { card_item_enabled };
            let remove_enabled = (!self.predefined).then_some(true);
            for (group, label, shortcut_text, item, enabled) in [
                (
                    0,
                    "msg.36b4c0b07f08c596",
                    "Enter",
                    CardAction::Connect,
                    card_item_enabled,
                ),
                (
                    0,
                    "msg.bb5bdd176cdf98df",
                    "",
                    CardAction::Disconnect,
                    disconnect_enabled,
                ),
                (
                    0,
                    "msg.d5c89404dda1b3cc",
                    "",
                    CardAction::RunOnHosts,
                    run_on_hosts_enabled,
                ),
                (
                    0,
                    "msg.405203f2169d9221",
                    "",
                    CardAction::DeployPublicKey,
                    deploy_key_enabled,
                ),
                (
                    0,
                    "msg.b6dd7a886604c727",
                    "",
                    CardAction::Trace,
                    trace_enabled,
                ),
                (
                    1,
                    "msg.4bc581e8d7c99bc8",
                    "F2",
                    CardAction::Edit,
                    editable_enabled,
                ),
                (
                    1,
                    "msg.405d7000d00d7ca6",
                    "Ctrl+D",
                    CardAction::Duplicate,
                    editable_enabled,
                ),
                (
                    1,
                    "msg.2cda808f9413e185",
                    "",
                    CardAction::Shortcut,
                    if self.predefined { None } else { shortcut_enabled },
                ),
                (
                    1,
                    "msg.ee2abb32ad93511d",
                    "",
                    CardAction::TrustedCerts,
                    cert_trust_enabled,
                ),
                (2, "msg.2dc5cc03535b33b3", "Del", CardAction::Remove, remove_enabled),
            ] {
                if let Some(enabled) = enabled {
                    if prev_group.is_some_and(|prev| prev != group) {
                        ui.separator();
                    }
                    prev_group = Some(group);
                    let mut button = egui::Button::new(crate::i18n::text(label));
                    if !shortcut_text.is_empty() {
                        button = button.shortcut_text(shortcut_text);
                    }
                    let mut response = ui.add_enabled(enabled, button);
                    if !enabled {
                        response = response
                            .on_disabled_hover_text(crate::i18n::text("msg.7f4038cdff214ba3"));
                    }
                    
                    if response.clicked() {
                        action = Some(item);
                        ui.close();
                    }
                }
            }
        });
        let keyboard_target = self.response.has_focus()
            || self.response.ctx.data(|data| {
                data.get_temp::<bool>(egui::Id::unique("connection-tree-keyboard-target"))
                    .unwrap_or(false)
            });
        let text_edit_focused = self
            .response
            .ctx
            .memory(|m| m.focused())
            .is_some_and(|id| egui::TextEdit::load_state(&self.response.ctx, id).is_some());
        if action.is_none()
            && keyboard_target
            && !text_edit_focused
            && !crate::ui_dialogs::modal_is_open(&self.response.ctx)
        {
            if self
                .response
                .ctx
                .input_mut(|i| consume_key_exact(i, egui::Modifiers::NONE, egui::Key::Enter))
            {
                if self.policy_allowed {
                    action = Some(CardAction::Connect);
                }
            } else if !self.predefined
                && self
                    .response
                    .ctx
                    .input_mut(|i| consume_key_exact(i, egui::Modifiers::NONE, egui::Key::F2))
            {
                if self.policy_allowed {
                    action = Some(CardAction::Edit);
                }
            } else if !self.predefined
                && self
                    .response
                    .ctx
                    .input_mut(|i| consume_key_exact(i, egui::Modifiers::COMMAND, egui::Key::D))
            {
                if self.policy_allowed {
                    action = Some(CardAction::Duplicate);
                }
            } else if !self.predefined
                && self
                    .response
                    .ctx
                    .input_mut(|i| consume_key_exact(i, egui::Modifiers::NONE, egui::Key::Delete))
            {
                action = Some(CardAction::Remove);
            }
        }
        action
    }
}


#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn card(
    ui: &mut egui::Ui,
    name: &str,
    address: &str,
    details: &str,
    selected: bool,
) -> Card {
    card_with_env(ui, name, address, details, selected, None)
}

pub(crate) fn card_with_env(
    ui: &mut egui::Ui,
    name: &str,
    address: &str,
    details: &str,
    selected: bool,
    env: Option<&crate::env_labels::ResolvedEnvironment>,
) -> Card {
    let policy_allowed = if details.starts_with("SSH · ") || details.contains(" · SSH · ") {
        crate::enterprise_policy::current().allow_ssh
    } else {
        true
    };
    card_with_env_and_policy(ui, name, address, details, selected, env, policy_allowed)
}

pub(crate) fn card_predefined(
    ui: &mut egui::Ui,
    name: &str,
    address: &str,
    details: &str,
    selected: bool,
) -> Card {
    card_inner(ui, name, address, details, selected, None, true, true)
}

pub(crate) fn card_with_env_and_policy(
    ui: &mut egui::Ui,
    name: &str,
    address: &str,
    details: &str,
    selected: bool,
    env: Option<&crate::env_labels::ResolvedEnvironment>,
    policy_allowed: bool,
) -> Card {
    card_inner(ui, name, address, details, selected, env, policy_allowed, false)
}

#[allow(clippy::too_many_arguments)]
fn card_inner(
    ui: &mut egui::Ui,
    name: &str,
    address: &str,
    details: &str,
    selected: bool,
    env: Option<&crate::env_labels::ResolvedEnvironment>,
    policy_allowed: bool,
    predefined: bool,
) -> Card {
    use crate::ui_widgets::{paint_icon, Icon, CONTROL, GAP};

    let selection_has_ssh = ui
        .ctx()
        .data(|data| data.get_temp::<bool>(egui::Id::unique("connection-tree-selection-has-ssh")))
        .unwrap_or(false);
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 54.0_f32), egui::Sense::hover());
    let id = ui.scope_id().with("saved-connection-card");
    let response = ui.interact(rect, id, egui::Sense::click_and_drag());
    if response.clicked() || response.secondary_clicked() {
        response.request_focus();
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::Role::Button,
            policy_allowed,
            selected,
            name,
        )
    });
    let edit_id = id.with("edit");
    let remove_id = id.with("remove");
    let focus = ui.memory(|memory| memory.focused());
    let visuals = ui.style().interact(&response);
    let interact_text_color = visuals.text_color();
    let env_active = env.filter(|e| !e.is_none());
    let base_stroke = if selected {
        ui.visuals().selection.stroke
    } else if env_active.is_some_and(|e| e.is_prod()) {
        egui::Stroke::new(1.0_f32, env_active.unwrap().border_color())
    } else {
        visuals.bg_stroke
    };
    let (fill, stroke) = if policy_allowed {
        (visuals.weak_bg_fill, base_stroke)
    } else {
        (
            visuals.weak_bg_fill.gamma_multiply(0.55),
            if selected {
                base_stroke
            } else {
                egui::Stroke::new(base_stroke.width, base_stroke.color.gamma_multiply(0.5))
            },
        )
    };
    ui.painter()
        .rect(rect.shrink(1.0_f32), 5.0_f32, fill, stroke, egui::StrokeKind::Inside);
    if response.has_focus() {
        crate::ui_widgets::paint_button_focus_ring(ui, rect.shrink(1.0_f32), 5.0_f32);
    }

    let remove_rect = egui::Rect::from_min_size(
        egui::pos2(
            rect.right() - CONTROL - 4.0_f32,
            rect.center().y - CONTROL / 2.0_f32,
        ),
        egui::vec2(CONTROL, CONTROL),
    );
    let edit_rect = remove_rect.translate(egui::vec2(-CONTROL - GAP, 0.0_f32));
    let show_actions = !predefined
        && rect.contains_rect(edit_rect)
        && (selected
            || ui.rect_contains_pointer(rect)
            || [id, edit_id, remove_id]
                .into_iter()
                .any(|id| focus == Some(id)));
    let text_left = rect.left() + 8.0_f32;
    let text_right = if show_actions {
        edit_rect.left() - 3.0_f32
    } else {
        rect.right() - 8.0_f32
    };
    if text_right > text_left {
        let mut title_right = text_right;
        if let Some(env_badge) = env_active {
            let max_badge_w =
                ((text_right - text_left) * 0.45_f32).min(text_right - text_left - 20.0_f32);
            if max_badge_w >= 24.0_f32 {
                let slot = egui::Rect::from_min_size(
                    egui::pos2(text_right - max_badge_w, rect.top() + 3.0_f32),
                    egui::vec2(max_badge_w, 17.0_f32),
                );
                if let Some(badge_rect) =
                    crate::env_labels::draw_badge_at(ui, slot, true, env_badge)
                {
                    title_right = badge_rect.left() - 4.0_f32;
                }
            }
        }
        let painter = ui.painter_at(egui::Rect::from_min_max(
            egui::pos2(text_left, rect.top()),
            egui::pos2(text_right, rect.bottom()),
        ));
        let title_color = if policy_allowed {
            interact_text_color
        } else {
            interact_text_color.gamma_multiply(0.45)
        };
        let sub_color = if policy_allowed {
            ui.visuals().weak_text_color()
        } else {
            ui.visuals().weak_text_color().gamma_multiply(0.45)
        };
        for (text, y, size, color, row_right) in [
            (name, 4.0_f32, 13.0_f32, title_color, title_right),
            (address, 21.0_f32, 11.0_f32, sub_color, text_right),
            (details, 36.0_f32, 11.0_f32, sub_color, text_right),
        ] {
            let mut job = egui::text::LayoutJob::simple_singleline(
                text.to_owned(),
                egui::FontId::proportional(size),
                color,
            );
            job.wrap.max_width = (row_right - text_left).max(1.0_f32);
            job.wrap.max_rows = 1;
            painter.galley(
                egui::pos2(text_left, rect.top() + y),
                painter.layout_job(job),
                color,
            );
        }
    }
    let action = |ui: &egui::Ui, rect, id, icon, key, enabled: bool| {
        let label = crate::i18n::text(key);
        let sense = if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        };
        let button = ui.interact(rect, id, sense);
        button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
        let mut fg = ui.style().interact(&button).fg_stroke;
        if !enabled {
            fg.color = fg.color.gamma_multiply(0.35);
        }
        paint_icon(ui, rect.shrink(5.0_f32), icon, fg);
        if enabled && button.has_focus() {
            crate::ui_widgets::paint_button_focus_ring(ui, rect, 4.0_f32);
        }
        if enabled {
            button.on_hover_text(label)
        } else {
            button.on_hover_text(crate::i18n::text("msg.7f4038cdff214ba3"))
        }
    };
    let (edit, remove) = if show_actions {
        let edit_resp = action(
            ui,
            edit_rect,
            edit_id,
            Icon::Edit,
            "msg.4bc581e8d7c99bc8",
            policy_allowed,
        );
        (
            policy_allowed.then_some(edit_resp),
            Some(action(
                ui,
                remove_rect,
                remove_id,
                Icon::Delete,
                "msg.b2d6955c370e384a",
                true,
            )),
        )
    } else {
        (None, None)
    };
    
    let hover = if policy_allowed {
        format!("{name}\n{address}\n{details}")
    } else {
        format!(
            "{name}\n{address}\n{details}\n{}",
            crate::i18n::text("msg.7f4038cdff214ba3")
        )
    };
    Card {
        rdp: false,
        cert_trust: false,
        predefined,
        ssh: false,
        disconnectable: false,
        selection_has_ssh,
        policy_allowed,
        response: response.on_hover_text(hover),
        edit,
        remove,
    }
}




pub(crate) fn credential_key(protocol: &str, identity: impl Serialize) -> String {
    format!(
        "{protocol}:{:x}",
        Sha256::digest(serde_json::to_vec(&identity).expect("credential identity"))
    )
}
#[derive(Default)]
pub(crate) struct PasswordState {
    key: String,
    requested_key: String,
    requested: bool,
    pub(crate) load: bool,
    pub(crate) connect: bool,
    pub(crate) save: bool,
    connect_key: Option<String>,
    epoch: u64,
    waiting: bool,
    autofilled: bool,
}


impl PasswordState {
    pub fn arm_connect(&mut self) {
        self.connect = true;
        self.connect_key = None;
        self.requested = false;
    }
    #[allow(dead_code)]
    pub(crate) fn is_autofilled(&self) -> bool {
        self.autofilled
    }
    #[allow(dead_code)]
    pub(crate) fn mark_manual(&mut self) {
        self.autofilled = false;
    }
    pub(crate) fn field(&mut self, ui: &mut egui::Ui, password: &mut String) {
        ui.horizontal(|ui| {
            let field_width = (ui.available_width()
                - crate::ui_widgets::CONTROL
                - ui.spacing().item_spacing.x)
                .max(48.0);
            let response = crate::ui_widgets::secret_text_edit_enabled(
                ui,
                true,
                ui.make_persistent_id("saved-password-field"),
                Some(egui::vec2(field_width, ui.spacing().interact_size.y)),
                password,
            );
            if response.changed() {
                self.autofilled = false;
            }
            if crate::ui_widgets::icon_button(
                ui,
                crate::ui_widgets::Icon::Vault,
                crate::i18n::text("msg.21ad6639e17daf9c"),
                false,
                true,
            )
            .clicked()
            {
                self.load = true;
            }
        });
    }
    
    pub(crate) fn prepare_without_store(
        &mut self,
        vault: &mut crate::vault::Manager,
        visible: bool,
        key: String,
        password: &mut zeroize::Zeroizing<String>,
    ) -> bool {
        self.prepare_without_store_with_fallback(vault, visible, key, None, password)
    }
    pub(crate) fn prepare_without_store_with_fallback(
        &mut self,
        vault: &mut crate::vault::Manager,
        visible: bool,
        key: String,
        fallback_key: Option<&str>,
        password: &mut zeroize::Zeroizing<String>,
    ) -> bool {
        use zeroize::Zeroize;
        let fallback_key = fallback_key.filter(|k| !k.is_empty() && *k != key);
        if !visible {
            self.waiting = false;
            self.load = false;
            self.save = false;
            self.connect = false;
            self.connect_key = None;
            self.requested = false;
            self.requested_key.clear();
            self.autofilled = false;
            return false;
        }
        if self.waiting && vault.cancellation_epoch() != self.epoch {
            self.waiting = false;
            self.save = false;
            self.connect = false;
            self.connect_key = None;
            self.requested = true;
            self.requested_key.clear();
        }
        if self.connect && self.connect_key.is_none() {
            self.connect_key = Some(key.clone());
        }
        if self.connect_key.as_ref().is_some_and(|bound| bound != &key) {
            self.connect = false;
            self.connect_key = None;
        }
        if self.key != key {
            if !self.key.is_empty() && self.autofilled {
                password.zeroize();
                self.autofilled = false;
            }
            self.key = key.clone();
            self.requested = false;
            self.waiting = false;
            self.requested_key.clear();
        }
        let has_saved_key = vault.is_unlocked()
            && (vault.has_key(&key) || fallback_key.is_some_and(|k| vault.has_key(k)));
        if self.load
            || (!self.requested
                && password.is_empty()
                && (has_saved_key
                    || (self.connect && !vault.is_unlocked() && vault.may_have_vault())))
        {
            if self.load {
                password.zeroize();
                self.autofilled = false;
            }
            self.load = false;
            self.requested = true;
            self.epoch = vault.cancellation_epoch();
            let target_key = if vault.is_unlocked() && !vault.has_key(&key) {
                fallback_key
                    .filter(|k| vault.has_key(k))
                    .map(str::to_owned)
                    .unwrap_or_else(|| key.clone())
            } else {
                key.clone()
            };
            self.requested_key = target_key.clone();
            self.waiting = vault.request_key(target_key);
        }
        if self.waiting && vault.available() {
            let active_key = if self.requested_key.is_empty() {
                key.as_str()
            } else {
                self.requested_key.as_str()
            };
            if !vault.has_key(active_key) {
                if let Some(fallback) =
                    fallback_key.filter(|k| *k != active_key && vault.has_key(k))
                {
                    self.epoch = vault.cancellation_epoch();
                    self.requested_key = fallback.to_owned();
                    self.waiting = vault.request_key(fallback.to_owned());
                } else {
                    self.waiting = false;
                    self.requested_key.clear();
                }
            }
        }
        if self.save || self.connect && !self.waiting {
            self.save = false;
            if self.connect && !self.waiting {
                self.connect = false;
                self.connect_key = None;
                return true;
            }
        }
        false
    }
    pub(crate) fn identity_changed(&self, key: &str) -> bool {
        self.autofilled && !self.key.is_empty() && self.key != key
    }
    pub(crate) fn fill(
        &mut self,
        key: &str,
        credentials: &crate::vault::Credentials,
        password: &mut String,
    ) -> bool {
        let matches =
            self.key == key || (!self.requested_key.is_empty() && self.requested_key == key);
        if self.waiting && matches {
            let accepted = password.is_empty();
            if accepted {
                *password = credentials.password.clone();
                self.autofilled = !password.is_empty();
            }
            self.waiting = false;
            self.requested_key.clear();
            return accepted;
        }
        false
    }
}



