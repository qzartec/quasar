use anyhow::{bail, Context, Result};
use eframe::egui;
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::Duration,
};

#[derive(Default)]
enum WolError {
    #[default]
    Empty,
    Start(std::io::Error),
    Detailed(anyhow::Error),
}
impl WolError {
    fn clear(&mut self) {
        *self = Self::Empty;
    }
    fn display(&self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Start(error) => crate::tr_format!("msg.7facc09c2f3a2b4e", error = error),
            Self::Detailed(error) => format!("{error:#}"),
        }
    }
}
#[derive(Debug)]
struct SendContext {
    target: SocketAddr,
    sent: u8,
}
impl std::fmt::Display for SendContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (target, sent) = (&self.target, self.sent);
        f.write_str(&crate::tr_format!(
            "msg.e87b138a8e2eab76",
            sent = sent,
            target = target
        ))
    }
}
impl std::error::Error for SendContext {}

pub struct Manager {
    pub visible: bool,
    mac: String,
    broadcast: String,
    source: String,
    port: u16,
    copies: u8,
    pending: Option<Receiver<Result<usize>>>,
    status: Option<usize>,
    error: WolError,
}

impl Default for Manager {
    fn default() -> Self {
        Self {
            visible: false,
            mac: String::new(),
            broadcast: "255.255.255.255".into(),
            source: String::new(),
            port: 9,
            copies: 3,
            pending: None,
            status: None,
            error: WolError::default(),
        }
    }
}

impl Manager {
    fn send(&mut self) {
        self.error.clear();
        self.status = None;
        if !crate::enterprise_policy::current().allow_wol {
            self.error = WolError::Detailed(
                crate::network_diagnostics::NetworkError("msg.596ebff47c93b467").into(),
            );
            return;
        }
        let request =
            (|| -> Result<_> {
                let mac = parse_mac(self.mac.trim())?;
                let target: IpAddr = self
                    .broadcast
                    .trim()
                    .trim_matches(['[', ']'])
                    .parse()
                    .context(crate::network_diagnostics::NetworkError(
                        "msg.72b3ac6c83395578",
                    ))?;
                if target.is_unspecified() || (target.is_ipv4() && target.is_multicast()) {
                    bail!(crate::network_diagnostics::NetworkError(
                        "msg.82d562ef10b4c91a"
                    ));
                }
                let source: IpAddr = if self.source.trim().is_empty() {
                    match target {
                        IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
                        IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::UNSPECIFIED),
                    }
                } else {
                    self.source
                        .trim()
                        .trim_matches(['[', ']'])
                        .parse()
                        .context(crate::network_diagnostics::NetworkError(
                            "msg.8998bb53dabe4f11",
                        ))?
                };
                if target.is_ipv4() != source.is_ipv4() {
                    bail!(crate::network_diagnostics::NetworkError(
                        "msg.8998bb53dabe4f11"
                    ));
                }
                Ok((
                    mac,
                    SocketAddr::new(target, self.port),
                    source,
                    self.copies,
                ))
            })();
        let (mac, target, source, copies) = match request {
            Ok(request) => request,
            Err(error) => {
                self.error = WolError::Detailed(error);
                return;
            }
        };
        let (send, receive) = mpsc::channel();
        match thread::Builder::new()
            .name("codebase-wol".into())
            .spawn(move || {
                let _ = send.send(send_packets(mac, target, source, copies));
            }) {
            Ok(_) => self.pending = Some(receive),
            Err(error) => self.error = WolError::Start(error),
        }
    }

    pub fn poll(&mut self) {
        let Some(receive) = &self.pending else {
            return;
        };
        let result = match receive.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!(
                crate::network_diagnostics::NetworkError("msg.bb2a4af3fcbf5574")
            )),
        };
        self.pending = None;
        match result {
            Ok(copies) => self.status = Some(copies),
            Err(error) => self.error = WolError::Detailed(error),
        }
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.visible {
            return;
        }
        let mut visible = self.visible;
        let mut close_clicked = false;
        crate::ui_dialogs::Window::new("msg.08527d733696b982")
            .open(&mut visible)
            .default_width(460.0)
            .show(ctx, |ui| {
                let mac_label = crate::i18n::text("msg.98cefb65914b4898");
                let broadcast_label = crate::i18n::text("msg.8a9f7c8345e82c2f");
                let source_label = crate::i18n::text("msg.9be2f861016b5b9d");
                let port_label = crate::i18n::text("msg.c79af2046d5e8202");
                let copies_label = crate::i18n::text("msg.2b1c2ba0df8d491f");
                let caption_width = crate::ui_widgets::measure_caption_width(
                    ui,
                    &[
                        mac_label,
                        broadcast_label,
                        source_label,
                        port_label,
                        copies_label,
                    ],
                );
                let can_send = self.pending.is_none()
                    && crate::enterprise_policy::current().allow_wol
                    && parse_mac(self.mac.trim()).is_ok()
                    && self
                        .broadcast
                        .trim()
                        .trim_matches(['[', ']'])
                        .parse::<IpAddr>()
                        .is_ok()
                    && (self.source.trim().is_empty()
                        || self
                            .source
                            .trim()
                            .trim_matches(['[', ']'])
                            .parse::<IpAddr>()
                            .is_ok());
                ui.add_enabled_ui(self.pending.is_none(), |ui| {
                    crate::ui_widgets::connection_field_with_width(
                        ui,
                        mac_label,
                        caption_width,
                        |ui| {
                            let mac_resp = crate::ui_widgets::pasteable_singleline(
                                ui,
                                egui::TextEdit::singleline(&mut self.mac)
                                    .hint_text("00:11:22:33:44:55")
                                    .char_limit(32)
                                    .desired_width(f32::INFINITY),
                            );
                            crate::ui_dialogs::focus_first_field_if_new(ui, &mac_resp);
                        },
                    );
                    crate::ui_widgets::connection_field_with_width(
                        ui,
                        broadcast_label,
                        caption_width,
                        |ui| {
                            crate::ui_widgets::pasteable_singleline(
                                ui,
                                egui::TextEdit::singleline(&mut self.broadcast)
                                    .char_limit(45)
                                    .desired_width(f32::INFINITY),
                            );
                        },
                    );
                    crate::ui_widgets::connection_field_with_width(
                        ui,
                        source_label,
                        caption_width,
                        |ui| {
                            crate::ui_widgets::pasteable_singleline(
                                ui,
                                egui::TextEdit::singleline(&mut self.source)
                                    .hint_text(crate::i18n::text("msg.353cf589e95b3c85"))
                                    .char_limit(45)
                                    .desired_width(f32::INFINITY),
                            );
                        },
                    );
                    crate::ui_widgets::connection_field_with_width(
                        ui,
                        port_label,
                        caption_width,
                        |ui| {
                            ui.add(egui::DragValue::new(&mut self.port).range(1..=65535));
                        },
                    );
                    crate::ui_widgets::connection_field_with_width(
                        ui,
                        copies_label,
                        caption_width,
                        |ui| {
                            ui.add(egui::DragValue::new(&mut self.copies).range(1..=5));
                        },
                    );
                });
                if self.pending.is_some() {
                    ui.spinner();
                }
                if let Some(copies) = self.status {
                    ui.label(crate::tr_format!("msg.88475d1968486d51", copies = copies));
                }
                crate::ui_widgets::error_notification(ui, &self.error.display());
                let mut send_clicked = false;
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    close_clicked = ui
                        .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                        .clicked();
                    send_clicked = crate::ui_widgets::primary_enabled(
                        ui,
                        crate::i18n::text("msg.b9cf206e00b85694"),
                        can_send,
                    )
                    .clicked();
                });
                if send_clicked
                    || (!close_clicked && can_send && crate::ui_widgets::modal_enter_pressed(ui))
                {
                    self.send();
                }
            });
        self.visible = visible && !close_clicked;
    }
}

fn parse_mac(value: &str) -> Result<[u8; 6]> {
    let value = value.trim();
    let compact = if value.contains(':') || value.contains('-') {
        let separator = if value.contains(':') { ':' } else { '-' };
        let parts: Vec<_> = value.split(separator).collect();
        if parts.len() != 6 || parts.iter().any(|part| part.len() != 2) {
            bail!(crate::network_diagnostics::NetworkError(
                "msg.6b81b81c3c4d112f"
            ));
        }
        parts.concat()
    } else {
        value.to_owned()
    };
    if compact.len() != 12 || !compact.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        bail!(crate::network_diagnostics::NetworkError(
            "msg.6b81b81c3c4d112f"
        ));
    }
    let mut address = [0; 6];
    for (index, byte) in address.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&compact[index * 2..index * 2 + 2], 16)?;
    }
    if address == [0; 6] || address[0] & 1 != 0 {
        bail!(crate::network_diagnostics::NetworkError(
            "msg.6d9fb43bb59df085"
        ));
    }
    Ok(address)
}

fn send_packets(mac: [u8; 6], target: SocketAddr, source: IpAddr, copies: u8) -> Result<usize> {
    crate::network_proxy::require_direct_transport(&target.ip().to_string(), "Wake-on-LAN UDP")?;
    let socket = UdpSocket::bind(SocketAddr::new(source, 0)).context(
        crate::network_diagnostics::NetworkError("msg.b97786fb856e56f1"),
    )?;
    if target.is_ipv4() {
        socket.set_broadcast(true)?;
    }
    socket.set_write_timeout(Some(Duration::from_secs(2)))?;
    let mut packet = [0xff; 102];
    for repeat in packet[6..].chunks_exact_mut(6) {
        repeat.copy_from_slice(&mac);
    }
    for sent in 0..copies {
        if sent != 0 {
            thread::sleep(Duration::from_millis(120));
        }
        let written = socket
            .send_to(&packet, target)
            .with_context(|| SendContext { target, sent })?;
        if written != packet.len() {
            bail!(crate::network_diagnostics::NetworkError(
                "msg.18214f3fef20a5d8"
            ));
        }
    }
    Ok(usize::from(copies))
}


