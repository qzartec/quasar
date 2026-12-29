use crate::{
    rfb::{Connection, Event},
    storage, vault,
};
use anyhow::{ensure, Result};
use eframe::egui::{self, Color32, TextureHandle, TextureOptions};
use quasar_base::{
    connection_errors::FailureCategory,
    remote_surface::{RgbaRegion, Surface},
    resilient_session::{ReconnectDecision, ResilientSessionEngine},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

const VNC_RECONNECT_TITLE: &str = "msg.92610a0ea44000af";
const VNC_RECONNECT_CONNECTING: &str = "msg.e2449ea8e46ec3c3";
const VNC_RECONNECT_NOW_BTN: &str = "msg.460b59b99f031449";
const VNC_RECONNECT_CANCEL_BTN: &str = "msg.8fbe9b75cbdfbfa6";
const VNC_RECONNECT_EXIT_FS_BTN: &str = "msg.303d7a0f748f8799";
const VNC_DISCONNECTED_TITLE: &str = "msg.300f1430988eb3d6";
const VNC_RECONNECT_RETRY_BTN: &str = "msg.f5f84b959a73999f";

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Profile {
    pub(crate) name: String,
    pub(crate) group: String,
    #[serde(default)]
    pub(crate) environment: String,
    pub(crate) host: String,
    pub(crate) port: u16,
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
            environment: String::new(),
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum VncPasteMode {
    ClipboardAndCtrlV,
    TypeAsKeystrokes,
}

impl VncPasteMode {
    pub(crate) const ALL: [Self; 2] = [Self::ClipboardAndCtrlV, Self::TypeAsKeystrokes];

    pub(crate) fn from_clipboard_sync(sync: bool) -> Self {
        if sync {
            Self::ClipboardAndCtrlV
        } else {
            Self::TypeAsKeystrokes
        }
    }

    pub(crate) fn is_clipboard_sync(self) -> bool {
        matches!(self, Self::ClipboardAndCtrlV)
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::ClipboardAndCtrlV => crate::i18n::text("msg.06e6c0dc71149a4f"),
            Self::TypeAsKeystrokes => crate::i18n::text("msg.6d8ab40f1c5c4e2f"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ClipboardReadOutcome {
    Text(String),
    EmptyOrNonText,
    Error,
}

struct PendingClipboardType {
    request_id: u64,
    client_id: u64,
    viewport_id: egui::ViewportId,
    fullscreen: bool,
    started_at: std::time::Instant,
    rx: std::sync::mpsc::Receiver<ClipboardReadOutcome>,
}

struct Client {
    id: u64,
    profile: Profile,
    name: String,
    endpoint: String,
    connection: Option<Connection>,
    connected: bool,
    password: Zeroizing<String>,
    session_password: Zeroizing<String>,
    agent_socket: Option<std::path::PathBuf>,
    resilient: ResilientSessionEngine,
    last_disconnect_category: Option<FailureCategory>,
    last_disconnect_reason: String,
    vault_password: bool,
    auto_requested_key: Option<(String, u64)>,
    surface: Surface,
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
    clipboard_revision: u64,
    clipboard_copied_revision: u64,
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
    paused: bool,
    live_jpeg_quality: Option<u8>,
    pending_lifecycle_logs: Vec<String>,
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
        let seed = id
            .wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ 0x564E_4300_0000_0001u64;
        Self {
            id,
            profile: profile.clone(),
            name: profile.name.clone(),
            endpoint: format!("{}:{}", profile.host, profile.port),
            connection: None,
            connected: false,
            password: Zeroizing::new(String::new()),
            session_password: Zeroizing::new(String::new()),
            agent_socket: None,
            resilient: ResilientSessionEngine::with_defaults(seed),
            last_disconnect_category: None,
            last_disconnect_reason: String::new(),
            vault_password: false,
            auto_requested_key: None,
            surface: Surface::new(format!("vnc-screen-{id}")),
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
            clipboard_revision: 0,
            clipboard_copied_revision: 0,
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
            paused: false,
            live_jpeg_quality: profile.jpeg_quality,
            pending_lifecycle_logs: Vec::new(),
            ssh_gateway: profile
                .ssh
                .as_ref()
                .map(|profile| format!("{}@{}:{}", profile.user, profile.host, profile.port)),
        }
    }

    fn is_reconnecting(&self) -> bool {
        self.resilient.is_recovering()
            || (self.connection.is_some()
                && !self.connected
                && self.resilient.offline_attempts() > 0)
    }

    fn start(&mut self, agent_socket: Option<&std::path::Path>) {
        if !crate::enterprise_policy::current().allow_vnc {
            let msg = crate::i18n::text("msg.596ebff47c93b467").to_owned();
            self.error = msg.clone();
            self.error_detail = Some((msg.clone(), std::sync::Arc::new(anyhow::anyhow!(msg))));
            return;
        }
        if let Err(error) = self.profile.validate() {
            self.error = error.to_string();
            self.error_detail = Some((self.error.clone(), std::sync::Arc::new(error)));
            return;
        }
        self.resilient.reset_manual();
        self.last_disconnect_category = None;
        self.last_disconnect_reason.clear();
        self.agent_socket = agent_socket.map(std::path::Path::to_owned);
        if !self.password.is_empty() {
            self.session_password = std::mem::take(&mut self.password);
        } else {
            self.password.zeroize();
        }
        self.vault_password = false;
        self.auto_requested_key = None;
        self.surface = Surface::new(format!("vnc-screen-{}", self.id));
        self.launch_connection(false);
    }

    fn launch_connection(&mut self, is_reconnect: bool) {
        self.release();
        self.ssh_dialog.clear();
        self.certificate = None;
        if !is_reconnect {
            self.cursor = None;
        }
        self.held.clear();
        self.pending_key_releases.clear();
        self.pending_pointer_release = None;
        self.pointer = None;
        self.connected = false;
        self.paused = false;
        self.live_jpeg_quality = self.profile.jpeg_quality;
        self.ssh_gateway = self
            .profile
            .ssh
            .as_ref()
            .map(|profile| format!("{}@{}:{}", profile.user, profile.host, profile.port));
        let transport = if self.ssh_gateway.is_some() {
            "SSH tunnel"
        } else {
            "RFB/VeNCrypt"
        };
        if is_reconnect {
            self.pending_lifecycle_logs.push(format!(
                "Reconnecting VNC to {} ({transport}, attempt {}/{})",
                self.endpoint,
                self.resilient.offline_attempts().max(1),
                self.resilient.config().max_offline_attempts
            ));
        } else {
            self.pending_lifecycle_logs.push(format!(
                "Connecting VNC to {} ({transport})",
                self.endpoint
            ));
        }
        self.error.clear();
        self.error_fatal = false;
        self.error_phrase = None;
        self.error_detail = None;
        self.status = VncStatus::Connecting(self.profile.host.clone(), self.profile.port);
        self.connection = Some(Connection::start(
            crate::rfb::Options {
                host: self.profile.host.clone(),
                port: self.profile.port,
                username: self.profile.username.clone(),
                shared: self.profile.shared,
                jpeg_quality: self.profile.jpeg_quality,
                tls: self.profile.tls,
                ssh: self.profile.ssh.clone(),
                agent_socket: self.agent_socket.clone(),
            },
            self.session_password.clone(),
        ));
    }

    fn retry_reconnect_now(&mut self) {
        if !crate::enterprise_policy::current().allow_vnc {
            return;
        }
        if self.profile.validate().is_err() {
            return;
        }
        self.connection = None;
        self.connected = false;
        if !self.resilient.is_recovering() {
            self.resilient.reset_manual();
        }
        self.launch_connection(true);
    }

    fn disconnect(&mut self, status: &'static str) {
        self.release();
        self.resilient.on_closed_by_user();
        self.last_disconnect_category = None;
        self.last_disconnect_reason.clear();
        self.ssh_dialog.clear();
        self.certificate = None;
        self.connection = None;
        self.connected = false;
        self.paused = false;
        self.surface = Surface::new(format!("vnc-screen-{}", self.id));
        self.cursor = None;
        self.held.clear();
        self.pending_key_releases.clear();
        self.pending_pointer_release = None;
        self.pointer = None;
        self.password.zeroize();
        self.session_password.zeroize();
        self.vault_password = false;
        self.clipboard.zeroize();
        self.status = VncStatus::Phrase(status);
    }

    fn apply_cursor(
        &mut self,
        ctx: &egui::Context,
        width: u16,
        height: u16,
        x: u16,
        y: u16,
        rgba: &[u8],
    ) {
        if width == 0 || height == 0 {
            self.cursor = None;
            return;
        }
        if width as usize > ctx.input(|i| i.max_texture_side)
            || height as usize > ctx.input(|i| i.max_texture_side)
        {
            const CURSOR_LIMIT_ERROR: &str = "msg.40ea58aa24c47807";
            if !self.error_fatal {
                self.error = crate::i18n::text(CURSOR_LIMIT_ERROR).into();
                self.error_phrase = Some((CURSOR_LIMIT_ERROR, self.error.clone()));
                self.error_detail = None;
            }
            self.cursor = None;
            return;
        }
        let image =
            egui::ColorImage::from_rgba_unmultiplied([width as usize, height as usize], rgba);
        if let Some(cursor) = &mut self.cursor {
            cursor.texture.set(image, TextureOptions::LINEAR);
            cursor.size = egui::vec2(width as f32, height as f32);
            cursor.hotspot = egui::vec2(x as f32, y as f32);
        } else {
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

    fn poll(&mut self, ctx: &egui::Context) {
        let mut had_activity = false;
        if self.connected {
            self.resilient.check_stable_uptime(Instant::now());
        }
        if let Some(connection) = &self.connection {
            while let Ok(request) = connection.certificates.try_recv() {
                self.certificate = Some(request);
                had_activity = true;
            }
        }
        let events: Vec<_> = self
            .connection
            .as_ref()
            .map(|c| c.events.try_iter().take(64).collect())
            .unwrap_or_default();
        if !events.is_empty() {
            had_activity = true;
        }
        let mut newest: Option<(u16, u16, Vec<u8>)> = None;
        let mut newest_cursor: Option<(u16, u16, u16, u16, Vec<u8>)> = None;
        let mut saw_channel_frame = false;
        let mut saw_channel_cursor = false;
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
                    self.resilient.record_authenticated(Instant::now());
                    self.last_disconnect_category = None;
                    self.last_disconnect_reason.clear();
                    self.error.clear();
                    self.error_fatal = false;
                    self.error_phrase = None;
                    self.error_detail = None;
                    self.width = width;
                    self.height = height;
                    self.pending_lifecycle_logs.push(format!(
                        "Connected VNC ({width}x{height}, encrypted={encrypted})"
                    ));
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
                    saw_channel_cursor = true;
                    newest_cursor = Some((width, height, x, y, rgba));
                }
                Event::Clipboard(text) => {
                    self.clipboard.zeroize();
                    self.clipboard = text;
                    if !self.clipboard.is_empty() {
                        self.clipboard_revision = self.clipboard_revision.wrapping_add(1);
                    }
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
                    if !nonfatal {
                        if let Some((_, err)) = &detail {
                            self.last_disconnect_category = Some(crate::rfb::classify_error(err));
                        }
                        self.last_disconnect_reason = error.clone();
                    }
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
                    let was_connected = self.connected;
                    self.pending_error_detail = None;
                    self.ssh_dialog.clear();
                    self.certificate = None;
                    self.connection = None;
                    self.connected = false;
                    self.paused = false;
                    if was_connected {
                        self.pending_lifecycle_logs.push("Disconnected VNC".into());
                    }
                    self.held.clear();
                    self.pending_key_releases.clear();
                    self.pending_pointer_release = None;
                    self.pointer = None;
                    let category = self
                        .last_disconnect_category
                        .take()
                        .unwrap_or(FailureCategory::TransientNetwork);
                    let decision = self.resilient.on_failure(
                        Instant::now(),
                        category,
                        "VNC_DISCONNECT",
                        "VNC auto-reconnect",
                    );
                    match decision {
                        ReconnectDecision::RetryAfter {
                            attempt,
                            max_attempts,
                            delay,
                            ..
                        } => {
                            self.error.clear();
                            self.error_fatal = false;
                            self.error_phrase = None;
                            self.error_detail = None;
                            self.status = VncStatus::External(format!(
                                "{VNC_RECONNECT_TITLE} ({attempt}/{max_attempts})"
                            ));
                            ctx.request_repaint_after(delay.min(Duration::from_millis(250)));
                        }
                        ReconnectDecision::StopFatal { .. }
                        | ReconnectDecision::Exhausted { .. }
                        | ReconnectDecision::AwaitVaultOrAuth => {
                            if self.error.is_empty() && !self.last_disconnect_reason.is_empty() {
                                self.error = self.last_disconnect_reason.clone();
                                self.error_fatal = true;
                            }
                            self.status = VncStatus::Phrase("msg.f60fc92b2f4245b3");
                        }
                    }
                }
            }
        }
        let mut dirty_region = None;
        if let Some(connection) = &self.connection {
            if let Some((width, height, rgba)) = connection.take_latest_frame(saw_channel_frame) {
                had_activity = true;
                self.width = width;
                self.height = height;
                if let Some((_, _, old)) = newest.replace((width, height, rgba)) {
                    connection.recycle_frame(old);
                }
            }
            if newest.is_some() {
                dirty_region = connection.take_dirty_region();
            }
            if let Some(cursor_update) = connection.take_latest_cursor(saw_channel_cursor) {
                had_activity = true;
                newest_cursor = Some(cursor_update);
            }
        }
        if let Some((width, height, x, y, rgba)) = newest_cursor {
            self.apply_cursor(ctx, width, height, x, y, &rgba);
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
            had_activity = true;
            if let Err(error) = self.update_frame(ctx, width, height, &pixels, dirty_region) {
                self.error = error.to_string();
                self.error_fatal = true;
                self.error_phrase = None;
                self.error_detail = Some((self.error.clone(), std::sync::Arc::new(error)));
                self.connection = None;
                self.connected = false;
                self.resilient.on_closed_by_user();
                self.surface = Surface::new(format!("vnc-screen-{}", self.id));
            } else if let Some(connection) = &self.connection {
                connection.recycle_frame(pixels);
            }
        }
        if self.connection.is_none() && self.resilient.is_recovering() {
            let now = Instant::now();
            if self.resilient.is_attempt_due(now) {
                self.launch_connection(true);
                had_activity = true;
            } else if let Some(remaining) = self.resilient.time_until_next_attempt(now) {
                ctx.request_repaint_after(remaining.min(Duration::from_millis(250)));
            }
        }
        if had_activity {
            ctx.request_repaint();
        }
    }

    fn update_frame(
        &mut self,
        ctx: &egui::Context,
        width: u16,
        height: u16,
        pixels: &[u8],
        dirty: Option<RgbaRegion>,
    ) -> Result<()> {
        let full = RgbaRegion {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        if self.surface.width != width || self.surface.height != height {
            return self.surface.update_rgba_region(ctx, (width, height), full, pixels);
        }
        let region = match dirty {
            Some(reg)
                if reg.left < reg.right
                    && reg.top < reg.bottom
                    && reg.right <= width
                    && reg.bottom <= height =>
            {
                reg
            }
            _ => full,
        };
        if region.left == 0 && region.right == width {
            let row_bytes = usize::from(width) * 4;
            let start = usize::from(region.top) * row_bytes;
            let end = usize::from(region.bottom) * row_bytes;
            if end <= pixels.len() {
                return self.surface.update_rgba_region(
                    ctx,
                    (width, height),
                    region,
                    &pixels[start..end],
                );
            }
            return self.surface.update_rgba_region(ctx, (width, height), full, pixels);
        }
        let sub_w = usize::from(region.right - region.left);
        let sub_h = usize::from(region.bottom - region.top);
        let mut patch = Vec::new();
        patch.try_reserve_exact(sub_w * sub_h * 4)?;
        let stride = usize::from(width) * 4;
        let x_off = usize::from(region.left) * 4;
        let copy_len = sub_w * 4;
        for row in usize::from(region.top)..usize::from(region.bottom) {
            let start = row * stride + x_off;
            patch.extend_from_slice(&pixels[start..start + copy_len]);
        }
        self.surface
            .update_rgba_region(ctx, (width, height), region, &patch)
    }

    fn sync_paused(&mut self, paused: bool) {
        if !self.connected || self.paused == paused {
            return;
        }
        if let Some(connection) = &self.connection {
            if connection.set_paused(paused).is_ok() {
                self.paused = paused;
            }
        }
    }

    fn set_live_jpeg_quality(&mut self, quality: Option<u8>) -> bool {
        let normalized = quality.map(|q| q.min(9));
        if self.live_jpeg_quality == normalized {
            return true;
        }
        self.live_jpeg_quality = normalized;
        self.profile.jpeg_quality = normalized;
        if self.connected {
            self.send(|connection| connection.set_jpeg_quality(normalized))
        } else {
            true
        }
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

    fn has_unread_remote_clipboard(&self) -> bool {
        !self.clipboard.is_empty() && self.clipboard_revision != self.clipboard_copied_revision
    }

    fn mark_remote_clipboard_copied(&mut self) {
        self.clipboard_copied_revision = self.clipboard_revision;
    }

    fn paste_text(&mut self, text: &str, clipboard_sync: bool) {
        if text.is_empty() {
            return;
        }
        if clipboard_sync {
            if self.send(|connection| connection.clipboard(text)) {
                self.shortcut(&[0xffe3, u32::from('v')]);
            }
        } else {
            self.type_text(text);
        }
    }

    fn input(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        scale: f32,
        view_only: bool,
        clipboard_sync: bool,
        captures_pointer: bool,
    ) {
        if captures_pointer {
            self.release();
            return;
        }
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
                    let scroll = ctx.input(|i| i.smooth_scroll_delta);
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
                egui::Event::Text(text) => self.type_text(&text),
                egui::Event::Paste(text) => self.paste_text(&text, clipboard_sync),
                egui::Event::Key {
                    key,
                    pressed,
                    modifiers,
                    ..
                } => {
                    if modifiers.ctrl && modifiers.alt && key == egui::Key::Escape {
                        continue;
                    }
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
        .id(egui::Id::unique(("vnc-certificate", self.id)))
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
                crate::ui_widgets::copyable_monospace(ui, previous);
            }
            ui.label(crate::i18n::text("msg.0ed41b980db89ecd"));
            crate::ui_widgets::copyable_monospace(ui, &request.fingerprint);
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
        clipboard_sync: bool,
        is_prod: bool,
        outgoing: &mut String,
        agent_socket: Option<&std::path::Path>,
    ) -> bool {
        let mut request_clipboard_type = false;
        ui.label(self.status.display());
        ui.horizontal_wrapped(|ui| {
            crate::ui_widgets::copyable_monospace(ui, &self.endpoint);
            ui.small(format!("· {}×{}", self.width, self.height));
        });
        if self.bell_count > 0 {
            ui.small(crate::tr_format!("msg.228db1916caa3423", self.bell_count));
        }
        if self.connection.is_none() && !self.is_reconnecting() {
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
                if crate::ui_widgets::secret_text_edit_enabled(
                    ui,
                    true,
                    egui::Id::unique(("vnc-client-password", self.id)),
                    None,
                    &mut *self.password,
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
                self.connection.is_some() || self.is_reconnecting(),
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
            let copy_remote_btn = ui.add_enabled(
                !self.clipboard.is_empty(),
                egui::Button::new(crate::i18n::text("msg.f54278b820c015b4"))
                    .selected(self.has_unread_remote_clipboard()),
            );
            if copy_remote_btn.clicked() {
                crate::ui_widgets::copy_text_with_toast(ui.ctx(), self.clipboard.clone());
                self.mark_remote_clipboard_copied();
            }
            if ui
                .add_enabled(
                    self.connected && !view_only,
                    egui::Button::new(crate::i18n::text("msg.4c83b98a2edac0f9")),
                )
                .clicked()
            {
                if !outgoing.is_empty() {
                    self.type_text(outgoing);
                    outgoing.zeroize();
                } else {
                    request_clipboard_type = true;
                }
            }
            if self.connected {
                let mut jpeg = self.live_jpeg_quality.is_some();
                if ui
                    .checkbox(&mut jpeg, crate::i18n::text("msg.d564ab8a8eadb74c"))
                    .changed()
                {
                    let next = jpeg.then_some(self.live_jpeg_quality.unwrap_or(8));
                    self.set_live_jpeg_quality(next);
                }
                if let Some(mut quality) = self.live_jpeg_quality {
                    crate::ui_widgets::field_label(ui, crate::i18n::text("msg.9a5afc70ca6b6ddd"));
                    let slider = ui.add(egui::Slider::new(&mut quality, 0..=9));
                    if slider.changed() {
                        self.set_live_jpeg_quality(Some(quality));
                    }
                }
                if let Some(connection) = &self.connection {
                    let metrics = connection.link_metrics();
                    if metrics.rtt_ms.is_some() || metrics.bytes_per_sec > 0 {
                        let kbps = metrics.bytes_per_sec / 1024;
                        let label = match metrics.rtt_ms {
                            Some(rtt) => crate::tr_format!(
                                "msg.5da3eab5492972aa",
                                rtt = rtt,
                                kbps = kbps
                            ),
                            None => crate::tr_format!("msg.f31f55106f0c75c9", kbps = kbps),
                        };
                        ui.small(label);
                    }
                }
            }
        });
        if self.has_unread_remote_clipboard() {
            ui.small(crate::i18n::text("msg.ff3b72c23f620f4e"));
        }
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
            crate::ui_widgets::pasteable_multiline(
                ui,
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
        let reconnecting = self.is_reconnecting();
        if self.surface.ready() {
            let canvas_rect =
                self.show_canvas(ui, fit, view_only, clipboard_sync, is_prod, reconnecting);
            if reconnecting {
                let (retry_now, cancel_reconnect, _) =
                    self.show_reconnect_overlay(ui, canvas_rect, false);
                if retry_now {
                    self.retry_reconnect_now();
                } else if cancel_reconnect {
                    self.disconnect("msg.569aae7b3b6e4117");
                    outgoing.zeroize();
                }
            }
        } else if self.connection.is_some() || reconnecting {
            let size = ui.available_size().max(egui::vec2(320.0, 220.0));
            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            crate::connecting_swarm::paint(ui, rect, false);
            if is_prod {
                crate::env_labels::paint_prod_top_stripe(ui.painter(), rect);
            }
            if reconnecting {
                let (retry_now, cancel_reconnect, _) = self.show_reconnect_overlay(ui, rect, false);
                if retry_now {
                    self.retry_reconnect_now();
                } else if cancel_reconnect {
                    self.disconnect("msg.569aae7b3b6e4117");
                    outgoing.zeroize();
                }
            }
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
        request_clipboard_type
    }

    fn show_canvas(
        &mut self,
        ui: &mut egui::Ui,
        fit: bool,
        view_only: bool,
        clipboard_sync: bool,
        is_prod: bool,
        captures_pointer: bool,
    ) -> egui::Rect {
        let natural = egui::vec2(self.width.max(1) as f32, self.height.max(1) as f32);
        let available = egui::vec2(ui.available_width(), ui.available_height().max(160.0));
        let scale = if fit {
            (available.x / natural.x)
                .min(available.y / natural.y)
                .max(0.01)
        } else {
            1.0
        };
        let output = egui::ScrollArea::both()
            .id_salt(("vnc-screen", self.id))
            .scroll_source(
                egui::scroll_area::ScrollSource::SCROLL_BAR
                    | egui::scroll_area::ScrollSource::MOUSE_WHEEL,
            )
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let (response, _) = self.surface.show_scaled(ui, scale);
                let rect = response.rect;
                if is_prod && (self.connected || self.connection.is_some() || self.is_reconnecting())
                {
                    crate::env_labels::paint_prod_top_stripe(ui.painter(), rect);
                }
                self.input(
                    ui,
                    &response,
                    scale,
                    view_only,
                    clipboard_sync,
                    captures_pointer,
                );
            });
        output.inner_rect
    }

    fn show_reconnect_overlay(
        &self,
        ui: &mut egui::Ui,
        canvas_rect: egui::Rect,
        fullscreen: bool,
    ) -> (bool, bool, bool) {
        let mut retry_now = false;
        let mut cancel_reconnect = false;
        let mut exit_fullscreen = false;
        ui.painter().rect_filled(
            canvas_rect,
            0.0,
            Color32::from_rgba_unmultiplied(12, 16, 22, 148),
        );
        let attempt = self.resilient.offline_attempts().max(1);
        let max_attempts = self.resilient.config().max_offline_attempts;
        let countdown_text = if self.connection.is_some() {
            crate::i18n::text(VNC_RECONNECT_CONNECTING).to_owned()
        } else if let Some(remaining) = self.resilient.time_until_next_attempt(Instant::now()) {
            ui.ctx().request_repaint_after(Duration::from_millis(200));
            let secs = format!("{:.1}", remaining.as_secs_f32());
            crate::tr_format!("msg.e981dbf66d04cd99", secs = secs)
        } else {
            crate::i18n::text(VNC_RECONNECT_CONNECTING).to_owned()
        };
        let area_id = egui::Id::unique(("vnc-reconnect-overlay", self.id, fullscreen));
        egui::Area::new(area_id)
            .order(egui::Order::Foreground)
            .movable(false)
            .pivot(egui::Align2::CENTER_CENTER)
            .fixed_pos(canvas_rect.center())
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style())
                    .fill(Color32::from_rgba_unmultiplied(20, 26, 34, 236))
                    .stroke(egui::Stroke::new(1.0, Color32::from_rgb(76, 132, 102)))
                    .inner_margin(egui::Margin::symmetric(16, 12))
                    .corner_radius(6.0)
                    .show(ui, |ui| {
                        ui.set_max_width(420.0);
                        ui.vertical_centered(|ui| {
                            ui.strong(crate::i18n::text(VNC_RECONNECT_TITLE));
                            ui.add_space(4.0);
                            ui.label(crate::tr_format!(
                                "msg.658b62290bea99ea",
                                attempt = attempt,
                                max_attempts = max_attempts
                            ));
                            ui.small(&countdown_text);
                            ui.small(&self.endpoint);
                            if let Some(gateway) = &self.ssh_gateway {
                                ui.small(format!("SSH: {gateway}"));
                            }
                            ui.add_space(8.0);
                            ui.horizontal_wrapped(|ui| {
                                if crate::ui_widgets::primary_action(
                                    ui,
                                    crate::i18n::text(VNC_RECONNECT_NOW_BTN),
                                )
                                .clicked()
                                {
                                    retry_now = true;
                                }
                                if ui.button(crate::i18n::text(VNC_RECONNECT_CANCEL_BTN)).clicked() {
                                    cancel_reconnect = true;
                                }
                                if fullscreen
                                    && ui
                                        .button(crate::i18n::text(VNC_RECONNECT_EXIT_FS_BTN))
                                        .clicked()
                                {
                                    exit_fullscreen = true;
                                }
                            });
                        });
                    });
            });
        (retry_now, cancel_reconnect, exit_fullscreen)
    }

    fn show_fullscreen_disconnected_overlay(
        &self,
        ui: &mut egui::Ui,
        canvas_rect: egui::Rect,
    ) -> (bool, bool) {
        let mut retry = false;
        let mut exit_fullscreen = false;
        ui.painter().rect_filled(
            canvas_rect,
            0.0,
            Color32::from_rgba_unmultiplied(12, 16, 22, 176),
        );
        let shown_error = if !self.error.is_empty() {
            crate::connection_errors::describe("VNC", &self.error)
        } else {
            self.status.display()
        };
        let area_id = egui::Id::unique(("vnc-fs-disconnected-overlay", self.id));
        egui::Area::new(area_id)
            .order(egui::Order::Foreground)
            .movable(false)
            .pivot(egui::Align2::CENTER_CENTER)
            .fixed_pos(canvas_rect.center())
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style())
                    .fill(Color32::from_rgba_unmultiplied(28, 20, 22, 240))
                    .stroke(egui::Stroke::new(1.0, Color32::from_rgb(190, 78, 78)))
                    .inner_margin(egui::Margin::symmetric(16, 12))
                    .corner_radius(6.0)
                    .show(ui, |ui| {
                        ui.set_max_width(460.0);
                        ui.vertical_centered(|ui| {
                            ui.strong(crate::i18n::text(VNC_DISCONNECTED_TITLE));
                            ui.add_space(4.0);
                            ui.add(egui::Label::new(shown_error).wrap());
                            ui.add_space(8.0);
                            ui.horizontal_wrapped(|ui| {
                                if crate::ui_widgets::primary_action(
                                    ui,
                                    crate::i18n::text(VNC_RECONNECT_RETRY_BTN),
                                )
                                .clicked()
                                {
                                    retry = true;
                                }
                                if ui
                                    .button(crate::i18n::text(VNC_RECONNECT_EXIT_FS_BTN))
                                    .clicked()
                                {
                                    exit_fullscreen = true;
                                }
                            });
                        });
                    });
            });
        (retry, exit_fullscreen)
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.clipboard.zeroize();
        self.password.zeroize();
        self.session_password.zeroize();
    }
}

const TAB_LIMIT: usize = 32;

fn default_true() -> bool {
    true
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
struct Workspace {
    tabs: Vec<Profile>,
    selected: usize,
    fit: bool,
    view_only: bool,
    #[serde(default = "default_true")]
    clipboard_sync: bool,
}

impl Default for Workspace {
    fn default() -> Self {
        Self {
            tabs: Vec::new(),
            selected: 0,
            fit: true,
            view_only: false,
            clipboard_sync: true,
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
    env_registry: crate::env_labels::Registry,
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
    pending_prod_close: Option<u64>,
    next_id: u64,
    fit: bool,
    view_only: bool,
    clipboard_sync: bool,
    fullscreen: bool,
    fullscreen_peek_until: f64,
    outgoing: String,
    pending_clipboard_type: Option<PendingClipboardType>,
    next_clipboard_request_id: u64,
    clipboard_notice: Option<&'static str>,
    
    cert_trust: crate::saved_connections::CertTrustUi,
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

    pub(crate) fn set_env_registry(&mut self, registry: &crate::env_labels::Registry) {
        if &self.env_registry != registry {
            self.env_registry = registry.clone();
        }
    }

    pub(crate) fn append_transferred_profiles(&mut self, imported: Vec<Profile>) {
        if imported.is_empty() {
            return;
        }
        let was_new_draft = self.profile >= self.profiles.len();
        self.profiles.extend(imported);
        if was_new_draft {
            self.profile = self.profiles.len();
        }
    }

    pub(crate) fn open_quick_connect(&mut self, ctx: &egui::Context, profile: Profile) {
        if !crate::enterprise_policy::current().allow_vnc {
            self.set_error_detail(anyhow::anyhow!(
                "{}",
                crate::i18n::text("msg.596ebff47c93b467")
            ));
            return;
        }
        self.profile = self.profiles.len();
        self.draft = profile;
        self.password.zeroize();
        self.vault_password = false;
        self.auto_requested_key = None;
        self.connect_saved_requested = false;
        self.saved_waiting = false;
        self.credential_save.changed();
        self.error.clear();
        self.own_error = None;
        self.show_connection_form();
        Self::focus_window(ctx);
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn live_entries(&self) -> Vec<(u64, String, bool, String)> {
        self.clients
            .iter()
            .map(|client| {
                let title = if client.name.is_empty() {
                    client.endpoint.clone()
                } else {
                    client.name.clone()
                };
                (
                    client.id,
                    title,
                    client.connected || client.connection.is_some() || client.is_reconnecting(),
                    client.profile.environment.clone(),
                )
            })
            .collect()
    }

    pub(crate) fn open_tab_entries(&self) -> Vec<(u64, String, bool, String, String, u16, String)> {
        self.clients
            .iter()
            .map(|client| {
                let title = if client.name.is_empty() {
                    client.endpoint.clone()
                } else {
                    client.name.clone()
                };
                (
                    client.id,
                    title,
                    !client.connected && client.connection.is_none() && !client.is_reconnecting(),
                    client.profile.environment.clone(),
                    client.profile.host.clone(),
                    client.profile.port,
                    client.profile.username.clone(),
                )
            })
            .collect()
    }

    pub(crate) fn focus_client_by_id(&mut self, ctx: &egui::Context, id: u64) -> bool {
        let Some(index) = self.clients.iter().position(|client| client.id == id) else {
            return false;
        };
        if index != self.selected {
            self.cancel_clipboard_type_request();
            if let Some(prev) = self.clients.get_mut(self.selected) {
                prev.release();
            }
            self.selected = index;
            self.persist();
        }
        self.visible = true;
        self.connection_form_open = Some(false);
        Self::focus_window(ctx);
        true
    }

    pub(crate) fn reload_external_profiles(&mut self) {
        if self.visible || self.connection_form_open == Some(true) {
            return;
        }
        if let Ok(profiles) = storage::load::<Vec<Profile>>("vnc-profiles.json") {
            let was_new_draft = self.profile >= self.profiles.len();
            self.profiles = profiles;
            self.profile = if was_new_draft {
                self.profiles.len()
            } else {
                self.profile.min(self.profiles.len())
            };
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
            self.cancel_clipboard_type_request();
            for client in &mut self.clients {
                client.release();
            }
        }
    }

    fn cancel_clipboard_type_request(&mut self) {
        self.pending_clipboard_type = None;
    }

    fn start_clipboard_type_request(&mut self, ctx: &egui::Context, client_id: u64) {
        self.cancel_clipboard_type_request();
        self.clipboard_notice = None;
        let can_send = !self.view_only
            && self
                .clients
                .get(self.selected)
                .is_some_and(|client| client.id == client_id && client.connected);
        if !can_send {
            return;
        }
        self.next_clipboard_request_id = self.next_clipboard_request_id.wrapping_add(1);
        let request_id = self.next_clipboard_request_id;
        
        #[cfg(not(test))]
        let rx = {
            let (tx, rx) = std::sync::mpsc::channel();
            let repaint = ctx.clone();
            let spawned = std::thread::Builder::new()
                .name("codebase-vnc-clipboard".into())
                .spawn(move || {
                    let outcome = read_system_clipboard_text();
                    let _ = tx.send(outcome);
                    repaint.request_repaint();
                });
            if spawned.is_err() {
                self.clipboard_notice = Some("msg.6683018c690be8e1");
                crate::ui_widgets::notify(
                    ctx,
                    egui::Id::unique("vnc-clipboard-notice"),
                    crate::i18n::text("msg.6683018c690be8e1"),
                );
                return;
            }
            rx
        };
        self.pending_clipboard_type = Some(PendingClipboardType {
            request_id,
            client_id,
            viewport_id: ctx.viewport_id(),
            fullscreen: self.fullscreen,
            started_at: std::time::Instant::now(),
            rx,
        });
        ctx.request_repaint();
    }

    fn poll_clipboard_type_request(&mut self, ctx: &egui::Context) {
        let Some(req) = &self.pending_clipboard_type else {
            return;
        };
        let active_client_ok = self
            .clients
            .get(self.selected)
            .is_some_and(|client| client.id == req.client_id && client.connected);
        let window_focused = ctx.input(|input| input.focused);
        let text_edit_focused = ctx
            .memory(|memory| memory.focused())
            .is_some_and(|id| egui::TextEdit::load_state(ctx, id).is_some());
        if !active_client_ok
            || self.view_only
            || req.viewport_id != ctx.viewport_id()
            || req.fullscreen != self.fullscreen
            || !window_focused
            || text_edit_focused
        {
            self.pending_clipboard_type = None;
            return;
        }
        if req.started_at.elapsed() > std::time::Duration::from_secs(3) {
            self.pending_clipboard_type = None;
            self.clipboard_notice = Some("msg.6683018c690be8e1");
            crate::ui_widgets::notify(
                ctx,
                egui::Id::unique("vnc-clipboard-notice"),
                crate::i18n::text("msg.6683018c690be8e1"),
            );
            return;
        }
        let expected_id = req.request_id;
        let target_client_id = req.client_id;
        match req.rx.try_recv() {
            Ok(ClipboardReadOutcome::Text(text)) => {
                if self
                    .pending_clipboard_type
                    .as_ref()
                    .is_some_and(|r| r.request_id == expected_id)
                {
                    self.pending_clipboard_type = None;
                    if text.is_empty() {
                        self.clipboard_notice = Some("msg.68fd9d14f117d352");
                        crate::ui_widgets::notify(
                            ctx,
                            egui::Id::unique("vnc-clipboard-notice"),
                            crate::i18n::text("msg.68fd9d14f117d352"),
                        );
                    } else if let Some(client) = self
                        .clients
                        .get_mut(self.selected)
                        .filter(|client| client.id == target_client_id && client.connected)
                    {
                        self.clipboard_notice = None;
                        client.type_text(&text);
                    }
                }
            }
            Ok(ClipboardReadOutcome::EmptyOrNonText) => {
                self.pending_clipboard_type = None;
                self.clipboard_notice = Some("msg.68fd9d14f117d352");
                crate::ui_widgets::notify(
                    ctx,
                    egui::Id::unique("vnc-clipboard-notice"),
                    crate::i18n::text("msg.68fd9d14f117d352"),
                );
            }
            Ok(ClipboardReadOutcome::Error) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.pending_clipboard_type = None;
                self.clipboard_notice = Some("msg.6683018c690be8e1");
                crate::ui_widgets::notify(
                    ctx,
                    egui::Id::unique("vnc-clipboard-notice"),
                    crate::i18n::text("msg.6683018c690be8e1"),
                );
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(25));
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
        if crate::enterprise_policy::current().allow_vnc {
            for (index, profile) in workspace.tabs.iter().take(TAB_LIMIT).enumerate() {
                if profile.validate().is_ok() {
                    clients.push(Client::detached(index as u64 + 1, profile));
                }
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
            env_registry: crate::env_labels::Registry::load(),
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
            pending_prod_close: None,
            next_id,
            fit: workspace.fit,
            view_only: workspace.view_only,
            clipboard_sync: workspace.clipboard_sync,
            fullscreen: false,
            fullscreen_peek_until: 0.0,
            outgoing: String::new(),
            pending_clipboard_type: None,
            next_clipboard_request_id: 0,
            clipboard_notice: None,
            
            cert_trust: crate::saved_connections::CertTrustUi::new(),
            error,
            own_error,
            workspace_dirty: false,
            workspace_snapshot,
        }
    }

    fn profile_reachability_endpoint(profile: &Profile) -> Option<(String, u16)> {
        if let Some(ssh) = &profile.ssh {
            let host = ssh.host.trim();
            if host.is_empty() || !ssh.jump.trim().is_empty() || ssh.file_proxy.is_some() {
                return None;
            }
            let port = if ssh.port == 0 { 22 } else { ssh.port };
            return Some((host.to_owned(), port));
        }
        let host = profile.host.trim();
        if host.is_empty() {
            return None;
        }
        let port = if profile.port == 0 { 5900 } else { profile.port };
        Some((host.to_owned(), port))
    }

    pub(crate) fn saved_endpoint(&self, index: usize) -> Option<(String, u16)> {
        self.profiles
            .get(index)
            .and_then(Self::profile_reachability_endpoint)
    }

    pub(crate) fn reachability_endpoints(&self) -> Vec<(String, u16)> {
        self.profiles
            .iter()
            .filter_map(Self::profile_reachability_endpoint)
            .collect()
    }

    pub(crate) fn saved_entry_cert_targets(
        &self,
        entry: &crate::saved_connections::Entry,
    ) -> Option<(crate::saved_connections::CertProtocol, String, Vec<String>)> {
        let profile = crate::saved_connections::checked(&self.profiles, entry).ok()?;
        let host = profile.host.trim();
        if host.is_empty() || profile.port == 0 {
            return None;
        }
        let mut endpoints = vec![crate::vnc_tls::pin_key(
            host,
            profile.port,
            profile.ssh.as_ref(),
        )];
        let direct = crate::vnc_tls::pin_key(host, profile.port, None);
        if !endpoints.contains(&direct) {
            endpoints.push(direct);
        }
        let title = if profile.name.trim().is_empty() {
            entry.name.clone()
        } else {
            profile.name.clone()
        };
        Some((crate::saved_connections::CertProtocol::Vnc, title, endpoints))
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
            clipboard_sync: self.clipboard_sync,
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
            .filter(|c| c.connection.is_some() || c.is_reconnecting())
            .count()
    }

    #[allow(dead_code)]
    pub(crate) fn on_network_change(&mut self) {
        let now = Instant::now();
        for client in &mut self.clients {
            client.resilient.on_network_change(now);
        }
    }
    pub fn disconnect_all(&mut self) {
        self.cancel_clipboard_type_request();
        self.clipboard_notice = None;
        for client in &mut self.clients {
            client.release();
        }
        self.clients.clear();
        self.selected = 0;
        self.fullscreen = false;
        self.persist();
    }

    fn set_fullscreen(&mut self, ctx: &egui::Context, fullscreen: bool) {
        let target = fullscreen && !self.clients.is_empty();
        if self.fullscreen != target {
            self.cancel_clipboard_type_request();
            self.fullscreen = target;
            if target {
                self.fullscreen_peek_until = ctx.input(|input| input.time) + 1.5;
            }
            let viewport = crate::ui_dialogs::Window::new(Self::WINDOW_TITLE).viewport_id();
            ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Fullscreen(target));
            ctx.request_repaint_of(viewport);
            ctx.request_repaint();
        }
    }

    fn handle_fullscreen_keys(&mut self, ctx: &egui::Context, canvas_focused: bool) {
        let (toggle_f11, exit_escape) = ctx.input(|input| {
            let f11 = input.key_pressed(egui::Key::F11)
                && (!canvas_focused || (input.modifiers.ctrl && input.modifiers.alt));
            let escape = input.key_pressed(egui::Key::Escape)
                && (!canvas_focused || (input.modifiers.ctrl && input.modifiers.alt));
            (f11, escape)
        });
        if toggle_f11 {
            self.set_fullscreen(ctx, !self.fullscreen);
        } else if self.fullscreen && exit_escape {
            self.set_fullscreen(ctx, false);
        }
    }

    fn fullscreen_toolbar(
        &mut self,
        ui: &mut egui::Ui,
        client_id: u64,
        connected: bool,
        can_disconnect: bool,
        has_remote_clipboard: bool,
        has_unread_remote_clipboard: bool,
    ) -> (bool, bool, bool, bool, bool, bool) {
        let ctx = ui.ctx();
        let screen = ui.clip_rect();
        let top = screen.top();
        let center = screen.center().x;
        let (time, pointer) = ctx.input(|input| (input.time, input.pointer.hover_pos()));
        let id = egui::Id::unique(("vnc-fullscreen-toolbar", client_id));
        let grip = egui::Area::new(id.with("grip"))
            .order(egui::Order::Foreground)
            .movable(false)
            .fixed_pos(egui::pos2(center - 32.0, top))
            .show(ctx, |ui| {
                let (rect, response) =
                    ui.allocate_exact_size(egui::vec2(64.0, 10.0), egui::Sense::hover());
                ui.painter()
                    .rect_filled(rect, 3.0, ui.visuals().selection.bg_fill);
                response
            })
            .inner;
        let over_grip = pointer.is_some_and(|pos| grip.rect.contains(pos));
        let popup_open = egui::Popup::is_any_open(ctx);
        let previous = ctx.memory(|memory| memory.area_rect(id));
        if over_grip
            || popup_open
            || (time < self.fullscreen_peek_until
                && pointer.is_some_and(|pos| previous.is_some_and(|rect| rect.contains(pos))))
        {
            self.fullscreen_peek_until = time + 0.75;
        }
        if time >= self.fullscreen_peek_until {
            return (over_grip, false, false, false, false, false);
        }
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(
            (self.fullscreen_peek_until - time).max(0.01),
        ));
        let mut exit_fullscreen = false;
        let mut send_cad = false;
        let mut copy_remote = false;
        let mut type_text = false;
        let mut disconnect = false;
        let area = egui::Area::new(id)
            .order(egui::Order::Foreground)
            .movable(false)
            .pivot(egui::Align2::CENTER_TOP)
            .fixed_pos(egui::pos2(center, grip.rect.bottom()))
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let exit_tip = crate::ui_widgets::tooltip_with_shortcut(
                            crate::i18n::text("msg.cc2057c744b27c51"),
                            "F11 / Esc",
                        );
                        if crate::ui_widgets::icon_button(
                            ui,
                            crate::ui_widgets::Icon::Restore,
                            &exit_tip,
                            false,
                            true,
                        )
                        .clicked()
                        {
                            exit_fullscreen = true;
                        }
                        if crate::ui_widgets::icon_button(
                            ui,
                            crate::ui_widgets::Icon::FitScreen,
                            crate::i18n::text("msg.078683788cb3eafb"),
                            self.fit,
                            true,
                        )
                        .clicked()
                        {
                            self.fit = !self.fit;
                            self.persist();
                        }
                        let mut paste_mode = VncPasteMode::from_clipboard_sync(self.clipboard_sync);
                        egui::ComboBox::from_id_salt("vnc-fullscreen-paste-mode")
                            .selected_text(paste_mode.label())
                            .show_ui(ui, |ui| {
                                for mode in VncPasteMode::ALL {
                                    if ui
                                        .selectable_value(&mut paste_mode, mode, mode.label())
                                        .changed()
                                    {
                                        self.clipboard_sync = mode.is_clipboard_sync();
                                        self.persist();
                                    }
                                }
                            });
                        if crate::ui_widgets::icon_button(
                            ui,
                            crate::ui_widgets::Icon::Copy,
                            crate::i18n::text("msg.f54278b820c015b4"),
                            has_unread_remote_clipboard,
                            has_remote_clipboard,
                        )
                        .clicked()
                        {
                            copy_remote = true;
                        }
                        if ui
                            .add_enabled(
                                connected && !self.view_only,
                                egui::Button::new(crate::i18n::text("msg.4c83b98a2edac0f9")),
                            )
                            .clicked()
                        {
                            type_text = true;
                        }
                        if ui
                            .add_enabled(
                                connected && !self.view_only,
                                egui::Button::new("Ctrl + Alt + Del"),
                            )
                            .clicked()
                        {
                            send_cad = true;
                        }
                        if crate::ui_widgets::icon_button(
                            ui,
                            crate::ui_widgets::Icon::Close,
                            crate::i18n::text("msg.396b1abe59ed4bc8"),
                            false,
                            can_disconnect,
                        )
                        .clicked()
                        {
                            disconnect = true;
                        }
                    });
                });
            });
        let captures_pointer =
            over_grip || popup_open || pointer.is_some_and(|pos| area.response.rect.contains(pos));
        (
            captures_pointer,
            exit_fullscreen,
            send_cad,
            copy_remote,
            type_text,
            disconnect,
        )
    }

    pub(crate) fn collect_errors(&mut self, journal: &mut crate::connection_error_log::Journal) {
        use crate::connection_error_log::Protocol;
        for client in &mut self.clients {
            for entry in client.pending_lifecycle_logs.drain(..) {
                journal.record_raw(Protocol::Vnc, &client.name, &client.endpoint, &entry);
            }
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
        let viewport_id = crate::ui_dialogs::Window::new(Self::WINDOW_TITLE).viewport_id();
        let minimized = ctx.input(|i| {
            i.raw
                .viewports
                .get(&viewport_id)
                .and_then(|vp| vp.minimized)
                == Some(true)
        });
        let visible_window = self.visible && !minimized;
        let selected = self.selected;
        for (index, client) in self.clients.iter_mut().enumerate() {
            client.poll(ctx);
            client.sync_paused(!(visible_window && index == selected));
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

    fn profiles_equal(a: &Profile, b: &Profile) -> bool {
        serde_json::to_vec(a).ok() == serde_json::to_vec(b).ok()
    }

    fn connect_will_save_profile(&self) -> bool {
        if self.draft.name.trim().is_empty() {
            return false;
        }
        match self
            .profiles
            .iter()
            .find(|p| p.name == self.draft.name && p.group == self.draft.group)
        {
            Some(saved) => !Self::profiles_equal(saved, &self.draft),
            None => true,
        }
    }

    fn connect_action_label(&self) -> &'static str {
        if self.connect_will_save_profile() {
            crate::i18n::text("msg.593d5054bd3ab148")
        } else {
            crate::i18n::text("msg.36b4c0b07f08c596")
        }
    }

    fn workspace_recovery_reason(&self) -> crate::ui_widgets::SnapshotRecoveryReason {
        match self.own_error.as_ref().map(|(_, kind)| kind) {
            Some(ManagerError::Save(_)) => crate::ui_widgets::SnapshotRecoveryReason::Conflict,
            Some(ManagerError::Workspace(_)) => {
                crate::ui_widgets::SnapshotRecoveryReason::Corrupted
            }
            _ => {
                if self.error.contains(crate::i18n::text("msg.ff608b8147525391")) {
                    crate::ui_widgets::SnapshotRecoveryReason::Conflict
                } else {
                    crate::ui_widgets::SnapshotRecoveryReason::Corrupted
                }
            }
        }
    }

    fn request_password_save(&mut self, vault: &mut vault::Manager) {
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
        self.request_password_save(vault);
        Ok(())
    }

    fn trigger_connect(
        &mut self,
        vault: &mut vault::Manager,
        agent_socket: Option<&std::path::Path>,
        vnc_allowed: bool,
    ) -> bool {
        self.connect_saved_requested = false;
        if !vnc_allowed {
            self.set_error_detail(anyhow::anyhow!(
                "{}",
                crate::i18n::text("msg.596ebff47c93b467")
            ));
            return false;
        }
        if self.clients.len() >= TAB_LIMIT {
            let kind = ManagerError::TabLimit;
            self.error = kind.display();
            self.own_error = Some((self.error.clone(), kind));
            return false;
        }
        if let Err(error) = self.draft.validate() {
            self.set_error_detail(error);
            return false;
        }
        if self.connect_will_save_profile() {
            if let Err(error) = self.save_profile_with_credentials(vault) {
                self.set_error_detail(error);
                return false;
            }
        } else if !self.draft.name.trim().is_empty() {
            self.request_password_save(vault);
        }
        if let Some(client) = self.clients.get_mut(self.selected) {
            client.release();
        }
        self.connection_form_open = Some(false);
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
        true
    }
    pub(crate) fn saved_launch_pending(&self) -> bool {
        self.connect_saved_requested
    }

    pub(crate) fn connect_saved(&mut self, vault: &mut vault::Manager) {
        if !crate::enterprise_policy::current().allow_vnc {
            self.connect_saved_requested = false;
            self.saved_waiting = false;
            self.set_error_detail(anyhow::anyhow!(
                "{}",
                crate::i18n::text("msg.596ebff47c93b467")
            ));
            return;
        }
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

    fn request_close_client(&mut self, index: usize) {
        let Some(client) = self.clients.get(index) else {
            return;
        };
        let is_live = client.connected || client.connection.is_some() || client.is_reconnecting();
        if is_live && self.env_registry.is_prod(&client.profile.environment) {
            self.pending_prod_close = Some(client.id);
        } else {
            self.close_client(index);
        }
    }

    fn show_prod_close_confirmation(&mut self, ctx: &egui::Context) {
        let Some(target_id) = self.pending_prod_close else {
            return;
        };
        let Some(client) = self.clients.iter().find(|client| client.id == target_id) else {
            self.pending_prod_close = None;
            return;
        };
        let title = if client.name.is_empty() {
            client.endpoint.clone()
        } else {
            client.name.clone()
        };
        let header = format!("[PROD] {title}");
        let mut open = true;
        let mut confirm = false;
        let mut cancel = false;
        let mut escape = false;
        crate::ui_dialogs::Window::new("msg.2082eff66ecf9f69")
            .id(egui::Id::unique("vnc-prod-close-confirmation"))
            .open(&mut open)
            .modal(true)
            .collapsible(false)
            .resizable(false)
            .default_width(420.0)
            .show(ctx, |ui| {
                ui.ctx().input_mut(|input| {
                    input.events.retain(|event| {
                        !matches!(
                            event,
                            egui::Event::Key {
                                key: egui::Key::Enter,
                                ..
                            }
                        )
                    });
                });
                escape |= ui.ctx().input(|i| i.key_pressed(egui::Key::Escape));
                egui::Frame::NONE
                    .fill(Color32::from_rgb(86, 18, 18))
                    .stroke(egui::Stroke::new(1.5_f32, Color32::from_rgb(220, 68, 68)))
                    .inner_margin(egui::Margin::symmetric(8, 6))
                    .corner_radius(4.0)
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&header)
                                    .strong()
                                    .color(Color32::from_rgb(255, 220, 220)),
                            )
                            .wrap(),
                        );
                    });
                ui.add_space(6.0);
                ui.add(egui::Label::new(crate::i18n::text("msg.fdf1c3ccbd97bf63")).wrap());
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    cancel = ui
                        .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                        .clicked();
                    confirm = crate::ui_widgets::primary_action(
                        ui,
                        crate::i18n::text("msg.42e5d3ea2e63f365"),
                    )
                    .clicked();
                });
            });
        if escape || ctx.input(|i| i.key_pressed(egui::Key::Escape)) || !open || cancel {
            self.pending_prod_close = None;
        } else if confirm {
            self.pending_prod_close = None;
            if let Some(index) = self.clients.iter().position(|client| client.id == target_id) {
                self.close_client(index);
            }
        }
    }

    fn close_client(&mut self, index: usize) {
        if index >= self.clients.len() {
            return;
        }
        self.cancel_clipboard_type_request();
        self.clipboard_notice = None;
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
        if !crate::enterprise_policy::current().allow_vnc {
            self.set_error_detail(anyhow::anyhow!(
                "{}",
                crate::i18n::text("msg.596ebff47c93b467")
            ));
            return;
        }
        self.visible = true;
        self.show_connection_requested = true;
    }

    pub(crate) fn set_draft_group(&mut self, group: &str) {
        self.draft.group = group.to_owned();
    }

    fn show_fullscreen_tab(&mut self, ui: &mut egui::Ui) {
        self.poll_clipboard_type_request(ui.ctx());
        if let Some((
            client_id,
            connected,
            can_disconnect,
            has_remote_clipboard,
            has_unread_remote,
            is_prod,
        )) = self.clients.get(self.selected).map(|client| {
            (
                client.id,
                client.connected,
                client.connection.is_some() || client.is_reconnecting(),
                !client.clipboard.is_empty(),
                client.has_unread_remote_clipboard(),
                self.env_registry.is_prod(&client.profile.environment),
            )
        }) {
            let (
                captures_pointer,
                mut exit_fs,
                send_cad,
                copy_remote,
                type_text,
                mut disconnect,
            ) = self.fullscreen_toolbar(
                ui,
                client_id,
                connected,
                can_disconnect,
                has_remote_clipboard,
                has_unread_remote,
            );
            let mut canvas_focused = false;
            let mut request_clipboard_type = false;
            if let Some(client) = self.clients.get_mut(self.selected) {
                if copy_remote {
                    crate::ui_widgets::copy_text_with_toast(ui.ctx(), client.clipboard.clone());
                    client.mark_remote_clipboard_copied();
                }
                if type_text {
                    if !self.outgoing.is_empty() {
                        client.type_text(&self.outgoing);
                        self.outgoing.zeroize();
                        self.clipboard_notice = None;
                    } else {
                        request_clipboard_type = true;
                    }
                }
                if send_cad {
                    client.shortcut(&[0xffe3, 0xffe9, 0xffff]);
                }
                if disconnect {
                    client.disconnect("msg.569aae7b3b6e4117");
                    self.outgoing.zeroize();
                }
                let reconnecting = client.is_reconnecting();
                let disconnected_stopped =
                    !client.connected && !reconnecting && client.connection.is_none();
                let overlay_rect = if client.surface.ready() {
                    client.show_canvas(
                        ui,
                        self.fit,
                        self.view_only,
                        self.clipboard_sync,
                        is_prod,
                        captures_pointer || reconnecting || disconnected_stopped,
                    )
                } else {
                    let size = ui.available_size().max(egui::vec2(320.0, 220.0));
                    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                    if client.connection.is_some() || reconnecting {
                        crate::connecting_swarm::paint(ui, rect, false);
                    }
                    if is_prod {
                        crate::env_labels::paint_prod_top_stripe(ui.painter(), rect);
                    }
                    rect
                };
                if reconnecting {
                    let (retry_now, cancel_reconnect, overlay_exit_fs) =
                        client.show_reconnect_overlay(ui, overlay_rect, true);
                    if retry_now {
                        client.retry_reconnect_now();
                    } else if cancel_reconnect {
                        client.disconnect("msg.569aae7b3b6e4117");
                        self.outgoing.zeroize();
                        disconnect = true;
                    }
                    exit_fs |= overlay_exit_fs;
                } else if disconnected_stopped {
                    let (retry_manual, overlay_exit_fs) =
                        client.show_fullscreen_disconnected_overlay(ui, overlay_rect);
                    if retry_manual {
                        client.retry_reconnect_now();
                    }
                    exit_fs |= overlay_exit_fs;
                }
                canvas_focused = client.focused;
            }
            if disconnect {
                self.cancel_clipboard_type_request();
            } else if request_clipboard_type {
                self.start_clipboard_type_request(ui.ctx(), client_id);
            }
            if exit_fs || disconnect {
                self.set_fullscreen(ui.ctx(), false);
            } else {
                self.handle_fullscreen_keys(ui.ctx(), canvas_focused);
            }
            return;
        }
        self.set_fullscreen(ui.ctx(), false);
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
        let modal_active = self.pending_prod_close.is_some()
            || self
                .clients
                .iter()
                .any(|client| client.certificate.is_some() || client.ssh_dialog.active());
        if self.fullscreen && (self.clients.is_empty() || modal_active) {
            self.set_fullscreen(ctx, false);
        }
        let window = crate::ui_dialogs::Window::new(Self::WINDOW_TITLE)
            .independent(true)
            .close_on_escape(false)
            .owner_modal(!self.fullscreen && form_open && !self.workspace_snapshot.is_blocked())
            .body_scroll(!self.fullscreen)
            .open(&mut open)
            .resizable(true);
        let window = if self.workspace_snapshot.is_blocked() {
            window.default_size([640., 360.])
        } else if self.clients.is_empty() {
            window.default_size([760.0_f32, 620.0_f32])
        } else {
            window.default_size([1050., 760.])
        };
        window.show(ctx, |ui| {
            if self.workspace_snapshot.is_blocked() {
                self.set_fullscreen(ui.ctx(), false);
                for client in &mut self.clients {
                    client.release();
                }
                let error = self
                    .own_error
                    .as_ref()
                    .filter(|(original, _)| original == &self.error)
                    .map(|(_, kind)| kind.display())
                    .unwrap_or_else(|| self.error.clone());
                let recovery = crate::ui_widgets::show_workspace_snapshot_recovery(
                    ui,
                    "vnc-workspace",
                    self.workspace_recovery_reason(),
                    &error,
                );
                if recovery.reset {
                    self.persist_mode(true);
                }
                if recovery.reload {
                    self.reload_merge_workspace();
                }
                return;
            }

            if self.fullscreen {
                self.show_fullscreen_tab(ui);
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
                        crate::ui_widgets::pasteable_singleline(
                            ui,
                            egui::TextEdit::singleline(&mut self.draft.group),
                        );
                        ui.end_row();
                        crate::ui_widgets::field_label(
                            ui,
                            crate::i18n::text("msg.1da7e9372e2f45a2"),
                        );
                        crate::ui_widgets::pasteable_singleline(
                            ui,
                            egui::TextEdit::singleline(&mut self.draft.name),
                        );
                        ui.end_row();
                        crate::ui_widgets::field_label(
                            ui,
                            crate::i18n::text("msg.5a03382f1926059f"),
                        );
                        if crate::ui_widgets::pasteable_singleline(
                            ui,
                            egui::TextEdit::singleline(&mut self.draft.host),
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
                            if crate::ui_widgets::secret_text_edit_enabled(
                                ui,
                                true,
                                egui::Id::unique(Self::PASSWORD_INPUT_ID),
                                None,
                                &mut self.password,
                            )
                            .changed()
                            {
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
                        if crate::ui_widgets::pasteable_singleline(
                            ui,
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
                    crate::env_labels::selector_field(
                        ui,
                        "vnc-draft-environment",
                        &mut self.draft.environment,
                        &self.env_registry,
                    );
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
                    if self.draft.tls != crate::rfb::TlsPolicy::Disabled {
                        let host = self.draft.host.trim();
                        let targets = if !host.is_empty() && self.draft.port > 0 {
                            let mut targets = vec![crate::vnc_tls::pin_key(
                                host,
                                self.draft.port,
                                self.draft.ssh.as_ref(),
                            )];
                            let direct = crate::vnc_tls::pin_key(host, self.draft.port, None);
                            if !targets.contains(&direct) {
                                targets.push(direct);
                            }
                            targets
                        } else {
                            Vec::new()
                        };
                        egui::CollapsingHeader::new(crate::i18n::text("msg.ee2abb32ad93511d"))
                            .id_salt("vnc-editor-certs-header")
                            .default_open(true)
                            .show(ui, |ui| {
                                self.cert_trust.show_embedded(
                                    ui,
                                    Some(crate::saved_connections::CertProtocol::Vnc),
                                    Some(&targets),
                                    "vnc-editor-certs",
                                );
                            });
                    }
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
                        ui.horizontal(|ui| {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.9a5afc70ca6b6ddd"),
                            );
                            ui.add(egui::Slider::new(quality, 0..=9));
                        });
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
                        let vnc_allowed = crate::enterprise_policy::current().allow_vnc;
                        if crate::ui_widgets::primary_enabled(
                            ui,
                            self.connect_action_label(),
                            vnc_allowed
                                && self.draft.validate().is_ok()
                                && self.clients.len() < TAB_LIMIT,
                        )
                        .clicked()
                            || (self.connect_saved_requested && !self.saved_waiting)
                        {
                            if self.trigger_connect(vault, agent_socket, vnc_allowed) {
                                ui.ctx().request_repaint();
                            }
                        }
                    });
                });
            if form.header_response.clicked() {
                self.connection_form_open = Some(!form_open);
                ui.ctx().request_repaint();
            }
            let mut view_changed = false;
            let mut copy_selected_remote = false;
            let (selected_has_remote, selected_unread_remote) = self
                .clients
                .get(self.selected)
                .map(|c| (!c.clipboard.is_empty(), c.has_unread_remote_clipboard()))
                .unwrap_or((false, false));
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
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.d276ef6cd5fff699"));
                let mut paste_mode = VncPasteMode::from_clipboard_sync(self.clipboard_sync);
                egui::ComboBox::from_id_salt("vnc-paste-mode")
                    .selected_text(paste_mode.label())
                    .show_ui(ui, |ui| {
                        for mode in VncPasteMode::ALL {
                            if ui
                                .selectable_value(&mut paste_mode, mode, mode.label())
                                .changed()
                            {
                                self.clipboard_sync = mode.is_clipboard_sync();
                                view_changed = true;
                            }
                        }
                    });
                if ui
                    .add_enabled(
                        selected_has_remote,
                        egui::Button::new(crate::i18n::text("msg.f54278b820c015b4"))
                            .selected(selected_unread_remote),
                    )
                    .clicked()
                {
                    copy_selected_remote = true;
                }
                let fs_tip = crate::ui_widgets::tooltip_with_shortcut(
                    crate::i18n::text("msg.b07f21e4fe3ab3ba"),
                    "F11",
                );
                if crate::ui_widgets::icon_button(
                    ui,
                    crate::ui_widgets::Icon::Maximize,
                    &fs_tip,
                    self.fullscreen,
                    !self.clients.is_empty(),
                )
                .clicked()
                {
                    self.set_fullscreen(ui.ctx(), !self.fullscreen);
                }
            });
            if copy_selected_remote {
                if let Some(client) = self.clients.get_mut(self.selected) {
                    if !client.clipboard.is_empty() {
                        crate::ui_widgets::copy_text_with_toast(ui.ctx(), client.clipboard.clone());
                        client.mark_remote_clipboard_copied();
                    }
                }
            }
            if view_changed {
                self.persist();
            }
            let mut select = None;
            let mut close = None;
            ui.horizontal_wrapped(|ui| {
                for (index, client) in self.clients.iter().enumerate() {
                    let env = self.env_registry.resolve(&client.profile.environment);
                    let _ = crate::env_labels::draw_badge(ui, &env);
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
                    self.cancel_clipboard_type_request();
                    self.clipboard_notice = None;
                    if let Some(client) = self.clients.get_mut(self.selected) {
                        client.release();
                    }
                    self.selected = index;
                    self.outgoing.zeroize();
                    self.persist();
                }
            }
            if let Some(index) = close {
                self.request_close_client(index);
            }
            self.poll_clipboard_type_request(ui.ctx());
            if let Some(notice_key) = self.clipboard_notice {
                ui.colored_label(Color32::from_rgb(245, 200, 96), crate::i18n::text(notice_key));
            }
            if let Some(client) = self.clients.get_mut(self.selected) {
                let client_id = client.id;
                let is_prod = self.env_registry.is_prod(&client.profile.environment);
                let req_clip = client.show(
                    ui,
                    vault,
                    self.fit,
                    self.view_only,
                    self.clipboard_sync,
                    is_prod,
                    &mut self.outgoing,
                    agent_socket,
                );
                let canvas_focused = client.focused;
                if req_clip {
                    self.start_clipboard_type_request(ui.ctx(), client_id);
                }
                self.handle_fullscreen_keys(ui.ctx(), canvas_focused);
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
            self.cancel_clipboard_type_request();
            self.clipboard_notice = None;
            self.cert_trust.invalidate();
            self.set_fullscreen(ctx, false);
            self.pending_prod_close = None;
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
                .id(egui::Id::unique(("vnc-ssh-dialog", client.id)))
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
            self.cert_trust.show_confirm_dialog(ctx, "vnc-editor-certs");
            self.show_prod_close_confirmation(ctx);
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

#[cfg(all(windows, not(test)))]
fn read_system_clipboard_text() -> ClipboardReadOutcome {
    use windows_sys::Win32::System::{
        DataExchange::{
            CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
        },
        Memory::{GlobalLock, GlobalSize, GlobalUnlock},
    };
    const CF_UNICODETEXT: u32 = 13;

    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            // SAFETY: Guard is constructed only after OpenClipboard succeeds.
            unsafe { CloseClipboard() };
        }
    }

    let mut opened = false;
    for attempt in 0..6 {
        // SAFETY: Null HWND opens the clipboard for reading by the current task.
        if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
            opened = true;
            break;
        }
        if attempt + 1 < 6 {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    if !opened {
        return ClipboardReadOutcome::Error;
    }
    let _guard = Guard;
    // SAFETY: Clipboard is open and owned by _guard.
    if unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT) } == 0 {
        return ClipboardReadOutcome::EmptyOrNonText;
    }
    // SAFETY: Clipboard is open and CF_UNICODETEXT is available.
    let handle = unsafe { GetClipboardData(CF_UNICODETEXT) };
    if handle.is_null() {
        return ClipboardReadOutcome::EmptyOrNonText;
    }
    // SAFETY: handle is a valid global memory object returned by GetClipboardData.
    let count = (unsafe { GlobalSize(handle) } / 2).min(64 * 1024 + 1);
    // SAFETY: handle is a valid global memory object returned by GetClipboardData.
    let data = unsafe { GlobalLock(handle) }.cast::<u16>();
    if data.is_null() {
        return ClipboardReadOutcome::Error;
    }
    // SAFETY: GlobalLock succeeded and GlobalSize reported count u16 units.
    let units = unsafe { std::slice::from_raw_parts(data, count) };
    let end = units.iter().position(|&unit| unit == 0).unwrap_or(units.len());
    let text = String::from_utf16(&units[..end]).ok();
    // SAFETY: Balances GlobalLock above.
    unsafe { GlobalUnlock(handle) };
    match text {
        Some(value) if !value.is_empty() => ClipboardReadOutcome::Text(value),
        Some(_) => ClipboardReadOutcome::EmptyOrNonText,
        None => ClipboardReadOutcome::Error,
    }
}

#[cfg(all(not(windows), not(test)))]
fn read_system_clipboard_text() -> ClipboardReadOutcome {
    use std::io::Read;
    use std::process::{Command, Stdio};

    let candidates: &[(&str, &[&str])] = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        &[
            ("wl-paste", &["--no-newline", "--type", "text/plain"]),
            ("xclip", &["-o", "-selection", "clipboard"]),
        ]
    } else {
        &[
            ("xclip", &["-o", "-selection", "clipboard"]),
            ("wl-paste", &["--no-newline", "--type", "text/plain"]),
        ]
    };
    let mut ran_any = false;
    for &(program, args) in candidates {
        let Ok(mut child) = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        else {
            continue;
        };
        ran_any = true;
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            continue;
        };
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let res = stdout
                .take((64 * 1024 + 1) as u64)
                .read_to_end(&mut buf)
                .map(|_| buf);
            let _ = tx.send(res);
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(1500);
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        let Some(status) = status else {
            continue;
        };
        if !status.success() {
            return ClipboardReadOutcome::EmptyOrNonText;
        }
        if let Ok(Ok(bytes)) = rx.recv_timeout(std::time::Duration::from_millis(200)) {
            if let Ok(text) = String::from_utf8(bytes) {
                return if text.is_empty() {
                    ClipboardReadOutcome::EmptyOrNonText
                } else {
                    ClipboardReadOutcome::Text(text)
                };
            }
        }
    }
    if ran_any {
        ClipboardReadOutcome::EmptyOrNonText
    } else {
        ClipboardReadOutcome::Error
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


