use eframe::egui;
use ironrdp_client::config::{ClipboardType, Config, ConfigBuilder, Destination, TransportKind};
use ironrdp_pdu::rdp::capability_sets::MajorPlatformType;
use ironrdp_tls::CertificateValidation;

pub(crate) const TITLE: &str = "msg.6690c3fff76477dd";

pub(crate) struct RestrictedAdminConnection {
    host: String,
    port: u16,
    config: Config,
}

impl RestrictedAdminConnection {
    fn from_endpoint(value: &str) -> Option<Self> {
        let (host, port) = match value.trim().split_once(':') {
            Some((host, port))
                if !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()) =>
            {
                (host, port.parse().ok()?)
            }
            Some(_) => return None,
            None => (value.trim(), 3389),
        };
        if port == 0 {
            return None;
        }
        let config = ConfigBuilder::new()
            .with_destination(Destination::from_parts(host, port))
            .with_client_build(crate::rdp_transport::CLIENT_BUILD)
            .with_client_dir("QUASAR")
            .with_client_name("QUASAR")
            .with_platform(MajorPlatformType::WINDOWS)
            .with_desktop_width(1280)
            .with_desktop_height(800)
            .with_transport(TransportKind::Direct)
            .with_tcp_connector(crate::rdp_transport::routed_tcp_connector())
            .with_tcp_connect_attempt_timeout(crate::rdp_transport::CONNECT_TIMEOUT)
            .with_server_redirection_disabled(true)
            .with_tls(true)
            .with_credssp(true)
            .with_autologon(false)
            .with_certificate_validation(CertificateValidation::Strict)
            .with_restricted_admin()
            .with_clipboard(ClipboardType::Disable)
            .with_rdpdr(false)
            .with_sound(false)
            .with_h264_decoder(None)
            .build()
            .ok()?;
        Some(Self {
            host: host.to_owned(),
            port,
            config,
        })
    }

    pub(crate) fn into_parts(self) -> (String, u16, Config) {
        (self.host, self.port, self.config)
    }
}

#[derive(Default)]
pub(crate) struct RestrictedAdminDialog {
    owner: Option<egui::ViewportId>,
    endpoint: String,
    request: Option<RestrictedAdminConnection>,
}

impl RestrictedAdminDialog {
    const WINDOW_ID: &str = "rdp-restricted-admin";

    pub(crate) fn open(&mut self, ctx: &egui::Context) {
        let viewport = ctx.viewport_id();
        if self.owner == Some(viewport) {
            crate::ui_dialogs::Window::new(TITLE)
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
        *self = Self::default();
    }

    pub(crate) fn show(&mut self, ctx: &egui::Context) -> Option<RestrictedAdminConnection> {
        let owner = self.owner?;
        if owner != ctx.viewport_id() {
            return None;
        }
        let mut visible = true;
        let mut cancel = false;
        let mut connect = false;
        crate::ui_dialogs::Window::new(TITLE)
            .id(egui::Id::unique(Self::WINDOW_ID))
            .owner(owner)
            .modal(true)
            .default_width(540.0)
            .open(&mut visible)
            .show(ctx, |ui| {
                use crate::{i18n::text, ui_widgets};
                ui.label(text("msg.130f67bae02a7f10"));
                ui_widgets::connection_field(ui, text("msg.5a03382f1926059f"), true, |ui| {
                    if ui_widgets::pasteable_singleline_with_id(
                        ui,
                        ui.next_auto_id(),
                        egui::TextEdit::singleline(&mut self.endpoint)
                            .desired_width(f32::INFINITY),
                    )
                    .changed()
                    {
                        self.request = RestrictedAdminConnection::from_endpoint(&self.endpoint);
                    }
                });
                if self.request.is_none() {
                    ui.label(text("msg.dca34abe629622eb"));
                }
                ui_widgets::dialog_actions(ui, |ui| {
                    cancel = ui.button(text("msg.8fbe9b75cbdfbfa6")).clicked();
                    connect = ui_widgets::primary_enabled(ui, text(TITLE), self.request.is_some())
                        .clicked();
                });
            });
        self.finish_frame(visible, cancel, connect)
    }

    fn finish_frame(
        &mut self,
        visible: bool,
        cancel: bool,
        connect: bool,
    ) -> Option<RestrictedAdminConnection> {
        if !visible || cancel {
            self.close();
            return None;
        }
        if connect {
            let request = self.request.take()?;
            self.close();
            return Some(request);
        }
        None
    }
}


