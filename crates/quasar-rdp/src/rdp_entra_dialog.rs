use std::{thread, time::Duration};

use eframe::egui;
use tokio::{sync::oneshot, time::Instant};
use url::Url;

use crate::{
    i18n::text,
    rdp_entra::EntraDirectConfig,
    rdp_entra_worker::{
        sign_in_direct, BrowserAuthorization, EntraDirectRequest, EntraWorkerError,
        ReadyEntraSession,
    },
    ui_dialogs::Window,
    ui_widgets,
};

const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(300);

pub(crate) struct AuthorizedRdp {
    pub(crate) generation: u64,
    pub(crate) host: String,
    pub(crate) port: u16,
    pub(crate) session: ReadyEntraSession,
}

struct EntraDraft {
    host: String,
    port: String,
    client_id: String,
    callback_port: String,
}

impl Default for EntraDraft {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: "3389".to_owned(),
            client_id: String::new(),
            callback_port: String::new(),
        }
    }
}

impl EntraDraft {
    fn request(&self, generation: u64) -> Option<EntraDirectRequest> {
        let port = self.port.trim().parse().ok()?;
        let callback_port = self.callback_port.trim().parse().ok()?;
        let validated =
            EntraDirectConfig::new(&self.client_id, &self.host, port, callback_port).ok()?;
        Some(EntraDirectRequest {
            generation,
            client_id: validated.client_id().to_owned(),
            host: validated.endpoint().0.to_owned(),
            port,
            callback_port,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum AttemptError {
    Runtime,
    Authorization(EntraWorkerError),
}

impl AttemptError {
    fn label(&self) -> &'static str {
        match self {
            Self::Runtime => "msg.39958c16b6a0a46f",
            Self::Authorization(EntraWorkerError::Browser) => "msg.85301415e2e51553",
            Self::Authorization(EntraWorkerError::Expired) => "msg.18b7c6a68d079920",
            Self::Authorization(EntraWorkerError::Listener) => "msg.812c19b192a1e33b",
            Self::Authorization(_) => "msg.9c99accd24ca5a67",
        }
    }

    fn detail(&self) -> Option<&str> {
        match self {
            Self::Authorization(EntraWorkerError::ProxyBlocked(reason)) => Some(reason),
            Self::Authorization(EntraWorkerError::TokenExchangeDetail(detail)) => Some(detail),
            _ => None,
        }
    }
}

struct PendingAttempt {
    generation: u64,
    host: String,
    port: u16,
    _cancel: oneshot::Sender<()>,
    worker: thread::JoinHandle<()>,
    browser: oneshot::Receiver<BrowserAuthorization>,
    dispatch: Option<BrowserAuthorization>,
    result: oneshot::Receiver<Result<ReadyEntraSession, AttemptError>>,
}

impl PendingAttempt {
    fn start(request: EntraDirectRequest, ctx: egui::Context) -> std::io::Result<Self> {
        crate::rdp_transport::initialize_tls_provider();
        let viewport = ctx.viewport_id();
        let generation = request.generation;
        let host = request.host.clone();
        let port = request.port;
        let (cancel, cancelled) = oneshot::channel();
        let (send_browser, browser) = oneshot::channel();
        let (send_result, result) = oneshot::channel();
        let worker = thread::Builder::new()
            .name("rdp-entra-authorization".to_owned())
            .spawn(move || {
                let result = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|_| AttemptError::Runtime)
                    .and_then(|runtime| {
                        runtime
                            .block_on(sign_in_direct(
                                request,
                                send_browser,
                                Instant::now() + ATTEMPT_TIMEOUT,
                                cancelled,
                            ))
                            .map_err(AttemptError::Authorization)
                    });
                let _ = send_result.send(result);
                ctx.request_repaint_of(viewport);
            })?;
        Ok(Self {
            generation,
            host,
            port,
            _cancel: cancel,
            worker,
            browser,
            dispatch: None,
            result,
        })
    }

    fn can_open_browser(&self, generation: u64) -> bool {
        self.generation == generation
            && self
                .dispatch
                .as_ref()
                .is_some_and(|dispatch| dispatch.generation() == generation && dispatch.is_active())
    }

    fn open_browser(&mut self, generation: u64, opener: impl FnOnce(&Url) -> std::io::Result<()>) {
        let can_open = self.can_open_browser(generation);
        if let Some(dispatch) = self.dispatch.take() {
            let opened = can_open && opener(dispatch.url()).is_ok();
            dispatch.acknowledge(opened);
        }
    }
}

#[derive(Default)]
pub(crate) struct EntraDialog {
    owner: Option<egui::ViewportId>,
    generation: u64,
    draft: EntraDraft,
    attempt: Option<PendingAttempt>,
    retiring: Option<thread::JoinHandle<()>>,
    ready: Option<AuthorizedRdp>,
    error: Option<AttemptError>,
}

#[derive(Clone, Copy)]
enum Action {
    Start,
    Browser,
    Connect,
}

impl EntraDialog {
    const WINDOW_ID: &str = "rdp-direct-entra";
    const TITLE: &str = "msg.7c8735900d8271c9";

    pub(crate) fn open(&mut self, ctx: &egui::Context) {
        crate::rdp_transport::initialize_tls_provider();
        let viewport = ctx.viewport_id();
        if self.owner == Some(viewport) {
            Window::new(Self::TITLE)
                .id(egui::Id::unique(Self::WINDOW_ID))
                .focus_existing(ctx);
            return;
        }
        if self.owner.is_some() {
            self.close();
        }
        self.owner = Some(viewport);
        ctx.request_repaint();
    }

    pub(crate) fn close(&mut self) {
        self.reset_attempt();
        self.owner = None;
        self.draft = EntraDraft::default();
    }

    

    pub(crate) fn show(&mut self, ctx: &egui::Context) -> Option<AuthorizedRdp> {
        let owner = self.owner.filter(|owner| *owner == ctx.viewport_id())?;
        self.poll();
        let mut visible = true;
        let mut cancel = false;
        let mut action = None;
        Window::new(Self::TITLE)
            .id(egui::Id::unique(Self::WINDOW_ID))
            .owner(owner)
            .owner_modal(true)
            .default_width(620.0)
            .open(&mut visible)
            .show(ctx, |ui| {
                ui.label(text("msg.853102dc46681785"));
                let updated = edit_field(ui, "msg.d89b7d802bc765a8", &mut self.draft.host)
                    | edit_field(ui, "msg.1a362dd30ed04121", &mut self.draft.port)
                    | edit_field(ui, "msg.6d5cfc676131eb17", &mut self.draft.client_id)
                    | edit_field(ui, "msg.49fe270a7a6503a7", &mut self.draft.callback_port);
                if updated {
                    self.reset_attempt();
                }
                if let Some(error) = &self.error {
                    if let Some(detail) = error.detail() {
                        ui.label(format!("{}: {detail}", text(error.label())));
                    } else {
                        ui.label(text(error.label()));
                    }
                } else if self.ready.is_some() {
                    ui.label(text("msg.db2b7bd8bc215d74"));
                } else if self.attempt.is_some() {
                    ui.label(text("msg.2fcbd646849138bb"));
                }

                let (primary, label, enabled) = self.primary_action();
                ui_widgets::dialog_actions(ui, |ui| {
                    cancel = ui.button(text("msg.8fbe9b75cbdfbfa6")).clicked();
                    let button = ui_widgets::primary_button(ui, text(label));
                    if ui.add_enabled(enabled, button).clicked() {
                        action = Some(primary);
                    }
                });
            });

        let launch = self.finish_frame(ctx, visible && !cancel, action, |url| {
            open::that_detached(url.as_str())
        });
        if self.attempt.is_some() || self.retiring.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        } else if self.ready.is_some() {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
        launch
    }

    fn primary_action(&self) -> (Action, &'static str, bool) {
        if self.ready.is_some() {
            (Action::Connect, "msg.36b4c0b07f08c596", true)
        } else if let Some(attempt) = &self.attempt {
            (
                Action::Browser,
                "msg.64471556b2fc32ff",
                attempt.can_open_browser(self.generation),
            )
        } else {
            (
                Action::Start,
                "msg.de63522afca26857",
                self.retiring.is_none() && self.draft.request(self.generation).is_some(),
            )
        }
    }

    fn finish_frame(
        &mut self,
        ctx: &egui::Context,
        visible: bool,
        action: Option<Action>,
        opener: impl FnOnce(&Url) -> std::io::Result<()>,
    ) -> Option<AuthorizedRdp> {
        if !visible {
            self.close();
            return None;
        }
        match action {
            Some(Action::Start)
                if self.attempt.is_none() && self.ready.is_none() && self.retiring.is_none() =>
            {
                self.reset_attempt();
                if let Some(request) = self.draft.request(self.generation) {
                    match PendingAttempt::start(request, ctx.clone()) {
                        Ok(attempt) => self.attempt = Some(attempt),
                        Err(_) => self.error = Some(AttemptError::Runtime),
                    }
                }
            }
            Some(Action::Browser) => {
                if let Some(attempt) = &mut self.attempt {
                    attempt.open_browser(self.generation, opener);
                }
            }
            Some(Action::Connect) if self.ready.is_some() => {
                let launch = self
                    .ready
                    .take()
                    .filter(|ready| ready.generation == self.generation);
                if launch.as_ref().is_some_and(|ready| ready.session.is_expired()) {
                    self.error = Some(AttemptError::Authorization(EntraWorkerError::Expired));
                    return None;
                }
                self.close();
                return launch;
            }
            _ => {}
        }
        None
    }

    fn reset_attempt(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        if let Some(attempt) = self.attempt.take() {
            self.retiring = Some(attempt.worker);
        }
        self.ready = None;
        self.error = None;
    }

    fn poll(&mut self) {
        use oneshot::error::TryRecvError;

        if self.retiring.as_ref().is_some_and(|worker| worker.is_finished()) {
            self.retiring = None;
        }
        if self.ready.as_ref().is_some_and(|ready| ready.session.is_expired()) {
            self.ready = None;
            self.error = Some(AttemptError::Authorization(EntraWorkerError::Expired));
        }
        let Some(attempt) = &mut self.attempt else {
            return;
        };
        if let Ok(dispatch) = attempt.browser.try_recv() {
            if dispatch.generation() == self.generation && dispatch.is_active() {
                attempt.dispatch = Some(dispatch);
            }
        }
        let result = match attempt.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Closed) => Err(AttemptError::Runtime),
            Err(TryRecvError::Empty) => return,
        };
        let attempt = self
            .attempt
            .take()
            .expect("the polled Entra attempt exists");
        self.retiring = Some(attempt.worker);
        if attempt.generation == self.generation {
            match result {
                Ok(session) if session.is_expired() => {
                    self.error = Some(AttemptError::Authorization(EntraWorkerError::Expired));
                }
                Ok(session) => {
                    self.ready = Some(AuthorizedRdp {
                        generation: attempt.generation,
                        host: attempt.host,
                        port: attempt.port,
                        session,
                    });
                }
                Err(error) => self.error = Some(error),
            }
        }
    }
}

fn edit_field(ui: &mut egui::Ui, label: &str, value: &mut String) -> bool {
    let mut changed = false;
    ui_widgets::connection_field(ui, text(label), true, |ui| {
        changed = ui_widgets::pasteable_singleline_with_id(
            ui,
            ui.next_auto_id(),
            egui::TextEdit::singleline(value).desired_width(f32::INFINITY),
        )
        .changed();
    });
    changed
}


