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
    answer: mpsc::Sender<Trust>,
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
    pending_notice: Option<(
        crate::sftp::NoticeKind,
        std::sync::Arc<anyhow::Error>,
        String,
    )>,
    pending_failure: Option<std::sync::Arc<anyhow::Error>>,
}

impl Dialog {
    pub fn active(&self) -> bool {
        self.key.is_some() || self.authentication.is_some()
    }
    pub fn accept(&mut self, event: Event) -> Option<DialogStatus> {
        match event {
            Event::Trust {
                host,
                fingerprint,
                previous_fingerprint,
                answer,
            } => {
                self.key = Some(Key {
                    host,
                    fingerprint,
                    previous: previous_fingerprint,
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
                Some(DialogStatus::Phrase(if source == AuthSource::PrivateKey {
                    WAIT_PASSPHRASE
                } else {
                    WAIT_RESPONSE
                }))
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
            Event::ConnectionFailed(message) => Some(match self.pending_failure.take() {
                Some(error) => DialogStatus::Failure(error),
                None => DialogStatus::External(message),
            }),
            _ => None,
        }
    }
    pub fn clear(&mut self) {
        self.pending_notice = None;
        self.pending_failure = None;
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
                ui.monospace(previous);
                ui.label(crate::i18n::text("msg.eca9bf6d9c5a1154"));
                ui.monospace(&key.fingerprint);
                ui.label(crate::i18n::text("msg.9de500025a5bb146"));
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .button(crate::i18n::text("msg.37f1e10f827ad204"))
                        .clicked()
                    {
                        trust = Some(Trust::Reject);
                    }
                    if crate::ui_widgets::primary_action(
                        ui,
                        crate::i18n::text("msg.d3f7eb2f1b10b1bf"),
                    )
                    .clicked()
                    {
                        trust = Some(Trust::Replace(key.fingerprint.clone()));
                    }
                });
            } else {
                ui.monospace(&key.fingerprint);
                ui.label(crate::i18n::text("msg.b8c060566ae1f83e"));
                ui.horizontal_wrapped(|ui| {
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
                    if ui
                        .button(crate::i18n::text("msg.37f1e10f827ad204"))
                        .clicked()
                    {
                        trust = Some(Trust::Reject);
                    }
                });
            }
            if trust.is_none()
                && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
            {
                trust = Some(Trust::Reject);
            }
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
        let mut submit = None;
        if let Some(auth) = &mut self.authentication {
            ui.strong(format!(
                "{} · {}",
                if auth.source == AuthSource::PrivateKey {
                    crate::i18n::text("msg.8d10596ba7cc98fe")
                } else {
                    crate::i18n::text("msg.e4d557ef8fa947ba")
                },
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
                        ui.label(&prompt.text);
                        let field = ui.add(
                            egui::TextEdit::singleline(&mut **answer)
                                .password(!prompt.echo)
                                .char_limit(4096),
                        );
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
                && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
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
                && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
            {
                submit = Some(false);
            }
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


