use crate::storage;
use anyhow::{bail, Context, Result};
use ironrdp_client::{
    config::{ClipboardPolicy, ClipboardType, Config, ConfigBuilder, Destination, TransportKind},
    output_channel::output_channel,
    rdp::{RdpClient, RdpInputEvent, RdpInputSender, RdpOutputEvent},
};
use ironrdp_pdu::{
    gcc::ConnectionType,
    input::fast_path::{FastPathInputEvent, KeyboardFlags},
    rdp::{capability_sets::MajorPlatformType, client_info::PerformanceFlags},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::OpenOptions,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

fn check_rdp_auth_network_gate(host: &str) -> std::result::Result<(), &'static str> {
    crate::network_proxy::require_direct_transport(host, "RDP")
        .map_err(|_| crate::i18n::text("msg.ab74e0d4bb0aac94"))
}

fn install_auth_network_gate() {
    static INSTALL: std::sync::Once = std::sync::Once::new();
    INSTALL.call_once(|| {
        ironrdp_client::rdp::install_qzartec_auth_network_gate(check_rdp_auth_network_gate);
    });
}

pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
pub(crate) const CLIENT_BUILD: u32 = 1000;
pub const DESKTOP_SCALES: [u32; 9] = [100, 125, 150, 175, 200, 250, 300, 400, 500];

fn load_color_depth<'de, D: serde::Deserializer<'de>>(de: D) -> std::result::Result<u32, D::Error> {
    Ok(normalize_color_depth(u32::deserialize(de)?))
}

fn default_color_depth() -> u32 {
    32
}

fn normalize_color_depth(value: u32) -> u32 {
    match value {
        24 => default_color_depth(),
        value => value,
    }
}

fn load_scale<'de, D: serde::Deserializer<'de>>(de: D) -> std::result::Result<u32, D::Error> {
    Ok(nearest_scale(u32::deserialize(de)?))
}

fn nearest_scale(value: u32) -> u32 {
    DESKTOP_SCALES
        .into_iter()
        .min_by_key(|scale| scale.abs_diff(value))
        .unwrap_or(100)
}

#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum GatewayMode {
    #[default]
    Disabled,
    Always,
    Detect,
}
#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum Link {
    #[default]
    Adaptive,
    Fast,
    Slow,
}
#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum AudioQuality {
    #[default]
    Dynamic,
    Medium,
    High,
}
#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum CredentialGuard {
    #[default]
    Disabled,
    Negotiate,
    Kerberos,
    Ntlm,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Folder {
    pub path: String,
    pub read_only: bool,
}

fn one() -> u8 {
    1
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoteApp {
    pub program: String,
    pub arguments: String,
    pub directory: String,
}

impl RemoteApp {
    pub fn validate(&self) -> Result<()> {
        if self.program.trim().is_empty()
            || [
                (&self.program, 260),
                (&self.directory, 260),
                (&self.arguments, 8000),
            ]
            .into_iter()
            .any(|(value, max)| {
                value.encode_utf16().count() > max || value.chars().any(char::is_control)
            })
        {
            bail!(RdpText("msg.d320862cd927bc48"));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardDirection {
    #[default]
    Both,
    ToServer,
    FromServer,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClipboardSettings {
    pub direction: ClipboardDirection,
    pub text: bool,
    pub images: bool,
    pub files: bool,
}

impl Default for ClipboardSettings {
    fn default() -> Self {
        Self {
            direction: ClipboardDirection::Both,
            text: true,
            images: true,
            files: true,
        }
    }
}

impl ClipboardSettings {
    fn policy(self) -> ClipboardPolicy {
        ClipboardPolicy {
            to_server: self.direction != ClipboardDirection::FromServer,
            from_server: self.direction != ClipboardDirection::ToServer,
            text: self.text,
            images: self.images,
            files: self.files,
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub name: String,
    pub group: String,
    #[serde(default)]
    pub environment: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_id: Option<String>,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub domain: String,
    pub width: u16,
    pub height: u16,
    #[serde(deserialize_with = "load_scale")]
    pub scale: u32,
    pub nla: bool,
    pub fullscreen_shortcuts: bool,
    pub relative_mouse: bool,
    pub digitizer_input: bool,
    pub clipboard: bool,
    pub clipboard_settings: ClipboardSettings,
    pub sound: bool,
    pub sound_on_server: bool,
    pub audio_quality: AudioQuality,
    pub microphone: bool,
    pub graphics_pipeline: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub persistent_graphics_cache: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub classic_glyphs: bool,
    pub administrative: bool,
    pub reconnect_attempts: u32,
    pub gateway_mode: GatewayMode,
    pub gateway_endpoint: String,
    pub gateway_same_account: bool,
    pub gateway_username: String,
    pub gateway_domain: String,
    pub gateway_rpch: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gateway_smartcard_fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ssh_forward_port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vmconnect: Option<crate::rdp_vmconnect::VmConnectProfile>,
    pub shared_folder: String,
    #[serde(default)]
    pub shared_folder_read_only: bool,
    #[serde(default)]
    pub extra_folders: Vec<Folder>,
    pub drive_letters: Vec<char>,
    #[serde(default)]
    pub printer: bool,
    pub printer_queue: String,
    pub printer_driver: String,
    #[serde(default)]
    pub ports: bool,
    #[serde(default)]
    pub port_names: Option<String>,
    pub all_ports: bool,
    #[serde(default)]
    pub smartcard: bool,
    pub smartcard_login: bool,
    pub smartcard_fingerprint: String,
    pub link: Link,
    #[serde(deserialize_with = "load_color_depth")]
    pub color_depth: u32,
    pub lossy: bool,
    #[serde(default = "one")]
    pub monitor_columns: u8,
    #[serde(default = "one")]
    pub monitor_rows: u8,
    pub local_monitors: Vec<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub all_local_monitors: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary_local_monitor: Option<String>,
    #[serde(default)]
    pub alternate_shell: String,
    #[serde(default)]
    pub work_dir: String,
    pub remote_app: Option<RemoteApp>,
    #[serde(default)]
    pub keyboard_layout: u32,
    pub wallpaper: bool,
    pub themes: bool,
    pub font_smoothing: bool,
    pub composition: bool,
    pub window_drag: bool,
    pub menu_animations: bool,
    pub credential_guard: CredentialGuard,
    pub client_name: String,
    pub load_balance_info: String,
    pub keepalive_seconds: u32,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub force_slow_path_input: bool,
    pub compatibility: bool,
    pub bulk_compression: bool,
    pub prefer_udp: bool,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            name: crate::i18n::text("msg.97c6e4a76258a6f0").into(),
            group: String::new(),
            environment: String::new(),
            credential_id: None,
            host: String::new(),
            port: 3389,
            username: String::new(),
            domain: String::new(),
            width: 1920,
            height: 1080,
            scale: 100,
            nla: true,
            fullscreen_shortcuts: false,
            relative_mouse: false,
            digitizer_input: false,
            clipboard: true,
            clipboard_settings: ClipboardSettings::default(),
            sound: false,
            sound_on_server: false,
            audio_quality: AudioQuality::Dynamic,
            microphone: false,
            graphics_pipeline: false,
            persistent_graphics_cache: false,
            classic_glyphs: false,
            administrative: false,
            reconnect_attempts: 8,
            gateway_mode: GatewayMode::Disabled,
            gateway_endpoint: String::new(),
            gateway_same_account: true,
            gateway_username: String::new(),
            gateway_domain: String::new(),
            gateway_rpch: false,
            gateway_smartcard_fingerprint: None,
            ssh_forward_port: None,
            vmconnect: None,
            shared_folder: String::new(),
            link: Link::Adaptive,
            color_depth: default_color_depth(),
            lossy: false,
            shared_folder_read_only: false,
            extra_folders: Vec::new(),
            drive_letters: Vec::new(),
            printer: false,
            printer_queue: String::new(),
            printer_driver: String::new(),
            ports: false,
            port_names: Some(String::new()),
            all_ports: false,
            smartcard: false,
            smartcard_login: false,
            smartcard_fingerprint: String::new(),
            monitor_columns: 1,
            monitor_rows: 1,
            local_monitors: Vec::new(),
            all_local_monitors: false,
            primary_local_monitor: None,
            alternate_shell: String::new(),
            work_dir: String::new(),
            remote_app: None,
            keyboard_layout: 0,
            wallpaper: true,
            themes: true,
            font_smoothing: true,
            composition: true,
            window_drag: true,
            menu_animations: true,
            credential_guard: CredentialGuard::Disabled,
            client_name: "QUASAR".into(),
            load_balance_info: String::new(),
            keepalive_seconds: 0,
            force_slow_path_input: false,
            compatibility: false,
            bulk_compression: true,
            prefer_udp: false,
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct SavedProfile {
    #[serde(default = "default_color_depth")]
    color_depth: u32,
    #[serde(flatten)]
    profile: Profile,
}

impl SavedProfile {
    pub(crate) fn into_profile(self) -> (Profile, bool) {
        let mut profile = self.profile;
        let normalized = normalize_color_depth(self.color_depth);
        profile.color_depth = normalized;
        (profile, normalized != self.color_depth)
    }
}

impl Profile {
    pub fn validate_import(&self) -> Result<()> {
        self.validate_settings(false)
    }


    pub(crate) fn manual_location_available(&self) -> bool {
        self.nla && self.vmconnect.is_none() && self.remote_app.is_none()
            && self.gateway_mode == GatewayMode::Disabled
            && self.ssh_forward_port.is_none()
    }

    pub fn clipboard_enabled(&self) -> bool {
        let settings = self.clipboard_settings;
        self.clipboard && (settings.text || settings.images || settings.files)
    }

    pub fn allows_clipboard_text_fallback(&self) -> bool {
        !self.clipboard
            || (self.clipboard_settings.text
                && self.clipboard_settings.direction != ClipboardDirection::FromServer)
    }

    pub fn has_clipboard_restrictions(&self) -> bool {
        self.clipboard && self.clipboard_settings != ClipboardSettings::default()
    }

    pub fn validate(&self) -> Result<()> {
        self.validate_settings(true)
    }

    pub fn can_disable_nla(&self) -> bool {
        self.vmconnect.is_none()
            && !self.smartcard_login
            && self.credential_guard == CredentialGuard::Disabled
    }

    fn validate_settings(&self, require_username: bool) -> Result<()> {
        if self.host.trim().is_empty()
            || self
                .host
                .chars()
                .any(|c| c.is_whitespace() || c.is_control())
            || self.port == 0
        {
            bail!(RdpText("msg.760ffefde84f63ed"));
        }
        if self.width < 200
            || self.height < 200
            || self.width as usize * self.height as usize > 64 * 1024 * 1024
        {
            bail!(RdpText("msg.a319729e24f8e28a"));
        }
        if !DESKTOP_SCALES.contains(&self.scale) {
            bail!(RdpText("msg.b56725c76356f335"));
        }
        if require_username
            && self.vmconnect.is_none()
            && (self.nla
                || (self.gateway_mode != GatewayMode::Disabled && self.gateway_same_account))
            && self.username.trim().is_empty()
        {
            if self.nla {
                bail!(RdpText("msg.e957b555d568d18f"));
            }
            bail!(RdpText("msg.bf1a6f9f1807ced8"));
        }
        if self.vmconnect.is_some()
            && (!cfg!(windows)
                || !self.host.eq_ignore_ascii_case("localhost")
                || (!cfg!(test) && self.port != crate::rdp_vmconnect::VMCONNECT_PORT)
                || !self.nla
                || self.gateway_mode != GatewayMode::Disabled
                || self.ssh_forward_port.is_some()
                || self.credential_guard != CredentialGuard::Disabled
                || self.smartcard_login
                || self.remote_app.is_some()
                || !self.load_balance_info.is_empty())
        {
            bail!(RdpText("msg.178c28483f0a2dcf"));
        }
        if self.smartcard_login {
            if !cfg!(windows) || !self.nla || self.credential_guard != CredentialGuard::Disabled {
                bail!(RdpText("msg.3feacde3a89db959"));
            }
            if !self.smartcard {
                bail!(RdpText("msg.c917a8951f1b8ca2"));
            }
            if self.gateway_mode != GatewayMode::Disabled && self.gateway_same_account && self.gateway_rpch {
                bail!(RdpText("msg.43d0eb259e0cee6a"));
            }
            if self.smartcard_upn().is_none() {
                bail!(RdpText("msg.35c7c1cf548638e0"));
            }
            if self.smartcard_hash().is_none() {
                bail!(RdpText("msg.4f302e0c31313538"));
            }
        }
        if self.gateway_smartcard_fingerprint.is_some() {
            if !self.can_select_gateway_smartcard() {
                bail!(RdpText("msg.08a2a7755d5b1d35"));
            }
            if self.gateway_smartcard_upn().is_none() {
                bail!(RdpText("msg.9986a5a644fb57f4"));
            }
            if self.gateway_smartcard_hash().is_none() {
                bail!(RdpText("msg.bcd468c31deaaa98"));
            }
        }
        if self.gateway_mode != GatewayMode::Disabled {
            if self.gateway_endpoint.trim().is_empty() {
                bail!(RdpText("msg.910abfa221a84515"));
            }
            if parse_gateway_authority(&self.gateway_endpoint).is_none() {
                bail!(RdpText("msg.622988863f32c7a7"));
            }
            if require_username
                && !self.gateway_same_account
                && !self.uses_gateway_smartcard()
                && self.gateway_username.trim().is_empty()
            {
                bail!(RdpText("msg.bf1a6f9f1807ced8"));
            }
        }
        if let Some(port) = self.ssh_forward_port {
            if port == 0 {
                bail!(RdpText("msg.23f5cc01a6a224ec"));
            }
            if self.gateway_mode != GatewayMode::Disabled {
                bail!(RdpText("msg.ec995af3dca1434b"));
            }
        }
        if ![16, 32].contains(&self.color_depth) {
            bail!(RdpText("msg.b364dc254234f1ef"));
        }
        if self.credential_guard != CredentialGuard::Disabled && !self.nla {
            bail!(RdpText("msg.c1889f06dcc13d4e"));
        }
        if self.credential_guard != CredentialGuard::Disabled
            && self.gateway_mode != GatewayMode::Disabled
        {
            bail!(RdpText("msg.7b1a9111d054bd0a"));
        }
        if self.credential_guard != CredentialGuard::Disabled && !self.load_balance_info.is_empty()
        {
            bail!(RdpText("msg.7b1a9111d054bd0a"));
        }
        if self.load_balance_info.len() > ironrdp_pdu::nego::MAX_ROUTING_TOKEN_LENGTH
            || self
                .load_balance_info
                .bytes()
                .any(|byte| !matches!(byte, b' '..=b'~'))
        {
            bail!(RdpText("msg.7b9f612f60f251b9"));
        }
        if self.client_name.trim().is_empty()
            || self.client_name.encode_utf16().count() > 15
            || self.client_name.chars().any(char::is_control)
        {
            bail!(RdpText("msg.32dc5af1eb87e1a9"));
        }
        if self.extra_folders.len() > 8 {
            bail!(RdpText("msg.fe7b13e700dda188"));
        }
        #[cfg(windows)]
        {
            if self.drive_letters.len() > 26
                || self
                    .drive_letters
                    .iter()
                    .any(|letter| !letter.is_ascii_uppercase())
            {
                bail!(RdpText("msg.374ec27f31054a76"));
            }
            if self.printer
                && [&self.printer_queue, &self.printer_driver]
                    .into_iter()
                    .any(|value| {
                        value.encode_utf16().count() > 255 || value.chars().any(char::is_control)
                    })
            {
                bail!(RdpText("msg.cc0b5b44438c8322"));
            }
            if self.ports && !self.redirects_all_ports() {
                if let Some(names) = &self.port_names {
                    parse_port_names(names)?;
                }
            }
        }
        if !(1..=4).contains(&self.monitor_columns) || !(1..=4).contains(&self.monitor_rows) {
            bail!(RdpText("msg.33728d57c9eff7c8"));
        }
        let (width, height) = (u32::from(self.width), u32::from(self.height));
        let total_width = width * u32::from(self.monitor_columns);
        let total_height = height * u32::from(self.monitor_rows);
        if !self.uses_local_monitors()
            && (total_width > 16384
                || total_height > 16384
                || u64::from(total_width) * u64::from(total_height) > 64 * 1024 * 1024)
        {
            bail!(RdpText("msg.3fa81e093701a7e1"));
        }
        if let Some(app) = &self.remote_app {
            app.validate()?;
        } else {
            if self.alternate_shell.chars().count() > 512
                || self.alternate_shell.chars().any(char::is_control)
            {
                bail!(RdpText("msg.faf799e8285b7d1a"));
            }
            if self.work_dir.chars().count() > 512 || self.work_dir.chars().any(char::is_control) {
                bail!(RdpText("msg.945c37a9e0b91deb"));
            }
        }
        Ok(())
    }

    pub fn desktop_width(&self) -> u16 {
        self.width.saturating_mul(u16::from(self.monitor_columns))
    }
    pub fn desktop_height(&self) -> u16 {
        self.height.saturating_mul(u16::from(self.monitor_rows))
    }
    pub fn uses_local_monitors(&self) -> bool {
        self.all_local_monitors || !self.local_monitors.is_empty()
    }

    pub fn uses_virtual_monitor_grid(&self) -> bool {
        !self.uses_local_monitors() && (self.monitor_columns > 1 || self.monitor_rows > 1)
    }

    pub(crate) fn digitizer_enabled(&self) -> bool {
        cfg!(any(windows, target_os = "linux"))
            && self.digitizer_input
            && !self.compatibility
            && self.remote_app.is_none()
            && self.vmconnect.is_none()
    }

    pub(crate) fn relative_mouse_enabled(&self) -> bool {
        cfg!(any(windows, target_os = "linux"))
            && self.relative_mouse
            && !self.compatibility
            && self.remote_app.is_none()
            && self.vmconnect.is_none()
    }

    pub fn graphics_pipeline_enabled(&self) -> bool {
        !self.compatibility && (self.graphics_pipeline || self.remote_app.is_some())
    }

    pub fn graphics_cache_available(&self) -> bool {
        self.graphics_pipeline_enabled() && self.load_balance_info.trim().is_empty()
    }

    pub fn classic_glyphs_available(&self) -> bool {
        self.color_depth == 32 && !self.graphics_pipeline_enabled() && self.remote_app.is_none()
    }

    fn graphics_cache_path(&self) -> Option<std::path::PathBuf> {
        if !self.persistent_graphics_cache || !self.graphics_cache_available() {
            return None;
        }
        let profile = crate::storage::path("").ok()?;
        let mut scope = Sha256::new();
        scope.update(profile.as_os_str().as_encoded_bytes());
        scope.update([0]);
        let settings = serde_json::to_vec(&(
            self.credential_key(),
            self.gateway_mode,
            self.gateway_rpch,
            self.nla,
            self.credential_guard,
            self.smartcard_login,
            self.smartcard_fingerprint.as_str(),
            self.administrative,
            self.remote_app.as_ref(),
            self.vmconnect.as_ref(),
        )).ok()?;
        scope.update(settings);
        let filename = format!("{:x}.bin", scope.finalize());

        Some(profile.join("rdp-egfx-v1").join(filename))
    }

    pub fn allow_udp_sideband(&self) -> bool {
        self.prefer_udp
            && !self.compatibility
            && self.gateway_mode == GatewayMode::Disabled
            && self.ssh_forward_port.is_none()
            && self.vmconnect.is_none()
    }

    pub fn uses_global_proxy(&self) -> bool {
        if self.vmconnect.is_some() || self.ssh_forward_port.is_some() {
            return false;
        }
        if self.gateway_mode != GatewayMode::Always
            && crate::network_proxy::connection_uses_proxy(normalize_host_literal(&self.host))
        {
            return true;
        }
        if self.gateway_mode != GatewayMode::Disabled {
            let gw_host = parse_gateway_authority(&self.gateway_endpoint)
                .map(|(host, _)| host)
                .unwrap_or_else(|| normalize_host_literal(&self.gateway_endpoint).to_owned());
            if !gw_host.is_empty() && crate::network_proxy::connection_uses_proxy(&gw_host) {
                return true;
            }
        }
        false
    }

    pub(crate) fn requires_password(&self) -> bool {
        self.vmconnect.is_none()
            && !self.smartcard_login
            && (self.nla
                || (self.gateway_mode != GatewayMode::Disabled && self.gateway_same_account))
    }

    pub(crate) fn requires_gateway_password(&self) -> bool {
        self.gateway_mode != GatewayMode::Disabled
            && !self.gateway_same_account
            && !self.uses_gateway_smartcard()
    }

    pub(crate) fn uses_vault_password(&self) -> bool {
        self.vmconnect.is_none() && (!self.smartcard_login || self.requires_gateway_password())
    }

    pub(crate) fn needs_credentials_prompt(&self, credentials: &crate::vault_types::Credentials) -> bool {
        self.smartcard_login
            || self.uses_gateway_smartcard()
            || (self.requires_password() && credentials.password.is_empty())
            || (self.requires_gateway_password() && credentials.gateway_password.is_empty())
    }

    pub fn physical_size(&self) -> (u32, u32) {
        let millimeters = |pixels| (u32::from(pixels) * 254 / 960).clamp(10, 10_000);
        (millimeters(self.width), millimeters(self.height))
    }

    fn device_scale(scale: u32) -> u32 {
        match scale {
            100..=125 => 100,
            150..=175 => 140,
            _ => 180,
        }
    }

    pub fn monitor_layout(&self) -> Result<ironrdp_pdu::gcc::ClientMonitorData> {
        self.validate()?;
        let columns = i32::from(self.monitor_columns);
        let rows = i32::from(self.monitor_rows);
        let (width, height) = (i32::from(self.width), i32::from(self.height));
        let mut monitors = Vec::with_capacity((columns * rows) as usize);
        for row in 0..rows {
            for column in 0..columns {
                let left = column * width;
                let top = row * height;
                monitors.push(ironrdp_pdu::gcc::Monitor {
                    left,
                    top,
                    right: left + width - 1,
                    bottom: top + height - 1,
                    flags: if left == 0 && top == 0 {
                        ironrdp_pdu::gcc::MonitorFlags::PRIMARY
                    } else {
                        ironrdp_pdu::gcc::MonitorFlags::empty()
                    },
                });
            }
        }
        Ok(ironrdp_pdu::gcc::ClientMonitorData { monitors })
    }

    pub fn folders(&self) -> impl Iterator<Item = (&str, bool)> + '_ {
        std::iter::once((self.shared_folder.trim(), self.shared_folder_read_only))
            .filter(|(path, _)| !path.is_empty())
            .chain(
                self.extra_folders
                    .iter()
                    .map(|folder| (folder.path.trim(), folder.read_only))
                    .filter(|(path, _)| !path.is_empty()),
            )
    }

    pub fn folder_name(index: usize) -> String {
        if index == 0 {
            "QUASAR".into()
        } else {
            format!("QUASAR {}", index + 1)
        }
    }

    fn smartcard_upn(&self) -> Option<String> {
        Self::card_upn(&self.username, &self.domain)
    }

    pub(crate) fn can_select_gateway_smartcard(&self) -> bool {
        cfg!(windows)
            && self.gateway_mode != GatewayMode::Disabled
            && !self.gateway_same_account
            && !self.gateway_rpch
            && self.ssh_forward_port.is_none()
            && self.vmconnect.is_none()
    }

    pub(crate) fn uses_gateway_smartcard(&self) -> bool {
        self.gateway_smartcard_fingerprint.is_some()
    }

    fn gateway_smartcard_upn(&self) -> Option<String> {
        Self::card_upn(&self.gateway_username, &self.gateway_domain)
    }

    fn card_upn(username: &str, domain: &str) -> Option<String> {
        let username = username.trim();
        let upn = if username.contains('@') {
            username.to_owned()
        } else {
            format!("{username}@{}", domain.trim())
        };
        let (name, realm) = upn.split_once('@')?;
        (!name.is_empty() && !realm.is_empty() && !realm.contains('@')
            && !upn.chars().any(|ch| ch.is_control() || ch.is_whitespace() || matches!(ch, '\\' | '/'))
            && upn.encode_utf16().count() < 1024).then_some(upn)
    }

    fn smartcard_hash(&self) -> Option<String> {
        Self::card_hash(&self.smartcard_fingerprint)
    }

    fn gateway_smartcard_hash(&self) -> Option<String> {
        Self::card_hash(self.gateway_smartcard_fingerprint.as_deref()?)
    }

    fn card_hash(fingerprint: &str) -> Option<String> {
        let hash: String = fingerprint.chars()
            .filter(|ch| !ch.is_ascii_whitespace() && *ch != ':')
            .collect();
        (hash.is_empty() || (hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())))
            .then_some(hash)
    }

    pub fn rdpdr_enabled(&self) -> bool {
        #[cfg(windows)]
        return self.folders().next().is_some()
            || !self.drive_letters.is_empty()
            || self.printer
            || self.smartcard
            || (self.ports
                && (self.redirects_all_ports()
                    || self
                        .port_names
                        .as_ref()
                        .is_some_and(|names| !names.trim().is_empty())));
        #[cfg(target_os = "linux")]
        return self.folders().next().is_some();
        #[cfg(not(any(windows, target_os = "linux")))]
        false
    }

    #[cfg(windows)]
    pub fn redirects_all_ports(&self) -> bool {
        self.all_ports || self.port_names.is_none()
    }

    pub(crate) fn named_credential_id(&self) -> Option<&str> {
        self.credential_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
    }

    pub(crate) fn effective_vault_key(&self) -> String {
        match self.named_credential_id() {
            Some(id) => crate::vault_types::named_credential_key(id),
            None => self.credential_key(),
        }
    }

    pub fn credential_key(&self) -> String {
        let gateway_username =
            if self.gateway_mode != GatewayMode::Disabled && !self.gateway_same_account {
                self.gateway_login()
            } else {
                self.gateway_username.clone()
            };
        let bytes = serde_json::to_vec(&(
            "rdp",
            &self.host,
            self.port,
            &self.username,
            &self.domain,
            &self.gateway_endpoint,
            &gateway_username,
            self.gateway_same_account,
        ))
        .unwrap_or_default();
        let mut key = Sha256::new();
        key.update(bytes);
        if let Some(fingerprint) = &self.gateway_smartcard_fingerprint {
            let role = serde_json::to_vec(&(
                "gateway-smartcard",
                self.gateway_smartcard_upn().unwrap_or_default().to_lowercase(),
                Self::card_hash(fingerprint).unwrap_or_else(|| fingerprint.clone()).to_ascii_lowercase(),
            )).unwrap_or_default();
            key.update([0]);
            key.update(role);
        }
        format!("{:x}", key.finalize())
    }

    fn gateway_login(&self) -> String {
        let (user, domain) = if self.gateway_same_account {
            (&self.username, &self.domain)
        } else {
            (&self.gateway_username, &self.gateway_domain)
        };
        if domain.is_empty() || user.contains(['\\', '@']) {
            user.clone()
        } else {
            format!("{domain}\\{user}")
        }
    }
}

#[cfg(any(windows, target_os = "linux"))]
pub struct LocalMonitor {
    pub name: String,
    pub width: u16,
    pub height: u16,
    pub(crate) rdp_id: Option<u32>,
    left: i32,
    top: i32,
    primary: bool,
    attributes: ironrdp_pdu::gcc::ExtendedMonitorInfo,
}

pub(crate) fn parse_gateway_authority(raw: &str) -> Option<(String, u16)> {
    if raw.chars().any(char::is_control) {
        return None;
    }
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || !trimmed.is_ascii()
        || trimmed.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(c, '/' | '?' | '#' | '@' | '\\')
        })
    {
        return None;
    }
    let (host, port) = if let Some(rest) = trimmed.strip_prefix('[') {
        let (inner, suffix) = rest.split_once(']')?;
        if inner.parse::<std::net::Ipv6Addr>().is_err() {
            return None;
        }
        let port = if suffix.is_empty() {
            443
        } else {
            let port_str = suffix.strip_prefix(':')?;
            if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let port = port_str.parse::<u16>().ok()?;
            if port == 0 {
                return None;
            }
            port
        };
        (inner.to_owned(), port)
    } else if let Some((h, p)) = trimmed.split_once(':') {
        if h.is_empty()
            || h.contains([':', '[', ']'])
            || p.is_empty()
            || !p.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let port = p.parse::<u16>().ok()?;
        if port == 0 {
            return None;
        }
        (h.to_owned(), port)
    } else {
        if trimmed.contains(['[', ']']) {
            return None;
        }
        (trimmed.to_owned(), 443)
    };
    let parsed = url::Url::parse(&format!("https://{trimmed}")).ok()?;
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.path() != "/"
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || parsed.host_str().is_none()
    {
        return None;
    }
    Some((host, port))
}

pub(crate) fn normalize_host_literal(host: &str) -> &str {
    let trimmed = host.trim();
    if let Some(inner) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        if inner.parse::<std::net::Ipv6Addr>().is_ok() {
            return inner;
        }
    }
    trimmed
}

pub(crate) fn format_host_port(host: &str, port: u16) -> String {
    let bare = normalize_host_literal(host);
    if bare.parse::<std::net::Ipv6Addr>().is_ok() {
        format!("[{bare}]:{port}")
    } else {
        format!("{bare}:{port}")
    }
}

#[allow(dead_code)]
fn parse_xrandr_geometry(geom: &str) -> Option<(u16, u16, i32, i32)> {
    let (w_str, after_x) = geom.split_once('x')?;
    let first_sign = after_x.find(['+', '-'])?;
    let h_str = &after_x[..first_sign];
    let xy = &after_x[first_sign..];
    let second_rel = xy[1..].find(['+', '-'])?;
    let second_sign = 1 + second_rel;
    let x_str = &xy[..second_sign];
    let y_str = &xy[second_sign..];
    let width = w_str.parse::<u16>().ok()?;
    let height = h_str.parse::<u16>().ok()?;
    let left = x_str.parse::<i32>().ok()?;
    let top = y_str.parse::<i32>().ok()?;
    if width == 0 || height == 0 {
        return None;
    }
    Some((width, height, left, top))
}

#[allow(dead_code)]
fn parse_xrandr_monitors(output: &str) -> Vec<LocalMonitor> {
    use ironrdp_pdu::gcc::{ExtendedMonitorInfo, MonitorOrientation};

    let mut entries = Vec::new();
    for line in output.lines() {
        let mut tokens = line.split_whitespace();
        let Some(name) = tokens.next() else {
            continue;
        };
        if tokens.next() != Some("connected") {
            continue;
        }
        let rest: Vec<&str> = tokens.collect();
        let primary = rest.first().copied() == Some("primary");
        let Some((width, height, left, top)) = rest.iter().copied().find_map(|tok| {
            if tok.as_bytes().first().is_some_and(u8::is_ascii_digit) {
                parse_xrandr_geometry(tok)
            } else {
                None
            }
        }) else {
            continue;
        };
        let mut phys_w = 0u32;
        let mut phys_h = 0u32;
        for win in rest.windows(3) {
            if win[1] == "x" {
                if let (Some(mw), Some(mh)) = (
                    win[0].strip_suffix("mm").and_then(|s| s.parse::<u32>().ok()),
                    win[2].strip_suffix("mm").and_then(|s| s.parse::<u32>().ok()),
                ) {
                    phys_w = mw;
                    phys_h = mh;
                }
            }
        }
        let physical_size = |measured: u32, pixels: u16| match measured {
            10..=10_000 => measured,
            _ => (u32::from(pixels) * 254 / 960).clamp(10, 10_000),
        };
        let orientation = if width < height {
            MonitorOrientation::Portrait
        } else {
            MonitorOrientation::Landscape
        };
        let rdp_id = Some(entries.len() as u32);
        entries.push(LocalMonitor {
            name: name.to_owned(),
            width,
            height,
            rdp_id,
            left,
            top,
            primary,
            attributes: ExtendedMonitorInfo {
                physical_width: physical_size(phys_w, width),
                physical_height: physical_size(phys_h, height),
                orientation,
                desktop_scale_factor: 100,
                device_scale_factor: Profile::device_scale(100),
            },
        });
    }
    entries.sort_by_key(|monitor| (!monitor.primary, monitor.left, monitor.top));
    entries
}

#[cfg(target_os = "linux")]
pub fn local_monitors() -> Vec<LocalMonitor> {
    let Ok(output) = std::process::Command::new("xrandr")
        .env("LC_ALL", "C")
        .arg("--query")
        .stdin(std::process::Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    parse_xrandr_monitors(&String::from_utf8_lossy(&output.stdout))
}

#[cfg(windows)]
pub fn local_monitors() -> Vec<LocalMonitor> {
    use ironrdp_pdu::gcc::{ExtendedMonitorInfo, MonitorOrientation};
    use windows_sys::Win32::{
        Foundation::{BOOL, LPARAM, RECT},
        Graphics::Gdi::*,
        UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
    };

    unsafe extern "system" fn enumerate(
        handle: HMONITOR,
        _: HDC,
        _: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        unsafe {
            let mut info: MONITORINFOEXW = std::mem::zeroed();
            info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
            if GetMonitorInfoW(handle, &mut info.monitorInfo) == 0 {
                return 1;
            }
            let rect = info.monitorInfo.rcMonitor;
            let (Ok(width), Ok(height)) = (
                u16::try_from(rect.right - rect.left),
                u16::try_from(rect.bottom - rect.top),
            ) else {
                return 1;
            };
            if width == 0 || height == 0 {
                return 1;
            }
            let mut mode: DEVMODEW = std::mem::zeroed();
            mode.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
            let orientation =
                if EnumDisplaySettingsW(info.szDevice.as_ptr(), ENUM_CURRENT_SETTINGS, &mut mode)
                    != 0
                {
                    match mode.Anonymous1.Anonymous2.dmDisplayOrientation {
                        DMDO_90 => MonitorOrientation::Portrait,
                        DMDO_180 => MonitorOrientation::LandscapeFlipped,
                        DMDO_270 => MonitorOrientation::PortraitFlipped,
                        _ => MonitorOrientation::Landscape,
                    }
                } else if width < height {
                    MonitorOrientation::Portrait
                } else {
                    MonitorOrientation::Landscape
                };
            let mut dpi_x = 96;
            let mut dpi_y = 96;
            if GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) < 0 {
                dpi_x = 96;
            }
            let scale = nearest_scale(dpi_x.saturating_mul(100) / 96);
            let physical_size = |measured, pixels| match measured {
                10..=10_000 => measured as u32,
                _ => (u32::from(pixels) * 254 / 960).clamp(10, 10_000),
            };
            let display: Vec<u16> = "DISPLAY\0".encode_utf16().collect();
            let dc = CreateICW(
                display.as_ptr(),
                info.szDevice.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
            );
            let (mw, mh) = if dc.is_null() {
                (0, 0)
            } else {
                let size = (
                    GetDeviceCaps(dc, HORZSIZE as i32),
                    GetDeviceCaps(dc, VERTSIZE as i32),
                );
                DeleteDC(dc);
                size
            };
            let entries = &mut *(data as *mut Vec<LocalMonitor>);
            entries.push(LocalMonitor {
                name: String::from_utf16_lossy(
                    info.szDevice
                        .split(|unit| *unit == 0)
                        .next()
                        .unwrap_or_default(),
                ),
                width,
                height,
                rdp_id: None,
                left: rect.left,
                top: rect.top,
                primary: info.monitorInfo.dwFlags & 1 != 0,
                attributes: ExtendedMonitorInfo {
                    physical_width: physical_size(mw, width),
                    physical_height: physical_size(mh, height),
                    orientation,
                    desktop_scale_factor: scale,
                    device_scale_factor: Profile::device_scale(scale),
                },
            });
            1
        }
    }

    let mut entries: Vec<LocalMonitor> = Vec::new();
    unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(enumerate),
            (&mut entries as *mut Vec<LocalMonitor>) as LPARAM,
        )
    };
    for index in 0.. {
        let mut device = DISPLAY_DEVICEW {
            cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
            ..unsafe { std::mem::zeroed() }
        };
        if unsafe { EnumDisplayDevicesW(std::ptr::null(), index, &mut device, 0) } == 0 {
            break;
        }
        if device.StateFlags & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP == 0 {
            continue;
        }
        let name = String::from_utf16_lossy(
            device.DeviceName.split(|unit| *unit == 0).next().unwrap_or_default()
        );
        if let Some(monitor) = entries.iter_mut().find(|entry| entry.name == name) {
            let dc = unsafe {
                CreateDCW(device.DeviceName.as_ptr(), device.DeviceName.as_ptr(), std::ptr::null(), std::ptr::null())
            };
            if !dc.is_null() {
                unsafe { DeleteDC(dc) };
                monitor.rdp_id = Some(index);
            }
        }
    }
    entries.sort_by_key(|monitor| (!monitor.primary, monitor.left, monitor.top));
    entries
}

#[cfg(any(windows, target_os = "linux"))]
pub(crate) fn local_monitor_names(ids: &[u32], available: Vec<LocalMonitor>) -> Option<Vec<String>> {
    let names = ids.iter()
        .map(|id| available.iter().find(|monitor| monitor.rdp_id == Some(*id)).map(|monitor| monitor.name.clone()))
        .collect::<Option<Vec<_>>>()?;
    let profile = Profile {
        local_monitors: names,
        ..Profile::default()
    };
    profile_local_monitors(&profile, available).ok()?;
    Some(profile.local_monitors)
}

#[cfg(any(windows, target_os = "linux"))]
pub(crate) fn profile_local_monitors(
    profile: &Profile,
    mut available: Vec<LocalMonitor>,
) -> Result<Vec<LocalMonitor>> {
    if !profile.all_local_monitors {
        available.retain(|monitor| profile.local_monitors.contains(&monitor.name));
        if available.len() != profile.local_monitors.len() {
            bail!(RdpText("msg.99379237b59c3804"));
        }
    }
    if available.is_empty() || available.len() > 16 {
        bail!(RdpText("msg.99379237b59c3804"));
    }
    if let Some(primary) = &profile.primary_local_monitor {
        let index = available.iter().position(|monitor| monitor.name == *primary)
            .ok_or(RdpText("msg.99379237b59c3804"))?;
        available[..=index].rotate_right(1);
    }
    if !local_monitors_contiguous(&available) {
        bail!(RdpText("msg.a44524b02f9758fe"));
    }
    Ok(available)
}

#[cfg(any(windows, target_os = "linux"))]
fn local_monitors_contiguous(monitors: &[LocalMonitor]) -> bool {
    fn adjacent(a: &LocalMonitor, b: &LocalMonitor) -> bool {
        let (a_right, b_right) = (a.left + i32::from(a.width), b.left + i32::from(b.width));
        let (a_bottom, b_bottom) = (a.top + i32::from(a.height), b.top + i32::from(b.height));
        let touch_horizontally = a_right == b.left || b_right == a.left;
        let touch_vertically = a_bottom == b.top || b_bottom == a.top;
        (touch_horizontally && a.top.max(b.top) < a_bottom.min(b_bottom))
            || (touch_vertically && a.left.max(b.left) < a_right.min(b_right))
    }

    let mut visited = [false; 16];
    let mut pending = vec![0];
    visited[0] = true;
    while let Some(index) = pending.pop() {
        for (neighbor, monitor) in monitors.iter().enumerate() {
            if !visited[neighbor] && adjacent(&monitors[index], monitor) {
                visited[neighbor] = true;
                pending.push(neighbor);
            }
        }
    }
    visited[..monitors.len()].iter().all(|entry| *entry)
}

#[cfg(any(windows, target_os = "linux"))]
fn physical_layout(
    profile: &Profile,
    available: Vec<LocalMonitor>,
) -> Result<(
    ironrdp_pdu::gcc::ClientMonitorData,
    ironrdp_pdu::gcc::ClientMonitorExtendedData,
    u16,
    u16,
)> {
    use ironrdp_pdu::gcc::{ClientMonitorData, ClientMonitorExtendedData, Monitor, MonitorFlags};
    let available = profile_local_monitors(profile, available)?;
    let (origin_x, origin_y) = (available[0].left, available[0].top);
    let mut monitors = Vec::with_capacity(available.len());
    let mut attributes = Vec::with_capacity(available.len());
    for (index, display) in available.into_iter().enumerate() {
        let left = display.left - origin_x;
        let top = display.top - origin_y;
        monitors.push(Monitor {
            left,
            top,
            right: left + i32::from(display.width) - 1,
            bottom: top + i32::from(display.height) - 1,
            flags: if index == 0 {
                MonitorFlags::PRIMARY
            } else {
                MonitorFlags::empty()
            },
        });
        attributes.push(display.attributes);
    }
    let width = monitors.iter().map(|m| m.right).max().unwrap_or(0)
        - monitors.iter().map(|m| m.left).min().unwrap_or(0)
        + 1;
    let height = monitors.iter().map(|m| m.bottom).max().unwrap_or(0)
        - monitors.iter().map(|m| m.top).min().unwrap_or(0)
        + 1;
    if !(200..=16384).contains(&width)
        || !(200..=16384).contains(&height)
        || i64::from(width) * i64::from(height) > 64 * 1024 * 1024
    {
        bail!(RdpText("msg.3fa81e093701a7e1"));
    }
    Ok((
        ClientMonitorData { monitors },
        ClientMonitorExtendedData {
            extended_monitors_info: attributes,
        },
        width as u16,
        height as u16,
    ))
}

pub struct Frame {
    pub width: u16,
    pub height: u16,
    pub pixels: Vec<u32>,
}

pub struct PartialFrame {
    pub width: u16,
    pub height: u16,
    pub region: quasar_base::remote_surface::RgbaRegion,
    pub rgba: Vec<u8>,
}

#[derive(Default)]
struct FrameMailbox {
    latest: Option<Frame>,
    partials: Vec<PartialFrame>,
    cursor: Option<RdpOutputEvent>,
    dimensions: (u16, u16),
}

impl FrameMailbox {
    fn update_geometry(&mut self, size: (u16, u16)) {
        if self.dimensions != size {
            self.latest = None;
            self.partials.clear();
            self.dimensions = size;
        }
    }
}

async fn relay_engine_events(
    mut engine_events: ironrdp_client::output_channel::OutputEventReceiver,
    control_sender: tokio::sync::mpsc::Sender<RdpOutputEvent>,
    latest_frame: Arc<Mutex<FrameMailbox>>,
    fault_sender: mpsc::Sender<Fault>,
    relay_input: ironrdp_client::rdp::RdpInputSender,
    worker_stop: Arc<AtomicBool>,
) {
    let mut desktop_size = None;
    while let Some(event) = engine_events.recv().await {
        crate::rdp_trace::protocol_event(&event, worker_stop.load(Ordering::Acquire));
        match event {
            RdpOutputEvent::Image {
                buffer,
                width,
                height,
            } => {
                if !supported_frame_size(width.get(), height.get()) {
                    let _ = fault_sender.send(Fault::ScreenLimit);
                    crate::ui_widgets::wake_ui();
                    relay_input.request_close();
                    continue;
                }
                crate::rdp_trace::desktop_size(&mut desktop_size, width.get(), height.get());
                let mut mailbox = latest_frame
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                mailbox.dimensions = (width.get(), height.get());
                mailbox.partials.clear();
                mailbox.latest = Some(Frame {
                    width: width.get(),
                    height: height.get(),
                    pixels: buffer,
                });
                drop(mailbox);
                crate::ui_widgets::wake_ui();
            }
            RdpOutputEvent::DesktopUpdate(update) => {
                let width = update.width().get();
                let height = update.height().get();
                if !supported_frame_size(width, height) {
                    let _ = fault_sender.send(Fault::ScreenLimit);
                    crate::ui_widgets::wake_ui();
                    relay_input.request_close();
                    continue;
                }
                let (buffer, _, _, region) = update.into_parts();
                let Some(right) = region.right.checked_add(1) else {
                    continue;
                };
                let Some(bottom) = region.bottom.checked_add(1) else {
                    continue;
                };
                let mut rgba = Vec::new();
                if rgba.try_reserve_exact(buffer.len().saturating_mul(4)).is_err() {
                    continue;
                }
                for pixel in buffer {
                    rgba.extend_from_slice(&[
                        (pixel >> 16) as u8,
                        (pixel >> 8) as u8,
                        pixel as u8,
                        255,
                    ]);
                }
                crate::rdp_trace::desktop_size(&mut desktop_size, width, height);
                let mut mailbox = latest_frame
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if mailbox.dimensions != (width, height) {
                    mailbox.dimensions = (width, height);
                    mailbox.latest = None;
                    mailbox.partials.clear();
                }
                if mailbox.partials.len() >= 256 {
                    mailbox.partials.remove(0);
                }
                mailbox.partials.push(PartialFrame {
                    width,
                    height,
                    region: quasar_base::remote_surface::RgbaRegion {
                        left: region.left,
                        top: region.top,
                        right,
                        bottom,
                    },
                    rgba,
                });
                drop(mailbox);
                crate::ui_widgets::wake_ui();
            }
            RdpOutputEvent::DesktopGeometry { width, height } => {
                if !supported_frame_size(width, height) {
                    let _ = fault_sender.send(Fault::ScreenLimit);
                    crate::ui_widgets::wake_ui();
                    relay_input.request_close();
                    continue;
                }
                crate::rdp_trace::desktop_size(&mut desktop_size, width, height);
                latest_frame.lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .update_geometry((width, height));
                crate::ui_widgets::wake_ui();
            }
            RdpOutputEvent::PointerPosition { .. } => {}
            event @ (RdpOutputEvent::PointerBitmap(_)
            | RdpOutputEvent::PointerDefault
            | RdpOutputEvent::PointerHidden) => {
                latest_frame.lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .cursor = Some(event);
                crate::ui_widgets::wake_ui();
            }
            event => {
                if control_sender.send(event).await.is_err() {
                    relay_input.request_close();
                    break;
                }
                crate::ui_widgets::wake_ui();
            }
        }
    }
    crate::ui_widgets::wake_ui();
}

fn supported_frame_size(width: u16, height: u16) -> bool {
    width != 0 && height != 0 && usize::from(width) * usize::from(height) <= 64 * 1024 * 1024
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trust {
    Once,
    Remember,
    Reject,
}
pub struct CertificateRequest {
    pub endpoint: String,
    pub fingerprint: String,
    pub previous: Option<String>,
    pub reason: String,
    pub identity: Option<CertificateIdentity>,
    pub can_remember: bool,
    pub answer: mpsc::Sender<Trust>,
    pub(crate) waiter: ironrdp_tls::CertificateDecisionToken,
    pub(crate) handshake: Option<ironrdp_tls::CertificateDecisionToken>,
}

impl CertificateRequest {
    pub(crate) fn is_cancelled(&self) -> bool {
        self.waiter.is_cancelled()
            || self.handshake.as_ref().is_some_and(ironrdp_tls::CertificateDecisionToken::is_cancelled)
    }
}

pub struct CertificateIdentity {
    pub subject: String,
    pub issuer: String,
    pub names: String,
    pub valid_from: String,
    pub valid_to: String,
}

fn certificate_identity(der: &[u8]) -> Option<(CertificateIdentity, bool)> {
    use x509_cert::{
        der::Decode as _,
        ext::pkix::{name::GeneralName, SubjectAltName},
        Certificate,
    };

    let cert = Certificate::from_der(der).ok()?;
    let tbs = cert.tbs_certificate();
    let validity = tbs.validity();
    let names = tbs
        .get_extension::<SubjectAltName>()
        .ok()
        .flatten()
        .map(|(_, san)| {
            san.0
                .into_iter()
                .filter_map(|name| match name {
                    GeneralName::DnsName(name) => Some(name.to_string()),
                    GeneralName::IpAddress(address) => match address.as_bytes() {
                        bytes if bytes.len() == 4 => <[u8; 4]>::try_from(bytes)
                            .ok()
                            .map(|ip| std::net::Ipv4Addr::from(ip).to_string()),
                        bytes if bytes.len() == 16 => <[u8; 16]>::try_from(bytes)
                            .ok()
                            .map(|ip| std::net::Ipv6Addr::from(ip).to_string()),
                        _ => None,
                    },
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    let within_validity = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .is_ok_and(|now| {
            now >= validity.not_before.to_unix_duration()
                && now <= validity.not_after.to_unix_duration()
        });
    Some((
        CertificateIdentity {
            subject: tbs.subject().to_string(),
            issuer: tbs.issuer().to_string(),
            names,
            valid_from: validity.not_before.to_string(),
            valid_to: validity.not_after.to_string(),
        },
        within_validity,
    ))
}

fn normalize_endpoint(endpoint: &str) -> String {
    endpoint.trim().to_ascii_lowercase()
}

fn format_pin_host_port(host: &str, port: u16) -> String {
    format_host_port(host, port).to_ascii_lowercase()
}

fn split_pin_key(key: &str) -> (String, Option<String>) {
    let normalized = normalize_endpoint(key);
    match normalized.split_once('#') {
        Some((base, route)) if !route.trim().is_empty() => {
            (base.to_owned(), Some(route.trim().to_owned()))
        }
        Some((base, _)) => (base.to_owned(), None),
        None => (normalized, None),
    }
}

fn extract_endpoint_host(endpoint: &str) -> &str {
    let base = endpoint.trim().split('#').next().unwrap_or(endpoint.trim());
    if let Some(rest) = base.strip_prefix('[') {
        if let Some((host, _)) = rest.split_once(']') {
            return host;
        }
    }
    if let Some((host, port)) = base.rsplit_once(':') {
        if !host.is_empty() && !host.contains(':') && port.bytes().all(|b| b.is_ascii_digit()) {
            return host;
        }
    }
    base
}

fn proxy_route_tag_for_host(host: &str) -> Option<String> {
    let bare = normalize_host_literal(host);
    if bare.is_empty() || !crate::network_proxy::connection_uses_proxy(bare) {
        return None;
    }
    let (route, _) = crate::network_proxy::connection_snapshot();
    if !route.enabled || route.host.trim().is_empty() || route.port == 0 {
        return None;
    }
    let kind = match route.kind {
        crate::network_proxy::Kind::Http => "http",
        crate::network_proxy::Kind::Socks4 => "socks4",
        crate::network_proxy::Kind::Socks5 => "socks5",
    };
    Some(format!(
        "proxy:{kind}:{}",
        format_pin_host_port(&route.host, route.port)
    ))
}

pub(crate) fn pin_key_for_route(endpoint: &str, route_tag: Option<&str>) -> String {
    let base = normalize_endpoint(endpoint);
    match route_tag.map(str::trim).filter(|tag| !tag.is_empty()) {
        Some(tag) => format!("{base}#{}", tag.to_ascii_lowercase()),
        None => base,
    }
}

pub(crate) fn profile_cert_endpoints(profile: &Profile) -> Vec<String> {
    let mut targets = Vec::new();
    let host = normalize_host_literal(&profile.host);
    if !host.is_empty() && profile.port > 0 {
        targets.push(format_pin_host_port(host, profile.port));
    }
    if profile.gateway_mode != GatewayMode::Disabled {
        if let Some((gw_host, gw_port)) = parse_gateway_authority(&profile.gateway_endpoint) {
            let gw = format_pin_host_port(&gw_host, gw_port);
            if !targets.contains(&gw) {
                targets.push(gw);
            }
        }
    }
    targets
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustedCertificate {
    pub key: String,
    pub endpoint: String,
    pub route: Option<String>,
    pub fingerprint: String,
    pub reason: Option<String>,
}

const CERTIFICATE_WAIT_TIMEOUT: Duration = Duration::from_secs(180);

#[derive(Serialize, Deserialize)]
struct CertificatePin {
    endpoint: String,
    fingerprint: String,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    route: Option<String>,
}

pub fn list_trusted_certs() -> Result<Vec<TrustedCertificate>> {
    let pins: Vec<CertificatePin> = storage::load("rdp-certificates.json")?;
    Ok(pins
        .into_iter()
        .map(|pin| {
            let key = normalize_endpoint(&pin.endpoint);
            let (endpoint, parsed_route) = split_pin_key(&key);
            TrustedCertificate {
                key,
                endpoint,
                route: pin.route.filter(|r| !r.trim().is_empty()).or(parsed_route),
                fingerprint: pin.fingerprint,
                reason: pin.reason,
            }
        })
        .collect())
}

pub fn revoke_trusted_cert(exact_key: &str) -> Result<bool> {
    let target = normalize_endpoint(exact_key);
    if target.is_empty() {
        return Ok(false);
    }
    let path = storage::path("rdp-certificates.lock")?;
    std::fs::create_dir_all(path.parent().context(RdpText("msg.7ca0732c3d94c411"))?)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    storage::lock_exclusive_with_timeout(&lock, Duration::from_secs(2))?;
    let mut pins: Vec<CertificatePin> = storage::load("rdp-certificates.json")?;
    let before = pins.len();
    pins.retain(|p| normalize_endpoint(&p.endpoint) != target);
    if pins.len() == before {
        return Ok(false);
    }
    storage::save("rdp-certificates.json", &pins)?;
    Ok(true)
}

#[cfg_attr(not(test), allow(dead_code))]
fn check_certificate(
    der: &[u8],
    endpoint: &str,
    reason: &str,
    requests: &mpsc::SyncSender<CertificateRequest>,
    stop: &AtomicBool,
) -> Result<bool> {
    check_certificate_for_route(der, endpoint, endpoint, None, reason, requests, stop)
}

fn check_certificate_for_route(
    der: &[u8],
    display_endpoint: &str,
    pin_key: &str,
    route_tag: Option<&str>,
    reason: &str,
    requests: &mpsc::SyncSender<CertificateRequest>,
    stop: &AtomicBool,
) -> Result<bool> {
    let verify = || {
        check_certificate_with_pin_and_timeout(
            der,
            display_endpoint,
            pin_key,
            route_tag,
            reason,
            requests,
            stop,
            CERTIFICATE_WAIT_TIMEOUT,
        )
    };
    if tokio::runtime::Handle::try_current().is_ok_and(|runtime| {
        runtime.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread
    }) {
        tokio::task::block_in_place(verify)
    } else {
        verify()
    }
}

#[cfg_attr(not(test), allow(dead_code))]
fn check_certificate_with_timeout(
    der: &[u8],
    endpoint: &str,
    reason: &str,
    requests: &mpsc::SyncSender<CertificateRequest>,
    stop: &AtomicBool,
    wait_timeout: Duration,
) -> Result<bool> {
    check_certificate_with_pin_and_timeout(
        der,
        endpoint,
        endpoint,
        None,
        reason,
        requests,
        stop,
        wait_timeout,
    )
}

#[allow(clippy::too_many_arguments)]
fn check_certificate_with_pin_and_timeout(
    der: &[u8],
    display_endpoint: &str,
    pin_key: &str,
    route_tag: Option<&str>,
    reason: &str,
    requests: &mpsc::SyncSender<CertificateRequest>,
    stop: &AtomicBool,
    wait_timeout: Duration,
) -> Result<bool> {
    let handshake = ironrdp_tls::CertificateDecisionToken::current();
    let cancelled = || stop.load(Ordering::Acquire)
        || handshake.as_ref().is_some_and(ironrdp_tls::CertificateDecisionToken::is_cancelled);
    if cancelled() {
        return Ok(false);
    }
    let fingerprint = format!("SHA256:{:x}", Sha256::digest(der));
    let normalized_endpoint = normalize_endpoint(pin_key);
    let pins: Vec<CertificatePin> = storage::load("rdp-certificates.json")?;
    let previous = pins
        .iter()
        .find(|p| normalize_endpoint(&p.endpoint) == normalized_endpoint);
    let (identity, can_remember) = match certificate_identity(der) {
        Some((identity, eligible)) => (Some(identity), eligible),
        None => (None, false),
    };
    if can_remember && previous.is_some_and(|pin| pin.fingerprint == fingerprint) {
        return Ok(!cancelled());
    }
    let waiter = ironrdp_tls::CertificateDecisionScope::default();
    let (answer, receive) = mpsc::channel();
    requests
        .try_send(CertificateRequest {
            endpoint: display_endpoint.into(),
            fingerprint: fingerprint.clone(),
            previous: previous.map(|pin| pin.fingerprint.clone()),
            reason: reason.into(),
            identity,
            can_remember,
            answer,
            waiter: waiter.token(),
            handshake: handshake.clone(),
        })
        .map_err(|_| anyhow::anyhow!(RdpText("msg.0775bc5287b9a444")))?;
    let deadline = Instant::now() + wait_timeout;
    let decision = loop {
        if cancelled() || Instant::now() >= deadline {
            return Ok(false);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        match receive.recv_timeout(remaining.min(Duration::from_millis(200))) {
            Ok(decision) => break decision,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => return Ok(false),
        }
    };
    if cancelled() || Instant::now() >= deadline {
        return Ok(false);
    }
    match decision {
        Trust::Reject => Ok(false),
        Trust::Once => Ok(true),
        Trust::Remember if !can_remember => Ok(false),
        Trust::Remember => {
            let path = storage::path("rdp-certificates.lock")?;
            std::fs::create_dir_all(path.parent().context(RdpText("msg.7ca0732c3d94c411"))?)?;
            let lock = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(path)?;
            storage::lock_exclusive_with_timeout(&lock, Duration::from_secs(2))?;
            if cancelled() || Instant::now() >= deadline {
                return Ok(false);
            }
            let mut pins: Vec<CertificatePin> = storage::load("rdp-certificates.json")?;
            pins.retain(|p| normalize_endpoint(&p.endpoint) != normalized_endpoint);
            pins.push(CertificatePin {
                endpoint: normalized_endpoint,
                fingerprint,
                reason: Some(reason.into()),
                route: route_tag
                    .map(str::trim)
                    .filter(|tag| !tag.is_empty())
                    .map(str::to_owned),
            });
            storage::save("rdp-certificates.json", &pins)?;
            Ok(true)
        }
    }
}

pub use crate::i18n::LocalizedError as RdpText;
#[derive(Debug)]
enum RdpPathError {
    Unavailable(String),
    NotDirectory(String),
    UncUnsupported(String),
}
impl std::fmt::Display for RdpPathError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            Self::Unavailable(path) => crate::tr_format!("msg.64102ce65713aae0", path = path),
            Self::NotDirectory(path) => crate::tr_format!("msg.1f57a92c3f3132c2", path = path),
            Self::UncUnsupported(path) => crate::tr_format!("msg.b2237cf4fd6269da", path = path),
        };
        f.write_str(&text)
    }
}
impl std::error::Error for RdpPathError {}
pub enum Fault {
    Redirection(anyhow::Error),
    Route(&'static str),
    Certificate(anyhow::Error),
    #[cfg(windows)]
    SmartCard(anyhow::Error),
    ScreenLimit,
    Worker(std::io::Error),
    WorkerPanic,
}
impl Fault {
    pub fn display(&self) -> String {
        match self {
            Self::Redirection(error) => format!("{error:#}"),
            Self::Route(key) => crate::i18n::text(key).into(),
            Self::Certificate(error) => crate::tr_format!("msg.b5cf637fe23a9ac0", error = error),
            #[cfg(windows)]
            Self::SmartCard(error) => format!("{error:#}"),
            Self::ScreenLimit => crate::i18n::text("msg.e18c0d5ce919895f").into(),
            Self::Worker(error) => crate::tr_format!("msg.446592e3db1e9dc6", error = error),
            Self::WorkerPanic => crate::i18n::text("msg.de3052d02dce0f37").into(),
        }
    }
}
#[derive(Clone, Default)]
pub(crate) struct SessionParameters {
    pub(crate) virtual_desktop_origin: (i32, i32),
    pub client_name: String,
    pub keepalive_interval: Option<Duration>,
    pub system_timezone: bool,
    pub persistent_graphics_cache: bool,
    pub timezone: ironrdp_pdu::rdp::client_info::TimezoneInfo,
}

pub struct Connection {
    pub(crate) parameters: SessionParameters,
    pub events: tokio::sync::mpsc::Receiver<RdpOutputEvent>,
    pub certificates: mpsc::Receiver<CertificateRequest>,
    pub faults: mpsc::Receiver<Fault>,
    frame: Arc<Mutex<FrameMailbox>>,
    input: RdpInputSender,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.input.request_close();
    }
}

#[cfg(windows)]
struct GatewayCardRequest {
    endpoint: String,
    upn: String,
    fingerprint: String,
    pin: Zeroizing<String>,
}

#[cfg(windows)]
impl GatewayCardRequest {
    fn new(profile: &Profile, pin: Zeroizing<String>, password: &str) -> Result<Option<Self>> {
        if !profile.uses_gateway_smartcard() {
            return Ok(None);
        }
        if !password.is_empty() {
            bail!(RdpText("msg.8939f356e4fc73e7"));
        }
        if pin.is_empty() || pin.encode_utf16().count() > 128 || pin.chars().any(char::is_control) {
            bail!(RdpText("msg.211fad8e7fe4900d"));
        }
        let upn = profile.gateway_smartcard_upn().ok_or(RdpText("msg.9986a5a644fb57f4"))?;
        let fingerprint = profile.gateway_smartcard_hash().ok_or(RdpText("msg.bcd468c31deaaa98"))?;
        Ok(Some(Self {
            endpoint: profile.gateway_endpoint.trim().to_owned(),
            upn,
            fingerprint,
            pin,
        }))
    }
}

struct WorkerSignals {
    trace: bool,
    stop: Arc<AtomicBool>,
    certificates: mpsc::Receiver<CertificateRequest>,
    fault_sender: mpsc::Sender<Fault>,
    faults: mpsc::Receiver<Fault>,
}

impl WorkerSignals {
    fn new(certificates: mpsc::Receiver<CertificateRequest>) -> Self {
        let (fault_sender, faults) = mpsc::channel();
        Self {
            stop: Arc::new(AtomicBool::new(false)),
            trace: false,
            certificates,
            fault_sender,
            faults,
        }
    }
}

#[cfg(windows)]
fn parse_port_names(names: &str) -> Result<ironrdp_rdpdr_native::WindowsPortRedirection> {
    use ironrdp_rdpdr_native::{PortSelection, WindowsPortRedirection};
    let mut serial = std::collections::BTreeSet::new();
    let mut parallel = std::collections::BTreeSet::new();
    for name in names
        .split(|c: char| c.is_ascii_whitespace() || c == ',' || c == ';')
        .filter(|name| !name.is_empty())
    {
        let name = name.to_ascii_uppercase();
        let (number, set) = if let Some(number) = name.strip_prefix("COM") {
            (number, &mut serial)
        } else if let Some(number) = name.strip_prefix("LPT") {
            (number, &mut parallel)
        } else {
            bail!(RdpText("msg.15599927c1ebefc9"));
        };
        if !(1..=4).contains(&number.len()) || !number.bytes().all(|byte| byte.is_ascii_digit()) {
            bail!(RdpText("msg.15599927c1ebefc9"));
        }
        set.insert(name);
        if serial.len() + parallel.len() > 32 {
            bail!(RdpText("msg.15599927c1ebefc9"));
        }
    }
    Ok(WindowsPortRedirection {
        serial: PortSelection::Named(serial.into_iter().collect()),
        parallel: PortSelection::Named(parallel.into_iter().collect()),
    })
}

#[cfg(any(windows, target_os = "linux"))]
#[derive(Debug)]
pub(crate) struct RejectedFolder {
    pub resolved: Option<std::path::PathBuf>,
    pub error: anyhow::Error,
}

#[cfg(any(windows, target_os = "linux"))]
impl RejectedFolder {
    fn new(error: impl Into<anyhow::Error>) -> Self {
        Self { resolved: None, error: error.into() }
    }

    fn changed(resolved: std::path::PathBuf) -> Self {
        Self {
            resolved: Some(resolved),
            error: RdpText("msg.ddf68cb837fbc30a").into(),
        }
    }
}

#[cfg(windows)]
pub(crate) fn inspect_shared_folder(
    path: &str,
    _read_only: bool,
) -> std::result::Result<std::path::PathBuf, RejectedFolder> {
    use std::path::{Component, Path, PathBuf, Prefix};
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;

    let path = path.trim();
    let selected = Path::new(path);
    let Some(Component::Prefix(prefix)) = selected.components().next() else {
        return Err(RejectedFolder::new(RdpText("msg.ddf68cb837fbc30a")));
    };
    let drive = match prefix.kind() {
        Prefix::Disk(letter) => letter,
        Prefix::UNC(_, _) | Prefix::VerbatimUNC(_, _) => {
            return Err(RejectedFolder::new(RdpPathError::UncUnsupported(path.to_owned())));
        }
        _ => return Err(RejectedFolder::new(RdpText("msg.ddf68cb837fbc30a"))),
    };
    if !selected.is_absolute() || selected.parent().is_none() {
        return Err(RejectedFolder::new(RdpText("msg.ddf68cb837fbc30a")));
    }
    const DRIVE_REMOTE: u32 = 4;
    let drive_root = [u16::from(drive), u16::from(b':'), u16::from(b'\\'), 0];
    if unsafe { GetDriveTypeW(drive_root.as_ptr()) } == DRIVE_REMOTE {
        return Err(RejectedFolder::new(RdpPathError::UncUnsupported(path.to_owned())));
    }
    let root = std::fs::canonicalize(selected)
        .with_context(|| RdpPathError::Unavailable(path.to_owned()))
        .map_err(RejectedFolder::new)?;
    let text = root.to_str()
        .ok_or_else(|| RejectedFolder::new(RdpText("msg.e71cbf02335d4525")))?;
    let plain = text.strip_prefix(r"\\?\").unwrap_or(text);
    if plain.as_bytes().get(1) != Some(&b':') {
        return Err(RejectedFolder {
            resolved: Some(root),
            error: RdpPathError::UncUnsupported(path.to_owned()).into(),
        });
    }
    let root = PathBuf::from(plain);
    if !root.is_dir() {
        return Err(RejectedFolder::new(RdpPathError::NotDirectory(path.to_owned())));
    }
    if root.parent().is_none()
        || !plain.trim_end_matches(['\\', '/'])
            .eq_ignore_ascii_case(&path.replace('/', "\\").trim_end_matches('\\'))
    {
        return Err(RejectedFolder::changed(root));
    }
    Ok(root)
}

#[cfg(target_os = "linux")]
pub(crate) fn inspect_shared_folder(
    path: &str,
    _read_only: bool,
) -> std::result::Result<std::path::PathBuf, RejectedFolder> {
    let path = path.trim();
    let selected = std::path::Path::new(path);
    if !selected.is_absolute() || selected.parent().is_none() {
        return Err(RejectedFolder::new(RdpText("msg.ddf68cb837fbc30a")));
    }
    let root = std::fs::canonicalize(selected)
        .with_context(|| RdpPathError::Unavailable(path.to_owned()))
        .map_err(RejectedFolder::new)?;
    if !root.is_dir() {
        return Err(RejectedFolder::new(RdpPathError::NotDirectory(path.to_owned())));
    }
    if root.parent().is_none() || root != selected {
        return Err(RejectedFolder::changed(root));
    }
    Ok(root)
}

#[cfg(windows)]
fn windows_rdpdr_factory(
    profile: &Profile,
) -> Result<ironrdp_rdpdr_native::WindowsRdpdrBackendFactory> {
    let mut drives = Vec::new();
    for (index, (path, read_only)) in profile.folders().enumerate() {
        let root = inspect_shared_folder(path, read_only).map_err(|failure| failure.error)?;
        let name = Profile::folder_name(index);
        let device_id = ironrdp_rdpdr_native::FIRST_NAMED_DRIVE_DEVICE_ID
            + u32::try_from(index).context(RdpText("msg.cc579bca9d2ec2c1"))?;
        drives.push(ironrdp_rdpdr_native::RedirectedDrive::new(
            device_id,
            name,
            root,
            read_only,
        )?);
    }
    use ironrdp_rdpdr_native::LogicalDrive;
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    let selected_letters: std::collections::BTreeSet<_> = profile.drive_letters.iter()
        .map(|letter| letter.to_ascii_uppercase())
        .collect();
    for drive in selected_letters.into_iter().filter_map(LogicalDrive::from_letter) {
        let root = drive.root_path();
        let wide = [drive.letter() as u16, u16::from(b':'), u16::from(b'\\'), 0];
        if !matches!(unsafe { GetDriveTypeW(wide.as_ptr()) }, 2 | 3 | 5 | 6) {
            continue;
        }
        drives.push(ironrdp_rdpdr_native::RedirectedDrive::new(
            drive.device_id(), drive.display_name(), root, profile.shared_folder_read_only,
        )?);
    }
    let mut factory = ironrdp_rdpdr_native::WindowsRdpdrBackendFactory::from_drives(drives)?;
    if profile.printer {
        use ironrdp_rdpdr_native::{WindowsPrinterRedirection, WindowsPrinterSelection};
        let queue = profile.printer_queue.trim();
        if queue.is_empty() {
            factory = factory.with_default_printer(true);
        } else {
            let mut selection =
                WindowsPrinterRedirection::new(WindowsPrinterSelection::Named(vec![
                    queue.to_owned()
                ]));
            let driver = profile.printer_driver.trim();
            if !driver.is_empty() {
                selection = selection.with_driver(queue, driver);
            }
            factory = factory.with_printer_redirection(selection);
        }
    }
    if profile.ports {
        let selection = if profile.redirects_all_ports() {
            ironrdp_rdpdr_native::WindowsPortRedirection::all()
        } else {
            parse_port_names(profile.port_names.as_deref().unwrap_or_default())?
        };
        factory = factory.with_port_redirection(selection);
    }
    if profile.smartcard {
        factory = factory.with_smartcard(true);
    }
    Ok(factory)
}

#[cfg(target_os = "linux")]
struct LinuxMultiFolderRdpdrBackend {
    drives: std::collections::HashMap<u32, (ironrdp_rdpdr_native::backend::NixRdpdrBackend, bool)>,
}

#[cfg(target_os = "linux")]
impl std::fmt::Debug for LinuxMultiFolderRdpdrBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinuxMultiFolderRdpdrBackend")
            .field("drive_count", &self.drives.len())
            .finish()
    }
}

#[cfg(target_os = "linux")]
ironrdp_client::core::impl_as_any!(LinuxMultiFolderRdpdrBackend);

#[cfg(target_os = "linux")]
impl LinuxMultiFolderRdpdrBackend {
    fn device_id_of(req: &ironrdp_client::rdpdr::pdu::efs::ServerDriveIoRequest) -> u32 {
        use ironrdp_client::rdpdr::pdu::efs::ServerDriveIoRequest as Req;
        match req {
            Req::ServerCreateDriveRequest(r) => r.device_io_request.device_id,
            Req::DeviceReadRequest(r) => r.device_io_request.device_id,
            Req::DeviceWriteRequest(r) => r.device_io_request.device_id,
            Req::DeviceCloseRequest(r) => r.device_io_request.device_id,
            Req::DeviceFlushBuffersRequest(r) => r.device_io_request.device_id,
            Req::ServerDriveNotifyChangeDirectoryRequest(r) => r.device_io_request.device_id,
            Req::ServerDriveQueryDirectoryRequest(r) => r.device_io_request.device_id,
            Req::ServerDriveQueryInformationRequest(r) => r.device_io_request.device_id,
            Req::ServerDriveQueryVolumeInformationRequest(r) => r.device_io_request.device_id,
            Req::ServerDriveSetInformationRequest(r) => r.device_io_request.device_id,
            Req::DeviceControlRequest(r) => r.header.device_id,
            Req::ServerDriveLockControlRequest(r) => r.device_io_request.device_id,
            Req::ServerDriveQuerySecurityRequest(r) => r.device_io_request.device_id,
            Req::ServerDriveSetSecurityRequest(r) => r.device_io_request.device_id,
        }
    }

    fn is_mutating_create(req: &ironrdp_client::rdpdr::pdu::efs::DeviceCreateRequest) -> bool {
        use ironrdp_client::rdpdr::pdu::efs::{CreateDisposition, CreateOptions, DesiredAccess};
        let mutating_disp = matches!(
            req.create_disposition,
            CreateDisposition::FILE_SUPERSEDE
                | CreateDisposition::FILE_CREATE
                | CreateDisposition::FILE_OPEN_IF
                | CreateDisposition::FILE_OVERWRITE
                | CreateDisposition::FILE_OVERWRITE_IF
        );
        let mutating_access = req.desired_access.intersects(
            DesiredAccess::FILE_WRITE_DATA_OR_FILE_ADD_FILE
                | DesiredAccess::FILE_APPEND_DATA_OR_FILE_ADD_SUBDIRECTORY
                | DesiredAccess::FILE_WRITE_EA
                | DesiredAccess::FILE_WRITE_ATTRIBUTES
                | DesiredAccess::DELETE
                | DesiredAccess::WRITE_DAC
                | DesiredAccess::WRITE_OWNER
                | DesiredAccess::GENERIC_WRITE
                | DesiredAccess::GENERIC_ALL,
        );
        let delete_on_close = req
            .create_options
            .contains(CreateOptions::FILE_DELETE_ON_CLOSE);
        mutating_disp || mutating_access || delete_on_close
    }
}

pub(crate) fn normalize_xrdp_drive_path(raw: &str) -> std::result::Result<String, &'static str> {
    if raw.contains('\0') {
        return Err("rdpdr path contains NUL byte");
    }
    let replaced = raw.replace('/', "\\");
    if replaced.starts_with("\\\\") {
        return Err("rdpdr path escapes root");
    }
    let had_leading = replaced.starts_with('\\');
    let trimmed = replaced.strip_prefix('\\').unwrap_or(&replaced);
    let trimmed = trimmed.strip_suffix('\\').unwrap_or(trimmed);
    if trimmed.is_empty() {
        return Ok(if had_leading {
            "\\".to_owned()
        } else {
            String::new()
        });
    }
    let mut segments = Vec::new();
    for segment in trimmed.split('\\') {
        if segment.is_empty() || segment == "." || segment == ".." || segment.contains(':') {
            return Err("rdpdr path traversal or root escape rejected");
        }
        segments.push(segment);
    }
    if had_leading {
        Ok(format!("\\{}", segments.join("\\")))
    } else {
        Ok(segments.join("\\"))
    }
}

#[derive(Debug)]
struct XrdpPathNormalizingRdpdrBackend {
    inner: Box<dyn ironrdp_client::rdpdr::RdpdrBackend>,
}

ironrdp_client::core::impl_as_any!(XrdpPathNormalizingRdpdrBackend);

impl ironrdp_client::rdpdr::RdpdrBackend for XrdpPathNormalizingRdpdrBackend {
    fn supports_drive_security(&self) -> bool {
        self.inner.supports_drive_security()
    }

    fn reset(&mut self) -> ironrdp_pdu::PduResult<()> {
        self.inner.reset()
    }

    fn restore_drive(&mut self, device_id: u32) -> ironrdp_pdu::PduResult<()> {
        self.inner.restore_drive(device_id)
    }

    fn add_drive(&mut self, device_id: u32) -> ironrdp_pdu::PduResult<()> {
        self.inner.add_drive(device_id)
    }

    fn remove_drive(
        &mut self,
        device_id: u32,
    ) -> ironrdp_pdu::PduResult<Vec<ironrdp_client::svc::SvcMessage>> {
        self.inner.remove_drive(device_id)
    }

    fn handle_server_device_announce_response(
        &mut self,
        pdu: ironrdp_client::rdpdr::pdu::efs::ServerDeviceAnnounceResponse,
    ) -> ironrdp_pdu::PduResult<()> {
        self.inner.handle_server_device_announce_response(pdu)
    }

    fn handle_scard_call(
        &mut self,
        req: ironrdp_client::rdpdr::pdu::efs::DeviceControlRequest<
            ironrdp_client::rdpdr::pdu::esc::ScardIoCtlCode,
        >,
        call: ironrdp_client::rdpdr::pdu::esc::ScardCall,
    ) -> ironrdp_pdu::PduResult<Vec<ironrdp_client::svc::SvcMessage>> {
        self.inner.handle_scard_call(req, call)
    }

    fn handle_drive_io_request(
        &mut self,
        req: ironrdp_client::rdpdr::pdu::efs::ServerDriveIoRequest,
    ) -> ironrdp_pdu::PduResult<Vec<ironrdp_client::svc::SvcMessage>> {
        use ironrdp_client::rdpdr::pdu::efs::*;
        use ironrdp_client::rdpdr::pdu::RdpdrPdu;
        use ironrdp_client::svc::SvcMessage;

        let invalid_path = NtStatus::from(0xC000_003B);
        let req = match req {
            ServerDriveIoRequest::ServerCreateDriveRequest(mut r) => {
                match normalize_xrdp_drive_path(&r.path) {
                    Ok(normalized) => r.path = normalized,
                    Err(_) => {
                        return Ok(vec![SvcMessage::from(RdpdrPdu::DeviceCreateResponse(
                            DeviceCreateResponse {
                                device_io_reply: DeviceIoResponse::new(
                                    r.device_io_request,
                                    invalid_path,
                                ),
                                file_id: 0,
                                information: Information::empty(),
                            },
                        ))]);
                    }
                }
                ServerDriveIoRequest::ServerCreateDriveRequest(r)
            }
            ServerDriveIoRequest::ServerDriveSetInformationRequest(mut r) => {
                if let FileInformationClass::Rename(rename) = &mut r.set_buffer {
                    match normalize_xrdp_drive_path(&rename.file_name) {
                        Ok(normalized) => rename.file_name = normalized,
                        Err(_) => {
                            let response =
                                ClientDriveSetInformationResponse::new(&r, invalid_path)
                                    .map_err(|e| ironrdp_pdu::encode_err!(e))?;
                            return Ok(vec![SvcMessage::from(
                                RdpdrPdu::ClientDriveSetInformationResponse(response),
                            )]);
                        }
                    }
                }
                ServerDriveIoRequest::ServerDriveSetInformationRequest(r)
            }
            ServerDriveIoRequest::ServerDriveQueryDirectoryRequest(mut r) => {
                if r.initial_query != 0 && !r.path.is_empty() {
                    match normalize_xrdp_drive_path(&r.path) {
                        Ok(normalized) => r.path = normalized,
                        Err(_) => {
                            return Ok(vec![SvcMessage::from(
                                RdpdrPdu::ClientDriveQueryDirectoryResponse(
                                    ClientDriveQueryDirectoryResponse {
                                        device_io_reply: DeviceIoResponse::new(
                                            r.device_io_request,
                                            NtStatus::OBJECT_NAME_INVALID,
                                        ),
                                        buffer: None,
                                    },
                                ),
                            )]);
                        }
                    }
                }
                ServerDriveIoRequest::ServerDriveQueryDirectoryRequest(r)
            }
            other => other,
        };
        self.inner.handle_drive_io_request(req)
    }

    fn handle_drive_device_control(
        &mut self,
        req: ironrdp_client::rdpdr::pdu::efs::DecodedDeviceControlRequest<
            ironrdp_client::rdpdr::pdu::efs::AnyIoCtlCode,
        >,
    ) -> ironrdp_pdu::PduResult<Vec<ironrdp_client::svc::SvcMessage>> {
        self.inner.handle_drive_device_control(req)
    }

    fn poll_deferred_messages(
        &mut self,
    ) -> ironrdp_pdu::PduResult<Vec<ironrdp_client::svc::SvcMessage>> {
        self.inner.poll_deferred_messages()
    }

    fn handle_user_logged_on(
        &mut self,
        rdpdr: &mut ironrdp_client::rdpdr::Rdpdr,
    ) -> ironrdp_pdu::PduResult<Vec<ironrdp_client::svc::SvcMessage>> {
        self.inner.handle_user_logged_on(rdpdr)
    }

    fn handle_printer_io_request(
        &mut self,
        req: ironrdp_client::rdpdr::pdu::efs::PrinterIoRequest,
    ) -> ironrdp_pdu::PduResult<Vec<ironrdp_client::svc::SvcMessage>> {
        self.inner.handle_printer_io_request(req)
    }

    fn handle_port_io_request(
        &mut self,
        req: ironrdp_client::rdpdr::pdu::esp::PortIoRequest,
    ) -> ironrdp_pdu::PduResult<Vec<ironrdp_client::svc::SvcMessage>> {
        self.inner.handle_port_io_request(req)
    }

    fn reject_printer_write(
        &mut self,
        req: ironrdp_client::rdpdr::pdu::efs::DeviceIoRequest,
    ) -> ironrdp_pdu::PduResult<Vec<ironrdp_client::svc::SvcMessage>> {
        self.inner.reject_printer_write(req)
    }
}

#[cfg(any(windows, target_os = "linux"))]
struct XrdpPathNormalizingRdpdrFactory {
    inner: Box<dyn ironrdp_client::rdp::RdpdrBackendFactory + Send>,
}

#[cfg(any(windows, target_os = "linux"))]
impl ironrdp_client::rdp::RdpdrBackendFactory for XrdpPathNormalizingRdpdrFactory {
    fn build_rdpdr_backend(
        &self,
    ) -> ironrdp_client::rdpdr::RdpdrBackendFactoryResult<ironrdp_client::rdpdr::RdpdrBackendProduct>
    {
        let product = self.inner.build_rdpdr_backend()?;
        let drive_hotplug = product.drive_hotplug();
        let ports = product.ports().to_vec();
        let printers = product.printers().to_vec();
        let printer_cache_store = product.printer_cache_store().cloned();
        let (backend, initial_drives) = product.into_parts();
        let mut wrapped = ironrdp_client::rdpdr::RdpdrBackendProduct::new(
            Box::new(XrdpPathNormalizingRdpdrBackend { inner: backend }),
            initial_drives,
        )
        .with_drive_hotplug(drive_hotplug)
        .with_ports(ports)
        .with_printers(printers);
        if let Some(store) = printer_cache_store {
            wrapped = wrapped.with_printer_cache_store(store);
        }
        Ok(wrapped)
    }
}

#[cfg(target_os = "linux")]
impl ironrdp_client::rdpdr::RdpdrBackend for LinuxMultiFolderRdpdrBackend {
    fn reset(&mut self) -> ironrdp_pdu::PduResult<()> {
        for (backend, _) in self.drives.values_mut() {
            backend.reset()?;
        }
        Ok(())
    }

    fn handle_server_device_announce_response(
        &mut self,
        pdu: ironrdp_client::rdpdr::pdu::efs::ServerDeviceAnnounceResponse,
    ) -> ironrdp_pdu::PduResult<()> {
        if let Some((backend, _)) = self.drives.get_mut(&pdu.device_id) {
            backend.handle_server_device_announce_response(pdu)?;
        }
        Ok(())
    }

    fn handle_printer_io_request(
        &mut self,
        req: ironrdp_client::rdpdr::pdu::efs::PrinterIoRequest,
    ) -> ironrdp_pdu::PduResult<Vec<ironrdp_client::svc::SvcMessage>> {
        if let Some((backend, _)) = self.drives.values_mut().next() {
            backend.handle_printer_io_request(req)
        } else {
            Ok(Vec::new())
        }
    }

    fn reject_printer_write(
        &mut self,
        req: ironrdp_client::rdpdr::pdu::efs::DeviceIoRequest,
    ) -> ironrdp_pdu::PduResult<Vec<ironrdp_client::svc::SvcMessage>> {
        if let Some((backend, _)) = self.drives.values_mut().next() {
            backend.reject_printer_write(req)
        } else {
            Ok(Vec::new())
        }
    }

    fn handle_scard_call(
        &mut self,
        _req: ironrdp_client::rdpdr::pdu::efs::DeviceControlRequest<
            ironrdp_client::rdpdr::pdu::esc::ScardIoCtlCode,
        >,
        _call: ironrdp_client::rdpdr::pdu::esc::ScardCall,
    ) -> ironrdp_pdu::PduResult<Vec<ironrdp_client::svc::SvcMessage>> {
        Ok(Vec::new())
    }

    fn handle_drive_io_request(
        &mut self,
        req: ironrdp_client::rdpdr::pdu::efs::ServerDriveIoRequest,
    ) -> ironrdp_pdu::PduResult<Vec<ironrdp_client::svc::SvcMessage>> {
        use ironrdp_client::rdpdr::pdu::efs::*;
        use ironrdp_client::rdpdr::pdu::RdpdrPdu;
        use ironrdp_client::svc::SvcMessage;

        let device_id = Self::device_id_of(&req);
        let Some((backend, read_only)) = self.drives.get_mut(&device_id) else {
            return Ok(Vec::new());
        };
        let write_protected = NtStatus::from(0xC000_00A2);
        if *read_only {
            match req {
                ServerDriveIoRequest::DeviceWriteRequest(r) => {
                    return Ok(vec![SvcMessage::from(RdpdrPdu::DeviceWriteResponse(
                        DeviceWriteResponse {
                            device_io_reply: DeviceIoResponse::new(
                                r.device_io_request,
                                write_protected,
                            ),
                            length: 0,
                        },
                    ))]);
                }
                ServerDriveIoRequest::ServerDriveSetInformationRequest(r) => {
                    let response = ClientDriveSetInformationResponse::new(&r, write_protected)
                        .map_err(|e| ironrdp_pdu::encode_err!(e))?;
                    return Ok(vec![SvcMessage::from(
                        RdpdrPdu::ClientDriveSetInformationResponse(response),
                    )]);
                }
                ServerDriveIoRequest::ServerCreateDriveRequest(r) if Self::is_mutating_create(&r) => {
                    return Ok(vec![SvcMessage::from(RdpdrPdu::DeviceCreateResponse(
                        DeviceCreateResponse {
                            device_io_reply: DeviceIoResponse::new(
                                r.device_io_request,
                                write_protected,
                            ),
                            file_id: 0,
                            information: Information::empty(),
                        },
                    ))]);
                }
                other => return backend.handle_drive_io_request(other),
            }
        }
        backend.handle_drive_io_request(req)
    }
}

#[cfg(target_os = "linux")]
#[derive(Debug, Clone)]
struct LinuxMultiFolderRdpdrFactory {
    drives: Vec<(u32, String, String, bool)>,
}

#[cfg(target_os = "linux")]
impl ironrdp_client::rdp::RdpdrBackendFactory for LinuxMultiFolderRdpdrFactory {
    fn build_rdpdr_backend(
        &self,
    ) -> ironrdp_client::rdpdr::RdpdrBackendFactoryResult<ironrdp_client::rdpdr::RdpdrBackendProduct>
    {
        let mut map = std::collections::HashMap::with_capacity(self.drives.len());
        let mut announced = Vec::with_capacity(self.drives.len());
        for (id, name, root, read_only) in &self.drives {
            map.insert(
                *id,
                (
                    ironrdp_rdpdr_native::backend::NixRdpdrBackend::new(root.clone()),
                    *read_only,
                ),
            );
            announced.push(ironrdp_client::rdpdr::RdpdrDrive::new(*id, name.clone()));
        }
        Ok(ironrdp_client::rdpdr::RdpdrBackendProduct::new(
            Box::new(LinuxMultiFolderRdpdrBackend { drives: map }),
            announced,
        ))
    }
}

fn rdpdr_factory(
    profile: &Profile,
) -> Result<Box<dyn ironrdp_client::rdp::RdpdrBackendFactory + Send>> {
    #[cfg(windows)]
    let inner: Box<dyn ironrdp_client::rdp::RdpdrBackendFactory + Send> =
        Box::new(windows_rdpdr_factory(profile)?);
    #[cfg(target_os = "linux")]
    let inner: Box<dyn ironrdp_client::rdp::RdpdrBackendFactory + Send> = {
        let mut drives = Vec::new();
        for (index, (path, read_only)) in profile.folders().enumerate() {
            let root = inspect_shared_folder(path, read_only).map_err(|failure| failure.error)?;
            let root_str = root
                .to_str()
                .context(RdpText("msg.6e905ce2d287f20f"))?
                .to_owned();
            let name = Profile::folder_name(index);
            let device_id = u32::try_from(index + 1).context(RdpText("msg.cc579bca9d2ec2c1"))?;
            drives.push((device_id, name, root_str, read_only));
        }
        if drives.is_empty() {
            bail!(RdpText("msg.bb6d833c4d74f8be"));
        }
        Box::new(LinuxMultiFolderRdpdrFactory { drives })
    };
    #[cfg(any(windows, target_os = "linux"))]
    {
        Ok(Box::new(XrdpPathNormalizingRdpdrFactory { inner }))
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = profile;
        bail!(RdpText("msg.412cc99a245a186a"));
    }
}

#[derive(Debug)]
struct ProxyIoError {
    source: anyhow::Error,
    using_proxy: bool,
}
impl std::fmt::Display for ProxyIoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:#}", self.source)
    }
}
impl std::error::Error for ProxyIoError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.source.as_ref())
    }
}

pub use crate::connection_errors::{classify_rdp_error_text, RdpFailureKind};

pub fn classify_connection_failure(
    error: &ironrdp_client::rdp::ConnectorError,
    in_gateway_stage: bool,
) -> RdpFailureKind {
    use ironrdp_client::rdp::ConnectorErrorKind;
    use std::error::Error as _;

    let report = error.report().to_string();
    let report_lower = report.to_ascii_lowercase();

    match error.kind() {
        ConnectorErrorKind::AccessDenied => return RdpFailureKind::AuthOrDomainFormat,
        ConnectorErrorKind::Credssp(_) => {
            if matches!(
                classify_rdp_error_text(&report),
                RdpFailureKind::AuthOrDomainFormat
            ) {
                return RdpFailureKind::AuthOrDomainFormat;
            }
            return RdpFailureKind::NlaCredSspRejected;
        }
        ConnectorErrorKind::Negotiation(_) => {
            if report_lower.contains("hybrid")
                || report_lower.contains("credssp")
                || report_lower.contains("nla")
            {
                return RdpFailureKind::NlaCredSspRejected;
            }
            return RdpFailureKind::ProtocolNegotiationXrdp;
        }
        _ => {}
    }

    if let Some(gw_class) = ironrdp_client::rdp::classify_gateway_error(error) {
        return match gw_class {
            ironrdp_client::rdp::GatewayFailureClass::AuthDenied => {
                RdpFailureKind::AuthOrDomainFormat
            }
            ironrdp_client::rdp::GatewayFailureClass::PolicyOrGatewayDenied
            | ironrdp_client::rdp::GatewayFailureClass::TunnelError => {
                RdpFailureKind::GatewayRejected
            }
        };
    }

    if let Some(detailed) = crate::rdp_session_failure::classify_detailed_code(&report) {
        return match detailed {
            crate::rdp_session_failure::RdpDetailedCode::AccountLocked
            | crate::rdp_session_failure::RdpDetailedCode::PasswordExpired
            | crate::rdp_session_failure::RdpDetailedCode::AccountDisabledOrExpired
            | crate::rdp_session_failure::RdpDetailedCode::LogonRightDenied => {
                RdpFailureKind::AuthOrDomainFormat
            }
            crate::rdp_session_failure::RdpDetailedCode::KerberosSpnMismatch
            | crate::rdp_session_failure::RdpDetailedCode::ClockSkew => {
                RdpFailureKind::NlaCredSspRejected
            }
            crate::rdp_session_failure::RdpDetailedCode::GatewayCapDenied
            | crate::rdp_session_failure::RdpDetailedCode::GatewayRapDenied => {
                RdpFailureKind::GatewayRejected
            }
            crate::rdp_session_failure::RdpDetailedCode::DisconnectedByOtherConnection => {
                RdpFailureKind::Other
            }
        };
    }

    let mut cause = error.source();
    while let Some(err) = cause {
        if let Some(rustls_err) = err.downcast_ref::<rustls::Error>() {
            let msg = rustls_err.to_string().to_ascii_lowercase();
            if msg.contains("unexpected eof") || msg.contains("close_notify") {
                return RdpFailureKind::PortUnreachableOrTimeout;
            }
            return RdpFailureKind::TlsCertificateUntrusted;
        }
        if err.is::<ProxyIoError>() {
            return RdpFailureKind::PortUnreachableOrTimeout;
        }
        if let Some(io_err) = err.downcast_ref::<std::io::Error>() {
            if matches!(
                io_err.kind(),
                std::io::ErrorKind::TimedOut
                    | std::io::ErrorKind::ConnectionRefused
                    | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::UnexpectedEof
                    | std::io::ErrorKind::BrokenPipe
                    | std::io::ErrorKind::NotConnected
            ) {
                return RdpFailureKind::PortUnreachableOrTimeout;
            }
        }
        cause = err
            .downcast_ref::<std::io::Error>()
            .and_then(std::io::Error::get_ref)
            .map(|inner| inner as &(dyn std::error::Error + 'static))
            .or_else(|| err.source());
    }

    if in_gateway_stage {
        return RdpFailureKind::GatewayRejected;
    }

    let from_text = classify_rdp_error_text(&report);
    if from_text != RdpFailureKind::Other {
        return from_text;
    }

    if ironrdp_client::rdp::is_retryable_connection_error(error) {
        RdpFailureKind::PortUnreachableOrTimeout
    } else {
        RdpFailureKind::Other
    }
}

pub fn connection_failure_label(error: &ironrdp_client::rdp::ConnectorError) -> &'static str {
    use ironrdp_client::rdp::ConnectorErrorKind;
    use std::error::Error as _;
    match error.kind() {
        ConnectorErrorKind::Credssp(_) | ConnectorErrorKind::AccessDenied => {
            return "msg.68bde03e794bfbcf"
        }
        ConnectorErrorKind::Negotiation(_) => return "msg.6ed4da1ff2f47a5f",
        _ => {}
    }
    let gw_class = ironrdp_client::rdp::classify_gateway_error(error);
    if let Some(gw_class) = gw_class {
        match gw_class {
            ironrdp_client::rdp::GatewayFailureClass::AuthDenied => {
                return "msg.68bde03e794bfbcf"
            }
            ironrdp_client::rdp::GatewayFailureClass::PolicyOrGatewayDenied => {
                return "msg.55720a135c10b1eb"
            }
            ironrdp_client::rdp::GatewayFailureClass::TunnelError => {}
        }
    }
    let mut cause = error.source();
    while let Some(error) = cause {
        if let Some(rustls_err) = error.downcast_ref::<rustls::Error>() {
            let msg = rustls_err.to_string().to_ascii_lowercase();
            if msg.contains("unexpected eof") || msg.contains("close_notify") {
                return "msg.fa570eaaf1a7f101";
            }
            return "msg.6db3d415068c3ed0";
        }
        if let Some(error) = error.downcast_ref::<ProxyIoError>() {
            return if error.using_proxy {
                "msg.ef529dbd11ffebf2"
            } else {
                "msg.fa570eaaf1a7f101"
            };
        }
        if let Some(error) = error.downcast_ref::<SshForwardError>() {
            return error.label();
        }
        if error.is::<ironrdp_client::ServerRedirectionDisabled>() {
            return "msg.79eecf4b62d81d3b";
        }
        cause = error
            .downcast_ref::<std::io::Error>()
            .and_then(std::io::Error::get_ref)
            .map(|error| error as &(dyn std::error::Error + 'static))
            .or_else(|| error.source());
    }
    if matches!(
        gw_class,
        Some(ironrdp_client::rdp::GatewayFailureClass::TunnelError)
    ) {
        return "msg.3980a929ce8c48c5";
    }
    if ironrdp_client::rdp::is_retryable_connection_error(error) {
        "msg.fa570eaaf1a7f101"
    } else {
        "msg.243c5cebe7d85fa5"
    }
}

struct CancelOnDrop(Option<Arc<AtomicBool>>);
impl CancelOnDrop {
    fn new(flag: Arc<AtomicBool>) -> Self {
        Self(Some(flag))
    }
    fn disarm(&mut self) {
        self.0 = None;
    }
}
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if let Some(flag) = self.0.take() {
            flag.store(true, Ordering::Release);
        }
    }
}

fn configure_rdp_tcp_stream(
    stream: tokio::net::TcpStream,
) -> std::io::Result<tokio::net::TcpStream> {
    let std_stream = stream.into_std()?;
    let _ = quasar_base::net_keepalive::configure_persistent_socket(
        &std_stream,
        quasar_base::net_keepalive::DEFAULT_KEEPALIVE_SECS,
    );
    std_stream.set_nonblocking(true)?;
    tokio::net::TcpStream::from_std(std_stream)
}

async fn direct_tcp_stream(
    host: &str,
    port: u16,
    timeout: Duration,
) -> std::io::Result<tokio::net::TcpStream> {
    let bare = normalize_host_literal(host);
    let deadline = tokio::time::Instant::now() + timeout;
    let lookup_timeout = deadline.saturating_duration_since(tokio::time::Instant::now());
    let addresses: Vec<std::net::SocketAddr> = tokio::time::timeout(
        lookup_timeout,
        tokio::net::lookup_host((bare, port)),
    )
    .await
    .map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            ProxyIoError {
                source: std::io::Error::from(std::io::ErrorKind::TimedOut).into(),
                using_proxy: false,
            },
        )
    })?
    .map_err(|err| {
        std::io::Error::new(
            err.kind(),
            ProxyIoError {
                source: err.into(),
                using_proxy: false,
            },
        )
    })?
    .take(8)
    .collect();
    if addresses.is_empty() {
        return Err(std::io::Error::other(ProxyIoError {
            source: anyhow::anyhow!(RdpText("msg.fa570eaaf1a7f101")),
            using_proxy: false,
        }));
    }
    let mut last = None;
    for (index, address) in addresses.iter().enumerate() {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let share = remaining / (addresses.len() - index) as u32;
        if share.is_zero() {
            let err = std::io::Error::from(std::io::ErrorKind::TimedOut);
            return Err(std::io::Error::new(
                err.kind(),
                ProxyIoError {
                    source: err.into(),
                    using_proxy: false,
                },
            ));
        }
        match tokio::time::timeout(share, tokio::net::TcpStream::connect(address)).await {
            Ok(Ok(stream)) => return configure_rdp_tcp_stream(stream),
            Ok(Err(error)) => last = Some(error),
            Err(_) => last = Some(std::io::Error::from(std::io::ErrorKind::TimedOut)),
        }
    }
    let err = last.unwrap_or_else(|| std::io::Error::from(std::io::ErrorKind::TimedOut));
    Err(std::io::Error::new(
        err.kind(),
        ProxyIoError {
            source: err.into(),
            using_proxy: false,
        },
    ))
}

async fn proxy_tcp_stream(
    host: String,
    port: u16,
    timeout: Option<Duration>,
) -> std::io::Result<tokio::net::TcpStream> {
    routed_tcp_stream_cancellable(host, port, timeout, None)
        .await
        .map(|(stream, _)| stream)
}

async fn routed_tcp_stream(
    host: String,
    port: u16,
    timeout: Option<Duration>,
) -> std::io::Result<(tokio::net::TcpStream, bool)> {
    routed_tcp_stream_cancellable(host, port, timeout, None).await
}

async fn routed_tcp_stream_cancellable(
    host: String,
    port: u16,
    timeout: Option<Duration>,
    external_stop: Option<Arc<AtomicBool>>,
) -> std::io::Result<(tokio::net::TcpStream, bool)> {
    let connect_timeout = timeout.unwrap_or(CONNECT_TIMEOUT);
    if external_stop
        .as_ref()
        .is_some_and(|stop| stop.load(Ordering::Acquire))
    {
        return Err(std::io::Error::from(std::io::ErrorKind::ConnectionAborted));
    }
    let bare = normalize_host_literal(&host);
    if !crate::network_proxy::connection_uses_proxy(bare) {
        let stream = direct_tcp_stream(bare, port, connect_timeout).await?;
        return Ok((stream, true));
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let mut drop_guard = CancelOnDrop::new(cancel.clone());
    let task_cancel = cancel.clone();
    let result = tokio::task::spawn_blocking(move || {
        let (using_proxy, result) = crate::network_proxy::connect_with_route_cancellable(
            &host,
            port,
            connect_timeout,
            &task_cancel,
        );
        result
            .map(|stream| (stream, !using_proxy))
            .map_err(|source| ProxyIoError {
                source,
                using_proxy,
            })
    })
    .await;
    drop_guard.disarm();
    result
        .map_err(|_| std::io::Error::other(RdpText("msg.70f5095c6c5bc2e5")))?
        .map_err(std::io::Error::other)
        .and_then(|(stream, direct)| {
            let _ = quasar_base::net_keepalive::configure_persistent_socket(
                &stream,
                quasar_base::net_keepalive::DEFAULT_KEEPALIVE_SECS,
            );
            stream.set_nonblocking(true)?;
            Ok((tokio::net::TcpStream::from_std(stream)?, direct))
        })
}

#[derive(Debug)]
enum SshForwardError {
    WrongDestination,
    Connect(std::io::Error),
}

impl SshForwardError {
    fn label(&self) -> &'static str {
        match self {
            Self::WrongDestination => "msg.553495b451e981b7",
            Self::Connect(_) => "msg.c88dca68491a81da",
        }
    }
}

impl std::fmt::Display for SshForwardError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        RdpText(self.label()).fmt(f)
    }
}

impl std::error::Error for SshForwardError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::WrongDestination => None,
            Self::Connect(error) => Some(error),
        }
    }
}

pub(crate) fn routed_tcp_connector() -> ironrdp_client::config::TcpConnector {
    Arc::new(|host, port, timeout| Box::pin(routed_tcp_stream(host, port, timeout)))
}



fn tcp_connector_with_stop(
    profile: &Profile,
    stop: Option<Arc<AtomicBool>>,
) -> ironrdp_client::config::TcpConnector {
    if profile.vmconnect.is_some() {
        let port = profile.port;
        return Arc::new(move |host, destination_port, timeout| {
            Box::pin(async move {
                if !host.eq_ignore_ascii_case("localhost") || port != destination_port {
                    return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
                }
                let loopback = std::net::SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, port);
                let socket = tokio::time::timeout(
                    timeout.unwrap_or(CONNECT_TIMEOUT),
                    tokio::net::TcpStream::connect(loopback),
                )
                .await
                .map_err(|_| std::io::Error::from(std::io::ErrorKind::TimedOut))??;
                let socket = configure_rdp_tcp_stream(socket)?;
                Ok((socket, true))
            })
        });
    }
    let Some(local_port) = profile.ssh_forward_port else {
        return Arc::new(move |host, port, timeout| {
            let stop = stop.clone();
            Box::pin(routed_tcp_stream_cancellable(host, port, timeout, stop))
        });
    };
    let destination = Destination::from_parts(&profile.host, profile.port);
    Arc::new(move |host, port, timeout| {
        let stop = stop.clone();
        let matches_destination =
            destination.name().eq_ignore_ascii_case(&host) && destination.port() == port;
        Box::pin(async move {
            if stop
                .as_ref()
                .is_some_and(|flag| flag.load(Ordering::Acquire))
            {
                return Err(std::io::Error::from(std::io::ErrorKind::ConnectionAborted));
            }
            if !matches_destination {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    SshForwardError::WrongDestination,
                ));
            }
            let loopback = std::net::SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, local_port);
            let deadline = tokio::time::Instant::now() + timeout.unwrap_or(CONNECT_TIMEOUT);
            let connect = tokio::net::TcpStream::connect(loopback);
            tokio::pin!(connect);
            let stream = loop {
                if stop
                    .as_ref()
                    .is_some_and(|flag| flag.load(Ordering::Acquire))
                {
                    return Err(std::io::Error::from(std::io::ErrorKind::ConnectionAborted));
                }
                let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                if remaining.is_zero() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        SshForwardError::Connect(std::io::Error::from(std::io::ErrorKind::TimedOut)),
                    ));
                }
                let step = remaining.min(Duration::from_millis(50));
                tokio::select! {
                    result = &mut connect => {
                        break result.map_err(|error| {
                            std::io::Error::new(error.kind(), SshForwardError::Connect(error))
                        })?;
                    }
                    _ = tokio::time::sleep(step) => {}
                }
            };
            let stream = configure_rdp_tcp_stream(stream)
                .map_err(|error| std::io::Error::new(error.kind(), SshForwardError::Connect(error)))?;
            Ok((stream, false))
        })
    })
}





pub(crate) fn guard_engine<T>(work: impl FnOnce() -> T) -> std::result::Result<T, RdpText> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).map_err(|payload| {
        let message = payload
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
            .unwrap_or("non-string panic payload");
        tracing::error!(panic = %message, "RDP engine worker panicked");
        RdpText("msg.de3052d02dce0f37")
    })
}

pub(crate) fn initialize_tls_provider() {
    install_auth_network_gate();
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
}

fn run_worker(faults: &mpsc::Sender<Fault>, work: impl FnOnce()) {
    if guard_engine(work).is_err() {
        let _ = faults.send(Fault::WorkerPanic);
    }
}

#[cfg(windows)]
fn windows_timezone() -> Option<ironrdp_pdu::rdp::client_info::TimezoneInfo> {
    use windows_sys::Win32::System::Time::{
        GetTimeZoneInformation, TIME_ZONE_ID_INVALID, TIME_ZONE_INFORMATION,
    };

    let mut zone = std::mem::MaybeUninit::<TIME_ZONE_INFORMATION>::uninit();
    let phase = unsafe { GetTimeZoneInformation(zone.as_mut_ptr()) };
    if phase == TIME_ZONE_ID_INVALID {
        return None;
    }
    Some(windows_timezone_info(unsafe { zone.assume_init() }, phase))
}

#[cfg(windows)]
fn windows_timezone_info(
    zone: windows_sys::Win32::System::Time::TIME_ZONE_INFORMATION,
    phase: u32,
) -> ironrdp_pdu::rdp::client_info::TimezoneInfo {
    use ironrdp_pdu::rdp::client_info::{
        DayOfWeek, DayOfWeekOccurrence, Month, OptionalSystemTime, SystemTime, TimezoneInfo,
    };
    use windows_sys::Win32::Foundation::SYSTEMTIME;

    fn transition(time: SYSTEMTIME) -> Option<SystemTime> {
        const MONTHS: [Month; 12] = [
            Month::January,
            Month::February,
            Month::March,
            Month::April,
            Month::May,
            Month::June,
            Month::July,
            Month::August,
            Month::September,
            Month::October,
            Month::November,
            Month::December,
        ];
        const DAYS: [DayOfWeek; 7] = [
            DayOfWeek::Sunday,
            DayOfWeek::Monday,
            DayOfWeek::Tuesday,
            DayOfWeek::Wednesday,
            DayOfWeek::Thursday,
            DayOfWeek::Friday,
            DayOfWeek::Saturday,
        ];
        const OCCURRENCES: [DayOfWeekOccurrence; 5] = [
            DayOfWeekOccurrence::First,
            DayOfWeekOccurrence::Second,
            DayOfWeekOccurrence::Third,
            DayOfWeekOccurrence::Fourth,
            DayOfWeekOccurrence::Last,
        ];
        if time.wYear != 0
            || time.wHour > 23
            || time.wMinute > 59
            || time.wSecond > 59
            || time.wMilliseconds > 999
        {
            return None;
        }
        Some(SystemTime {
            month: *MONTHS.get(usize::from(time.wMonth.checked_sub(1)?))?,
            day_of_week: *DAYS.get(usize::from(time.wDayOfWeek))?,
            day: *OCCURRENCES.get(usize::from(time.wDay.checked_sub(1)?))?,
            hour: time.wHour,
            minute: time.wMinute,
            second: time.wSecond,
            milliseconds: time.wMilliseconds,
        })
    }

    let name = |name: &[u16]| {
        String::from_utf16_lossy(name.split(|unit| *unit == 0).next().unwrap_or_default())
    };
    let standard_date = transition(zone.StandardDate);
    let daylight_date = transition(zone.DaylightDate);
    if phase != 0 && standard_date.is_some() && daylight_date.is_some() {
        return TimezoneInfo {
            bias: zone.Bias,
            standard_name: name(&zone.StandardName),
            standard_date: OptionalSystemTime(standard_date),
            standard_bias: zone.StandardBias,
            daylight_name: name(&zone.DaylightName),
            daylight_date: OptionalSystemTime(daylight_date),
            daylight_bias: zone.DaylightBias,
        };
    }
    let (active_name, adjustment) = match phase {
        1 => (name(&zone.StandardName), zone.StandardBias),
        2 => (name(&zone.DaylightName), zone.DaylightBias),
        _ => (name(&zone.StandardName), 0),
    };
    TimezoneInfo {
        bias: zone.Bias.saturating_add(adjustment),
        standard_name: active_name,
        ..TimezoneInfo::default()
    }
}

#[cfg(not(windows))]
fn unix_timezone() -> Option<ironrdp_pdu::rdp::client_info::TimezoneInfo> {
    use ironrdp_pdu::rdp::client_info::TimezoneInfo;
    let offset_secs = chrono::Local::now().offset().local_minus_utc();
    let bias = -(offset_secs / 60);
    let standard_name = std::env::var("TZ")
        .ok()
        .filter(|tz| !tz.trim().is_empty())
        .unwrap_or_else(|| format!("UTC{:+03}:{:02}", offset_secs / 3600, (offset_secs.abs() % 3600) / 60));
    Some(TimezoneInfo {
        bias,
        standard_name,
        ..TimezoneInfo::default()
    })
}

impl Connection {
    

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn test_channels(
        frame: Frame,
    ) -> (
        Self,
        tokio::sync::mpsc::Receiver<RdpInputEvent>,
        tokio::sync::mpsc::Sender<RdpOutputEvent>,
    ) {
        Self::test_channels_with_input_capacity(frame, 1)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn test_channels_with_input_capacity(
        frame: Frame,
        capacity: usize,
    ) -> (
        Self,
        tokio::sync::mpsc::Receiver<RdpInputEvent>,
        tokio::sync::mpsc::Sender<RdpOutputEvent>,
    ) {
        let (input, input_events) = RdpInputSender::channel(capacity);
        let (output, events) = tokio::sync::mpsc::channel(4);
        let dimensions = (frame.width, frame.height);
        let connection = Self {
            parameters: SessionParameters::default(),
            events,
            certificates: mpsc::channel().1,
            faults: mpsc::channel().1,
            frame: Arc::new(Mutex::new(FrameMailbox {
                cursor: None,
                latest: Some(frame),
                partials: Vec::new(),
                dimensions,
            })),
            input,
            stop: Arc::default(),
            worker: None,
        };
        (connection, input_events, output)
    }

    

    #[allow(dead_code)]
    pub fn start(
        profile: &Profile,
        password: Zeroizing<String>,
        gateway_password: Zeroizing<String>,
    ) -> Result<Self> {
        Self::start_with_card(profile, password, gateway_password, Zeroizing::default())
    }

    pub(crate) fn test_connection(
        profile: &Profile,
        password: Zeroizing<String>,
        gateway_password: Zeroizing<String>,
        card_pin: Zeroizing<String>,
        gateway_card_pin: Zeroizing<String>,
        stop: Arc<AtomicBool>,
    ) -> Result<()> {
        let mut connection = Self::start_with_devices(
            profile,
            password,
            gateway_password,
            card_pin,
            gateway_card_pin,
            #[cfg(windows)]
            None,
            #[cfg(windows)]
            false,
            false,
        )?;
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            if stop.load(Ordering::Acquire) {
                drop(connection);
                bail!(RdpText("msg.8fbe9b75cbdfbfa6"));
            }
            if std::time::Instant::now() >= deadline {
                drop(connection);
                bail!(RdpText("msg.d9e8041d1f257a7c"));
            }
            while let Ok(cert) = connection.certificates.try_recv() {
                if cert.previous.is_some() {
                    let _ = cert.answer.send(Trust::Reject);
                    drop(connection);
                    bail!(RdpText("msg.5d40c677792584c8"));
                }
                let _ = cert.answer.send(Trust::Once);
            }
            if let Ok(fault) = connection.faults.try_recv() {
                drop(connection);
                bail!("{}", fault.display());
            }
            match connection.events.try_recv() {
                Ok(RdpOutputEvent::Connected | RdpOutputEvent::LoginComplete) => {
                    drop(connection);
                    return Ok(());
                }
                Ok(RdpOutputEvent::ConnectionFailure(error)) => {
                    let label = crate::i18n::text(connection_failure_label(&error));
                    let detail = error.report().to_string();
                    drop(connection);
                    bail!("{label}: {detail}");
                }
                Ok(RdpOutputEvent::Terminated(reason)) => {
                    drop(connection);
                    bail!("{reason:?}");
                }
                Ok(_) => {}
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                    if let Ok(fault) = connection.faults.try_recv() {
                        bail!("{}", fault.display());
                    }
                    bail!(RdpText("msg.243c5cebe7d85fa5"));
                }
                Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {
                    thread::sleep(Duration::from_millis(25));
                }
            }
        }
    }

    #[allow(dead_code)]
    pub fn start_with_card(
        profile: &Profile,
        password: Zeroizing<String>,
        gateway_password: Zeroizing<String>,
        card_pin: Zeroizing<String>,
    ) -> Result<Self> {
        Self::start_with_devices(
            profile, password, gateway_password, card_pin, Zeroizing::default(),
            #[cfg(windows)]
            None,
            #[cfg(windows)]
            false,
            false,
        )
    }

    pub(crate) fn start_with_devices(
        profile: &Profile,
        password: Zeroizing<String>,
        gateway_password: Zeroizing<String>,
        card_pin: Zeroizing<String>,
        gateway_card_pin: Zeroizing<String>,
        #[cfg(windows)] camera: Option<crate::rdp_camera::CameraGrant>,
        #[cfg(windows)] webauthn: bool,
        usb: bool,
    ) -> Result<Self> {
        Self::start_with_location(
            profile, password, gateway_password, card_pin, gateway_card_pin,
            #[cfg(windows)] camera,
            #[cfg(windows)] webauthn,
            usb,
            false,
            false,
            #[cfg(windows)] None,
        )
    }

    pub(crate) fn start_with_location(
        profile: &Profile,
        password: Zeroizing<String>,
        gateway_password: Zeroizing<String>,
        card_pin: Zeroizing<String>,
        gateway_card_pin: Zeroizing<String>,
        #[cfg(windows)] camera: Option<crate::rdp_camera::CameraGrant>,
        #[cfg(windows)] webauthn: bool,
        usb: bool,
        location_requested: bool,
        trace: bool,
        #[cfg(windows)] webauthn_parent_hwnd: Option<isize>,
    ) -> Result<Self> {
        if !crate::enterprise_policy::current().allow_rdp {
            bail!(RdpText("msg.596ebff47c93b467"));
        }
        profile.validate()?;
        if location_requested && !profile.manual_location_available() {
            bail!(RdpText("msg.bd5994fb1644f4e4"));
        }
        if usb && (profile.vmconnect.is_some() || profile.remote_app.is_some()) {
            bail!(RdpText("msg.93c1057fab4153b4"));
        }
        #[cfg(windows)]
        let gateway_card_request = GatewayCardRequest::new(profile, gateway_card_pin, &gateway_password)?;
        #[cfg(not(windows))]
        drop(gateway_card_pin);
        #[cfg(windows)]
        let camera = camera.map(|grant| {
            if profile.vmconnect.is_some() {
                bail!(RdpText("msg.62623ffb1cc4dd7f"));
            }
            grant.into_config(&profile.credential_key())
                .ok_or_else(|| RdpText("msg.62623ffb1cc4dd7f").into())
        }).transpose()?;
        #[cfg(windows)]
        let camera_requested = camera.is_some();
        #[cfg(not(windows))]
        let camera_requested = false;
        #[cfg(not(windows))]
        let webauthn = false;
        if webauthn && profile.vmconnect.is_some() {
            bail!(RdpText("msg.0acc0634c9be3866"));
        }
        if profile.smartcard_login {
            if card_pin.is_empty() || card_pin.encode_utf16().count() > 128 || card_pin.chars().any(char::is_control) {
                bail!(RdpText("msg.af09cac102e50942"));
            }
        } else if profile.requires_password() && password.is_empty() {
            if profile.nla {
                bail!(RdpText("msg.451db1a741922100"));
            }
            bail!(RdpText("msg.e679eb124f78d3db"));
        }
        if profile.requires_gateway_password() && gateway_password.is_empty() {
            bail!(RdpText("msg.e679eb124f78d3db"));
        }
        #[cfg(windows)]
        let card_request = profile.smartcard_login.then(|| (
            profile.smartcard_upn().expect("validated UPN"),
            profile.smartcard_hash().expect("validated certificate fingerprint"),
            card_pin,
            profile.gateway_mode != GatewayMode::Disabled && profile.gateway_same_account,
        ));
        initialize_tls_provider();
        static GATEWAY_CONNECTOR: std::sync::Once = std::sync::Once::new();
        GATEWAY_CONNECTOR.call_once(|| {
            ironrdp_client::config::set_gateway_tcp_connector(Arc::new(|host, port| {
                Box::pin(proxy_tcp_stream(host, port, Some(CONNECT_TIMEOUT)))
            }));
        });
        let (certificate_sender, certificates) = mpsc::sync_channel(4);
        let mut signals = WorkerSignals::new(certificates);
        signals.trace = trace;
        let verify_stop = signals.stop.clone();
        let verify_faults = signals.fault_sender.clone();
        let trusted_for_session = Mutex::new(std::collections::HashSet::new());
        let callback_gateway = if profile.gateway_mode != GatewayMode::Disabled {
            parse_gateway_authority(&profile.gateway_endpoint)
                .map(|(gw_host, gw_port)| {
                    let authority = format_pin_host_port(&gw_host, gw_port);
                    (gw_host, authority)
                })
        } else {
            None
        };
        let callback_ssh_forward = profile.ssh_forward_port.is_some();
        let callback: ironrdp_tls::CertificateValidationCallback =
            Arc::new(move |der, endpoint, reason| {
                let handshake = ironrdp_tls::CertificateDecisionToken::current();
                let cancelled = || verify_stop.load(Ordering::Acquire)
                    || handshake.as_ref().is_some_and(ironrdp_tls::CertificateDecisionToken::is_cancelled);
                if cancelled() {
                    return false;
                }
                let normalized_ep = normalize_endpoint(endpoint);
                let route_tag = if let Some((gw_host, gw_auth)) = &callback_gateway {
                    if normalized_ep == *gw_auth {
                        proxy_route_tag_for_host(gw_host)
                    } else {
                        Some(format!("gw:{gw_auth}"))
                    }
                } else if callback_ssh_forward {
                    Some("ssh".to_owned())
                } else {
                    proxy_route_tag_for_host(extract_endpoint_host(endpoint))
                };
                let pin_key = pin_key_for_route(endpoint, route_tag.as_deref());
                let identity = (normalize_endpoint(&pin_key), Sha256::digest(der), reason.to_owned());
                if trusted_for_session.lock().is_ok_and(|trusted| trusted.contains(&identity)) {
                    return !cancelled();
                }
                match check_certificate_for_route(
                    der,
                    endpoint,
                    &pin_key,
                    route_tag.as_deref(),
                    reason,
                    &certificate_sender,
                    &verify_stop,
                ) {
                    Ok(true) if !cancelled() => {
                        if let Ok(mut trusted) = trusted_for_session.lock() {
                            trusted.insert(identity);
                        }
                        true
                    }
                    Ok(_) => false,
                    Err(error) => {
                        let _ = verify_faults.send(Fault::Certificate(error));
                        false
                    }
                }
            });
        let mut performance = PerformanceFlags::empty();
        if !profile.wallpaper {
            performance |= PerformanceFlags::DISABLE_WALLPAPER;
        }
        if !profile.themes {
            performance |= PerformanceFlags::DISABLE_THEMING;
        }
        if !profile.window_drag {
            performance |= PerformanceFlags::DISABLE_FULLWINDOWDRAG;
        }
        if !profile.menu_animations {
            performance |= PerformanceFlags::DISABLE_MENUANIMATIONS;
        }
        if profile.font_smoothing {
            performance |= PerformanceFlags::ENABLE_FONT_SMOOTHING;
        }
        if profile.composition {
            performance |= PerformanceFlags::ENABLE_DESKTOP_COMPOSITION;
        }
        let guard = match profile.credential_guard {
            CredentialGuard::Disabled => ironrdp_client::config::RemoteGuardMode::Disabled,
            CredentialGuard::Negotiate => ironrdp_client::config::RemoteGuardMode::Negotiate,
            CredentialGuard::Kerberos => ironrdp_client::config::RemoteGuardMode::Kerberos,
            CredentialGuard::Ntlm => ironrdp_client::config::RemoteGuardMode::Ntlm,
        };
        let mut builder = ConfigBuilder::new()
            .with_destination(Destination::from_parts(
                normalize_host_literal(&profile.host),
                profile.port,
            ))
            .with_username(if profile.vmconnect.is_some() { "" } else { &profile.username })
            .with_password(if profile.smartcard_login || profile.vmconnect.is_some() { "" } else { password.as_str() })
            .with_domain(if profile.vmconnect.is_some() { "" } else { &profile.domain })
            .with_client_name(profile.client_name.trim())
            .with_client_build(CLIENT_BUILD)
            .with_client_dir("QUASAR")
            .with_desktop_width(profile.desktop_width())
            .with_desktop_height(profile.desktop_height())
            .with_desktop_scale_factor(profile.scale)
            .with_device_scale_factor(Profile::device_scale(profile.scale))
            .with_desktop_physical_size(profile.physical_size().0, profile.physical_size().1)
            .with_tls(!profile.nla || profile.vmconnect.is_some())
            .with_credssp(profile.nla)
            .with_autologon(profile.vmconnect.is_none() && (profile.smartcard_login || !password.is_empty()))
            .with_certificate_validation(ironrdp_tls::CertificateValidation::Strict)
            .with_server_pointer(true)
            .with_pointer_software_rendering(false)
            .with_compression(profile.bulk_compression)
            .with_compression_type(profile.bulk_compression.then_some(
                ironrdp_pdu::rdp::client_info::CompressionType::K64,
            ))
            .with_h264_decoder(None)
            .with_relative_mouse_input(profile.relative_mouse_enabled())
            .with_graphics_pipeline(profile.graphics_pipeline_enabled())
            .with_egfx_persistent_cache(profile.graphics_cache_path())
            .with_administrative_session(profile.administrative)
            .with_connection_type(match profile.link {
                Link::Adaptive => ConnectionType::Autodetect,
                Link::Fast => ConnectionType::Lan,
                Link::Slow => ConnectionType::Modem,
            })
            .with_color_depth(profile.color_depth)
            .with_lossy_compression(profile.lossy)
            .with_performance_flags(performance)
            .with_remote_guard_mode(guard)
            .with_rdpdr(profile.rdpdr_enabled())
            .with_smartcard(cfg!(windows) && profile.smartcard)
            .with_printers(cfg!(windows) && profile.printer)
            .with_ports(cfg!(windows) && profile.ports)
            .with_sound(profile.sound)
            .with_audio_quality_mode(match profile.audio_quality {
                AudioQuality::Dynamic => ironrdp_client::config::AudioQualityMode::Dynamic,
                AudioQuality::Medium => ironrdp_client::config::AudioQualityMode::Medium,
                AudioQuality::High => ironrdp_client::config::AudioQualityMode::High,
            })
            .with_audio_capture(profile.microphone)
            .with_clipboard(if profile.clipboard_enabled() {
                ClipboardType::Enable
            } else {
                ClipboardType::Disable
            })
            .with_clipboard_policy(profile.clipboard_settings.policy())
            .with_tcp_connect_attempt_timeout(CONNECT_TIMEOUT)
            .with_server_redirection_disabled(
                profile.ssh_forward_port.is_some() || profile.vmconnect.is_some() || camera_requested || webauthn || usb || location_requested,
            )
            .with_location_redirection(location_requested)
            .with_udp_transport(profile.allow_udp_sideband())
            .with_tcp_connector(tcp_connector_with_stop(profile, Some(signals.stop.clone())));
        if profile.classic_glyphs && profile.classic_glyphs_available() {
            builder = builder
                .with_experimental_classic_glyphs(true)
                .with_codecs(vec!["remotefx:off".to_owned()]);
        }
        if !webauthn && profile.credential_guard == CredentialGuard::Disabled {
            builder = builder.with_certificate_validation_callback(callback);
        }
        builder = builder.with_runtime_usb(usb);
        #[cfg(windows)]
        {
            builder = builder.with_webauthn(webauthn);
            if let Some(hwnd) = webauthn_parent_hwnd.filter(|_| webauthn) {
                builder = builder.with_webauthn_parent_hwnd(hwnd);
            }
        }
        #[cfg(windows)]
        if let Some(camera) = camera {
            builder = builder.with_cameras(camera);
        }
        #[cfg(windows)]
        if let Some(vm) = &profile.vmconnect {
            let mode = match vm.mode {
                crate::rdp_vmconnect::VmConnectMode::Basic => ironrdp_client::config::VmConnectMode::Basic,
                crate::rdp_vmconnect::VmConnectMode::Enhanced => ironrdp_client::config::VmConnectMode::Enhanced,
            };
            builder = builder
                .with_vmconnect_mode(vm.id.as_str(), mode)
                .with_vmconnect_current_user(true);
        }
        if profile.sound_on_server {
            builder = builder.with_server_audio();
        }
        if profile.keepalive_seconds != 0 {
            builder = builder.with_input_keepalive_interval(Duration::from_secs(
                profile.keepalive_seconds.into(),
            ));
        }
        if !profile.load_balance_info.is_empty() {
            builder = builder.with_load_balance_info(&profile.load_balance_info);
        }
        #[cfg(windows)]
        let system_timezone = {
            builder = builder.with_platform(MajorPlatformType::WINDOWS);
            if let Some(zone) = windows_timezone() {
                builder = builder.with_timezone_info(zone);
                true
            } else {
                false
            }
        };
        #[cfg(not(windows))]
        let system_timezone = {
            builder = builder.with_platform(MajorPlatformType::UNIX);
            if let Some(zone) = unix_timezone() {
                builder = builder.with_timezone_info(zone);
                true
            } else {
                false
            }
        };
        #[cfg(any(windows, target_os = "linux"))]
        if profile.uses_local_monitors() {
            let (layout, extended, width, height) =
                physical_layout(profile, local_monitors())?;
            let primary = &extended.extended_monitors_info[0];
            builder = builder
                .with_desktop_width(width)
                .with_desktop_height(height)
                .with_desktop_orientation(primary.orientation)
                .with_desktop_scale_factor(primary.desktop_scale_factor)
                .with_device_scale_factor(primary.device_scale_factor)
                .with_desktop_physical_size(primary.physical_width, primary.physical_height)
                .with_monitor_layout(layout)
                .with_monitor_extended_layout(extended);
        }
        if profile.uses_virtual_monitor_grid() {
            builder = builder.with_monitor_layout(profile.monitor_layout()?);
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        if profile.uses_local_monitors() {
            bail!(RdpText("msg.99379237b59c3804"));
        }
        if let Some(app) = &profile.remote_app {
            builder = builder.with_remote_application_launch(
                app.program.clone(),
                app.arguments.clone(),
                app.directory.clone(),
            );
        } else if profile.vmconnect.is_none() && !profile.alternate_shell.trim().is_empty() {
            builder = builder.with_alternate_shell(profile.alternate_shell.trim());
            if !profile.work_dir.trim().is_empty() {
                builder = builder.with_work_dir(profile.work_dir.trim());
            }
        }
        if profile.keyboard_layout != 0 {
            builder = builder.with_keyboard_layout(profile.keyboard_layout);
        }
        if profile.gateway_mode != GatewayMode::Disabled {
            builder = builder
                .with_gateway_username(if profile.uses_gateway_smartcard() {
                    profile.gateway_smartcard_upn().expect("validated gateway UPN")
                } else {
                    profile.gateway_login()
                })
                .with_gateway_password(if profile.uses_gateway_smartcard() {
                    ""
                } else if profile.gateway_same_account {
                    if profile.smartcard_login { "" } else { password.as_str() }
                } else {
                    gateway_password.as_str()
                })
                .with_transport(if profile.gateway_rpch {
                    TransportKind::GatewayRpch {
                        endpoint: profile.gateway_endpoint.trim().to_owned(),
                        prefer_direct: profile.gateway_mode == GatewayMode::Detect,
                    }
                } else {
                    TransportKind::Gateway {
                        endpoint: profile.gateway_endpoint.trim().to_owned(),
                        prefer_direct: profile.gateway_mode == GatewayMode::Detect,
                    }
                });
        }
        let config = builder.build().context(RdpText("msg.0eb6fe3855e4757c"))?;
        drop(password);
        drop(gateway_password);
        let redirect_profile = profile.rdpdr_enabled().then(|| profile.clone());
        let force_slow_path_input = profile.force_slow_path_input;
        let reconnect_attempts = (profile.vmconnect.is_none()
            && !profile.smartcard_login
            && !profile.uses_gateway_smartcard()
            && profile.credential_guard == CredentialGuard::Disabled
            && profile.reconnect_attempts > 0)
            .then_some(profile.reconnect_attempts.min(20));
        Self::spawn_engine(config, signals, system_timezone, move |client, faults| {
            let mut client = client.with_slow_path_input(force_slow_path_input);
            if let Some(attempts) = reconnect_attempts {
                client = client.with_auto_reconnect(attempts);
            }
            #[cfg(windows)]
            if let Some((upn, hash, pin, use_at_gateway)) = card_request {
                match crate::rdp_smartcard::resolve(&upn, &hash, pin)
                    .and_then(|card| client.with_windows_smart_card(card, use_at_gateway))
                {
                    Ok(configured) => client = configured,
                    Err(error) => {
                        let _ = faults.send(Fault::SmartCard(error));
                        return None;
                    }
                }
            }
            #[cfg(windows)]
            if let Some(gateway) = gateway_card_request {
                match crate::rdp_smartcard::resolve(&gateway.upn, &gateway.fingerprint, gateway.pin)
                    .and_then(|card| client.with_windows_gateway_smart_card(&gateway.endpoint, card))
                {
                    Ok(configured) => client = configured,
                    Err(error) => {
                        let _ = faults.send(Fault::SmartCard(error));
                        return None;
                    }
                }
            }
            if let Some(profile) = redirect_profile {
                match rdpdr_factory(&profile) {
                    Ok(factory) => client = client.with_rdpdr_backend_factory(factory),
                    Err(error) => {
                        let _ = faults.send(Fault::Redirection(error));
                        return None;
                    }
                }
            }
            Some(client)
        })
    }

    pub(crate) fn start_entra(
        session: crate::rdp_entra_worker::ReadyEntraSession,
        generation: u64,
    ) -> Result<Self> {
        use crate::rdp_entra_worker::EntraWorkerError;

        initialize_tls_provider();
        let config = session
            .into_connection_config(generation)
            .map_err(|error| match error {
                EntraWorkerError::Expired => RdpText("msg.18b7c6a68d079920"),
                _ => RdpText("msg.9c99accd24ca5a67"),
            })?;
        let signals = WorkerSignals::new(mpsc::channel().1);
        Self::spawn_engine(config, signals, false, |client, _| Some(client))
    }

    #[cfg(windows)]
    pub(crate) fn start_restricted_admin(config: Config) -> Result<Self> {
        initialize_tls_provider();
        let signals = WorkerSignals::new(mpsc::channel().1);
        Self::spawn_engine(config, signals, false, |client, _| Some(client))
    }

    pub(crate) fn start_clean_path(approved: crate::rdp_clean_path::ApprovedRdCleanPath) -> Result<Self> {
        initialize_tls_provider();
        let crate::rdp_clean_path::ApprovedRdCleanPath { config, policy, proxy_token } = approved;
        let signals = WorkerSignals::new(mpsc::channel().1);
        Self::spawn_engine(config, signals, false, |client, faults| {
            match client.with_trusted_rdcleanpath(policy, proxy_token) {
                Ok(client) => Some(client),
                Err(_) => {
                    let _ = faults.send(Fault::Route(crate::rdp_clean_path::INVALID_ROUTE));
                    None
                }
            }
        })
    }

    fn spawn_engine(
        config: Config,
        signals: WorkerSignals,
        system_timezone: bool,
        configure: impl FnOnce(RdpClient, &mpsc::Sender<Fault>) -> Option<RdpClient> + Send + 'static,
    ) -> Result<Self> {
        if !crate::enterprise_policy::current().allow_rdp {
            bail!(RdpText("msg.596ebff47c93b467"));
        }
        let WorkerSignals {
            trace,
            stop,
            certificates,
            fault_sender,
            faults,
        } = signals;
        install_auth_network_gate();
        let virtual_desktop_origin = config.connector().monitor_layout.as_ref().map_or((0, 0), |layout| {
            let x = layout.monitors.iter().map(|monitor| monitor.left).min().unwrap_or(0);
            let y = layout.monitors.iter().map(|monitor| monitor.top).min().unwrap_or(0);
            (x, y)
        });
        let parameters = SessionParameters {
            virtual_desktop_origin,
            client_name: config.connector().client_name.clone(),
            keepalive_interval: config.input_keepalive_interval(),
            system_timezone,
            persistent_graphics_cache: config.channels().egfx_persistent_cache.is_some(),
            timezone: config.connector().timezone_info.clone(),
        };
        let client_uses_rail = config.uses_rail();
        let worker_stop = stop.clone();
        let (engine_sender, engine_events) = output_channel(64);
        #[cfg(windows)]
        let want_win_clipboard = matches!(config.channels().clipboard, ClipboardType::Enable);
        #[cfg(windows)]
        let clipboard_files = config.channels().clipboard_policy.files;
        let mut client = RdpClient::new(config, engine_sender).with_in_place_resize_only();
        if !client_uses_rail {
            client = client.with_desktop_updates();
        }
        let input = client.input_sender();
        let relay_input = input.clone();
        let (control_sender, events) = tokio::sync::mpsc::channel(64);
        let frame = Arc::new(Mutex::new(FrameMailbox::default()));
        let latest_frame = frame.clone();
        let trace_directory = trace.then(|| crate::storage::path("rdp-traces"));
        let worker = thread::Builder::new()
            .name("batat-rdp".into())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                let trace = if let Some(directory) = trace_directory {
                    match directory.map_err(std::io::Error::other).and_then(crate::rdp_trace::Session::start) {
                        Ok(trace) => Some(trace),
                        Err(error) => {
                            let _ = fault_sender.send(Fault::Worker(error));
                            crate::ui_widgets::wake_ui();
                            return;
                        }
                    }
                } else {
                    None
                };
                let _scope = trace.as_ref().map(|trace| tracing::dispatcher::set_default(trace.dispatch()));
                let failure = fault_sender.clone();
                run_worker(&failure, move || {
                    if worker_stop.load(Ordering::Acquire) {
                        return;
                    }
                    let Some(client) = configure(client, &fault_sender) else {
                        return;
                    };
                    #[cfg(windows)]
                    let (client, _win_clipboard_guard) = if want_win_clipboard {
                        match ironrdp_client::rdp::WinClipboardStaGuard::spawn(
                            client.input_sender(),
                            clipboard_files,
                        ) {
                            Some((guard, factory)) => {
                                (client.with_cliprdr_backend_factory(factory), Some(guard))
                            }
                            None => (client, None),
                        }
                    } else {
                        (client, None)
                    };
                    if worker_stop.load(Ordering::Acquire) {
                        return;
                    }
                    let relay_dispatch = tracing::dispatcher::get_default(Clone::clone);
                    match tokio::runtime::Builder::new_multi_thread()
                        .worker_threads(1)
                        .thread_stack_size(8 * 1024 * 1024)
                        .enable_all()
                        .build()
                    {
                        Ok(runtime) => {
                            let relay_stop = worker_stop.clone();
                            runtime.block_on(async move {
                                let relay = relay_engine_events(
                                    engine_events, control_sender, latest_frame,
                                    fault_sender, relay_input, relay_stop,
                                );
                                use tracing::instrument::WithSubscriber;
                                let relay = tokio::spawn(relay.with_subscriber(relay_dispatch));
                                client.run().await;
                                if let Err(error) = relay.await {
                                    tracing::error!(%error, "RDP output relay stopped unexpectedly");
                                }
                            });
                            if worker_stop.load(Ordering::Acquire) {
                                runtime.shutdown_timeout(Duration::from_millis(200));
                            } else {
                                runtime.shutdown_timeout(Duration::from_secs(2));
                            }
                        }
                        Err(error) => {
                            let _ = fault_sender.send(Fault::Worker(error));
                            crate::ui_widgets::wake_ui();
                        }
                    }
                });
            })?;
        Ok(Self {
            parameters,
            events,
            certificates,
            faults,
            frame,
            input,
            stop,
            worker: Some(worker),
        })
    }

    pub(crate) fn worker_finished(&self) -> bool {
        self.worker.as_ref().is_none_or(thread::JoinHandle::is_finished)
    }

    pub(crate) fn virtual_desktop_origin(&self) -> (i32, i32) {
        self.parameters.virtual_desktop_origin
    }

    pub(crate) fn poll_cursor(&self) -> Option<RdpOutputEvent> {
        self.frame.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .cursor.take()
    }

    pub fn poll_frame(&self, present: bool) -> ((u16, u16), Option<Frame>) {
        let mut mailbox = self
            .frame
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (
            mailbox.dimensions,
            if present { mailbox.latest.take() } else { None },
        )
    }

    pub fn poll_partials(&self, present: bool) -> Vec<PartialFrame> {
        if !present {
            return Vec::new();
        }
        let mut mailbox = self
            .frame
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        std::mem::take(&mut mailbox.partials)
    }
    pub(crate) fn runtime_usb(&self) -> Option<Arc<ironrdp_client::usb::RuntimeUsbControl>> {
        self.input.runtime_usb()
    }

    pub(crate) fn send_location(
        &self, (latitude, longitude, altitude): (f64, f64, i32),
    ) -> std::result::Result<ironrdp_client::rdp::LocationDelivery, ironrdp_client::rdp::LocationQueueError> {
        self.input.try_send_location(latitude, longitude, altitude, Duration::from_secs(2))
    }

    pub fn send(&self, event: RdpInputEvent) -> bool {
        self.input.try_send(event).is_ok()
    }
    pub fn close(&self) {
        self.stop.store(true, Ordering::Release);
        self.input.request_close();
    }
    
    pub fn graceful_close(&self) {
        self.stop.store(true, Ordering::Release);
        self.input.request_graceful_close();
    }

    pub fn key(&self, code: u16, down: bool) -> bool {
        self.keys(&[(code, down)])
    }

    pub fn keys(&self, keys: &[(u16, bool)]) -> bool {
        self.send(RdpInputEvent::FastPath(
            keys.iter()
                .map(|&(code, down)| Self::key_event(code, down))
                .collect(),
        ))
    }

    fn key_event(code: u16, down: bool) -> FastPathInputEvent {
        let mut flags = if down {
            KeyboardFlags::empty()
        } else {
            KeyboardFlags::RELEASE
        };
        if code & 0x100 != 0 {
            flags |= KeyboardFlags::EXTENDED;
        }
        if code & 0x200 != 0 {
            flags |= KeyboardFlags::EXTENDED1;
        }
        FastPathInputEvent::KeyboardEvent(flags, (code & 0xff) as u8)
    }

    pub fn type_text(&self, text: &str) -> Result<()> {
        self.type_text_with_held_modifiers(text, &[])
    }

    pub fn type_text_with_held_modifiers(&self, text: &str, modifiers: &[u16]) -> Result<()> {
        let units = Zeroizing::new(text.encode_utf16().take(4097).collect::<Vec<u16>>());
        if units.len() > 4096 {
            bail!(RdpText("msg.775f78cce466de60"));
        }
        let mut packets = Vec::new();
        let mut normalized: Vec<_> = modifiers
            .iter()
            .map(|&key| Self::key_event(key, false))
            .collect();
        let mut previous_cr = false;
        for &unit in units.iter() {
            if unit == 10 && previous_cr {
                previous_cr = false;
                continue;
            }
            previous_cr = unit == 13;
            let (down, up) = match unit {
                10 | 13 => (
                    FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x1c),
                    FastPathInputEvent::KeyboardEvent(KeyboardFlags::RELEASE, 0x1c),
                ),
                9 => (
                    FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x0f),
                    FastPathInputEvent::KeyboardEvent(KeyboardFlags::RELEASE, 0x0f),
                ),
                _ => (
                    FastPathInputEvent::UnicodeKeyboardEvent(KeyboardFlags::empty(), unit),
                    FastPathInputEvent::UnicodeKeyboardEvent(KeyboardFlags::RELEASE, unit),
                ),
            };
            normalized.extend([down, up]);
        }
        normalized.extend(modifiers.iter().map(|&key| Self::key_event(key, true)));
        for chunk in normalized.chunks(200) {
            let mut events = smallvec::SmallVec::new();
            events.extend_from_slice(chunk);
            packets.push(RdpInputEvent::FastPath(events));
        }
        let mut permits = Vec::new();
        for _ in &packets {
            permits.push(
                self.input
                    .try_reserve()
                    .map_err(|_| anyhow::anyhow!(RdpText("msg.8b0a4762dba2bb65")))?,
            );
        }
        for (permit, packet) in permits.into_iter().zip(packets) {
            permit.send(packet);
        }
        Ok(())
    }
}


