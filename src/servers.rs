use crate::http_server::Server;
use eframe::egui;
use std::{net::SocketAddr, path::Path, time::Duration};

#[derive(Debug)]
struct AbsoluteFolderRequired;
impl std::fmt::Display for AbsoluteFolderRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(crate::i18n::text("msg.72bf016f1e975d10"))
    }
}
impl std::error::Error for AbsoluteFolderRequired {}

pub struct Manager {
    exposure: crate::server_exposure::Consent,
    pub visible: bool,
    address: String,
    root: String,
    minutes: u16,
    server: Option<Server>,
    status: &'static str,
    error: Option<anyhow::Error>,
    tftp: Tftp,
    ftp: Ftp,
    telnet: Telnet,
    ssh: crate::ssh_server::Settings,
    nfs: crate::nfs_server::Settings,
    vnc: crate::vnc_server::Manager,
}

struct Telnet {
    address: String,
    minutes: u16,
    server: Option<crate::telnet_server::Server>,
    status: &'static str,
    error: Option<anyhow::Error>,
}

impl Default for Telnet {
    fn default() -> Self {
        Self {
            address: "127.0.0.1:2323".into(),
            minutes: 60,
            server: None,
            status: "msg.39e74d43c11a72f1",
            error: None,
        }
    }
}

struct Ftp {
    exposure: crate::server_exposure::Consent,
    address: String,
    root: String,
    minutes: u16,
    user: String,
    password: zeroize::Zeroizing<String>,
    writable: bool,
    server: Option<crate::ftp_server::Server>,
    status: &'static str,
    error: Option<anyhow::Error>,
}

impl Default for Ftp {
    fn default() -> Self {
        Self {
            exposure: Default::default(),
            address: "127.0.0.1:2121".into(),
            root: String::new(),
            minutes: 60,
            user: String::new(),
            password: zeroize::Zeroizing::new(String::new()),
            writable: false,
            server: None,
            status: "msg.39e74d43c11a72f1",
            error: None,
        }
    }
}

struct Tftp {
    exposure: crate::server_exposure::Consent,
    address: String,
    root: String,
    minutes: u16,
    writable: bool,
    server: Option<crate::tftp_server::Server>,
    status: &'static str,
    error: Option<anyhow::Error>,
}

impl Default for Tftp {
    fn default() -> Self {
        Self {
            exposure: Default::default(),
            address: "127.0.0.1:6969".into(),
            root: String::new(),
            minutes: 60,
            writable: false,
            server: None,
            status: "msg.39e74d43c11a72f1",
            error: None,
        }
    }
}

impl Default for Manager {
    fn default() -> Self {
        Self {
            exposure: Default::default(),
            visible: false,
            address: "127.0.0.1:8080".into(),
            root: String::new(),
            minutes: 60,
            server: None,
            status: "msg.39e74d43c11a72f1",
            error: None,
            tftp: Tftp::default(),
            ftp: Ftp::default(),
            telnet: Telnet::default(),
            ssh: crate::ssh_server::Settings::default(),
            nfs: crate::nfs_server::Settings::default(),
            vnc: crate::vnc_server::Manager::new(),
        }
    }
}

impl Manager {
    pub fn poll(&mut self) {
        self.ssh.poll();
        self.nfs.poll();
        self.vnc.poll();
        if self.server.as_ref().is_some_and(Server::finished) {
            if let Some(error) = self.server.as_ref().and_then(Server::take_error) { self.error = Some(error.into()); }
            self.server = None;
            self.status = "msg.d5f89e548d0fccf9";
        }
        if self
            .tftp
            .server
            .as_ref()
            .is_some_and(crate::tftp_server::Server::finished)
        {
            self.tftp.server = None;
            self.tftp.status = "msg.d5f89e548d0fccf9";
        }
        if self
            .ftp
            .server
            .as_ref()
            .is_some_and(crate::ftp_server::Server::finished)
        {
            if let Some(error) = self.ftp.server.as_ref().and_then(crate::ftp_server::Server::take_error) { self.ftp.error = Some(error.into()); }
            self.ftp.server = None;
            self.ftp.status = "msg.d5f89e548d0fccf9";
        }
        if self
            .telnet
            .server
            .as_ref()
            .is_some_and(crate::telnet_server::Server::finished)
        {
            self.telnet.server = None;
            self.telnet.status = "msg.d5f89e548d0fccf9";
        }
    }

    fn start(&mut self) {
        self.error = None;
        let result = (|| -> anyhow::Result<Server> {
            if !crate::enterprise_policy::current().allow_local_servers {
                anyhow::bail!(crate::server_text::Text("msg.596ebff47c93b467"));
            }
            let address = self.address.trim().parse::<SocketAddr>()?;
            let root = Path::new(&self.root);
            if !root.is_absolute() {
                anyhow::bail!(AbsoluteFolderRequired);
            }
            Server::start_authorized(
                address,
                root,
                Duration::from_secs(u64::from(self.minutes) * 60),
                self.exposure.permit(address),
            )
        })();
        match result {
            Ok(server) => {
                self.server = Some(server);
                self.status = "msg.f7ff8ef4e8c5d980";
            }
            Err(error) => self.error = Some(error),
        }
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.visible {
            return;
        }
        let allow_servers = crate::enterprise_policy::current().allow_local_servers;
        let mut visible = self.visible;
        crate::ui_dialogs::Window::new("msg.28af2c489a8b3957")
            .independent(true)
            .open(&mut visible)
            .default_width(500.0)
            .body_scroll(false)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    if !allow_servers {
                        crate::ui_widgets::error_notification(
                            ui,
                            crate::i18n::text("msg.596ebff47c93b467"),
                        );
                    }
                    ui.heading("HTTP");
                    ui.add_enabled_ui(allow_servers && self.server.is_none(), |ui| {
                        crate::ui_widgets::field_label(ui, crate::i18n::text("msg.376e1c752fe3afb6"));
                        crate::ui_widgets::pasteable_singleline_with_id(
                            ui,
                            ui.next_auto_id(),
                            egui::TextEdit::singleline(&mut self.root).desired_width(f32::INFINITY),
                        );
                        ui.horizontal_wrapped(|ui| {
                            crate::ui_widgets::field_label(ui, crate::i18n::text("msg.fdee5c189713e390"));
                            crate::ui_widgets::pasteable_singleline_with_id(
                                ui,
                                ui.next_auto_id(),
                                egui::TextEdit::singleline(&mut self.address),
                            );
                            crate::ui_widgets::field_label(ui, crate::i18n::text("msg.9b73536613e9aea0"));
                            ui.add(egui::DragValue::new(&mut self.minutes).range(1..=1440));
                        });
                        self.exposure.show(ui, "HTTP", &self.address, true);
                        crate::ui_widgets::right_actions(ui, |ui| {
                            if ui
                                .add_enabled(
                                    allow_servers
                                        && Path::new(&self.root).is_absolute()
                                        && self.address.trim().parse::<SocketAddr>().is_ok(),
                                    egui::Button::new(crate::i18n::text("msg.83fc79bdef3bf079")),
                                )
                                .clicked()
                            {
                                self.start();
                            }
                        });
                    });
                    if let Some(server) = &self.server {
                        let url = format!("http://{}/", server.address);
                        ui.horizontal(|ui| {
                            ui.monospace(&url);
                            if ui.button(crate::i18n::text("msg.72a7549bb18f19ed")).clicked() {
                                ctx.copy_text(url);
                            }
                        });
                        crate::ui_widgets::right_actions(ui, |ui| {
                            if ui.button(crate::i18n::text("msg.ff2b4ed8a90a9afb")).clicked() {
                                server.stop();
                                self.status = "msg.5278f65bf45ffe64";
                            }
                        });
                    }
                    ui.label(crate::i18n::text(self.status));
                    if let Some(error) = &self.error { crate::ui_widgets::error_notification(ui, &crate::tr_format!("msg.293a443d53d216cd", error = error)); }
                    ui.separator();
                    self.tftp.show(ui);
                    ui.separator();
                    self.ftp.show(ui);
                    ui.separator();
                    self.telnet.show(ui);
                    ui.separator();
                    self.ssh.show(ui);
                    ui.separator();
                    self.nfs.show(ui);
                    ui.separator();
                    self.vnc.show(ui);
                });
            });
        self.visible = visible;
    }
}

impl Telnet {
    fn show(&mut self, ui: &mut egui::Ui) {
        let allow_servers = crate::enterprise_policy::current().allow_local_servers;
        ui.heading("Telnet");
        ui.small(crate::i18n::text("msg.9be0a6dd2c8e541c"));
        ui.add_enabled_ui(allow_servers && self.server.is_none(), |ui| {
            ui.horizontal_wrapped(|ui| {
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.734f1208bcdc3757"));
                crate::ui_widgets::pasteable_singleline_with_id(
                    ui,
                    ui.next_auto_id(),
                    egui::TextEdit::singleline(&mut self.address),
                );
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.9b73536613e9aea0"));
                ui.add(egui::DragValue::new(&mut self.minutes).range(1..=1440));
            });
            crate::ui_widgets::right_actions(ui, |ui| {
                if ui
                    .add_enabled(
                        allow_servers && self.address.trim().parse::<SocketAddr>().is_ok(),
                        egui::Button::new(crate::i18n::text("msg.5e93aac6389c9686")),
                    )
                    .clicked()
                {
                    self.error = None;
                    let result = (|| -> anyhow::Result<_> {
                        let address = self.address.trim().parse()?;
                        crate::telnet_server::Server::start(
                            address,
                            Duration::from_secs(u64::from(self.minutes) * 60),
                        )
                    })();
                    match result {
                        Ok(server) => {
                            self.server = Some(server);
                            self.status = "msg.f7ff8ef4e8c5d980";
                        }
                        Err(error) => {
                            self.error = Some(error)
                        }
                    }
                }
            });
        });
        if let Some(server) = &self.server {
            ui.horizontal_wrapped(|ui| {
                ui.monospace(server.address.to_string());
                if ui.button(crate::i18n::text("msg.6a72403efed38d33")).clicked() {
                    ui.ctx().copy_text(server.token.as_str().to_owned());
                }
                crate::ui_widgets::right_actions(ui, |ui| {
                    if ui.button(crate::i18n::text("msg.8cc4920201fecc81")).clicked() {
                        server.stop();
                        self.status = "msg.5278f65bf45ffe64";
                    }
                });
            });
        }
        ui.label(crate::i18n::text(self.status));
        if let Some(error) = &self.error { crate::ui_widgets::error_notification(ui, &crate::tr_format!("msg.07b0fd929c70e9a8", error = error)); }
    }
}

impl Ftp {
    fn start(&mut self) {
        self.error = None;
        let result = (|| -> anyhow::Result<_> {
            if !crate::enterprise_policy::current().allow_local_servers {
                anyhow::bail!(crate::server_text::Text("msg.596ebff47c93b467"));
            }
            let address = self.address.trim().parse::<SocketAddr>()?;
            let root = Path::new(&self.root);
            if !root.is_absolute() {
                anyhow::bail!(AbsoluteFolderRequired);
            }
            crate::ftp_server::Server::start_authorized(
                address,
                root,
                Duration::from_secs(u64::from(self.minutes) * 60),
                self.user.trim().to_owned(),
                &self.password,
                self.writable,
                self.exposure.permit(address),
            )
        })();
        match result {
            Ok(server) => {
                use zeroize::Zeroize;
                self.password.zeroize();
                self.server = Some(server);
                self.status = "msg.f7ff8ef4e8c5d980";
            }
            Err(error) => self.error = Some(error),
        }
    }

    fn show(&mut self, ui: &mut egui::Ui) {
        let allow_servers = crate::enterprise_policy::current().allow_local_servers;
        ui.heading("FTP");
        ui.small(crate::i18n::text("msg.040474ddc0175db9"));
        ui.add_enabled_ui(allow_servers && self.server.is_none(), |ui| {
            crate::ui_widgets::field_label(ui, crate::i18n::text("msg.afbacebc26a07e97"));
            crate::ui_widgets::pasteable_singleline_with_id(
                ui,
                ui.next_auto_id(),
                egui::TextEdit::singleline(&mut self.root).desired_width(f32::INFINITY),
            );
            ui.horizontal_wrapped(|ui| {
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.734f1208bcdc3757"));
                crate::ui_widgets::pasteable_singleline_with_id(
                    ui,
                    ui.next_auto_id(),
                    egui::TextEdit::singleline(&mut self.address),
                );
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.9b73536613e9aea0"));
                ui.add(egui::DragValue::new(&mut self.minutes).range(1..=1440));
            });
            ui.horizontal_wrapped(|ui| {
                crate::ui_widgets::pasteable_singleline_with_id(
                    ui,
                    ui.next_auto_id(),
                    egui::TextEdit::singleline(&mut self.user)
                        .hint_text(crate::i18n::text("msg.2a5c42af7c00743b")),
                );
                let pw_size = egui::vec2(
                    ui.spacing().text_edit_width,
                    ui.spacing().interact_size.y,
                );
                crate::ui_widgets::secret_text_edit_enabled(
                    ui,
                    true,
                    ui.make_persistent_id("ftp-server-password"),
                    Some(pw_size),
                    &mut *self.password,
                );
            });
            ui.checkbox(&mut self.writable, crate::i18n::text("msg.452394f1eb172b1d"));
            ui.small(crate::i18n::text("msg.f753351c8dd510d7"));
            self.exposure.show(ui, "FTP", &self.address, false);
            crate::ui_widgets::right_actions(ui, |ui| {
                if ui
                    .add_enabled(
                        allow_servers
                            && Path::new(&self.root).is_absolute()
                            && self.address.trim().parse::<SocketAddr>().is_ok()
                            && !self.user.trim().is_empty()
                            && !self.password.is_empty(),
                        egui::Button::new(crate::i18n::text("msg.69978e7c1d041b93")),
                    )
                    .clicked()
                {
                    self.start();
                }
            });
        });
        if let Some(server) = &self.server {
            let url = format!("ftp://{}/", server.address);
            ui.horizontal(|ui| {
                ui.monospace(&url);
                if ui.button(crate::i18n::text("msg.72a7549bb18f19ed")).clicked() {
                    ui.ctx().copy_text(url);
                }
            });
            crate::ui_widgets::right_actions(ui, |ui| {
                if ui.button(crate::i18n::text("msg.bcb5e34c7a7ec0cf")).clicked() {
                    server.stop();
                    self.status = "msg.5278f65bf45ffe64";
                }
            });
        }
        ui.label(crate::i18n::text(self.status));
        if let Some(error) = &self.error { crate::ui_widgets::error_notification(ui, &crate::tr_format!("msg.7f23f0ba34e04d1d", error = error)); }
    }
}

impl Tftp {
    fn start(&mut self) {
        self.error = None;
        let result = (|| -> anyhow::Result<_> {
            if !crate::enterprise_policy::current().allow_local_servers {
                anyhow::bail!(crate::server_text::Text("msg.596ebff47c93b467"));
            }
            let address = self.address.trim().parse::<SocketAddr>()?;
            let root = Path::new(&self.root);
            if !root.is_absolute() {
                anyhow::bail!(AbsoluteFolderRequired);
            }
            crate::tftp_server::Server::start_authorized(
                address,
                root,
                Duration::from_secs(u64::from(self.minutes) * 60),
                self.writable,
                self.exposure.permit(address),
            )
        })();
        match result {
            Ok(server) => {
                self.server = Some(server);
                self.status = "msg.f7ff8ef4e8c5d980";
            }
            Err(error) => self.error = Some(error),
        }
    }

    fn show(&mut self, ui: &mut egui::Ui) {
        let allow_servers = crate::enterprise_policy::current().allow_local_servers;
        ui.heading("TFTP");
        ui.add_enabled_ui(allow_servers && self.server.is_none(), |ui| {
            crate::ui_widgets::field_label(ui, crate::i18n::text("msg.70898575055e7311"));
            crate::ui_widgets::pasteable_singleline_with_id(
                ui,
                ui.next_auto_id(),
                egui::TextEdit::singleline(&mut self.root).desired_width(f32::INFINITY),
            );
            ui.horizontal_wrapped(|ui| {
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.aa06cd6e94aee3a4"));
                crate::ui_widgets::pasteable_singleline_with_id(
                    ui,
                    ui.next_auto_id(),
                    egui::TextEdit::singleline(&mut self.address),
                );
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.9b73536613e9aea0"));
                ui.add(egui::DragValue::new(&mut self.minutes).range(1..=1440));
            });
            ui.checkbox(&mut self.writable, crate::i18n::text("msg.c5c60f40edc09dff"));
            self.exposure.show(ui, "TFTP", &self.address, true);
            crate::ui_widgets::right_actions(ui, |ui| {
                if ui
                    .add_enabled(
                        allow_servers
                            && Path::new(&self.root).is_absolute()
                            && self.address.trim().parse::<SocketAddr>().is_ok(),
                        egui::Button::new(crate::i18n::text("msg.5f974e4efccc2b70")),
                    )
                    .clicked()
                {
                    self.start();
                }
            });
        });
        if let Some(server) = &self.server {
            let address = server.address.to_string();
            ui.horizontal(|ui| {
                ui.monospace(&address);
                if ui.button(crate::i18n::text("msg.72a7549bb18f19ed")).clicked() {
                    ui.ctx().copy_text(address);
                }
            });
            crate::ui_widgets::right_actions(ui, |ui| {
                if ui.button(crate::i18n::text("msg.10133d646820a910")).clicked() {
                    server.stop();
                    self.status = "msg.5278f65bf45ffe64";
                }
            });
        }
        ui.label(crate::i18n::text(self.status));
        if let Some(error) = &self.error { crate::ui_widgets::error_notification(ui, &crate::tr_format!("msg.e1a293a3897b473a", error = error)); }
    }
}


