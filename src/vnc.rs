use crate::{
    rfb::{Connection, Event},
    storage, vault,
};
use anyhow::{ensure, Result};
use eframe::egui::{self, Color32, TextureHandle, TextureOptions};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use zeroize::{Zeroize, Zeroizing};

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Profile {
    pub(crate) name: String,
    pub(crate) group: String,
    pub(crate) host: String,
    port: u16,
    pub(crate) username: String,
    shared: bool,
    jpeg_quality: Option<u8>,
    tls: crate::rfb::TlsPolicy,
    pub(crate) ssh: Option<crate::session::Session>,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            name: crate::i18n::text("msg.e477998c874905d1").into(),
            group: String::new(),
            host: "127.0.0.1".into(),
            port: 5900,
            username: String::new(),
            shared: true,
            jpeg_quality: None,
            tls: crate::rfb::TlsPolicy::Auto,
            ssh: None,
        }
    }
}

impl Profile {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            !self.host.trim().is_empty()
                && !self
                    .host
                    .chars()
                    .any(|ch| ch.is_whitespace() || ch.is_control())
                && self.port > 0,
            crate::rfb::RfbText("msg.14cc770757ec6e7d")
        );
        if let Some(ssh) = &self.ssh {
            ssh.validate_endpoint()?;
            ssh.validate_file_proxy()?;
            ensure!(
                !ssh.user.is_empty(),
                crate::rfb::RfbText("msg.d19b61a247d6f7c9")
            );
        }
        Ok(())
    }
}

fn legacy_credential_key(profile: &Profile) -> String {
    let identity = if let Some(ssh) = &profile.ssh {
        serde_json::to_vec(&(
            "vnc-ssh",
            &profile.host,
            profile.port,
            vault::profile_key(ssh),
            &ssh.jump,
            &ssh.file_proxy,
        ))
    } else {
        serde_json::to_vec(&("vnc", &profile.host, profile.port))
    }
    .unwrap_or_default();
    format!("{:x}", Sha256::digest(identity))
}

fn credential_key(profile: &Profile) -> String {
    if profile.username.is_empty() {
        return legacy_credential_key(profile);
    }
    let identity = if let Some(ssh) = &profile.ssh {
        serde_json::to_vec(&(
            "vnc-ssh-v2",
            &profile.host,
            profile.port,
            &profile.username,
            vault::profile_key(ssh),
            &ssh.jump,
            &ssh.file_proxy,
        ))
    } else {
        serde_json::to_vec(&("vnc-v2", &profile.host, profile.port, &profile.username))
    }
    .unwrap_or_default();
    format!("{:x}", Sha256::digest(identity))
}

fn lookup_vault_key(profile: &Profile, vault: &vault::Manager) -> Option<String> {
    let primary = credential_key(profile);
    if vault.has_key(&primary) {
        return Some(primary);
    }
    if !profile.username.is_empty() {
        let legacy = legacy_credential_key(profile);
        if vault.has_key(&legacy) {
            return Some(legacy);
        }
    }
    None
}

fn matches_credential_key(profile: &Profile, key: &str) -> bool {
    credential_key(profile) == key
        || (!profile.username.is_empty() && legacy_credential_key(profile) == key)
}

struct Cursor {
    texture: TextureHandle,
    size: egui::Vec2,
    hotspot: egui::Vec2,
}
struct ScreenTile {
    texture: TextureHandle,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
}

const RECORD_LIMIT: usize = 100_000;

enum RemoteEvent {
    Key(u32, bool),
    Pointer(u16, u16, u8),
}

enum VncStatus {
    Phrase(&'static str),
    Connecting(String, u16),
    Connected {
        name: String,
        authentication: &'static str,
        encrypted: bool,
        gateway: Option<String>,
    },
    External(String),
    SshNotice(crate::sftp::NoticeKind, std::sync::Arc<anyhow::Error>),
    SshFailure(std::sync::Arc<anyhow::Error>),
}

fn authentication_display(label: &str) -> &str {
    let key = match label {
        "Без аутентификации" => "msg.b3ee5a0ff46bf5e8",
        "VNC Authentication" => "msg.450b383778b7ae2c",
        "VeNCrypt X.509 · VNC Authentication" => "msg.889f9b415c8746d1",
        "VeNCrypt X.509 · без пароля" => "msg.e4e48fe236f0d95d",
        "VeNCrypt X.509 · логин и пароль" => "msg.2352c910abfce199",
        _ => label,
    };
    crate::i18n::text(key)
}
impl VncStatus {
    fn display(&self) -> String {
        match self {
            Self::Phrase(key) => crate::i18n::text(key).to_owned(),
            Self::Connecting(host, port) => crate::tr_format!("msg.5284e2df02e38b67", host, port),
            Self::Connected {
                name,
                authentication,
                encrypted: _,
                gateway: Some(gateway),
            } => {
                crate::tr_format!(
                    "msg.17bf5637bcb85e7e",
                    name = name,
                    authentication = authentication_display(authentication),
                    gateway = gateway
                )
            }
            Self::Connected {
                name,
                authentication,
                encrypted: true,
                gateway: None,
            } => format!("{name} · {} · TLS", authentication_display(authentication)),
            Self::Connected {
                name,
                authentication,
                encrypted: false,
                gateway: None,
            } => {
                crate::tr_format!(
                    "msg.4fb26192a184b370",
                    name = name,
                    authentication = authentication_display(authentication)
                )
            }
            Self::External(value) => value.clone(),
            Self::SshNotice(kind, error) => kind.display(error),
            Self::SshFailure(error) => format!("{error:#}"),
        }
    }
}

struct Client {
    id: u64,
    profile: Profile,
    name: String,
    endpoint: String,
    connection: Option<Connection>,
    connected: bool,
    password: Zeroizing<String>,
    vault_password: bool,
    auto_requested_key: Option<(String, u64)>,
    tiles: Vec<ScreenTile>,
    cursor: Option<Cursor>,
    width: u16,
    height: u16,
    status: VncStatus,
    error: String,
    error_fatal: bool,
    error_phrase: Option<(&'static str, String)>,
    error_detail: Option<(String, std::sync::Arc<anyhow::Error>)>,
    pending_error_detail: Option<(String, std::sync::Arc<anyhow::Error>)>,
    clipboard: String,
    held: BTreeSet<u32>,
    pending_key_releases: BTreeSet<u32>,
    pending_pointer_release: Option<(u16, u16, u8)>,
    pointer: Option<(u16, u16, u8)>,
    focused: bool,
    bell_count: u64,
    ssh_dialog: crate::ssh_dialog::Dialog,
    certificate: Option<crate::rfb::CertificateRequest>,
    ssh_gateway: Option<String>,
    recording: bool,
    recorded: Vec<RemoteEvent>,
    recording_full: bool,
}

impl Client {
    fn set_error_detail(&mut self, error: anyhow::Error) {
        if self.error_fatal {
            return;
        }
        self.error = error.to_string();
        self.error_phrase = None;
        self.error_detail = Some((self.error.clone(), std::sync::Arc::new(error)));
    }
    fn new(
        id: u64,
        profile: &Profile,
        password: Zeroizing<String>,
        agent_socket: Option<&std::path::Path>,
    ) -> Self {
        let mut client = Self::detached(id, profile);
        client.password = password;
        client.start(agent_socket);
        client.status = VncStatus::Connecting(profile.host.clone(), profile.port);
        client
    }

    fn detached(id: u64, profile: &Profile) -> Self {
        Self {
            id,
            profile: profile.clone(),
            name: profile.name.clone(),
            endpoint: format!("{}:{}", profile.host, profile.port),
            connection: None,
            connected: false,
            password: Zeroizing::new(String::new()),
            vault_password: false,
            auto_requested_key: None,
            tiles: Vec::new(),
            cursor: None,
            width: 0,
            height: 0,
            status: VncStatus::Phrase("msg.0417fd2655173fd0"),
            error: String::new(),
            error_fatal: false,
            error_phrase: None,
            error_detail: None,
            pending_error_detail: None,
            clipboard: String::new(),
            held: BTreeSet::new(),
            pending_key_releases: BTreeSet::new(),
            pending_pointer_release: None,
            pointer: None,
            focused: false,
            bell_count: 0,
            ssh_dialog: Default::default(),
            certificate: None,
            recording: false,
            recorded: Vec::new(),
            recording_full: false,
            ssh_gateway: profile
                .ssh
                .as_ref()
                .map(|profile| format!("{}@{}:{}", profile.user, profile.host, profile.port)),
        }
    }

    fn start(&mut self, agent_socket: Option<&std::path::Path>) {
        if let Err(error) = self.profile.validate() {
            self.error = error.to_string();
            self.error_detail = Some((self.error.clone(), std::sync::Arc::new(error)));
            return;
        }
        self.release();
        self.ssh_dialog.clear();
        self.tiles.clear();
        self.cursor = None;
        self.held.clear();
        self.pending_key_releases.clear();
        self.pending_pointer_release = None;
        self.pointer = None;
        self.connected = false;
        self.error.clear();
        self.error_fatal = false;
        self.error_phrase = None;
        self.error_detail = None;
        self.status = VncStatus::Connecting(self.profile.host.clone(), self.profile.port);
        self.ssh_gateway = self
            .profile
            .ssh
            .as_ref()
            .map(|profile| format!("{}@{}:{}", profile.user, profile.host, profile.port));
        let password = std::mem::take(&mut self.password);
        self.vault_password = false;
        self.auto_requested_key = None;
        self.connection = Some(Connection::start(
            crate::rfb::Options {
                host: self.profile.host.clone(),
                port: self.profile.port,
                username: self.profile.username.clone(),
                shared: self.profile.shared,
                jpeg_quality: self.profile.jpeg_quality,
                tls: self.profile.tls,
                ssh: self.profile.ssh.clone(),
                agent_socket: agent_socket.map(std::path::Path::to_owned),
            },
            password,
        ));
    }

    fn disconnect(&mut self, status: &'static str) {
        self.release();
        self.ssh_dialog.clear();
        self.certificate = None;
        self.connection = None;
        self.connected = false;
        self.tiles.clear();
        self.cursor = None;
        self.held.clear();
        self.pending_key_releases.clear();
        self.pending_pointer_release = None;
        self.pointer = None;
        self.password.zeroize();
        self.vault_password = false;
        self.clipboard.zeroize();
        self.status = VncStatus::Phrase(status);
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(connection) = &self.connection {
            while let Ok(request) = connection.certificates.try_recv() {
                self.certificate = Some(request);
            }
        }
        let events: Vec<_> = self
            .connection
            .as_ref()
            .map(|c| c.events.try_iter().take(16).collect())
            .unwrap_or_default();
        let mut newest: Option<(u16, u16, Vec<u8>)> = None;
        let mut saw_channel_frame = false;
        for event in events {
            match event {
                Event::Ssh(event) => {
                    if self.connection.is_some() {
                        if let Some(status) = self.ssh_dialog.accept(event) {
                            self.status = match status {
                                crate::ssh_dialog::DialogStatus::Phrase(key) => {
                                    VncStatus::Phrase(key)
                                }
                                crate::ssh_dialog::DialogStatus::External(value) => {
                                    VncStatus::External(value)
                                }
                                crate::ssh_dialog::DialogStatus::Notice(kind, error) => {
                                    VncStatus::SshNotice(kind, error)
                                }
                                crate::ssh_dialog::DialogStatus::Failure(error) => {
                                    VncStatus::SshFailure(error)
                                }
                            };
                        }
                    }
                }
                Event::Connected {
                    name,
                    width,
                    height,
                    authentication,
                    encrypted,
                } => {
                    self.connected = true;
                    self.width = width;
                    self.height = height;
                    self.status = VncStatus::Connected {
                        name,
                        authentication,
                        encrypted,
                        gateway: self.ssh_gateway.clone(),
                    };
                }
                Event::Frame {
                    width,
                    height,
                    rgba,
                } => {
                    self.width = width;
                    self.height = height;
                    saw_channel_frame = true;
                    if let Some((_, _, old)) = newest.replace((width, height, rgba)) {
                        if let Some(connection) = &self.connection {
                            connection.recycle_frame(old);
                        }
                    }
                }
                Event::Cursor {
                    width,
                    height,
                    x,
                    y,
                    rgba,
                } => {
                    if width == 0 || height == 0 {
                        self.cursor = None;
                    } else if width as usize > ctx.input(|i| i.max_texture_side)
                        || height as usize > ctx.input(|i| i.max_texture_side)
                    {
                        const CURSOR_LIMIT_ERROR: &str = "msg.40ea58aa24c47807";
                        if !self.error_fatal {
                            self.error = crate::i18n::text(CURSOR_LIMIT_ERROR).into();
                            self.error_phrase = Some((CURSOR_LIMIT_ERROR, self.error.clone()));
                            self.error_detail = None;
                        }
                        self.cursor = None;
                    } else {
                        let image = egui::ColorImage::from_rgba_unmultiplied(
                            [width as usize, height as usize],
                            &rgba,
                        );
                        let texture = ctx.load_texture(
                            format!("vnc-cursor-{}", self.id),
                            image,
                            TextureOptions::LINEAR,
                        );
                        self.cursor = Some(Cursor {
                            texture,
                            size: egui::vec2(width as f32, height as f32),
                            hotspot: egui::vec2(x as f32, y as f32),
                        });
                    }
                }
                Event::Clipboard(text) => {
                    self.clipboard.zeroize();
                    self.clipboard = text;
                }
                Event::Bell => self.bell_count = self.bell_count.saturating_add(1),
                Event::ErrorDetail { original, error } => {
                    self.pending_error_detail = Some((original, error));
                }
                Event::Error(error) => {
                    let detail = if self
                        .pending_error_detail
                        .as_ref()
                        .is_some_and(|(original, _)| original == &error)
                    {
                        self.pending_error_detail.take()
                    } else {
                        None
                    };
                    let nonfatal = detail
                        .as_ref()
                        .is_some_and(|(_, err)| crate::rfb::is_nonfatal_error(err));
                    if !self.error_fatal {
                        self.error = error;
                        self.error_detail = detail;
                        self.error_phrase = None;
                        if !nonfatal {
                            self.error_fatal = true;
                        }
                    }
                }
                Event::Disconnected => {
                    self.pending_error_detail = None;
                    self.ssh_dialog.clear();
                    self.certificate = None;
                    self.connection = None;
                    self.connected = false;
                    self.held.clear();
                    self.pending_key_releases.clear();
                    self.pending_pointer_release = None;
                    self.pointer = None;
                    self.status = VncStatus::Phrase("msg.f60fc92b2f4245b3");
                }
            }
        }
        if let Some(connection) = &self.connection {
            if let Some((width, height, rgba)) = connection.take_latest_frame(saw_channel_frame) {
                self.width = width;
                self.height = height;
                if let Some((_, _, old)) = newest.replace((width, height, rgba)) {
                    connection.recycle_frame(old);
                }
            }
        }
        if self.connected {
            for symbol in self.pending_key_releases.clone() {
                self.key(symbol, false);
            }
            if let Some((x, y, buttons)) = self.pending_pointer_release {
                self.pointer(x, y, buttons);
            }
        }
        if let Some((width, height, pixels)) = newest {
            if let Err(error) = self.update_frame(ctx, width as usize, height as usize, &pixels) {
                self.error = error.to_string();
                self.error_fatal = true;
                self.error_phrase = None;
                self.error_detail = Some((self.error.clone(), std::sync::Arc::new(error)));
                self.connection = None;
                self.connected = false;
                self.tiles.clear();
            } else if let Some(connection) = &self.connection {
                connection.recycle_frame(pixels);
            }
        }
    }

    fn update_frame(
        &mut self,
        ctx: &egui::Context,
        width: usize,
        height: usize,
        pixels: &[u8],
    ) -> Result<()> {
        let side = ctx.input(|i| i.max_texture_side).min(4096);
        if side < 64 {
            anyhow::bail!(crate::rfb::RfbText("msg.ed589740562ad5ab"));
        }
        let mut index = 0;
        for y in (0..height).step_by(side) {
            for x in (0..width).step_by(side) {
                let tile_width = (width - x).min(side);
                let tile_height = (height - y).min(side);
                let mut patch = Vec::new();
                patch.try_reserve_exact(tile_width * tile_height * 4)?;
                for row in y..y + tile_height {
                    let start = (row * width + x) * 4;
                    patch.extend_from_slice(&pixels[start..start + tile_width * 4]);
                }
                let image =
                    egui::ColorImage::from_rgba_unmultiplied([tile_width, tile_height], &patch);
                if let Some(tile) = self.tiles.get_mut(index) {
                    tile.texture.set(image, TextureOptions::LINEAR);
                    tile.x = x;
                    tile.y = y;
                    tile.width = tile_width;
                    tile.height = tile_height;
                } else {
                    self.tiles.push(ScreenTile {
                        texture: ctx.load_texture(
                            format!("vnc-screen-{}-{index}", self.id),
                            image,
                            TextureOptions::LINEAR,
                        ),
                        x,
                        y,
                        width: tile_width,
                        height: tile_height,
                    });
                }
                index += 1;
            }
        }
        self.tiles.truncate(index);
        Ok(())
    }

    fn send(&mut self, action: impl FnOnce(&Connection) -> Result<()>) -> bool {
        let Some(connection) = &self.connection else {
            return false;
        };
        if let Err(error) = action(connection) {
            self.set_error_detail(error);
            return false;
        }
        true
    }

    fn key(&mut self, symbol: u32, down: bool) {
        if !self.play_key(symbol, down) {
            return;
        }
        self.record(RemoteEvent::Key(symbol, down));
    }

    fn play_key(&mut self, symbol: u32, down: bool) -> bool {
        if !down && !self.held.contains(&symbol) {
            return true;
        }
        if down && !self.pending_key_releases.is_empty() {
            return false;
        }
        if self.send(|connection| connection.key(symbol, down)) {
            if down {
                self.held.insert(symbol);
            } else {
                self.held.remove(&symbol);
                self.pending_key_releases.remove(&symbol);
            }
            true
        } else {
            if !down {
                self.pending_key_releases.insert(symbol);
            }
            false
        }
    }

    fn sync_modifiers(&mut self, modifiers: egui::Modifiers) {
        for (pressed, symbol) in [
            (modifiers.shift, 0xffe1),
            (modifiers.ctrl, 0xffe3),
            (modifiers.alt, 0xffe9),
            (modifiers.mac_cmd, 0xffeb),
        ] {
            if pressed != self.held.contains(&symbol) {
                self.key(symbol, pressed);
            }
        }
    }

    fn shortcut(&mut self, symbols: &[u32]) {
        let events: Vec<_> = self
            .held
            .iter()
            .map(|&key| (key, false))
            .chain(symbols.iter().map(|&key| (key, true)))
            .chain(symbols.iter().rev().map(|&key| (key, false)))
            .collect();
        if self.send(|connection| connection.keys(&events)) {
            self.held.clear();
            self.pending_key_releases.clear();
            for (symbol, down) in events {
                self.record(RemoteEvent::Key(symbol, down));
            }
        }
    }

    fn pointer(&mut self, x: u16, y: u16, buttons: u8) {
        if self.pointer == Some((x, y, buttons)) {
            return;
        }
        if self.play_pointer(x, y, buttons) {
            self.record(RemoteEvent::Pointer(x, y, buttons));
        }
    }

    fn play_pointer(&mut self, x: u16, y: u16, buttons: u8) -> bool {
        if self.pointer == Some((x, y, buttons)) {
            return true;
        }
        if self
            .pending_pointer_release
            .is_some_and(|(_, _, pending)| buttons & !pending != 0)
        {
            return false;
        }
        if self.send(|connection| connection.pointer(x, y, buttons)) {
            self.pending_pointer_release = None;
            self.pointer = Some((x, y, buttons));
            true
        } else {
            if let Some((_, _, old)) = self.pointer {
                if old & !buttons != 0 {
                    self.pending_pointer_release = Some((x, y, old & buttons));
                }
            }
            false
        }
    }

    fn record(&mut self, event: RemoteEvent) {
        if !self.recording || self.recording_full {
            return;
        }
        if self.recorded.len() >= RECORD_LIMIT {
            self.recording_full = true;
            return;
        }
        self.recorded.push(event);
    }

    fn release(&mut self) {
        let held: Vec<_> = self.held.iter().copied().collect();
        for key in held {
            self.key(key, false);
        }
        if let Some((x, y, _)) = self.pointer {
            self.pointer(x, y, 0);
        }
        self.focused = false;
    }

    fn type_text(&mut self, text: &str) {
        if !self.send_text(text) {
            return;
        }
        for symbol in crate::rfb::text_symbols(text) {
            self.record(RemoteEvent::Key(symbol, true));
            self.record(RemoteEvent::Key(symbol, false));
        }
    }

    fn send_text(&mut self, text: &str) -> bool {
        self.sync_modifiers(egui::Modifiers::default());
        if !self.pending_key_releases.is_empty() {
            return false;
        }
        if text.len() > 64 * 1024 {
            const TEXT_LIMIT_ERROR: &str = "msg.61053eb520bfd44a";
            self.error = crate::i18n::text(TEXT_LIMIT_ERROR).into();
            self.error_phrase = Some((TEXT_LIMIT_ERROR, self.error.clone()));
            return false;
        }
        self.send(|connection| connection.type_text(text))
    }

    fn input(&mut self, ui: &mut egui::Ui, response: &egui::Response, scale: f32, view_only: bool) {
        let ctx = ui.ctx();
        if response.clicked() {
            response.request_focus();
        }
        let focused =
            response.has_focus() && ctx.input(|i| i.focused) && !view_only && self.connected;
        if !focused {
            if self.focused {
                self.release();
            }
        }
        self.focused = focused;
        if !view_only && self.connected && (response.hovered() || response.dragged()) {
            if let Some(position) = response
                .interact_pointer_pos()
                .or_else(|| ctx.input(|i| i.pointer.hover_pos()))
            {
                let x = (((position.x - response.rect.left()) / scale).max(0.0) as u16)
                    .min(self.width.saturating_sub(1));
                let y = (((position.y - response.rect.top()) / scale).max(0.0) as u16)
                    .min(self.height.saturating_sub(1));
                let buttons = ctx.input(|i| {
                    u8::from(i.pointer.button_down(egui::PointerButton::Primary))
                        | (u8::from(i.pointer.button_down(egui::PointerButton::Middle)) << 1)
                        | (u8::from(i.pointer.button_down(egui::PointerButton::Secondary)) << 2)
                });
                self.pointer(x, y, buttons);
                if response.hovered() {
                    let scroll = ctx.input(|i| i.raw_scroll_delta);
                    for (active, mask) in [
                        (scroll.y > 0.0, 8),
                        (scroll.y < 0.0, 16),
                        (scroll.x > 0.0, 32),
                        (scroll.x < 0.0, 64),
                    ] {
                        if active {
                            self.pointer(x, y, buttons | mask);
                            self.pointer(x, y, buttons);
                        }
                    }
                    ctx.input_mut(|i| {
                        i.smooth_scroll_delta = egui::Vec2::ZERO;
                    });
                    ui.output_mut(|output| output.cursor_icon = egui::CursorIcon::None);
                    if let Some(cursor) = &self.cursor {
                        let target = egui::Rect::from_min_size(
                            position - cursor.hotspot * scale,
                            cursor.size * scale,
                        );
                        ui.painter().with_clip_rect(response.rect).image(
                            cursor.texture.id(),
                            target,
                            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                }
            }
        } else if let Some((x, y, buttons)) = self.pointer {
            if buttons != 0 {
                self.pointer(x, y, 0);
            }
        }
        if !focused {
            return;
        }
        let events = ctx.input(|i| i.events.clone());
        let has_text = events
            .iter()
            .any(|e| matches!(e, egui::Event::Text(_) | egui::Event::Paste(_)));
        let has_paste = events.iter().any(|e| matches!(e, egui::Event::Paste(_)));
        for event in events {
            match event {
                egui::Event::Copy | egui::Event::Cut => {
                    let symbol = if matches!(event, egui::Event::Copy) {
                        u32::from('c')
                    } else {
                        u32::from('x')
                    };
                    self.shortcut(&[0xffe3, symbol]);
                }
                egui::Event::Text(text) | egui::Event::Paste(text) => self.type_text(&text),
                egui::Event::Key {
                    key,
                    pressed,
                    modifiers,
                    ..
                } => {
                    if modifiers.ctrl
                        && (key == egui::Key::Space || (modifiers.shift && key == egui::Key::L))
                    {
                        continue;
                    }
                    if has_paste && modifiers.ctrl && key == egui::Key::V {
                        continue;
                    }
                    self.sync_modifiers(modifiers);
                    if let Some(symbol) = special_key(key) {
                        self.key(symbol, pressed);
                    } else if !pressed
                        || (!has_text && (modifiers.ctrl || modifiers.alt || modifiers.mac_cmd))
                    {
                        if let Some(symbol) = ascii_key(key, modifiers.shift) {
                            self.key(symbol, pressed);
                        }
                    }
                }
                _ => {}
            }
        }
        self.sync_modifiers(ctx.input(|i| i.modifiers));
    }

    fn certificate_window(&mut self, ctx: &egui::Context) {
        let Some(request) = &mut self.certificate else {
            return;
        };
        let mut open = true;
        let mut decision = None;
        crate::ui_dialogs::Window::new_display(crate::tr_format!(
            "msg.fbecea717670723c",
            self.name
        ))
        .id(egui::Id::new(("vnc-certificate", self.id)))
        .open(&mut open)
        .collapsible(false)
        .modal(true)
        .default_width(560.0)
        .show(ctx, |ui| {
            ui.label(crate::tr_format!("msg.bc1a5d3240312611", request.endpoint));
            if let Some(previous) = &request.previous {
                ui.colored_label(
                    Color32::LIGHT_RED,
                    crate::i18n::text("msg.50dbc8fd8904d149"),
                );
                ui.label(crate::i18n::text("msg.1bb5cf1d3ce4d1a4"));
                ui.monospace(previous);
            }
            ui.label(crate::i18n::text("msg.0ed41b980db89ecd"));
            ui.monospace(&request.fingerprint);
            ui.small(&request.reason);
            ui.label(crate::i18n::text("msg.70a7c33d3cc3b448"));
            crate::ui_widgets::dialog_actions(ui, |ui| {
                if ui
                    .button(crate::i18n::text("msg.899c5d6de8917aac"))
                    .clicked()
                {
                    decision = Some(crate::rfb::CertificateTrust::Reject);
                }
                if crate::ui_widgets::primary_action(ui, crate::i18n::text("msg.37e5b821950cb89b"))
                    .clicked()
                {
                    decision = Some(crate::rfb::CertificateTrust::Once);
                }
                if ui
                    .button(crate::i18n::text("msg.f02751be6299b3b6"))
                    .clicked()
                {
                    decision = Some(crate::rfb::CertificateTrust::Remember);
                }
            });
        });
        if let Some(decision) = decision {
            if let Some(request) = self.certificate.take() {
                let _ = request.answer.send(decision);
            }
        } else if !open {
            if let Some(request) = self.certificate.take() {
                let _ = request.answer.send(crate::rfb::CertificateTrust::Reject);
            }
        }
    }

    fn show(
        &mut self,
        ui: &mut egui::Ui,
        vault: &mut vault::Manager,
        fit: bool,
        view_only: bool,
        outgoing: &mut String,
        agent_socket: Option<&std::path::Path>,
    ) {
        ui.label(self.status.display());
        ui.small(format!(
            "{} · {}×{}",
            self.endpoint, self.width, self.height
        ));
        if self.bell_count > 0 {
            ui.small(crate::tr_format!("msg.228db1916caa3423", self.bell_count));
        }
        if self.connection.is_none() {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !self.password.is_empty()
                    && ui
                        .small_button(crate::i18n::text("msg.839c53412cc53095"))
                        .clicked()
                {
                    self.password.zeroize();
                    self.vault_password = false;
                    let key = lookup_vault_key(&self.profile, vault)
                        .unwrap_or_else(|| credential_key(&self.profile));
                    self.auto_requested_key = Some((key, vault.unlock_epoch()));
                }
                if crate::ui_widgets::primary_action(
                    ui,
                    crate::i18n::text("msg.36b4c0b07f08c596"),
                )
                .clicked()
                {
                    self.start(agent_socket);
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
                    self.password.zeroize();
                    self.vault_password = false;
                    let key = lookup_vault_key(&self.profile, vault)
                        .unwrap_or_else(|| credential_key(&self.profile));
                    self.auto_requested_key = Some((key.clone(), vault.unlock_epoch()));
                    vault.request_key(key);
                }
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut *self.password)
                            .password(true)
                            .hint_text(crate::i18n::text("msg.36515cb5525b5ff5"))
                            .desired_width(f32::INFINITY),
                    )
                    .changed()
                {
                    self.vault_password = false;
                    if self.password.is_empty() {
                        let key = lookup_vault_key(&self.profile, vault)
                            .unwrap_or_else(|| credential_key(&self.profile));
                        self.auto_requested_key = Some((key, vault.unlock_epoch()));
                    }
                }
            });
            if let Some(ssh) = &self.profile.ssh {
                ui.small(crate::tr_format!(
                    "msg.2544436a27ff6385",
                    ssh.user,
                    ssh.host,
                    ssh.port
                ));
            } else {
                ui.small(crate::i18n::text("msg.d003bb1b65dc71fa"));
            }
        }
        ui.horizontal_wrapped(|ui| {
            let disconnect = ui.add_enabled(
                self.connection.is_some(),
                egui::Button::new(if self.connected {
                    crate::i18n::text("msg.396b1abe59ed4bc8")
                } else {
                    crate::i18n::text("msg.a40513ede5a913d4")
                }),
            );
            
            if disconnect.clicked() {
                self.disconnect("msg.569aae7b3b6e4117");
                outgoing.zeroize();
            }
            if ui
                .add_enabled(
                    self.connected,
                    egui::Button::new(crate::i18n::text("msg.5becfddbca818888")),
                )
                .clicked()
            {
                let (width, height) = (self.width, self.height);
                self.send(|connection| connection.refresh(width, height));
            }
            if ui
                .add_enabled(
                    self.connected && !view_only,
                    egui::Button::new("Ctrl + Alt + Del"),
                )
                .clicked()
            {
                self.shortcut(&[0xffe3, 0xffe9, 0xffff]);
            }
            if ui
                .button(crate::i18n::text("msg.746e47df4dda07a5"))
                .clicked()
            {
                ui.ctx().copy_text(self.clipboard.clone());
            }
        });
        ui.collapsing(crate::i18n::text("msg.955caa3e234728da"), |ui| {
            ui.small(
                if self
                    .connection
                    .as_ref()
                    .is_some_and(Connection::utf8_clipboard)
                {
                    crate::i18n::text("msg.df72fe496c607f08")
                } else {
                    crate::i18n::text("msg.45ac6a37f970cf09")
                },
            );
            ui.add(
                egui::TextEdit::multiline(outgoing)
                    .desired_rows(2)
                    .hint_text(crate::i18n::text("msg.fb2698f15580601b")),
            );
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        self.connected && !view_only,
                        egui::Button::new(crate::i18n::text("msg.2bf65d75333f1ca1")),
                    )
                    .clicked()
                {
                    self.type_text(outgoing);
                    outgoing.zeroize();
                }
                let clipboard_label = if self
                    .connection
                    .as_ref()
                    .is_some_and(Connection::utf8_clipboard)
                {
                    crate::i18n::text("msg.24d0d6b1ee380a72")
                } else {
                    crate::i18n::text("msg.dc9bba3744c22b1d")
                };
                if ui
                    .add_enabled(
                        self.connected && !view_only,
                        egui::Button::new(clipboard_label),
                    )
                    .clicked()
                {
                    if let Some(connection) = &self.connection {
                        match connection.clipboard(outgoing) {
                            Ok(()) => outgoing.zeroize(),
                            Err(error) => self.set_error_detail(error),
                        }
                    }
                }
            });
        });
        let detail = self
            .error_detail
            .as_ref()
            .filter(|(original, _)| original == &self.error)
            .map(|(_, error)| format!("{error:#}"));
        let shown_error = detail
            .as_deref()
            .or_else(|| {
                self.error_phrase
                    .as_ref()
                    .filter(|(_, original)| original == &self.error)
                    .map(|(key, _)| crate::i18n::text(key))
            })
            .unwrap_or(&self.error);
        crate::ui_widgets::error_notification(
            ui,
            &crate::connection_errors::describe("VNC", shown_error),
        );
        if !self.tiles.is_empty() {
            let natural = egui::vec2(self.width as f32, self.height as f32);
            let available = egui::vec2(ui.available_width(), ui.available_height().max(160.0));
            let scale = if fit {
                (available.x / natural.x)
                    .min(available.y / natural.y)
                    .max(0.01)
            } else {
                1.0
            };
            egui::ScrollArea::both()
                .id_salt(("vnc-screen", self.id))
                .drag_to_scroll(false)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let (rect, response) =
                        ui.allocate_exact_size(natural * scale, egui::Sense::click_and_drag());
                    for tile in &self.tiles {
                        let target = egui::Rect::from_min_size(
                            rect.min + egui::vec2(tile.x as f32, tile.y as f32) * scale,
                            egui::vec2(tile.width as f32, tile.height as f32) * scale,
                        );
                        ui.painter().image(
                            tile.texture.id(),
                            target,
                            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                    self.input(ui, &response, scale, view_only);
                });
        } else if self.connection.is_some() {
            let size = ui.available_size().max(egui::vec2(320.0, 220.0));
            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            crate::connecting_swarm::paint(ui, rect, false);
        } else if let Some(ssh) = &self.profile.ssh {
            ui.add_space(20.0);
            ui.label(crate::tr_format!(
                "msg.ae801f841ad1bd82",
                self.profile.host,
                self.profile.port,
                ssh.user,
                ssh.host,
                ssh.port
            ));
        } else {
            ui.add_space(20.0);
            ui.label(crate::tr_format!(
                "msg.2a10cb377eee60e3",
                self.profile.host,
                self.profile.port
            ));
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.clipboard.zeroize();
        self.password.zeroize();
    }
}

const TAB_LIMIT: usize = 32;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
struct Workspace {
    tabs: Vec<Profile>,
    selected: usize,
    fit: bool,
    view_only: bool,
}

impl Default for Workspace {
    fn default() -> Self {
        Self {
            tabs: Vec::new(),
            selected: 0,
            fit: true,
            view_only: false,
        }
    }
}

enum ManagerError {
    TabLimit,
    Save(String),
    Profiles(String),
    Workspace(String),
    Detailed(anyhow::Error),
}
impl ManagerError {
    fn display(&self) -> String {
        match self {
            Self::TabLimit => crate::tr_format!("msg.3b4f939ebf22c0aa", TAB_LIMIT = TAB_LIMIT),
            Self::Save(error) => crate::tr_format!("msg.bb60108f039bac6b", error = error),
            Self::Profiles(error) => crate::tr_format!("msg.897140b82cd2b26f", error = error),
            Self::Workspace(load_error) => {
                crate::tr_format!("msg.42e70b20420919dc", load_error = load_error)
            }
            Self::Detailed(error) => format!("{error:#}"),
        }
    }
}

pub struct Manager {
    pub visible: bool,
    show_connection_requested: bool,
    connection_form_open: Option<bool>,
    pub(crate) profiles: Vec<Profile>,
    draft: Profile,
    profile: usize,
    password: String,
    vault_password: bool,
    auto_requested_key: Option<(String, u64)>,
    credential_save: vault::CredentialSaveDraft,
    connect_saved_requested: bool,
    connect_saved_key: String,
    saved_waiting: bool,
    saved_epoch: u64,
    clients: Vec<Client>,
    selected: usize,
    next_id: u64,
    fit: bool,
    view_only: bool,
    outgoing: String,
    error: String,
    own_error: Option<(String, ManagerError)>,
    workspace_dirty: bool,
    workspace_snapshot: storage::JsonSnapshot,
}

impl Manager {
    const PASSWORD_INPUT_ID: &'static str = "vnc-draft-password";
    const WINDOW_TITLE: &'static str = "msg.41b9a116bf46f7c5";

    pub(crate) fn focus_window(ctx: &egui::Context) {
        crate::ui_dialogs::Window::new(Self::WINDOW_TITLE).focus_existing(ctx);
    }

    pub(crate) fn reload_external_profiles(&mut self) {
        if self.visible || self.connection_form_open == Some(true) {
            return;
        }
        if let Ok(profiles) = storage::load::<Vec<Profile>>("vnc-profiles.json") {
            self.profiles = profiles;
            self.profile = self.profile.min(self.profiles.len().saturating_sub(1));
        }
    }

    fn set_error_detail(&mut self, error: anyhow::Error) {
        let detail = ManagerError::Detailed(error);
        self.error = detail.display();
        self.own_error = Some((self.error.clone(), detail));
    }
    fn apply_view_only(&mut self, value: bool) {
        self.view_only = value;
        if value {
            for client in &mut self.clients {
                client.release();
            }
        }
    }
    
    
    
    
    pub fn new() -> Self {
        let mut own_error = None;
        let (profiles, mut error) = match storage::load::<Vec<Profile>>("vnc-profiles.json") {
            Ok(profiles) => (profiles, String::new()),
            Err(error) => {
                let kind = ManagerError::Profiles(format!("{error:#}"));
                let shown = kind.display();
                own_error = Some((shown.clone(), kind));
                (Vec::new(), shown)
            }
        };
        let (mut workspace_snapshot, loaded_workspace) =
            storage::JsonSnapshot::load::<Workspace>("vnc-workspace.json");
        let workspace = match loaded_workspace {
            Ok(workspace) => workspace,
            Err(load_error) => {
                let kind = ManagerError::Workspace(format!("{load_error:#}"));
                error = kind.display();
                own_error = Some((error.clone(), kind));
                Workspace::default()
            }
        };
        if workspace.tabs.len() > TAB_LIMIT
            || workspace
                .tabs
                .iter()
                .any(|profile| profile.validate().is_err())
        {
            workspace_snapshot.block();
            let kind = ManagerError::Workspace(crate::i18n::text("msg.ff608b8147525391").into());
            error = kind.display();
            own_error = Some((error.clone(), kind));
        }
        let mut clients = Vec::new();
        for (index, profile) in workspace.tabs.iter().take(TAB_LIMIT).enumerate() {
            if profile.validate().is_ok() {
                clients.push(Client::detached(index as u64 + 1, profile));
            }
        }
        let selected = workspace.selected.min(clients.len().saturating_sub(1));
        let next_id = clients.len() as u64 + 1;
        Self {
            visible: false,
            show_connection_requested: false,
            connection_form_open: None,
            profiles,
            draft: Profile::default(),
            profile: 0,
            password: String::new(),
            vault_password: false,
            auto_requested_key: None,
            credential_save: Default::default(),
            connect_saved_requested: false,
            saved_waiting: false,
            saved_epoch: 0,
            connect_saved_key: String::new(),
            clients,
            selected,
            next_id,
            fit: workspace.fit,
            view_only: workspace.view_only,
            outgoing: String::new(),
            error,
            own_error,
            workspace_dirty: false,
            workspace_snapshot,
        }
    }

    fn persist(&mut self) {
        self.persist_mode(false);
    }

    fn persist_mode(&mut self, reset: bool) {
        let workspace = Workspace {
            tabs: self
                .clients
                .iter()
                .take(TAB_LIMIT)
                .map(|client| client.profile.clone())
                .collect(),
            selected: self.selected,
            fit: self.fit,
            view_only: self.view_only,
        };
        let result = if reset {
            self.workspace_snapshot
                .replace_with_backup("vnc-workspace.json", &workspace)
                .map(|_| ())
        } else {
            self.workspace_snapshot
                .save("vnc-workspace.json", &workspace)
        };
        match result {
            Ok(()) => {
                self.workspace_dirty = false;
                if reset {
                    self.error.clear();
                    self.own_error = None;
                }
            }
            Err(error) => {
                self.workspace_dirty = true;
                let kind = ManagerError::Save(format!("{error:#}"));
                self.error = kind.display();
                self.own_error = Some((self.error.clone(), kind));
            }
        }
    }

    fn reload_merge_workspace(&mut self) {
        let result = (|| -> anyhow::Result<Self> {
            let mut fresh = Self::new();
            anyhow::ensure!(!fresh.workspace_snapshot.is_blocked(), fresh.error.clone());
            let mut disk_counts = std::collections::BTreeMap::<Vec<u8>, usize>::new();
            for client in &fresh.clients {
                *disk_counts
                    .entry(serde_json::to_vec(&client.profile)?)
                    .or_default() += 1;
            }
            let mut seen = std::collections::BTreeMap::<Vec<u8>, usize>::new();
            for client in &self.clients {
                let key = serde_json::to_vec(&client.profile)?;
                let ordinal = seen.entry(key.clone()).or_default();
                *ordinal += 1;
                if *ordinal > disk_counts.get(&key).copied().unwrap_or(0) {
                    anyhow::ensure!(
                        fresh.clients.len() < TAB_LIMIT,
                        ManagerError::TabLimit.display()
                    );
                    fresh
                        .clients
                        .push(Client::detached(fresh.next_id, &client.profile));
                    fresh.next_id += 1;
                }
            }
            fresh.visible = true;
            fresh.persist();
            Ok(fresh)
        })();
        match result {
            Ok(fresh) => *self = fresh,
            Err(error) => self.set_error_detail(error),
        }
    }

    pub fn flush(&mut self) {
        if self.workspace_dirty {
            self.persist();
        }
    }

    pub fn live_count(&self) -> usize {
        self.clients
            .iter()
            .filter(|c| c.connection.is_some())
            .count()
    }
    pub fn disconnect_all(&mut self) {
        for client in &mut self.clients {
            client.release();
        }
        self.clients.clear();
        self.selected = 0;
        self.persist();
    }

    pub(crate) fn collect_errors(&self, journal: &mut crate::connection_error_log::Journal) {
        use crate::connection_error_log::Protocol;
        for client in &self.clients {
            journal.observe(
                Protocol::Vnc,
                client.id,
                &client.name,
                &client.endpoint,
                &client.error,
            );
        }
        if !self.error.is_empty() && !self.draft.host.is_empty() {
            journal.observe(
                Protocol::Vnc,
                0,
                &self.draft.name,
                &format!("{}:{}", self.draft.host, self.draft.port),
                &self.error,
            );
        }
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        for client in &mut self.clients {
            client.poll(ctx);
        }
        if self.clients.iter().any(|client| client.ssh_dialog.active()) {
            self.visible = true;
        }
    }

    pub fn input_allowed(&self, id: u64) -> bool {
        !self.view_only && self.clients.iter().any(|c| c.id == id && c.connected)
    }

    pub fn release_playback(&mut self, id: u64) {
        if let Some(client) = self.clients.iter_mut().find(|c| c.id == id) {
            client.release();
        }
    }

    pub fn send_key(&mut self, id: u64, symbol: u32, down: bool) -> bool {
        if self.view_only {
            return false;
        }
        match self
            .clients
            .iter_mut()
            .find(|client| client.id == id && client.connected)
        {
            Some(client) => client.play_key(symbol, down),
            None => false,
        }
    }

    pub fn send_pointer(&mut self, id: u64, x: u16, y: u16, buttons: u8) -> bool {
        if self.view_only {
            return false;
        }
        match self
            .clients
            .iter_mut()
            .find(|client| client.id == id && client.connected)
        {
            Some(client) => client.play_pointer(x, y, buttons),
            None => false,
        }
    }

    pub fn send_text(&mut self, id: u64, text: &str) -> bool {
        if self.view_only {
            return false;
        }
        match self
            .clients
            .iter_mut()
            .find(|client| client.id == id && client.connected)
        {
            Some(client) => client.send_text(text),
            None => false,
        }
    }

    pub fn focused_client(&self) -> Option<u64> {
        self.clients
            .iter()
            .find(|client| client.focused && client.connected)
            .map(|client| client.id)
    }

    pub fn has_client(&self, id: u64) -> bool {
        self.clients.iter().any(|client| client.id == id)
    }

    pub fn drain_recording(&mut self, macros: &mut crate::macros::Manager) {
        let remote = macros.recording_remote();
        for client in &mut self.clients {
            if !remote {
                client.recorded.clear();
                continue;
            }
            if client.recording_full {
                client.recording_full = false;
                client.recorded.clear();
                macros.stop_recording(crate::i18n::text("msg.c5b626f3086a4f21"));
                continue;
            }
            for event in client.recorded.drain(..) {
                match event {
                    RemoteEvent::Key(symbol, down) => macros.record_key(symbol, down),
                    RemoteEvent::Pointer(x, y, buttons) => macros.record_pointer(x, y, buttons),
                }
            }
        }
    }

    fn credential_key(&self) -> String {
        credential_key(&self.draft)
    }

    fn save_profile_with_credentials(&mut self, vault: &mut vault::Manager) -> Result<()> {
        let previous = self.save_named_profile_with_previous()?;
        if let Some(old_profile) = previous {
            let old_key = lookup_vault_key(&old_profile, vault)
                .unwrap_or_else(|| credential_key(&old_profile));
            let new_key = self.credential_key();
            if old_key != new_key && self.password.is_empty() {
                let clone_source = self
                    .profiles
                    .iter()
                    .enumerate()
                    .any(|(i, p)| i != self.profile && matches_credential_key(p, &old_key));
                vault.offer_key_migration(
                    old_key,
                    new_key,
                    format!("VNC · {}", self.draft.name),
                    clone_source,
                );
            }
        }
        if !self.password.is_empty() {
            self.credential_save.request(
                vault,
                self.credential_key(),
                format!("VNC · {}", self.draft.name),
                vault::Credentials {
                    password: self.password.clone(),
                    passphrase: String::new(),
                    gateway_password: String::new(),
                },
            );
        }
        Ok(())
    }
    pub(crate) fn saved_launch_pending(&self) -> bool {
        self.connect_saved_requested
    }

    pub(crate) fn connect_saved(&mut self, vault: &mut vault::Manager) {
        self.saved_epoch = vault.cancellation_epoch();
        self.connect_saved_requested = true;
        self.connect_saved_key = self.credential_key();
        if vault.is_unlocked() {
            let request_key = lookup_vault_key(&self.draft, vault);
            self.saved_waiting = request_key.is_some();
            if let Some(key) = request_key {
                self.connect_saved_key = key.clone();
                self.auto_requested_key = Some((key.clone(), vault.unlock_epoch()));
                vault.request_key(key);
            }
        } else if vault.may_have_vault() && self.password.is_empty() {
            self.saved_waiting = vault.request_key(self.connect_saved_key.clone());
        } else {
            self.saved_waiting = false;
        }
    }
    pub fn fill_saved(&mut self, key: &str, credentials: &mut vault::Credentials) {
        let mut used = false;
        if self.visible && matches_credential_key(&self.draft, key) {
            self.saved_waiting = false;
            if self.password.is_empty() || self.vault_password {
                self.password.zeroize();
                self.password = credentials.password.clone();
                self.vault_password = true;
                self.credential_save.loaded();
                used = true;
            }
        }
        for client in &mut self.clients {
            if client.connection.is_some() || !matches_credential_key(&client.profile, key) {
                continue;
            }
            if !client.vault_password && !client.password.is_empty() {
                continue;
            }
            client.password.zeroize();
            client.password = Zeroizing::new(credentials.password.clone());
            client.vault_password = true;
            used = true;
        }
        if used {
            credentials.password.zeroize();
        }
    }

    pub fn clear_saved_credentials(&mut self) {
        self.auto_requested_key = None;
        if self.vault_password {
            self.password.zeroize();
            self.vault_password = false;
            self.credential_save.changed();
        }
        for client in &mut self.clients {
            client.auto_requested_key = None;
            if client.vault_password {
                client.password.zeroize();
                client.vault_password = false;
            }
        }
    }

    fn close_client(&mut self, index: usize) {
        if index >= self.clients.len() {
            return;
        }
        self.clients[index].release();
        self.clients.remove(index);
        if index < self.selected {
            self.selected -= 1;
        }
        self.selected = self.selected.min(self.clients.len().saturating_sub(1));
        self.outgoing.zeroize();
        self.persist();
    }

    pub fn show_connection_form(&mut self) {
        self.visible = true;
        self.show_connection_requested = true;
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        vault: &mut vault::Manager,
        sessions: &[crate::session::Session],
        agent_socket: Option<&std::path::Path>,
        record: bool,
    ) {
        if self.credential_save.accepted() {
            self.vault_password = true;
        }
        for client in &mut self.clients {
            client.recording = record;
        }
        if !self.visible {
            self.connect_saved_requested = false;
            self.saved_waiting = false;
            return;
        }
        let unlock_epoch = vault.unlock_epoch();
        if vault.available() {
            if self.password.is_empty() {
                if let Some(key) = lookup_vault_key(&self.draft, vault) {
                    let stamp = (key.clone(), unlock_epoch);
                    if self.auto_requested_key.as_ref() != Some(&stamp) {
                        self.auto_requested_key = Some(stamp);
                        vault.request_key(key);
                    }
                }
            }
            if let Some(client) = self.clients.get_mut(self.selected) {
                if client.connection.is_none() && client.password.is_empty() {
                    if let Some(key) = lookup_vault_key(&client.profile, vault) {
                        let stamp = (key.clone(), unlock_epoch);
                        if client.auto_requested_key.as_ref() != Some(&stamp) {
                            client.auto_requested_key = Some(stamp);
                            vault.request_key(key);
                        }
                    }
                }
            }
        }
        if self.saved_waiting && vault.available() {
            if let Some(key) = lookup_vault_key(&self.draft, vault) {
                if !vault.has_key(&self.connect_saved_key) && key != self.connect_saved_key {
                    self.connect_saved_key = key.clone();
                    self.auto_requested_key = Some((key.clone(), unlock_epoch));
                    vault.request_key(key);
                }
            } else {
                self.saved_waiting = false;
            }
        }
        if self.saved_waiting && self.saved_epoch != vault.cancellation_epoch() {
            self.saved_waiting = false;
            self.connect_saved_requested = false;
        }
        let mut open = true;
        if std::mem::take(&mut self.show_connection_requested) || self.connect_saved_requested {
            self.connection_form_open = Some(true);
        }
        let form_open = self.connection_form_open.unwrap_or(self.clients.is_empty());
        let window = crate::ui_dialogs::Window::new(Self::WINDOW_TITLE)
            .close_on_escape(false)
            .owner_modal(form_open && !self.workspace_snapshot.is_blocked())
            .open(&mut open)
            .resizable(true);
        let window = if self.workspace_snapshot.is_blocked() {
            window.default_size([640., 360.])
        } else if self.clients.is_empty() {
            window.default_width(760.)
        } else {
            window.default_size([1050., 760.])
        };
        window.show(ctx, |ui| {
            if self.workspace_snapshot.is_blocked() {
                for client in &mut self.clients {
                    client.release();
                }
                let error = self
                    .own_error
                    .as_ref()
                    .filter(|(original, _)| original == &self.error)
                    .map(|(_, kind)| kind.display())
                    .unwrap_or_else(|| self.error.clone());
                ui.add(egui::Label::new(error).wrap());
                let (reset, reload) = crate::ui_widgets::snapshot_recovery_actions(ui);
                if reset {
                    self.persist_mode(true);
                }
                if reload {
                    self.reload_merge_workspace();
                }
                return;
            }

            ui.small(crate::i18n::text("msg.74f44fc30e99f53a"));
            let form = egui::CollapsingHeader::new(crate::i18n::text("msg.fc60b579533a2230"))
                .id_salt("vnc-connection-form")
                .open(Some(form_open))
                .show(ui, |ui| {
                    egui::ComboBox::from_id_salt("vnc-profiles")
                        .selected_text(
                            self.profiles
                                .get(self.profile)
                                .map(|p| p.name.as_str())
                                .unwrap_or(crate::i18n::text("msg.95d68aebc932df2b")),
                        )
                        .show_ui(ui, |ui| {
                            for (index, profile) in self.profiles.iter().enumerate() {
                                if ui
                                    .selectable_label(index == self.profile, &profile.name)
                                    .clicked()
                                {
                                    self.profile = index;
                                    self.draft = profile.clone();
                                    self.password.zeroize();
                                    self.vault_password = false;
                                    self.auto_requested_key = None;
                                    self.credential_save.changed();
                                }
                            }
                        });
                    egui::Grid::new("vnc-draft").show(ui, |ui| {
                        crate::ui_widgets::field_label(
                            ui,
                            crate::i18n::text("msg.907efbd4ce48253b"),
                        );
                        ui.text_edit_singleline(&mut self.draft.group);
                        ui.end_row();
                        crate::ui_widgets::field_label(
                            ui,
                            crate::i18n::text("msg.1da7e9372e2f45a2"),
                        );
                        ui.text_edit_singleline(&mut self.draft.name);
                        ui.end_row();
                        crate::ui_widgets::field_label(
                            ui,
                            crate::i18n::text("msg.5a03382f1926059f"),
                        );
                        if ui.text_edit_singleline(&mut self.draft.host).changed() {
                            self.password.zeroize();
                            self.vault_password = false;
                            self.auto_requested_key = None;
                            self.credential_save.changed();
                        }
                        ui.end_row();
                        crate::ui_widgets::field_label(
                            ui,
                            crate::i18n::text("msg.90947197f86bfdea"),
                        );
                        if ui
                            .add(egui::DragValue::new(&mut self.draft.port).range(1..=65535))
                            .changed()
                        {
                            self.password.zeroize();
                            self.vault_password = false;
                            self.auto_requested_key = None;
                            self.credential_save.changed();
                        }
                        ui.end_row();
                        crate::ui_widgets::field_label(
                            ui,
                            crate::i18n::text("msg.2fe04a29706f6d9b"),
                        );
                        ui.horizontal(|ui| {
                            if ui.add(egui::TextEdit::singleline(&mut self.password)
                                .id(egui::Id::new(Self::PASSWORD_INPUT_ID))
                                .password(true)).changed() {
                                self.vault_password = false;
                                if self.password.is_empty() {
                                    let key = lookup_vault_key(&self.draft, vault)
                                        .unwrap_or_else(|| self.credential_key());
                                    self.auto_requested_key = Some((key, vault.unlock_epoch()));
                                }
                                self.credential_save.field_changed(vault::CredentialField::Password);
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
                                self.password.zeroize();
                                self.vault_password = false;
                                self.credential_save.changed();
                                let key = lookup_vault_key(&self.draft, vault)
                                    .unwrap_or_else(|| self.credential_key());
                                self.auto_requested_key = Some((key.clone(), vault.unlock_epoch()));
                                vault.request_key(key);
                            }
                        });
                        ui.end_row();
                        crate::ui_widgets::field_label(
                            ui,
                            crate::i18n::text("msg.2a5c42af7c00743b"),
                        );
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut self.draft.username)
                                    .hint_text(crate::i18n::text("msg.734e3785d3c27965")),
                            )
                            .changed()
                        {
                            self.password.zeroize();
                            self.vault_password = false;
                            self.auto_requested_key = None;
                            self.credential_save.changed();
                        }
                        ui.end_row();
                        crate::ui_widgets::field_label(
                            ui,
                            crate::i18n::text("msg.2dc15cfdf25f3ad1"),
                        );
                        egui::ComboBox::from_id_salt("vnc-tls-policy")
                            .selected_text(tls_label(self.draft.tls))
                            .show_ui(ui, |ui| {
                                for policy in [
                                    crate::rfb::TlsPolicy::Auto,
                                    crate::rfb::TlsPolicy::Required,
                                    crate::rfb::TlsPolicy::Disabled,
                                ] {
                                    ui.selectable_value(
                                        &mut self.draft.tls,
                                        policy,
                                        tls_label(policy),
                                    );
                                }
                            });
                        ui.end_row();
                    });
                    match self.draft.tls {
                        crate::rfb::TlsPolicy::Auto => {
                            ui.small(crate::i18n::text("msg.3f4ab798b09de7ad"))
                        }
                        crate::rfb::TlsPolicy::Required => {
                            ui.small(crate::i18n::text("msg.9e13125e35665b14"))
                        }
                        crate::rfb::TlsPolicy::Disabled => {
                            ui.small(crate::i18n::text("msg.761d99a7d1502635"))
                        }
                    };
                    ui.checkbox(
                        &mut self.draft.shared,
                        crate::i18n::text("msg.c1de21a66ba3f3bc"),
                    );
                    let mut jpeg = self.draft.jpeg_quality.is_some();
                    if ui
                        .checkbox(&mut jpeg, crate::i18n::text("msg.d564ab8a8eadb74c"))
                        .changed()
                    {
                        self.draft.jpeg_quality = jpeg.then_some(8);
                    }
                    if let Some(quality) = &mut self.draft.jpeg_quality {
                        *quality = (*quality).min(9);
                        ui.add(
                            egui::Slider::new(quality, 0..=9)
                                .text(crate::i18n::text("msg.9a5afc70ca6b6ddd")),
                        );
                        ui.small(crate::i18n::text("msg.6a7ece732adc9a95"));
                    }
                    let previous_route = self.credential_key();
                    let mut use_ssh = self.draft.ssh.is_some();
                    if ui
                        .add_enabled(
                            !sessions.is_empty() || use_ssh,
                            egui::Checkbox::new(
                                &mut use_ssh,
                                crate::i18n::text("msg.2a3bd2b67c383c1f"),
                            ),
                        )
                        .changed()
                    {
                        self.draft.ssh = if use_ssh {
                            sessions.first().cloned()
                        } else {
                            None
                        };
                    }
                    if self.draft.ssh.is_some() {
                        let label = self
                            .draft
                            .ssh
                            .as_ref()
                            .map(|profile| profile.name.clone())
                            .unwrap_or_default();
                        egui::ComboBox::from_id_salt("vnc-ssh-profile")
                            .selected_text(label)
                            .show_ui(ui, |ui| {
                                for profile in sessions {
                                    if ui
                                        .selectable_label(
                                            false,
                                            format!(
                                                "{} · {}@{}:{}",
                                                profile.name,
                                                profile.user,
                                                profile.host,
                                                profile.port
                                            ),
                                        )
                                        .clicked()
                                    {
                                        self.draft.ssh = Some(profile.clone());
                                    }
                                }
                            });
                        if let Some(profile) = &self.draft.ssh {
                            ui.small(crate::tr_format!(
                                "msg.969856b9a9985123",
                                profile.user,
                                profile.host,
                                profile.port
                            ));
                        }
                        ui.small(crate::i18n::text("msg.222acb8c2b3b9065"));
                    } else {
                        ui.small(crate::i18n::text("msg.b541fac8fe1df1eb"));
                    }
                    if previous_route != self.credential_key() {
                        self.password.zeroize();
                        self.vault_password = false;
                        self.auto_requested_key = None;
                        self.credential_save.changed();
                    }
                    ui.horizontal(|ui| {
                        if ui
                            .button(if vault.available() {
                                crate::i18n::text("msg.934b698801e8fbf8")
                            } else {
                                crate::i18n::text("msg.aaa9d0a5d2e177ee")
                            })
                            .clicked()
                        {
                            self.password.zeroize();
                            self.vault_password = false;
                            self.credential_save.changed();
                            let key = lookup_vault_key(&self.draft, vault)
                                .unwrap_or_else(|| self.credential_key());
                            self.auto_requested_key = Some((key.clone(), vault.unlock_epoch()));
                            vault.request_key(key);
                        }
                        if crate::ui_widgets::save_button(
                            ui,
                            crate::i18n::text("msg.b3c1c7e12a3d5c6c"),
                            self.credential_save.can_save_password(&self.password),
                        ) {
                            self.credential_save.request(
                                vault,
                                self.credential_key(),
                                format!(
                                    "VNC · {} · {}:{}",
                                    self.draft.name, self.draft.host, self.draft.port
                                ),
                                vault::Credentials {
                                    password: self.password.clone(),
                                    passphrase: String::new(),
                                    gateway_password: String::new(),
                                },
                            );
                        }
                    });
                    crate::ui_widgets::right_actions(ui, |ui| {
                        if crate::ui_widgets::profile_save_button(
                            ui,
                            self.profiles.iter().any(|p| p.name == self.draft.name && p.group == self.draft.group),
                            crate::i18n::text("msg.1e62f28f434d7625"),
                            self.draft.validate().is_ok(),
                        ) {
                            if let Err(error) = self.save_profile_with_credentials(vault) {
                                self.set_error_detail(error);
                            }
                        }

                        if self.connect_saved_requested
                            && !matches_credential_key(&self.draft, &self.connect_saved_key)
                        {
                            self.connect_saved_requested = false;
                            self.saved_waiting = false;
                        }
                        if crate::ui_widgets::primary_enabled(
                            ui,
                            crate::i18n::text("msg.36b4c0b07f08c596"),
                            self.draft.validate().is_ok() && self.clients.len() < TAB_LIMIT,
                        )
                        .clicked()
                            || (self.connect_saved_requested && !self.saved_waiting)
                        {
                            self.connect_saved_requested = false;
                            if let Err(error) = self.save_profile_with_credentials(vault) {
                                self.set_error_detail(error);
                            } else if self.clients.len() >= TAB_LIMIT {
                                let kind = ManagerError::TabLimit;
                                self.error = kind.display();
                                self.own_error = Some((self.error.clone(), kind));
                            } else {
                                if let Some(client) = self.clients.get_mut(self.selected) {
                                    client.release();
                                }
                                self.connection_form_open = Some(false);
                                ui.ctx().request_repaint();
                                self.clients.push(Client::new(
                                    self.next_id,
                                    &self.draft,
                                    Zeroizing::new(std::mem::take(&mut self.password)),
                                    agent_socket,
                                ));
                                self.vault_password = false;
                                self.credential_save.changed();
                                self.next_id += 1;
                                self.selected = self.clients.len() - 1;
                                self.outgoing.zeroize();
                                self.persist();
                            }
                        }
                    });
                });
            if form.header_response.clicked() {
                self.connection_form_open = Some(!form_open);
                ui.ctx().request_repaint();
            }
            let mut view_changed = false;
            ui.horizontal_wrapped(|ui| {
                view_changed |= ui
                    .checkbox(&mut self.fit, crate::i18n::text("msg.078683788cb3eafb"))
                    .changed();
                if ui
                    .checkbox(
                        &mut self.view_only,
                        crate::i18n::text("msg.65329f77aad11ffc"),
                    )
                    .changed()
                {
                    view_changed = true;
                    self.apply_view_only(self.view_only);
                }
            });
            if view_changed {
                self.persist();
            }
            let mut select = None;
            let mut close = None;
            ui.horizontal_wrapped(|ui| {
                for (index, client) in self.clients.iter().enumerate() {
                    if ui
                        .selectable_label(index == self.selected, &client.name)
                        .clicked()
                    {
                        select = Some(index);
                    }
                    if crate::ui_widgets::icon_button(
                        ui,
                        crate::ui_widgets::Icon::Close,
                        crate::i18n::text("msg.adeace01fc3b5269"),
                        false,
                        true,
                    )
                    .clicked()
                    {
                        close = Some(index);
                    }
                }
            });
            if let Some(index) = select {
                if index != self.selected {
                    if let Some(client) = self.clients.get_mut(self.selected) {
                        client.release();
                    }
                    self.selected = index;
                    self.outgoing.zeroize();
                    self.persist();
                }
            }
            if let Some(index) = close {
                self.close_client(index);
            }
            if let Some(client) = self.clients.get_mut(self.selected) {
                client.show(
                    ui,
                    vault,
                    self.fit,
                    self.view_only,
                    &mut self.outgoing,
                    agent_socket,
                );
            } else {
                ui.add_space(40.0);
                ui.heading(crate::i18n::text("msg.4a5e78fd31df66b5"));
                ui.label(crate::i18n::text("msg.a31988392206a1d5"));
            }
            let shown_error = self
                .own_error
                .as_ref()
                .filter(|(original, _)| original == &self.error)
                .map(|(_, kind)| kind.display())
                .unwrap_or_else(|| self.error.clone());
            crate::ui_widgets::error_notification(
                ui,
                &crate::connection_errors::describe("VNC", &shown_error),
            );
        });
        if !open {
            self.password.zeroize();
            self.vault_password = false;
            self.auto_requested_key = None;
            self.outgoing.zeroize();
            for client in &mut self.clients {
                client.release();
                client.ssh_dialog.clear();
                client.certificate = None;
            }
        } else {
            for client in &mut self.clients {
                if !client.ssh_dialog.active() {
                    continue;
                }
                let mut auth_open = true;
                crate::ui_dialogs::Window::new_display(crate::tr_format!(
                    "msg.f899a5e73529601a",
                    client.name
                ))
                .id(egui::Id::new(("vnc-ssh-dialog", client.id)))
                .open(&mut auth_open)
                .collapsible(false)
                .modal(true)
                .default_width(540.0)
                .show(ctx, |ui| {
                    if let Some(status) = client.ssh_dialog.show(ui) {
                        client.status = VncStatus::Phrase(status);
                    }
                });
                if !auth_open {
                    client.disconnect("msg.f0ab4f33b9a78fb2");
                }
            }
            for client in &mut self.clients {
                client.certificate_window(ctx);
            }
        }
        self.visible = open;
    }
}

impl Drop for Manager {
    fn drop(&mut self) {
        self.password.zeroize();
        self.outgoing.zeroize();
    }
}

fn tls_label(policy: crate::rfb::TlsPolicy) -> &'static str {
    match policy {
        crate::rfb::TlsPolicy::Auto => crate::i18n::text("msg.c373f3ae16b78440"),
        crate::rfb::TlsPolicy::Required => crate::i18n::text("msg.0f04becb5b893feb"),
        crate::rfb::TlsPolicy::Disabled => crate::i18n::text("msg.938502f01393e42b"),
    }
}

fn special_key(key: egui::Key) -> Option<u32> {
    Some(match key {
        egui::Key::Backspace => 0xff08,
        egui::Key::Tab => 0xff09,
        egui::Key::Enter => 0xff0d,
        egui::Key::Escape => 0xff1b,
        egui::Key::Delete => 0xffff,
        egui::Key::Insert => 0xff63,
        egui::Key::Home => 0xff50,
        egui::Key::End => 0xff57,
        egui::Key::PageUp => 0xff55,
        egui::Key::PageDown => 0xff56,
        egui::Key::ArrowLeft => 0xff51,
        egui::Key::ArrowUp => 0xff52,
        egui::Key::ArrowRight => 0xff53,
        egui::Key::ArrowDown => 0xff54,
        _ => {
            let name = format!("{key:?}");
            let number = name.strip_prefix('F')?.parse::<u32>().ok()?;
            if !(1..=35).contains(&number) {
                return None;
            }
            0xffbd + number
        }
    })
}

fn ascii_key(key: egui::Key, shift: bool) -> Option<u32> {
    let name = format!("{key:?}");
    if name.len() == 1 && name.as_bytes()[0].is_ascii_alphabetic() {
        let c = name.as_bytes()[0];
        return Some(if shift {
            c.to_ascii_uppercase()
        } else {
            c.to_ascii_lowercase()
        } as u32);
    }
    if let Some(number) = name.strip_prefix("Num") {
        if number.len() == 1 {
            return Some(number.as_bytes()[0] as u32);
        }
    }
    Some(match name.as_str() {
        "Space" => b' ',
        "Minus" => b'-',
        "Plus" => b'+',
        "Equals" => b'=',
        "Comma" => b',',
        "Period" => b'.',
        "Slash" => b'/',
        "Backslash" => b'\\',
        "Semicolon" => b';',
        "Quote" => b'\'',
        "Backtick" => b'`',
        "OpenBracket" => b'[',
        "CloseBracket" => b']',
        _ => return None,
    } as u32)
}



crate::saved_profile_manager!(
    Manager,
    Profile,
    crate::saved_connections::Kind::Vnc,
    "vnc-profiles.json",
    |p: &Profile| format!("{}:{}", p.host, p.port),
    |m: &mut Manager, p: Profile, index: usize| {
        m.profile = index;
        m.draft = p;
        m.password.zeroize();
        m.vault_password = false;
        m.auto_requested_key = None;
        m.credential_save.changed();
    }
);


