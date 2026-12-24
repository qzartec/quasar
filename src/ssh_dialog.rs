use crate::sftp::{AuthPrompt, AuthSource, Event, Trust};
use eframe::egui;
use std::sync::mpsc;
use zeroize::Zeroizing;

const WAIT_KEY: &str = "msg.ed3891ae6ea3d908";
const WAIT_PASSPHRASE: &str = "msg.a1917be5eaaba586";
const WAIT_RESPONSE: &str = "msg.f702597b3dea59cc";
const REJECTED_KEY: &str = "msg.2a90373efc483f71";
const SIGNING_IN: &str = "msg.e5024bc5bba92efd";
const CANCELLED: &str = "msg.f0ab4f33b9a78fb2";
const WAIT_SMARTCARD_PIN: &str = "msg.853118ef35f85fbc";
const SMARTCARD_PIN_TITLE: &str = "msg.e50700999ab433a8";
const SMARTCARD_SIGN_IN_TITLE: &str = "msg.627a49286089c983";
const PIV_CHECKBOX: &str = "msg.da385bec47006069";
const PIV_CHECKBOX_HINT: &str = "msg.f67842913fddc938";
const PIV_WINDOWS_ONLY: &str = "msg.8c933b007ea806b9";
const PIV_SLOT_LABEL: &str = "msg.ce157f2d8a69e39d";
const CANCEL_BUTTON: &str = "msg.8fbe9b75cbdfbfa6";
const TOUCH_ACCENT: egui::Color32 = egui::Color32::from_rgb(76, 224, 118);
const TOUCH_FILL: egui::Color32 = egui::Color32::from_rgb(17, 22, 19);

pub(crate) fn auth_title_key(source: AuthSource) -> &'static str {
    match source {
        AuthSource::SmartCardPin => SMARTCARD_PIN_TITLE,
        AuthSource::PrivateKey => "msg.8d10596ba7cc98fe",
        AuthSource::Server | AuthSource::Password => "msg.e4d557ef8fa947ba",
    }
}

pub(crate) fn smartcard_touch_window_title() -> &'static str {
    SMARTCARD_SIGN_IN_TITLE
}

pub(crate) fn smartcard_touch_card(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    text: &str,
) -> bool {
    let mut cancel = false;
    crate::ui_automation::begin_frame(
        ui.ctx(),
        "ssh.smartcard_touch",
        crate::ui_automation::WindowSecurityClass::AuthChallenge,
    );
    let response = egui::Frame::NONE
        .fill(TOUCH_FILL)
        .stroke(egui::Stroke::new(1.5_f32, TOUCH_ACCENT))
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().color(TOUCH_ACCENT));
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(text)
                            .strong()
                            .color(egui::Color32::from_rgb(226, 240, 230)),
                    )
                    .wrap(),
                );
            });
            crate::ui_widgets::dialog_actions(ui, |ui| {
                let button = ui.button(crate::i18n::text(CANCEL_BUTTON));
                
                if button.clicked() {
                    cancel = true;
                }
            });
        })
        .response;
    crate::ui_automation::register_secret_rect(
        ui.ctx(),
        response.rect,
        crate::ui_automation::UiRole::Modal,
        Some("ssh.smartcard_touch"),
    );
    crate::ui_automation::end_frame(ui.ctx());
    
    #[cfg(not(test))]
    let _ = (response, id_salt);
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
    cancel
}

pub(crate) enum DialogStatus {
    Phrase(&'static str),
    External(String),
    Notice(crate::sftp::NoticeKind, std::sync::Arc<anyhow::Error>),
    Failure(std::sync::Arc<anyhow::Error>),
}

struct Key {
    host: String,
    fingerprint: String,
    previous: Option<String>,
    confirm_suffix: String,
    answer: mpsc::Sender<Trust>,
}

pub fn expected_fingerprint_suffix(fingerprint: &str) -> String {
    let trimmed = fingerprint.trim();
    let payload = trimmed.strip_prefix("SHA256:").unwrap_or(trimmed);
    let chars: Vec<char> = payload.chars().collect();
    let start = chars.len().saturating_sub(6);
    chars[start..].iter().collect()
}
struct Authentication {
    source: AuthSource,
    host: String,
    username: String,
    instructions: String,
    prompts: Vec<AuthPrompt>,
    responses: Vec<Zeroizing<String>>,
    answer: mpsc::Sender<Option<Vec<Zeroizing<String>>>>,
    focus: bool,
}

#[derive(Default)]
pub(crate) struct Dialog {
    key: Option<Key>,
    authentication: Option<Authentication>,
    smartcard_touch: Option<String>,
    touch_cancel_requested: bool,
    pending_notice: Option<(
        crate::sftp::NoticeKind,
        std::sync::Arc<anyhow::Error>,
        String,
    )>,
    pending_failure: Option<std::sync::Arc<anyhow::Error>>,
}

impl Dialog {
    pub fn active(&self) -> bool {
        self.key.is_some() || self.authentication.is_some() || self.smartcard_touch.is_some()
    }
    #[allow(dead_code)]
    pub fn smartcard_touch(&self) -> Option<&str> {
        self.smartcard_touch.as_deref()
    }
    #[allow(dead_code)]
    pub fn take_touch_cancel_requested(&mut self) -> bool {
        std::mem::take(&mut self.touch_cancel_requested)
    }
    #[allow(dead_code)]
    pub fn has_otp_prompt(&self) -> bool {
        self.authentication.as_ref().is_some_and(|auth| {
            auth.prompts
                .iter()
                .any(|prompt| crate::ssh_totp::is_otp_prompt(&prompt.text))
        })
    }
    pub fn accept(&mut self, event: Event) -> Option<DialogStatus> {
        match event {
            Event::Trust {
                host,
                fingerprint,
                previous_fingerprint,
                answer,
            } => {
                let confirm_suffix = expected_fingerprint_suffix(&fingerprint);
                self.key = Some(Key {
                    host,
                    fingerprint,
                    previous: previous_fingerprint,
                    confirm_suffix,
                    answer,
                });
                Some(DialogStatus::Phrase(WAIT_KEY))
            }
            Event::Authentication {
                source,
                host,
                username,
                instructions,
                prompts,
                answer,
            } => {
                let responses = (0..prompts.len())
                    .map(|_| Zeroizing::new(String::new()))
                    .collect();
                self.smartcard_touch = None;
                self.authentication = Some(Authentication {
                    source,
                    host,
                    username,
                    instructions,
                    prompts,
                    responses,
                    answer,
                    focus: true,
                });
                Some(DialogStatus::Phrase(match source {
                    AuthSource::PrivateKey => WAIT_PASSPHRASE,
                    AuthSource::SmartCardPin => WAIT_SMARTCARD_PIN,
                    AuthSource::Server | AuthSource::Password => WAIT_RESPONSE,
                }))
            }
            Event::SmartCardTouch(Some(message)) => {
                self.smartcard_touch = Some(message.clone());
                Some(DialogStatus::External(message))
            }
            Event::SmartCardTouch(None) => self
                .smartcard_touch
                .take()
                .map(|_| DialogStatus::Phrase(SIGNING_IN)),
            Event::Connected { .. } | Event::Disconnected => {
                self.smartcard_touch = None;
                None
            }
            Event::NoticeDetail {
                kind,
                error,
                original,
            } => {
                self.pending_notice = Some((kind, error, original));
                None
            }
            Event::ConnectionFailureDetail(error) => {
                self.pending_failure = Some(error);
                None
            }
            Event::Notice(message) => {
                if self
                    .pending_notice
                    .as_ref()
                    .is_some_and(|(_, _, original)| original == &message)
                {
                    let (kind, error, _) =
                        self.pending_notice.take().expect("matching notice exists");
                    Some(DialogStatus::Notice(kind, error))
                } else {
                    Some(DialogStatus::External(message))
                }
            }
            Event::ConnectionFailed(message) => {
                self.smartcard_touch = None;
                Some(match self.pending_failure.take() {
                    Some(error) => DialogStatus::Failure(error),
                    None => DialogStatus::External(message),
                })
            }
            _ => None,
        }
    }
    #[allow(dead_code)]
    pub fn clear(&mut self) {
        self.pending_notice = None;
        self.pending_failure = None;
        self.smartcard_touch = None;
        if let Some(key) = self.key.take() {
            let _ = key.answer.send(Trust::Reject);
        }
        if let Some(auth) = self.authentication.take() {
            let _ = auth.answer.send(None);
        }
    }
    pub fn show(&mut self, ui: &mut egui::Ui) -> Option<&'static str> {
        let mut status = None;
        let mut trust = None;
        if let Some(key) = &mut self.key {
            crate::ui_automation::begin_frame(
                ui.ctx(),
                "ssh.host_key_trust",
                crate::ui_automation::WindowSecurityClass::ProtectedConfirm,
            );
            ui.strong(crate::i18n::phrase(
                "msg.92001f08c506aac7",
                &[("host", key.host.clone())],
            ));
            if let Some(previous) = &key.previous {
                ui.colored_label(
                    egui::Color32::LIGHT_RED,
                    crate::i18n::text("msg.9fbd7e65d2a19541"),
                );
                ui.label(crate::i18n::text("msg.1bb5cf1d3ce4d1a4"));
                crate::ui_widgets::copyable_monospace(ui, previous);
                ui.label(crate::i18n::text("msg.eca9bf6d9c5a1154"));
                crate::ui_widgets::copyable_monospace(ui, &key.fingerprint);
                ui.label(crate::i18n::text("msg.9de500025a5bb146"));
                ui.label(crate::i18n::text(
                    "msg.8b077d22e435e806",
                ));
                let expected = expected_fingerprint_suffix(&key.fingerprint);
                ui.horizontal(|ui| {
                    crate::ui_widgets::field_label(ui, crate::i18n::text("msg.14b421ff5a5c6ce6"));
                    let _ = crate::ui_widgets::pasteable_singleline_with_id(
                        ui,
                        egui::Id::unique("ssh-changed-host-key-suffix"),
                        egui::TextEdit::singleline(&mut key.confirm_suffix)
                            .desired_width(f32::INFINITY)
                            .char_limit(64)
                            .hint_text(crate::i18n::text("msg.14b421ff5a5c6ce6")),
                    );
                });
                let suffix_matches =
                    !expected.is_empty() && key.confirm_suffix.trim() == expected;
                let _ = ui.input_mut(|input| {
                    input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                });
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    if ui
                        .add_enabled(
                            suffix_matches,
                            egui::Button::new(crate::i18n::text("msg.d3f7eb2f1b10b1bf")),
                        )
                        .clicked()
                        && suffix_matches
                    {
                        trust = Some(Trust::Replace(key.fingerprint.clone()));
                    }
                    if crate::ui_widgets::primary_action(
                        ui,
                        crate::i18n::text("msg.37f1e10f827ad204"),
                    )
                    .clicked()
                    {
                        trust = Some(Trust::Reject);
                    }
                });
            } else {
                crate::ui_widgets::copyable_monospace(ui, &key.fingerprint);
                ui.label(crate::i18n::text("msg.b8c060566ae1f83e"));
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    if ui
                        .button(crate::i18n::text("msg.37f1e10f827ad204"))
                        .clicked()
                    {
                        trust = Some(Trust::Reject);
                    }
                    if ui
                        .button(crate::i18n::text("msg.37e5b821950cb89b"))
                        .clicked()
                    {
                        trust = Some(Trust::Once);
                    }
                    if crate::ui_widgets::primary_action(
                        ui,
                        crate::i18n::text("msg.19aa9a878ef5ebcc"),
                    )
                    .clicked()
                    {
                        trust = Some(Trust::Remember);
                    }
                });
            }
            if trust.is_none()
                && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
            {
                trust = Some(Trust::Reject);
            }
            crate::ui_automation::end_frame(ui.ctx());
        }
        if let Some(trust) = trust {
            status = Some(if matches!(&trust, Trust::Reject) {
                REJECTED_KEY
            } else {
                SIGNING_IN
            });
            if let Some(key) = self.key.take() {
                let _ = key.answer.send(trust);
            }
        }
        if self.authentication.is_none() {
            if let Some(message) = self.smartcard_touch.clone() {
                if smartcard_touch_card(ui, "ssh-dialog", &message) {
                    self.smartcard_touch = None;
                    self.touch_cancel_requested = true;
                    status = Some(CANCELLED);
                }
            }
        }
        let mut submit = None;
        if let Some(auth) = &mut self.authentication {
            crate::ui_automation::begin_frame(
                ui.ctx(),
                "ssh.auth_challenge",
                crate::ui_automation::WindowSecurityClass::AuthChallenge,
            );
            let auth_rect = ui
                .vertical(|ui| {
                    ui.strong(format!(
                        "{} · {}",
                        crate::i18n::text(auth_title_key(auth.source)),
                        auth.host
                    ));
                    if !auth.username.is_empty() {
                        ui.label(&auth.username);
                    }
                    if !auth.instructions.is_empty() {
                        ui.label(&auth.instructions);
                    }
                    let mut enter = false;
                    let mut next_focus: Option<usize> = None;
                    let count = auth.prompts.len();
                    egui::ScrollArea::vertical()
                        .max_height(220.0)
                        .show(ui, |ui| {
                            for (index, (prompt, answer)) in
                                auth.prompts.iter().zip(&mut auth.responses).enumerate()
                            {
                                if crate::ssh_totp::is_otp_prompt(&prompt.text) {
                                    ui.small(crate::i18n::text("msg.085c7501b3806d97"));
                                }
                                let field = ui
                                    .horizontal(|ui| {
                                        crate::ui_widgets::field_label(ui, &prompt.text);
                                        if prompt.echo {
                                            crate::ui_widgets::pasteable_singleline(
                                                ui,
                                                egui::TextEdit::singleline(&mut **answer)
                                                    .char_limit(4096),
                                            )
                                        } else {
                                            crate::ui_widgets::secret_text_edit_enabled(
                                                ui,
                                                ui.is_enabled(),
                                                ui.make_persistent_id(("ssh-auth-prompt", index)),
                                                None,
                                                &mut **answer,
                                            )
                                        }
                                    })
                                    .inner;
                                if (auth.focus && index == 0) || next_focus == Some(index) {
                                    field.request_focus();
                                }
                                if field.lost_focus()
                                    && ui.input(|input| input.key_pressed(egui::Key::Enter))
                                {
                                    if index + 1 < count {
                                        next_focus = Some(index + 1);
                                    } else {
                                        enter = true;
                                    }
                                }
                            }
                        });
                    if count == 0
                        && ui.input_mut(|input| {
                            input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                        })
                    {
                        enter = true;
                    }
                    auth.focus = false;
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        let cancel = ui.button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"));

                        let proceed = crate::ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.a42aee58d60a7d2a"),
                        );

                        if proceed.clicked() || enter {
                            submit = Some(true);
                        }
                        if cancel.clicked() {
                            submit = Some(false);
                        }
                    });
                    if submit.is_none()
                        && ui.input_mut(|input| {
                            input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                        })
                    {
                        submit = Some(false);
                    }
                })
                .response
                .rect;
            crate::ui_automation::register_secret_rect(
                ui.ctx(),
                auth_rect,
                crate::ui_automation::UiRole::Modal,
                Some("ssh.auth_challenge"),
            );
            crate::ui_automation::end_frame(ui.ctx());
        }
        if let Some(submit) = submit {
            if let Some(auth) = self.authentication.take() {
                let _ = auth.answer.send(submit.then_some(auth.responses));
            }
            status = Some(if submit { SIGNING_IN } else { CANCELLED });
        }
        status
    }
}

impl Drop for Dialog {
    fn drop(&mut self) {
        self.clear();
    }
}

#[derive(Default)]
pub(crate) struct PpkImportState {
    pub last_path: String,
    pub passphrase: Zeroizing<String>,
    pub decoded_pem: Option<Zeroizing<String>>,
    pub error: Option<String>,
    pub totp_secret: Zeroizing<String>,
    pub totp_dirty: bool,
    pub totp_saved_in_vault: bool,
    ppk_loading: bool,
    ppk_job_id: u64,
    ppk_rx: Option<mpsc::Receiver<(u64, std::result::Result<Zeroizing<String>, Option<String>>)>>,
    pub port_forward_draft: crate::ssh_port_forward::PortForwardRule,
    port_forward_error: Option<String>,
}

impl Drop for PpkImportState {
    fn drop(&mut self) {
        self.clear();
    }
}

impl PpkImportState {
    pub fn clear(&mut self) {
        self.last_path.clear();
        self.passphrase = Zeroizing::new(String::new());
        self.decoded_pem = None;
        self.error = None;
        self.totp_secret = Zeroizing::new(String::new());
        self.totp_dirty = false;
        self.totp_saved_in_vault = false;
        self.ppk_loading = false;
        self.ppk_job_id = self.ppk_job_id.wrapping_add(1);
        self.ppk_rx = None;
        self.port_forward_draft = crate::ssh_port_forward::PortForwardRule::default();
        self.port_forward_error = None;
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn load_for_profile(&mut self, has_vault_totp: bool) {
        self.clear();
        self.totp_saved_in_vault = has_vault_totp;
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn take_pending_totp_secret(&mut self) -> Option<Option<Zeroizing<String>>> {
        if !self.totp_dirty {
            return None;
        }
        self.totp_dirty = false;
        let secret = std::mem::replace(&mut self.totp_secret, Zeroizing::new(String::new()));
        if secret.trim().is_empty() {
            self.totp_saved_in_vault = false;
            Some(None)
        } else {
            self.totp_saved_in_vault = true;
            Some(Some(secret))
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn totp_secret_valid(&self, totp_enabled: bool) -> bool {
        if !totp_enabled || self.totp_secret.trim().is_empty() {
            return true;
        }
        crate::ssh_totp::validate_base32_secret(self.totp_secret.trim()).is_ok()
    }

    pub fn poll_ppk_decode(&mut self) {
        let Some(rx) = self.ppk_rx.as_ref() else {
            return;
        };
        match rx.try_recv() {
            Ok((job_id, outcome)) => {
                if job_id == self.ppk_job_id {
                    self.ppk_loading = false;
                    self.ppk_rx = None;
                    match outcome {
                        Ok(pem) => {
                            self.decoded_pem = Some(pem);
                            self.error = None;
                        }
                        Err(err) => {
                            self.decoded_pem = None;
                            self.error = err;
                        }
                    }
                }
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.ppk_loading = false;
                self.ppk_rx = None;
            }
        }
    }

    fn start_ppk_decode(
        &mut self,
        ctx: &egui::Context,
        key_path: &str,
        passphrase: Option<Zeroizing<String>>,
        report_error: bool,
    ) {
        self.ppk_job_id = self.ppk_job_id.wrapping_add(1);
        let job_id = self.ppk_job_id;
        self.ppk_loading = true;
        self.decoded_pem = None;
        self.error = None;
        let (tx, rx) = mpsc::channel();
        self.ppk_rx = Some(rx);
        let path = std::path::PathBuf::from(key_path.trim());
        let ctx_wake = ctx.clone();
        let error_label = crate::i18n::text("msg.156bece3200ebdb9").to_owned();
        if std::thread::Builder::new()
            .name("ppk-preview".into())
            .spawn(move || {
                let outcome = decode_ppk_file_in_ram(&path, passphrase.as_deref().map(String::as_str))
                    .map_err(|_| report_error.then_some(error_label));
                let _ = tx.send((job_id, outcome));
                ctx_wake.request_repaint();
            })
            .is_err()
        {
            self.ppk_loading = false;
            self.ppk_rx = None;
            if report_error {
                self.error = Some(crate::i18n::text("msg.156bece3200ebdb9").to_owned());
            }
        }
    }

    pub fn sync_path_async(&mut self, ctx: &egui::Context, key_path: &str) {
        self.poll_ppk_decode();
        let trimmed = key_path.trim();
        if self.last_path != trimmed {
            self.last_path = trimmed.to_owned();
            self.decoded_pem = None;
            self.error = None;
            self.ppk_loading = false;
            self.ppk_rx = None;
            if is_ppk_key_path(trimmed) {
                self.start_ppk_decode(ctx, trimmed, None, false);
            }
        }
    }

    pub fn decode_async(&mut self, ctx: &egui::Context, key_path: &str) {
        let trimmed = key_path.trim();
        self.last_path = trimmed.to_owned();
        let pass = (!self.passphrase.is_empty()).then(|| self.passphrase.clone());
        self.start_ppk_decode(ctx, trimmed, pass, true);
    }
}

pub fn is_ppk_key_path(path: &str) -> bool {
    crate::sftp::is_ppk_key_path(path)
}

pub fn decode_ppk_file_in_ram(
    path: &std::path::Path,
    passphrase: Option<&str>,
) -> anyhow::Result<Zeroizing<String>> {
    let raw = Zeroizing::new(std::fs::read_to_string(path)?);
    crate::ppk_decoder::decode_ppk_to_openssh_pem(&raw, passphrase)
}

#[allow(dead_code)]
pub fn is_profile_otp_prompt(profile: &crate::session::Session, prompt: &str) -> bool {
    profile.totp_enabled && crate::ssh_totp::is_otp_prompt(prompt)
}

#[allow(dead_code)]
pub(crate) fn validate_profile_extensions(
    profile: &crate::session::Session,
    ppk_state: &PpkImportState,
) -> anyhow::Result<()> {
    if profile.tmux_auto_attach && !profile.tmux_session_name.trim().is_empty() {
        let _ = crate::tmux_session::sanitize_tmux_session_name(&profile.tmux_session_name)?;
    }
    if !profile.bind_interface.trim().is_empty() {
        let bind_nic = profile.bind_interface.trim();
        if bind_nic.starts_with('-')
            || bind_nic
                .chars()
                .any(|ch| ch.is_whitespace() || ch.is_control())
        {
            anyhow::bail!(crate::i18n::text("msg.f6b56494a399565a"));
        }
    }
    if profile.totp_enabled && !ppk_state.totp_secret.trim().is_empty() {
        crate::ssh_totp::validate_base32_secret(ppk_state.totp_secret.trim())?;
    }
    for rule in &profile.port_forwards {
        crate::ssh_port_forward::validate_rule(rule)?;
    }
    Ok(())
}

fn totp_algorithm_label(alg: crate::ssh_totp::TotpAlgorithm) -> &'static str {
    match alg {
        crate::ssh_totp::TotpAlgorithm::Sha1 => "SHA-1",
        crate::ssh_totp::TotpAlgorithm::Sha256 => "SHA-256",
        crate::ssh_totp::TotpAlgorithm::Sha512 => "SHA-512",
    }
}

fn next_port_forward_id(existing: &[crate::ssh_port_forward::PortForwardRule]) -> String {
    for n in 1usize..=10_000 {
        let candidate = format!("pf-{n}");
        if !existing.iter().any(|rule| rule.id == candidate) {
            return candidate;
        }
    }
    format!("pf-{}", existing.len() + 1)
}

pub(crate) fn show_piv_smartcard_controls(ui: &mut egui::Ui, profile: &mut crate::session::Session) {
    let available = cfg!(windows);
    if !available && !profile.piv_smartcard {
        return;
    }
    let hint = crate::i18n::text(if available {
        PIV_CHECKBOX_HINT
    } else {
        PIV_WINDOWS_ONLY
    });
    crate::ui_widgets::checkbox_enabled(
        ui,
        available,
        &mut profile.piv_smartcard,
        crate::i18n::text(PIV_CHECKBOX),
    )
    .on_hover_text(hint)
    .on_disabled_hover_text(hint);
    if !available {
        ui.add(
            egui::Label::new(
                egui::RichText::new(crate::i18n::text(PIV_WINDOWS_ONLY))
                    .small()
                    .color(egui::Color32::from_rgb(245, 166, 35)),
            )
            .wrap(),
        );
    }
    let slot_enabled = available && profile.piv_smartcard;
    ui.horizontal(|ui| {
        crate::ui_widgets::field_label(ui, crate::i18n::text(PIV_SLOT_LABEL));
        ui.add_enabled_ui(slot_enabled, |ui| {
            egui::ComboBox::from_id_salt("ssh-profile-piv-slot")
                .width(ui.available_width())
                .selected_text(profile.piv_slot.label())
                .show_ui(ui, |ui| {
                    for slot in crate::piv_ssh::PivSlot::ALL {
                        ui.selectable_value(&mut profile.piv_slot, slot, slot.label());
                    }
                });
        });
    });
}

pub(crate) fn show_profile_extensions(
    ui: &mut egui::Ui,
    profile: &mut crate::session::Session,
    ppk_state: &mut PpkImportState,
) {
    ui.checkbox(
        &mut profile.options.shell_only,
        crate::i18n::text("msg.c6da9cb7b2a8e636"),
    );

    show_piv_smartcard_controls(ui, profile);

    ui.checkbox(
        &mut profile.prefer_agent,
        crate::i18n::text("msg.36fb052bc5d19fca"),
    )
    .on_hover_text(crate::i18n::text("msg.b4fa9c121bff1d2a"));

    ui.checkbox(
        &mut profile.forward_agent,
        crate::i18n::text("msg.7aa17f497c0c81f2"),
    );
    if profile.forward_agent
        && matches!(
            crate::ssh_agent::evaluate_forward_agent_with_registry(
                true,
                crate::ssh_agent::ForwardAgentTarget::EndHostShell,
                &profile.environment,
                None,
            ),
            crate::ssh_agent::ForwardAgentDecision::RequiresProdConfirmation
        )
    {
        ui.colored_label(
            egui::Color32::from_rgb(245, 166, 35),
            crate::i18n::text("msg.acb900cc8abd69b6"),
        );
    }

    ui.checkbox(
        &mut profile.tmux_auto_attach,
        crate::i18n::text("msg.c4acb2e59664d189"),
    );
    ui.horizontal(|ui| {
        crate::ui_widgets::field_label(ui, crate::i18n::text("msg.248c2ae26dc42191"));
        ui.add_enabled_ui(profile.tmux_auto_attach, |ui| {
            crate::ui_widgets::pasteable_singleline_with_id(
                ui,
                egui::Id::unique("ssh-profile-tmux-session-name"),
                egui::TextEdit::singleline(&mut profile.tmux_session_name)
                    .desired_width(f32::INFINITY)
                    .char_limit(64)
                    .hint_text("main"),
            );
        });
    });
    if profile.tmux_auto_attach && !profile.tmux_session_name.trim().is_empty() {
        if let Err(err) = crate::tmux_session::sanitize_tmux_session_name(&profile.tmux_session_name)
        {
            ui.colored_label(egui::Color32::LIGHT_RED, err.to_string());
        }
    }

    ui.horizontal(|ui| {
        crate::ui_widgets::field_label(ui, crate::i18n::text("msg.be3e636ed8980e91"));
        crate::ui_widgets::pasteable_singleline_with_id(
            ui,
            egui::Id::unique("ssh-profile-bind-interface"),
            egui::TextEdit::singleline(&mut profile.bind_interface)
                .desired_width(f32::INFINITY)
                .char_limit(64)
                .hint_text("192.168.1.10 / eth0"),
        );
    });

    ui.checkbox(
        &mut profile.totp_enabled,
        crate::i18n::text("msg.09b8cd0f8588a2d5"),
    );
    if profile.totp_enabled {
        let changed = ui
            .horizontal(|ui| {
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.53080e5d26af2852"));
                crate::ui_widgets::secret_text_edit_enabled(
                    ui,
                    ui.is_enabled(),
                    egui::Id::unique("ssh-profile-totp-secret"),
                    None,
                    &mut *ppk_state.totp_secret,
                )
                .on_hover_text("Base32")
            })
            .inner
            .changed();
        if changed {
            ppk_state.totp_dirty = true;
        }
        if !ppk_state.totp_secret.trim().is_empty() {
            if let Err(err) = crate::ssh_totp::validate_base32_secret(ppk_state.totp_secret.trim())
            {
                ui.colored_label(egui::Color32::LIGHT_RED, err.to_string());
            }
        }
        ui.horizontal(|ui| {
            crate::ui_widgets::field_label(ui, crate::i18n::text("msg.73fe296602e62a9d"));
            egui::ComboBox::from_id_salt("ssh-profile-totp-algorithm")
                .width(ui.available_width().max(100.0))
                .selected_text(totp_algorithm_label(profile.totp_algorithm))
                .show_ui(ui, |ui| {
                    for alg in [
                        crate::ssh_totp::TotpAlgorithm::Sha1,
                        crate::ssh_totp::TotpAlgorithm::Sha256,
                        crate::ssh_totp::TotpAlgorithm::Sha512,
                    ] {
                        ui.selectable_value(
                            &mut profile.totp_algorithm,
                            alg,
                            totp_algorithm_label(alg),
                        );
                    }
                });
        });
        ui.horizontal(|ui| {
            crate::ui_widgets::field_label(ui, crate::i18n::text("msg.40525e21955a9ef1"));
            let selected_digits = if profile.totp_digits == 8 { 8 } else { 6 };
            profile.totp_digits = selected_digits;
            egui::ComboBox::from_id_salt("ssh-profile-totp-digits")
                .width(ui.available_width().max(80.0))
                .selected_text(profile.totp_digits.to_string())
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut profile.totp_digits, 6, "6");
                    ui.selectable_value(&mut profile.totp_digits, 8, "8");
                });
        });
        ui.horizontal(|ui| {
            crate::ui_widgets::field_label(ui, crate::i18n::text("msg.2b70b792815d7f4c"));
            if profile.totp_period == 0 {
                profile.totp_period = 30;
            }
            ui.add(egui::DragValue::new(&mut profile.totp_period).range(15..=300));
        });
    }

    egui::CollapsingHeader::new(crate::i18n::text("msg.234f173aaf851294"))
        .id_salt("ssh-profile-port-forwards")
        .show(ui, |ui| {
            let mut remove_idx: Option<usize> = None;
            for (idx, rule) in profile.port_forwards.iter_mut().enumerate() {
                ui.horizontal_wrapped(|ui| {
                    let flag = match rule.kind {
                        crate::ssh_port_forward::ForwardKind::Local => "-L",
                        crate::ssh_port_forward::ForwardKind::Remote => "-R",
                        crate::ssh_port_forward::ForwardKind::DynamicMulti => "-D",
                    };
                    let summary = if matches!(
                        rule.kind,
                        crate::ssh_port_forward::ForwardKind::DynamicMulti
                    ) {
                        format!("{flag} {}:{}", rule.bind_addr, rule.local_port)
                    } else {
                        format!(
                            "{flag} {}:{} -> {}:{}",
                            rule.bind_addr, rule.local_port, rule.remote_host, rule.remote_port
                        )
                    };
                    crate::ui_widgets::copyable_monospace(ui, &summary);
                    ui.checkbox(&mut rule.auto_start, crate::i18n::text("msg.83aa7d3290f970ad"));
                    if ui.button(crate::i18n::text("msg.be99b13612015a48")).clicked() {
                        remove_idx = Some(idx);
                    }
                });
            }
            if let Some(idx) = remove_idx {
                profile.port_forwards.remove(idx);
            }
            if !profile.port_forwards.is_empty() {
                ui.separator();
            }
            let draft = &mut ppk_state.port_forward_draft;
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(
                    &mut draft.kind,
                    crate::ssh_port_forward::ForwardKind::Local,
                    format!("-L {}", crate::i18n::text("msg.6bb303b8e5556f8d")),
                );
                ui.selectable_value(
                    &mut draft.kind,
                    crate::ssh_port_forward::ForwardKind::Remote,
                    format!("-R {}", crate::i18n::text("msg.ad00771a8e13ebc7")),
                );
                ui.selectable_value(
                    &mut draft.kind,
                    crate::ssh_port_forward::ForwardKind::DynamicMulti,
                    format!("-D {}", crate::i18n::text("msg.b9acfe6c20b5cf5f")),
                );
            });
            ui.horizontal(|ui| {
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.645ba66046ed439c"));
                crate::ui_widgets::pasteable_singleline_with_id(
                    ui,
                    egui::Id::unique("ssh-profile-pf-bind"),
                    egui::TextEdit::singleline(&mut draft.bind_addr)
                        .desired_width(f32::INFINITY)
                        .char_limit(128),
                );
            });
            ui.horizontal(|ui| {
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.201a0d183c417d44"));
                ui.add(egui::DragValue::new(&mut draft.local_port).range(0..=65535));
            });
            if !matches!(
                draft.kind,
                crate::ssh_port_forward::ForwardKind::DynamicMulti
            ) {
                ui.horizontal(|ui| {
                    crate::ui_widgets::field_label(ui, crate::i18n::text("msg.e78099fadd716223"));
                    crate::ui_widgets::pasteable_singleline_with_id(
                        ui,
                        egui::Id::unique("ssh-profile-pf-remote-host"),
                        egui::TextEdit::singleline(&mut draft.remote_host)
                            .desired_width(f32::INFINITY)
                            .char_limit(256),
                    );
                });
                ui.horizontal(|ui| {
                    crate::ui_widgets::field_label(ui, crate::i18n::text("msg.bacf1985c055d7ea"));
                    if draft.remote_port == 0 {
                        draft.remote_port = 80;
                    }
                    ui.add(egui::DragValue::new(&mut draft.remote_port).range(1..=65535));
                });
            }
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut draft.auto_start, crate::i18n::text("msg.83aa7d3290f970ad"));
                ui.checkbox(&mut draft.dual_stack_loopback, "127.0.0.1 + ::1");
            });
            if crate::ssh_port_forward::is_lan_bind_addr(&draft.bind_addr) {
                ui.colored_label(
                    egui::Color32::from_rgb(245, 166, 35),
                    crate::i18n::text("msg.8beee0b217fea698"),
                );
                ui.checkbox(
                    &mut draft.allow_lan_bind,
                    crate::i18n::text("msg.9db4cd7712f1add8"),
                );
            }
            let can_add =
                profile.port_forwards.len() < crate::ssh_port_forward::MAX_FORWARDS_PER_TAB;
            if crate::ui_widgets::button_enabled(
                ui,
                can_add,
                crate::i18n::text("msg.71038c53bbc48d3b"),
            )
            .clicked()
            {
                let mut rule = draft.clone();
                rule.id = next_port_forward_id(&profile.port_forwards);
                match crate::ssh_port_forward::validate_rule(&rule) {
                    Ok(()) => {
                        profile.port_forwards.push(rule);
                        ppk_state.port_forward_error = None;
                    }
                    Err(err) => {
                        ppk_state.port_forward_error = Some(err.to_string());
                    }
                }
            }
            if let Some(err) = &ppk_state.port_forward_error {
                ui.colored_label(egui::Color32::LIGHT_RED, err);
            }
        });

    ppk_state.sync_path_async(ui.ctx(), &profile.key);
    if is_ppk_key_path(&profile.key) {
        ui.horizontal(|ui| {
            crate::ui_widgets::field_label(ui, crate::i18n::text("msg.ef0bd3590ecd08e1"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if crate::ui_widgets::button_enabled(
                    ui,
                    !ppk_state.ppk_loading,
                    crate::i18n::text("msg.6308f974fcc68b5b"),
                )
                .clicked()
                {
                    ppk_state.decode_async(ui.ctx(), &profile.key);
                }
                crate::ui_widgets::secret_text_edit_enabled(
                    ui,
                    ui.is_enabled(),
                    egui::Id::unique("ssh-profile-ppk-passphrase"),
                    None,
                    &mut *ppk_state.passphrase,
                );
            });
        });
        if ppk_state.ppk_loading {
            ui.small(crate::i18n::text("msg.db491ef5033fe069"));
        } else if ppk_state.decoded_pem.is_some() {
            ui.colored_label(
                egui::Color32::from_rgb(120, 210, 145),
                crate::i18n::text("msg.73420f74b01f58cd"),
            );
        } else if let Some(err) = &ppk_state.error {
            ui.colored_label(egui::Color32::LIGHT_RED, err);
        }
    }
}


