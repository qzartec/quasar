use crate::{
    rdp_transport::{
        AudioQuality, CertificateRequest, ClipboardDirection, ClipboardSettings, Connection,
        CredentialGuard, GatewayMode, Link, Profile, SavedProfile, SessionParameters, Trust,
    },
    rdp_relative_input::RelativeMouseInput,
    remote_surface::Surface,
    storage, vault,
};
use anyhow::Result;
use eframe::egui::{self, Color32, TextureHandle, TextureOptions};
use ironrdp_client::rdp::{
    ActivatePdu, AudioPlaybackStatus, AutoReconnectDecision, ConnectionRoute, ConnectionStage,
    DisplayResizeFallbackReason, ExecuteResult, GracefulDisconnectReason, GraphicsChannelState, InputTransport, RailInputEvent, RdpInputEvent, RdpOutputEvent,
    SystemCommand, SystemCommandPdu,
};
use ironrdp_pdu::input::{
    fast_path::{FastPathInputEvent, SynchronizeFlags},
    mouse::{MousePdu, PointerFlags},
    mouse_rel::{MouseRelPdu, PointerRelFlags},
};
use ironrdp_pdu::rdp::capability_sets::InputFlags;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, VecDeque},
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

const RELATIVE_BUTTONS: [(egui::PointerButton, PointerRelFlags); 5] = [
    (egui::PointerButton::Primary, PointerRelFlags::BUTTON1),
    (egui::PointerButton::Secondary, PointerRelFlags::BUTTON2),
    (egui::PointerButton::Middle, PointerRelFlags::BUTTON3),
    (egui::PointerButton::Extra1, PointerRelFlags::XBUTTON1),
    (egui::PointerButton::Extra2, PointerRelFlags::XBUTTON2),
];

#[cfg(windows)]
struct SessionDigitizer {
    ctx: egui::Context,
    hwnd: isize,
    viewport: egui::ViewportId,
    observer: crate::rdp_touch_win32::DigitizerObserver,
}

#[cfg(windows)]
impl Drop for SessionDigitizer {
    fn drop(&mut self) {
        egui_winit::clear_rdp_digitizer_filter(&self.ctx, self.viewport, self.observer.generation());
    }
}

struct RelativeCaptureRequest {
    ctx: egui::Context,
    viewport: egui::ViewportId,
    hwnd: isize,
    generation: u64,
    started: Instant,
}

impl Drop for RelativeCaptureRequest {
    fn drop(&mut self) {
        #[cfg(windows)]
        egui_winit::release_rdp_cursor_capture(&self.ctx, self.viewport, self.hwnd, self.generation);
        #[cfg(target_os = "linux")]
        {
            self.ctx.send_viewport_cmd_to(
                self.viewport,
                egui::ViewportCommand::CursorGrab(egui::CursorGrab::None),
            );
            self.ctx
                .send_viewport_cmd_to(self.viewport, egui::ViewportCommand::CursorVisible(true));
        }
    }
}

fn input_transport_key(transport: InputTransport) -> &'static str {
    match transport {
        InputTransport::Negotiated => "msg.a9e1d6fb42bbccaf",
        InputTransport::SlowPathByServer => "msg.4fbf484621e82ed0",
        InputTransport::SlowPathByProfile => "msg.16b1eba488a94e03",
    }
}

fn connection_route_key(route: ConnectionRoute, profile: &Profile) -> &'static str {
    match route {
        ConnectionRoute::Direct if profile.vmconnect.is_some() => "msg.95375743e2b9c610",
        ConnectionRoute::Direct => "msg.be495474c140a4ca",
        ConnectionRoute::Proxy if profile.ssh_forward_port.is_some() => "msg.9c7a98ad3c3d7712",
        ConnectionRoute::Proxy => "msg.e7c38a390ae366c7",
        ConnectionRoute::GatewayHttp => "msg.62761713a09af349",
        ConnectionRoute::GatewayRpch => "msg.9ac33fc538b3f992",
    }
}

fn clipboard_direction_label(direction: ClipboardDirection) -> &'static str {
    crate::i18n::text(match direction {
        ClipboardDirection::Both => "msg.0309a171b9976c83",
        ClipboardDirection::ToServer => "msg.220c64ee59346fe2",
        ClipboardDirection::FromServer => "msg.08c4cbb61e95381a",
    })
}

fn clipboard_settings_fields(ui: &mut egui::Ui, enabled: bool, settings: &mut ClipboardSettings) {
    ui.horizontal(|ui| {
        crate::ui_widgets::field_label(ui, crate::i18n::text("msg.4d9b6774175f6557"));
        crate::ui_widgets::combo_box_enabled(
            ui,
            enabled,
            "rdp-clipboard-direction",
            Some(ui.available_width()),
            true,
            clipboard_direction_label(settings.direction),
            |ui| {
                for direction in [
                    ClipboardDirection::Both,
                    ClipboardDirection::ToServer,
                    ClipboardDirection::FromServer,
                ] {
                    ui.selectable_value(
                        &mut settings.direction,
                        direction,
                        clipboard_direction_label(direction),
                    );
                }
            },
        );
    });
    ui.horizontal_wrapped(|ui| {
        crate::ui_widgets::checkbox_enabled(
            ui,
            enabled,
            &mut settings.text,
            crate::i18n::text("msg.88f1d810e1146808"),
        );
        crate::ui_widgets::checkbox_enabled(
            ui,
            enabled,
            &mut settings.images,
            crate::i18n::text("msg.41d5e68025688c61"),
        );
        crate::ui_widgets::checkbox_enabled(
            ui,
            enabled,
            &mut settings.files,
            crate::i18n::text("msg.40b7365c8f406e8d"),
        );
    });
}

#[cfg(windows)]
fn rdp_device_fields(ui: &mut egui::Ui, profile: &mut Profile) {
    use ironrdp_rdpdr_native::LogicalDriveSelection;

    egui::CollapsingHeader::new(crate::i18n::text("msg.a4049b8c9a1d6c1e"))
        .id_salt("rdp-whole-drive-selection")
        .default_open(!profile.drive_letters.is_empty())
        .show(ui, |ui| {
            ui.label(crate::i18n::text("msg.0a1b3b981f40b0ba"));
            let mapped = LogicalDriveSelection::from_letters(true, []).mapped();
            let mut letters = mapped
                .iter()
                .map(|drive| drive.letter())
                .collect::<BTreeSet<_>>();
            letters.extend(profile.drive_letters.iter().copied());
            ui.horizontal_wrapped(|ui| {
                for letter in letters {
                    let mut selected = profile.drive_letters.contains(&letter);
                    if ui
                        .checkbox(&mut selected, format!("{letter}:"))
                        .on_hover_text(format!(r"\\tsclient\{letter}"))
                        .changed()
                    {
                        profile.drive_letters.retain(|saved| *saved != letter);
                        if selected {
                            profile.drive_letters.push(letter);
                            profile.drive_letters.sort_unstable();
                        }
                    }
                }
            });
        });
    ui.checkbox(
        &mut profile.printer,
        crate::i18n::text("msg.858f5c3bff793400"),
    );
    let printer_enabled = profile.printer;
    ui.horizontal(|ui| {
        crate::ui_widgets::field_label(ui, crate::i18n::text("msg.1891f17dc040509c"));
        crate::ui_widgets::text_edit_enabled(
            ui,
            printer_enabled,
            egui::TextEdit::singleline(&mut profile.printer_queue)
                .desired_width(ui.available_width()),
        )
        .on_hover_text(crate::i18n::text("msg.d388c8469bf86ba8"));
    });
    let driver_enabled = printer_enabled && !profile.printer_queue.trim().is_empty();
    ui.horizontal(|ui| {
        crate::ui_widgets::field_label(ui, crate::i18n::text("msg.db31604acc8212bf"));
        crate::ui_widgets::text_edit_enabled(
            ui,
            driver_enabled,
            egui::TextEdit::singleline(&mut profile.printer_driver)
                .desired_width(ui.available_width()),
        );
    });
    ui.checkbox(
        &mut profile.ports,
        crate::i18n::text("msg.55d89e6f068df024"),
    );
    let ports_enabled = profile.ports;
    let mut all = profile.redirects_all_ports();
    if crate::ui_widgets::checkbox_enabled(
        ui,
        ports_enabled,
        &mut all,
        crate::i18n::text("msg.c44e00cb621be11c"),
    )
    .changed()
    {
        profile.all_ports = all;
        profile.port_names.get_or_insert_with(String::new);
    }
    ui.horizontal(|ui| {
        crate::ui_widgets::field_label(ui, crate::i18n::text("msg.db3779884b19c9a3"));
        let mut hidden = String::new();
        crate::ui_widgets::text_edit_enabled(
            ui,
            ports_enabled && !all,
            egui::TextEdit::singleline(profile.port_names.as_mut().unwrap_or(&mut hidden))
                .desired_width(ui.available_width())
                .hint_text("COM3, LPT1"),
        );
    });
    ui.checkbox(
        &mut profile.smartcard,
        crate::i18n::text("msg.c520f0849c3bebb3"),
    );
}

enum Cursor {
    Default,
    Hidden,
    Bitmap {
        texture: TextureHandle,
        size: egui::Vec2,
        hotspot: egui::Vec2,
    },
}

enum RdpStatus {
    Phrase(&'static str),
    Reconnecting {
        attempt: String,
        maximum_attempts: String,
    },
    Redirected(String),
}
impl RdpStatus {
    fn display(&self) -> String {
        match self {
            Self::Phrase(key) => crate::i18n::text(key).to_owned(),
            Self::Reconnecting {
                attempt,
                maximum_attempts,
            } => crate::tr_format!(
                "msg.f4106d8e4fc756d8",
                attempt = attempt,
                maximum_attempts = maximum_attempts
            ),
            Self::Redirected(target) => crate::tr_format!("msg.38546afb522a5248", target = target),
        }
    }
}

const RECORD_LIMIT: usize = 100_000;

enum RemoteEvent {
    Key(u16, bool),
    Pointer(u16, u16, u8),
    Text(String),
}

#[derive(Default)]
struct DesktopResize {
    candidate: Option<((u16, u16), Instant)>,
    pending: Option<(u16, u16)>,
    attempts: u8,
    failure: Option<((u16, u16), DisplayResizeFallbackReason)>,
}

impl DesktopResize {
    fn observe(&mut self, size: (u16, u16)) {
        if self.pending == Some(size) {
            self.pending = None;
            self.failure = None;
        }
        if self.failure.is_some_and(|(requested, _)| size == requested) {
            self.failure = None;
        }
    }

    fn reject(&mut self, requested: (u16, u16), reason: DisplayResizeFallbackReason, now: Instant) {
        if self.pending != Some(requested) {
            return;
        }
        self.pending = None;
        self.failure = Some((requested, reason));
        if let Some((_, not_before)) = self.candidate.as_mut().filter(|(desired, _)| *desired == requested) {
            if self.attempts == 1 && matches!(
                reason,
                DisplayResizeFallbackReason::CapabilitiesTimedOut
                    | DisplayResizeFallbackReason::ReactivationTimedOut
            ) {
                *not_before = now + Duration::from_secs(2);
            } else {
                self.attempts = 2;
            }
        }
    }

    fn failure_display(&self) -> Option<String> {
        let ((width, height), reason) = self.failure?;
        let reason = crate::i18n::text(match reason {
            DisplayResizeFallbackReason::DisplayControlUnavailable => "msg.144a4113321aebf2",
            DisplayResizeFallbackReason::CapabilitiesTimedOut => "msg.525f67723eae3d40",
            DisplayResizeFallbackReason::ReactivationTimedOut => "msg.00c09e9cd648ba67",
            DisplayResizeFallbackReason::LayoutRejected => "msg.984f68fed78b94e4",
            DisplayResizeFallbackReason::DifferentSizeApplied => "msg.c4011596bb34f196",
        });
        Some(crate::tr_format!("msg.04469fdc60099b29", width = width, height = height, reason = reason))
    }
}

#[derive(Clone, Copy)]
enum OneShotLogin {
    RdCleanPath,
    Entra,
    #[cfg(windows)]
    RestrictedAdmin,
}

impl OneShotLogin {
    fn disconnected_message(self) -> &'static str {
        match self {
            Self::Entra => "msg.2d82a0ee4551dcde",
            Self::RdCleanPath => "msg.1ab16ae44fe68f9e",
            #[cfg(windows)]
            Self::RestrictedAdmin => "msg.b5ad6e8951d8b61e",
        }
    }
}

struct Client {
    trace: bool,
    one_shot_login: Option<OneShotLogin>,
    id: u64,
    profile: Profile,
    credentials: vault::Credentials,
    smartcard_pin: Zeroizing<String>,
    gateway_smartcard_pin: Zeroizing<String>,
    vault_credentials: bool,
    credentials_modal_open: bool,
    pending_reconnect: bool,
    reconnect_vault_waiting: bool,
    reconnect_vault_epoch: u64,
    reconnect_vault_key: String,
    name: String,
    endpoint: String,
    connection: Option<Connection>,
    surface: Surface,
    details_open: bool,
    frame_dimensions: (u16, u16),
    cursor: Cursor,
    connected: bool,
    worker_reported_end: bool,
    close_requested: bool,
    close_was_connected: bool,
    close_started: Option<Instant>,
    transport_ending: bool,
    status: RdpStatus,
    error: String,
    connection_error: Option<(String, &'static str, String)>,
    fault_error: Option<(String, crate::rdp_transport::Fault)>,
    detail_error: Option<(String, anyhow::Error)>,
    logon_error: Option<(String, ironrdp_pdu::rdp::session_info::LogonErrorsInfo)>,
    certificate: Option<CertificateRequest>,
    held: BTreeSet<u16>,
    pending_key_releases: BTreeSet<u16>,
    pending_keys: VecDeque<(u16, bool)>,
    dropped_input: bool,
    clipboard_ready: bool,
    clipboard_unavailable: bool,
    audio_playback: Option<AudioPlaybackStatus>,
    graphics_channel: Option<GraphicsChannelState>,
    classic_glyph_rejected: bool,
    #[cfg(windows)]
    camera_grant: Option<crate::rdp_camera::CameraGrant>,
    #[cfg(windows)]
    camera_authorized: bool,
    #[cfg(windows)]
    webauthn_grant: bool,
    #[cfg(windows)]
    webauthn_parent_hwnd: Option<isize>,
    usb_grant: bool,
    usb_tab: crate::rdp_usb::UsbTab,
    location: crate::rdp_location::LocationTab,
    #[cfg(windows)]
    webauthn_available: Option<bool>,
    udp_sideband: bool,
    negotiated_security: Option<ironrdp_pdu::nego::SecurityProtocol>,
    connection_stage: Option<ConnectionStage>,
    input_transport: Option<InputTransport>,
    session_parameters: Option<SessionParameters>,
    remote_windows: crate::rdp_rail::Windows,
    remote_focus: Option<u32>,
    pointer: Option<(u16, u16, u8)>,
    pending_pointer_release: bool,
    server_input_flags: InputFlags,
    #[cfg(any(windows, target_os = "linux"))]
    rdpei_state: ironrdp_rdpei::RdpeiInputState,
    #[cfg(windows)]
    digitizer: Option<SessionDigitizer>,
    #[cfg(target_os = "linux")]
    linux_touch: Option<crate::rdp_touch_input::TouchInput>,
    #[cfg(target_os = "linux")]
    linux_touch_epoch: Option<Instant>,
    #[cfg(windows)]
    pending_digitizer: VecDeque<ironrdp_rdpei::pdu::RdpeiPdu>,
    #[cfg(windows)]
    digitizer_paused: bool,
    #[cfg(windows)]
    digitizer_escape: bool,
    relative_motion: RelativeMouseInput,
    relative_request: Option<RelativeCaptureRequest>,
    relative_buttons: PointerRelFlags,
    relative_escape: bool,
    focused: bool,
    #[cfg(windows)]
    shell_capture_active: bool,
    native_lock_sync: Option<SynchronizeFlags>,
    metrics: Option<(u32, Option<u32>)>,
    resize: DesktopResize,
    desktop_scale: u32,
    auto_resize_allowed: bool,
    recording: bool,
    recorded: Vec<RemoteEvent>,
    recording_full: bool,
}

impl Client {
    fn diagnostic_state(&self) -> String {
        let mut state = diagnostic_state(
            &self.profile,
            &self.status.display(),
            self.frame_dimensions.0,
            self.frame_dimensions.1,
        );
        if let Some(parameters) = &self.session_parameters {
            append_session_parameters(&mut state, parameters);
        }
        if let Some(stage) = self.connection_stage {
            let route = match stage {
                ConnectionStage::Gateway(route) | ConnectionStage::Target(route) => route,
            };
            state.push('\n');
            state.push_str(crate::i18n::text(connection_route_key(route, &self.profile)));
            if matches!(route, ConnectionRoute::GatewayHttp | ConnectionRoute::GatewayRpch) {
                state.push('\n');
                state.push_str(crate::i18n::text("msg.26fec38dad054d52"));
            }
            if matches!(stage, ConnectionStage::Target(_)) {
                state.push('\n');
                state.push_str(crate::i18n::text("msg.d8f370032cf228da"));
            }
        }
        if self.connected {
            state.push('\n');
            state.push_str(self.transport_label());
        }
        if let Some(failure) = self.resize.failure_display() {
            state.push('\n');
            state.push_str(&failure);
        }
        if let Some(transport) = self.input_transport {
            state.push('\n');
            state.push_str(crate::i18n::text(input_transport_key(transport)));
        }
        if let Some(protocol) = self.negotiated_security {
            state.push('\n');
            state.push_str(&protocol.to_string());
        }
        if let Some(label) = self.graphics_channel_label() {
            state.push('\n');
            state.push_str(crate::i18n::text(label));
        }
        if self.classic_glyph_rejected {
            state.push('\n');
            state.push_str(crate::i18n::text("msg.fcc32673730bd5c6"));
        }
        state
    }

    fn graphics_channel_label(&self) -> Option<&'static str> {
        self.graphics_channel.map(|state| match state {
            GraphicsChannelState::Negotiated => "msg.f566d8f0d7a09511",
            GraphicsChannelState::Declined => "msg.b6cc8db9016cc4bd",
            GraphicsChannelState::Closed => "msg.7d3ff39afdc536ea",
        })
    }

    fn connection_failure_key(&self, error: &ironrdp_client::rdp::ConnectorError) -> &'static str {
        let key = crate::rdp_transport::connection_failure_label(error);
        if key == "msg.243c5cebe7d85fa5"
            && matches!(self.connection_stage, Some(ConnectionStage::Gateway(_)))
        {
            return "msg.3980a929ce8c48c5";
        }
        key
    }

    fn transport_label(&self) -> &'static str {
        if self.udp_sideband {
            "TCP + RDP-UDP"
        } else {
            "TCP"
        }
    }

    fn audio_playback_label(&self) -> Option<&'static str> {
        if self.profile.sound_on_server {
            return Some("msg.6e245f373b26abc6");
        }
        self.profile.sound.then(|| {
            match self.audio_playback.unwrap_or(AudioPlaybackStatus::AwaitingFormats) {
                AudioPlaybackStatus::AwaitingFormats => "msg.10a0e3db3fcd91f7",
                AudioPlaybackStatus::NoFormatsYet => "msg.8142bcd91ddf6735",
                AudioPlaybackStatus::NoCompatibleFormat => "msg.2c32410d1a7f3a06",
                AudioPlaybackStatus::CompatibleFormat => "msg.b05b039f1e7c836e",
                AudioPlaybackStatus::DataReceived => "msg.15dec927ed761717",
            }
        })
    }

    fn set_error_detail(&mut self, error: anyhow::Error) {
        self.error = format!("{error:#}");
        self.detail_error = Some((self.error.clone(), error));
    }

    fn set_connection_error(&mut self, stage: &'static str, detail: String) {
        self.error = format!("{}\n{}", crate::i18n::text(stage), detail);
        self.connection_error = Some((self.error.clone(), stage, detail));
    }

    fn detached(id: u64, profile: &Profile) -> Self {
        Self {
            trace: false,
            one_shot_login: None,
            id,
            profile: profile.clone(),
            credentials: vault::Credentials::default(),
            smartcard_pin: Zeroizing::default(),
            gateway_smartcard_pin: Zeroizing::default(),
            vault_credentials: false,
            credentials_modal_open: false,
            pending_reconnect: false,
            reconnect_vault_waiting: false,
            reconnect_vault_epoch: 0,
            reconnect_vault_key: String::new(),
            name: profile.name.clone(),
            endpoint: crate::rdp_transport::format_host_port(&profile.host, profile.port),
            connection: None,
            surface: Surface::new(format!("rdp-{id}")),
            details_open: false,
            frame_dimensions: (0, 0),
            cursor: Cursor::Default,
            connected: false,
            worker_reported_end: false,
            close_requested: false,
            close_was_connected: false,
            close_started: None,
            transport_ending: false,
            status: RdpStatus::Phrase("msg.0417fd2655173fd0"),
            error: String::new(),
            connection_error: None,
            fault_error: None,
            detail_error: None,
            logon_error: None,
            certificate: None,
            held: BTreeSet::new(),
            pending_key_releases: BTreeSet::new(),
            pending_keys: VecDeque::new(),
            dropped_input: false,
            clipboard_ready: false,
            clipboard_unavailable: false,
            audio_playback: None,
            graphics_channel: None,
            classic_glyph_rejected: false,
            #[cfg(windows)]
            camera_grant: None,
            #[cfg(windows)]
            camera_authorized: false,
            #[cfg(windows)]
            webauthn_grant: false,
            #[cfg(windows)]
            webauthn_parent_hwnd: None,
            usb_grant: false,
            usb_tab: Default::default(),
            location: Default::default(),
            #[cfg(windows)]
            webauthn_available: None,
            udp_sideband: false,
            negotiated_security: None,
            connection_stage: None,
            input_transport: None,
            session_parameters: None,
            remote_windows: Default::default(),
            remote_focus: None,
            pointer: None,
            pending_pointer_release: false,
            server_input_flags: InputFlags::empty(),
            #[cfg(any(windows, target_os = "linux"))]
            rdpei_state: Default::default(),
            #[cfg(windows)]
            digitizer: None,
            #[cfg(target_os = "linux")]
            linux_touch: None,
            #[cfg(target_os = "linux")]
            linux_touch_epoch: None,
            #[cfg(windows)]
            pending_digitizer: VecDeque::new(),
            #[cfg(windows)]
            digitizer_paused: false,
            #[cfg(windows)]
            digitizer_escape: false,
            relative_motion: RelativeMouseInput::default(),
            relative_request: None,
            relative_buttons: PointerRelFlags::empty(),
            relative_escape: false,
            focused: false,
            #[cfg(windows)]
            shell_capture_active: false,
            native_lock_sync: None,
            metrics: None,
            resize: DesktopResize::default(),
            desktop_scale: profile.scale,
            auto_resize_allowed: !profile.uses_local_monitors()
                && !profile.uses_virtual_monitor_grid()
                && !profile.compatibility
                && profile.remote_app.is_none(),
            recording: false,
            recorded: Vec::new(),
            recording_full: false,
        }
    }

    fn connect(&mut self) -> Result<()> {
        if let Some(login) = self.one_shot_login {
            anyhow::bail!(crate::rdp_transport::RdpText(login.disconnected_message()));
        }
        self.session_parameters = None;
        #[cfg(windows)]
        let camera = self.camera_grant.clone();
        #[cfg(windows)]
        let camera_authorized = camera.is_some();
        #[cfg(windows)]
        let webauthn = self.webauthn_grant;
        let usb = self.usb_grant;
        let connection = crate::rdp_transport::guard_engine(|| {
            let password = Zeroizing::new(self.credentials.password.clone());
            if self.profile.uses_gateway_smartcard() {
                self.credentials.gateway_password.zeroize();
            }
            let gateway_password = Zeroizing::new(self.credentials.gateway_password.clone());
            let pin = if self.profile.smartcard_login {
                std::mem::take(&mut self.smartcard_pin)
            } else {
                Zeroizing::default()
            };
            let gateway_pin = std::mem::take(&mut self.gateway_smartcard_pin);
            Connection::start_with_location(
                &self.profile, password, gateway_password, pin, gateway_pin,
                #[cfg(windows)]
                camera,
                #[cfg(windows)]
                webauthn,
                usb,
                self.location.enabled(),
                self.trace,
                #[cfg(windows)]
                self.webauthn_parent_hwnd,
            )
        })??;
        #[cfg(windows)]
        {
            self.camera_authorized = camera_authorized;
            self.camera_grant = None;
            self.webauthn_grant = false;
        }
        self.usb_grant = false;
        self.attach_connection(connection);
        Ok(())
    }

    fn attach_connection(&mut self, connection: Connection) {
        #[cfg(windows)]
        {
            self.webauthn_available = None;
        }
        self.usb_tab = Default::default();
        self.session_parameters = Some(connection.parameters.clone());
        self.connection = Some(connection);
        self.worker_reported_end = false;
        self.close_requested = false;
        self.close_was_connected = false;
        self.close_started = None;
        self.pending_reconnect = false;
        self.reconnect_vault_waiting = false;
        self.reconnect_vault_key.clear();
        self.transport_ending = false;
        self.connected = false;
        self.clipboard_ready = false;
        self.clipboard_unavailable = false;
        self.audio_playback = None;
        self.graphics_channel = None;
        self.classic_glyph_rejected = false;
        self.udp_sideband = false;
        self.negotiated_security = None;
        self.connection_stage = None;
        self.input_transport = None;
        self.remote_windows = Default::default();
        self.remote_focus = None;
        self.dropped_input = false;
        self.certificate = None;
        self.clear_input_state();
        self.surface = Surface::new(format!("rdp-{}", self.id));
        self.cursor = Cursor::Default;
        self.metrics = None;
        self.frame_dimensions = (0, 0);
        self.resize = DesktopResize::default();
        self.credentials.zeroize();
        self.vault_credentials = false;
        self.error.clear();
        self.connection_error = None;
        self.fault_error = None;
        self.detail_error = None;
        self.logon_error = None;
        self.status = RdpStatus::Phrase("msg.3f3f82055db641aa");
    }

    fn poll(&mut self, ctx: &egui::Context, present: bool) -> bool {
        #[cfg(windows)]
        if !present {
            self.release_digitizer();
        }
        if !present && self.relative_request.is_some() {
            self.release_relative_capture();
        }
        let mut events = Vec::new();
        let mut closed = self.transport_ending;
        let mut failed = false;
        let mut challenge = false;
        if let Some(connection) = &mut self.connection {
            if self.certificate.as_ref().is_some_and(CertificateRequest::is_cancelled) {
                self.certificate = None;
                if self.connected {
                    self.status = RdpStatus::Phrase("msg.cd60d66801d950c8");
                }
            }
            if self.close_requested || self.transport_ending {
                if let Some(request) = self.certificate.take() {
                    let _ = request.answer.send(Trust::Reject);
                    connection.close();
                }
            }
            if self.certificate.is_none() {
                if let Some(request) = connection.certificates.try_iter().find(|request| !request.is_cancelled()) {
                    if self.close_requested || self.transport_ending {
                        let _ = request.answer.send(Trust::Reject);
                        connection.close();
                    } else {
                        self.certificate = Some(request);
                        self.status = RdpStatus::Phrase("msg.43126f8b82d3ea99");
                        challenge = true;
                    }
                }
            }
            for _ in 0..64 {
                match connection.events.try_recv() {
                    Ok(event) => events.push(event),
                    Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
                    Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                        closed = true;
                        break;
                    }
                }
            }
            if let Some(cursor) = connection.poll_cursor() {
                events.push(cursor);
            }
            self.usb_tab.bind(connection.runtime_usb());
            for fault in connection.faults.try_iter() {
                failed = true;
                if matches!(fault, crate::rdp_transport::Fault::ScreenLimit) {
                    self.surface = Surface::new(format!("rdp-{}", self.id));
                }
                let fatal = matches!(
                    fault,
                    crate::rdp_transport::Fault::WorkerPanic
                        | crate::rdp_transport::Fault::ScreenLimit
                );
                closed |= fatal;
                self.error = fault.display();
                self.fault_error = Some((self.error.clone(), fault));
                if fatal {
                    self.status = RdpStatus::Phrase("msg.c4cc8bc7356d2f7f");
                }
            }
            let (dimensions, frame) =
                connection.poll_frame(present || self.profile.remote_app.is_some());
            if dimensions != self.frame_dimensions && self.relative_request.is_some() {
                self.release_relative_capture();
            }
            self.frame_dimensions = dimensions;
            self.resize.observe(dimensions);
            if let Some(frame) = frame.filter(|_| !closed && !self.close_requested) {
                if self.profile.remote_app.is_some() {
                    if let Err(error) = self.remote_windows.update_frame(frame) {
                        self.set_error_detail(error);
                        failed = true;
                        closed = true;
                    }
                } else {
                    let result = crate::rdp_transport::guard_engine(|| {
                        self.surface
                            .update(ctx, frame.width, frame.height, &frame.pixels)
                    })
                    .map_err(anyhow::Error::from)
                    .and_then(|result| result);
                    if let Err(error) = result {
                        self.error = crate::tr_format!(
                            "msg.936a4c7e2ca99e1e",
                            width = frame.width,
                            height = frame.height,
                            error = format!("{error:#}")
                        );
                        self.detail_error = None;
                        closed = true;
                    }
                }
            }
        }
        for event in events {
            if self.transport_ending {
                continue;
            }
            match event {
                RdpOutputEvent::Connected if !self.close_requested => {
                    self.connected = true;
                    self.status = RdpStatus::Phrase("msg.cd60d66801d950c8");
                    if !closed && !failed {
                        self.error.clear();
                    }
                }
                RdpOutputEvent::LoginComplete if !self.close_requested => {
                    self.status = RdpStatus::Phrase("msg.bb7c04530661142f");
                    self.usb_tab.authenticated();
                    self.location.authenticated();
                }
                RdpOutputEvent::ClipboardReady => {
                    self.clipboard_ready = true;
                    self.clipboard_unavailable = false;
                }
                RdpOutputEvent::ClipboardUnavailable => {
                    self.clipboard_ready = false;
                    self.clipboard_unavailable = true;
                }
                RdpOutputEvent::AudioPlayback(status) => self.audio_playback = Some(status),
                RdpOutputEvent::GraphicsChannel(state) => self.graphics_channel = Some(state),
                RdpOutputEvent::ClassicGlyphRejected(_) => {
                    self.classic_glyph_rejected = true;
                }
                #[cfg(windows)]
                RdpOutputEvent::WebAuthnAvailable(available) => self.webauthn_available = Some(available),
                RdpOutputEvent::UdpSideband(active) => self.udp_sideband = active,
                RdpOutputEvent::ConnectionStage(stage) => self.connection_stage = Some(stage),
                RdpOutputEvent::InputTransport(transport) => self.input_transport = Some(transport),
                #[cfg(any(windows, target_os = "linux"))]
                RdpOutputEvent::RdpeiInputState(state) => {
                    if (state.touch, state.pen, state.multipen)
                        != (self.rdpei_state.touch, self.rdpei_state.pen, self.rdpei_state.multipen)
                    {
                        #[cfg(windows)]
                        {
                            self.digitizer = None;
                            self.pending_digitizer.clear();
                        }
                        #[cfg(target_os = "linux")]
                        {
                            self.linux_touch = None;
                        }
                    }
                    self.rdpei_state = state;
                }
                RdpOutputEvent::ServerInputFlags(flags) => {
                    self.server_input_flags = flags;
                    self.release_relative_capture();
                    #[cfg(windows)]
                    self.release_digitizer();
                }
                RdpOutputEvent::NegotiatedSecurity(protocol) => {
                    self.negotiated_security = Some(protocol)
                }
                RdpOutputEvent::WindowingOrders(orders) if self.profile.remote_app.is_some() => {
                    self.remote_windows.apply_orders(self.id, orders);
                }
                RdpOutputEvent::WindowSurfaceUpdates(updates)
                    if self.profile.remote_app.is_some() =>
                {
                    if let Err(error) = self.remote_windows.apply_graphics(ctx, updates) {
                        self.set_error_detail(error);
                        failed = true;
                        closed = true;
                    }
                }
                RdpOutputEvent::RailExecuteResult(result) if result.result != ExecuteResult::Ok => {
                    self.error = crate::tr_format!(
                        "msg.77255bf9f5b8c9a2",
                        result = format!("{:?}", result.result),
                        code = result.raw_result
                    );
                    failed = true;
                }
                RdpOutputEvent::RailExecuteFailed { .. } => {
                    self.set_error_detail(
                        crate::rdp_transport::RdpText("msg.4a9a57cf533fb44f").into(),
                    );
                    failed = true;
                }
                RdpOutputEvent::ConnectionFailure(error) => {
                    self.clear_input_state();
                    self.worker_reported_end = true;
                    if !failed
                        && !self
                            .fault_error
                            .as_ref()
                            .is_some_and(|(text, _)| text == &self.error)
                        && !self
                            .logon_error
                            .as_ref()
                            .is_some_and(|(text, _)| text == &self.error)
                    {
                        let stage = self.connection_failure_key(&error);
                        let detail = error.report().to_string();
                        self.set_connection_error(stage, detail);
                    }
                    self.connected = false;
                    if !matches!(self.status, RdpStatus::Phrase("msg.988c679d3178eb28")) {
                        self.status = RdpStatus::Phrase("msg.c4cc8bc7356d2f7f");
                    }
                }
                RdpOutputEvent::Terminated(reason) => {
                    self.worker_reported_end = true;
                    closed = true;
                    self.connected = false;
                    self.status = RdpStatus::Phrase("msg.91b05bfe7df01653");
                    if !failed && !self.close_requested {
                        match reason {
                            Err(error) => {
                                let stage = crate::rdp_session_failure::runtime_label(error.kind(), &error)
                                    .unwrap_or("msg.5960476ccdaccd5d");
                                self.set_connection_error(stage, error.report().to_string());
                            }
                            Ok(GracefulDisconnectReason::ServerErrorInfo(info)) => {
                                let stage = crate::rdp_session_failure::server_label(info)
                                    .unwrap_or("msg.5960476ccdaccd5d");
                                self.set_connection_error(stage, info.description());
                            }
                            Ok(GracefulDisconnectReason::ServerInitiated) => {
                                self.set_error_detail(
                                    crate::rdp_transport::RdpText("msg.66a31f04cd9fbb79").into(),
                                );
                            }
                            Ok(GracefulDisconnectReason::Other(reason)) => {
                                self.error = reason;
                            }
                            Ok(GracefulDisconnectReason::IdleTimeout) => {
                                self.set_error_detail(
                                    crate::rdp_transport::RdpText("msg.ffe1ddd3d45b28ba").into(),
                                );
                            }
                            Ok(GracefulDisconnectReason::ReconnectRejected) => {
                                self.set_error_detail(
                                    crate::rdp_transport::RdpText("msg.62082525dc9d4516").into(),
                                );
                            }
                            Ok(GracefulDisconnectReason::UserInitiated) => {}
                        }
                    }
                }
                RdpOutputEvent::AutoReconnecting {
                    attempt,
                    maximum_attempts,
                    response,
                    ..
                } => {
                    self.connected = false;
                    self.clipboard_ready = false;
                    self.clipboard_unavailable = false;
                    self.audio_playback = None;
                    self.graphics_channel = None;
                    self.classic_glyph_rejected = false;
                    self.udp_sideband = false;
                    self.negotiated_security = None;
                    self.connection_stage = None;
                    self.input_transport = None;
                    self.remote_windows = Default::default();
                    self.remote_focus = None;
                    self.clear_input_state();
                    self.metrics = None;
                    self.resize = DesktopResize::default();
                    if self.close_requested {
                        let _ = response.send(AutoReconnectDecision::Stop);
                        continue;
                    }
                    self.location.revoke();
                    self.status = RdpStatus::Reconnecting {
                        attempt: attempt.to_string(),
                        maximum_attempts: maximum_attempts.to_string(),
                    };
                    let _ = response.send(AutoReconnectDecision::Continue);
                }
                RdpOutputEvent::AutoReconnected if !self.close_requested => {
                    self.connected = true;
                    self.status = RdpStatus::Phrase("msg.2cdbcd559dad8f93");
                    self.error.clear();
                    self.connection_error = None;
                    self.fault_error = None;
                    self.detail_error = None;
                    self.logon_error = None;
                }
                RdpOutputEvent::ServerRedirected { target } => {
                    self.location.revoke();
                    self.usb_tab = Default::default();
                    self.clear_input_state();
                    self.status = RdpStatus::Redirected(target.to_string());
                    self.resize = DesktopResize::default();
                    self.connected = false;
                    self.clipboard_ready = false;
                    self.clipboard_unavailable = false;
                    self.audio_playback = None;
                    self.graphics_channel = None;
                    self.classic_glyph_rejected = false;
                    self.udp_sideband = false;
                    self.negotiated_security = None;
                    self.connection_stage = None;
                    self.input_transport = None;
                    self.remote_windows = Default::default();
                    self.remote_focus = None;
                }
                RdpOutputEvent::NetworkCharacteristics {
                    bandwidth_kbps,
                    average_rtt_ms,
                    ..
                } => {
                    self.metrics = Some((average_rtt_ms, bandwidth_kbps));
                }
                RdpOutputEvent::LogonError(info) => {
                    self.error = crate::tr_format!("msg.402ab1bbbae70c2b", info = info);
                    self.logon_error = Some((self.error.clone(), info));
                }
                RdpOutputEvent::DisplayResizeFallback(_) => {
                    self.status = RdpStatus::Phrase("msg.027a4fad0d1b848a");
                }
                RdpOutputEvent::DisplayResizeSkipped { width, height, reason } => {
                    self.resize.reject((width, height), reason, Instant::now());
                }
                RdpOutputEvent::PointerDefault => self.cursor = Cursor::Default,
                RdpOutputEvent::PointerHidden => self.cursor = Cursor::Hidden,
                RdpOutputEvent::PointerBitmap(pointer) => {
                    let side = ctx.input(|i| i.max_texture_side);
                    let (w, h) = (pointer.width as usize, pointer.height as usize);
                    if w == 0 || h == 0 {
                        self.cursor = Cursor::Hidden;
                    } else if w <= side && h <= side && pointer.bitmap_data.len() == w * h * 4 {
                        self.cursor = Cursor::Bitmap {
                            texture: ctx.load_texture(
                                format!("rdp-cursor-{}", self.id),
                                egui::ColorImage::from_rgba_unmultiplied(
                                    [w, h],
                                    &pointer.bitmap_data,
                                ),
                                TextureOptions::LINEAR,
                            ),
                            size: egui::vec2(w as f32, h as f32),
                            hotspot: egui::vec2(pointer.hotspot_x as f32, pointer.hotspot_y as f32),
                        };
                    } else {
                        self.cursor = Cursor::Default;
                    }
                }
                _ => {}
            }
        }
        if !closed
            && self.connection.is_some()
            && self
                .close_started
                .is_some_and(|started| started.elapsed() >= Duration::from_secs(3))
        {
            if self.close_was_connected || !self.close_requested {
                self.set_error_detail(crate::rdp_transport::RdpText("msg.e829890af6d81852").into());
            }
            closed = true;
        }
        if !closed && self.profile.remote_app.is_some() && !self.close_requested {
            let desktop = self.connection.as_ref().map(Connection::virtual_desktop_origin).unwrap_or_default();
            if let Err(error) = self.remote_windows.update_classic_windows(ctx, desktop) {
                self.set_error_detail(error);
                closed = true;
            }
        }
        if closed {
            if let Some(connection) = &self.connection {
                let worker_finished = connection.worker_finished();
                if !self.transport_ending {
                    connection.close();
                    self.transport_ending = true;
                    self.connected = false;
                    self.certificate = None;
                    self.surface = Surface::new(format!("rdp-{}", self.id));
                    self.clear_input_state();
                }
                if !worker_finished {
                    let slow = self
                        .close_started
                        .is_some_and(|started| started.elapsed() >= Duration::from_secs(3));
                    ctx.request_repaint_after(Duration::from_millis(if slow { 300 } else { 25 }));
                    return false;
                }
            }
            self.transport_ending = false;
            self.usb_tab = Default::default();
            self.location.revoke();
            self.connection = None;
            self.remote_windows = Default::default();
            self.remote_focus = None;
            self.close_started = None;
            self.close_was_connected = false;
            self.connected = false;
            self.certificate = None;
            self.clear_input_state();
            if self.error.is_empty() {
                if !self.worker_reported_end && !self.close_requested {
                    self.error = crate::i18n::text("msg.ef14c8e0df71e9f9").into();
                }
                if !matches!(
                    self.status,
                    RdpStatus::Phrase("msg.91b05bfe7df01653" | "msg.988c679d3178eb28")
                ) {
                    self.status = RdpStatus::Phrase("msg.f60fc92b2f4245b3");
                }
            } else if !matches!(
                self.status,
                RdpStatus::Phrase(
                    "msg.91b05bfe7df01653" | "msg.988c679d3178eb28" | "msg.c4cc8bc7356d2f7f"
                )
            ) {
                self.status = RdpStatus::Phrase("msg.c4cc8bc7356d2f7f");
            }
        } else if self.connected && !self.close_requested {
            for code in self.pending_key_releases.clone() {
                if self.play_key(code, false) {
                    self.record(RemoteEvent::Key(code, false));
                }
            }
            while let Some(&(code, pressed)) = self.pending_keys.front() {
                if !self.play_key(code, pressed) {
                    if !pressed {
                        self.pending_key_releases.remove(&code);
                    }
                    break;
                }
                self.pending_keys.pop_front();
                self.record(RemoteEvent::Key(code, pressed));
            }
            if self.pending_pointer_release {
                self.release_pointer();
            }
            if !self.relative_motion.is_captured() {
                self.release_relative_buttons();
            }
            if !self.pending_keys.is_empty()
                || !self.pending_key_releases.is_empty()
                || self.pending_pointer_release
                || (!self.relative_motion.is_captured() && !self.relative_buttons.is_empty())
            {
                ctx.request_repaint_after(Duration::from_millis(25));
            }
        }
        #[cfg(windows)]
        self.flush_digitizer(ctx);
        challenge
    }

    fn request_disconnect(&mut self) {
        if self.close_requested || self.connection.is_none() {
            return;
        }
        self.release();
        let rejected_certificate = if let Some(request) = self.certificate.take() {
            let _ = request.answer.send(Trust::Reject);
            true
        } else {
            false
        };
        if let Some(connection) = &self.connection {
            if rejected_certificate || !self.connected {
                connection.close();
            } else {
                connection.graceful_close();
            }
        }
        self.usb_tab = Default::default();
        self.location.revoke();
        self.close_was_connected = self.connected;
        self.close_requested = true;
        self.connected = false;
        self.close_started = Some(Instant::now());
        self.status = RdpStatus::Phrase("msg.5b779797eff68323");
    }

    fn send(&self, action: impl FnOnce(&Connection) -> bool) -> bool {
        self.connection.as_ref().is_some_and(action)
    }

    fn clear_input_state(&mut self) {
        #[cfg(windows)]
        {
            self.digitizer = None;
            self.pending_digitizer.clear();
            self.digitizer_paused = false;
            self.digitizer_escape = false;
        }
        #[cfg(target_os = "linux")]
        {
            self.linux_touch = None;
            self.linux_touch_epoch = None;
        }
        #[cfg(any(windows, target_os = "linux"))]
        {
            self.rdpei_state = Default::default();
        }
        self.server_input_flags = InputFlags::empty();
        self.release_relative_capture();
        self.relative_escape = false;
        #[cfg(windows)]
        {
            self.digitizer_escape = false;
            self.digitizer_paused = false;
            self.disarm_shell_shortcuts();
        }
        self.held.clear();
        self.pending_key_releases.clear();
        self.pending_keys.clear();
        self.pointer = None;
        self.pending_pointer_release = false;
        self.focused = false;
        self.native_lock_sync = None;
    }

    fn key(&mut self, code: u16, pressed: bool) {
        if self.pending_keys.is_empty() {
            if self.play_key(code, pressed) {
                self.record(RemoteEvent::Key(code, pressed));
                return;
            }
            if !pressed {
                return;
            }
        }
        if self.pending_keys.len() < 16 {
            self.pending_keys.push_back((code, pressed));
        } else {
            self.dropped_input = true;
            self.pending_keys.clear();
            self.pending_key_releases.extend(self.held.iter().copied());
        }
    }

    fn play_key(&mut self, code: u16, pressed: bool) -> bool {
        if !pressed && !self.held.contains(&code) {
            return true;
        }
        if pressed && !self.pending_key_releases.is_empty() {
            return false;
        }
        if self.send(|connection| connection.key(code, pressed)) {
            if pressed {
                self.held.insert(code);
            } else {
                self.held.remove(&code);
                self.pending_key_releases.remove(&code);
            }
            true
        } else {
            if !pressed {
                self.pending_key_releases.insert(code);
            }
            false
        }
    }

    fn sync_modifiers(&mut self, modifiers: egui::Modifiers) {
        for (pressed, code) in [
            (modifiers.shift, 0x2a),
            (modifiers.ctrl, 0x1d),
            (modifiers.alt, 0x38),
            (modifiers.mac_cmd, 0x15b),
        ] {
            if pressed != self.held.contains(&code) {
                self.key(code, pressed);
            }
        }
    }

    fn shortcut(&mut self, codes: &[u16]) {
        let events: Vec<_> = self
            .held
            .iter()
            .map(|&code| (code, false))
            .chain(codes.iter().map(|&code| (code, true)))
            .chain(codes.iter().rev().map(|&code| (code, false)))
            .collect();
        if !self.send(|connection| connection.keys(&events)) {
            self.set_error_detail(crate::rdp_transport::RdpText("msg.979fffc11a86449c").into());
            return;
        }
        self.held.clear();
        self.pending_key_releases.clear();
        self.pending_keys.clear();
        for (code, pressed) in events {
            self.record(RemoteEvent::Key(code, pressed));
        }
    }

    fn mouse_event(&mut self, x: u16, y: u16, flags: PointerFlags, wheel: i16) {
        if !self.send(|connection| {
            connection.send(RdpInputEvent::FastPath(smallvec::smallvec![
                Self::mouse_input(x, y, flags, wheel)
            ]))
        }) {
            self.dropped_input = true;
        }
    }

    fn mouse_input(x: u16, y: u16, flags: PointerFlags, wheel: i16) -> FastPathInputEvent {
        FastPathInputEvent::MouseEvent(MousePdu {
            flags,
            number_of_wheel_rotation_units: wheel.clamp(-256, 255),
            x_position: x,
            y_position: y,
        })
    }

    fn pointer(&mut self, x: u16, y: u16, buttons: u8) {
        let previous = self.pointer;
        if !self.play_pointer(x, y, buttons) {
            return;
        }
        if previous
            .map(|(px, py, pb)| (px, py, pb) != (x, y, buttons))
            .unwrap_or(true)
        {
            self.record(RemoteEvent::Pointer(x, y, buttons));
        }
    }

    fn play_pointer(&mut self, x: u16, y: u16, buttons: u8) -> bool {
        if !self.relative_buttons.is_empty() {
            return false;
        }
        if self.pending_pointer_release && buttons != 0 {
            return false;
        }
        let previous = self.pointer.unwrap_or((x, y, 0));
        let mut events = smallvec::SmallVec::new();
        if self.pointer.is_none() || (previous.0, previous.1) != (x, y) {
            events.push(Self::mouse_input(x, y, PointerFlags::MOVE, 0));
        }
        for (bit, flag) in [
            (1, PointerFlags::LEFT_BUTTON),
            (2, PointerFlags::MIDDLE_BUTTON_OR_WHEEL),
            (4, PointerFlags::RIGHT_BUTTON),
        ] {
            if buttons & bit != previous.2 & bit {
                events.push(Self::mouse_input(
                    x,
                    y,
                    if buttons & bit != 0 {
                        flag | PointerFlags::DOWN
                    } else {
                        flag
                    },
                    0,
                ));
            }
        }
        let sent = events.is_empty()
            || self.send(|connection| connection.send(RdpInputEvent::FastPath(events)));
        if sent {
            self.pointer = Some((x, y, buttons));
            self.pending_pointer_release = false;
        } else if previous.2 & !buttons != 0 {
            self.pending_pointer_release = true;
        }
        sent
    }

    fn release_pointer(&mut self) {
        if let Some((x, y, buttons)) = self.pointer {
            if buttons != 0 {
                self.pointer(x, y, 0);
            }
        }
    }

    fn release(&mut self) {
        #[cfg(windows)]
        self.release_digitizer();
        self.release_relative_capture();
        self.relative_escape = false;
        #[cfg(windows)]
        self.disarm_shell_shortcuts();
        self.pending_keys.clear();
        let keys: Vec<_> = self.held.iter().copied().collect();
        for key in keys {
            self.key(key, false);
        }
        self.release_pointer();
        self.focused = false;
        self.native_lock_sync = None;
    }

    #[cfg(windows)]
    fn disarm_shell_shortcuts(&mut self) {
        crate::rdp_shell_keys::disarm(self.id);
        self.shell_capture_active = false;
    }

    #[cfg(windows)]
    fn poll_shell_shortcuts(
        &mut self,
        ctx: &egui::Context,
        focused: bool,
    ) -> std::collections::VecDeque<crate::rdp_shell_keys::ShellKey> {
        let eligible = self.profile.fullscreen_shortcuts
            && self.profile.remote_app.is_none()
            && focused
            && ctx.input(|input| input.viewport().fullscreen == Some(true))
            && !crate::ui_dialogs::modal_blocks_viewport(ctx, ctx.viewport_id());
        let capture = eligible
            .then(|| {
                let hwnd = crate::ui_dialogs::viewport_native_window(ctx, ctx.viewport_id())?;
                crate::rdp_shell_keys::poll(hwnd, self.id)
            })
            .flatten();
        match capture {
            Some((events, interrupted)) => {
                if interrupted {
                    self.release();
                    self.focused = focused;
                    self.native_lock_sync = keyboard_toggle_state();
                } else {
                    self.shell_capture_active = true;
                }
                ctx.request_repaint_after(Duration::from_millis(12));
                events
            }
            None => {
                if self.shell_capture_active {
                    self.release();
                    self.focused = focused;
                    self.native_lock_sync = focused.then(keyboard_toggle_state).flatten();
                }
                Default::default()
            }
        }
    }

    #[cfg(windows)]
    fn process_shell_shortcuts(
        &mut self,
        events: std::collections::VecDeque<crate::rdp_shell_keys::ShellKey>,
    ) {
        use crate::rdp_shell_keys::ShellKey;
        if events.is_empty() {
            return;
        }
        fn edge(
            held: &mut BTreeSet<u16>,
            edges: &mut Vec<(u16, bool)>,
            code: u16,
            pressed: bool,
        ) {
            if pressed {
                held.insert(code);
            } else if !held.remove(&code) {
                return;
            }
            edges.push((code, pressed));
        }
        let mut held = self.held.clone();
        let mut edges = Vec::new();
        let mut temporary_alt = false;
        for event in events {
            match event {
                ShellKey::Scan { code, pressed } => {
                    if temporary_alt {
                        edge(&mut held, &mut edges, 0x38, false);
                        temporary_alt = false;
                    }
                    edge(&mut held, &mut edges, code, pressed);
                }
                ShellKey::AltTab { shift } => {
                    if !held.contains(&0x38) {
                        edge(&mut held, &mut edges, 0x38, true);
                        temporary_alt = true;
                    }
                    let temporary_shift =
                        shift.filter(|_| !held.contains(&0x2a) && !held.contains(&0x36));
                    if let Some(code) = temporary_shift {
                        edge(&mut held, &mut edges, code, true);
                    }
                    edge(&mut held, &mut edges, 0x0f, true);
                    edge(&mut held, &mut edges, 0x0f, false);
                    if let Some(code) = temporary_shift {
                        edge(&mut held, &mut edges, code, false);
                    }
                }
            }
        }
        if temporary_alt {
            edge(&mut held, &mut edges, 0x38, false);
        }
        if edges.is_empty() {
            return;
        }
        if self.pending_keys.is_empty()
            && self.pending_key_releases.is_empty()
            && self.send(|connection| connection.keys(&edges))
        {
            self.held = held;
            for (code, pressed) in edges {
                self.record(RemoteEvent::Key(code, pressed));
            }
        } else {
            self.pending_key_releases.extend(self.held.difference(&held).copied());
            self.dropped_input = true;
        }
    }

    fn process_native_keyboard(&mut self, batch: egui_winit::RdpKeyboardBatch) {
        use egui_winit::RdpKeyInput;
        if batch.session != self.id {
            return;
        }
        if batch.overflowed {
            self.dropped_input = true;
            self.release();
            return;
        }
        if let Some(locks) = self.native_lock_sync {
            if !self.pending_key_releases.is_empty()
                || !self.send(|connection| {
                    connection.send(RdpInputEvent::FastPath(smallvec::smallvec![
                        FastPathInputEvent::SyncEvent(locks)
                    ]))
                })
            {
                self.dropped_input |= !batch.events.is_empty();
                return;
            }
            self.native_lock_sync = None;
        }
        for event in batch.events {
            match event {
                RdpKeyInput::Scan { code, pressed } => self.key(code, pressed),
                RdpKeyInput::Pause => {
                    let keys = [(0x21d, true), (0x45, true), (0x21d, false), (0x45, false)];
                    if self.pending_keys.is_empty()
                        && self.send(|connection| connection.keys(&keys))
                    {
                        for (code, pressed) in keys {
                            self.record(RemoteEvent::Key(code, pressed));
                        }
                    } else {
                        self.dropped_input = true;
                    }
                }
                RdpKeyInput::SecureAttention => self.shortcut(&[0x1d, 0x38, 0x153]),
                RdpKeyInput::Shortcut(code) => self.shortcut(&[0x1d, code]),
                RdpKeyInput::Text(text) => self.native_text(text),
            }
        }
    }

    fn native_text(&mut self, text: String) {
        if text.is_empty() {
            return;
        }
        if !self.pending_keys.is_empty() || !self.pending_key_releases.is_empty() {
            self.dropped_input = true;
            return;
        }
        let modifiers: smallvec::SmallVec<[u16; 8]> = self
            .held
            .iter()
            .copied()
            .filter(|key| {
                matches!(
                    key,
                    0x2a | 0x36 | 0x1d | 0x11d | 0x38 | 0x138 | 0x15b | 0x15c
                )
            })
            .collect();
        let Some(connection) = &self.connection else {
            return;
        };
        match connection.type_text_with_held_modifiers(&text, &modifiers) {
            Ok(()) => self.record(RemoteEvent::Text(text)),
            Err(error) => self.set_error_detail(error),
        }
    }

    fn type_text(&mut self, text: &str) {
        if self.play_text(text) {
            self.record(RemoteEvent::Text(text.to_owned()));
        }
    }

    fn play_text(&mut self, text: &str) -> bool {
        self.sync_modifiers(egui::Modifiers::default());
        if !self.pending_key_releases.is_empty() {
            return false;
        }
        let Some(connection) = &self.connection else {
            return false;
        };
        match connection.type_text(text) {
            Ok(()) => true,
            Err(error) => {
                self.set_error_detail(error);
                false
            }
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


    fn release_relative_capture(&mut self) {
        self.relative_motion.reset();
        self.relative_request = None;
        self.release_relative_buttons();
    }

    fn relative_packet(flags: PointerRelFlags, x_delta: i16, y_delta: i16) -> FastPathInputEvent {
        FastPathInputEvent::MouseEventRel(MouseRelPdu { flags, x_delta, y_delta })
    }

    fn release_relative_buttons(&mut self) {
        if self.relative_buttons.is_empty() {
            return;
        }
        if !self.server_input_flags.contains(InputFlags::MOUSE_RELATIVE) {
            self.relative_buttons = PointerRelFlags::empty();
            return;
        }
        let events = RELATIVE_BUTTONS.iter().filter_map(|(_, flag)| {
            self.relative_buttons.contains(*flag).then(|| {
                Self::relative_packet(*flag, 0, 0)
            })
        }).collect();
        if self.send(|connection| connection.send(RdpInputEvent::FastPath(events))) {
            self.relative_buttons = PointerRelFlags::empty();
        }
    }

    fn relative_mouse_events(&mut self, events: &[egui::Event]) {
        if !self.relative_motion.is_captured() {
            return;
        }
        let mut buttons = self.relative_buttons;
        let mut packets = smallvec::SmallVec::new();
        for event in events {
            let event = match event {
                egui::Event::MouseMoved(delta) => {
                    let Some((dx, dy)) = self.relative_motion.motion(delta.x.into(), delta.y.into()) else {
                        continue;
                    };
                    Self::relative_packet(PointerRelFlags::MOVE, dx, dy)
                }
                egui::Event::PointerButton { button, pressed, .. } => {
                    let Some((_, flag)) = RELATIVE_BUTTONS.iter().find(|(source, _)| source == button) else {
                        continue;
                    };
                    if buttons.contains(*flag) == *pressed {
                        continue;
                    }
                    buttons.set(*flag, *pressed);
                    Self::relative_packet(
                        *flag | if *pressed { PointerRelFlags::DOWN } else { PointerRelFlags::empty() },
                        0, 0,
                    )
                }
                egui::Event::MouseWheel { unit, delta, .. } => {
                    let multiplier = match unit {
                        egui::MouseWheelUnit::Point => 3.0,
                        egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => 120.0,
                    };
                    if delta.y != 0.0 {
                        packets.push(Self::mouse_input(0, 0, PointerFlags::VERTICAL_WHEEL, (delta.y * multiplier).round() as i16));
                    }
                    if delta.x != 0.0 && self.server_input_flags.contains(InputFlags::TS_MOUSE_HWHEEL) {
                        packets.push(Self::mouse_input(0, 0, PointerFlags::HORIZONTAL_WHEEL, (delta.x * multiplier).round() as i16));
                    }
                    continue;
                }
                _ => continue,
            };
            packets.push(event);
        }
        if packets.is_empty() {
            return;
        }
        if self.send(|connection| connection.send(RdpInputEvent::FastPath(packets))) {
            self.relative_buttons = buttons;
        } else {
            self.dropped_input = true;
            self.release_relative_capture();
        }
    }

    fn relative_pointer(
        &mut self,
        ctx: &egui::Context,
        response: &egui::Response,
        focused: bool,
        native_keyboard: &mut Option<egui_winit::RdpKeyboardBatch>,
        fallback_events: Option<&mut Vec<egui::Event>>,
    ) -> bool {
        let mut escape = false;
        if let Some(batch) = native_keyboard.as_mut().filter(|batch| batch.session == self.id) {
            batch.events.retain(|event| {
                let egui_winit::RdpKeyInput::Scan { code: 1, pressed } = event else {
                    return true;
                };
                if *pressed && self.relative_request.is_some() {
                    self.relative_escape = true;
                    escape = true;
                }
                if self.relative_escape {
                    self.relative_escape = *pressed;
                    return false;
                }
                true
            });
        } else if let Some(events) = fallback_events {
            events.retain(|event| {
                let egui::Event::Key {
                    key,
                    physical_key,
                    pressed,
                    ..
                } = event
                else {
                    return true;
                };
                if *key != egui::Key::Escape && *physical_key != Some(egui::Key::Escape) {
                    return true;
                }
                if *pressed && self.relative_request.is_some() {
                    self.relative_escape = true;
                    escape = true;
                }
                if self.relative_escape {
                    self.relative_escape = *pressed;
                    return false;
                }
                true
            });
        }
        let eligible = focused
            && self.profile.relative_mouse_enabled()
            && self.server_input_flags.contains(InputFlags::MOUSE_RELATIVE)
            && !self.recording
            && !crate::ui_dialogs::modal_blocks_viewport(ctx, ctx.viewport_id());
        if !eligible || escape || ctx.input(|i| i.events.iter().any(|event| matches!(event, egui::Event::Touch { .. }))) {
            let was_captured = self.relative_motion.is_captured();
            self.release_relative_capture();
            return was_captured;
        }
        #[cfg(windows)]
        if let Some(hwnd) = crate::ui_dialogs::viewport_native_window(ctx, ctx.viewport_id()) {
            let viewport = ctx.viewport_id();
            if let Some(request) = &self.relative_request {
                if request.viewport != viewport || request.hwnd != hwnd {
                    self.release_relative_capture();
                } else {
                    match egui_winit::rdp_cursor_capture_result(ctx, viewport, hwnd, request.generation) {
                        Some(true) => {
                            if !self.relative_motion.is_captured() {
                                if self.pending_pointer_release || self.pointer.is_some_and(|(_, _, buttons)| buttons != 0) {
                                    self.release_relative_capture();
                                    return false;
                                }
                                self.relative_motion.set_captured(true);
                                self.pointer = None;
                                return true;
                            }
                            let events = ctx.input(|input| input.events.clone());
                            self.relative_mouse_events(&events);
                            return true;
                        }
                        Some(false) => self.release_relative_capture(),
                        None if self.relative_motion.is_captured()
                            || request.started.elapsed() >= Duration::from_millis(250) =>
                        {
                            self.release_relative_capture();
                        }
                        None => {
                            ctx.request_repaint_after(Duration::from_millis(25));
                            return false;
                        }
                    }
                }
            }
            if response.clicked_by(egui::PointerButton::Primary)
                && self.relative_buttons.is_empty()
                && !self.pending_pointer_release
                && !ctx.input(|input| input.pointer.any_down())
            {
                if let Some(generation) = egui_winit::request_rdp_cursor_capture(ctx, viewport, hwnd, true) {
                    self.relative_request = Some(RelativeCaptureRequest {
                        ctx: ctx.clone(), viewport, hwnd, generation, started: Instant::now(),
                    });
                }
            }
        } else {
            self.release_relative_capture();
        }
        #[cfg(target_os = "linux")]
        {
            let viewport = ctx.viewport_id();
            if let Some(request) = &self.relative_request {
                if request.viewport != viewport {
                    self.release_relative_capture();
                } else {
                    if !self.relative_motion.is_captured() {
                        if self.pending_pointer_release
                            || self.pointer.is_some_and(|(_, _, buttons)| buttons != 0)
                        {
                            self.release_relative_capture();
                            return false;
                        }
                        self.relative_motion.set_captured(true);
                        self.pointer = None;
                        return true;
                    }
                    let events = ctx.input(|input| input.events.clone());
                    self.relative_mouse_events(&events);
                    return true;
                }
            }
            if response.clicked_by(egui::PointerButton::Primary)
                && self.relative_buttons.is_empty()
                && !self.pending_pointer_release
                && !ctx.input(|input| input.pointer.any_down())
            {
                ctx.send_viewport_cmd_to(
                    viewport,
                    egui::ViewportCommand::CursorGrab(egui::CursorGrab::Locked),
                );
                ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::CursorVisible(false));
                self.relative_motion.set_captured(true);
                self.pointer = None;
                self.relative_request = Some(RelativeCaptureRequest {
                    ctx: ctx.clone(),
                    viewport,
                    hwnd: 0,
                    generation: 1,
                    started: Instant::now(),
                });
                return true;
            }
        }
        false
    }

    #[cfg(target_os = "linux")]
    fn linux_digitizer_input(
        &mut self,
        ctx: &egui::Context,
        response: &egui::Response,
        focused: bool,
        origin: (i32, i32),
        dimensions: (u16, u16),
    ) -> bool {
        use crate::rdp_touch_input::{DesktopRect, NativeId, NativeSample, ToolSample, TouchInput};
        use ironrdp_rdpei::contact::TouchPhase;
        use ironrdp_rdpei::pdu::RdpeiPdu;

        let eligible = focused
            && self.connected
            && !self.rdpei_state.suspended
            && self.profile.digitizer_enabled()
            && self.rdpei_state.touch
            && !self.recording
            && self.relative_request.is_none()
            && !crate::ui_dialogs::modal_blocks_viewport(ctx, ctx.viewport_id());
        if !eligible {
            if let Some(touch) = self.linux_touch.as_mut() {
                if touch.has_active_contact() {
                    let ts = self
                        .linux_touch_epoch
                        .map(|e| e.elapsed().as_micros() as u64)
                        .unwrap_or(0);
                    touch.cancel_all(ts);
                    while let Some(packet) = touch.next().cloned() {
                        let sent = match packet {
                            RdpeiPdu::Touch(ev) => self
                                .connection
                                .as_ref()
                                .is_some_and(|c| c.send(RdpInputEvent::Touch(ev))),
                            RdpeiPdu::Pen(ev) => self
                                .connection
                                .as_ref()
                                .is_some_and(|c| c.send(RdpInputEvent::Pen(ev))),
                            _ => true,
                        };
                        if !sent {
                            break;
                        }
                        touch.sent();
                    }
                }
            }
            return false;
        }
        let touch_events: Vec<(egui::TouchDeviceId, egui::TouchId, egui::TouchPhase, egui::Pos2, Option<f32>)> =
            ctx.input(|i| {
                i.events
                    .iter()
                    .filter_map(|ev| match ev {
                        egui::Event::Touch {
                            device_id,
                            id,
                            phase,
                            pos,
                            force,
                        } => Some((*device_id, *id, *phase, *pos, *force)),
                        _ => None,
                    })
                    .collect()
            });
        if touch_events.is_empty() {
            return self
                .linux_touch
                .as_ref()
                .is_some_and(TouchInput::has_active_contact);
        }
        let epoch = *self.linux_touch_epoch.get_or_insert_with(Instant::now);
        let touch = self.linux_touch.get_or_insert_with(|| {
            TouchInput::new(
                if self.rdpei_state.touch {
                    ironrdp_client::rdp::RDPEI_MAX_TOUCH_CONTACTS
                } else {
                    0
                },
                self.rdpei_state.pen,
                self.rdpei_state.multipen,
            )
        });
        let scale = f64::from(ctx.pixels_per_point());
        let rect = DesktopRect {
            min: (
                f64::from(response.rect.min.x) * scale,
                f64::from(response.rect.min.y) * scale,
            ),
            max: (
                f64::from(response.rect.max.x) * scale,
                f64::from(response.rect.max.y) * scale,
            ),
            remote_origin: origin,
            remote_size: dimensions,
        };
        let ts = epoch.elapsed().as_micros() as u64;
        for (device_id, id, phase, pos, force) in touch_events {
            let mapped_phase = match phase {
                egui::TouchPhase::Start => TouchPhase::Started,
                egui::TouchPhase::Move => TouchPhase::Moved,
                egui::TouchPhase::End => TouchPhase::Ended,
                egui::TouchPhase::Cancel => TouchPhase::Canceled,
            };
            let sample = NativeSample {
                id: NativeId {
                    device: device_id.0,
                    pointer: id.0 as u32,
                },
                tool: ToolSample::Finger(mapped_phase),
                position: (f64::from(pos.x) * scale, f64::from(pos.y) * scale),
                pressure: force.map(f64::from),
                timestamp_us: ts,
            };
            if matches!(
                touch.push(sample, rect),
                crate::rdp_touch_input::Routed::Backpressure
            ) {
                touch.cancel_all(ts);
            }
        }
        while let Some(packet) = touch.next().cloned() {
            let sent = match packet {
                RdpeiPdu::Touch(ev) => self
                    .connection
                    .as_ref()
                    .is_some_and(|c| c.send(RdpInputEvent::Touch(ev))),
                RdpeiPdu::Pen(ev) => self
                    .connection
                    .as_ref()
                    .is_some_and(|c| c.send(RdpInputEvent::Pen(ev))),
                _ => true,
            };
            if !sent {
                break;
            }
            touch.sent();
        }
        true
    }


    #[cfg(windows)]
    fn release_digitizer(&mut self) {
        if let Some(digitizer) = self.digitizer.take() {
            digitizer.observer.stop();
            while let Some(packet) = digitizer.observer.next_packet() {
                self.pending_digitizer.push_back(packet);
                digitizer.observer.packet_sent();
            }
        }
    }

    #[cfg(windows)]
    fn send_digitizer_packet(&self, packet: ironrdp_rdpei::pdu::RdpeiPdu) -> bool {
        use ironrdp_rdpei::pdu::RdpeiPdu;
        let event = match packet {
            RdpeiPdu::Touch(event) => RdpInputEvent::Touch(event),
            RdpeiPdu::Pen(event) => RdpInputEvent::Pen(event),
            _ => return false,
        };
        self.send(|connection| connection.send(event))
    }

    #[cfg(windows)]
    fn flush_digitizer(&mut self, ctx: &egui::Context) {
        if !self.connected || self.rdpei_state.suspended {
            return;
        }
        for _ in 0..32 {
            let Some(packet) = self.pending_digitizer.front().cloned().or_else(|| {
                self.digitizer.as_ref()?.observer.next_packet()
            }) else {
                return;
            };
            if !self.send_digitizer_packet(packet) {
                break;
            }
            if self.pending_digitizer.pop_front().is_none() {
                if let Some(digitizer) = &self.digitizer {
                    digitizer.observer.packet_sent();
                }
            }
        }
        ctx.request_repaint_after(Duration::from_millis(25));
    }

    #[cfg(windows)]
    fn digitizer_input(
        &mut self,
        ctx: &egui::Context,
        response: &egui::Response,
        focused: bool,
        origin: (i32, i32),
        dimensions: (u16, u16),
        keyboard: &mut Option<egui_winit::RdpKeyboardBatch>,
    ) {
        if let Some(batch) = keyboard.as_mut().filter(|batch| batch.session == self.id) {
            batch.events.retain(|event| {
                let egui_winit::RdpKeyInput::Scan { code: 1, pressed } = event else {
                    return true;
                };
                if *pressed
                    && self.digitizer.as_ref().is_some_and(|digitizer| digitizer.observer.has_active_contact())
                {
                    self.digitizer_paused = true;
                    self.digitizer_escape = true;
                }
                if self.digitizer_escape {
                    self.digitizer_escape = *pressed;
                    return false;
                }
                true
            });
        }
        if self.digitizer_paused && !self.digitizer_escape && response.clicked() {
            self.digitizer_paused = false;
        }
        let viewport = ctx.viewport_id();
        let eligible = focused
            && self.profile.digitizer_enabled()
            && (self.rdpei_state.touch || self.rdpei_state.pen)
            && !self.digitizer_paused
            && !self.recording
            && self.relative_request.is_none()
            && !crate::ui_dialogs::modal_blocks_viewport(ctx, viewport);
        let hwnd = eligible.then(|| crate::ui_dialogs::viewport_native_window(ctx, viewport)).flatten();
        if self.digitizer.as_ref().is_some_and(|digitizer| {
            Some(digitizer.hwnd) != hwnd
                || digitizer.viewport != viewport
                || !digitizer.observer.is_live()
        }) {
            self.release_digitizer();
        }
        let Some(hwnd) = hwnd else {
            self.flush_digitizer(ctx);
            return;
        };
        if self.digitizer.is_none() && self.pending_digitizer.is_empty() {
            let ctx_for_wake = ctx.clone();
            if let Some(observer) = crate::rdp_touch_win32::DigitizerObserver::attach(hwnd, move || {
                ctx_for_wake.request_repaint_of(viewport);
            }) {
                let generation = observer.generation();
                egui_winit::set_rdp_digitizer_filter(ctx, viewport, generation, move |id| {
                    crate::rdp_touch_win32::DigitizerObserver::claim(hwnd, generation, id)
                });
                self.digitizer = Some(SessionDigitizer { ctx: ctx.clone(), hwnd, viewport, observer });
            }
        }
        if let Some(digitizer) = &self.digitizer {
            let scale = f64::from(ctx.pixels_per_point());
            let physical = |position: egui::Pos2| {
                (f64::from(position.x) * scale, f64::from(position.y) * scale)
            };
            digitizer.observer.route(crate::rdp_touch_input::DesktopRect {
                min: physical(response.rect.min),
                max: physical(response.rect.max),
                remote_origin: origin,
                remote_size: dimensions,
            }, self.rdpei_state);
            digitizer.observer.set_armed(true);
        }
        self.flush_digitizer(ctx);
    }

    fn input(&mut self, ui: &mut egui::Ui, response: &egui::Response, scale: f32, view_only: bool) {
        let dimensions = if self.frame_dimensions.0 != 0 && self.frame_dimensions.1 != 0 {
            self.frame_dimensions
        } else {
            (self.surface.width, self.surface.height)
        };
        self.input_at(ui, response, scale, (0, 0), dimensions, view_only);
    }

    fn input_at(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        scale: f32,
        origin: (i32, i32),
        dimensions: (u16, u16),
        view_only: bool,
    ) {
        let ctx = ui.ctx();
        let escape_released_focus = self.focused
            && response.lost_focus()
            && ctx.memory(|memory| memory.focused().is_none())
            && ctx.input(|input| {
                input.key_pressed(egui::Key::Escape) && !input.pointer.any_pressed()
            });
        if response.clicked() || escape_released_focus {
            response.request_focus();
        }
        let focused =
            response.has_focus() && ctx.input(|i| i.focused) && !view_only && self.connected;
        if !focused && self.focused {
            self.release();
        }
        if focused && !self.focused {
            self.native_lock_sync = keyboard_toggle_state();
        }
        self.focused = focused;
        if focused {
            ctx.memory_mut(|memory| {
                memory.set_focus_lock_filter(response.id, egui::EventFilter {
                    escape: true,
                    ..Default::default()
                });
            });
        }
        #[cfg(windows)]
        let shell_events = self.poll_shell_shortcuts(ctx, focused);
        let send_remote_paste = self.clipboard_ready || !self.profile.allows_clipboard_text_fallback();
        egui_winit::set_remote_clipboard_capture(ctx, focused && send_remote_paste);
        egui_winit::set_rdp_keyboard_capture(ctx, focused.then_some(self.id));
        let mut native_keyboard = egui_winit::take_rdp_keyboard_batch(ctx);
        let mut fallback_events = native_keyboard
            .is_none()
            .then(|| ctx.input(|i| i.events.clone()));
        let relative = self.relative_pointer(
            ctx,
            response,
            focused,
            &mut native_keyboard,
            fallback_events.as_mut(),
        );
        let digitizer_origin = if self.profile.remote_app.is_some() {
            origin
        } else {
            self.connection
                .as_ref()
                .map(Connection::virtual_desktop_origin)
                .unwrap_or(origin)
        };
        #[cfg(windows)]
        self.digitizer_input(
            ctx,
            response,
            focused,
            digitizer_origin,
            dimensions,
            &mut native_keyboard,
        );
        #[cfg(target_os = "linux")]
        let linux_touch_active =
            self.linux_digitizer_input(ctx, response, focused, digitizer_origin, dimensions);
        #[cfg(not(target_os = "linux"))]
        let linux_touch_active = false;
        if relative {
            ctx.input_mut(|i| i.smooth_scroll_delta = egui::Vec2::ZERO);
            ui.output_mut(|o| o.cursor_icon = egui::CursorIcon::None);
        } else if !linux_touch_active
            && self.connected
            && !view_only
            && (response.hovered() || response.dragged())
        {
            if let Some(position) = response
                .interact_pointer_pos()
                .or_else(|| ctx.input(|i| i.pointer.hover_pos()))
            {
                let desktop = self.connection.as_ref()
                    .filter(|_| self.profile.remote_app.is_some())
                    .map(Connection::virtual_desktop_origin)
                    .unwrap_or_default();
                let (x, y) = crate::rdp_rail::pointer_coordinates(
                    position,
                    response.rect,
                    crate::rdp_rail::framebuffer_origin(origin, desktop),
                    dimensions,
                );
                let buttons = ctx.input(|i| {
                    u8::from(i.pointer.button_down(egui::PointerButton::Primary))
                        | (u8::from(i.pointer.button_down(egui::PointerButton::Middle)) << 1)
                        | (u8::from(i.pointer.button_down(egui::PointerButton::Secondary)) << 2)
                });
                self.pointer(x, y, buttons);
                if response.hovered() {
                    let wheel = ctx.input(|i| {
                        i.events
                            .iter()
                            .filter_map(|event| match event {
                                egui::Event::MouseWheel { unit, delta, .. } => Some(
                                    *delta
                                        * match unit {
                                            egui::MouseWheelUnit::Point => 3.0,
                                            egui::MouseWheelUnit::Line
                                            | egui::MouseWheelUnit::Page => 120.0,
                                        },
                                ),
                                _ => None,
                            })
                            .fold(egui::Vec2::ZERO, |sum, delta| sum + delta)
                    });
                    if wheel.y != 0.0 {
                        self.mouse_event(
                            x,
                            y,
                            PointerFlags::VERTICAL_WHEEL,
                            wheel.y.round() as i16,
                        );
                    }
                    if wheel.x != 0.0 && self.server_input_flags.contains(InputFlags::TS_MOUSE_HWHEEL) {
                        self.mouse_event(
                            x,
                            y,
                            PointerFlags::HORIZONTAL_WHEEL,
                            wheel.x.round() as i16,
                        );
                    }
                    ctx.input_mut(|i| i.smooth_scroll_delta = egui::Vec2::ZERO);
                    match &self.cursor {
                        Cursor::Default => {
                            ui.output_mut(|o| o.cursor_icon = egui::CursorIcon::Default)
                        }
                        Cursor::Hidden => ui.output_mut(|o| o.cursor_icon = egui::CursorIcon::None),
                        Cursor::Bitmap {
                            texture,
                            size,
                            hotspot,
                        } => {
                            ui.output_mut(|o| o.cursor_icon = egui::CursorIcon::None);
                            ui.painter().with_clip_rect(response.rect).image(
                                texture.id(),
                                egui::Rect::from_min_size(
                                    position - *hotspot * scale,
                                    *size * scale,
                                ),
                                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                                Color32::WHITE,
                            );
                        }
                    }
                }
            }
        } else {
            self.release_pointer();
        }
        if !focused {
            return;
        }
        if let Some(batch) = native_keyboard {
            self.process_native_keyboard(batch);
            #[cfg(windows)]
            if self.focused {
                self.process_shell_shortcuts(shell_events);
            }
            return;
        }
        let events = fallback_events.unwrap_or_default();
        let has_text = events
            .iter()
            .any(|e| matches!(e, egui::Event::Text(_) | egui::Event::Paste(_)));
        let has_paste = events.iter().any(|e| matches!(e, egui::Event::Paste(_)));
        for event in events {
            match event {
                egui::Event::Copy => self.shortcut(&[0x1d, 0x2e]),
                egui::Event::Cut => self.shortcut(&[0x1d, 0x2d]),
                egui::Event::Paste(_) if send_remote_paste => self.shortcut(&[0x1d, 0x2f]),
                egui::Event::Ime(egui::ImeEvent::Commit(text)) => self.type_text(&text),
                egui::Event::Text(text) | egui::Event::Paste(text) => self.type_text(&text),
                egui::Event::Key {
                    key,
                    physical_key,
                    pressed,
                    modifiers,
                    repeat,
                    ..
                } => {
                    if key == egui::Key::End && modifiers.ctrl && modifiers.alt && !modifiers.shift
                    {
                        if pressed && !repeat {
                            self.shortcut(&[0x1d, 0x38, 0x153]);
                        }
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
                    if let Some(code) = special_key(key) {
                        self.key(code, pressed);
                    } else if !pressed
                        || (!has_text && (modifiers.ctrl || modifiers.alt || modifiers.mac_cmd))
                    {
                        if let Some(code) = physical_key_code(physical_key.unwrap_or(key)) {
                            self.key(code, pressed);
                        }
                    }
                }
                _ => {}
            }
        }
        self.sync_modifiers(ctx.input(|i| i.modifiers));
        #[cfg(windows)]
        self.process_shell_shortcuts(shell_events);
    }

    fn show_remote_windows(
        &mut self,
        ctx: &egui::Context,
        view_only: bool,
        hotkeys: &mut impl FnMut(&egui::Context, u64),
    ) {
        if !self.connected || self.close_requested || self.profile.remote_app.is_none() {
            return;
        }
        let mut windows = std::mem::take(&mut self.remote_windows);
        let mut focused = None;
        for (&id, entry) in windows.entries.iter_mut().filter(|(_, window)| {
            window.shown && (window.surface.ready() || (window.size.0 != 0 && window.size.1 != 0))
        }) {
            let title = if entry.title.is_empty() {
                &self.name
            } else {
                &entry.title
            };
            let size = if entry.size.0 != 0 && entry.size.1 != 0 {
                entry.size
            } else {
                (entry.surface.width, entry.surface.height)
            };
            let mut open = true;
            crate::ui_dialogs::Window::new_display(format!("{title} · RemoteApp"))
                .id(egui::Id::new(("rdp-remoteapp", self.id, id)))
                .default_size([
                    size.0 as f32 / ctx.pixels_per_point(),
                    size.1 as f32 / ctx.pixels_per_point(),
                ])
                .body_scroll(false)
                .close_on_escape(false)
                .open(&mut open)
                .show(ctx, |ui| {
                    egui_winit::set_rdp_keyboard_capture(ui.ctx(), None);
                    egui_winit::set_remote_clipboard_capture(ui.ctx(), false);
                    entry.sync_size(ui, size);
                    if let Some(command) = entry.sync_presentation(ui).filter(|_| !view_only) {
                        let event = RailInputEvent::SystemCommand(SystemCommandPdu {
                            window_id: id,
                            command,
                        });
                        if !self.send(|connection| connection.send(RdpInputEvent::Rail(event))) {
                            self.dropped_input = true;
                        }
                    }
                    if !entry.surface.ready() {
                        ui.spinner();
                        return;
                    }
                    let (response, scale) = entry.surface.show(ui, true);
                    if ui.input(|input| input.focused) && !view_only {
                        if !crate::ui_dialogs::modal_blocks_viewport(ui.ctx(), ui.ctx().viewport_id()) {
                            hotkeys(ui.ctx(), self.id);
                        }
                        if self.remote_focus != Some(id) {
                            self.release();
                            let event = RailInputEvent::Activate(ActivatePdu {
                                window_id: id,
                                enabled: true,
                            });
                            if !self.send(|connection| connection.send(RdpInputEvent::Rail(event)))
                            {
                                self.dropped_input = true;
                                return;
                            }
                            response.request_focus();
                        }
                        focused = Some(id);
                        self.input_at(ui, &response, scale, entry.origin, size, false);
                    }
                });
            if !open {
                if view_only {
                    entry.shown = false;
                } else {
                    let event = RailInputEvent::SystemCommand(SystemCommandPdu {
                        window_id: id,
                        command: SystemCommand::Close,
                    });
                    if !self.send(|connection| connection.send(RdpInputEvent::Rail(event))) {
                        self.dropped_input = true;
                    }
                }
            }
        }
        if focused.is_none() && self.remote_focus.is_some() {
            self.release();
        }
        self.remote_focus = focused;
        self.remote_windows = windows;
    }

    fn tab_label(&self) -> String {
        if self.certificate.is_some() {
            format!(
                "{} · {}",
                self.name,
                crate::i18n::text("msg.43126f8b82d3ea99")
            )
        } else {
            self.name.clone()
        }
    }

    fn shown_error_text(&self) -> Option<String> {
        if self.error.is_empty() {
            return None;
        }
        if let Some((_, stage, detail)) = self
            .connection_error
            .as_ref()
            .filter(|(original, _, _)| original == &self.error)
        {
            let heading = crate::i18n::text(stage);
            let sanitized_full: String = detail
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .filter(|c| !c.is_control())
                .collect();
            let described = if sanitized_full.is_empty() {
                String::new()
            } else {
                let described_full = crate::connection_errors::describe("RDP", &sanitized_full);
                if sanitized_full.chars().count() > 240 {
                    let truncated: String = sanitized_full.chars().take(240).collect();
                    described_full.replacen(&sanitized_full, &truncated, 1)
                } else {
                    described_full
                }
            };
            if !described.is_empty() && described != heading {
                return Some(format!("{heading}\n{described}"));
            }
            return Some(heading.into());
        }
        let shown_error = self
            .logon_error
            .as_ref()
            .filter(|(original, _)| original == &self.error)
            .map(|(_, info)| crate::tr_format!("msg.402ab1bbbae70c2b", info = info))
            .or_else(|| {
                self.detail_error
                    .as_ref()
                    .filter(|(original, _)| original == &self.error)
                    .map(|(_, error)| format!("{error:#}"))
            })
            .or_else(|| {
                self.fault_error
                    .as_ref()
                    .filter(|(original, _)| original == &self.error)
                    .map(|(_, fault)| fault.display())
            })
            .unwrap_or_else(|| self.error.clone());
        Some(crate::connection_errors::describe("RDP", &shown_error))
    }

    fn cancel_credentials_modal(&mut self) {
        self.credentials_modal_open = false;
        self.pending_reconnect = false;
        self.reconnect_vault_waiting = false;
        self.reconnect_vault_key.clear();
        self.credentials.zeroize();
        self.vault_credentials = false;
        self.smartcard_pin.zeroize();
        self.gateway_smartcard_pin.zeroize();
        self.usb_grant = false;
        #[cfg(windows)]
        {
            self.camera_grant = None;
            self.webauthn_grant = false;
            self.webauthn_parent_hwnd = None;
        }
        self.location.revoke();
    }

    fn show_credentials_modal(&mut self, ctx: &egui::Context) -> bool {
        if !self.credentials_modal_open
            || self.connection.is_some()
            || self.one_shot_login.is_some()
        {
            self.credentials_modal_open = false;
            return false;
        }
        let mut open = true;
        let mut cancel = false;
        let mut submit = false;
        let mut vault_requested = false;
        let gw_pin_id = egui::Id::new(("rdp-cred-gw-pin", self.id));
        let main_secret_id = egui::Id::new(("rdp-cred-secret", self.id));
        let gw_pass_id = egui::Id::new(("rdp-cred-gw-pass", self.id));
        let can_load_vault = self.profile.uses_vault_password();
        let vault_on_main = can_load_vault && self.profile.vmconnect.is_none() && !self.profile.smartcard_login;
        let vault_on_gateway = can_load_vault && !vault_on_main;
        crate::ui_dialogs::Window::new(Manager::WINDOW_TITLE)
            .id(egui::Id::new(("rdp-credentials-modal", self.id)))
            .modal(true)
            .default_size([480., 230.])
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label(format!(
                    "{} · {}@{}",
                    self.profile.name,
                    self.profile.username,
                    crate::rdp_transport::format_host_port(&self.profile.host, self.profile.port)
                ));
                ui.add_space(6.);
                if self.profile.uses_gateway_smartcard() {
                    crate::ui_widgets::connection_field(
                        ui,
                        crate::i18n::text("msg.638d4ac69032c6c8"),
                        false,
                        |ui| {
                            let response = crate::ui_widgets::secret_text_edit_enabled(
                                ui,
                                true,
                                gw_pin_id,
                                None,
                                &mut *self.gateway_smartcard_pin,
                            );
                            if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                submit = true;
                            }
                        },
                    );
                }
                if self.profile.vmconnect.is_none() {
                    let (label, entry) = if self.profile.smartcard_login {
                        ("msg.e50700999ab433a8", &mut *self.smartcard_pin)
                    } else {
                        ("msg.cb1a2074b3a027ff", &mut self.credentials.password)
                    };
                    crate::ui_widgets::connection_field(
                        ui,
                        crate::i18n::text(label),
                        false,
                        |ui| {
                            if vault_on_main {
                                ui.horizontal(|ui| {
                                    use crate::ui_widgets::{CONTROL, GAP};
                                    ui.spacing_mut().item_spacing.x = GAP;
                                    let field_width = (ui.available_width() - CONTROL - GAP).max(60.);
                                    let response = crate::ui_widgets::secret_text_edit_enabled(
                                        ui,
                                        true,
                                        main_secret_id,
                                        Some(egui::vec2(field_width, 28.)),
                                        entry,
                                    );
                                    if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                        submit = true;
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
                                        vault_requested = true;
                                    }
                                });
                            } else {
                                let response = crate::ui_widgets::secret_text_edit_enabled(
                                    ui,
                                    true,
                                    main_secret_id,
                                    None,
                                    entry,
                                );
                                if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                    submit = true;
                                }
                            }
                        },
                    );
                }
                if self.profile.gateway_mode != GatewayMode::Disabled
                    && !self.profile.gateway_same_account
                    && !self.profile.uses_gateway_smartcard()
                {
                    crate::ui_widgets::connection_field(
                        ui,
                        crate::i18n::text("msg.9c2fe1d8b6ec618d"),
                        false,
                        |ui| {
                            if vault_on_gateway {
                                ui.horizontal(|ui| {
                                    use crate::ui_widgets::{CONTROL, GAP};
                                    ui.spacing_mut().item_spacing.x = GAP;
                                    let field_width = (ui.available_width() - CONTROL - GAP).max(60.);
                                    let response = crate::ui_widgets::secret_text_edit_enabled(
                                        ui,
                                        true,
                                        gw_pass_id,
                                        Some(egui::vec2(field_width, 28.)),
                                        &mut self.credentials.gateway_password,
                                    );
                                    if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                        submit = true;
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
                                        vault_requested = true;
                                    }
                                });
                            } else {
                                let response = crate::ui_widgets::secret_text_edit_enabled(
                                    ui,
                                    true,
                                    gw_pass_id,
                                    None,
                                    &mut self.credentials.gateway_password,
                                );
                                if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                    submit = true;
                                }
                            }
                        },
                    );
                }
                ui.small(crate::i18n::text(
                    if self.profile.smartcard_login || self.profile.uses_gateway_smartcard() {
                        "msg.0dad1a71546183da"
                    } else {
                        "msg.bc9e66f0eb3338e8"
                    },
                ));
                if let Some(error) = self.shown_error_text() {
                    ui.add_space(4.);
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    cancel = ui.button(crate::i18n::text("msg.8fbe9b75cbdfbfa6")).clicked();
                    if crate::ui_widgets::primary_action(
                        ui,
                        crate::i18n::text("msg.36b4c0b07f08c596"),
                    )
                    .clicked()
                    {
                        submit = true;
                    }
                });
            });
        let clear_secret_states = |ctx: &egui::Context| {
            for id in [gw_pin_id, main_secret_id, gw_pass_id] {
                crate::ui_widgets::clear_secret_text_edit_state(ctx, id);
            }
        };
        if vault_requested {
            self.credentials.zeroize();
            self.vault_credentials = false;
            clear_secret_states(ctx);
        }
        if submit {
            let missing_password = !self.profile.smartcard_login
                && self.profile.requires_password()
                && self.credentials.password.is_empty();
            let missing_gateway_password = !self.profile.uses_gateway_smartcard()
                && self.profile.requires_gateway_password()
                && self.credentials.gateway_password.is_empty();
            if missing_password {
                let key = if self.profile.nla {
                    "msg.451db1a741922100"
                } else {
                    "msg.e679eb124f78d3db"
                };
                self.set_error_detail(crate::rdp_transport::RdpText(key).into());
            } else if missing_gateway_password {
                self.set_error_detail(crate::rdp_transport::RdpText("msg.e679eb124f78d3db").into());
            } else {
                #[cfg(windows)]
                {
                    self.webauthn_parent_hwnd = webauthn_parent_window(ctx);
                }
                match self.connect() {
                    Ok(()) => {
                        self.credentials_modal_open = false;
                        clear_secret_states(ctx);
                    }
                    Err(error) => self.set_error_detail(error),
                }
            }
        } else if !open || cancel {
            self.cancel_credentials_modal();
            clear_secret_states(ctx);
        }
        vault_requested
    }

    fn show(
        &mut self,
        ui: &mut egui::Ui,
        fit: bool,
        view_only: bool,
        auto_resize: bool,
        view: &mut DesktopView,
    ) {
        let desktop_ready = self.profile.remote_app.is_none()
            && self.connected
            && self.surface.ready()
            && self.certificate.is_none();
        if self.connection.is_some() {
            ui.horizontal_wrapped(|ui| {
                if self.connected {
                    let actions = session_actions(
                        ui,
                        !view_only && !self.close_requested,
                        !self.close_requested,
                    );
                    if actions.secure_attention {
                        self.shortcut(&[0x1d, 0x38, 0x153]);
                    }
                    if actions.disconnect {
                        self.request_disconnect();
                    }
                } else if crate::ui_widgets::button_enabled(
                    ui,
                    !self.close_requested,
                    crate::i18n::text("msg.dd8dcdb10a840eae"),
                )
                .clicked()
                {
                    self.request_disconnect();
                }
                if !desktop_ready {
                    return;
                }
                for (mode, icon, key) in [
                    (DesktopMode::Fullscreen, crate::ui_widgets::Icon::Maximize, "msg.98b5ec985d4f0560"),
                    (DesktopMode::Proportional, crate::ui_widgets::Icon::FitScreen, "msg.8164d7ea33f19735"),
                ] {
                    let button = crate::ui_widgets::icon_button(ui, icon, crate::i18n::text(key), false, true);
                    
                    if button.clicked() {
                        self.details_open = false;
                        self.location.dismiss();
                        view.set_mode(ui.ctx(), mode);
                    }
                }
                if ui.button(crate::i18n::text("msg.bd38d43cf415886c")).clicked() {
                    self.details_open = true;
                }
            });
        }
        if desktop_ready {
            if self.details_open {
                let mut open = true;
                crate::ui_dialogs::Window::new("msg.bd38d43cf415886c")
                    .id(egui::Id::new(("rdp-session-information", self.id)))
                    .open(&mut open)
                    .show(ui.ctx(), |ui| self.show_details(ui, view_only));
                if !open {
                    self.details_open = false;
                    self.location.dismiss();
                }
            }
        } else {
            self.details_open = false;
            egui::ScrollArea::vertical()
                .id_salt(("rdp-details-scroll", self.id))
                .auto_shrink([false, true])
                .show(ui, |ui| self.show_details(ui, view_only));
        }
        if self.profile.remote_app.is_some() {
            return;
        }
        if auto_resize {
            self.resize_desktop(ui);
        }
        if self.surface.ready() && self.certificate.is_none() {
            self.desktop(ui, fit, false, view_only, false);
        } else if self.connection.is_some() && self.certificate.is_none() {
            let size = ui.available_size().max(egui::vec2(320.0, 220.0));
            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            crate::connecting_swarm::paint(ui, rect, false);
        }
    }

    fn show_details(&mut self, ui: &mut egui::Ui, view_only: bool) {
        ui.label(self.status.display());
        let metrics = match self.metrics {
            Some((latency, Some(bandwidth))) => crate::tr_format!(
                "msg.5b1ae424c6834e9e",
                latency = latency,
                bandwidth = bandwidth
            ),
            Some((latency, None)) => crate::tr_format!("msg.924b39fca2cb8219", latency = latency),
            None => String::new(),
        };
        ui.small(format!(
            "{} · {}×{} · {}",
            self.endpoint, self.frame_dimensions.0, self.frame_dimensions.1, metrics
        ));
        if let Some(stage) = self.connection_stage {
            ui.small(crate::i18n::text(match stage {
                ConnectionStage::Target(route) => connection_route_key(route, &self.profile),
                ConnectionStage::Gateway(_) => "msg.26fec38dad054d52",
            }));
        }
        if self.connected {
            self.usb_tab.show(ui, view_only);
            if let Some(connection) = &self.connection {
                self.location.show(ui, self.id, &self.endpoint, connection, view_only);
            }
            if let Some(failure) = self.resize.failure_display() {
                ui.small(failure);
            }
            ui.small(self.transport_label());
            ui.small(crate::i18n::text(if self.clipboard_ready {
                "msg.443125cf1c89ac60"
            } else if self.profile.clipboard_enabled() && self.clipboard_unavailable {
                "msg.59dfbd0a38af1b2c"
            } else if self.profile.clipboard_enabled() {
                "msg.63b88d58cebef3b0"
            } else {
                "msg.cbcd3ebbd401910c"
            }));
            if let Some(label) = self.audio_playback_label() {
                ui.small(crate::i18n::text(label));
            }
            if let Some(label) = self.graphics_channel_label() {
                ui.small(crate::i18n::text(label));
            }
            if self.classic_glyph_rejected {
                ui.small(crate::i18n::text("msg.fcc32673730bd5c6"));
            }
            #[cfg(windows)]
            if self.camera_authorized {
                ui.small(crate::i18n::text("msg.3a2ab68a712b3fa4"));
            }
            #[cfg(windows)]
            if let Some(available) = self.webauthn_available {
                ui.small(crate::i18n::text(if available {
                    "msg.97017b48a725b616"
                } else {
                    "msg.d0e19648e967359b"
                }));
            }
        }
        if let Some(transport) = self.input_transport {
            ui.small(crate::i18n::text(input_transport_key(transport)));
        }
        if let Some(protocol) = self.negotiated_security {
            ui.small(protocol.to_string());
        }
        if self.dropped_input {
            ui.small(crate::i18n::text("msg.0e357548d1f6689e"));
        }
        if let (None, Some(login)) = (&self.connection, self.one_shot_login) {
            ui.small(crate::i18n::text(login.disconnected_message()));
        } else if self.connection.is_none() {
            ui.horizontal_wrapped(|ui| {
                ui.small(format!(
                    "{} · {}@{}",
                    self.profile.name,
                    self.profile.username,
                    crate::rdp_transport::format_host_port(&self.profile.host, self.profile.port)
                ));
                crate::ui_widgets::right_actions(ui, |ui| {
                    if crate::ui_widgets::primary_action(
                        ui,
                        crate::i18n::text("msg.36b4c0b07f08c596"),
                    )
                    .clicked()
                    {
                        if self.profile.needs_credentials_prompt(&self.credentials) {
                            if self.profile.uses_vault_password() && self.one_shot_login.is_none() {
                                self.pending_reconnect = true;
                                self.reconnect_vault_waiting = false;
                                self.reconnect_vault_key.clear();
                            } else {
                                self.credentials_modal_open = true;
                            }
                        } else {
                            #[cfg(windows)]
                            { self.webauthn_parent_hwnd = webauthn_parent_window(ui.ctx()); }
                            if let Err(error) = self.connect() {
                                self.set_error_detail(error);
                            }
                        }
                    }
                });
            });
            ui.small(crate::i18n::text(if self.profile.smartcard_login || self.profile.uses_gateway_smartcard() {
                "msg.0dad1a71546183da"
            } else if self.profile.vmconnect.is_some() {
                "msg.978678ccfea11a85"
            } else {
                "msg.69948d7410e55e25"
            }));
        }
        let mut decision = None;
        if let Some(certificate) = &self.certificate {
            ui.group(|ui| {
                ui.heading(if certificate.previous.is_some() {
                    crate::i18n::text("msg.a7fbcbda6162b707")
                } else {
                    crate::i18n::text("msg.1579caed5daefaed")
                });
                ui.label(&certificate.endpoint);
                if let Some(identity) = &certificate.identity {
                    ui.label(crate::tr_format!(
                        "msg.98156fe8ca63e4d7",
                        subject = identity.subject
                    ));
                    ui.label(crate::tr_format!(
                        "msg.a08822a3c9886a07",
                        issuer = identity.issuer
                    ));
                    ui.label(format!("SAN · {}", identity.names));
                    ui.label(crate::tr_format!(
                        "msg.76cca24cfb8f9268",
                        from = identity.valid_from,
                        to = identity.valid_to
                    ));
                }
                ui.monospace(&certificate.fingerprint);
                ui.label(&certificate.reason);
                if let Some(previous) = &certificate.previous {
                    ui.label(crate::tr_format!(
                        "msg.f6146965af6d18a2",
                        previous = previous
                    ));
                }
                ui.label(crate::i18n::text("msg.15ee0c651ef18e9d"));
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    if ui
                        .button(crate::i18n::text("msg.899c5d6de8917aac"))
                        .clicked()
                    {
                        decision = Some(Trust::Reject);
                    }
                    if ui
                        .button(crate::i18n::text("msg.cfea3c949cf6750e"))
                        .clicked()
                    {
                        decision = Some(Trust::Once);
                    }
                    if ui
                        .add_enabled(
                            certificate.can_remember,
                            egui::Button::new(crate::i18n::text("msg.07f97b9e85a24ec9")),
                        )
                        .clicked()
                    {
                        decision = Some(Trust::Remember);
                    }
                });
            });
        }
        if let Some(decision) = decision {
            self.answer_certificate(decision);
            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
        }
        crate::ui_widgets::error_notification(
            ui,
            self.shown_error_text().as_deref().unwrap_or(""),
        );
    }

    fn answer_certificate(&mut self, decision: Trust) {
        let Some(request) = self.certificate.take() else {
            return;
        };
        let sent = !request.is_cancelled() && request.answer.send(decision).is_ok();
        if matches!(decision, Trust::Reject) {
            self.status = RdpStatus::Phrase("msg.988c679d3178eb28");
        } else if sent {
            self.status = if self.connected {
                RdpStatus::Phrase("msg.cd60d66801d950c8")
            } else {
                RdpStatus::Phrase("msg.4b083f28b259c55e")
            };
        }
    }

    fn resize_desktop(&mut self, ui: &egui::Ui) {
        let available = ui.available_size();
        if !self.connected
            || self.frame_dimensions == (0, 0)
            || !self.auto_resize_allowed
            || !available.is_finite()
            || available.x <= 1.0
            || available.y <= 1.0
            || ui.input(|input| input.viewport().minimized == Some(true))
        {
            self.resize.candidate = None;
            return;
        }
        let now = Instant::now();
        let density = ui.ctx().pixels_per_point();
        let desired = (
            (available.x * density).clamp(200.0, 8192.0) as u16 & !1,
            (available.y * density).clamp(200.0, 8192.0) as u16,
        );
        if self.resize.candidate.is_none_or(|(size, _)| size != desired) {
            self.resize.candidate = Some((desired, now + Duration::from_millis(400)));
            self.resize.attempts = 0;
        }
        if desired == self.frame_dimensions || self.resize.pending.is_some() || self.resize.attempts >= 2 {
            return;
        }
        let (_, not_before) = self.resize.candidate.expect("current resize candidate");
        if now < not_before {
            ui.ctx().request_repaint_after(not_before - now);
            return;
        }
        let scale_factor = self.desktop_scale;
        if self.send(|connection| {
            connection.send(RdpInputEvent::Resize {
                width: desired.0,
                height: desired.1,
                scale_factor,
                physical_size: None,
            })
        }) {
            self.resize.pending = Some(desired);
            self.resize.attempts += 1;
        } else {
            ui.ctx().request_repaint_after(Duration::from_millis(25));
        }
    }

    fn desktop(
        &mut self,
        ui: &mut egui::Ui,
        fit: bool,
        fullscreen: bool,
        view_only: bool,
        captures_pointer: bool,
    ) {
        if !self.surface.ready() {
            self.release();
            return;
        }
        let (response, scale) = if fit && fullscreen {
            let width = f32::from(self.surface.width);
            let height = f32::from(self.surface.height);
            let available = ui.available_size().max(egui::Vec2::ZERO);
            let scale = (available.x / width).min(available.y / height);
            ui.add_space((available.y - height * scale) * 0.5);
            ui.vertical_centered(|ui| self.surface.show_scaled(ui, scale))
                .inner
        } else if fit {
            self.surface.show(ui, true)
        } else {
            let scale = 1. / ui.ctx().pixels_per_point();
            egui::ScrollArea::both()
                .id_salt(("rdp-screen", self.id))
                .drag_to_scroll(false)
                .auto_shrink([false, false])
                .show(ui, |ui| self.surface.show_scaled(ui, scale))
                .inner
        };
        
        if captures_pointer {
            self.release();
        } else if scale > 0. {
            self.input(ui, &response, scale, view_only);
        } else {
            self.release();
        }
    }

    fn fullscreen_desktop(
        &mut self,
        ui: &mut egui::Ui,
        view: &mut DesktopView,
        view_only: bool,
        auto_resize: bool,
    ) -> bool {
        if auto_resize && view.mode == DesktopMode::Fullscreen {
            self.resize_desktop(ui);
        }
        let dock = view.toolbar(ui, self.id, !view_only && !self.close_requested, !self.close_requested);
        if dock.actions.secure_attention {
            self.shortcut(&[0x1d, 0x38, 0x153]);
        }
        self.desktop(
            ui,
            view.mode == DesktopMode::Proportional,
            true,
            view_only,
            dock.captures_pointer,
        );
        dock.actions.disconnect
    }
}

#[cfg(windows)]
fn webauthn_parent_window(ctx: &egui::Context) -> Option<isize> {
    let desktop = crate::ui_dialogs::Window::new(Manager::WINDOW_TITLE).viewport_id();
    crate::ui_dialogs::viewport_native_window(ctx, desktop)
        .or_else(|| crate::ui_dialogs::viewport_native_window(ctx, egui::ViewportId::ROOT))
}

impl Drop for Client {
    fn drop(&mut self) {
        #[cfg(windows)]
        self.disarm_shell_shortcuts();
        self.release_relative_capture();
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum DesktopMode {
    #[default]
    Windowed,
    Fullscreen,
    Proportional,
}

#[derive(Default)]
struct DesktopView {
    mode: DesktopMode,
    peek_until: f64,
    shown_client: Option<u64>,
    pinned: bool,
    toolbar_offset: f32,
    toolbar_drag_origin: Option<f32>,
}

#[derive(Default)]
struct SessionActions {
    disconnect: bool,
    secure_attention: bool,
}

fn session_actions(ui: &mut egui::Ui, can_send_keys: bool, can_disconnect: bool) -> SessionActions {
    let secure_attention = ui
        .add_enabled(can_send_keys, egui::Button::new("Ctrl + Alt + Del"))
        .clicked();
    let disconnect_button = crate::ui_widgets::icon_button(
        ui,
        crate::ui_widgets::Icon::Close,
        crate::i18n::text("msg.396b1abe59ed4bc8"),
        false,
        can_disconnect,
    );
    
    let disconnect = disconnect_button.clicked();
    SessionActions { disconnect, secure_attention }
}

#[derive(Default)]
struct ToolbarResult {
    actions: SessionActions,
    captures_pointer: bool,
}

impl DesktopView {
    fn set_mode(&mut self, ctx: &egui::Context, mode: DesktopMode) {
        #[cfg(windows)]
        if mode == DesktopMode::Windowed {
            if let Some(hwnd) = crate::ui_dialogs::viewport_native_window(ctx, ctx.viewport_id()) {
                crate::rdp_shell_keys::disarm_window(hwnd);
            }
        }
        if (self.mode == DesktopMode::Windowed) != (mode == DesktopMode::Windowed) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(
                mode != DesktopMode::Windowed,
            ));
            ctx.request_repaint();
        }
        self.mode = mode;
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, client: u64, can_send_keys: bool, can_disconnect: bool) -> ToolbarResult {
        use crate::ui_widgets::{icon_button, Icon};
        let ctx = ui.ctx();
        let screen = ui.clip_rect();
        let top = screen.top();
        let (time, pointer) = ctx.input(|input| (input.time, input.pointer.hover_pos()));
        let id = egui::Id::new(("rdp-desktop-toolbar", client));
        let limit = ((screen.width() - 64.) / 2.).max(0.);
        let offset = self.toolbar_offset.clamp(-limit, limit);
        let center = screen.center().x + offset;
        let grip = egui::Area::new(id.with("grip"))
            .order(egui::Order::Foreground)
            .movable(false)
            .fixed_pos(egui::pos2(center - 32., top))
            .show(ctx, |ui| {
                let (rect, response) = ui.allocate_exact_size(egui::vec2(64., 10.), egui::Sense::drag());
                ui.painter().rect_filled(rect, 3., ui.visuals().selection.bg_fill);
                response.on_hover_and_drag_cursor(egui::CursorIcon::ResizeHorizontal)
            })
            .inner;
        if grip.drag_started() {
            self.toolbar_drag_origin = Some(offset);
        }
        if let Some(origin) = self.toolbar_drag_origin.filter(|_| grip.dragged()) {
            let movement = ctx.input(|input| {
                input.pointer.press_origin().zip(input.pointer.interact_pos())
                    .map_or(0., |(start, current)| current.x - start.x)
            });
            self.toolbar_offset = (origin + movement).clamp(-limit, limit);
            ctx.request_repaint();
        }
        if grip.drag_stopped() {
            self.toolbar_drag_origin = None;
        }
        let over_grip = pointer.is_some_and(|pos| grip.rect.contains(pos));
        let captures_grip = over_grip || grip.is_pointer_button_down_on();
        let previous = ctx.memory(|memory| memory.area_rect(id));
        if self.shown_client != Some(client)
            || over_grip
            || grip.dragged()
            || (time < self.peek_until
                && pointer.is_some_and(|pos| previous.is_some_and(|r| r.contains(pos))))
        {
            self.shown_client = Some(client);
            self.peek_until = time + 0.75;
        }
        if !self.pinned && time >= self.peek_until {
            return ToolbarResult {
                captures_pointer: captures_grip,
                ..Default::default()
            };
        }
        if !self.pinned {
            ctx.request_repaint_after(Duration::from_secs_f64((self.peek_until - time).max(0.01)));
        }
        let mut actions = SessionActions::default();
        let area = egui::Area::new(id)
            .order(egui::Order::Foreground)
            .movable(false)
            .pivot(egui::Align2::CENTER_TOP)
            .fixed_pos(egui::pos2(center, grip.rect.bottom()))
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for (mode, icon, key) in [
                            (
                                DesktopMode::Fullscreen,
                                Icon::Maximize,
                                "msg.98b5ec985d4f0560",
                            ),
                            (
                                DesktopMode::Proportional,
                                Icon::FitScreen,
                                "msg.8164d7ea33f19735",
                            ),
                            (DesktopMode::Windowed, Icon::Restore, "msg.2503aa6e85cd2955"),
                        ] {
                            let button = icon_button(
                                ui,
                                icon,
                                crate::i18n::text(key),
                                self.mode == mode,
                                true,
                            );
                            
                            if button.clicked() {
                                self.set_mode(ctx, mode);
                            }
                        }
                        if icon_button(
                            ui,
                            Icon::Pin,
                            crate::i18n::text("msg.6a63789d87f91fff"),
                            self.pinned,
                            true,
                        )
                        .clicked()
                        {
                            self.pinned = !self.pinned;
                        }
                        if icon_button(
                            ui,
                            Icon::Minimize,
                            crate::i18n::text("msg.36c25d9ffcfd800a"),
                            false,
                            true,
                        )
                        .clicked()
                        {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                        }
                        actions = session_actions(ui, can_send_keys, can_disconnect);
                    });
                });
            });
        ToolbarResult {
            actions,
            captures_pointer: captures_grip
                || pointer.is_some_and(|pos| area.response.rect.contains(pos)),
        }
    }
}



fn diagnostic_state(profile: &Profile, stage: &str, width: u16, height: u16) -> String {
    crate::tr_format!(
        "msg.1960fd72d894c30c",
        stage = stage,
        width = width,
        height = height,
        nla = profile.nla,
        graphics = profile.graphics_pipeline,
        clipboard = profile.clipboard
    )
}

fn append_session_parameters(state: &mut String, parameters: &SessionParameters) {
    state.push('\n');
    state.push_str(&crate::tr_format!(
        "msg.b86963d2e96d50ac",
        name = parameters.client_name
    ));
    state.push('\n');
    if let Some(interval) = parameters.keepalive_interval {
        state.push_str(&crate::tr_format!(
            "msg.127fdf2d2b812e9b",
            seconds = interval.as_secs()
        ));
    } else {
        state.push_str(crate::i18n::text("msg.30b206e5bae349b6"));
    }

    if parameters.persistent_graphics_cache {
        state.push('\n');
        state.push_str(crate::i18n::text("msg.dab50b4482d81fb1"));
    }

    let utc_offset = |bias: i32, seasonal: i32| {
        let minutes = -(i64::from(bias) + i64::from(seasonal));
        let sign = if minutes < 0 { '-' } else { '+' };
        let minutes = minutes.unsigned_abs();
        format!("{sign}{:02}:{:02}", minutes / 60, minutes % 60)
    };
    let zone = &parameters.timezone;
    let seasonal = if zone.standard_date.0.is_some() { zone.standard_bias } else { 0 };
    let standard = utc_offset(zone.bias, seasonal);
    let zone_name: String = zone.standard_name.chars().filter(|c| !c.is_control()).collect();
    state.push('\n');
    if !parameters.system_timezone {
        state.push_str(&crate::tr_format!("msg.96b2405e7ffc6ee4", offset = standard));
    } else if zone_name.trim().is_empty() {
        state.push_str(&crate::tr_format!("msg.78c8ffdce4e72d1e", offset = standard));
    } else {
        state.push_str(&crate::tr_format!(
            "msg.263e2056a8f5d108",
            name = zone_name,
            offset = standard
        ));
    }
    if zone.daylight_date.0.is_some() {
        state.push('\n');
        state.push_str(&crate::tr_format!(
            "msg.3b29157268dc1f75",
            offset = utc_offset(zone.bias, zone.daylight_bias)
        ));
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
    auto_resize: bool,
}

impl Default for Workspace {
    fn default() -> Self {
        Self {
            tabs: Vec::new(),
            selected: 0,
            fit: true,
            view_only: false,
            auto_resize: false,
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
            Self::TabLimit => crate::tr_format!("msg.3442e1a027729e52", TAB_LIMIT = TAB_LIMIT),
            Self::Save(error) => crate::tr_format!("msg.ce31c6891d6ef1bd", error = error),
            Self::Profiles(error) => crate::tr_format!("msg.9a9019ae64057a54", error = error),
            Self::Workspace(load_error) => {
                crate::tr_format!("msg.a7a82594a99da6a0", load_error = load_error)
            }
            Self::Detailed(error) => format!("{error:#}"),
        }
    }
}

enum RdpFileResult {
    Imported(crate::rdp_file::Imported),
    Exported,
}

#[cfg(any(windows, target_os = "linux"))]
type FolderCheck = std::result::Result<std::path::PathBuf, crate::rdp_transport::RejectedFolder>;

#[cfg(any(windows, target_os = "linux"))]
#[derive(Default)]
struct FolderPreview {
    inputs: Vec<(String, bool)>,
    not_before: Option<Instant>,
    job: Option<(Vec<(String, bool)>, std::sync::mpsc::Receiver<Vec<FolderCheck>>)>,
    result: Option<Result<Vec<FolderCheck>>>,
}

#[cfg(any(windows, target_os = "linux"))]
impl FolderPreview {
    fn update(&mut self, ctx: &egui::Context, profile: &Profile) {
        let inputs = profile
            .folders()
            .map(|(path, read_only)| (path.to_owned(), read_only))
            .collect();
        let now = Instant::now();
        if self.inputs != inputs {
            self.inputs = inputs;
            self.result = None;
            self.not_before = Some(now + Duration::from_millis(300));
        }
        if let Some((inputs, receiver)) = &self.job {
            let result = match receiver.try_recv() {
                Ok(rows) => Some(Ok(rows)),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(Err(
                    crate::rdp_transport::RdpText("msg.1d4aad9c76dfa953").into(),
                )),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
            };
            if let Some(result) = result {
                if *inputs == self.inputs {
                    self.result = Some(result);
                }
                self.job = None;
            }
        }
        if self.inputs.is_empty() || self.result.is_some() {
            return;
        }
        if let Some(wait) = self.not_before.and_then(|time| time.checked_duration_since(now)) {
            ctx.request_repaint_after(wait);
            return;
        }
        if self.job.is_none() {
            let paths = self.inputs.clone();
            let (send, receive) = std::sync::mpsc::channel();
            let repaint = ctx.clone();
            match std::thread::Builder::new().name("batat-rdp-folder-check".into()).spawn(move || {
                let rows = paths.iter().map(|(path, read_only)| {
                    crate::rdp_transport::inspect_shared_folder(path, *read_only)
                }).collect();
                let _ = send.send(rows);
                repaint.request_repaint();
            }) {
                Ok(_) => self.job = Some((self.inputs.clone(), receive)),
                Err(error) => self.result = Some(Err(error.into())),
            }
        }
        if self.job.is_some() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }

    fn show(&mut self, ui: &mut egui::Ui) {
        if self.inputs.is_empty() {
            return;
        }
        match &self.result {
            Some(Ok(rows)) => {
                for (index, row) in rows.iter().enumerate() {
                    ui.monospace(format!(r"\\tsclient\{}", Profile::folder_name(index)));
                    let path = match row {
                        Ok(path) => Some(path),
                        Err(rejected) => rejected.resolved.as_ref(),
                    };
                    if let Some(path) = path {
                        ui.small(crate::tr_format!("msg.f72b37ebc3761f61", path = path.display()));
                    }
                    if let Err(rejected) = row {
                        ui.colored_label(ui.visuals().error_fg_color, rejected.error.to_string());
                    }
                }
            }
            Some(Err(error)) => {
                ui.colored_label(ui.visuals().error_fg_color, error.to_string());
            }
            None => {
                ui.small(crate::i18n::text("msg.2cf083191638ad5a"));
            }
        }
        if self.result.is_some()
            && ui.button(crate::i18n::text("msg.fc51e721cce7758a")).clicked()
        {
            self.result = None;
            self.not_before = None;
            ui.ctx().request_repaint();
        }
    }

    fn can_connect(&self) -> bool {
        self.inputs.is_empty() || self.result.as_ref()
            .is_some_and(|rows| rows.as_ref().is_ok_and(|rows| rows.iter().all(Result::is_ok)))
    }

    fn clear(&mut self) {
        self.inputs.clear();
        self.result = None;
        self.not_before = None;
    }
}

pub struct Manager {
    pub visible: bool,
    settings_visible: bool,
    newly_opened_client: Option<u64>,
    #[cfg(windows)]
    camera_picker: crate::rdp_camera::CameraPicker,
    cloud_launch: crate::rdp_cloud::CloudLaunchDialog,
    clean_path_dialog: crate::rdp_clean_path::RdCleanPathDialog,
    entra_dialog: crate::rdp_entra_dialog::EntraDialog,
    #[cfg(windows)]
    restricted_admin_dialog: crate::rdp_restricted_admin::RestrictedAdminDialog,
    nla_disable_confirmation: Option<egui::ViewportId>,
    desktop_view: DesktopView,
    fullscreen_tab: Option<u64>,
    closing_desktop_window: bool,
    cancel_desktop_close: bool,
    pub(crate) profiles: Vec<Profile>,
    color_depth_migrations: Vec<(String, String)>,
    draft: Profile,
    #[cfg(windows)]
    vmconnect_draft: (String, crate::rdp_vmconnect::VmConnectMode),
    credentials: vault::Credentials,
    vault_credentials: bool,
    clear_secret_editors: bool,
    auto_requested_key: Option<String>,
    credential_save: vault::CredentialSaveDraft,
    connect_saved_requested: bool,
    trace_saved_requested: bool,
    connect_saved_key: String,
    saved_waiting: bool,
    saved_proxy_wait: Option<(String, Instant, bool)>,
    vault_owner: Option<(egui::ViewportId, crate::ui_dialogs::OwnerIdentity, u64)>,
    saved_epoch: u64,
    profile: usize,
    clients: Vec<Client>,
    closing_clients: Vec<(Client, Instant)>,
    rdp_file_request: Option<(egui::ViewportId, bool)>,
    rdp_file_picker: Option<(
        crate::file_picker_broker::Ticket,
        crate::file_picker_broker::Owner,
        Option<Profile>,
    )>,
    rdp_file_job: Option<std::sync::mpsc::Receiver<Result<RdpFileResult>>>,
    rdp_import_skipped: BTreeSet<String>,
    #[cfg(any(windows, target_os = "linux"))]
    local_monitors: Option<Vec<crate::rdp_transport::LocalMonitor>>,
    #[cfg(target_os = "linux")]
    local_monitors_job: Option<std::sync::mpsc::Receiver<Vec<crate::rdp_transport::LocalMonitor>>>,
    selected: usize,
    next_id: u64,
    fit: bool,
    view_only: bool,
    auto_resize: bool,
    error: String,
    own_error: Option<(String, ManagerError)>,
    launch_error: Option<String>,
    workspace_dirty: bool,
    workspace_snapshot: storage::JsonSnapshot,
    #[cfg(any(windows, target_os = "linux"))]
    folder_preview: FolderPreview,
    folder_picker_request: Option<(egui::ViewportId, Option<usize>)>,
    folder_picker: Option<(
        crate::file_picker_broker::Ticket,
        crate::ui_dialogs::OwnerIdentity,
        Option<usize>,
        usize,
        String,
        String,
        Vec<(String, bool)>,
    )>,
}

impl Manager {
    pub(crate) const WINDOW_TITLE: &'static str = "msg.5867151da671a6b7";
    const SETTINGS_WINDOW_ID: &'static str = "rdp-connection-settings";
    const RECOVERY_WINDOW_ID: &'static str = "rdp-workspace-recovery";

    pub(crate) fn focus_window(ctx: &egui::Context) {
        crate::ui_dialogs::Window::new(Self::WINDOW_TITLE).focus_existing(ctx);
    }

    pub(crate) fn reload_external_profiles(&mut self) {
        if self.settings_visible {
            return;
        }
        if let Ok(saved_profiles) = storage::load::<Vec<SavedProfile>>("rdp-profiles.json") {
            self.profiles = saved_profiles
                .into_iter()
                .map(|saved| saved.into_profile().0)
                .collect();
            self.profile = self.profile.min(self.profiles.len().saturating_sub(1));
        }
    }

    fn set_error_detail(&mut self, error: anyhow::Error) {
        let detail = ManagerError::Detailed(error);
        self.error = detail.display();
        self.own_error = Some((self.error.clone(), detail));
    }

    

    

    
    pub fn new() -> Self {
        let mut own_error = None;
        let mut color_depth_migrations = Vec::new();
        let (profiles, mut error) = match storage::load::<Vec<SavedProfile>>("rdp-profiles.json") {
            Ok(saved_profiles) => {
                let profiles = saved_profiles
                    .into_iter()
                    .map(|saved| {
                        let (profile, migrated) = saved.into_profile();
                        if migrated {
                            color_depth_migrations.push((
                                profile.name.clone(),
                                format!("{}:{}", profile.host, profile.port),
                            ));
                        }
                        profile
                    })
                    .collect();
                (profiles, String::new())
            }
            Err(error) => {
                let kind = ManagerError::Profiles(format!("{error:#}"));
                let shown = kind.display();
                own_error = Some((shown.clone(), kind));
                (Vec::new(), shown)
            }
        };
        let (mut workspace_snapshot, loaded_workspace) =
            storage::JsonSnapshot::load::<Workspace>("rdp-workspace.json");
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
        let profile = profiles.len();
        Self {
            visible: false,
            settings_visible: false,
            newly_opened_client: None,
            nla_disable_confirmation: None,
            desktop_view: DesktopView::default(),
            fullscreen_tab: None,
            closing_desktop_window: false,
            cancel_desktop_close: false,
            profiles,
            color_depth_migrations,
            draft: Profile::default(),
            #[cfg(windows)]
            camera_picker: Default::default(),
            cloud_launch: Default::default(),
            clean_path_dialog: Default::default(),
            entra_dialog: Default::default(),
            #[cfg(windows)]
            restricted_admin_dialog: Default::default(),
            #[cfg(windows)]
            vmconnect_draft: (String::new(), crate::rdp_vmconnect::VmConnectMode::Enhanced),
            credentials: vault::Credentials::default(),
            vault_credentials: false,
            clear_secret_editors: false,
            auto_requested_key: None,
            credential_save: Default::default(),
            connect_saved_requested: false,
            trace_saved_requested: false,
            saved_waiting: false,
            saved_proxy_wait: None,
            vault_owner: None,
            saved_epoch: 0,
            connect_saved_key: String::new(),
            profile,
            clients: Vec::new(),
            closing_clients: Vec::new(),
            rdp_file_request: None,
            rdp_file_picker: None,
            rdp_file_job: None,
            rdp_import_skipped: BTreeSet::new(),
            #[cfg(any(windows, target_os = "linux"))]
            local_monitors: None,
            #[cfg(target_os = "linux")]
            local_monitors_job: None,
            selected: 0,
            next_id: 1,
            fit: workspace.fit,
            view_only: workspace.view_only,
            auto_resize: workspace.auto_resize,
            error,
            own_error,
            launch_error: None,
            workspace_dirty: false,
            workspace_snapshot,
            #[cfg(any(windows, target_os = "linux"))]
            folder_preview: FolderPreview::default(),
            folder_picker_request: None,
            folder_picker: None,
        }
    }

    fn persist(&mut self) {
        self.persist_mode(false);
    }

    fn persistent_workspace(&self) -> Workspace {
        Workspace {
            tabs: Vec::new(),
            selected: 0,
            fit: self.fit,
            view_only: self.view_only,
            auto_resize: self.auto_resize,
        }
    }

    fn persist_mode(&mut self, reset: bool) {
        let workspace = self.persistent_workspace();
        let result = if reset {
            self.workspace_snapshot
                .replace_with_backup("rdp-workspace.json", &workspace)
                .map(|_| ())
        } else {
            self.workspace_snapshot
                .save("rdp-workspace.json", &workspace)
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
        let mut fresh = Self::new();
        if fresh.workspace_snapshot.is_blocked() {
            self.set_error_detail(anyhow::anyhow!(fresh.error.clone()));
            return;
        }
        self.fit = fresh.fit;
        self.auto_resize = fresh.auto_resize;
        if fresh.view_only && !self.view_only {
            for client in &mut self.clients {
                client.release();
            }
        }
        self.view_only = fresh.view_only;
        std::mem::swap(&mut self.workspace_snapshot, &mut fresh.workspace_snapshot);
        self.error.clear();
        self.own_error = None;
        self.persist();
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
            if client.connection.is_some() {
                client.request_disconnect();
            } else {
                client.release();
            }
            client.credentials.zeroize();
            client.vault_credentials = false;
            client.smartcard_pin.zeroize();
            client.gateway_smartcard_pin.zeroize();
            client.location.revoke();
        }
    }

    pub(crate) fn collect_errors(&mut self, journal: &mut crate::connection_error_log::Journal) {
        use crate::connection_error_log::Protocol;
        for (profile, endpoint) in self.color_depth_migrations.drain(..) {
            journal.record(
                Protocol::Rdp,
                &profile,
                &endpoint,
                crate::i18n::text("msg.b3a60d8e017b25a4"),
            );
        }
        for client in self
            .clients
            .iter()
            .chain(self.closing_clients.iter().map(|(client, _)| client))
        {
            if client.connection.is_none() && client.error.is_empty() {
                continue;
            }
            let state = client.diagnostic_state();
            if !client.error.is_empty() {
                let details = format!("{}\n\n{state}", client.error);
                let classified = client.connection_error.as_ref()
                    .is_some_and(|(original, _, _)| original == &client.error);
                journal.observe_details(
                    Protocol::Rdp, client.id, &client.name, &client.endpoint, &details, classified,
                );
            } else {
                journal.observe(Protocol::Rdp, client.id, &client.name, &client.endpoint, "");
            }
        }
        self.closing_clients
            .retain(|(client, _)| client.connection.is_some());
        self.checkpoint_activity(journal);
        if !self.error.is_empty() && !self.draft.host.is_empty() {
            journal.observe(
                Protocol::Rdp,
                0,
                &self.draft.name,
                &crate::rdp_transport::format_host_port(&self.draft.host, self.draft.port),
                &self.error,
            );
        }
    }

    pub(crate) fn checkpoint_activity(&self, journal: &mut crate::connection_error_log::Journal) {
        use crate::connection_error_log::RdpCheckpoint;
        let mut active: Vec<_> = self
            .clients
            .iter()
            .chain(self.closing_clients.iter().map(|(client, _)| client))
            .filter(|client| client.connection.is_some())
            .map(|client| RdpCheckpoint {
                profile: client.name.clone(),
                endpoint: client.endpoint.clone(),
                details: client.diagnostic_state(),
            })
            .collect();
        if self.connect_saved_requested && !self.draft.host.is_empty() {
            active.push(RdpCheckpoint {
                profile: self.draft.name.clone(),
                endpoint: crate::rdp_transport::format_host_port(&self.draft.host, self.draft.port),
                details: diagnostic_state(
                    &self.draft,
                    crate::i18n::text("msg.3f3f82055db641aa"),
                    0,
                    0,
                ),
            });
        }
        journal.checkpoint_rdp(active);
    }

    fn close_client(&mut self, index: usize) {
        let mut client = self.clients.remove(index);
        if client.connection.is_some() {
            client.request_disconnect();
            self.closing_clients.push((client, Instant::now()));
        }
        if index < self.selected {
            self.selected -= 1;
        }
        self.selected = self.selected.min(self.clients.len().saturating_sub(1));
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        let active = self.visible.then(|| self.selected_client_id()).flatten();
        self.poll_internal(ctx, active, true);
    }

    pub(crate) fn poll_with_active(&mut self, ctx: &egui::Context, active_rdp_tab: Option<u64>) {
        self.poll_internal(ctx, active_rdp_tab, false);
    }

    pub(crate) fn client_needs_attention(&self, id: u64) -> bool {
        self.clients.iter().any(|client| {
            client.id == id && (client.certificate.is_some() || client.credentials_modal_open)
        })
    }

    fn poll_internal(
        &mut self,
        ctx: &egui::Context,
        active_rdp_tab: Option<u64>,
        standalone_visibility: bool,
    ) {
        const CLOSING_SLOW_POLL_AFTER: Duration = Duration::from_secs(3);
        const CLOSING_HARD_DEADLINE: Duration = Duration::from_secs(15);

        let mut closing_repaint: Option<Duration> = None;
        self.closing_clients.retain_mut(|(client, started)| {
            client.poll(ctx, false);
            let elapsed = started.elapsed();
            if client.connection.is_some() && elapsed >= CLOSING_HARD_DEADLINE {
                tracing::error!(
                    id = client.id,
                    endpoint = %client.endpoint,
                    "RDP worker did not exit within 15s; detaching stuck worker and releasing resources"
                );
                client.surface = Surface::new(format!("rdp-{}", client.id));
                client.remote_windows = Default::default();
                client.connection = None;
                client.transport_ending = false;
                client.connected = false;
                client.close_started = None;
                return false;
            }
            let keep = client.connection.is_some() || !client.error.is_empty();
            if keep && client.connection.is_some() {
                let interval = if elapsed >= CLOSING_SLOW_POLL_AFTER {
                    Duration::from_millis(300)
                } else {
                    Duration::from_millis(50)
                };
                closing_repaint = Some(closing_repaint.map_or(interval, |cur| cur.min(interval)));
            }
            keep
        });
        if let Some(delay) = closing_repaint {
            ctx.request_repaint_after(delay);
        }
        let mut select = None;
        for (index, client) in self.clients.iter_mut().enumerate() {
            let present = active_rdp_tab == Some(client.id);
            if client.poll(ctx, present) && standalone_visibility && !self.visible {
                select = Some(index);
                self.visible = true;
            }
            if client.close_requested && client.connection.is_some() {
                ctx.request_repaint_after(Duration::from_millis(50));
            }
        }
        if let Some(index) = select {
            if let Some(client) = self.clients.get_mut(self.selected) {
                client.release();
            }
            self.selected = index;
        }
    }

    fn remember_vault_owner(&mut self, ctx: &egui::Context, viewport: egui::ViewportId, epoch: u64) {
        self.vault_owner = crate::ui_dialogs::owner_identity(ctx, viewport)
            .map(|identity| (viewport, identity, epoch));
    }

    pub(crate) fn vault_owner(&self, ctx: &egui::Context) -> Option<egui::ViewportId> {
        let (viewport, identity, _) = self.vault_owner?;
        (self.visible && crate::ui_dialogs::owner_identity_live(ctx, identity)).then_some(viewport)
    }

    pub(crate) fn update_vault_owner(&mut self, ctx: &egui::Context, vault: &vault::Manager) {
        let epoch = vault.cancellation_epoch();
        if vault.is_unlocked() || self.vault_owner.is_some_and(|(_, _, saved)| saved != epoch) {
            self.vault_owner = None;
        } else if self.connect_saved_requested && self.saved_waiting
            && self.saved_epoch == epoch && self.vault_owner.is_none()
        {
            let desktop = crate::ui_dialogs::Window::new(Self::WINDOW_TITLE).viewport_id();
            self.remember_vault_owner(ctx, desktop, epoch);
        }
    }

    

    fn request_credential_save(&mut self, vault: &mut vault::Manager) {
        if self.draft.vmconnect.is_some() {
            return;
        }
        let mut credentials = self.credentials.clone();
        if self.draft.smartcard_login {
            credentials.password.zeroize();
            if self.draft.gateway_mode == GatewayMode::Disabled || self.draft.gateway_same_account {
                credentials.gateway_password.zeroize();
            }
        }
        if self.draft.uses_gateway_smartcard() {
            credentials.gateway_password.zeroize();
        }
        self.credential_save.request(
            vault,
            self.draft.credential_key(),
            format!("RDP · {} · {}@{}", self.draft.name, self.draft.username, self.draft.host),
            credentials,
        );
    }
    pub(crate) fn show_settings(&mut self) {
        self.settings_visible = true;
    }

    

    pub(crate) fn open_connection_form(&mut self, ctx: &egui::Context) {
        self.visible = true;
        self.settings_visible = true;
        let id = if self.workspace_snapshot.is_blocked() {
            Self::RECOVERY_WINDOW_ID
        } else {
            Self::SETTINGS_WINDOW_ID
        };
        crate::ui_dialogs::focus_existing_dialog(ctx, egui::Id::new(id));
    }

    pub(crate) fn open_new_connection_form(&mut self, ctx: &egui::Context) {
        if !self.settings_visible || self.profiles.get(self.profile).is_some() {
            self.profile = self.profiles.len();
            self.draft = Profile::default();
            self.reset_settings_form_state();
            self.connect_saved_requested = false;
            self.trace_saved_requested = false;
            self.saved_waiting = false;
            self.saved_proxy_wait = None;
            self.rdp_import_skipped.clear();
            self.error.clear();
            self.own_error = None;
        }
        self.open_connection_form(ctx);
    }

    pub(crate) fn saved_launch_pending(&self) -> bool {
        self.connect_saved_requested
    }

    pub(crate) fn saved_entry_uses_global_proxy(
        &self,
        entry: &crate::saved_connections::Entry,
    ) -> bool {
        crate::saved_connections::checked(&self.profiles, entry)
            .map(|profile| profile.uses_global_proxy())
            .unwrap_or(false)
    }

    pub(crate) fn take_launch_error(&mut self) -> Option<String> {
        self.launch_error.take()
    }

    fn draft_password_id() -> egui::Id {
        egui::Id::new("rdp-draft-password")
    }

    fn draft_gateway_password_id() -> egui::Id {
        egui::Id::new("rdp-draft-gateway-password")
    }

    fn flush_secret_editor_clear(&mut self, ctx: &egui::Context) {
        if std::mem::take(&mut self.clear_secret_editors) {
            crate::ui_widgets::clear_secret_text_edit_state(ctx, Self::draft_password_id());
            crate::ui_widgets::clear_secret_text_edit_state(
                ctx,
                Self::draft_gateway_password_id(),
            );
        }
    }

    

    pub(crate) fn launch_saved_with_trace(
        &mut self,
        entry: &crate::saved_connections::Entry,
        vault: &mut vault::Manager,
        trace: bool,
    ) -> Result<()> {
        self.edit_saved(entry)?;
        self.connect_saved(vault);
        self.trace_saved_requested = trace;
        Ok(())
    }

    fn connect_saved(&mut self, vault: &mut vault::Manager) {
        self.settings_visible = false;
        self.saved_epoch = vault.cancellation_epoch();
        self.connect_saved_requested = true;
        self.connect_saved_key = self.draft.credential_key();
        self.saved_proxy_wait = None;
        let uses_vault_password = self.draft.uses_vault_password();
        self.saved_waiting = uses_vault_password
            && self.credentials.password.is_empty()
            && self.credentials.gateway_password.is_empty()
            && (vault.has_key(&self.connect_saved_key)
                || (!vault.is_unlocked() && vault.may_have_vault()))
            && vault.request_key(self.connect_saved_key.clone());
    }
    pub fn fill_saved(&mut self, key: &str, credentials: &mut vault::Credentials) {
        let mut used = false;
        if (self.visible || self.connect_saved_requested)
            && self.draft.vmconnect.is_none()
            && self.draft.credential_key() == key
        {
            self.saved_waiting = false;
            if self.credentials.password.is_empty() && self.credentials.gateway_password.is_empty()
                || self.vault_credentials
            {
                self.credentials.zeroize();
                self.credentials = credentials.clone();
                if self.draft.smartcard_login {
                    self.credentials.password.zeroize();
                }
                if self.draft.uses_gateway_smartcard() {
                    self.credentials.gateway_password.zeroize();
                }
                self.vault_credentials = true;
                self.clear_secret_editors = true;
                self.credential_save.loaded();
                used = true;
            }
        }
        for client in &mut self.clients {
            if client.one_shot_login.is_some() || client.connection.is_some()
                || client.profile.vmconnect.is_some()
                || client.profile.credential_key() != key
            {
                continue;
            }
            client.reconnect_vault_waiting = false;
            if !client.vault_credentials
                && (!client.credentials.password.is_empty() || !client.credentials.gateway_password.is_empty())
            {
                continue;
            }
            client.credentials.zeroize();
            client.credentials = credentials.clone();
            if client.profile.smartcard_login {
                client.credentials.password.zeroize();
            }
            if client.profile.uses_gateway_smartcard() {
                client.credentials.gateway_password.zeroize();
            }
            client.vault_credentials = true;
            used = true;
        }
        if used {
            credentials.zeroize();
        }
    }

    pub fn clear_saved_credentials(&mut self) {
        self.auto_requested_key = None;
        if self.vault_credentials {
            self.credentials.zeroize();
            self.vault_credentials = false;
            self.clear_secret_editors = true;
            self.credential_save.changed();
        }
        for client in &mut self.clients {
            if client.connection.is_none() && client.vault_credentials {
                client.credentials.zeroize();
                client.vault_credentials = false;
            }
        }
    }

    pub fn focused_client(&self) -> Option<u64> {
        self.clients
            .iter()
            .find(|client| client.focused && client.connected)
            .map(|client| client.id)
    }

    pub(crate) fn macro_client(&self, active_rdp_tab: Option<u64>) -> Option<u64> {
        if self.view_only {
            return None;
        }
        let active = active_rdp_tab?;
        self.clients
            .iter()
            .find(|client| client.id == active && client.connected)
            .map(|client| client.id)
    }

    pub fn has_client(&self, id: u64) -> bool {
        self.clients.iter().any(|client| client.id == id)
    }

    pub fn input_allowed(&self, id: u64) -> bool {
        !self.view_only && self.clients.iter().any(|c| c.id == id && c.connected)
    }

    pub fn release_playback(&mut self, id: u64) {
        if let Some(client) = self.clients.iter_mut().find(|c| c.id == id) {
            client.release();
        }
    }

    pub fn send_key(&mut self, id: u64, code: u32, down: bool) -> bool {
        if self.view_only {
            return false;
        }
        match self
            .clients
            .iter_mut()
            .find(|client| client.id == id && client.connected)
        {
            Some(client) => client.play_key(code as u16, down),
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
            Some(client) => {
                client.release_relative_capture();
                client.play_pointer(x, y, buttons)
            },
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
            Some(client) => client.play_text(text),
            None => false,
        }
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
                    RemoteEvent::Key(code, down) => macros.record_key(u32::from(code), down),
                    RemoteEvent::Pointer(x, y, buttons) => macros.record_pointer(x, y, buttons),
                    RemoteEvent::Text(text) => macros.record_text(&text),
                }
            }
        }
    }

    fn can_disable_nla(&self) -> bool {
        self.draft.vmconnect.is_none()
            && !self.draft.smartcard_login
            && self.draft.credential_guard == CredentialGuard::Disabled
    }

    #[cfg(windows)]
    fn vmconnect_settings(&mut self, ui: &mut egui::Ui) {
        use crate::rdp_vmconnect::{VmConnectId, VmConnectMode, VmConnectProfile, VMCONNECT_PORT};
        use crate::ui_widgets::connection_field as field;

        egui::CollapsingHeader::new(crate::i18n::text("msg.95375743e2b9c610"))
            .id_salt("rdp-vmconnect")
            .default_open(self.draft.vmconnect.is_some())
            .show(ui, |ui| {
                if let Some(profile) = self.draft.vmconnect.as_mut() {
                    ui.label(profile.id.as_str());
                    vmconnect_modes(ui, &mut profile.mode);
                    if ui.button(crate::i18n::text("msg.693812c0702acd67")).clicked() {
                        self.vmconnect_draft = (profile.id.as_str().to_owned(), profile.mode);
                        self.draft.vmconnect = None;
                        self.draft.port = 3389;
                    }
                    return;
                }
                ui.small(crate::i18n::text("msg.978678ccfea11a85"));
                field(ui, crate::i18n::text("msg.609804619618bd17"), false, |ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.vmconnect_draft.0).desired_width(f32::INFINITY));
                });
                vmconnect_modes(ui, &mut self.vmconnect_draft.1);
                let id = self.vmconnect_draft.0.parse::<VmConnectId>().ok();
                let compatible = self.draft.gateway_mode == GatewayMode::Disabled
                    && self.draft.ssh_forward_port.is_none()
                    && self.draft.credential_guard == CredentialGuard::Disabled
                    && !self.draft.smartcard_login
                    && !self.draft.uses_gateway_smartcard()
                    && self.draft.remote_app.is_none()
                    && self.draft.load_balance_info.is_empty();
                let mut action = crate::ui_widgets::button_enabled(
                    ui,
                    compatible && id.is_some(),
                    crate::i18n::text("msg.e69494553bf2d873"),
                );
                if !compatible {
                    action = action.on_disabled_hover_text(crate::i18n::text("msg.178c28483f0a2dcf"));
                }
                if let (true, Some(id)) = (action.clicked(), id) {
                    self.draft.vmconnect = Some(VmConnectProfile { id, mode: self.vmconnect_draft.1 });
                    self.draft.host = "localhost".into();
                    self.draft.port = VMCONNECT_PORT;
                    self.draft.nla = true;
                    self.draft.alternate_shell.clear();
                    self.draft.work_dir.clear();
                    self.credentials.zeroize();
                    self.vault_credentials = false;
                    self.clear_secret_editors = true;
                    self.flush_secret_editor_clear(ui.ctx());
                    self.credential_save.changed();
                }
            });

        fn vmconnect_modes(ui: &mut egui::Ui, mode: &mut VmConnectMode) {
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(mode, VmConnectMode::Basic, crate::i18n::text("msg.d576443804103595"));
                ui.selectable_value(mode, VmConnectMode::Enhanced, crate::i18n::text("msg.9e3742d032f203b0"));
            });
        }
    }

    fn set_nla_requested(&mut self, checked: bool, owner: egui::ViewportId) {
        if checked {
            self.draft.nla = true;
            self.nla_disable_confirmation = None;
        } else if self.draft.nla && self.can_disable_nla() {
            self.nla_disable_confirmation = Some(owner);
        }
    }

    fn resolve_nla_disable(&mut self, confirmed: bool) {
        if self.nla_disable_confirmation.take().is_some() && confirmed && self.can_disable_nla() {
            self.draft.nla = false;
        }
    }

    fn show_nla_disable_confirmation(&mut self, ctx: &egui::Context) {
        let Some(owner) = self.nla_disable_confirmation else {
            return;
        };
        if owner != ctx.viewport_id() {
            return;
        }
        if !self.draft.nla || !self.can_disable_nla() {
            self.resolve_nla_disable(false);
            return;
        }
        let mut open = true;
        let mut cancel = false;
        let mut confirm = false;
        crate::ui_dialogs::Window::new("msg.98070e7a01a89c0b")
            .id(egui::Id::new("rdp-confirm-disable-nla"))
            .owner(owner)
            .owner_modal(true)
            .default_width(470.)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label(crate::i18n::text("msg.8d1802143461500e"));
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    cancel = ui.button(crate::i18n::text("msg.8fbe9b75cbdfbfa6")).clicked();
                    confirm = crate::ui_widgets::primary_action(
                        ui,
                        crate::i18n::text("msg.19fefc7780d79c0c"),
                    ).clicked();
                });
            });
        if !open || cancel || confirm {
            self.resolve_nla_disable(open && confirm && !cancel);
        }
    }

    fn connection_form_visible(&self) -> bool {
        self.visible
            && !self.workspace_snapshot.is_blocked()
            && (self.settings_visible || self.clients.is_empty())
    }

    fn connection_setup(&mut self, ui: &mut egui::Ui, vault: &mut vault::Manager) {
        egui::ScrollArea::vertical()
            .id_salt("rdp-setup-scroll")
            .show(ui, |ui| {
                self.show_connection_error(ui);
                self.connection_settings(ui, vault);
            });
    }

    fn connection_settings(&mut self, ui: &mut egui::Ui, vault: &mut vault::Manager) {
        self.flush_secret_editor_clear(ui.ctx());
        ui.scope(|ui| {
            if self.profiles.get(self.profile).is_some()
                && ui.button(crate::i18n::text("msg.aaed1e96af70cfe3")).clicked()
            {
                self.profile = self.profiles.len();
                self.draft = Profile::default();
                self.reset_settings_form_state();
                self.flush_secret_editor_clear(ui.ctx());
                self.connect_saved_requested = false;
                self.trace_saved_requested = false;
                self.saved_waiting = false;
                self.saved_proxy_wait = None;
                self.rdp_import_skipped.clear();
                self.error.clear();
                self.own_error = None;
            }
            let identity = self.draft.credential_key();
            use crate::ui_widgets::{connection_field as field, connection_pair as pair};
            pair(
                ui,
                |ui| {
                    field(ui, crate::i18n::text("msg.907efbd4ce48253b"), false, |ui| {
                        crate::saved_connections::group_selector(ui, &mut self.draft.group);
                    });
                },
                |ui| {
                    field(ui, crate::i18n::text("msg.1da7e9372e2f45a2"), true, |ui| {
                        crate::ui_widgets::pasteable_singleline(
                            ui,
                            egui::TextEdit::singleline(&mut self.draft.name)
                                .desired_width(f32::INFINITY),
                        );
                    });
                },
            );
            crate::ui_widgets::resizable_columns(ui, "rdp-connection-settings", 2, |panes| {
                {
                    let ui = &mut panes[0];
                    let direct_fields_enabled = self.draft.vmconnect.is_none();
                    let rdp_left_caption = crate::ui_widgets::measure_caption_width(
                        ui,
                        &[
                            crate::i18n::text("msg.5a03382f1926059f"),
                            crate::i18n::text("msg.6d0b5e48e0409bb4"),
                            crate::i18n::text("msg.cb1a2074b3a027ff"),
                        ],
                    );
                    crate::ui_widgets::connection_field_with_width(
                        ui,
                        crate::i18n::text("msg.5a03382f1926059f"),
                        rdp_left_caption,
                        |ui| {
                            ui.horizontal(|ui| {
                                use crate::ui_widgets::{field_label, measure_caption_width, GAP};
                                ui.spacing_mut().item_spacing.x = GAP;
                                let port_label = crate::i18n::text("msg.90947197f86bfdea");
                                let port_label_width = measure_caption_width(ui, &[port_label]);
                                let avail = ui.available_width();
                                let port_width = 72.0_f32.min((avail * 0.35).max(48.0));
                                let host_width =
                                    (avail - port_label_width - port_width - 2. * GAP).max(36.);
                                let _host_edit = crate::ui_widgets::sized_text_edit_enabled(
                                    ui,
                                    direct_fields_enabled,
                                    [host_width, 28.],
                                    egui::TextEdit::singleline(&mut self.draft.host),
                                );
                                field_label(ui, port_label);
                                let _port_edit = crate::ui_widgets::drag_value_enabled(
                                    ui,
                                    direct_fields_enabled,
                                    &mut self.draft.port,
                                    1..=65535,
                                    Some(port_width),
                                );
                                
                            });
                        },
                    );
                    crate::ui_widgets::connection_field_with_width(
                        ui,
                        crate::i18n::text("msg.6d0b5e48e0409bb4"),
                        rdp_left_caption,
                        |ui| {
                            ui.horizontal(|ui| {
                                use crate::ui_widgets::{field_label, measure_caption_width, GAP};
                                ui.spacing_mut().item_spacing.x = GAP;
                                let username = crate::i18n::text("msg.2a5c42af7c00743b");
                                let input_width = ui.available_width()
                                    - measure_caption_width(ui, &[username])
                                    - 2. * GAP;
                                let _domain_edit = crate::ui_widgets::sized_text_edit_enabled(
                                    ui,
                                    direct_fields_enabled,
                                    [(input_width * 0.4).max(36.), 28.],
                                    egui::TextEdit::singleline(&mut self.draft.domain),
                                );
                                field_label(ui, username);
                                let _username_edit = crate::ui_widgets::sized_text_edit_enabled(
                                    ui,
                                    direct_fields_enabled,
                                    [ui.available_width().max(36.), 28.],
                                    egui::TextEdit::singleline(&mut self.draft.username),
                                );
                                
                            });
                        },
                    );
                    crate::ui_widgets::connection_field_with_width(ui, crate::i18n::text("msg.cb1a2074b3a027ff"), rdp_left_caption, |ui| {
                        let password_editable = direct_fields_enabled && !self.draft.smartcard_login;
                        ui.horizontal(|ui| {
                            use crate::ui_widgets::{CONTROL, GAP};
                            ui.spacing_mut().item_spacing.x = GAP;
                            let field_width = (ui.available_width() - CONTROL - GAP).max(60.);
                            if crate::ui_widgets::secret_text_edit_enabled(
                                ui,
                                password_editable,
                                Self::draft_password_id(),
                                Some(egui::vec2(field_width, 28.)),
                                &mut self.credentials.password,
                            )
                            .changed()
                            {
                                self.credential_save.field_changed(vault::CredentialField::Password);
                            }
                            if crate::ui_widgets::icon_button(
                                ui,
                                crate::ui_widgets::Icon::Vault,
                                crate::i18n::text("msg.21ad6639e17daf9c"),
                                false,
                                password_editable,
                            )
                            .clicked()
                            {
                                self.credentials.zeroize();
                                self.vault_credentials = false;
                                self.clear_secret_editors = true;
                                self.flush_secret_editor_clear(ui.ctx());
                                self.credential_save.changed();
                                if !vault.is_unlocked() {
                                    self.remember_vault_owner(
                                        ui.ctx(),
                                        ui.ctx().viewport_id(),
                                        vault.cancellation_epoch(),
                                    );
                                }
                                vault.request_key(identity.clone());
                            }
                        });
                    });
                    #[cfg(windows)]
                    self.vmconnect_settings(ui);
                    ui.separator();
                    egui::Grid::new("rdp-draft-display")
                        .num_columns(2)
                        .show(ui, |ui| {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.1bdcebcf10407544"),
                            );
                            ui.horizontal(|ui| {
                                crate::ui_widgets::drag_value_enabled(
                                    ui,
                                    true,
                                    &mut self.draft.width,
                                    200..=16384,
                                    Some(72.0),
                                );
                                crate::ui_widgets::field_label(ui, "×");
                                crate::ui_widgets::drag_value_enabled(
                                    ui,
                                    true,
                                    &mut self.draft.height,
                                    200..=16384,
                                    Some(72.0),
                                );
                            });
                            ui.end_row();
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.493d6c02340e3daa"),
                            );
                            ui.horizontal_wrapped(|ui| {
                                for (columns, rows, label) in [
                                    (1u8, 1u8, crate::i18n::text("msg.920bfeec5176eb96")),
                                    (2, 1, crate::i18n::text("msg.7da5dd18aa6306ce")),
                                    (1, 2, crate::i18n::text("msg.26957c5f611f9b4d")),
                                    (3, 1, crate::i18n::text("msg.a69670e96194588e")),
                                    (2, 2, crate::i18n::text("msg.9cca6720b67f40f5")),
                                ] {
                                    let selected =
                                        (self.draft.monitor_columns, self.draft.monitor_rows)
                                            == (columns, rows);
                                    if ui.selectable_label(selected, label).clicked() {
                                        self.draft.monitor_columns = columns;
                                        self.draft.monitor_rows = rows;
                                    }
                                }
                            });
                            ui.end_row();
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.fd455de607362878"),
                            );
                            egui::ComboBox::from_id_salt("rdp-desktop-scale")
                                .selected_text(format!("{}%", self.draft.scale))
                                .show_ui(ui, |ui| {
                                    for scale in crate::rdp_transport::DESKTOP_SCALES {
                                        ui.selectable_value(
                                            &mut self.draft.scale,
                                            scale,
                                            format!("{scale}%"),
                                        );
                                    }
                                });
                            ui.end_row();
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.a2bb8d5b8bede5ba"),
                            );
                            ui.horizontal_wrapped(|ui| {
                                for (layout, label) in [
                                    (0u32, crate::i18n::text("msg.aa054105d03d7027")),
                                    (0x0409_0409, crate::i18n::text("msg.6a7bea13f4962389")),
                                    (0x0419_0419, crate::i18n::text("msg.dc793992b965c8d0")),
                                ] {
                                    if ui
                                        .selectable_label(
                                            self.draft.keyboard_layout == layout,
                                            label,
                                        )
                                        .clicked()
                                    {
                                        self.draft.keyboard_layout = layout;
                                    }
                                }
                            });
                            ui.end_row();
                        });
                    if self.draft.uses_virtual_monitor_grid() {
                        ui.small(crate::tr_format!(
                            "msg.0a38ea2caa227424",
                            self.draft.width,
                            self.draft.height,
                            self.draft.desktop_width(),
                            self.draft.desktop_height()
                        ));
                    }
                    #[cfg(any(windows, target_os = "linux"))]
                    ui.collapsing(crate::i18n::text("msg.37748c7ce56bafbe"), |ui| {
                        if ui.checkbox(
                            &mut self.draft.all_local_monitors,
                            crate::i18n::text("msg.2183835a4ce166e5"),
                        ).changed() && self.draft.all_local_monitors {
                            self.draft.local_monitors.clear();
                            self.draft.primary_local_monitor = None;
                        }
                        #[cfg(windows)]
                        let monitors = self
                            .local_monitors
                            .get_or_insert_with(crate::rdp_transport::local_monitors);
                        #[cfg(target_os = "linux")]
                        let monitors: &[crate::rdp_transport::LocalMonitor] = {
                            if let Some(job) = &self.local_monitors_job {
                                match job.try_recv() {
                                    Ok(list) => {
                                        self.local_monitors = Some(list);
                                        self.local_monitors_job = None;
                                    }
                                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                                        self.local_monitors = Some(Vec::new());
                                        self.local_monitors_job = None;
                                    }
                                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                                        ui.ctx().request_repaint_after(Duration::from_millis(50));
                                    }
                                }
                            }
                            if self.local_monitors.is_none() && self.local_monitors_job.is_none() {
                                let (tx, rx) = std::sync::mpsc::channel();
                                let repaint = ui.ctx().clone();
                                std::thread::spawn(move || {
                                    let list = crate::rdp_transport::local_monitors();
                                    let _ = tx.send(list);
                                    repaint.request_repaint();
                                });
                                self.local_monitors_job = Some(rx);
                                ui.ctx().request_repaint_after(Duration::from_millis(50));
                            }
                            self.local_monitors.as_deref().unwrap_or(&[])
                        };
                        for monitor in monitors {
                            let mut checked = self.draft.all_local_monitors
                                || self.draft.local_monitors.contains(&monitor.name);
                            let label =
                                format!("{} · {}×{}", monitor.name, monitor.width, monitor.height);
                            if crate::ui_widgets::checkbox_enabled(
                                ui,
                                !self.draft.all_local_monitors,
                                &mut checked,
                                &label,
                            ).changed() {
                                if checked {
                                    self.draft.local_monitors.push(monitor.name.clone());
                                } else {
                                    self.draft
                                        .local_monitors
                                        .retain(|name| name != &monitor.name);
                                    if self.draft.primary_local_monitor.as_ref() == Some(&monitor.name) {
                                        self.draft.primary_local_monitor = None;
                                    }
                                }
                            }
                        }
                        if !self.draft.local_monitors.is_empty() {
                            let primary_label = crate::i18n::text("msg.75bfb5b68a462bc9");
                            ui.horizontal_wrapped(|ui| {
                                crate::ui_widgets::field_label(ui, primary_label);
                                egui::ComboBox::from_id_salt("rdp-primary-monitor")
                                    .selected_text(self.draft.primary_local_monitor.as_deref()
                                        .unwrap_or_else(|| crate::i18n::text("msg.ed6cb678b9dc5db3")))
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(
                                            &mut self.draft.primary_local_monitor,
                                            None,
                                            crate::i18n::text("msg.ed6cb678b9dc5db3"),
                                        );
                                        for name in &self.draft.local_monitors {
                                            ui.selectable_value(
                                                &mut self.draft.primary_local_monitor,
                                                Some(name.clone()),
                                                name,
                                            );
                                        }
                                    });
                            });
                        }
                        if ui
                            .button(crate::i18n::text("msg.bb82d3f26702b2ea"))
                            .clicked()
                        {
                            self.draft.local_monitors.clear();
                            self.draft.all_local_monitors = false;
                            self.draft.primary_local_monitor = None;
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        let mut nla = self.draft.nla;
                        if crate::ui_widgets::checkbox_enabled(
                            ui,
                            self.nla_disable_confirmation.is_none() && (!nla || self.can_disable_nla()),
                            &mut nla,
                            "NLA / CredSSP",
                        )
                        .on_hover_text(crate::i18n::text("msg.fbf6131a257a45e9"))
                        .changed()
                        {
                            self.set_nla_requested(nla, ui.ctx().viewport_id());
                        }
                        ui.checkbox(
                            &mut self.draft.clipboard,
                            crate::i18n::text("msg.eb31594ab4f133fa"),
                        );
                        ui.checkbox(
                            &mut self.draft.microphone,
                            crate::i18n::text("msg.f0384152952865a0"),
                        );
                        let mut graphics_pipeline = self.draft.graphics_pipeline && !self.draft.compatibility;
                        if crate::ui_widgets::checkbox_enabled(
                            ui,
                            !self.draft.compatibility,
                            &mut graphics_pipeline,
                            crate::i18n::text("msg.c93ad9b9c1526074"),
                        )
                        .on_hover_text(crate::i18n::text("msg.4a0aafc357f5c818"))
                        .changed()
                        {
                            self.draft.graphics_pipeline = graphics_pipeline;
                        }
                        ui.checkbox(
                            &mut self.draft.compatibility,
                            crate::i18n::text("msg.9c1b273b4e0ca9fd"),
                        ).on_hover_text(crate::i18n::text("msg.6b0082769ebf5370"));
                        ui.checkbox(
                            &mut self.draft.bulk_compression,
                            crate::i18n::text("msg.54ee09257f150b38"),
                        );
                        ui.checkbox(
                            &mut self.draft.administrative,
                            crate::i18n::text("msg.65caeea4f25d2415"),
                        );
                    });
                    let cache_available = self.draft.graphics_cache_available();
                    let mut persistent_cache = cache_available && self.draft.persistent_graphics_cache;
                    if crate::ui_widgets::checkbox_enabled(
                        ui,
                        cache_available,
                        &mut persistent_cache,
                        crate::i18n::text("msg.d2cbd03f06659628"),
                    ).on_hover_text(crate::i18n::text("msg.4a73a0a80fc4f7a8")).changed() {
                        self.draft.persistent_graphics_cache = persistent_cache;
                    }
                    let classic_glyphs_available = self.draft.classic_glyphs_available();
                    let mut classic_glyphs = self.draft.classic_glyphs && classic_glyphs_available;
                    if crate::ui_widgets::checkbox_enabled(
                        ui,
                        classic_glyphs_available,
                        &mut classic_glyphs,
                        crate::i18n::text("msg.69e372b8e53d71ed"),
                    ).on_hover_text(crate::i18n::text("msg.6e2c32a9bf6aeea8"))
                        .on_disabled_hover_text(crate::i18n::text("msg.6e2c32a9bf6aeea8"))
                        .changed()
                    {
                        self.draft.classic_glyphs = classic_glyphs;
                    }
                    clipboard_settings_fields(ui, self.draft.clipboard, &mut self.draft.clipboard_settings);
                    if (cfg!(windows) && self.draft.vmconnect.is_none()) || self.draft.smartcard_login {
                        if ui.checkbox(
                            &mut self.draft.smartcard_login,
                            crate::i18n::text("msg.627a49286089c983"),
                        ).on_hover_text(crate::i18n::text("msg.57ec80417b731716")).changed()
                            && self.draft.smartcard_login
                        {
                            self.credentials.password.zeroize();
                            crate::ui_widgets::clear_secret_text_edit_state(
                                ui.ctx(),
                                Self::draft_password_id(),
                            );
                            self.draft.nla = true;
                        }
                        if self.draft.smartcard_login {
                            if !cfg!(windows) {
                                ui.label(egui::RichText::new(crate::i18n::text("msg.3feacde3a89db959")).weak());
                            } else {
                            if !self.draft.smartcard {
                                ui.label(egui::RichText::new(crate::i18n::text("msg.c917a8951f1b8ca2")).weak());
                            }
                            field(ui, crate::i18n::text("msg.6dd9f74133546b8f"), false, |ui| {
                                ui.add(egui::TextEdit::singleline(&mut self.draft.smartcard_fingerprint)
                                    .desired_width(ui.available_width()))
                                    .on_hover_text(crate::i18n::text("msg.e7e89e4164faed4c"));
                            });
                            }
                        }
                    }
                    #[cfg(any(windows, target_os = "linux"))]
                    if self.draft.remote_app.is_none() {
                        #[cfg(windows)]
                        ui.checkbox(
                            &mut self.draft.fullscreen_shortcuts,
                            crate::i18n::text("msg.74de35c649dd6156"),
                        )
                        .on_hover_text(crate::i18n::text("msg.6eeaff1dc28f9e20"));
                        crate::ui_widgets::checkbox_enabled(
                            ui,
                            !self.draft.compatibility && self.draft.vmconnect.is_none(),
                            &mut self.draft.relative_mouse,
                            crate::i18n::text("msg.e97f871a76e23f91"),
                        )
                        .on_hover_text(crate::i18n::text("msg.0125fd7a62d91b05"));
                        crate::ui_widgets::checkbox_enabled(
                            ui,
                            !self.draft.compatibility && self.draft.vmconnect.is_none(),
                            &mut self.draft.digitizer_input,
                            crate::i18n::text("msg.9764c1094d30e70a"),
                        )
                        .on_hover_text(crate::i18n::text("msg.092aedae8b3ed8b9"));
                    }
                    ui.horizontal(|ui| {
                        crate::ui_widgets::field_label(
                            ui,
                            crate::i18n::text("msg.2beaa27a75780106"),
                        );
                        crate::ui_widgets::drag_value_enabled(
                            ui,
                            self.draft.credential_guard == CredentialGuard::Disabled
                                && !self.draft.smartcard_login
                                && !self.draft.uses_gateway_smartcard()
                                && self.draft.vmconnect.is_none(),
                            &mut self.draft.reconnect_attempts,
                            0..=20,
                            None,
                        );
                    });
                    crate::ui_widgets::checkbox_enabled(
                        ui,
                        !self.draft.compatibility
                            && self.draft.gateway_mode == GatewayMode::Disabled
                            && self.draft.ssh_forward_port.is_none()
                            && self.draft.vmconnect.is_none(),
                        &mut self.draft.prefer_udp,
                        crate::i18n::text("msg.d86117008416f904"),
                    );
                    if self.draft.credential_guard != CredentialGuard::Disabled {
                        ui.small(crate::i18n::text("msg.cf090dcc6c85e353"));
                    }
                    field(ui, crate::i18n::text("msg.effc8cd0b7546ef4"), false, |ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.draft.client_name)
                                .desired_width(f32::INFINITY),
                        );
                    });
                    ui.checkbox(
                        &mut self.draft.force_slow_path_input,
                        crate::i18n::text("msg.9e880de1115789b6"),
                    ).on_hover_text(crate::i18n::text("msg.c6af87fc0bb2d9f8"));
                    field(ui, crate::i18n::text("msg.ef71f9ffb1cf2935"), false, |ui| {
                        crate::ui_widgets::drag_value_enabled(
                            ui,
                            true,
                            &mut self.draft.keepalive_seconds,
                            0..=3600,
                            Some(72.0),
                        )
                        .on_hover_text(crate::i18n::text("msg.73e92c3676f697b1"));
                    });
                    field(ui, crate::i18n::text("msg.6a40ca96136a54a0"), false, |ui| {
                        let mut mode = if self.draft.sound_on_server {
                            1
                        } else if self.draft.sound {
                            0
                        } else {
                            2
                        };
                        let labels = [
                            "msg.24ad0188257fe050",
                            "msg.781eec4f5ddb6d7c",
                            "msg.4df791214cd91b57",
                        ];
                        egui::ComboBox::from_id_salt("rdp-audio-mode")
                            .selected_text(crate::i18n::text(labels[mode]))
                            .show_ui(ui, |ui| {
                                for (index, label) in labels.into_iter().enumerate() {
                                    ui.selectable_value(&mut mode, index, crate::i18n::text(label));
                                }
                            });
                        self.draft.sound = mode == 0;
                        self.draft.sound_on_server = mode == 1;
                    });
                    field(ui, crate::i18n::text("msg.6c41ba950caa14ef"), false, |ui| {
                        let options = [
                            (AudioQuality::Dynamic, "msg.cdaac6d22e0eab42"),
                            (AudioQuality::Medium, "msg.b41d26f1f17b3859"),
                            (AudioQuality::High, "msg.b23a21f09d20500a"),
                        ];
                        let current = options
                            .iter()
                            .find(|(mode, _)| *mode == self.draft.audio_quality)
                            .unwrap_or(&options[0]);
                        crate::ui_widgets::combo_box_enabled(
                            ui,
                            self.draft.sound,
                            "rdp-audio-quality",
                            None,
                            false,
                            crate::i18n::text(current.1),
                            |ui| {
                                for (mode, label) in options {
                                    ui.selectable_value(
                                        &mut self.draft.audio_quality,
                                        mode,
                                        crate::i18n::text(label),
                                    );
                                }
                            },
                        );
                    });
                    self.gateway_settings(ui);
                }
                {
                    let ui = &mut panes[1];
                    ui.strong(crate::i18n::text("msg.ee21bdef4837a5f5"));
                    ui.scope(|ui| {
                        use crate::rdp_graphics_preset::GraphicsPreset;
                        ui.horizontal_wrapped(|ui| {
                            for (preset, label) in [
                                (GraphicsPreset::Bandwidth, "msg.134296a2b029353c"),
                                (GraphicsPreset::Balanced, "msg.17711918006f7e93"),
                                (GraphicsPreset::Quality, "msg.4e756d06644736cd"),
                            ] {
                                if ui.button(crate::i18n::text(label)).clicked() {
                                    preset.apply(&mut self.draft);
                                }
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label(crate::i18n::text("msg.a9cd3794fd35fd0a"));
                            ui.selectable_value(
                                &mut self.draft.link,
                                Link::Adaptive,
                                crate::i18n::text("msg.8dca2f78313073c6"),
                            );
                            ui.selectable_value(
                                &mut self.draft.link,
                                Link::Fast,
                                crate::i18n::text("msg.1827190b896f7e01"),
                            );
                            ui.selectable_value(
                                &mut self.draft.link,
                                Link::Slow,
                                crate::i18n::text("msg.6e503025a34ba530"),
                            );
                        });
                        ui.horizontal(|ui| {
                            ui.label(crate::i18n::text("msg.c63c23cd16caaf7a"));
                            for depth in [16, 32] {
                                ui.selectable_value(
                                    &mut self.draft.color_depth,
                                    depth,
                                    crate::tr_format!("msg.9ecf5ca05f449f8a", depth = depth),
                                );
                            }
                        });
                        ui.horizontal_wrapped(|ui| {
                            ui.checkbox(
                                &mut self.draft.wallpaper,
                                crate::i18n::text("msg.4940b189b4fc3f31"),
                            );
                            ui.checkbox(
                                &mut self.draft.themes,
                                crate::i18n::text("msg.79237e0e2d43d26f"),
                            );
                            ui.checkbox(
                                &mut self.draft.font_smoothing,
                                crate::i18n::text("msg.bbf29fc7b5494514"),
                            );
                            ui.checkbox(
                                &mut self.draft.composition,
                                crate::i18n::text("msg.a4d351a2aa320b5d"),
                            );
                            ui.checkbox(
                                &mut self.draft.window_drag,
                                crate::i18n::text("msg.1454317262e47830"),
                            );
                            ui.checkbox(
                                &mut self.draft.menu_animations,
                                crate::i18n::text("msg.ff960db8a9797a76"),
                            );
                            ui.checkbox(
                                &mut self.draft.lossy,
                                crate::i18n::text("msg.246ce96207bc440c"),
                            );
                        });
                    });
                    #[cfg(any(windows, target_os = "linux"))]
                    ui.strong(crate::i18n::text("msg.b974f279041d58f3"));
                    #[cfg(any(windows, target_os = "linux"))]
                    ui.scope(|ui| {
                        ui.label(crate::i18n::text("msg.62817b3b26809d69"));
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.draft.shared_folder)
                                    .desired_width((ui.available_width() - 210.).max(30.))
                                    .hint_text(crate::i18n::text("msg.ba7e3a13729d4dc3")),
                            );
                            if crate::ui_widgets::button_enabled(
                                ui,
                                self.folder_picker.is_none(),
                                crate::i18n::text("msg.a413d0a1c6ad9bde"),
                            )
                            .clicked()
                            {
                                self.folder_picker_request = Some((ui.ctx().viewport_id(), None));
                            }
                            ui.checkbox(
                                &mut self.draft.shared_folder_read_only,
                                crate::i18n::text("msg.50cee3d628b17475"),
                            );
                        });
                        #[cfg(any(windows, target_os = "linux"))]
                        {
                            ui.separator();
                            ui.label(crate::i18n::text("msg.32d5ed71e8606c97"));
                            let mut remove = None;
                            for (index, folder) in self.draft.extra_folders.iter_mut().enumerate() {
                                ui.horizontal(|ui| {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut folder.path)
                                            .desired_width((ui.available_width() - 210.).max(30.))
                                            .hint_text(crate::i18n::text("msg.f538dd191e77254c")),
                                    );
                                    if crate::ui_widgets::button_enabled(
                                        ui,
                                        self.folder_picker.is_none(),
                                        crate::i18n::text("msg.a413d0a1c6ad9bde"),
                                    )
                                    .clicked()
                                    {
                                        self.folder_picker_request =
                                            Some((ui.ctx().viewport_id(), Some(index)));
                                    }
                                    ui.checkbox(
                                        &mut folder.read_only,
                                        crate::i18n::text("msg.50cee3d628b17475"),
                                    );
                                    if crate::ui_widgets::icon_button(
                                        ui,
                                        crate::ui_widgets::Icon::Close,
                                        crate::i18n::text("msg.adeace01fc3b5269"),
                                        false,
                                        true,
                                    )
                                    .clicked()
                                    {
                                        remove = Some(index);
                                    }
                                });
                            }
                            if let Some(index) = remove {
                                self.folder_picker = None;
                                self.folder_picker_request = None;
                                self.draft.extra_folders.remove(index);
                            }
                            if crate::ui_widgets::button_enabled(
                                ui,
                                self.draft.extra_folders.len() < 8,
                                crate::i18n::text("msg.235313189c974ff0"),
                            )
                            .clicked()
                            {
                                self.draft
                                    .extra_folders
                                    .push(crate::rdp_transport::Folder::default());
                            }
                            #[cfg(windows)]
                            {
                                ui.separator();
                                rdp_device_fields(ui, &mut self.draft);
                                ui.add_enabled_ui(self.draft.vmconnect.is_none(), |ui| self.camera_picker.show(ui));
                            }
                        }
                        self.folder_preview.update(ui.ctx(), &self.draft);
                        self.folder_preview.show(ui);
                    });
                    ui.strong("Remote Credential Guard");
                    let direct_right_enabled = self.draft.vmconnect.is_none();
                    for (mode, label) in [
                        (
                            CredentialGuard::Disabled,
                            crate::i18n::text("msg.4df791214cd91b57"),
                        ),
                        (
                            CredentialGuard::Negotiate,
                            crate::i18n::text("msg.7a7a701a4cc25519"),
                        ),
                        (
                            CredentialGuard::Kerberos,
                            crate::i18n::text("msg.74f9712fde564737"),
                        ),
                        (
                            CredentialGuard::Ntlm,
                            crate::i18n::text("msg.948b9c8368cfdc3a"),
                        ),
                    ] {
                        crate::ui_widgets::selectable_value_enabled(
                            ui,
                            direct_right_enabled,
                            &mut self.draft.credential_guard,
                            mode,
                            label,
                        );
                    }
                    if self.draft.credential_guard != CredentialGuard::Disabled {
                        ui.label(crate::i18n::text("msg.385e2a808bc3e26a"));
                    }
                    ui.strong(crate::i18n::text("msg.e04a7380babfc886"));
                    let mut remote_app = self.draft.remote_app.is_some();
                    if crate::ui_widgets::checkbox_enabled(
                        ui,
                        direct_right_enabled,
                        &mut remote_app,
                        "RemoteApp",
                    )
                    .changed()
                    {
                        self.draft.remote_app =
                            remote_app.then(crate::rdp_transport::RemoteApp::default);
                    }
                    if let Some(app) = self.draft.remote_app.as_mut() {
                        for (label, text) in [
                            ("msg.e301f822d3ae1765", &mut app.program),
                            ("msg.4745d40d01d2e038", &mut app.arguments),
                            ("msg.bf5423fe8102b06e", &mut app.directory),
                        ] {
                            field(ui, crate::i18n::text(label), false, |ui| {
                                crate::ui_widgets::text_edit_enabled(
                                    ui,
                                    direct_right_enabled,
                                    egui::TextEdit::singleline(text).desired_width(f32::INFINITY),
                                );
                            });
                        }
                    } else {
                        field(ui, crate::i18n::text("msg.f046206b1beb2dec"), false, |ui| {
                            crate::ui_widgets::text_edit_enabled(
                                ui,
                                direct_right_enabled,
                                egui::TextEdit::singleline(&mut self.draft.alternate_shell)
                                    .desired_width(f32::INFINITY),
                            );
                        });
                        field(ui, crate::i18n::text("msg.bf5423fe8102b06e"), false, |ui| {
                            crate::ui_widgets::text_edit_enabled(
                                ui,
                                direct_right_enabled,
                                egui::TextEdit::singleline(&mut self.draft.work_dir)
                                    .desired_width(f32::INFINITY),
                            );
                        });
                        ui.small(crate::i18n::text("msg.7808deeb68c2583a"));
                    }
                    ui.strong(crate::i18n::text("msg.286c02ee050f2dbb"));
                    let mut ssh_forward = self.draft.ssh_forward_port.is_some();
                    if crate::ui_widgets::checkbox_enabled(
                        ui,
                        direct_right_enabled
                            && (ssh_forward || self.draft.gateway_mode == GatewayMode::Disabled),
                        &mut ssh_forward,
                        crate::i18n::text("msg.713ac0b6a7f11673"),
                    )
                    .on_disabled_hover_text(crate::i18n::text("msg.ec995af3dca1434b"))
                    .changed()
                    {
                        self.draft.ssh_forward_port = ssh_forward.then_some(33890);
                    }
                    if let Some(port) = &mut self.draft.ssh_forward_port {
                        field(ui, crate::i18n::text("msg.209c85d8e0e1e2ed"), false, |ui| {
                            crate::ui_widgets::drag_value_enabled(
                                ui,
                                direct_right_enabled,
                                port,
                                1..=u16::MAX,
                                None,
                            )
                            .on_hover_text(crate::i18n::text("msg.dd6cd4876645fc0e"));
                        });
                    }
                    field(ui, crate::i18n::text("msg.c1f5ad83cc5f34db"), false, |ui| {
                        crate::ui_widgets::text_edit_enabled(
                            ui,
                            direct_right_enabled,
                            egui::TextEdit::singleline(&mut self.draft.load_balance_info)
                                .desired_width(f32::INFINITY),
                        );
                    });
                }
            });
            if self.draft.credential_key() != identity {
                self.credentials.zeroize();
                self.vault_credentials = false;
                self.clear_secret_editors = true;
                self.flush_secret_editor_clear(ui.ctx());
                self.credential_save.changed();
            }
            if !self.rdp_import_skipped.is_empty() {
                let keys = self
                    .rdp_import_skipped
                    .iter()
                    .take(25)
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join(", ");
                ui.small(crate::tr_format!(
                    "msg.fef21b7f721878d1",
                    count = self.rdp_import_skipped.len(),
                    keys = keys
                ));
            }
            self.connection_actions(ui, vault);
            if let Some(response) = ui
                .memory(|memory| memory.focused())
                .and_then(|id| ui.ctx().read_response(id))
                .filter(|response| response.gained_focus() && !ui.clip_rect().contains_rect(response.rect))
            {
                ui.scroll_to_rect(response.rect, None);
            }
            self.show_nla_disable_confirmation(ui.ctx());
        });
    }

    fn gateway_settings(&mut self, ui: &mut egui::Ui) {
        use crate::{i18n::text, ui_widgets::connection_field as field};

        ui.separator();
        ui.strong(text("msg.b60b86aa3bad1bb9"));
        let previous_mode = self.draft.gateway_mode;
        let gateway_selectable =
            self.draft.vmconnect.is_none() && self.draft.ssh_forward_port.is_none();
        ui.horizontal_wrapped(|ui| {
            for (mode, label) in [
                (GatewayMode::Detect, "msg.edb2b7fb3b047bce"),
                (GatewayMode::Always, "msg.22f51c4c12bfb9e6"),
                (GatewayMode::Disabled, "msg.36f02ed8c8b553a9"),
            ] {
                crate::ui_widgets::selectable_value_enabled(
                    ui,
                    gateway_selectable,
                    &mut self.draft.gateway_mode,
                    mode,
                    text(label),
                );
            }
        });
        if self.draft.gateway_mode == GatewayMode::Disabled {
            if previous_mode != GatewayMode::Disabled {
                self.draft.gateway_smartcard_fingerprint = None;
            }
            return;
        }

        let gw_enabled = self.draft.vmconnect.is_none();
        egui::Frame::group(ui.style()).show(ui, |ui| {
            if cfg!(windows) || self.draft.uses_gateway_smartcard() {
                let mut uses_card = self.draft.uses_gateway_smartcard();
                if crate::ui_widgets::checkbox_enabled(
                    ui,
                    gw_enabled && (uses_card || self.draft.can_select_gateway_smartcard()),
                    &mut uses_card,
                    crate::i18n::text("msg.6e6063a9ed621ab6"),
                )
                .changed()
                {
                    self.draft.gateway_smartcard_fingerprint = uses_card.then(String::new);
                }
            }
            field(ui, crate::i18n::text("msg.a2b2970ada54730f"), false, |ui| {
                crate::ui_widgets::text_edit_enabled(
                    ui,
                    gw_enabled,
                    egui::TextEdit::singleline(&mut self.draft.gateway_endpoint)
                        .desired_width(f32::INFINITY),
                );
            });
            crate::ui_widgets::checkbox_enabled(
                ui,
                gw_enabled,
                &mut self.draft.gateway_rpch,
                crate::i18n::text("msg.3bab6b498b9f7c75"),
            );
            crate::ui_widgets::checkbox_enabled(
                ui,
                gw_enabled,
                &mut self.draft.gateway_same_account,
                crate::i18n::text("msg.352d9b330652fc6b"),
            );
            if !self.draft.gateway_same_account {
                field(ui, crate::i18n::text("msg.afdf5641a00f677b"), false, |ui| {
                    crate::ui_widgets::text_edit_enabled(
                        ui,
                        gw_enabled,
                        egui::TextEdit::singleline(&mut self.draft.gateway_domain)
                            .desired_width(f32::INFINITY),
                    );
                });
                let gateway_login_label = if self.draft.uses_gateway_smartcard() {
                    "msg.791f4dfcaccfbe15"
                } else {
                    "msg.2a5c42af7c00743b"
                };
                field(ui, crate::i18n::text(gateway_login_label), false, |ui| {
                    crate::ui_widgets::text_edit_enabled(
                        ui,
                        gw_enabled,
                        egui::TextEdit::singleline(&mut self.draft.gateway_username)
                            .desired_width(f32::INFINITY),
                    );
                });
                if let Some(fingerprint) = &mut self.draft.gateway_smartcard_fingerprint {
                    field(ui, crate::i18n::text("msg.499a0d0d9d763a99"), false, |ui| {
                        crate::ui_widgets::text_edit_enabled(
                            ui,
                            gw_enabled,
                            egui::TextEdit::singleline(fingerprint).desired_width(f32::INFINITY),
                        );
                    });
                } else {
                    field(ui, crate::i18n::text("msg.9c2fe1d8b6ec618d"), false, |ui| {
                        if crate::ui_widgets::secret_text_edit_enabled(
                            ui,
                            gw_enabled,
                            Self::draft_gateway_password_id(),
                            None,
                            &mut self.credentials.gateway_password,
                        )
                        .changed()
                        {
                            self.credential_save
                                .field_changed(vault::CredentialField::Gateway);
                        }
                    });
                }
            }
        });
    }

    fn connection_actions(&mut self, ui: &mut egui::Ui, vault: &mut vault::Manager) {
        use crate::{i18n::text, ui_widgets};
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum Mode {
            Standard,
            #[cfg(windows)]
            Camera,
            #[cfg(windows)]
            SecurityKey,
            Usb,
            Location,
        }

        fn menu_action(ui: &mut egui::Ui, label: &str, enabled: bool) -> egui::Response {
            let response = crate::ui_widgets::button_enabled(ui, enabled, label);
            if response.clicked() {
                ui.memory_mut(|memory| memory.close_popup());
            }
            response
        }

        #[cfg(any(windows, target_os = "linux"))]
        let folders_ready = self.folder_preview.can_connect();
        #[cfg(not(any(windows, target_os = "linux")))]
        let folders_ready = true;
        let validation_error = self.draft.validate().err().map(|error| format!("{error:#}"));
        let can_edit_profile =
            self.nla_disable_confirmation.is_none() && validation_error.is_none();
        let password_enabled = self.draft.vmconnect.is_none();
        let can_save_passwords = password_enabled && self.credential_save.can_save(&self.credentials);
        let profile_dirty = self.profiles.get(self.profile).is_none_or(|saved| saved != &self.draft);
        let can_save_profile = can_edit_profile
            && !self.draft.name.trim().is_empty()
            && (profile_dirty || can_save_passwords);
        let connect_ready = can_edit_profile && folders_ready && self.clients.len() < TAB_LIMIT;
        let file_idle = self.rdp_file_picker.is_none()
            && self.rdp_file_job.is_none()
            && self.nla_disable_confirmation.is_none();
        let mut connect = None;
        let mut save_passwords = false;

        if let Some(reason) = validation_error.as_deref().filter(|_| {
            !self.draft.host.trim().is_empty() || self.draft != Profile::default()
        }) {
            ui.colored_label(ui.visuals().warn_fg_color, reason);
        }
        let connect_disabled_reason = validation_error.clone().or_else(|| {
            (self.clients.len() >= TAB_LIMIT).then(|| ManagerError::TabLimit.display())
        });
        let save_disabled_reason = validation_error.clone().or_else(|| {
            self.draft
                .name
                .trim()
                .is_empty()
                .then(|| text("msg.be6e502c9ef15a0d").to_owned())
        });

        ui_widgets::right_actions(ui, |ui| {
            let mut connect_button =
                ui_widgets::primary_enabled(ui, text("msg.36b4c0b07f08c596"), connect_ready);
            if let Some(reason) = connect_disabled_reason.as_deref() {
                connect_button = connect_button.on_disabled_hover_text(reason);
            }
            if connect_button.clicked() {
                connect = Some(Mode::Standard);
            }
            let more = ui.button(text("msg.2071fb9905043171"));
            let popup = more.id.with("rdp-connection-actions");
            if more.clicked() {
                ui.memory_mut(|memory| memory.toggle_popup(popup));
            }
            let options = |ui: &mut egui::Ui| {
                let device_ready = connect_ready && password_enabled;
                #[cfg(windows)]
                {
                    if menu_action(
                        ui, text("msg.37b24754390ce571"),
                        device_ready && self.camera_picker.selected().is_some(),
                    ).clicked() {
                        connect = Some(Mode::Camera);
                    }
                    if menu_action(ui, text("msg.292b6c5c0dccccd0"), device_ready)
                        .on_hover_text(text("msg.213cd12fc9c5ac3d")).clicked()
                    {
                        connect = Some(Mode::SecurityKey);
                    }
                }
                if menu_action(ui, text("msg.9fd02b154da7883d"),
                    device_ready && self.draft.remote_app.is_none())
                    .on_hover_text(text("msg.bfc7f945e8830b56")).clicked()
                {
                    connect = Some(Mode::Usb);
                }
                if menu_action(ui, text("msg.2f01548d8310cf88"),
                    connect_ready && self.draft.manual_location_available()
                        && (!self.draft.requires_password() || !self.credentials.password.is_empty()),
                ).on_hover_text(text("msg.01e71440e90db07a")).clicked() {
                    connect = Some(Mode::Location);
                }

                ui.separator();
                if menu_action(ui, text("msg.77da41a0f2a97845"), true).clicked() {
                    self.cloud_launch.open(ui.ctx());
                }
                if menu_action(ui, text("msg.1fa1e3aa0f94bb5a"), true).clicked() {
                    self.clean_path_dialog.open(ui.ctx());
                }
                if menu_action(ui, text("msg.eda567f3ec45bd45"), true).clicked() {
                    self.entra_dialog.open(ui.ctx());
                }
                #[cfg(windows)]
                if menu_action(ui, text("msg.6a7977d7177d9d8e"), true).clicked() {
                    self.restricted_admin_dialog.open(ui.ctx());
                }

                ui.separator();
                let tunnel_export = self.draft.ssh_forward_port.is_some();
                let vm_export = self.draft.vmconnect.is_some();
                let gateway_card_export = self.draft.uses_gateway_smartcard();
                let mut export = menu_action(
                    ui, text("msg.6ac25653822d8774"),
                    file_idle && !tunnel_export && !vm_export && !gateway_card_export
                        && !self.draft.host.is_empty(),
                );
                if tunnel_export {
                    export = export.on_disabled_hover_text(text("msg.aaea9bbe1ce02448"));
                } else if vm_export {
                    export = export.on_disabled_hover_text(text("msg.8514a9e6e226c136"));
                } else if gateway_card_export {
                    export = export.on_disabled_hover_text(text("msg.c47a159cc823ec9f"));
                } else if self.draft.has_clipboard_restrictions() {
                    export = export.on_hover_text(text("msg.c29f67eb1dd30751"));
                }
                if export.clicked() {
                    self.rdp_file_request = Some((ui.ctx().viewport_id(), true));
                }
                let load_label = if vault.available() {
                    text("msg.da95dcac361b1e37")
                } else {
                    text("msg.aaa9d0a5d2e177ee")
                };
                if menu_action(ui, load_label, password_enabled).clicked() {
                    self.credentials.zeroize();
                    self.vault_credentials = false;
                    self.clear_secret_editors = true;
                    self.flush_secret_editor_clear(ui.ctx());
                    self.credential_save.changed();
                    if !vault.is_unlocked() {
                        self.remember_vault_owner(ui.ctx(), ui.ctx().viewport_id(), vault.cancellation_epoch());
                    }
                    vault.request_key(self.draft.credential_key());
                }
                save_passwords = menu_action(ui, text("msg.529c389d33d2febf"), can_save_passwords).clicked();
            };
            egui::popup_above_or_below_widget(
                ui,
                popup,
                &more,
                egui::AboveOrBelow::Above,
                egui::PopupCloseBehavior::CloseOnClickOutside,
                |ui| {
                    let screen = ui.ctx().screen_rect();
                    ui.set_width((screen.width() - 20.).clamp(1., 270.));
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                    egui::ScrollArea::vertical()
                        .max_height((screen.height() - 24.).max(1.))
                        .show(ui, options);
                },
            );
            if ui_widgets::profile_save_button_with_hover(
                ui,
                self.profiles.get(self.profile).is_some(),
                text("msg.b4d30cae52894cf0"),
                can_save_profile,
                save_disabled_reason.as_deref(),
            ) {
                let save_result = if profile_dirty {
                    self.save_named_profile_with_previous()
                } else {
                    Ok(None)
                };
                match save_result {
                    Err(error) => self.set_error_detail(error),
                    Ok(previous) => {
                        if let Some(old_profile) = previous {
                            let old_key = old_profile.credential_key();
                            let new_key = self.draft.credential_key();
                            if old_key != new_key && !can_save_passwords {
                                let clone_source = self
                                    .profiles
                                    .iter()
                                    .enumerate()
                                    .any(|(i, p)| i != self.profile && p.credential_key() == old_key);
                                vault.offer_key_migration(
                                    old_key,
                                    new_key,
                                    format!(
                                        "RDP · {} · {}@{}",
                                        self.draft.name, self.draft.username, self.draft.host
                                    ),
                                    clone_source,
                                );
                            }
                        }
                        if can_save_passwords {
                            save_passwords = true;
                        }
                    }
                }
            }
            if ui_widgets::button_enabled(ui, file_idle, text("msg.3a203deb203f208c")).clicked() {
                self.rdp_file_request = Some((ui.ctx().viewport_id(), false));
            }
        });

        if save_passwords && can_save_passwords {
            if !vault.is_unlocked() {
                self.remember_vault_owner(ui.ctx(), ui.ctx().viewport_id(), vault.cancellation_epoch());
            }
            self.request_credential_save(vault);
        }

        self.cloud_launch.show(ui.ctx());
        if let Some(approved) = self.clean_path_dialog.show(ui.ctx()) {
            self.start_clean_path(approved);
        }
        if let Some(authorized) = self.entra_dialog.show(ui.ctx()) {
            self.start_entra(authorized);
        }
        #[cfg(windows)]
        if let Some(request) = self.restricted_admin_dialog.show(ui.ctx()) {
            self.start_restricted_admin(request);
        }

        if let Some(mode) = connect {
            let saved_ok = if profile_dirty && !self.draft.name.trim().is_empty() {
                self.save_named_profile_with_previous()
            } else {
                Ok(None)
            };
            match saved_ok {
                Err(error) => {
                    self.set_error_detail(error);
                }
                Ok(previous) => {
                    if let Some(old_profile) = previous {
                        let old_key = old_profile.credential_key();
                        let new_key = self.draft.credential_key();
                        if old_key != new_key && self.credentials.is_empty() {
                            let clone_source = self
                                .profiles
                                .iter()
                                .enumerate()
                                .any(|(i, p)| i != self.profile && p.credential_key() == old_key);
                            vault.offer_key_migration(
                                old_key,
                                new_key,
                                format!(
                                    "RDP · {} · {}@{}",
                                    self.draft.name, self.draft.username, self.draft.host
                                ),
                                clone_source,
                            );
                        }
                    }
                    if mode == Mode::Standard
                        && self.draft.uses_vault_password()
                        && self.credentials.password.is_empty()
                        && self.credentials.gateway_password.is_empty()
                        && (vault.has_key(&self.draft.credential_key())
                            || (!vault.is_unlocked() && vault.may_have_vault()))
                    {
                        if !vault.is_unlocked() {
                            self.remember_vault_owner(
                                ui.ctx(),
                                ui.ctx().viewport_id(),
                                vault.cancellation_epoch(),
                            );
                        }
                        self.connect_saved(vault);
                    } else {
                #[cfg(windows)]
                {
                    let camera = if mode == Mode::Camera {
                        self.camera_picker.take_grant(self.draft.credential_key())
                    } else {
                        None
                    };
                    self.camera_picker = Default::default();
                    self.start_draft_with_devices(
                        camera, mode == Mode::SecurityKey, mode == Mode::Usb,
                        webauthn_parent_window(ui.ctx()), mode == Mode::Location,
                    );
                }
                        #[cfg(not(windows))]
                        self.start_draft_with_devices(mode == Mode::Usb, mode == Mode::Location);
                    }
                }
            }
        }
    }

    fn start_draft(&mut self) {
        self.start_draft_with_devices(
            #[cfg(windows)]
            None,
            #[cfg(windows)]
            false,
            false,
            #[cfg(windows)]
            None,
            false,
        );
    }

    fn start_entra(&mut self, authorized: crate::rdp_entra_dialog::AuthorizedRdp) {
        if self.clients.len() >= TAB_LIMIT {
            let kind = ManagerError::TabLimit;
            self.error = kind.display();
            self.own_error = Some((self.error.clone(), kind));
            return;
        }
        let profile = Profile {
            host: authorized.host,
            port: authorized.port,
            name: crate::i18n::text("msg.7c8735900d8271c9").into(),
            ..Profile::default()
        };
        let start = crate::rdp_transport::guard_engine(|| {
            Connection::start_entra(authorized.session, authorized.generation)
        }).map_err(anyhow::Error::from).and_then(|result| result);
        self.attach_one_shot(profile, OneShotLogin::Entra, start);
    }

    fn start_clean_path(&mut self, approved: crate::rdp_clean_path::ApprovedRdCleanPath) {
        if self.clients.len() >= TAB_LIMIT {
            let kind = ManagerError::TabLimit;
            self.error = kind.display();
            self.own_error = Some((self.error.clone(), kind));
            return;
        }
        let target = approved.policy.target();
        let profile = Profile {
            host: target.name().into(),
            port: target.port(),
            name: crate::i18n::text(crate::rdp_clean_path::TITLE).into(),
            ..Profile::default()
        };
        let start = crate::rdp_transport::guard_engine(|| Connection::start_clean_path(approved))
            .map_err(anyhow::Error::from)
            .and_then(|result| result);
        self.attach_one_shot(profile, OneShotLogin::RdCleanPath, start);
    }

    fn attach_one_shot(&mut self, mut profile: Profile, login: OneShotLogin, start: Result<Connection>) {
        profile.clipboard = false;
        profile.reconnect_attempts = 0;
        match start {
            Ok(connection) => {
                let mut client = Client::detached(self.next_id, &profile);
                client.one_shot_login = Some(login);
                client.attach_connection(connection);
                if let Some(previous) = self.clients.get_mut(self.selected) {
                    previous.release();
                }
                self.closing_desktop_window = false;
                self.cancel_desktop_close = true;
                let id = client.id;
                self.clients.push(client);
                self.selected = self.clients.len() - 1;
                self.newly_opened_client = Some(id);
                self.next_id += 1;
                self.settings_visible = false;
            }
            Err(error) => self.set_error_detail(error),
        }
    }

    #[cfg(windows)]
    fn start_restricted_admin(
        &mut self,
        request: crate::rdp_restricted_admin::RestrictedAdminConnection,
    ) {
        if self.clients.len() >= TAB_LIMIT {
            let kind = ManagerError::TabLimit;
            self.error = kind.display();
            self.own_error = Some((self.error.clone(), kind));
            return;
        }
        let (host, port, config) = request.into_parts();
        let profile = Profile {
            host,
            port,
            name: crate::i18n::text(crate::rdp_restricted_admin::TITLE).into(),
            ..Profile::default()
        };
        let start = crate::rdp_transport::guard_engine(|| {
            Connection::start_restricted_admin(config)
        }).map_err(anyhow::Error::from).and_then(|result| result);
        self.attach_one_shot(profile, OneShotLogin::RestrictedAdmin, start);
    }

    fn start_draft_with_devices(
        &mut self,
        #[cfg(windows)] camera: Option<crate::rdp_camera::CameraGrant>,
        #[cfg(windows)] webauthn: bool,
        usb: bool,
        #[cfg(windows)] webauthn_parent_hwnd: Option<isize>,
        location_requested: bool,
    ) {
        self.nla_disable_confirmation = None;
        let was_saved_launch = self.connect_saved_requested;
        let trace = std::mem::take(&mut self.trace_saved_requested) && self.connect_saved_requested;
        self.connect_saved_requested = false;
        self.saved_proxy_wait = None;
        if self.clients.len() >= TAB_LIMIT {
            let kind = ManagerError::TabLimit;
            self.error = kind.display();
            self.own_error = Some((self.error.clone(), kind));
            self.launch_error = Some(self.error.clone());
            if was_saved_launch || !self.settings_visible {
                self.visible = true;
                self.settings_visible = true;
            }
        } else {
            let credentials = std::mem::take(&mut self.credentials);
            let vault_credentials = std::mem::take(&mut self.vault_credentials);
            let mut client = Client::detached(self.next_id, &self.draft);
            client.trace = trace;
            #[cfg(windows)]
            {
                client.camera_grant = camera;
                client.webauthn_grant = webauthn;
                client.webauthn_parent_hwnd = webauthn_parent_hwnd;
            }
            client.usb_grant = usb;
            if location_requested && self.draft.manual_location_available() {
                client.location.authorize();
            }
            client.credentials = credentials;
            client.vault_credentials = vault_credentials;
            let launch = if self.draft.needs_credentials_prompt(&client.credentials) {
                client.credentials_modal_open = true;
                self.draft.validate()
            } else {
                client.connect()
            };
            match launch {
                Ok(()) => {
                    self.credential_save.changed();
                    if let Some(previous) = self.clients.get_mut(self.selected) {
                        previous.release();
                    }
                    self.closing_desktop_window = false;
                    self.cancel_desktop_close = true;
                    let id = client.id;
                    self.clients.push(client);
                    self.selected = self.clients.len() - 1;
                    self.newly_opened_client = Some(id);
                    self.next_id += 1;
                    self.settings_visible = false;
                    self.reset_settings_form_state();
                    self.error.clear();
                    self.own_error = None;
                    self.launch_error = None;
                    self.persist();
                }
                Err(error) => {
                    self.credentials = std::mem::take(&mut client.credentials);
                    self.vault_credentials = client.vault_credentials;
                    self.set_error_detail(error);
                    self.launch_error = Some(self.error.clone());
                    if was_saved_launch || !self.settings_visible {
                        self.visible = true;
                        self.settings_visible = true;
                    }
                }
            }
        }
    }

    fn show_connection_error(&self, ui: &mut egui::Ui) {
        let shown_error = self
            .own_error
            .as_ref()
            .filter(|(original, _)| original == &self.error)
            .map(|(_, kind)| kind.display())
            .unwrap_or_else(|| self.error.clone());
        crate::ui_widgets::error_notification(
            ui,
            &crate::connection_errors::describe("RDP", &shown_error),
        );
    }

    pub(crate) fn tab_entries(&self) -> Vec<(u64, String, bool)> {
        self.clients
            .iter()
            .map(|client| {
                (
                    client.id,
                    client.tab_label(),
                    !client.connected && client.connection.is_none(),
                )
            })
            .collect()
    }

    pub(crate) fn has_clients(&self) -> bool {
        !self.clients.is_empty()
    }

    pub(crate) fn selected_client_id(&self) -> Option<u64> {
        self.clients.get(self.selected).map(|client| client.id)
    }

    pub(crate) fn take_newly_opened_client_id(&mut self) -> Option<u64> {
        self.newly_opened_client.take()
    }

    pub(crate) fn select_client(&mut self, index: usize) {
        if index < self.clients.len() && index != self.selected {
            if let Some(client) = self.clients.get_mut(self.selected) {
                client.release();
                client.location.dismiss();
            }
            self.selected = index;
            self.persist();
        }
    }

    pub(crate) fn release_all_input(&mut self) {
        for client in &mut self.clients {
            client.release();
            client.location.dismiss();
        }
    }

    pub(crate) fn close_client_at(&mut self, index: usize) {
        if index < self.clients.len() {
            self.close_client(index);
            self.persist();
        }
    }

    pub(crate) fn disconnect_client_at(&mut self, index: usize) {
        if let Some(client) = self.clients.get_mut(index) {
            if client.connection.is_some() {
                client.request_disconnect();
            } else {
                client.release();
            }
            client.pending_reconnect = false;
            client.reconnect_vault_waiting = false;
            client.reconnect_vault_key.clear();
        }
    }

    pub(crate) fn reconnect_client_at(&mut self, index: usize, vault: &mut vault::Manager) {
        let Some(client) = self.clients.get_mut(index) else {
            return;
        };
        if client.connection.is_some() || client.one_shot_login.is_some() {
            return;
        }
        if client.profile.needs_credentials_prompt(&client.credentials) {
            if client.profile.uses_vault_password() {
                let key = client.profile.credential_key();
                if vault.has_key(&key) || (!vault.is_unlocked() && vault.may_have_vault()) {
                    client.reconnect_vault_epoch = vault.cancellation_epoch();
                    client.reconnect_vault_key = key.clone();
                    client.reconnect_vault_waiting = vault.request_key(key);
                    client.pending_reconnect = client.reconnect_vault_waiting;
                    if !client.reconnect_vault_waiting {
                        client.reconnect_vault_key.clear();
                        client.credentials_modal_open = true;
                    }
                } else {
                    client.credentials_modal_open = true;
                }
            } else {
                client.credentials_modal_open = true;
            }
        } else if let Err(error) = client.connect() {
            client.set_error_detail(error);
        }
    }

    pub(crate) fn show_active_tab(
        &mut self,
        ui: &mut egui::Ui,
        mut hotkeys: impl FnMut(&egui::Context, u64),
    ) {
        egui_winit::set_rdp_keyboard_capture(ui.ctx(), None);
        egui_winit::set_remote_clipboard_capture(ui.ctx(), false);
        if !self.view_only
            && ui.input(|input| input.focused)
            && !crate::ui_dialogs::modal_blocks_viewport(ui.ctx(), ui.ctx().viewport_id())
        {
            if let Some(client) = self.clients.get(self.selected).filter(|client| client.connected) {
                hotkeys(ui.ctx(), client.id);
            }
        }
        let mut view_changed = false;
        ui.horizontal_wrapped(|ui| {
            if crate::ui_widgets::icon_button(
                ui,
                crate::ui_widgets::Icon::Settings,
                crate::i18n::text("msg.4bc581e8d7c99bc8"),
                false,
                true,
            )
            .clicked()
            {
                self.open_connection_form(ui.ctx());
            }
            let fit = ui.checkbox(&mut self.fit, crate::i18n::text("msg.078683788cb3eafb"));
            view_changed |= fit.changed();
            view_changed |= ui
                .checkbox(
                    &mut self.auto_resize,
                    crate::i18n::text("msg.96840cfc2ccf6328"),
                )
                .changed();
            if ui
                .checkbox(
                    &mut self.view_only,
                    crate::i18n::text("msg.65329f77aad11ffc"),
                )
                .changed()
            {
                view_changed = true;
                if self.view_only {
                    for client in &mut self.clients {
                        client.release();
                    }
                }
            }
        });
        if view_changed {
            self.persist();
        }
        if let Some(client) = self.clients.get_mut(self.selected) {
            client.show(
                ui,
                self.fit,
                self.view_only,
                self.auto_resize,
                &mut self.desktop_view,
            );
            if self.desktop_view.mode != DesktopMode::Windowed {
                self.fullscreen_tab = Some(client.id);
            }
        }
        self.show_connection_error(ui);
    }

    pub(crate) fn show_fullscreen_tab(
        &mut self,
        ctx: &egui::Context,
        active: Option<u64>,
        mut hotkeys: impl FnMut(&egui::Context, u64),
    ) -> bool {
        let Some(id) = self.fullscreen_tab else {
            return false;
        };
        let client = self.clients.get_mut(self.selected).filter(|client| {
            active == Some(id)
                && client.id == id
                && client.connected
                && client.surface.ready()
                && client.certificate.is_none()
        });
        let Some(client) = client else {
            self.fullscreen_tab = None;
            self.desktop_view.set_mode(ctx, DesktopMode::Windowed);
            return false;
        };
        egui_winit::set_rdp_keyboard_capture(ctx, None);
        egui_winit::set_remote_clipboard_capture(ctx, false);
        if !self.view_only
            && ctx.input(|input| input.focused)
            && !crate::ui_dialogs::modal_blocks_viewport(ctx, ctx.viewport_id())
        {
            hotkeys(ctx, id);
        }
        let close = egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(egui::Color32::BLACK))
            .show(ctx, |ui| {
                client.fullscreen_desktop(ui, &mut self.desktop_view, self.view_only, self.auto_resize)
            })
            .inner;
        if close {
            egui_winit::set_rdp_keyboard_capture(ctx, None);
            egui_winit::set_remote_clipboard_capture(ctx, false);
            self.desktop_view.set_mode(ctx, DesktopMode::Windowed);
            self.close_client_at(self.selected);
        }
        if self.desktop_view.mode == DesktopMode::Windowed {
            self.fullscreen_tab = None;
            ctx.request_repaint();
        }
        true
    }

    fn maybe_request_draft_credentials(&mut self, vault: &mut vault::Manager, form_visible: bool) {
        if !form_visible || !vault.available() {
            self.auto_requested_key = None;
            return;
        }
        if self.connect_saved_requested
            || !self.draft.uses_vault_password()
            || !self.credentials.password.is_empty()
            || !self.credentials.gateway_password.is_empty()
        {
            return;
        }
        let key = self.draft.credential_key();
        if self.auto_requested_key.as_deref() == Some(key.as_str()) {
            return;
        }
        if vault.has_key(&key) {
            self.auto_requested_key = Some(key.clone());
            vault.request_key(key);
        }
    }

    fn show_workspace_recovery(&mut self, ui: &mut egui::Ui) {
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
    }

    fn reset_settings_form_state(&mut self) {
        self.credentials.zeroize();
        self.vault_credentials = false;
        self.clear_secret_editors = true;
        self.credential_save.changed();
        self.auto_requested_key = None;
        self.cloud_launch.dismiss();
        self.clean_path_dialog.close();
        self.entra_dialog.close();
        #[cfg(any(windows, target_os = "linux"))]
        {
            self.local_monitors = None;
        }
        #[cfg(target_os = "linux")]
        {
            self.local_monitors_job = None;
        }
        self.saved_proxy_wait = None;
        #[cfg(windows)]
        {
            self.restricted_admin_dialog.close();
            self.camera_picker = Default::default();
        }
        self.nla_disable_confirmation = None;
        self.rdp_file_request = None;
        self.rdp_file_picker = None;
        self.rdp_file_job = None;
        self.folder_picker = None;
        self.folder_picker_request = None;
        #[cfg(any(windows, target_os = "linux"))]
        self.folder_preview.clear();
    }

    fn process_saved_launch_and_reconnects(
        &mut self,
        ctx: &egui::Context,
        vault: &mut vault::Manager,
    ) {
        self.flush_secret_editor_clear(ctx);
        if self.connect_saved_requested {
            if self.saved_epoch != vault.cancellation_epoch()
                || self.connect_saved_key != self.draft.credential_key()
            {
                self.connect_saved_requested = false;
                self.trace_saved_requested = false;
                self.saved_waiting = false;
                self.saved_proxy_wait = None;
                self.vault_owner = None;
                if !self.settings_visible {
                    self.reset_settings_form_state();
                    self.flush_secret_editor_clear(ctx);
                }
            } else if self.saved_waiting
                && vault.available()
                && !vault.has_key(&self.connect_saved_key)
            {
                self.saved_waiting = false;
            }
        }
        if self.connect_saved_requested && !self.saved_waiting {
            if !self.draft.uses_global_proxy() || crate::network_proxy::credentials_ready() {
                self.saved_proxy_wait = None;
                self.start_draft();
            } else if !vault.is_unlocked() && vault.may_have_vault() {
                self.saved_proxy_wait = None;
                if vault.is_status_loaded() {
                    vault.visible = true;
                }
                ctx.request_repaint_after(Duration::from_millis(100));
            } else {
                let mut waiting_proxy = false;
                if vault.is_unlocked() && crate::network_proxy::connection_vault_load_pending(vault) {
                    let key = crate::network_proxy::connection_vault_key().unwrap_or_default();
                    let (waited_key, started, requested) = self
                        .saved_proxy_wait
                        .get_or_insert_with(|| (key.clone(), Instant::now(), false));
                    if *waited_key != key {
                        *waited_key = key.clone();
                        *started = Instant::now();
                        *requested = false;
                    }
                    if !*requested && !key.is_empty() && vault.available() {
                        *requested = vault.request_key(key);
                    }
                    if started.elapsed() < Duration::from_secs(5) {
                        waiting_proxy = true;
                        ctx.request_repaint_after(Duration::from_millis(50));
                    }
                }
                if !waiting_proxy {
                    self.connect_saved_requested = false;
                    self.trace_saved_requested = false;
                    self.saved_waiting = false;
                    self.saved_proxy_wait = None;
                    self.vault_owner = None;
                    self.set_error_detail(
                        crate::rdp_transport::RdpText("msg.7f059ac080457cf7").into(),
                    );
                    self.launch_error = Some(self.error.clone());
                    self.visible = true;
                    self.settings_visible = true;
                }
            }
        }
        let mut remember_owner = false;
        for client in &mut self.clients {
            if !client.pending_reconnect {
                continue;
            }
            if client.connection.is_some() || client.one_shot_login.is_some() {
                client.pending_reconnect = false;
                client.reconnect_vault_waiting = false;
                client.reconnect_vault_key.clear();
                continue;
            }
            if client.reconnect_vault_waiting {
                if client.reconnect_vault_epoch != vault.cancellation_epoch()
                    || (vault.available() && !vault.has_key(&client.reconnect_vault_key))
                {
                    client.pending_reconnect = false;
                    client.reconnect_vault_waiting = false;
                    client.reconnect_vault_key.clear();
                    client.credentials_modal_open = true;
                }
            } else if client.reconnect_vault_key.is_empty() {
                if client.profile.needs_credentials_prompt(&client.credentials)
                    && client.profile.uses_vault_password()
                {
                    let key = client.profile.credential_key();
                    if vault.has_key(&key) || (!vault.is_unlocked() && vault.may_have_vault()) {
                        client.reconnect_vault_epoch = vault.cancellation_epoch();
                        client.reconnect_vault_key = key.clone();
                        client.reconnect_vault_waiting = vault.request_key(key);
                        if !vault.is_unlocked() {
                            remember_owner = true;
                        }
                        if !client.reconnect_vault_waiting {
                            client.pending_reconnect = false;
                            client.reconnect_vault_key.clear();
                            client.credentials_modal_open = true;
                        }
                    } else {
                        client.pending_reconnect = false;
                        client.credentials_modal_open = true;
                    }
                } else {
                    client.pending_reconnect = false;
                    if client.profile.needs_credentials_prompt(&client.credentials) {
                        client.credentials_modal_open = true;
                    } else {
                        #[cfg(windows)]
                        {
                            client.webauthn_parent_hwnd = webauthn_parent_window(ctx);
                        }
                        if let Err(error) = client.connect() {
                            client.set_error_detail(error);
                        }
                    }
                }
            } else {
                client.pending_reconnect = false;
                client.reconnect_vault_key.clear();
                if client.profile.needs_credentials_prompt(&client.credentials) {
                    client.credentials_modal_open = true;
                } else {
                    #[cfg(windows)]
                    {
                        client.webauthn_parent_hwnd = webauthn_parent_window(ctx);
                    }
                    if let Err(error) = client.connect() {
                        client.set_error_detail(error);
                    }
                }
            }
        }
        if remember_owner && !vault.is_unlocked() {
            self.remember_vault_owner(ctx, ctx.viewport_id(), vault.cancellation_epoch());
        }
    }

    pub(crate) fn show_modals_and_background(
        &mut self,
        ctx: &egui::Context,
        vault: &mut vault::Manager,
        record: bool,
        mut broker: Option<&mut crate::file_picker_broker::Broker>,
        mut hotkeys: impl FnMut(&egui::Context, u64),
    ) {
        if self.credential_save.accepted() {
            self.vault_credentials = true;
        }
        self.poll_rdp_file(ctx);
        for (index, client) in self.clients.iter_mut().enumerate() {
            if index != self.selected || self.view_only {
                client.location.dismiss();
            }
            client.recording = record;
            if record {
                client.release_relative_capture();
            }
            client.show_remote_windows(ctx, self.view_only, &mut hotkeys);
        }
        if let Some((ticket, owner, target, profile, key, shared, folders)) = &self.folder_picker {
            let current_folders: Vec<_> = self
                .draft
                .extra_folders
                .iter()
                .map(|f| (f.path.clone(), f.read_only))
                .collect();
            let valid = crate::ui_dialogs::owner_identity_live(ctx, *owner)
                && *profile == self.profile
                && *key == self.draft.credential_key()
                && *shared == self.draft.shared_folder
                && *folders == current_folders;
            if !valid {
                self.folder_picker = None;
            } else if let Some(reply) = ticket.try_take() {
                match reply {
                    crate::file_picker_broker::Reply::Selected(selection) => {
                        if let Some(path) = selection.paths.into_iter().next() {
                            if let Some(index) = *target {
                                if let Some(folder) = self.draft.extra_folders.get_mut(index) {
                                    folder.path = path.to_string_lossy().into_owned();
                                }
                            } else {
                                self.draft.shared_folder = path.to_string_lossy().into_owned();
                            }
                        }
                    }
                    crate::file_picker_broker::Reply::Failed(error) => {
                        self.error = crate::i18n::phrase(
                            "msg.c6b9df78c0d73c03",
                            &[("error", error.to_string())],
                        )
                    }
                    crate::file_picker_broker::Reply::Cancelled => {}
                }
                self.folder_picker = None;
            }
        }
        self.maybe_request_draft_credentials(
            vault,
            self.settings_visible && self.visible && !self.workspace_snapshot.is_blocked(),
        );
        self.update_vault_owner(ctx, vault);
        self.process_saved_launch_and_reconnects(ctx, vault);
        let mut modal_vault_key = None;
        if let Some(client) = self.clients.get_mut(self.selected) {
            if client.show_credentials_modal(ctx) {
                modal_vault_key = Some(client.profile.credential_key());
            }
        }
        if let Some(key) = modal_vault_key {
            if !vault.is_unlocked() {
                self.remember_vault_owner(ctx, ctx.viewport_id(), vault.cancellation_epoch());
            }
            vault.request_key(key);
        }
        if self.settings_visible {
            let mut settings_open = true;
            if self.workspace_snapshot.is_blocked() {
                crate::ui_dialogs::Window::new(Self::WINDOW_TITLE)
                    .id(egui::Id::new(Self::RECOVERY_WINDOW_ID))
                    .owner_modal(true)
                    .default_size([520., 220.])
                    .open(&mut settings_open)
                    .show(ctx, |ui| self.show_workspace_recovery(ui));
            } else {
                crate::ui_dialogs::Window::new(Self::WINDOW_TITLE)
                    .id(egui::Id::new(Self::SETTINGS_WINDOW_ID))
                    .owner_modal(true)
                    .body_scroll(false)
                    .default_size([1050., 710.])
                    .open(&mut settings_open)
                    .show(ctx, |ui| self.connection_setup(ui, vault));
            }
            self.settings_visible &= settings_open;
            if !self.settings_visible && !self.connect_saved_requested {
                self.reset_settings_form_state();
                self.flush_secret_editor_clear(ctx);
            }
        }
        if self.settings_visible && !self.workspace_snapshot.is_blocked() {
            if let Some((viewport, export)) = self.rdp_file_request.take() {
                if let (Some(owner), Some(broker)) = (
                    crate::ui_dialogs::owner_identity(ctx, viewport),
                    broker.as_deref_mut(),
                ) {
                    broker.activate_owner(owner);
                    let request = crate::file_picker::Request {
                        id: egui::Id::new("rdp-profile-file-picker"),
                        owner: viewport,
                        title: None,
                        mode: if export {
                            crate::file_picker::Mode::SaveFile
                        } else {
                            crate::file_picker::Mode::OpenFile
                        },
                        directory: directories::BaseDirs::new()
                            .map(|dirs| dirs.home_dir().to_owned())
                            .unwrap_or_default(),
                        suggested_name: if export {
                            "QUASAR.rdp".into()
                        } else {
                            Default::default()
                        },
                        filters: vec![crate::file_picker::Filter {
                            label: "msg.80a6c59919f264a0",
                            extensions: vec!["rdp".into()],
                        }],
                    };
                    match broker.client().submit(request, owner) {
                        Ok(ticket) => {
                            self.rdp_file_picker =
                                Some((ticket, owner, export.then(|| self.draft.clone())))
                        }
                        Err(_) => self.error = crate::i18n::text("msg.cc993a7d4be5ccd4").into(),
                    }
                }
            }
        }
        self.clean_path_dialog.drive_picker(ctx, broker.as_deref_mut());
        if let Some((viewport, target)) = self
            .folder_picker_request
            .take()
            .filter(|_| self.settings_visible && !self.workspace_snapshot.is_blocked())
        {
            if let (Some(owner), Some(broker)) =
                (crate::ui_dialogs::owner_identity(ctx, viewport), broker)
            {
                broker.activate_owner(owner);
                let current = target
                    .and_then(|i| self.draft.extra_folders.get(i).map(|f| f.path.as_str()))
                    .unwrap_or(&self.draft.shared_folder);
                let directory = if std::path::Path::new(current).is_absolute() {
                    current.into()
                } else {
                    directories::BaseDirs::new()
                        .map(|dirs| dirs.home_dir().to_path_buf())
                        .unwrap_or_default()
                };
                let request = crate::file_picker::Request {
                    id: egui::Id::new("rdp-folder-picker"),
                    owner: viewport,
                    title: None,
                    mode: crate::file_picker::Mode::Folder,
                    directory,
                    suggested_name: Default::default(),
                    filters: Vec::new(),
                };
                match broker.client().submit(request, owner) {
                    Ok(ticket) => {
                        self.folder_picker = Some((
                            ticket,
                            owner,
                            target,
                            self.profile,
                            self.draft.credential_key(),
                            self.draft.shared_folder.clone(),
                            self.draft
                                .extra_folders
                                .iter()
                                .map(|f| (f.path.clone(), f.read_only))
                                .collect(),
                        ))
                    }
                    Err(_) => self.error = crate::i18n::text("msg.cc993a7d4be5ccd4").into(),
                }
            } else {
                self.error = crate::i18n::text("msg.cc993a7d4be5ccd4").into();
            }
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, vault: &mut vault::Manager, record: bool) {
        self.show_with_broker(ctx, vault, record, None);
    }

    pub fn show_with_broker(
        &mut self,
        ctx: &egui::Context,
        vault: &mut vault::Manager,
        record: bool,
        broker: Option<&mut crate::file_picker_broker::Broker>,
    ) {
        self.show_with_broker_and_hotkeys(ctx, vault, record, broker, |_, _| {});
    }

    pub(crate) fn show_with_broker_and_hotkeys(
        &mut self,
        ctx: &egui::Context,
        vault: &mut vault::Manager,
        record: bool,
        mut broker: Option<&mut crate::file_picker_broker::Broker>,
        mut hotkeys: impl FnMut(&egui::Context, u64),
    ) {
        if self.credential_save.accepted() {
            self.vault_credentials = true;
        }
        self.poll_rdp_file(ctx);
        for (index, client) in self.clients.iter_mut().enumerate() {
            if index != self.selected || self.view_only {
                client.location.dismiss();
            }
            client.recording = record;
            if record {
                client.release_relative_capture();
            }
            client.show_remote_windows(ctx, self.view_only, &mut hotkeys);
        }
        if !self.visible {
            for client in &mut self.clients { client.location.dismiss(); }
            self.cloud_launch.dismiss();
            self.clean_path_dialog.close();
            self.entra_dialog.close();
            #[cfg(windows)]
            self.restricted_admin_dialog.close();
            #[cfg(windows)]
            { self.camera_picker = Default::default(); }
            self.nla_disable_confirmation = None;
            #[cfg(any(windows, target_os = "linux"))]
            self.folder_preview.clear();
            #[cfg(windows)]
            for client in self.clients.iter_mut().filter(|client| client.shell_capture_active || client.relative_request.is_some()) {
                client.release();
            }
            #[cfg(target_os = "linux")]
            for client in self.clients.iter_mut().filter(|client| client.relative_request.is_some()) {
                client.release();
            }
            self.folder_picker = None;
            self.folder_picker_request = None;
            self.connect_saved_requested = false;
            self.trace_saved_requested = false;
            self.saved_waiting = false;
            self.saved_proxy_wait = None;
            self.vault_owner = None;
            return;
        }
        if let Some((ticket, owner, target, profile, key, shared, folders)) = &self.folder_picker {
            let current_folders: Vec<_> = self
                .draft
                .extra_folders
                .iter()
                .map(|f| (f.path.clone(), f.read_only))
                .collect();
            let valid = crate::ui_dialogs::owner_identity_live(ctx, *owner)
                && *profile == self.profile
                && *key == self.draft.credential_key()
                && *shared == self.draft.shared_folder
                && *folders == current_folders;
            if !valid {
                self.folder_picker = None;
            } else if let Some(reply) = ticket.try_take() {
                match reply {
                    crate::file_picker_broker::Reply::Selected(selection) => {
                        if let Some(path) = selection.paths.into_iter().next() {
                            if let Some(index) = *target {
                                if let Some(folder) = self.draft.extra_folders.get_mut(index) {
                                    folder.path = path.to_string_lossy().into_owned();
                                }
                            } else {
                                self.draft.shared_folder = path.to_string_lossy().into_owned();
                            }
                        }
                    }
                    crate::file_picker_broker::Reply::Failed(error) => {
                        self.error = crate::i18n::phrase(
                            "msg.c6b9df78c0d73c03",
                            &[("error", error.to_string())],
                        )
                    }
                    crate::file_picker_broker::Reply::Cancelled => {}
                }
                self.folder_picker = None;
            }
        }
        self.maybe_request_draft_credentials(vault, self.connection_form_visible());
        self.update_vault_owner(ctx, vault);
        self.process_saved_launch_and_reconnects(ctx, vault);
        if self.settings_visible && !self.workspace_snapshot.is_blocked() {
            let mut settings_open = true;
            crate::ui_dialogs::Window::new(Self::WINDOW_TITLE)
                .id(egui::Id::new(Self::SETTINGS_WINDOW_ID))
                .default_size([1050., 710.])
                .open(&mut settings_open)
                .show(ctx, |ui| self.connection_settings(ui, vault));
            self.settings_visible &= settings_open;
            if !self.settings_visible && !self.connect_saved_requested {
                self.reset_settings_form_state();
                self.flush_secret_editor_clear(ctx);
            }
        }
        let mut open = true;
        let window = crate::ui_dialogs::Window::new(Self::WINDOW_TITLE)
            .open(&mut open)
            .restore_fullscreen_before_close()
            .close_on_escape(false)
            .resizable(true);
        let viewport = window.viewport_id();
        if std::mem::take(&mut self.cancel_desktop_close) {
            window.cancel_deferred_fullscreen_close(ctx);
        }
        let window = if self.workspace_snapshot.is_blocked() {
            window.default_size([640., 360.])
        } else {
            window.default_size([1100., 820.]).body_scroll(false)
        };
        if let Some(error) = window.pending_native_error(ctx) {
            let title = crate::i18n::text(Self::WINDOW_TITLE);
            let error = anyhow::anyhow!(crate::tr_format!(
                "msg.7b83636d908d59ed",
                title = title,
                error = error
            ));
            if let Some(client) = self.clients.get_mut(self.selected) {
                client.set_error_detail(error);
            } else {
                self.set_error_detail(error);
            }
        }
        let mut close_desktop = false;
        let mut close_fullscreen_window = false;
        window.show(ctx, |ui| {
            
            egui_winit::set_rdp_keyboard_capture(ui.ctx(), None);
            egui_winit::set_remote_clipboard_capture(ui.ctx(), false);
            if self.closing_desktop_window {
                return;
            }
            if !self.view_only && ui.input(|input| input.focused)
                && !crate::ui_dialogs::modal_blocks_viewport(ui.ctx(), ui.ctx().viewport_id())
            {
                if let Some(client) = self.clients.get(self.selected).filter(|client| client.connected) {
                    hotkeys(ui.ctx(), client.id);
                }
            }
            if self.desktop_view.mode != DesktopMode::Windowed {
                if let Some(client) = self
                    .clients
                    .get_mut(self.selected)
                    .filter(|client| client.connected && client.surface.ready())
                {
                    let screen = ui.ctx().screen_rect();
                    let mut desktop = ui.new_child(
                        egui::UiBuilder::new()
                            .id_salt("rdp-fullscreen-desktop")
                            .max_rect(screen)
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                    );
                    desktop.set_clip_rect(screen);
                    close_desktop = client.fullscreen_desktop(
                        &mut desktop,
                        &mut self.desktop_view,
                        self.view_only,
                        self.auto_resize,
                    );
                    if !close_desktop {
                        return;
                    }
                    if self.clients.len() == 1 && !ui.ctx().embed_viewports() {
                        close_fullscreen_window = true;
                        return;
                    }
                }
                self.desktop_view.set_mode(ui.ctx(), DesktopMode::Windowed);
                if close_desktop {
                    return;
                }
            }
            if self.workspace_snapshot.is_blocked() {
                self.show_workspace_recovery(ui);
                return;
            }

            if self.clients.is_empty() {
                egui::ScrollArea::vertical()
                    .id_salt("rdp-setup-scroll")
                    .show(ui, |ui| {
                        self.show_connection_error(ui);
                        self.connection_settings(ui, vault);
                    });
                return;
            }
            let mut view_changed = false;
            ui.horizontal_wrapped(|ui| {
                if crate::ui_widgets::icon_button(
                    ui,
                    crate::ui_widgets::Icon::Settings,
                    crate::i18n::text("msg.4bc581e8d7c99bc8"),
                    false,
                    true,
                )
                .clicked()
                {
                    self.open_connection_form(ui.ctx());
                }
                let fit = ui.checkbox(&mut self.fit, crate::i18n::text("msg.078683788cb3eafb"));
                
                view_changed |= fit.changed();
                view_changed |= ui
                    .checkbox(
                        &mut self.auto_resize,
                        crate::i18n::text("msg.96840cfc2ccf6328"),
                    )
                    .changed();
                if ui
                    .checkbox(
                        &mut self.view_only,
                        crate::i18n::text("msg.65329f77aad11ffc"),
                    )
                    .changed()
                {
                    view_changed = true;
                    if self.view_only {
                        for client in &mut self.clients {
                            client.release();
                        }
                    }
                }
            });
            if view_changed {
                self.persist();
            }
            let mut select = None;
            let mut close = None;
            egui::ScrollArea::horizontal()
                .id_salt("rdp-session-tabs")
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for (index, client) in self.clients.iter().enumerate() {
                            let label = client.tab_label();
                            if ui.selectable_label(index == self.selected, label).clicked() {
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
                });
            if let Some(index) = select {
                if index != self.selected {
                    if let Some(client) = self.clients.get_mut(self.selected) {
                        client.release();
                        client.location.dismiss();
                    }
                    self.selected = index;
                    self.persist();
                }
            }
            if let Some(index) = close {
                self.close_client(index);
                self.persist();
            }
            if let Some(client) = self.clients.get_mut(self.selected) {
                client.show(
                    ui,
                    self.fit,
                    self.view_only,
                    self.auto_resize,
                    &mut self.desktop_view,
                );
            }
            self.show_connection_error(ui);
        });
        if close_desktop {
            self.close_client(self.selected);
            self.persist();
            if self.clients.is_empty() {
                if close_fullscreen_window {
                    self.closing_desktop_window = true;
                    ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Close);
                    ctx.request_repaint();
                } else {
                    open = false;
                }
            }
        }
        if !open {
            self.closing_desktop_window = false;
            self.desktop_view = DesktopView::default();
            self.reset_settings_form_state();
            self.flush_secret_editor_clear(ctx);
            while !self.clients.is_empty() {
                self.close_client(self.clients.len() - 1);
            }
        }
        self.visible = open;
        if !self.visible {
            self.settings_visible = false;
            self.folder_picker = None;
            self.folder_picker_request = None;
        }
        if self.connection_form_visible() {
            if let Some((viewport, export)) = self.rdp_file_request.take() {
                if let (Some(owner), Some(broker)) = (
                    crate::ui_dialogs::owner_identity(ctx, viewport),
                    broker.as_deref_mut(),
                ) {
                    broker.activate_owner(owner);
                    let request = crate::file_picker::Request {
                        id: egui::Id::new("rdp-profile-file-picker"),
                        owner: viewport,
                        title: None,
                        mode: if export {
                            crate::file_picker::Mode::SaveFile
                        } else {
                            crate::file_picker::Mode::OpenFile
                        },
                        directory: directories::BaseDirs::new()
                            .map(|dirs| dirs.home_dir().to_owned())
                            .unwrap_or_default(),
                        suggested_name: if export {
                            "QUASAR.rdp".into()
                        } else {
                            Default::default()
                        },
                        filters: vec![crate::file_picker::Filter {
                            label: "msg.80a6c59919f264a0",
                            extensions: vec!["rdp".into()],
                        }],
                    };
                    match broker.client().submit(request, owner) {
                        Ok(ticket) => {
                            self.rdp_file_picker =
                                Some((ticket, owner, export.then(|| self.draft.clone())))
                        }
                        Err(_) => self.error = crate::i18n::text("msg.cc993a7d4be5ccd4").into(),
                    }
                }
            }
        } else {
            self.cloud_launch.dismiss();
            self.clean_path_dialog.close();
            self.entra_dialog.close();
            #[cfg(windows)]
            self.restricted_admin_dialog.close();
            self.nla_disable_confirmation = None;
            self.rdp_file_request = None;
            self.rdp_file_picker = None;
            self.rdp_file_job = None;
            #[cfg(any(windows, target_os = "linux"))]
            self.folder_preview.clear();
            #[cfg(any(windows, target_os = "linux"))]
            {
                self.local_monitors = None;
            }
            #[cfg(target_os = "linux")]
            {
                self.local_monitors_job = None;
            }
        }
        self.clean_path_dialog.drive_picker(ctx, broker.as_deref_mut());
        if let Some((viewport, target)) = self.folder_picker_request.take().filter(|_| self.visible)
        {
            if let (Some(owner), Some(broker)) =
                (crate::ui_dialogs::owner_identity(ctx, viewport), broker)
            {
                broker.activate_owner(owner);
                let current = target
                    .and_then(|i| self.draft.extra_folders.get(i).map(|f| f.path.as_str()))
                    .unwrap_or(&self.draft.shared_folder);
                let directory = if std::path::Path::new(current).is_absolute() {
                    current.into()
                } else {
                    directories::BaseDirs::new()
                        .map(|dirs| dirs.home_dir().to_path_buf())
                        .unwrap_or_default()
                };
                let request = crate::file_picker::Request {
                    id: egui::Id::new("rdp-folder-picker"),
                    owner: viewport,
                    title: None,
                    mode: crate::file_picker::Mode::Folder,
                    directory,
                    suggested_name: Default::default(),
                    filters: Vec::new(),
                };
                match broker.client().submit(request, owner) {
                    Ok(ticket) => {
                        self.folder_picker = Some((
                            ticket,
                            owner,
                            target,
                            self.profile,
                            self.draft.credential_key(),
                            self.draft.shared_folder.clone(),
                            self.draft
                                .extra_folders
                                .iter()
                                .map(|f| (f.path.clone(), f.read_only))
                                .collect(),
                        ))
                    }
                    Err(_) => self.error = crate::i18n::text("msg.cc993a7d4be5ccd4").into(),
                }
            } else {
                self.error = crate::i18n::text("msg.cc993a7d4be5ccd4").into();
            }
        }
    }

    fn poll_rdp_file(&mut self, ctx: &egui::Context) {
        if let Some((ticket, owner, export)) = &self.rdp_file_picker {
            if !crate::ui_dialogs::owner_identity_live(ctx, *owner) {
                self.rdp_file_picker = None;
            } else if let Some(reply) = ticket.try_take() {
                use crate::file_picker_broker::Reply;
                let export = export.clone();
                self.rdp_file_picker = None;
                match reply {
                    Reply::Selected(selection) => {
                        if let Some(path) = selection.paths.into_iter().next() {
                            let (send, receive) = std::sync::mpsc::channel();
                            let ctx = ctx.clone();
                            match std::thread::Builder::new()
                                .name("batat-rdp-profile-file".into())
                                .spawn(move || {
                                    let result = if let Some(profile) = export {
                                        crate::rdp_file::export(&path, &profile)
                                            .map(|()| RdpFileResult::Exported)
                                    } else {
                                        crate::rdp_file::import(&path).map(RdpFileResult::Imported)
                                    };
                                    let _ = send.send(result);
                                    ctx.request_repaint();
                                }) {
                                Ok(_) => self.rdp_file_job = Some(receive),
                                Err(error) => self.set_error_detail(error.into()),
                            }
                        }
                    }
                    Reply::Failed(error) => self.set_error_detail(error.into()),
                    Reply::Cancelled => {}
                }
            }
        }
        if let Some(result) = self
            .rdp_file_job
            .as_ref()
            .and_then(|job| match job.try_recv() {
                Ok(result) => Some(result),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(Err(
                    crate::rdp_transport::RdpText("msg.267e67b9cf59c6b8").into(),
                )),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
            })
        {
            self.rdp_file_job = None;
            match result {
                Ok(RdpFileResult::Imported(imported)) => {
                    self.profile = self.profiles.len();
                    self.draft = imported.profile;
                    self.nla_disable_confirmation = None;
                    self.rdp_import_skipped = imported.skipped;
                    self.credentials.zeroize();
                    self.vault_credentials = false;
                    self.clear_secret_editors = true;
                    self.auto_requested_key = None;
                    self.credential_save.changed();
                    self.connect_saved_requested = false;
                    self.trace_saved_requested = false;
                    self.saved_waiting = false;
                    self.saved_proxy_wait = None;
                    self.error.clear();
                    self.own_error = None;
                }
                Ok(RdpFileResult::Exported) => self.error.clear(),
                Err(error) => self.set_error_detail(error),
            }
        }
    }
}

impl Drop for Manager {
    fn drop(&mut self) {
        self.credentials.zeroize();
    }
}

fn special_key(key: egui::Key) -> Option<u16> {
    Some(match key {
        egui::Key::Escape => 0x01,
        egui::Key::Backspace => 0x0e,
        egui::Key::Tab => 0x0f,
        egui::Key::Enter => 0x1c,
        egui::Key::ArrowUp => 0x148,
        egui::Key::ArrowDown => 0x150,
        egui::Key::ArrowLeft => 0x14b,
        egui::Key::ArrowRight => 0x14d,
        egui::Key::Home => 0x147,
        egui::Key::End => 0x14f,
        egui::Key::Insert => 0x152,
        egui::Key::Delete => 0x153,
        egui::Key::PageUp => 0x149,
        egui::Key::PageDown => 0x151,
        _ => {
            let name = format!("{key:?}");
            match name.strip_prefix('F')?.parse::<u16>().ok()? {
                n @ 1..=10 => 0x3a + n,
                11 => 0x57,
                12 => 0x58,
                _ => return None,
            }
        }
    })
}

#[cfg(windows)]
fn keyboard_toggle_state() -> Option<SynchronizeFlags> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyState, VK_CAPITAL, VK_KANA, VK_NUMLOCK, VK_SCROLL,
    };
    let mut flags = SynchronizeFlags::empty();
    for (key, flag) in [
        (VK_SCROLL, SynchronizeFlags::SCROLL_LOCK),
        (VK_NUMLOCK, SynchronizeFlags::NUM_LOCK),
        (VK_CAPITAL, SynchronizeFlags::CAPS_LOCK),
        (VK_KANA, SynchronizeFlags::KANA_LOCK),
    ] {
        if unsafe { GetKeyState(i32::from(key)) } & 1 != 0 {
            flags |= flag;
        }
    }
    Some(flags)
}

#[cfg(target_os = "linux")]
fn keyboard_toggle_state() -> Option<SynchronizeFlags> {
    use std::ffi::{c_char, c_int, c_uint, c_void};
    use std::sync::OnceLock;
    type Display = c_void;
    type XOpenDisplay = unsafe extern "C" fn(*const c_char) -> *mut Display;
    type XCloseDisplay = unsafe extern "C" fn(*mut Display) -> c_int;
    type XkbGetIndicatorState = unsafe extern "C" fn(*mut Display, c_uint, *mut c_uint) -> c_int;

    struct X11Fns {
        open_display: XOpenDisplay,
        close_display: XCloseDisplay,
        get_state: XkbGetIndicatorState,
    }
    // SAFETY: Function pointers loaded from libX11.so.6 are immutable process-wide code addresses.
    unsafe impl Send for X11Fns {}
    unsafe impl Sync for X11Fns {}

    if std::env::var_os("DISPLAY").map_or(true, |v| v.is_empty()) {
        return None;
    }

    static X11: OnceLock<Option<X11Fns>> = OnceLock::new();
    let fns = X11
        .get_or_init(|| unsafe {
            let x11 = libc::dlopen(b"libX11.so.6\0".as_ptr().cast(), libc::RTLD_LAZY);
            if x11.is_null() {
                return None;
            }
            let open_sym = libc::dlsym(x11, b"XOpenDisplay\0".as_ptr().cast());
            let close_sym = libc::dlsym(x11, b"XCloseDisplay\0".as_ptr().cast());
            let xkb_sym = libc::dlsym(x11, b"XkbGetIndicatorState\0".as_ptr().cast());
            if open_sym.is_null() || close_sym.is_null() || xkb_sym.is_null() {
                libc::dlclose(x11);
                return None;
            }
            Some(X11Fns {
                open_display: std::mem::transmute(open_sym),
                close_display: std::mem::transmute(close_sym),
                get_state: std::mem::transmute(xkb_sym),
            })
        })
        .as_ref()?;

    unsafe {
        let display = (fns.open_display)(std::ptr::null());
        if display.is_null() {
            return None;
        }
        let mut state: c_uint = 0;
        const XKB_USE_CORE_KBD: c_uint = 0x0100;
        let ok = (fns.get_state)(display, XKB_USE_CORE_KBD, &mut state);
        (fns.close_display)(display);
        if ok != 0 {
            return None;
        }
        let mut flags = SynchronizeFlags::empty();
        if (state & 1) != 0 {
            flags |= SynchronizeFlags::CAPS_LOCK;
        }
        if (state & 2) != 0 {
            flags |= SynchronizeFlags::NUM_LOCK;
        }
        if (state & 4) != 0 {
            flags |= SynchronizeFlags::SCROLL_LOCK;
        }
        Some(flags)
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
fn keyboard_toggle_state() -> Option<SynchronizeFlags> {
    None
}

fn physical_key_code(key: egui::Key) -> Option<u16> {
    Some(match format!("{key:?}").as_str() {
        "A" => 0x1e,
        "B" => 0x30,
        "C" => 0x2e,
        "D" => 0x20,
        "E" => 0x12,
        "F" => 0x21,
        "G" => 0x22,
        "H" => 0x23,
        "I" => 0x17,
        "J" => 0x24,
        "K" => 0x25,
        "L" => 0x26,
        "M" => 0x32,
        "N" => 0x31,
        "O" => 0x18,
        "P" => 0x19,
        "Q" => 0x10,
        "R" => 0x13,
        "S" => 0x1f,
        "T" => 0x14,
        "U" => 0x16,
        "V" => 0x2f,
        "W" => 0x11,
        "X" => 0x2d,
        "Y" => 0x15,
        "Z" => 0x2c,
        "Space" => 0x39,
        "Num1" => 0x02,
        "Num2" => 0x03,
        "Num3" => 0x04,
        "Num4" => 0x05,
        "Num5" => 0x06,
        "Num6" => 0x07,
        "Num7" => 0x08,
        "Num8" => 0x09,
        "Num9" => 0x0a,
        "Num0" => 0x0b,
        "Minus" => 0x0c,
        "Equals" | "Plus" => 0x0d,
        "OpenBracket" => 0x1a,
        "CloseBracket" => 0x1b,
        "Semicolon" => 0x27,
        "Quote" => 0x28,
        "Backtick" => 0x29,
        "Backslash" => 0x2b,
        "Comma" => 0x33,
        "Period" => 0x34,
        "Slash" => 0x35,
        _ => return None,
    })
}







crate::saved_profile_manager!(
    Manager,
    Profile,
    crate::saved_connections::Kind::Rdp,
    "rdp-profiles.json",
    |p: &Profile| format!("{}@{}:{}", p.username, p.host, p.port),
    |m: &mut Manager, p: Profile, index: usize| {
        m.folder_picker = None;
        m.folder_picker_request = None;
        m.profile = index;
        m.draft = p;
        m.nla_disable_confirmation = None;
        m.credentials.zeroize();
        m.vault_credentials = false;
        m.clear_secret_editors = true;
        m.auto_requested_key = None;
        m.error.clear();
        m.own_error = None;
        m.rdp_import_skipped.clear();
        #[cfg(windows)]
        {
            m.camera_picker = Default::default();
            m.vmconnect_draft = (String::new(), crate::rdp_vmconnect::VmConnectMode::Enhanced);
        }
        m.credential_save.changed();
    },
    profile
);
























