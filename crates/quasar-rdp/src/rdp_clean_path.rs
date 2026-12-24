use eframe::egui;
use ironrdp_client::{
    config::{ClipboardType, Config, ConfigBuilder, Destination, TransportKind},
    rdcleanpath_probe::{ProbeError, ProbePolicy},
};
use ironrdp_pdu::rdp::capability_sets::MajorPlatformType;
use ironrdp_tls::CertificateValidation;
use sha2::{Digest as _, Sha256};
use std::{
    fs::File,
    io::Read as _,
    path::{Path, PathBuf},
    sync::mpsc,
};
use zeroize::{Zeroize as _, Zeroizing};

pub(crate) const TITLE: &str = "msg.d72d654060d8cad6";
pub(crate) const INVALID_ROUTE: &str = "msg.a551b7f16dd6434e";
const CHOOSE_CERT: &str = "msg.dbf9aa88b9cdd3f5";
const BAD_CERT: &str = "msg.41247a7a6d6c8492";
const MAX_CERT_BYTES: usize = 16 * 1024;

pub(crate) struct ApprovedRdCleanPath {
    pub(crate) config: Config,
    pub(crate) policy: ProbePolicy,
    pub(crate) proxy_token: Zeroizing<String>,
}

#[derive(Default)]
pub(crate) struct RdCleanPathDialog {
    owner: Option<egui::ViewportId>,
    target: String,
    proxy: String,
    username: String,
    password: Zeroizing<String>,
    proxy_token: Zeroizing<String>,
    certificate: Option<(Vec<u8>, String)>,
    trust_relay: bool,
    choose_requested: Option<egui::ViewportId>,
    picker: Option<(
        crate::file_picker_broker::Ticket,
        crate::file_picker_broker::Owner,
    )>,
    reading: Option<mpsc::Receiver<std::io::Result<Vec<u8>>>>,
    error: Option<&'static str>,
    error_detail: Option<String>,
}

fn parse_target_host_port(target: &str) -> Result<(&str, u16), ProbeError> {
    let target = target.trim();
    if target.is_empty() {
        return Err(ProbeError::InvalidTarget);
    }
    if let Some(rest) = target.strip_prefix('[') {
        let (host, tail) = rest.split_once(']').ok_or(ProbeError::InvalidTarget)?;
        host.parse::<std::net::Ipv6Addr>()
            .map_err(|_| ProbeError::InvalidTarget)?;
        if tail.is_empty() {
            return Ok((host, 3389));
        }
        let port_str = tail.strip_prefix(':').ok_or(ProbeError::InvalidTarget)?;
        if port_str.is_empty() || !port_str.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(ProbeError::InvalidTarget);
        }
        let port = port_str.parse::<u16>().map_err(|_| ProbeError::InvalidTarget)?;
        return Ok((host, port));
    }
    if target.parse::<std::net::Ipv6Addr>().is_ok() {
        return Ok((target, 3389));
    }
    match target.rsplit_once(':') {
        Some((host, port_str)) if !host.contains(':') => {
            if port_str.is_empty() || !port_str.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(ProbeError::InvalidTarget);
            }
            let port = port_str.parse::<u16>().map_err(|_| ProbeError::InvalidTarget)?;
            Ok((host, port))
        }
        Some(_) => Err(ProbeError::InvalidTarget),
        None => Ok((target, 3389)),
    }
}

impl RdCleanPathDialog {
    const WINDOW_ID: &str = "rdp-clean-path";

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

    

    

    fn reset_route_approval(&mut self) {
        self.trust_relay = false;
        self.error_detail = None;
        self.proxy_token.zeroize();
        self.password.zeroize();
    }

    fn policy(&self) -> Result<ProbePolicy, ProbeError> {
        let (host, port) = parse_target_host_port(&self.target)?;
        ProbePolicy::new(
            self.proxy.trim(),
            Destination::from_parts(&host.to_ascii_lowercase(), port),
            self.certificate
                .as_ref()
                .ok_or(ProbeError::InvalidPinnedCertificate)?
                .0
                .as_slice(),
        )
    }

    fn credentials_ready(&self) -> bool {
        self.identity().is_some()
            && !self.password.is_empty()
            && (1..=16 * 1024).contains(&self.proxy_token.len())
            && self.proxy_token.bytes().all(|byte| byte.is_ascii_graphic())
    }

    fn identity(&self) -> Option<(&str, &str)> {
        if self.username.chars().any(char::is_control) {
            return None;
        }
        let username = self.username.trim();
        match username.split_once('\\') {
            Some((domain, user)) => {
                let (domain, user) = (domain.trim(), user.trim());
                (!domain.is_empty() && !user.is_empty() && !user.contains('\\'))
                    .then_some((domain, user))
            }
            None => (!username.is_empty()).then_some(("", username)),
        }
    }

    fn build_config(&self, policy: &ProbePolicy) -> anyhow::Result<Config> {
        let (domain, username) = self
            .identity()
            .ok_or_else(|| anyhow::anyhow!(crate::i18n::text(INVALID_ROUTE)))?;
        let config = ConfigBuilder::new()
            .with_destination(policy.target().clone())
            .with_client_build(crate::rdp_transport::CLIENT_BUILD)
            .with_client_dir("QUASAR")
            .with_client_name("QUASAR")
            .with_platform(if cfg!(windows) {
                MajorPlatformType::WINDOWS
            } else {
                MajorPlatformType::UNIX
            })
            .with_desktop_width(1280)
            .with_desktop_height(800)
            .with_username(username)
            .with_domain(domain)
            .with_password(self.password.as_str())
            .with_transport(TransportKind::Direct)
            .with_tcp_connector(crate::rdp_transport::routed_tcp_connector())
            .with_tcp_connect_attempt_timeout(crate::rdp_transport::CONNECT_TIMEOUT)
            .with_tls(true)
            .with_credssp(true)
            .with_autologon(false)
            .with_certificate_validation(CertificateValidation::Strict)
            .with_server_redirection_disabled(true)
            .with_clipboard(ClipboardType::Disable)
            .with_rdpdr(false)
            .with_sound(false)
            .with_h264_decoder(None)
            .build()
            .map_err(|error| anyhow::anyhow!("{error}"))?;
        Ok(config)
    }

    fn take_approved(&mut self, policy: ProbePolicy) -> anyhow::Result<ApprovedRdCleanPath> {
        if !self.trust_relay || !self.credentials_ready() {
            anyhow::bail!(crate::i18n::text(INVALID_ROUTE));
        }
        let config = self.build_config(&policy)?;
        let proxy_token = std::mem::take(&mut self.proxy_token);
        self.password.zeroize();
        self.close();
        Ok(ApprovedRdCleanPath {
            config,
            policy,
            proxy_token,
        })
    }

    pub(crate) fn show(&mut self, ctx: &egui::Context) -> Option<ApprovedRdCleanPath> {
        let owner = self.owner?;
        if owner != ctx.viewport_id() {
            return None;
        }
        let mut visible = true;
        let mut cancel = false;
        let mut approved = None;
        crate::ui_dialogs::Window::new(TITLE)
            .id(egui::Id::unique(Self::WINDOW_ID))
            .owner(owner)
            .modal(true)
            .default_width(580.0)
            .open(&mut visible)
            .show(ctx, |ui| {
                use crate::{i18n::text, ui_widgets};
                let changed = field(ui, "msg.5a03382f1926059f", &mut self.target)
                    | field(ui, "msg.75c9cefcfa0f753c", &mut self.proxy);
                if changed {
                    self.reset_route_approval();
                }
                ui.label(text("msg.65a84f8697d60389"));
                if ui
                    .add_enabled(
                        self.picker.is_none()
                            && self.reading.is_none()
                            && self.choose_requested.is_none(),
                        egui::Button::new(text(CHOOSE_CERT)),
                    )
                    .clicked()
                {
                    self.reset_route_approval();
                    self.certificate = None;
                    self.error = None;
                    self.choose_requested = Some(ui.ctx().viewport_id());
                }
                if let Some((_, fingerprint)) = &self.certificate {
                    ui.label(fingerprint);
                }
                if let Some(error) = self.error {
                    ui.label(text(error));
                }
                if let Some(detail) = &self.error_detail {
                    ui.label(detail);
                }
                let policy = self.policy();
                if let Ok(policy) = &policy {
                    ui.label(policy.target().to_string());
                    ui.label(policy.proxy().as_str());
                } else if self.certificate.is_some()
                    || !self.target.is_empty()
                    || !self.proxy.is_empty()
                {
                    let message = if matches!(policy, Err(ProbeError::InvalidPinnedCertificate))
                        && self.certificate.is_some()
                    {
                        BAD_CERT
                    } else {
                        INVALID_ROUTE
                    };
                    ui.label(text(message));
                }
                ui.add_enabled(
                    policy.is_ok(),
                    egui::Checkbox::new(&mut self.trust_relay, text("msg.cf3f883d67619e97")),
                );
                field(ui, "msg.2a5c42af7c00743b", &mut self.username);
                secret_field(ui, "msg.cb1a2074b3a027ff", &mut self.password);
                secret_field(ui, "msg.c81e44f62ff589ad", &mut self.proxy_token);
                ui_widgets::dialog_actions(ui, |ui| {
                    cancel = ui.button(text("msg.8fbe9b75cbdfbfa6")).clicked();
                    let enabled = policy.is_ok() && self.trust_relay && self.credentials_ready();
                    if ui_widgets::primary_enabled(ui, text("msg.36b4c0b07f08c596"), enabled)
                        .clicked()
                    {
                        approved = policy.ok();
                    }
                });
            });
        self.finish_frame(visible, cancel, approved)
    }

    fn finish_frame(
        &mut self,
        visible: bool,
        cancel: bool,
        approved: Option<ProbePolicy>,
    ) -> Option<ApprovedRdCleanPath> {
        if !visible || cancel {
            self.close();
            return None;
        }
        let policy = approved?;
        match self.take_approved(policy) {
            Ok(result) => Some(result),
            Err(error) => {
                self.error_detail = Some(format!("{error:#}"));
                None
            }
        }
    }

    pub(crate) fn drive_picker(
        &mut self,
        ctx: &egui::Context,
        broker: Option<&mut crate::file_picker_broker::Broker>,
    ) {
        if let Some((ticket, owner)) = &self.picker {
            use crate::file_picker_broker::Reply;
            let reply = if crate::ui_dialogs::owner_identity_live(ctx, *owner) {
                ticket.try_take()
            } else {
                Some(Reply::Cancelled)
            };
            if let Some(reply) = reply {
                self.picker = None;
                match reply {
                    Reply::Selected(selection) => {
                        if let Some(path) = selection.paths.into_iter().next() {
                            self.read_selected(path, ctx.clone());
                        }
                    }
                    Reply::Failed(reason) => {
                        tracing::warn!(error = ?reason, "RDCleanPath certificate file picker failed");
                        self.error = Some(BAD_CERT);
                        self.error_detail = Some(format!("{reason:?}"));
                    }
                    Reply::Cancelled => {}
                }
            }
        }
        if let Some(result) = self
            .reading
            .as_ref()
            .and_then(|read| match read.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some(Err(std::io::Error::other("certificate reader worker disconnected")))
                }
                Err(mpsc::TryRecvError::Empty) => None,
            })
        {
            self.reading = None;
            match result {
                Ok(bytes) => {
                    let fingerprint = format!("SHA-256 {:X}", Sha256::digest(&bytes));
                    self.certificate = Some((bytes, fingerprint));
                    self.error = None;
                    self.error_detail = None;
                }
                Err(err) => {
                    tracing::warn!(kind = ?err.kind(), error = %err, "RDCleanPath certificate read failed");
                    self.error = Some(BAD_CERT);
                    self.error_detail = Some(format!("{:?}: {}", err.kind(), err));
                }
            }
            ctx.request_repaint();
        }
        let Some(viewport) = self.choose_requested.take() else {
            return;
        };
        let (Some(owner), Some(broker)) =
            (crate::ui_dialogs::owner_identity(ctx, viewport), broker)
        else {
            self.error = Some("msg.cc993a7d4be5ccd4");
            return;
        };
        broker.activate_owner(owner);
        let request = crate::file_picker::Request {
            id: egui::Id::unique("rdp-clean-path-leaf"),
            owner: viewport,
            title: Some(CHOOSE_CERT),
            mode: crate::file_picker::Mode::OpenFile,
            directory: directories::BaseDirs::new()
                .map(|dirs| dirs.home_dir().to_owned())
                .unwrap_or_default(),
            suggested_name: Default::default(),
            filters: vec![crate::file_picker::Filter {
                label: CHOOSE_CERT,
                extensions: vec!["der".into(), "cer".into()],
            }],
        };
        if let Ok(ticket) = broker.client().submit(request, owner) {
            self.picker = Some((ticket, owner));
        } else {
            self.error = Some("msg.cc993a7d4be5ccd4");
        }
    }

    fn read_selected(&mut self, path: PathBuf, ctx: egui::Context) {
        let (send, receive) = mpsc::channel();
        if std::thread::Builder::new()
            .name("batat-rdcleanpath-pin".into())
            .spawn(move || {
                let _ = send.send(read_certificate(&path));
                ctx.request_repaint();
            })
            .is_ok()
        {
            self.reading = Some(receive);
        } else {
            self.error = Some(BAD_CERT);
        }
    }
}

fn read_certificate(path: &Path) -> std::io::Result<Vec<u8>> {
    #[cfg(windows)]
    if !path.is_absolute()
        || !matches!(
            path.components().next(),
            Some(std::path::Component::Prefix(prefix))
                if matches!(prefix.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_))
        )
    {
        return Err(std::io::Error::other(
            "certificate requires a local filesystem path",
        ));
    }
    if !std::fs::symlink_metadata(path)?.file_type().is_file() {
        return Err(std::io::Error::other("certificate is not a regular file"));
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take((MAX_CERT_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if !(1..=MAX_CERT_BYTES).contains(&bytes.len()) {
        return Err(std::io::Error::other(
            "certificate size outside allowed range",
        ));
    }
    Ok(bytes)
}

fn field(ui: &mut egui::Ui, label: &'static str, value: &mut String) -> bool {
    let mut changed = false;
    crate::ui_widgets::connection_field(ui, crate::i18n::text(label), true, |ui| {
        changed = crate::ui_widgets::pasteable_singleline_with_id(
            ui,
            ui.next_auto_id(),
            egui::TextEdit::singleline(value).desired_width(f32::INFINITY),
        )
        .changed();
    });
    changed
}

fn secret_field(ui: &mut egui::Ui, label: &'static str, value: &mut String) {
    crate::ui_widgets::connection_field(ui, crate::i18n::text(label), true, |ui| {
        crate::ui_widgets::secret_text_edit_enabled(
            ui,
            true,
            ui.make_persistent_id(("rdp-clean-path-secret", label)),
            None,
            value,
        );
    });
}


