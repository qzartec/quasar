use core::net::SocketAddr;
use core::num::{NonZeroU16, NonZeroUsize};
#[cfg(feature = "gateway")]
use core::pin::Pin;
use core::sync::atomic::{AtomicBool, Ordering};
#[cfg(feature = "location")]
use core::sync::atomic::{AtomicU8, Ordering as LocationOrdering};
#[cfg(feature = "gateway")]
use core::task::{Context, Poll};
use core::time::Duration;
use std::io;
use std::sync::{Arc, OnceLock};
#[cfg(feature = "location")]
use std::sync::mpsc as std_mpsc;
use std::time::Instant;
use ironrdp_cfg::PropertySetExt as _;

#[cfg(feature = "clipboard")]
use ironrdp_cliprdr::backend::ClipboardMessage;
#[cfg(feature = "clipboard")]
pub use ironrdp_cliprdr::backend::CliprdrBackendFactory;
pub use ironrdp_connector::{ConnectorError, ConnectorErrorKind};
use ironrdp_connector::connection_activation::ConnectionActivationState;
use ironrdp_connector::{ConnectionOutcome, ConnectionResult, ConnectorResult};
use ironrdp_core::WriteBuf;
use ironrdp_displaycontrol::client::DisplayControlClient;
use ironrdp_displaycontrol::pdu::{DisplayControlCapabilities, DisplayControlMonitorLayout, MonitorLayoutEntry};
#[cfg(all(windows, feature = "dvc-com-plugin"))]
use ironrdp_dvc::DvcChannelListener as _;
use ironrdp_dvc::DvcMessageBatch;
use ironrdp_dvc::pdu::SoftSyncTunnelType;
use ironrdp_echo::client::EchoClient;
use ironrdp_egfx::client::{GraphicsPipelineClient, GraphicsPipelineHandler};
pub use ironrdp_egfx::compositor::WindowUpdate;
pub use ironrdp_rail::pdu::{ActivatePdu, ExecuteResult, SystemCommand, SystemCommandPdu};
use ironrdp_graphics::image_processing::PixelFormat;
use ironrdp_graphics::pointer::DecodedPointer;
use ironrdp_pdu::gcc::{ChannelName, ClientMonitorData, MONITOR_COUNT_MAX, Monitor, MonitorFlags};
use ironrdp_pdu::geometry::InclusiveRectangle;
use ironrdp_pdu::input::MousePdu;
use ironrdp_pdu::input::fast_path::FastPathInputEvent;
use ironrdp_pdu::input::mouse::PointerFlags;
use ironrdp_pdu::input::mouse_rel::{MouseRelPdu, PointerRelFlags};
#[cfg(any(
    feature = "dvc-pipe-proxy",
    all(windows, feature = "dvc-com-plugin"),
    feature = "sound",
    all(windows, feature = "webauthn")
))]
use ironrdp_pdu::pdu_other_err;
use ironrdp_pdu::rdp::autodetect::AutoDetectRequest;
use ironrdp_pdu::rdp::capability_sets::InputFlags;
use ironrdp_pdu::rdp::headers::ShareDataPdu;
use ironrdp_pdu::rdp::multitransport::MultitransportResponsePdu;
use ironrdp_pdu::rdp::server_redirection::ServerRedirectionPdu;
use ironrdp_pdu::rdp::session_info::{LogonErrorsInfo, ServerAutoReconnect};
use ironrdp_pdu::rdp::suppress_output::SuppressOutputPdu;
#[cfg(feature = "rdpdr")]
pub use ironrdp_rdpdr::backend::{
    RdpdrBackendFactory, RdpdrBackendFactoryResult, RdpdrBackendProduct, RdpdrDrive, RdpdrPort, RdpdrPortKind,
    RdpdrPrinter,
};
#[cfg(feature = "core-input")]
use ironrdp_rdpeci::client::CoreInputClient;
use ironrdp_rdpei::pdu::{CsReadyFlags, RdpInputProtocolVersion, TouchEventPdu};
use ironrdp_rdpei::{RdpeiClient, RdpeiInputState};
#[cfg(feature = "location")]
use ironrdp_rdpel::client::LocationClient;
use ironrdp_session::image::DecodedImage;
use ironrdp_session::{
    ActiveStage, ActiveStageBuilder, ActiveStageOutput, SessionError, SessionErrorExt as _,
    SessionResult,
};
pub use ironrdp_session::{GracefulDisconnectReason, SessionErrorKind};
#[cfg(feature = "experimental-classic-glyph")]
pub use ironrdp_session::{ClassicGlyphRejection, ClassicGlyphRejectionReason, ClassicGlyphTransport};
#[cfg(feature = "sound")]
pub use crate::playback_state::AudioPlaybackStatus;
use ironrdp_svc::SvcMessage;
use ironrdp_tokio::reqwest::ReqwestNetworkClient;
use ironrdp_tokio::{FramedWrite, single_sequence_step_read, split_tokio_framed};
#[cfg(feature = "w365")]
use ironrdp_w365::battery::{BatteryStatusClient, BatteryStatusHandler};
#[cfg(feature = "w365")]
use ironrdp_w365::power_request::{PowerRequestClient, PowerRequestHandler};
#[cfg(feature = "w365")]
use ironrdp_w365::screen_capture::{ScreenCaptureClient, ScreenCaptureHandler};
#[cfg(feature = "w365")]
use ironrdp_w365::vdcswitch::client::{VdcSwitchClient, VdcSwitchHandler};
use smallvec::SmallVec;
#[cfg(feature = "gateway")]
use tokio::io::ReadBuf;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot, watch};
#[cfg(any(feature = "clipboard", all(windows, feature = "dvc-com-plugin")))]
use tracing::error;
use tracing::{debug, info, trace, warn};

#[cfg(feature = "clipboard")]
use crate::config::ClipboardType;
#[cfg(all(windows, feature = "dvc-com-plugin"))]
use ironrdp_dvc_com_plugin::load_dvc_plugin_listeners;
#[cfg(feature = "dvc-pipe-proxy")]
use ironrdp_dvc_pipe_proxy::DvcNamedPipeProxy;

#[cfg(all(windows, feature = "private-dvc-pipe"))]
#[path = "private_dvc.rs"]
mod private_dvc;
#[cfg(all(windows, feature = "private-dvc-pipe"))]
pub use private_dvc::PrivateDvcAccess;
#[cfg(all(windows, feature = "private-dvc-pipe"))]
pub use ironrdp_dvc_pipe_proxy::DirectDvcScope;

use crate::config::{Config, RDCleanPathConfig, Transport};
use crate::rail::{RailClient, RailControlEvent, RailEvent, RailSvcMessages};
pub use crate::rail::RailInputEvent;
use ironrdp_rail::pdu::{ExecutePdu, ExecuteResultPdu};

type AuthNetworkGate = fn(&str) -> Result<(), &'static str>;
static QZARTEC_AUTH_NETWORK_GATE: OnceLock<AuthNetworkGate> = OnceLock::new();

/// Install the process-wide application's network policy before starting an RDP connection.
/// The first registration wins. Standalone clients may leave the gate unset.
pub fn install_qzartec_auth_network_gate(gate: AuthNetworkGate) {
    let _ = QZARTEC_AUTH_NETWORK_GATE.set(gate);
    #[cfg(feature = "gateway")]
    ironrdp_mstsgu::set_auth_network_gate(check_auth_network_policy_for_host);
}

pub fn check_auth_network_policy() -> Result<(), &'static str> {
    check_auth_network_policy_for_host("login.microsoftonline.com")
}

pub fn check_auth_network_policy_for_host(host: &str) -> Result<(), &'static str> {
    QZARTEC_AUTH_NETWORK_GATE.get().map_or(Ok(()), |gate| gate(host))
}

#[derive(Default)]
struct AuthNetworkClient(ReqwestNetworkClient);

impl ironrdp_tokio::NetworkClient for AuthNetworkClient {
    async fn send(
        &mut self,
        request: &ironrdp_connector::sspi::generator::NetworkRequest,
    ) -> ConnectorResult<Vec<u8>> {
        let host = request.url.host_str().unwrap_or("");
        check_auth_network_policy_for_host(host)
            .map_err(|reason| ironrdp_connector::reason_err!("RDP authentication network policy", "{reason}"))?;
        self.0.send_request(request).await
    }
}

// ── Public event types ────────────────────────────────────────────────────────

/// Explains why a dynamic display update must reconnect instead of completing in-session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DisplayResizeFallbackReason {
    /// Display Control is not configured or its dynamic channel became unavailable.
    DisplayControlUnavailable,
    /// The server did not send the required Display Control capabilities PDU in time.
    CapabilitiesTimedOut,
    /// The server did not reactivate the session after a monitor-layout request in time.
    ReactivationTimedOut,
    /// The requested layout could not be encoded within the channel capabilities.
    LayoutRejected,
    /// Reactivation completed with dimensions different from the request.
    DifferentSizeApplied,
}

/// Explains why a locally accepted RemoteApp launch could not be processed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RailExecuteFailureReason {
    /// The active session has no RAIL static-channel processor.
    RailUnavailable,
    /// The RAIL client rejected the Execute request before it could be sent.
    QueueRejected,
    /// The active stage could not encode the queued RAIL messages.
    MessageProcessingFailed,
}

/// `maxTouchContacts` advertised in the RDPEI `CS_READY` PDU ([MS-RDPEI] 2.2.3.2 "RDPINPUT_CS_READY_PDU").
///
/// [MS-RDPEI]: https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpei/deb1ca39-344a-467a-b9d4-dfe196b46c9d
pub const RDPEI_MAX_TOUCH_CONTACTS: u16 = 10;

/// Route used by the current connection attempt.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConnectionRoute {
    Direct,
    Proxy,
    GatewayHttp,
    GatewayRpch,
}

/// Distinguishes opening the RD Gateway tunnel from negotiating RDP with the target.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConnectionStage {
    Gateway(ConnectionRoute),
    Target(ConnectionRoute),
}

/// Transport policy for ordinary RDP keyboard and pointer input.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InputTransport {
    Negotiated,
    SlowPathByServer,
    SlowPathByProfile,
}

impl InputTransport {
    /// Selects the input transport from this activation's advertised capabilities.
    pub fn from_server_flags(flags: InputFlags, force_slow_path: bool) -> Self {
        if force_slow_path {
            Self::SlowPathByProfile
        } else if flags.intersects(InputFlags::FASTPATH_INPUT | InputFlags::FASTPATH_INPUT_2) {
            Self::Negotiated
        } else {
            Self::SlowPathByServer
        }
    }
}

#[derive(Debug)]
pub enum RdpOutputEvent {
    ConnectionStage(ConnectionStage),
    /// Connection negotiation and activation have completed.
    Connected,
    /// The Input Capability Set flags the server advertised for the current activation.
    ///
    /// Sent after every connection and every Deactivation-Reactivation Sequence, so input that
    /// depends on a server capability (such as relative mouse events) can follow the server.
    ServerInputFlags(InputFlags),
    InputTransport(InputTransport),
    /// The server-reported remote monitor layout.
    ///
    /// The server may send this during activation or after activation.
    MonitorLayout(Vec<Monitor>),
    /// A requested [`RdpInputEvent::MonitorLayout`] was dropped because it does not fit the
    /// server's Display Control capabilities. The session keeps its current layout.
    MonitorLayoutRejected,
    /// Server Save Session Info notification.
    ///
    /// The PDU can contain sensitive session data, so this event does not expose its contents.
    LoginComplete,
    /// The ID of the remote session, reported by the server with a completed logon.
    ///
    /// It is sent before the [`RdpOutputEvent::LoginComplete`] of the same notification.
    RemoteSessionId(u32),
    Image {
        buffer: Vec<u32>,
        width: NonZeroU16,
        height: NonZeroU16,
    },
    /// A display reset or reactivation established desktop dimensions before pixel delivery.
    DesktopGeometry { width: u16, height: u16 },
    /// Status of the optional EGFX channel. The ordinary bitmap path is independent.
    GraphicsChannel(GraphicsChannelState),
    /// FastIndex was stopped for this activation. Bitmap processing remains available.
    #[cfg(feature = "experimental-classic-glyph")]
    ClassicGlyphRejected(ClassicGlyphRejection),
    #[cfg(all(windows, feature = "webauthn"))]
    WebAuthnAvailable(bool),
    /// A tightly packed changed region, delivered instead of a full [`RdpOutputEvent::Image`]
    /// snapshot when the embedder opted into [`DesktopUpdate`] delivery.
    ///
    /// Routed through this same output channel (rather than a side-channel callback) so it is
    /// strictly ordered with respect to [`RdpOutputEvent::Connected`] and every other event.
    DesktopUpdate(DesktopUpdate),
    ConnectionFailure(ironrdp_connector::ConnectorError),
    /// CLIPRDR completed its handshake and can exchange clipboard data.
    ClipboardReady,
    /// The configured clipboard channel was not available on this connection.
    ClipboardUnavailable,
    /// Observed state of audio playback redirected from the server.
    #[cfg(feature = "sound")]
    AudioPlayback(AudioPlaybackStatus),
    /// Security protocol selected in the target server's X.224 response.
    NegotiatedSecurity(ironrdp_pdu::nego::SecurityProtocol),
    /// Reports whether a reliable UDP sideband connection is established.
    UdpSideband(bool),
    PointerDefault,
    PointerHidden,
    PointerPosition {
        x: u16,
        y: u16,
    },
    PointerBitmap(Arc<DecodedPointer>),
    /// RAIL Windowing Alternate Secondary Drawing Orders.
    ///
    /// The orders are delivered only after the Window List support level negotiated for the
    /// current activation is validated.
    WindowingOrders(Vec<ironrdp_pdu::window::WindowingOrder>),
    /// RemoteApp window pixels from graphics pipeline surfaces mapped to RAIL windows.
    ///
    /// The regions are in window coordinates and are not part of [`RdpOutputEvent::Image`].
    WindowSurfaceUpdates(Vec<ironrdp_egfx::compositor::WindowUpdate>),
    /// The server completed the RAIL static-channel handshake.
    RailHandshake {
        handshake_ex_flags: Option<u32>,
        initialization_message_count: usize,
        queued_execute_count: usize,
    },
    /// Queued RAIL input was released after server desktop synchronization.
    RailDesktopSynchronized {
        released_execute_count: usize,
    },
    /// Queued RAIL input was released after the post-handshake fallback delay.
    RailPostHandshakeQueueReleased {
        released_execute_count: usize,
    },
    /// The server completed a RemoteApp launch request.
    RailExecuteResult(ExecuteResultPdu),
    /// A locally accepted RemoteApp launch could not be processed.
    ///
    /// The event carries only the launch correlation fields, never its working directory or
    /// arguments.
    RailExecuteFailed {
        executable: String,
        flags: u16,
        reason: RailExecuteFailureReason,
    },
    /// The server supplied an application identity for a remote window.
    RailApplicationId {
        window_id: u32,
        application_id: String,
        process_id: Option<u32>,
        process_image_name: Option<String>,
    },
    /// A portable server-originated RAIL control for the embedding host.
    RailControl(RailControlEvent),
    /// A full-desktop redraw was requested after the initial logon notification.
    PostLogonDisplayRedraw,
    /// A malformed bitmap update was discarded and a capability-gated full redraw was sent.
    MalformedBitmapDisplayRedraw,
    /// Dynamic Display Control could not update the session in place.
    ///
    /// The next connection attempt uses the requested desktop size.
    DisplayResizeFallback(DisplayResizeFallbackReason),
    /// The resize could not be applied in place. The active session was kept.
    DisplayResizeSkipped {
        width: u16,
        height: u16,
        reason: DisplayResizeFallbackReason,
    },
    /// An active session was interrupted and a cookie-based reconnect is about to start.
    ///
    /// `attempt` is one-based and never exceeds `maximum_attempts`.
    AutoReconnecting {
        /// The server did not provide a protocol-level disconnect code for the transport loss.
        disconnect_reason: u32,
        attempt: u32,
        maximum_attempts: u32,
        response: oneshot::Sender<AutoReconnectDecision>,
    },
    /// A cookie-based reconnect has completed successfully.
    AutoReconnected,
    /// The server reported a logon error or warning in a Save Session Info PDU.
    ///
    /// See [MS-RDPBCGR] 2.2.10.1.1.4.1.1 "Logon Errors Information (TS_LOGON_ERRORS_INFO)".
    ///
    /// [MS-RDPBCGR]: https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpbcgr/845eb789-6edf-453a-8b0e-c976823d1f72
    LogonError(LogonErrorsInfo),
    /// The server reported the network characteristics it measured for the active session.
    ///
    /// See [MS-RDPBCGR] 2.2.14.1.5 "Network Characteristics Result (RDP_NETCHAR_RESULT)".
    ///
    /// [MS-RDPBCGR]: https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpbcgr/228ffc5c-b60c-4d3e-9781-ac613f822fdf
    NetworkCharacteristics {
        /// Lowest detected round-trip time in milliseconds, when the server reported it.
        base_rtt_ms: Option<u32>,
        /// Current bandwidth in kilobits per second, when the server reported it.
        bandwidth_kbps: Option<u32>,
        /// Current average round-trip time in milliseconds.
        average_rtt_ms: u32,
    },
    /// The server redirected the connection ([MS-RDPBCGR] 3.2.5.13.1), and the client is connecting to `target`.
    ///
    /// This is not a disconnection: a [`RdpOutputEvent::Connected`] follows once the target accepts the connection.
    /// It can arrive before or after a first [`RdpOutputEvent::Connected`], because a server may redirect during the
    /// connection sequence or later in the session.
    ///
    /// [MS-RDPBCGR]: https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpbcgr/
    ServerRedirected {
        /// Host and port of the redirection target.
        target: String,
    },
    /// The MS-RDPEI input channel started or stopped accepting touch or pen frames, or the server
    /// suspended or resumed input.
    ///
    /// Sent when the state changes and once at the start of every active session.
    /// Front-ends emulate the mouse for input the channel does not accept, and hold RDPEI frames while
    /// input is suspended ([MS-RDPEI] 3.3.5.4 "Processing an RDPINPUT_SUSPEND_INPUT_PDU message").
    ///
    /// [MS-RDPEI]: https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpei/deb1ca39-344a-467a-b9d4-dfe196b46c9d
    RdpeiInputState(RdpeiInputState),
    /// The Cloud PC asked the client to switch the user to the local desktop.
    ///
    /// The client sends the Cloud PC no response; performing the switch is up to the embedder.
    #[cfg(feature = "w365")]
    SwitchToLocalRequested,
    /// The Cloud PC asked the client to perform a local action on the physical device, such as opening the Bluetooth settings.
    #[cfg(feature = "w365")]
    LocalActionRequested(ironrdp_w365::vdcswitch::pdu::LocalAction),
    /// The Cloud PC answered an [`RdpInputEvent::SwitchToCloud`] request with an HRESULT.
    #[cfg(feature = "w365")]
    SwitchToCloudCompleted {
        hresult: u32,
    },
    /// The Cloud PC selected an unsupported virtual desktop control version, so switch and local-action requests stop
    /// working until it opens the channel again.
    #[cfg(feature = "w365")]
    VirtualDesktopSwitchUnavailable {
        version: u32,
    },
    /// The battery status channel is ready: answer with an [`RdpInputEvent::BatteryStatus`] carrying the current reading.
    ///
    /// Raised on every new channel, including after a reconnect, because readings sent before it are dropped.
    #[cfg(feature = "w365")]
    BatteryStatusRequested,
    /// The Cloud PC started holding power requests (`true`) or released its last one (`false`).
    ///
    /// While active, the embedder keeps the physical device and its display awake.
    /// Closing the channel reports `false`; the embedder also releases its wake requests when the session ends.
    #[cfg(feature = "w365")]
    PowerRequestsChanged {
        active: bool,
    },
    /// The Cloud PC accepts screenshot uploads.
    #[cfg(feature = "w365")]
    ScreenCaptureReady,
    /// An [`RdpInputEvent::UploadScreenCapture`] was queued with this capture ID, or rejected with `None`.
    #[cfg(feature = "w365")]
    ScreenCaptureUploaded {
        capture_id: Option<u16>,
    },
    /// The Cloud PC reported where it saved an uploaded screenshot, or why it could not.
    #[cfg(feature = "w365")]
    ScreenCaptureSaved(ironrdp_w365::screen_capture::SaveResult),
    /// The session host asked for an interactive Microsoft Entra sign-in over the
    /// `Microsoft::Windows::RDS::InteractiveEntraAuth` channel.
    ///
    /// Acquire an RDS AAD token for the request's resource and answer with
    /// [`InteractiveEntraAuthRequest::grant`](crate::interactive_entra::InteractiveEntraAuthRequest::grant).
    /// Dropping the request reports the sign-in as cancelled.
    #[cfg(feature = "entra-auth")]
    InteractiveEntraAuthRequested(crate::interactive_entra::InteractiveEntraAuthRequest),
    /// The session host answered an interactive Entra sign-in with an HRESULT, where 0 is success.
    #[cfg(feature = "entra-auth")]
    InteractiveEntraAuthCompleted {
        hresult: u32,
    },
    /// A Windows MultiPoint session changed a volume level or its drive letter mappings, and the
    /// [`ChannelConfig::multipoint`](crate::config::ChannelConfig::multipoint) settings hold the new values.
    ///
    /// Save the settings so that the next connection restores them.
    #[cfg(feature = "multipoint")]
    MultipointSettingsChanged,
    Terminated(SessionResult<GracefulDisconnectReason>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphicsChannelState {
    Negotiated,
    Declined,
    Closed,
}

struct EgfxHandler {
    output: crate::output_channel::OutputEventSender,
    confirmed: bool,
}

impl GraphicsPipelineHandler for EgfxHandler {
    fn on_capabilities_confirmed(&mut self, _: &ironrdp_egfx::pdu::CapabilitySet) {
        if !std::mem::replace(&mut self.confirmed, true) {
            self.output.defer(RdpOutputEvent::GraphicsChannel(GraphicsChannelState::Negotiated));
        }
    }

    fn on_close(&mut self) {
        let state = if std::mem::take(&mut self.confirmed) {
            GraphicsChannelState::Closed
        } else {
            GraphicsChannelState::Declined
        };
        self.output.defer(RdpOutputEvent::GraphicsChannel(state));
    }
}

/// A tightly packed changed region from the composited desktop framebuffer.
///
/// Pixels use the same `0x00RRGGBB` representation as [`RdpOutputEvent::Image`].
/// `region` uses inclusive coordinates in the full framebuffer described by `width` and `height`.
#[derive(Debug)]
pub struct DesktopUpdate {
    buffer: Vec<u32>,
    width: NonZeroU16,
    height: NonZeroU16,
    region: InclusiveRectangle,
}

impl DesktopUpdate {
    /// Builds a validated desktop update.
    #[must_use]
    pub fn new(buffer: Vec<u32>, width: NonZeroU16, height: NonZeroU16, region: InclusiveRectangle) -> Option<Self> {
        let region_width = region.right.checked_sub(region.left)?.checked_add(1)?;
        let region_height = region.bottom.checked_sub(region.top)?.checked_add(1)?;
        if region.right >= width.get() || region.bottom >= height.get() {
            return None;
        }
        let pixel_count = usize::from(region_width).checked_mul(usize::from(region_height))?;
        (buffer.len() == pixel_count).then_some(Self {
            buffer,
            width,
            height,
            region,
        })
    }

    /// Returns the packed `0x00RRGGBB` pixels.
    pub fn buffer(&self) -> &[u32] {
        &self.buffer
    }

    /// Returns the full framebuffer width.
    pub fn width(&self) -> NonZeroU16 {
        self.width
    }

    /// Returns the full framebuffer height.
    pub fn height(&self) -> NonZeroU16 {
        self.height
    }

    /// Returns the changed inclusive framebuffer region.
    pub fn region(&self) -> InclusiveRectangle {
        self.region.clone()
    }

    /// Decomposes the update into its packed pixels, framebuffer extent, and region.
    pub fn into_parts(self) -> (Vec<u32>, NonZeroU16, NonZeroU16, InclusiveRectangle) {
        (self.buffer, self.width, self.height, self.region)
    }
}

impl RdpOutputEvent {
    /// Classifies how this event should be queued when the output channel is
    /// full: [`crate::output_channel::DropPolicy::MustDeliver`] for events where
    /// loss would be a real bug (a failed connection, a completed RAIL launch),
    /// [`crate::output_channel::DropPolicy::LatestOnly`] for high-frequency
    /// display state where only the newest value matters.
    ///
    /// See <https://github.com/Devolutions/IronRDP/issues/1330> for the design
    /// rationale.
    pub fn drop_policy(&self) -> crate::output_channel::DropPolicy {
        use crate::output_channel::DropPolicy;

        match self {
            // `DesktopUpdate` carries a diff against the prior frame, not a full snapshot like
            // `Image`: dropping a superseded value (as `LatestOnly` does) would silently lose
            // that region's pixels forever instead of merely re-sending a stale-but-complete
            // framebuffer, so it falls through to `MustDeliver` below.
            RdpOutputEvent::Image { .. }
            | RdpOutputEvent::PointerDefault
            | RdpOutputEvent::PointerHidden
            | RdpOutputEvent::PointerPosition { .. }
            | RdpOutputEvent::PointerBitmap(_) => DropPolicy::LatestOnly,
            _ => DropPolicy::MustDeliver,
        }
    }
}

/// Forwards virtual desktop control and Windows 365 channel events to the embedder as output events.
///
/// The handlers run synchronously inside the session loop, so they defer each event and the loop delivers it with
/// backpressure: a dropped switch or settings request is a user action that silently does nothing, a dropped power
/// request leaves the device asleep or awake against the Cloud PC's state, and a dropped save result leaves an upload
/// unanswered.
#[cfg(feature = "w365")]
struct ChannelEvents {
    output_event_sender: crate::output_channel::OutputEventSender,
}

#[cfg(feature = "w365")]
impl VdcSwitchHandler for ChannelEvents {
    fn switch_to_local_requested(&mut self) -> Option<u32> {
        // Like Windows App handing the switch to its container, the embedder performs it and the Cloud PC gets no response.
        self.output_event_sender.defer(RdpOutputEvent::SwitchToLocalRequested);
        None
    }

    fn perform_local_action(&mut self, action: ironrdp_w365::vdcswitch::pdu::LocalAction) {
        self.output_event_sender
            .defer(RdpOutputEvent::LocalActionRequested(action));
    }

    fn switch_to_cloud_completed(&mut self, hresult: u32) {
        self.output_event_sender
            .defer(RdpOutputEvent::SwitchToCloudCompleted { hresult });
    }

    fn version_negotiation_failed(&mut self, version: ironrdp_w365::vdcswitch::pdu::ProtocolVersion) {
        self.output_event_sender
            .defer(RdpOutputEvent::VirtualDesktopSwitchUnavailable { version: version.0 });
    }
}

#[cfg(feature = "w365")]
impl BatteryStatusHandler for ChannelEvents {
    fn battery_status_requested(&mut self) {
        self.output_event_sender.defer(RdpOutputEvent::BatteryStatusRequested);
    }
}

#[cfg(feature = "w365")]
impl PowerRequestHandler for ChannelEvents {
    fn power_requests_changed(&mut self, active: bool) {
        self.output_event_sender
            .defer(RdpOutputEvent::PowerRequestsChanged { active });
    }
}

#[cfg(feature = "w365")]
impl ScreenCaptureHandler for ChannelEvents {
    fn uploads_ready(&mut self) {
        self.output_event_sender.defer(RdpOutputEvent::ScreenCaptureReady);
    }

    fn save_completed(&mut self, result: ironrdp_w365::screen_capture::SaveResult) {
        self.output_event_sender
            .defer(RdpOutputEvent::ScreenCaptureSaved(result));
    }
}

/// Controls whether a pending automatic reconnect may proceed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AutoReconnectDecision {
    Continue,
    Stop,
}

/// Failure reported after a queued location update reaches the active session loop.
#[cfg(feature = "location")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LocationInputError {
    ChannelUnavailable,
    ChannelNotReady,
    EncodingFailed,
}

/// Failure to enqueue a location update in the bounded session input queue.
#[cfg(feature = "location")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LocationQueueError {
    Full,
    Closed,
}

/// Failure while waiting for a queued location request to finish.
#[cfg(feature = "location")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LocationDeliveryError {
    Timeout,
    Closed,
}

#[cfg(feature = "location")]
const LOCATION_REQUEST_PENDING: u8 = 0;
#[cfg(feature = "location")]
const LOCATION_REQUEST_COMMITTED: u8 = 1;
#[cfg(feature = "location")]
const LOCATION_REQUEST_CANCELLED: u8 = 2;

/// Completion handle for one bounded location request.
#[cfg(feature = "location")]
#[derive(Debug)]
pub struct LocationDelivery {
    deadline: Instant,
    state: Arc<AtomicU8>,
    response: std_mpsc::Receiver<Result<(), LocationInputError>>,
}

#[cfg(feature = "location")]
impl LocationDelivery {
    /// Cancels a pending request. A request already committed cannot be withdrawn.
    pub fn cancel(&self) {
        let _ = self.state.compare_exchange(
            LOCATION_REQUEST_PENDING, LOCATION_REQUEST_CANCELLED,
            LocationOrdering::AcqRel, LocationOrdering::Acquire,
        );
    }

    /// Polls the bounded completion channel without blocking the caller.
    pub fn try_result(&self) -> Option<Result<Result<(), LocationInputError>, LocationDeliveryError>> {
        match self.response.try_recv() {
            Ok(result) => Some(Ok(result)),
            Err(std_mpsc::TryRecvError::Disconnected) => Some(Err(LocationDeliveryError::Closed)),
            Err(std_mpsc::TryRecvError::Empty) => {
                if Instant::now() >= self.deadline {
                    self.cancel();
                }
                (self.state.load(LocationOrdering::Acquire) == LOCATION_REQUEST_CANCELLED)
                    .then_some(Err(LocationDeliveryError::Timeout))
            }
        }
    }

    /// Waits until the session loop commits or rejects this request.
    pub fn wait(self) -> Result<Result<(), LocationInputError>, LocationDeliveryError> {
        match self
            .response
            .recv_timeout(self.deadline.saturating_duration_since(Instant::now()))
        {
            Ok(result) => Ok(result),
            Err(std_mpsc::RecvTimeoutError::Disconnected) => Err(LocationDeliveryError::Closed),
            Err(std_mpsc::RecvTimeoutError::Timeout) => {
                match self.state.compare_exchange(
                    LOCATION_REQUEST_PENDING,
                    LOCATION_REQUEST_CANCELLED,
                    LocationOrdering::AcqRel,
                    LocationOrdering::Acquire,
                ) {
                    Ok(_) => Err(LocationDeliveryError::Timeout),
                    Err(LOCATION_REQUEST_COMMITTED) => self.response.recv().map_err(|_| LocationDeliveryError::Closed),
                    Err(_) => Err(LocationDeliveryError::Timeout),
                }
            }
        }
    }
}

/// One caller-supplied location request queued for the active session loop.
#[cfg(feature = "location")]
pub struct LocationRequest {
    latitude: f64,
    longitude: f64,
    altitude: i32,
    deadline: Instant,
    state: Arc<AtomicU8>,
    response: std_mpsc::SyncSender<Result<(), LocationInputError>>,
}

#[cfg(feature = "location")]
impl core::fmt::Debug for LocationRequest {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("LocationRequest").finish_non_exhaustive()
    }
}

#[cfg(feature = "location")]
impl LocationRequest {
    /// Returns the explicitly supplied coordinates without logging or persistence.
    pub fn coordinates(&self) -> (f64, f64, i32) {
        (self.latitude, self.longitude, self.altitude)
    }

    /// Completes a request in tests or alternate session-loop integrations.
    pub fn complete(self, result: Result<(), LocationInputError>) {
        if self.try_commit() {
            let _ = self.response.send(result);
        }
    }

    fn is_cancelled_or_expired(&self) -> bool {
        if Instant::now() >= self.deadline {
            let _ = self.state.compare_exchange(
                LOCATION_REQUEST_PENDING,
                LOCATION_REQUEST_CANCELLED,
                LocationOrdering::AcqRel,
                LocationOrdering::Acquire,
            );
        }
        self.state.load(LocationOrdering::Acquire) == LOCATION_REQUEST_CANCELLED
    }

    fn try_commit(&self) -> bool {
        !self.is_cancelled_or_expired()
            && self
                .state
                .compare_exchange(
                    LOCATION_REQUEST_PENDING,
                    LOCATION_REQUEST_COMMITTED,
                    LocationOrdering::AcqRel,
                    LocationOrdering::Acquire,
                )
                .is_ok()
    }

    fn send_response(self, result: Result<(), LocationInputError>) {
        let _ = self.response.send(result);
    }
}

#[derive(Debug)]
pub enum RdpInputEvent {
    Resize {
        width: u16,
        height: u16,
        scale_factor: u32,
        /// Physical display size in millimetres (width, height).
        physical_size: Option<(u32, u32)>,
    },
    /// Requests a complete client monitor layout over the Display Control channel (MS-RDPEDISP),
    /// with every monitor's position, orientation, physical size and scale factors.
    ///
    /// Like [`Self::Resize`], it is deferred until Display Control is ready, and falls back to a
    /// reconnection with the layout advertised in the GCC Client Monitor Data block when the
    /// channel is unavailable.
    MonitorLayout(DisplayControlMonitorLayout),
    FastPath(SmallVec<[FastPathInputEvent; 2]>),
    /// Multitouch frames for MS-RDPEI (`Microsoft::Windows::RDS::Input`).
    Touch(TouchEventPdu),
    /// Pen frames for MS-RDPEI (`RDPINPUT_PEN_EVENT_PDU`).
    Pen(ironrdp_rdpei::pdu::PenEventPdu),
    /// Dismiss a hovering touch contact over MS-RDPEI.
    DismissHoveringTouchContact {
        contact_id: u8,
    },
    Close,
    SuppressOutput(SuppressOutputPdu),
    #[cfg(feature = "clipboard")]
    Clipboard(ClipboardMessage),
    #[cfg(all(windows, feature = "private-dvc-pipe"))]
    PrivateDvcWrite(ironrdp_dvc_pipe_proxy::LeasedDvcWrite),
    SendDvcMessages {
        channel_id: u32,
        messages: Vec<SvcMessage>,
    },
    #[cfg(all(windows, feature = "webauthn"))]
    SystemWebAuthn(crate::SystemWebAuthnReply),
    /// Sends PnP I/O replies completed off the session loop, or closes a PnP I/O channel that violated the protocol.
    #[cfg(feature = "pnp")]
    Pnp(ironrdp_rdpepnp::client::UplinkRequest),
    SendStaticChannelData {
        channel_name: ChannelName,
        data: Vec<u8>,
    },
    /// Activates and announces a preconfigured RDPDR filesystem device.
    #[cfg(feature = "rdpdr")]
    AddRdpdrDrive {
        device_id: u32,
        name: String,
    },
    /// Removes an active RDPDR filesystem device.
    #[cfg(feature = "rdpdr")]
    RemoveRdpdrDrive {
        device_id: u32,
    },
    #[cfg(feature = "location")]
    Location(LocationRequest),
    /// Inserts text committed by a local input method into the remote edit control that has
    /// focus, over the MS-RDPETXT text input channels.
    ///
    /// Dropped when the channels are closed or no remote edit control has focus.
    #[cfg(feature = "text-input")]
    CommitText(String),
    /// Tells the Cloud PC that the user switched from the local desktop back to it.
    #[cfg(feature = "w365")]
    SwitchToCloud,
    /// Reports the physical device's battery state over the battery status channel.
    ///
    /// Send one on [`RdpOutputEvent::BatteryStatusRequested`] and then whenever the reading changes; the server paces how
    /// often it is forwarded.
    #[cfg(feature = "w365")]
    BatteryStatus(ironrdp_w365::battery::BatteryInfo),
    /// Uploads a screenshot for the Cloud PC to save.
    #[cfg(feature = "w365")]
    UploadScreenCapture {
        image_type: ironrdp_w365::screen_capture::ImageType,
        image: Vec<u8>,
    },
    /// A redirected camera was attached or removed.
    #[cfg(all(windows, feature = "camera"))]
    Camera(Box<crate::camera::CameraHotplug>),
    /// A camera response guarded until the session dequeues it.
    #[cfg(all(windows, feature = "camera"))]
    CameraSample(Box<ironrdp_rdpecam::client::QueuedSample>),
    /// Requests a RemoteApp launch over the RAIL static channel.
    RailExecute(ExecutePdu),
    /// Queues a client-originated RAIL input event.
    Rail(RailInputEvent),
    /// Reports changed local system parameters over the RAIL static channel.
    RailSystemParameters(Vec<ironrdp_rail::pdu::ClientSystemParameter>),

    /// Applies the result of USB redirection work done off the session loop.
    #[cfg(feature = "usb")]
    Urbdrc(ironrdp_rdpeusb_native::UrbdrcEvent),
}

impl RdpInputEvent {
    /// Returns whether the event carries input from the local user, as opposed to session control.
    fn is_user_input(&self) -> bool {
        #[cfg(feature = "text-input")]
        if matches!(self, Self::CommitText(_)) {
            return true;
        }
        matches!(
            self,
            Self::FastPath(_)
                | Self::Touch(_)
                | Self::Pen(_)
                | Self::DismissHoveringTouchContact { .. }
                | Self::Rail(_)
        )
    }
}

/// Maximum number of ordinary input events retained while the session is unable to process them.
pub const RDP_INPUT_EVENT_QUEUE_CAPACITY: usize = 128;

/// Session state the client publishes for the host while it runs.
#[derive(Debug, Default)]
struct SessionStatus {
    auto_reconnect_cookie_available: AtomicBool,
    last_user_input_sent: std::sync::Mutex<Option<Instant>>,
    #[cfg(feature = "sound")]
    playback: Arc<crate::playback_state::PlaybackObservation>,
}

impl SessionStatus {
    fn set_auto_reconnect_cookie_available(&self, available: bool) {
        self.auto_reconnect_cookie_available.store(available, Ordering::Release);
    }

    fn record_user_input_sent(&self) {
        let mut last_user_input_sent = self
            .last_user_input_sent
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *last_user_input_sent = Some(Instant::now());
    }
}

/// Sends input to an [`RdpClient`] without allowing an unbounded queue to accumulate.
///
/// [`Self::request_close`] is independent of this bounded queue, so a host can always cancel a
/// connection attempt or active session even when ordinary input is backpressured.
#[derive(Clone, Debug)]
pub struct RdpInputSender {
    input_sender: mpsc::Sender<RdpInputEvent>,
    protocol_sender: Option<mpsc::Sender<RdpInputEvent>>,
    /// Unbounded queue for ordered protocol events that must not be dropped (clipboard, USB, PnP).
    #[cfg_attr(
        not(any(feature = "clipboard", feature = "usb", feature = "pnp")),
        expect(
            dead_code,
            reason = "ordered events are unavailable without the clipboard, usb or pnp feature"
        )
    )]
    clipboard_sender: mpsc::UnboundedSender<RdpInputEvent>,
    close_sender: watch::Sender<bool>,
    graceful_close_sender: watch::Sender<bool>,
    #[cfg(feature = "rdpdr")]
    rdpdr_drive_hotplug_available: Arc<AtomicBool>,
    session_status: Arc<SessionStatus>,
    #[cfg(feature = "usb")]
    runtime_usb: Arc<std::sync::Mutex<Option<Arc<ironrdp_rdpeusb_native::RuntimeUsbControl>>>>,
    #[cfg(all(windows, feature = "private-dvc-pipe"))]
    private_dvc: Option<PrivateDvcAccess>,
}

impl RdpInputSender {
    /// Creates a bounded input queue for integration tests.
    ///
    /// # Panics
    ///
    /// Panics if `capacity` is zero.
    pub fn channel(capacity: usize) -> (Self, mpsc::Receiver<RdpInputEvent>) {
        let (sender, receiver, _, _, _) = Self::channel_with_close_signal(capacity);
        (sender, receiver)
    }

    pub(crate) fn channel_with_close_signal(
        capacity: usize,
    ) -> (
        Self,
        mpsc::Receiver<RdpInputEvent>,
        mpsc::UnboundedReceiver<RdpInputEvent>,
        watch::Receiver<bool>,
        watch::Receiver<bool>,
    ) {
        let (input_sender, input_receiver) = mpsc::channel(capacity);
        let (clipboard_sender, clipboard_receiver) = mpsc::unbounded_channel();
        let (close_sender, close_receiver) = watch::channel(false);
        let (graceful_close_sender, graceful_close_receiver) = watch::channel(false);
        (
            Self {
                input_sender,
                protocol_sender: None,
                clipboard_sender,
                close_sender,
                graceful_close_sender,
                #[cfg(feature = "rdpdr")]
                rdpdr_drive_hotplug_available: Arc::new(AtomicBool::new(false)),
                session_status: Arc::default(),
                #[cfg(all(windows, feature = "private-dvc-pipe"))]
                private_dvc: None,
                #[cfg(feature = "usb")]
                runtime_usb: Arc::default(),
            },
            input_receiver,
            clipboard_receiver,
            close_receiver,
            graceful_close_receiver,
        )
    }

    fn protocol_sender(&self) -> &mpsc::Sender<RdpInputEvent> {
        self.protocol_sender.as_ref().unwrap_or(&self.input_sender)
    }

    fn sender_for(&self, event: &RdpInputEvent) -> &mpsc::Sender<RdpInputEvent> {
        if event.is_user_input() || matches!(event, RdpInputEvent::RailExecute(_)) {
            &self.input_sender
        } else {
            self.protocol_sender()
        }
    }

    /// Attempts to enqueue an event without blocking the calling thread.
    pub fn try_send(&self, event: RdpInputEvent) -> Result<(), mpsc::error::TrySendError<RdpInputEvent>> {
        self.sender_for(&event).try_send(event)
    }

    /// Reserves capacity for ordinary input without blocking.
    ///
    /// Callers that maintain local input state can reserve first, then update that state only after
    /// the input event is guaranteed to fit in the bounded queue.
    pub fn try_reserve(&self) -> Result<mpsc::Permit<'_, RdpInputEvent>, mpsc::error::TrySendError<()>> {
        self.input_sender.try_reserve()
    }

    /// Queues `event`, waiting for room in the bounded input queue.
    ///
    /// Returns `false` once the session has stopped reading input.
    #[cfg(feature = "entra-auth")]
    pub(crate) async fn send(&self, event: RdpInputEvent) -> bool {
        self.sender_for(&event).send(event).await.is_ok()
    }

    /// Queues a RemoteApp launch without allowing the ordinary input queue to grow unbounded.
    pub fn try_send_rail_execute(&self, execute: ExecutePdu) -> Result<(), mpsc::error::TrySendError<RdpInputEvent>> {
        self.input_sender.try_send(RdpInputEvent::RailExecute(execute))
    }

    /// Queues a client-originated RAIL input event.
    pub fn try_send_rail_input(&self, event: RailInputEvent) -> Result<(), mpsc::error::TrySendError<RdpInputEvent>> {
        self.input_sender.try_send(RdpInputEvent::Rail(event))
    }

    /// Queues one explicit location update and returns its bounded completion receiver.
    #[cfg(feature = "location")]
    pub fn try_send_location(
        &self,
        latitude: f64,
        longitude: f64,
        altitude: i32,
        timeout: Duration,
    ) -> Result<LocationDelivery, LocationQueueError> {
        let now = Instant::now();
        let deadline = now.checked_add(timeout).unwrap_or(now);
        let state = Arc::new(AtomicU8::new(LOCATION_REQUEST_PENDING));
        let (response, receiver) = std_mpsc::sync_channel(1);
        self.try_send(RdpInputEvent::Location(LocationRequest {
                latitude,
                longitude,
                altitude,
                deadline,
                state: Arc::clone(&state),
                response,
            }))
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => LocationQueueError::Full,
                mpsc::error::TrySendError::Closed(_) => LocationQueueError::Closed,
            })?;
        Ok(LocationDelivery {
            deadline,
            state,
            response: receiver,
        })
    }

    /// Enqueues a clipboard protocol message independently of ordinary bounded input.
    ///
    /// Clipboard messages form an ordered CLIPRDR transaction, so dropping one while applying
    /// backpressure to keyboard and pointer input can desynchronize the clipboard channel.
    #[cfg(feature = "clipboard")]
    pub fn send_clipboard(&self, message: ClipboardMessage) -> Result<(), mpsc::error::SendError<RdpInputEvent>> {
        self.clipboard_sender.send(RdpInputEvent::Clipboard(message))
    }

    /// Enqueues a USB redirection event independently of ordinary bounded input.
    ///
    /// Dropping a USB completion would leave the server-side driver waiting for its request forever.
    ///
    /// The queue stays bounded without a capacity: each completion answers a request this session
    /// loop already read from the server, so a stalled loop reads no new requests and the queue holds
    /// at most the requests in flight, which the backend caps per device (65536, zero-length requests
    /// included). The other events follow device plugs and channel closes.
    #[cfg(feature = "usb")]
    pub fn send_urbdrc(
        &self,
        event: ironrdp_rdpeusb_native::UrbdrcEvent,
    ) -> Result<(), mpsc::error::SendError<RdpInputEvent>> {
        self.clipboard_sender.send(RdpInputEvent::Urbdrc(event))
    }

    /// Enqueues a PnP I/O reply or channel close independently of ordinary bounded input.
    ///
    /// Dropping a reply would leave the server application's request pending forever, and dropping
    /// a close would leave a channel that violated the protocol open at the server.
    ///
    /// Replies answer requests this session loop already read from the server, so a stalled loop
    /// reads no new requests; custom events are the only messages a backend sends unprompted.
    #[cfg(feature = "pnp")]
    pub(crate) fn send_pnp(
        &self,
        request: ironrdp_rdpepnp::client::UplinkRequest,
    ) -> Result<(), mpsc::error::SendError<RdpInputEvent>> {
        self.clipboard_sender.send(RdpInputEvent::Pnp(request))
    }

    /// Requests immediate session cancellation, bypassing the bounded input queue.
    pub fn request_close(&self) {
        self.close_sender.send_replace(true);
        #[cfg(all(windows, feature = "private-dvc-pipe"))]
        if let Some(private_dvc) = &self.private_dvc {
            private_dvc.revoke();
        }
        #[cfg(feature = "usb")]
        self.revoke_runtime_usb_access();
    }

    /// Requests a graceful RDP shutdown after the connection becomes active.
    ///
    /// This bypasses the bounded input queue so a full queue cannot prevent the client from
    /// sending the RDP Shutdown Request PDU. Use [`request_close`](Self::request_close) to
    /// immediately cancel a connection attempt or active session instead.
    pub fn request_graceful_close(&self) {
        self.graceful_close_sender.send_replace(true);
        #[cfg(feature = "usb")]
        self.revoke_runtime_usb_access();
    }

    /// Returns this transport's explicit USB handle, if enabled and allowed by routing policy.
    /// Inventory and offers remain unavailable until login and URBDRC negotiation are complete.
    #[cfg(feature = "usb")]
    pub fn runtime_usb(&self) -> Option<Arc<ironrdp_rdpeusb_native::RuntimeUsbControl>> {
        let control = self.runtime_usb.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if *self.close_sender.borrow() || *self.graceful_close_sender.borrow() {
            return None;
        }
        control.clone()
    }

    #[cfg(feature = "usb")]
    fn revoke_runtime_usb_access(&self) {
        let control = self.runtime_usb.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
        if let Some(control) = control {
            control.revoke_access();
        }
    }

    #[cfg(feature = "usb")]
    fn replace_runtime_usb(&self, mut next: Option<Arc<ironrdp_rdpeusb_native::RuntimeUsbControl>>) {
        let previous = {
            let mut control = self.runtime_usb.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if *self.close_sender.borrow() || *self.graceful_close_sender.borrow() {
                control.take()
            } else {
                core::mem::replace(&mut *control, next.take())
            }
        };
        if let Some(previous) = previous {
            previous.disconnect();
        }
        if let Some(rejected) = next {
            rejected.disconnect();
        }
    }

    /// Returns whether the active session negotiated support for RDPDR drive hotplug.
    #[cfg(feature = "rdpdr")]
    pub fn rdpdr_drive_hotplug_available(&self) -> bool {
        self.rdpdr_drive_hotplug_available.load(Ordering::Acquire)
    }

    #[cfg(feature = "rdpdr")]
    fn set_rdpdr_drive_hotplug_available(&self, available: bool) {
        self.rdpdr_drive_hotplug_available.store(available, Ordering::Release);
    }

    /// Returns whether the client holds a Server Auto-Reconnect Cookie for the current session.
    ///
    /// The server supplies the cookie in a Save Session Info PDU. A successful automatic
    /// reconnection consumes it, as does a server rejection or a reconnection for a new desktop size.
    pub fn auto_reconnect_cookie_available(&self) -> bool {
        self.session_status
            .auto_reconnect_cookie_available
            .load(Ordering::Acquire)
    }

    /// Returns when keyboard, mouse, touch, pen, or RemoteApp input was last sent to the session.
    ///
    /// Synthetic keepalive input is not counted. Returns `None` until the first such input.
    pub fn last_user_input_sent(&self) -> Option<Instant> {
        *self
            .session_status
            .last_user_input_sent
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ResizeRequest {
    width: u16,
    height: u16,
    scale_factor: u32,
    physical_size: Option<(u32, u32)>,
    /// The complete monitor layout, for requests that carry more than a single monitor size.
    layout: Option<DisplayControlMonitorLayout>,
}

impl ResizeRequest {
    fn from_layout(layout: DisplayControlMonitorLayout) -> Self {
        let (width, height) = layout.desktop_size();
        Self {
            width: u16::try_from(width).unwrap_or(u16::MAX),
            height: u16::try_from(height).unwrap_or(u16::MAX),
            scale_factor: 100,
            physical_size: None,
            layout: Some(layout),
        }
    }

    /// Prepares the request for sending over Display Control.
    ///
    /// A layout request is first fitted to the server capabilities and replaced by the fitted
    /// layout, so the desktop size reported to RAIL and used on fallback is the one the server
    /// applies. A layout that cannot be fitted is returned as an error.
    fn prepare(&mut self, active_stage: &mut ActiveStage) -> Option<SessionResult<DvcMessageBatch>> {
        let Some(layout) = &self.layout else {
            return active_stage.prepare_resize(
                u32::from(self.width),
                u32::from(self.height),
                Some(self.scale_factor),
                self.physical_size,
            );
        };
        if let Some(capabilities) = active_stage.display_control_capabilities() {
            match layout.fit_to_capabilities(&capabilities) {
                Ok(fitted) => *self = Self::from_layout(fitted),
                Err(error) => return Some(Err(SessionError::encode(error))),
            }
        }
        active_stage.prepare_monitor_layout(self.layout.as_ref().expect("a layout request keeps its layout"))
    }

    /// The reconnection replacing this request when Display Control cannot apply it.
    ///
    /// A layout request advertises its monitors in the GCC Client Monitor Data block, which holds
    /// at most [`MONITOR_COUNT_MAX`] monitors: a larger layout is reduced with
    /// [`DisplayControlMonitorLayout::fit_to_capabilities`]. When no valid reduced layout exists,
    /// or the layout spans more than 32,766 pixels, the reconnection advertises no monitor data,
    /// like a plain resize: the server then creates a single monitor of the desktop size. Advertising no monitor data on a plain
    /// resize also means the next connection never pairs the new desktop size with a stale topology.
    fn reconnect_with_new_size(&self, reason: DisplayResizeFallbackReason) -> RdpControlFlow {
        let layout = self.layout.as_ref().and_then(|layout| {
            if layout.monitors().len() <= MONITOR_COUNT_MAX {
                return Some(layout.clone());
            }
            let gcc_limits = DisplayControlCapabilities::new(
                u32::try_from(MONITOR_COUNT_MAX).expect("MONITOR_COUNT_MAX fits in u32"),
                8192,
                8192,
            )
            .expect("GCC monitor limits are valid Display Control capabilities");
            layout
                .fit_to_capabilities(&gcc_limits)
                .inspect_err(|error| {
                    warn!(%error, "Reconnecting without monitor data: the layout does not fit GCC monitor data");
                })
                .ok()
        });
        // MS-RDPBCGR 2.2.1.3.6: the advertised monitors span at most 32,766 pixels each way.
        let layout = layout.filter(|layout| {
            let (width, height) = layout.desktop_size();
            let fits = width <= MAX_VIRTUAL_DESKTOP_DIMENSION && height <= MAX_VIRTUAL_DESKTOP_DIMENSION;
            if !fits {
                warn!(
                    width,
                    height, "Reconnecting without monitor data: the layout exceeds the virtual desktop limit"
                );
            }
            fits
        });

        let (width, height) = match &layout {
            Some(layout) => layout.desktop_size(),
            // Without monitor data the server creates a single monitor of the desktop size.
            None => MonitorLayoutEntry::adjust_display_size(u32::from(self.width), u32::from(self.height)),
        };
        let (width, height) = (
            u16::try_from(width).unwrap_or(u16::MAX),
            u16::try_from(height).unwrap_or(u16::MAX),
        );
        let monitor_layout = layout.map(|layout| ClientMonitorData {
            monitors: layout
                .monitors()
                .iter()
                .map(|monitor| {
                    let (left, top) = monitor.position().unwrap_or_default();
                    let (width, height) = monitor.dimensions();
                    let width = i32::try_from(width).unwrap_or(i32::MAX);
                    let height = i32::try_from(height).unwrap_or(i32::MAX);
                    Monitor {
                        left,
                        top,
                        right: left.saturating_add(width).saturating_sub(1),
                        bottom: top.saturating_add(height).saturating_sub(1),
                        flags: if monitor.is_primary() {
                            MonitorFlags::PRIMARY
                        } else {
                            MonitorFlags::empty()
                        },
                    }
                })
                .collect(),
        });

        RdpControlFlow::ReconnectWithNewSize {
            width,
            height,
            monitor_layout,
            reason,
        }
    }
}

struct TimedResizeRequest {
    request: ResizeRequest,
    deadline: tokio::time::Instant,
}

const DISPLAY_CONTROL_READY_TIMEOUT: Duration = Duration::from_secs(20);
const READ_WATCHDOG_IDLE_SECS: u64 = 20;
const READ_WATCHDOG_PROBE_GRACE_SECS: u64 = 12;

/// The largest virtual desktop width or height the GCC Client Monitor Data block may describe.
const MAX_VIRTUAL_DESKTOP_DIMENSION: u32 = 32_766;

#[derive(Default)]
struct ResizeQueue {
    in_flight: Option<TimedResizeRequest>,
    pending: Option<TimedResizeRequest>,
}

impl ResizeQueue {
    fn deadline(&self) -> Option<tokio::time::Instant> {
        match (self.in_flight.as_ref(), self.pending.as_ref()) {
            (Some(in_flight), Some(pending)) => Some(core::cmp::min(in_flight.deadline, pending.deadline)),
            (Some(in_flight), None) => Some(in_flight.deadline),
            (None, Some(pending)) => Some(pending.deadline),
            (None, None) => None,
        }
    }

    fn defer(&mut self, request: ResizeRequest) {
        self.pending = Some(TimedResizeRequest {
            request,
            deadline: tokio::time::Instant::now() + DISPLAY_CONTROL_READY_TIMEOUT,
        });
    }

    fn mark_in_flight(&mut self, request: ResizeRequest) {
        self.in_flight = Some(TimedResizeRequest {
            request,
            deadline: tokio::time::Instant::now() + DISPLAY_CONTROL_READY_TIMEOUT,
        });
    }

    fn completed(&mut self) {
        self.in_flight = None;
    }

    fn complete_graphics_resize(&mut self, size: (u16, u16), size_changed: bool) -> Option<ResizeRequest> {
        let in_flight = self.in_flight.as_ref()?;
        if !size_changed && (in_flight.request.width, in_flight.request.height) != size {
            return None;
        }
        self.in_flight.take().map(|pending| pending.request)
    }

    fn timed_out_request(&self, now: tokio::time::Instant) -> Option<(ResizeRequest, DisplayResizeFallbackReason)> {
        if let Some(in_flight) = self.in_flight.as_ref()
            && now >= in_flight.deadline
        {
            return Some((
                self.pending
                    .as_ref()
                    .map_or_else(|| in_flight.request.clone(), |pending| pending.request.clone()),
                DisplayResizeFallbackReason::ReactivationTimedOut,
            ));
        }

        self.pending
            .as_ref()
            .filter(|pending| now >= pending.deadline)
            .map(|pending| {
                (
                    pending.request.clone(),
                    DisplayResizeFallbackReason::CapabilitiesTimedOut,
                )
            })
    }
}

// ── RdpClient ─────────────────────────────────────────────────────────────────

pub struct RdpClient {
    config: Config,
    output_event_sender: crate::output_channel::OutputEventSender,
    input_event_sender: RdpInputSender,
    input_event_receiver: mpsc::Receiver<RdpInputEvent>,
    protocol_event_receiver: mpsc::Receiver<RdpInputEvent>,
    clipboard_event_receiver: mpsc::UnboundedReceiver<RdpInputEvent>,
    close_receiver: watch::Receiver<bool>,
    graceful_close_receiver: watch::Receiver<bool>,
    auto_reconnect_maximum_attempts: Option<u32>,
    #[cfg(all(windows, feature = "private-dvc-pipe"))]
    private_dvc: Option<private_dvc::PrivateDvcOwner>,
    cloud_stream: Option<(Box<dyn AsyncReadWrite + Unpin + Send + Sync>, SocketAddr)>,
    #[cfg(feature = "rustls")]
    trusted_rdcleanpath: Option<TrustedRdCleanPath>,
    resize_reconnect: bool,
    force_slow_path_input: bool,
    desktop_update_enabled: bool,
    #[cfg(feature = "clipboard")]
    cliprdr_backend_factory: Option<Box<dyn CliprdrBackendFactory + Send>>,
    #[cfg(feature = "rdpdr")]
    rdpdr_backend_factory: Option<Box<dyn RdpdrBackendFactory + Send>>,
}

#[cfg(all(windows, feature = "smartcard-logon"))]
pub use ironrdp_mstsgu::GwSmartCardCredentials as WindowsSmartCardCredentials;

impl RdpClient {
    #[cfg(all(windows, feature = "smartcard-logon"))]
    pub fn with_windows_smart_card(
        mut self,
        card: WindowsSmartCardCredentials,
        use_at_gateway: bool,
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(
            self.config.connector.enable_credssp
                && self.config.channels.rdpdr.enabled
                && self.config.channels.rdpdr.smartcard
                && card.private_key.is_none()
                && !card.pin.is_empty()
                && card.container_name.as_ref().is_some_and(|name| !name.is_empty())
                && card.csp_name.as_deref() == Some("Microsoft Smart Card Key Storage Provider"),
            "Windows smart-card authentication requires CredSSP, reader redirection and a native card container"
        );
        anyhow::ensure!(
            !use_at_gateway || matches!(&self.config.transport, Transport::Gateway(_)),
            "Windows smart-card authentication at the gateway requires the HTTP transport"
        );
        if self.config.kerberos_config.is_none() {
            self.config.kerberos_config = Some(
                ironrdp_connector::credssp::KerberosConfig::new_with_kdc_url(
                    None, self.config.connector.client_name.clone(),
                )?,
            );
        }
        self.config.connector.credentials = ironrdp_connector::Credentials::SmartCard {
            pin: card.pin.clone(),
            config: Some(ironrdp_connector::SmartCardIdentity {
                certificate: card.certificate.clone(),
                reader_name: card.reader_name.clone(),
                container_name: card.container_name.clone().unwrap_or_default(),
                csp_name: card.csp_name.clone().unwrap_or_default(),
                private_key: Vec::new(),
            }),
        };
        if use_at_gateway {
            self.config.gateway_smart_card = Some(card);
        }
        Ok(self)
    }

    /// Use a separately authorized Windows smart card for the configured HTTP RD Gateway.
    ///
    /// The endpoint must match the application grant exactly. This does not replace the
    /// RDP target's credentials, change transport, or add a password fallback.
    #[cfg(all(windows, feature = "smartcard-logon"))]
    pub fn with_windows_gateway_smart_card(
        mut self,
        expected_gateway_endpoint: &str,
        card: WindowsSmartCardCredentials,
    ) -> anyhow::Result<Self> {
        let Transport::Gateway(gateway) = &self.config.transport else {
            anyhow::bail!("Windows smart-card gateway authentication requires the HTTP transport");
        };
        anyhow::ensure!(
            !expected_gateway_endpoint.is_empty() && gateway.endpoint == expected_gateway_endpoint,
            "Windows smart-card gateway authorization does not match the configured endpoint"
        );
        anyhow::ensure!(
            gateway.password.is_empty()
                && (gateway.username.is_empty() || gateway.username.eq_ignore_ascii_case(&card.username)),
            "Windows smart-card gateway credentials are incompatible with the configured gateway account"
        );
        anyhow::ensure!(
            self.config.gateway_smart_card.is_none()
                && card.private_key.is_none()
                && !card.username.trim().is_empty()
                && !card.certificate.is_empty()
                && !card.reader_name.is_empty()
                && !card.pin.is_empty()
                && card.pin.encode_utf16().count() <= 128
                && !card.pin.chars().any(char::is_control)
                && card.container_name.as_ref().is_some_and(|name| !name.is_empty())
                && card.csp_name.as_deref() == Some("Microsoft Smart Card Key Storage Provider"),
            "Windows smart-card gateway authentication requires a distinct native card grant"
        );
        self.config.gateway_smart_card = Some(card);
        Ok(self)
    }

    pub fn new(config: Config, output_event_sender: crate::output_channel::OutputEventSender) -> Self {
        let (
            mut input_event_sender,
            input_event_receiver,
            clipboard_event_receiver,
            close_receiver,
            graceful_close_receiver,
        ) = RdpInputSender::channel_with_close_signal(RDP_INPUT_EVENT_QUEUE_CAPACITY);
        let (protocol_sender, protocol_event_receiver) = mpsc::channel(RDP_INPUT_EVENT_QUEUE_CAPACITY);
        input_event_sender.protocol_sender = Some(protocol_sender);
        Self {
            config,
            output_event_sender,
            input_event_sender,
            input_event_receiver,
            protocol_event_receiver,
            clipboard_event_receiver,
            close_receiver,
            graceful_close_receiver,
            auto_reconnect_maximum_attempts: None,
            #[cfg(all(windows, feature = "private-dvc-pipe"))]
            private_dvc: None,
            cloud_stream: None,
            #[cfg(feature = "rustls")]
            trusted_rdcleanpath: None,
            resize_reconnect: true,
            force_slow_path_input: false,
            desktop_update_enabled: false,
            #[cfg(feature = "clipboard")]
            cliprdr_backend_factory: None,
            #[cfg(feature = "rdpdr")]
            rdpdr_backend_factory: None,
        }
    }

    /// Attach one broker-established WSS tunnel which is already carrying an RDP byte stream.
    ///
    /// The caller must authenticate the WSS broker and independently obtain the target
    /// from verified connection metadata. The WebSocket peer does not establish target identity.
    /// The nested RDP TLS exchange uses the configured target's DNS name and strict root validation.
    #[cfg(feature = "rustls")]
    pub fn with_preverified_cloud_socket(
        self,
        target: &crate::config::Destination,
        socket: tokio_tungstenite::WebSocketStream<ironrdp_tls::TlsStream<TcpStream>>,
    ) -> anyhow::Result<Self> {
        #[cfg(feature = "entra-auth")]
        anyhow::ensure!(
            self.config.entra_auth.is_none(),
            "an Entra configuration requires the explicit cloud Entra route"
        );
        self.attach_verified_cloud_socket(target, socket)
    }

    /// Use the typed PoP session installed by the caller with ConfigBuilder::with_entra_auth.
    /// Its named RDP resource must exactly match the independently verified nested TLS target.
    #[cfg(all(feature = "rustls", feature = "entra-auth"))]
    pub fn with_preverified_cloud_entra_socket(
        self,
        target: &crate::config::Destination,
        socket: tokio_tungstenite::WebSocketStream<ironrdp_tls::TlsStream<TcpStream>>,
    ) -> anyhow::Result<Self> {
        self.validate_cloud_entra_target(target)?;
        self.attach_verified_cloud_socket(target, socket)
    }

    #[cfg(all(feature = "rustls", feature = "entra-auth"))]
    fn validate_cloud_entra_target(&self, target: &crate::config::Destination) -> anyhow::Result<()> {
        let auth = self.config.entra_auth.as_ref().ok_or_else(|| anyhow::anyhow!("cloud RDP requires an explicit Entra session"))?;
        let resource = crate::entra::RdpResource::HostName(target.name().to_owned()).uri()?;
        anyhow::ensure!(
            &self.config.destination == target && !auth.is_expired() && auth.resource_uri() == resource,
            "cloud Entra session does not authorize the verified RDP host"
        );
        Ok(())
    }

    #[cfg(feature = "rustls")]
    fn attach_verified_cloud_socket(
        self,
        target: &crate::config::Destination,
        socket: tokio_tungstenite::WebSocketStream<ironrdp_tls::TlsStream<TcpStream>>,
    ) -> anyhow::Result<Self> {
        let local_addr = socket.get_ref().get_ref().0.local_addr()?;
        self.with_cloud_rdp_stream(target, crate::ws::binary_websocket_compat(socket), local_addr)
    }

    #[cfg(feature = "rustls")]
    fn with_cloud_rdp_stream(
        mut self,
        target: &crate::config::Destination,
        stream: impl AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static,
        local_addr: SocketAddr,
    ) -> anyhow::Result<Self> {
        #[cfg(feature = "entra-auth")]
        anyhow::ensure!(!self.config.channels.interactive_entra_auth, "cloud RDP forbids interactive authentication fallback");
        let host = target.name();
        let connector = &self.config.connector;
        anyhow::ensure!(
            &self.config.destination == target
                && target.port() != 0
                && host.contains('.')
                && host.is_ascii()
                && matches!(url::Host::parse(host), Ok(url::Host::Domain(ref domain)) if domain == host)
                && host.split('.').all(|label| !label.is_empty()
                    && label.as_bytes()[0].is_ascii_alphanumeric()
                    && label.as_bytes()[label.len() - 1].is_ascii_alphanumeric()
                    && label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')),
            "cloud RDP endpoint does not match the verified DNS target"
        );
        anyhow::ensure!(
            self.cloud_stream.is_none()
                && matches!(self.config.transport, Transport::Direct)
                && self.config.certificate_validation() == ironrdp_tls::CertificateValidation::Strict
                && self.config.certificate_validation_callback().is_none()
                && self.config.redirection.is_none()
                && !self.config.remote_guard_mode.is_enabled()
                && connector.enable_tls
                && !connector.enable_credssp
                && !connector.enable_standard_rdp_security
                && !connector.autologon
                && connector.domain.as_ref().is_none_or(String::is_empty)
                && matches!(&connector.credentials,
                    ironrdp_connector::Credentials::UsernamePassword { username, password }
                        if username.is_empty() && password.is_empty()),
            "cloud RDP requires strict nested TLS and credential-free configuration"
        );
        #[cfg(feature = "vmconnect")]
        anyhow::ensure!(self.config.vm_id().is_none(), "cloud RDP cannot use VMConnect");
        self.config.disable_server_redirection = true;
        #[cfg(feature = "rustls")]
        anyhow::ensure!(self.trusted_rdcleanpath.is_none(), "cloud RDP cannot share an RD Clean Path route");
        self.cloud_stream = Some((Box::new(stream), local_addr));
        Ok(self)
    }

    /// Use a one-shot RD Clean Path route operated by an explicitly trusted proxy.
    ///
    /// The proxy terminates target TLS and can observe application traffic. Provision
    /// the exact target leaf DER separately. A matching relay claim does not prove that
    /// the proxy established target TLS. Supply a proxy token issued for this proxy and target.
    #[cfg(feature = "rustls")]
    pub fn with_trusted_rdcleanpath(
        mut self,
        policy: crate::rdcleanpath_probe::ProbePolicy,
        proxy_token: zeroize::Zeroizing<String>,
    ) -> anyhow::Result<Self> {
        let config = &self.config;
        anyhow::ensure!(
            self.cloud_stream.is_none()
                && self.trusted_rdcleanpath.is_none()
                && matches!(config.transport, Transport::Direct)
                && &config.destination == policy.target()
                && config.redirection.is_none()
                && config.load_balance_info.is_none()
                && config.connector.request_data.is_none()
                && config.certificate_validation() == ironrdp_tls::CertificateValidation::Strict
                && config.certificate_validation_callback().is_none()
                && config.connector.enable_tls && config.connector.enable_credssp
                && !config.connector.enable_standard_rdp_security && !config.connector.autologon
                && !config.remote_guard_mode.is_enabled(),
            "RD Clean Path requires the configured target, strict WSS and CredSSP"
        );
        #[cfg(feature = "entra-auth")]
        anyhow::ensure!(
            config.entra_auth.is_none() && !config.channels.interactive_entra_auth,
            "RD Clean Path does not support Entra credentials"
        );
        #[cfg(feature = "vmconnect")]
        anyhow::ensure!(config.vm_id().is_none(), "RD Clean Path does not support VMConnect");
        #[cfg(all(windows, feature = "vmconnect"))]
        anyhow::ensure!(!config.restricted_admin, "RD Clean Path does not support Restricted Admin");
        anyhow::ensure!(
            (1..=16 * 1024).contains(&proxy_token.len())
                && proxy_token.bytes().all(|byte| byte.is_ascii_graphic()),
            "RD Clean Path requires a bounded opaque proxy token"
        );
        self.config.disable_server_redirection = true;
        self.trusted_rdcleanpath = Some(TrustedRdCleanPath { policy, proxy_token });
        Ok(self)
    }

    /// Forces legacy input PDUs even if the server supports Fast-Path.
    #[must_use]
    pub fn with_slow_path_input(mut self, enabled: bool) -> Self {
        self.force_slow_path_input = enabled;
        self
    }

    /// Supplies a CLIPRDR backend whose owner remains on the embedding application's event-loop
    /// thread for the lifetime of this client.
    #[cfg(feature = "clipboard")]
    #[must_use]
    pub fn with_cliprdr_backend_factory(mut self, factory: Box<dyn CliprdrBackendFactory + Send>) -> Self {
        self.cliprdr_backend_factory = Some(factory);
        self
    }

    /// Supplies a factory that creates a new RDPDR backend and drive set for every connection attempt.
    ///
    /// RDPDR is attached only when it is enabled and the product contains at least one filesystem device.
    #[cfg(feature = "rdpdr")]
    #[must_use]
    pub fn with_rdpdr_backend_factory(mut self, factory: Box<dyn RdpdrBackendFactory + Send>) -> Self {
        self.rdpdr_backend_factory = Some(factory);
        self
    }

    /// Return a clone of the input-event sender for injecting keyboard, mouse, and clipboard
    /// events from the GUI thread.
    pub fn input_sender(&self) -> RdpInputSender {
        self.input_event_sender.clone()
    }

    /// Enables automatic reconnection after an active-session interruption.
    ///
    /// A reconnect is attempted only when the server has supplied an auto-reconnect cookie.
    /// A value of zero disables retries.
    #[must_use]
    pub fn with_auto_reconnect(mut self, maximum_attempts: u32) -> Self {
        self.auto_reconnect_maximum_attempts = Some(maximum_attempts);
        self
    }

    /// Keep the current desktop size when Display Control cannot apply a resize.
    #[must_use]
    pub fn with_in_place_resize_only(mut self) -> Self {
        self.resize_reconnect = false;
        self
    }

    /// Delivers tightly packed dirty regions ([`RdpOutputEvent::DesktopUpdate`]) instead of full
    /// [`RdpOutputEvent::Image`] snapshots.
    ///
    /// The first update for each framebuffer extent covers the full framebuffer.
    /// Every event, including [`RdpOutputEvent::DesktopUpdate`], is delivered through the same
    /// output channel used for [`RdpOutputEvent::Connected`] and all other events, so relative
    /// ordering between them is preserved.
    #[must_use]
    pub fn with_desktop_updates(mut self) -> Self {
        self.desktop_update_enabled = true;
        self
    }

    pub async fn run(mut self) {
        #[cfg(all(windows, feature = "private-dvc-pipe"))]
        if self.private_dvc.is_some() && !self.private_dvc_config_supported() {
            let _ = self.output_event_sender.send(RdpOutputEvent::ConnectionFailure(
                ironrdp_connector::general_err!("private DVC configuration changed before connect")
            )).await;
            return;
        }

        if *self.close_receiver.borrow_and_update() {
            self.emit_user_initiated_termination();
            return;
        }

        #[cfg(all(windows, feature = "vmconnect"))]
        if self.config.restricted_admin {
            self.resize_reconnect = false;
            if self.auto_reconnect_maximum_attempts.is_some() {
                let _ = self.output_event_sender.send(RdpOutputEvent::ConnectionFailure(
                    ironrdp_connector::general_err!("Restricted Admin cannot automatically reconnect")
                )).await;
                return;
            }
        }

        if self.config.remote_guard_mode.is_enabled() && self.auto_reconnect_maximum_attempts.is_some() {
            let _ = self
                .output_event_sender
                .send(RdpOutputEvent::ConnectionFailure(ironrdp_connector::general_err!(
                    "remote credential guard does not support automatic reconnection"
                )))
                .await;
            return;
        }

        // ── Clipboard initialisation (compile-time gated) ─────────────────────
        //
        // On Windows the WinClipboard object must outlive the entire connection loop, so we
        // keep it alive via `_win_clipboard`; the same goes for LinuxClipboard and
        // `_linux_clipboard`. Elsewhere a StubClipboard backend is used and its ownership can be
        // released immediately after the factory is extracted.
        #[cfg(all(windows, feature = "clipboard"))]
        #[expect(
            clippy::collection_is_never_read,
            reason = "binding owns the Windows clipboard so it stays alive for the connection's lifetime"
        )]
        let _win_clipboard;
        #[cfg(all(target_os = "linux", feature = "clipboard"))]
        #[expect(
            clippy::collection_is_never_read,
            reason = "binding owns the Linux clipboard so it stays alive for the connection's lifetime"
        )]
        let mut _linux_clipboard = None;

        #[cfg(feature = "clipboard")]
        let cliprdr_factory: Option<Box<dyn CliprdrBackendFactory + Send>>;

        #[cfg(feature = "clipboard")]
        {
            let host_factory = self.cliprdr_backend_factory.take();
            match (self.config.channels.clipboard, host_factory) {
                (ClipboardType::Enable, Some(factory)) => {
                    cliprdr_factory = Some(factory);
                    #[cfg(windows)]
                    {
                        _win_clipboard = None;
                    }
                }
                (ClipboardType::Disable, _) => {
                    cliprdr_factory = None;
                    #[cfg(windows)]
                    {
                        _win_clipboard = None;
                    }
                }
                (ClipboardType::Stub, _) => {
                    use ironrdp_cliprdr_native::StubClipboard;
                    let stub = StubClipboard::new();
                    cliprdr_factory = Some(stub.backend_factory());
                    #[cfg(windows)]
                    {
                        _win_clipboard = None;
                    }
                }
                (ClipboardType::Enable, None) => {
                    #[cfg(windows)]
                    {
                        use crate::clipboard::ClientClipboardMessageProxy;
                        use ironrdp_cliprdr_native::WinClipboard;
                        match WinClipboard::with_file_transfer(
                            ClientClipboardMessageProxy::new(self.input_event_sender.clone()),
                            self.config.channels.clipboard_policy.files,
                        ) {
                            Ok(win_cb) => {
                                cliprdr_factory = Some(win_cb.backend_factory());
                                _win_clipboard = Some(win_cb);
                            }
                            Err(e) => {
                                warn!(%e, "OS clipboard unavailable; clipboard redirection is off for this session");
                                cliprdr_factory = None;
                                _win_clipboard = None;
                            }
                        }
                    }

                    #[cfg(target_os = "linux")]
                    {
                        use crate::clipboard::ClientClipboardMessageProxy;
                        use ironrdp_cliprdr_native::LinuxClipboard;
                        match LinuxClipboard::with_file_transfer(
                            ClientClipboardMessageProxy::new(self.input_event_sender.clone()),
                            self.config.channels.clipboard_policy.files,
                        ) {
                            Ok(clipboard) => {
                                cliprdr_factory = Some(clipboard.backend_factory());
                                _linux_clipboard = Some(clipboard);
                            }
                            Err(error) => {
                                // Without a desktop clipboard there is nothing to bridge, and the
                                // session is still useful, so this is not a connection failure.
                                warn!(%error, "OS clipboard unavailable; clipboard redirection is off for this session");
                                cliprdr_factory = None;
                            }
                        }
                    }

                    #[cfg(not(any(windows, target_os = "linux")))]
                    {
                        use ironrdp_cliprdr_native::StubClipboard;
                        let stub = StubClipboard::new();
                        cliprdr_factory = Some(stub.backend_factory());
                    }
                }
            }
        }

        // Resolve the per-connection cliprdr factory reference once.  `Option<&dyn …>` is `Copy`,
        // so it can be threaded into every connect attempt across reconnects.
        #[cfg(feature = "clipboard")]
        let cliprdr_factory: CliprdrFactoryRef<'_> = cliprdr_factory.as_deref();
        #[cfg(not(feature = "clipboard"))]
        let cliprdr_factory: CliprdrFactoryRef<'_> = core::marker::PhantomData;
        #[cfg(feature = "rdpdr")]
        let rdpdr_factory = self.rdpdr_backend_factory.take();
        #[cfg(feature = "rdpdr")]
        let rdpdr_factory: RdpdrFactoryRef<'_> = rdpdr_factory.as_deref();
        #[cfg(not(feature = "rdpdr"))]
        let rdpdr_factory: RdpdrFactoryRef<'_> = core::marker::PhantomData;

        // ── Connection + session loop ─────────────────────────────────────────
        let cloud_session = self.cloud_stream.is_some();
        #[cfg(feature = "rustls")]
        let trusted_rdcleanpath_session = self.trusted_rdcleanpath.is_some();
        #[cfg(not(feature = "rustls"))]
        let trusted_rdcleanpath_session = false;
        if cloud_session || trusted_rdcleanpath_session {
            self.resize_reconnect = false;
            self.auto_reconnect_maximum_attempts = None;
        }
        let auto_reconnect_policy = self.auto_reconnect_maximum_attempts.map(AutoReconnectPolicy::new);
        let mut auto_reconnect_cookie = None;
        let mut reconnect_attempt = 0;
        let mut cookie_fallback_used = false;
        let mut server_redirections = 0;

        loop {
            if *self.close_receiver.borrow_and_update() {
                self.emit_user_initiated_termination();
                break;
            }
            #[cfg(feature = "sound")]
            self.input_event_sender.session_status.playback.reset();

            let reconnect_cookie = (reconnect_attempt != 0 && !cookie_fallback_used)
                .then_some(auto_reconnect_cookie.as_ref())
                .flatten();
            #[cfg(feature = "telemetry")]
            let connection_started = Instant::now();
            let (connection_outcome, framed, udp_tunnel) = match &self.config.transport {
                Transport::Direct => match Box::pin(cancelable_operation(
                    async {
                        #[cfg(feature = "rustls")]
                        if trusted_rdcleanpath_session {
                            let route = self.trusted_rdcleanpath.take().ok_or_else(||
                                ironrdp_connector::general_err!("RD Clean Path route already consumed")
                            )?;
                            return connect_trusted_rdcleanpath(
                                &self.config, route,
                                (&self.input_event_sender, &self.output_event_sender),
                                cliprdr_factory, rdpdr_factory,
                            ).await;
                        }
                        if cloud_session {
                            let (stream, local_addr) = self.cloud_stream.take().ok_or_else(||
                                ironrdp_connector::general_err!("cloud RDP transport has already been consumed")
                            )?;
                            report_connection_stage(&self.output_event_sender,
                                ConnectionStage::Target(ConnectionRoute::Proxy)).await?;
                            let connector = build_connector(
                                &self.config, local_addr,
                                (&self.input_event_sender, &self.output_event_sender),
                                cliprdr_factory, rdpdr_factory, RdpdrDevicePolicy::ALLOW_ALL,
                                true, false, None,
                            )?;
                            let framed = ironrdp_tokio::TokioFramed::new(stream);
                            Box::pin(security_upgrade_and_finalize(
                                framed, connector, &self.config, &self.output_event_sender, None,
                            )).await
                        } else {
                            connect_direct(
                                &self.config,
                                &self.input_event_sender,
                                &self.output_event_sender,
                                cliprdr_factory,
                                rdpdr_factory,
                                reconnect_cookie,
                            ).await
                        }
                    },
                    &mut self.close_receiver,
                ))
                .await
                {
                    Some(Ok(result)) => result,
                    Some(Err(error)) => {
                        if is_retryable_connection_error(&error) && self
                            .try_auto_reconnect(
                                auto_reconnect_policy,
                                &mut reconnect_attempt,
                                auto_reconnect_cookie.as_ref(),
                            )
                            .await
                        {
                            continue;
                        }
                        if !self.send_output_event(RdpOutputEvent::ConnectionFailure(error)).await {
                            self.emit_user_initiated_termination();
                        }
                        break;
                    }
                    None => {
                        self.emit_user_initiated_termination();
                        break;
                    }
                },

                #[cfg(feature = "gateway")]
                Transport::Gateway(gw) | Transport::GatewayRpch(gw) => {
                    let gw = gw.clone();
                    let use_rpch = matches!(&self.config.transport, Transport::GatewayRpch(_));
                    let direct_config = gw.prefer_direct.then(|| self.config.clone());
                    let gateway_connect = async {
                        let route = if use_rpch { ConnectionRoute::GatewayRpch } else { ConnectionRoute::GatewayHttp };
                        report_connection_stage(&self.output_event_sender, ConnectionStage::Gateway(route)).await?;
                        if use_rpch {
                            connect_gateway_rpch(
                                &self.config,
                                &gw,
                                &self.input_event_sender,
                                &self.output_event_sender,
                                cliprdr_factory,
                                rdpdr_factory,
                                reconnect_cookie,
                            )
                            .await
                        } else {
                            connect_gateway(
                                &mut self.config,
                                &gw,
                                &self.input_event_sender,
                                &self.output_event_sender,
                                cliprdr_factory,
                                rdpdr_factory,
                                reconnect_cookie,
                            )
                            .await
                        }
                    };
                    let connect_result = if let Some(direct_config) = &direct_config {
                        Box::pin(connect_preferring_direct(
                            &mut self.close_receiver,
                            direct_config.tcp_connect_attempt_timeout.unwrap_or(Duration::from_secs(15)),
                            tcp_connect_destination(direct_config),
                            |socket| connect_direct_on_socket(
                                direct_config,
                                socket,
                                &self.input_event_sender,
                                &self.output_event_sender,
                                cliprdr_factory,
                                rdpdr_factory,
                                reconnect_cookie,
                            ),
                            || gateway_connect,
                        ))
                        .await
                    } else {
                        Box::pin(cancelable_operation(gateway_connect, &mut self.close_receiver)).await
                    };

                    match connect_result {
                        Some(Ok(result)) => result,
                        Some(Err(error)) => {
                            if is_retryable_connection_error(&error) && self
                                .try_auto_reconnect(
                                    auto_reconnect_policy,
                                    &mut reconnect_attempt,
                                    auto_reconnect_cookie.as_ref(),
                                )
                                .await
                            {
                                continue;
                            }
                            if !self.send_output_event(RdpOutputEvent::ConnectionFailure(error)).await {
                                self.emit_user_initiated_termination();
                            }
                            break;
                        }
                        None => {
                            self.emit_user_initiated_termination();
                            break;
                        }
                    }
                }

                Transport::RDCleanPath(rdcp) => match Box::pin(cancelable_operation(
                    connect_rdcleanpath_transport(
                        &self.config,
                        rdcp,
                        &self.input_event_sender,
                        &self.output_event_sender,
                        cliprdr_factory,
                        rdpdr_factory,
                        reconnect_cookie,
                    ),
                    &mut self.close_receiver,
                ))
                .await
                {
                    Some(Ok(result)) => result,
                    Some(Err(error)) => {
                        if is_retryable_connection_error(&error) && self
                            .try_auto_reconnect(
                                auto_reconnect_policy,
                                &mut reconnect_attempt,
                                auto_reconnect_cookie.as_ref(),
                            )
                            .await
                        {
                            continue;
                        }
                        if !self.send_output_event(RdpOutputEvent::ConnectionFailure(error)).await {
                            self.emit_user_initiated_termination();
                        }
                        break;
                    }
                    None => {
                        self.emit_user_initiated_termination();
                        break;
                    }
                },

                #[cfg(windows)]
                Transport::NamedPipe { path } => match Box::pin(cancelable_operation(
                    connect_named_pipe(
                        &self.config,
                        path,
                        &self.input_event_sender,
                        &self.output_event_sender,
                        cliprdr_factory,
                        rdpdr_factory,
                        reconnect_cookie,
                    ),
                    &mut self.close_receiver,
                ))
                .await
                {
                    Some(Ok(result)) => result,
                    Some(Err(error)) => {
                        if is_retryable_connection_error(&error) && self
                            .try_auto_reconnect(
                                auto_reconnect_policy,
                                &mut reconnect_attempt,
                                auto_reconnect_cookie.as_ref(),
                            )
                            .await
                        {
                            continue;
                        }
                        if !self.send_output_event(RdpOutputEvent::ConnectionFailure(error)).await {
                            self.emit_user_initiated_termination();
                        }
                        break;
                    }
                    None => {
                        self.emit_user_initiated_termination();
                        break;
                    }
                },
            };

            let connection_result = match connection_outcome {
                ConnectionOutcome::Connected(connection_result) => connection_result,
                ConnectionOutcome::Redirected(redirection) => {
                    // The redirecting server is done with this connection.
                    drop((framed, udp_tunnel));
                    match self
                        .follow_server_redirection(&redirection, &mut server_redirections)
                        .await
                    {
                        Ok(true) => {
                            // The target is a new connection, not a resumption of the redirecting one.
                            auto_reconnect_cookie = None;
                            self.input_event_sender
                                .session_status
                                .set_auto_reconnect_cookie_available(false);
                            reconnect_attempt = 0;
                            continue;
                        }
                        Ok(false) => {}
                        Err(error) => {
                            if !self.send_output_event(RdpOutputEvent::ConnectionFailure(error)).await {
                                self.emit_user_initiated_termination();
                            }
                        }
                    }
                    break;
                }
            };

            if !self
                .send_output_event(RdpOutputEvent::ServerInputFlags(connection_result.input_flags))
                .await
            {
                self.emit_user_initiated_termination();
                break;
            }
            if reconnect_attempt == 0 {
                if let Some(monitor_layout) = connection_result.monitor_layout.as_ref()
                    && !self
                        .send_output_event(RdpOutputEvent::MonitorLayout(monitor_layout.monitors.clone()))
                        .await
                {
                    self.emit_user_initiated_termination();
                    break;
                }
                if !self.send_output_event(RdpOutputEvent::Connected).await {
                    self.emit_user_initiated_termination();
                    break;
                }
            }

            let rail_execute = if reconnect_attempt == 0 {
                self.config.rail_initial_execute.clone()
            } else {
                None
            };
            let outcome = active_session(
                framed,
                connection_result,
                udp_tunnel,
                rail_execute,
                &self.output_event_sender,
                self.desktop_update_enabled,
                self.resize_reconnect,
                self.force_slow_path_input,
                &mut self.input_event_receiver,
                &mut self.protocol_event_receiver,
                &mut self.clipboard_event_receiver,
                &mut self.close_receiver,
                &mut self.graceful_close_receiver,
                self.config.input_send_interval,
                self.config.fake_events_interval,
                &mut auto_reconnect_cookie,
                &mut reconnect_attempt,
                &self.input_event_sender.session_status,
                #[cfg(all(windows, feature = "private-dvc-pipe"))]
                self.private_dvc.as_ref().map(|owner| &owner.0),
                #[cfg(feature = "usb")]
                self.input_event_sender.runtime_usb(),
                #[cfg(feature = "telemetry")]
                connection_started,
            )
            .await;
            #[cfg(feature = "usb")]
            self.input_event_sender.replace_runtime_usb(None);
            // An iteration that ends the session, by terminating or failing, exits before the session loop delivers
            // the events dynamic channel handlers raised during it. A closed output channel leaves nobody to tell.
            let _ = self.output_event_sender.send_deferred(&mut self.close_receiver).await;
            match outcome {
                Ok(RdpControlFlow::ReconnectWithNewSize {
                    width,
                    height,
                    monitor_layout,
                    reason,
                }) => {
                    if !self
                        .send_output_event(RdpOutputEvent::DisplayResizeFallback(reason))
                        .await
                    {
                        self.emit_user_initiated_termination();
                        break;
                    }
                    // A resize fallback intentionally establishes a new session, not an
                    // automatic reconnection to the old one.
                    auto_reconnect_cookie = None;
                    self.input_event_sender
                        .session_status
                        .set_auto_reconnect_cookie_available(false);
                    reconnect_attempt = 0;
                    self.config.connector.desktop_size.width = width;
                    self.config.connector.desktop_size.height = height;
                    // A plain resize keeps advertising a single configured monitor, resized; several
                    // configured monitors no longer describe the new desktop and are dropped.
                    self.config.connector.monitor_layout = monitor_layout.or_else(|| {
                        self.config
                            .connector
                            .monitor_layout
                            .as_ref()
                            .filter(|monitor_layout| monitor_layout.monitors.len() == 1)
                            .map(|_| ClientMonitorData {
                                monitors: vec![Monitor {
                                    left: 0,
                                    top: 0,
                                    right: i32::from(width).saturating_sub(1),
                                    bottom: i32::from(height).saturating_sub(1),
                                    flags: MonitorFlags::PRIMARY,
                                }],
                            })
                    });
                    // The extended monitor data described the previous monitors.
                    self.config.connector.monitor_extended_layout = None;
                }
                Ok(RdpControlFlow::TerminatedGracefully(reason)) => {
                    if !self.send_output_event(RdpOutputEvent::Terminated(Ok(reason))).await {
                        self.emit_user_initiated_termination();
                    }
                    break;
                }
                Ok(RdpControlFlow::ServerRedirection(redirection)) => {
                    match self
                        .follow_server_redirection(&redirection, &mut server_redirections)
                        .await
                    {
                        Ok(true) => {
                            auto_reconnect_cookie = None;
                            self.input_event_sender
                                .session_status
                                .set_auto_reconnect_cookie_available(false);
                            reconnect_attempt = 0;
                        }
                        Ok(false) => break,
                        Err(error) => {
                            let error = ironrdp_session::custom_err!("server redirection", error);
                            if !self.send_output_event(RdpOutputEvent::Terminated(Err(error))).await {
                                self.emit_user_initiated_termination();
                            }
                            break;
                        }
                    }
                }
                Ok(RdpControlFlow::AutoReconnectCookieRejected) => {
                    auto_reconnect_cookie = None;
                    self.input_event_sender
                        .session_status
                        .set_auto_reconnect_cookie_available(false);
                    if !cookie_fallback_used {
                        cookie_fallback_used = true;
                        continue;
                    }
                    if !self
                        .send_output_event(RdpOutputEvent::Terminated(Ok(
                            GracefulDisconnectReason::ReconnectRejected,
                        )))
                        .await
                    {
                        self.emit_user_initiated_termination();
                    }
                    break;
                }
                Ok(RdpControlFlow::DisableEgfxAndReconnect) => {
                    if self.config.connector.support_dyn_vc_gfx_protocol {
                        warn!("Disabling EGFX dynamic channel after protocol error; reconnecting in bitmap mode");
                        self.config.connector.support_dyn_vc_gfx_protocol = false;
                        auto_reconnect_cookie = None;
                        self.input_event_sender
                            .session_status
                            .set_auto_reconnect_cookie_available(false);
                        reconnect_attempt = 0;
                        cookie_fallback_used = false;
                        continue;
                    }
                    let err = ironrdp_session::general_err!("EGFX dynamic channel failed");
                    if !self.send_output_event(RdpOutputEvent::Terminated(Err(err))).await {
                        self.emit_user_initiated_termination();
                    }
                    break;
                }
                Ok(RdpControlFlow::TransportFailure { error, udp_lost }) => {
                    cookie_fallback_used = false;
                    #[cfg(feature = "udp")]
                    if udp_lost {
                        self.config.udp_transport_enabled = false;
                    }
                    if (udp_lost || is_retryable_connection_error(&error))
                        && self
                        .try_auto_reconnect(
                            auto_reconnect_policy,
                            &mut reconnect_attempt,
                            auto_reconnect_cookie.as_ref(),
                        )
                        .await
                    {
                        continue;
                    }
                    if !self.send_output_event(RdpOutputEvent::Terminated(Err(error))).await {
                        self.emit_user_initiated_termination();
                    }
                    break;
                }
                Err(e) => {
                    if !self.send_output_event(RdpOutputEvent::Terminated(Err(e))).await {
                        self.emit_user_initiated_termination();
                    }

                    break;
                }
            }
        }
    }

    /// Prepares the next connection attempt for the target of a Server Redirection PDU.
    ///
    /// Returns `Ok(false)` when the output channel closed, which ends the client.
    async fn follow_server_redirection(
        &mut self,
        redirection: &ServerRedirectionPdu,
        server_redirections: &mut u32,
    ) -> ConnectorResult<bool> {
        if crate::redirection::MAX_SERVER_REDIRECTIONS <= *server_redirections {
            return Err(ironrdp_connector::reason_err!(
                "Redirect",
                "the server redirected the connection more than {} times",
                crate::redirection::MAX_SERVER_REDIRECTIONS
            ));
        }
        *server_redirections += 1;

        #[cfg(feature = "usb")]
        self.input_event_sender.replace_runtime_usb(None);
        let target = crate::redirection::apply_server_redirection(&mut self.config, redirection)?;

        if !self
            .send_output_event(RdpOutputEvent::ServerRedirected { target })
            .await
        {
            self.emit_user_initiated_termination();
            return Ok(false);
        }
        Ok(true)
    }

    async fn send_output_event(&mut self, event: RdpOutputEvent) -> bool {
        send_cancellable_output_event(&self.output_event_sender, event, &mut self.close_receiver)
            .await
            .unwrap_or(false)
    }

    async fn try_auto_reconnect(
        &mut self,
        policy: Option<AutoReconnectPolicy>,
        reconnect_attempt: &mut u32,
        cookie: Option<&ServerAutoReconnect>,
    ) -> bool {
        let Some(policy) = policy else {
            return false;
        };
        let Some(attempt) = policy.next_attempt(*reconnect_attempt, cookie.is_some()) else {
            return false;
        };

        *reconnect_attempt = attempt;
        self.confirm_auto_reconnect(attempt, policy.maximum_attempts).await
    }

    async fn confirm_auto_reconnect(&mut self, attempt: u32, maximum_attempts: u32) -> bool {
        let (response, receiver) = oneshot::channel();
        if !self
            .send_output_event(RdpOutputEvent::AutoReconnecting {
                disconnect_reason: 0,
                attempt,
                maximum_attempts,
                response,
            })
            .await
        {
            return false;
        }

        let decision = cancelable_operation(
            tokio::time::timeout(Duration::from_secs(30), receiver),
            &mut self.close_receiver,
        )
        .await;
        if !matches!(decision, Some(Ok(Ok(AutoReconnectDecision::Continue)))) {
            return false;
        }

        // Keep bounded retries from exhausting their budget before a transient
        // network failure has had time to clear. A close during the wait is
        // handled by the connection loop before another connection attempt starts.
        cancelable_operation(tokio::time::sleep(auto_reconnect_backoff(attempt)), &mut self.close_receiver)
            .await
            .is_some()
    }

    fn emit_user_initiated_termination(&self) {
        let _ = self
            .output_event_sender
            .try_send(RdpOutputEvent::Terminated(Ok(GracefulDisconnectReason::UserInitiated)));
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct AutoReconnectPolicy {
    maximum_attempts: u32,
}

impl AutoReconnectPolicy {
    const fn new(maximum_attempts: u32) -> Self {
        Self { maximum_attempts }
    }

    const fn next_attempt(self, previous_attempt: u32, _has_cookie: bool) -> Option<u32> {
        if previous_attempt < self.maximum_attempts {
            Some(previous_attempt + 1)
        } else {
            None
        }
    }
}

fn auto_reconnect_backoff(attempt: u32) -> Duration {
    const SCHEDULE_MS: [u64; 7] = [1_000, 2_000, 4_000, 8_000, 15_000, 30_000, 30_000];
    let entropy = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::from(d.subsec_nanos()))
        .unwrap_or(0)
        ^ (u64::from(attempt).wrapping_mul(0x9E37_79B9));
    if attempt <= 1 {
        return Duration::from_millis(entropy % 80);
    }
    let idx = (attempt as usize).saturating_sub(2).min(SCHEDULE_MS.len() - 1);
    let base_ms = SCHEDULE_MS[idx];
    let factor_pct = 80 + (entropy % 41);
    Duration::from_millis(base_ms.saturating_mul(factor_pct) / 100)
}

#[cfg(feature = "gateway")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GatewayFailureClass {
    AuthDenied,
    PolicyOrGatewayDenied,
    TunnelError,
}

#[cfg(feature = "gateway")]
pub fn classify_gateway_error(error: &(dyn core::error::Error + 'static)) -> Option<GatewayFailureClass> {
    let mut cause = Some(error);
    while let Some(err) = cause {
        if let Some(gw_err) = err.downcast_ref::<ironrdp_mstsgu::Error>() {
            return Some(match gw_err.kind() {
                ironrdp_mstsgu::GwErrorKind::HttpStatus(401 | 403) => GatewayFailureClass::AuthDenied,
                ironrdp_mstsgu::GwErrorKind::GatewayCode(_)
                | ironrdp_mstsgu::GwErrorKind::ConsentDeclined => GatewayFailureClass::PolicyOrGatewayDenied,
                _ => GatewayFailureClass::TunnelError,
            });
        }
        cause = err
            .downcast_ref::<io::Error>()
            .and_then(io::Error::get_ref)
            .map(|inner| inner as &(dyn core::error::Error + 'static))
            .or_else(|| err.source());
    }
    None
}

#[cfg(all(windows, feature = "clipboard"))]
pub struct WinClipboardStaGuard {
    thread_id: u32,
    hwnd: isize,
    handle: Option<std::thread::JoinHandle<()>>,
}

#[cfg(all(windows, feature = "clipboard"))]
impl WinClipboardStaGuard {
    pub fn spawn(
        input: RdpInputSender,
        file_transfer: bool,
    ) -> Option<(Self, Box<dyn CliprdrBackendFactory + Send>)> {
        const PM_NOREMOVE: u32 = 0x0000;
        const WM_CLOSE: u32 = 0x0010;
        const WM_QUIT: u32 = 0x0012;
        const HWND_MESSAGE: isize = -3;

        #[repr(C)]
        struct WinPoint {
            x: i32,
            y: i32,
        }
        #[repr(C)]
        struct WinMsg {
            hwnd: *mut core::ffi::c_void,
            message: u32,
            wparam: usize,
            lparam: isize,
            time: u32,
            pt: WinPoint,
        }
        #[link(name = "ole32")]
        unsafe extern "system" {
            fn OleInitialize(pv_reserved: *const core::ffi::c_void) -> i32;
            fn OleUninitialize();
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentThreadId() -> u32;
        }
        #[link(name = "user32")]
        unsafe extern "system" {
            fn PeekMessageW(
                lp_msg: *mut WinMsg,
                hwnd: *mut core::ffi::c_void,
                w_msg_filter_min: u32,
                w_msg_filter_max: u32,
                w_remove_msg: u32,
            ) -> i32;
            fn CreateWindowExW(
                dw_ex_style: u32,
                lp_class_name: *const u16,
                lp_window_name: *const u16,
                dw_style: u32,
                x: i32,
                y: i32,
                n_width: i32,
                n_height: i32,
                hwnd_parent: *mut core::ffi::c_void,
                h_menu: *mut core::ffi::c_void,
                h_instance: *mut core::ffi::c_void,
                lp_param: *mut core::ffi::c_void,
            ) -> *mut core::ffi::c_void;
            fn DestroyWindow(hwnd: *mut core::ffi::c_void) -> i32;
            fn GetMessageW(
                lp_msg: *mut WinMsg,
                hwnd: *mut core::ffi::c_void,
                w_msg_filter_min: u32,
                w_msg_filter_max: u32,
            ) -> i32;
            fn TranslateMessage(lp_msg: *const WinMsg) -> i32;
            fn DispatchMessageW(lp_msg: *const WinMsg) -> isize;
        }

        let (tx, rx) = std::sync::mpsc::sync_channel::<
            Result<(u32, isize, Box<dyn CliprdrBackendFactory + Send>), String>,
        >(1);
        let handle = std::thread::Builder::new()
            .name("rdp-win-clipboard".into())
            .spawn(move || {
                // SAFETY: Initializes COM STA and OLE on this dedicated clipboard thread.
                let ole_hr = unsafe { OleInitialize(core::ptr::null()) };
                let ole_ok = ole_hr >= 0;
                if !ole_ok {
                    warn!(
                        hr = format_args!("0x{:08X}", ole_hr as u32),
                        "OleInitialize failed on rdp-win-clipboard STA thread"
                    );
                }
                // SAFETY: Always safe to query current thread ID.
                let thread_id = unsafe { GetCurrentThreadId() };
                let mut msg = WinMsg {
                    hwnd: core::ptr::null_mut(),
                    message: 0,
                    wparam: 0,
                    lparam: 0,
                    time: 0,
                    pt: WinPoint { x: 0, y: 0 },
                };
                // SAFETY: Forces the OS to create this thread's message queue before signaling readiness.
                unsafe {
                    let _ = PeekMessageW(&mut msg, core::ptr::null_mut(), 0, 0, PM_NOREMOVE);
                }
                let class_name: [u16; 7] = [b'S' as u16, b'T' as u16, b'A' as u16, b'T' as u16, b'I' as u16, b'C' as u16, 0];
                let empty_name: [u16; 1] = [0];
                // SAFETY: Creates a hidden message-only window owned by this STA thread for deterministic WM_CLOSE shutdown.
                let hwnd = unsafe {
                    CreateWindowExW(
                        0,
                        class_name.as_ptr(),
                        empty_name.as_ptr(),
                        0,
                        0,
                        0,
                        0,
                        0,
                        HWND_MESSAGE as *mut core::ffi::c_void,
                        core::ptr::null_mut(),
                        core::ptr::null_mut(),
                        core::ptr::null_mut(),
                    )
                };
                let proxy = crate::clipboard::ClientClipboardMessageProxy::new(input);
                match ironrdp_cliprdr_native::WinClipboard::with_file_transfer(proxy, file_transfer) {
                    Ok(clipboard) => {
                        let factory = clipboard.backend_factory();
                        let _ = tx.send(Ok((thread_id, hwnd as isize, factory)));
                        loop {
                            // SAFETY: Standard Win32 message loop for this STA thread.
                            let res = unsafe { GetMessageW(&mut msg, core::ptr::null_mut(), 0, 0) };
                            if res <= 0 || msg.message == WM_CLOSE || msg.message == WM_QUIT {
                                break;
                            }
                            // SAFETY: Translates and dispatches messages retrieved by GetMessageW.
                            unsafe {
                                TranslateMessage(&msg);
                                DispatchMessageW(&msg);
                            }
                        }
                        drop(clipboard);
                    }
                    Err(err) => {
                        let _ = tx.send(Err(err.to_string()));
                    }
                }
                if !hwnd.is_null() {
                    // SAFETY: Destroys the message-only window created on this same STA thread.
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                }
                if ole_ok {
                    // SAFETY: Balances OleInitialize on the same thread.
                    unsafe { OleUninitialize() };
                }
            })
            .ok()?;

        match rx.recv() {
            Ok(Ok((thread_id, hwnd, factory))) => Some((
                Self {
                    thread_id,
                    hwnd,
                    handle: Some(handle),
                },
                factory,
            )),
            Ok(Err(err)) => {
                warn!(error = %err, "Dedicated Windows clipboard STA thread failed to initialize");
                let _ = handle.join();
                None
            }
            Err(_) => {
                let _ = handle.join();
                None
            }
        }
    }
}

#[cfg(all(windows, feature = "clipboard"))]
impl Drop for WinClipboardStaGuard {
    fn drop(&mut self) {
        const WM_CLOSE: u32 = 0x0010;
        const WM_QUIT: u32 = 0x0012;
        #[link(name = "user32")]
        unsafe extern "system" {
            fn PostMessageW(hwnd: *mut core::ffi::c_void, msg: u32, wparam: usize, lparam: isize) -> i32;
            fn PostThreadMessageW(id_thread: u32, msg: u32, wparam: usize, lparam: isize) -> i32;
        }
        if self.hwnd != 0 {
            // SAFETY: Posting WM_CLOSE to the message-only window created by our own STA thread.
            unsafe {
                let _ = PostMessageW(self.hwnd as *mut core::ffi::c_void, WM_CLOSE, 0, 0);
            }
        }
        if self.thread_id != 0 {
            for _ in 0..10 {
                // SAFETY: Posting WM_QUIT to our own dedicated STA thread.
                if unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0) } != 0 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Detects a socket failure that may be transient, including inside an I/O adapter.
pub fn is_retryable_connection_error(error: &(dyn core::error::Error + 'static)) -> bool {
    let mut cause = Some(error);
    while let Some(error) = cause {
        #[cfg(feature = "gateway")]
        if let Some(gw_err) = error.downcast_ref::<ironrdp_mstsgu::Error>() {
            match gw_err.kind() {
                ironrdp_mstsgu::GwErrorKind::HttpStatus(429 | 502 | 503 | 504)
                | ironrdp_mstsgu::GwErrorKind::PacketEof
                | ironrdp_mstsgu::GwErrorKind::StreamClosed => return true,
                ironrdp_mstsgu::GwErrorKind::HttpStatus(401 | 403)
                | ironrdp_mstsgu::GwErrorKind::GatewayCode(_)
                | ironrdp_mstsgu::GwErrorKind::ConsentDeclined
                | ironrdp_mstsgu::GwErrorKind::InvalidGwTarget
                | ironrdp_mstsgu::GwErrorKind::InvalidCertificateValidation
                | ironrdp_mstsgu::GwErrorKind::UnsupportedFeature
                | ironrdp_mstsgu::GwErrorKind::UnsupportedExtendedAuthentication(_) => return false,
                _ => {}
            }
        }
        if let Some(io) = error.downcast_ref::<io::Error>() {
            if matches!(io.kind(), io::ErrorKind::ConnectionAborted | io::ErrorKind::ConnectionRefused
                | io::ErrorKind::ConnectionReset | io::ErrorKind::TimedOut | io::ErrorKind::BrokenPipe
                | io::ErrorKind::UnexpectedEof | io::ErrorKind::NetworkUnreachable | io::ErrorKind::HostUnreachable
                | io::ErrorKind::NotConnected | io::ErrorKind::WriteZero)
            {
                return true;
            }
            // Transient DNS lookup failures (e.g. right after wake from sleep or VPN/Wi-Fi switch).
            #[cfg(windows)]
            if matches!(io.raw_os_error(), Some(11001 | 11002 | 11004)) {
                return true;
            }
            #[cfg(unix)]
            if io.kind() == io::ErrorKind::NotFound
                || (io.get_ref().is_none()
                    && {
                        let msg = io.to_string();
                        msg.contains("Temporary failure in name resolution")
                            || msg.contains("Name or service not known")
                    })
            {
                return true;
            }
            cause = io.get_ref().map(|inner| inner as &(dyn core::error::Error + 'static));
        } else {
            cause = error.source();
        }
    }
    false
}

fn is_transport_read_error(error: &io::Error) -> bool {
    !error
        .get_ref()
        .is_some_and(|source| source.is::<ironrdp_core::DecodeError>())
        && is_retryable_connection_error(error)
}

fn is_transport_session_error(error: &(dyn core::error::Error + 'static)) -> bool {
    let mut source = Some(error);
    while let Some(error) = source {
        if let Some(error) = error.downcast_ref::<io::Error>() {
            return is_transport_read_error(error);
        }
        source = error.source();
    }
    false
}

async fn cancelable_operation<T>(
    operation: impl Future<Output = T>,
    close_receiver: &mut watch::Receiver<bool>,
) -> Option<T> {
    if *close_receiver.borrow_and_update() {
        return None;
    }

    tokio::select! {
        biased;
        _ = close_receiver.changed() => None,
        result = operation => Some(result),
    }
}

/// Detect mode bounds the TCP open phase across DNS and all addresses.
/// Errors during RDP negotiation on an opened socket are returned for that route.
#[cfg(feature = "gateway")]
#[doc(hidden)]
pub async fn connect_preferring_direct<S, T, DFut, GFut>(
    close_receiver: &mut watch::Receiver<bool>,
    deadline: Duration,
    open_direct: impl Future<Output = io::Result<S>>,
    negotiate_direct: impl FnOnce(S) -> DFut,
    connect_gateway: impl FnOnce() -> GFut,
) -> Option<ConnectorResult<T>>
where
    DFut: Future<Output = ConnectorResult<T>>,
    GFut: Future<Output = ConnectorResult<T>>,
{
    let opened = cancelable_operation(tokio::time::timeout(deadline, open_direct), close_receiver).await?;
    match opened {
        Ok(Ok(socket)) => {
            return cancelable_operation(async { negotiate_direct(socket).await }, close_receiver).await;
        }
        Ok(Err(error)) if !direct_socket_unavailable(&error) => {
            return Some(Err(ironrdp_connector::custom_err!("TCP connect", error)));
        }
        Ok(Err(_)) | Err(_) => {}
    }
    info!("Direct TCP unavailable; falling back to RD Gateway");
    cancelable_operation(async { connect_gateway().await }, close_receiver).await
}

#[cfg(feature = "gateway")]
fn direct_socket_unavailable(error: &io::Error) -> bool {
    if is_retryable_connection_error(error) {
        return true;
    }
    let mut cause: Option<&(dyn core::error::Error + 'static)> = Some(error);
    while let Some(error) = cause {
        if let Some(socket_error) = error.downcast_ref::<io::Error>() {
            if socket_error.kind() == io::ErrorKind::NotFound {
                return true;
            }
            // Winsock getaddrinfo: host not found, temporary failure, or no address data.
            #[cfg(windows)]
            if matches!(socket_error.raw_os_error(), Some(11001 | 11002 | 11004)) {
                return true;
            }
            cause = socket_error.get_ref().map(|inner| inner as &(dyn core::error::Error + 'static));
        } else {
            cause = error.source();
        }
    }
    false
}

async fn report_connection_stage(
    output: &crate::output_channel::OutputEventSender,
    stage: ConnectionStage,
) -> ConnectorResult<()> {
    info!(?stage, "RDP connection stage");
    output
        .send(RdpOutputEvent::ConnectionStage(stage))
        .await
        .map_err(|_| ironrdp_connector::general_err!("RDP connection stage receiver closed"))
}

async fn send_cancellable_output_event(
    output_event_sender: &crate::output_channel::OutputEventSender,
    event: RdpOutputEvent,
    close_receiver: &mut watch::Receiver<bool>,
) -> Result<bool, mpsc::error::SendError<RdpOutputEvent>> {
    output_event_sender.send_cancellable(event, close_receiver).await
}

/// Reports a monitor layout dropped because it does not fit the server's Display Control capabilities.
///
/// Returns `false` when the output channel is closed and the session must end.
async fn report_rejected_monitor_layout(
    output_event_sender: &crate::output_channel::OutputEventSender,
    close_receiver: &mut watch::Receiver<bool>,
    error: &SessionError,
) -> SessionResult<bool> {
    warn!(%error, "Dropping a monitor layout the server cannot accept");
    send_active_output_event(
        output_event_sender,
        RdpOutputEvent::MonitorLayoutRejected,
        close_receiver,
    )
    .await
}

async fn send_active_output_event(
    output_event_sender: &crate::output_channel::OutputEventSender,
    event: RdpOutputEvent,
    close_receiver: &mut watch::Receiver<bool>,
) -> SessionResult<bool> {
    send_cancellable_output_event(output_event_sender, event, close_receiver)
        .await
        .map_err(|error| ironrdp_session::custom_err!("output_event_sender", error))
}

// ── Connector builder ─────────────────────────────────────────────────────────

/// Reference to the cliprdr backend factory threaded into the connect helpers.
///
/// Collapses to a zero-sized placeholder when the `clipboard` feature is disabled, so the
/// connect-helper signatures don't need `#[cfg]` on this parameter.
#[cfg(feature = "clipboard")]
pub(crate) type CliprdrFactoryRef<'a> = Option<&'a (dyn CliprdrBackendFactory + Send)>;
#[cfg(not(feature = "clipboard"))]
pub(crate) type CliprdrFactoryRef<'a> = core::marker::PhantomData<&'a ()>;
#[cfg(feature = "rdpdr")]
pub(crate) type RdpdrFactoryRef<'a> = Option<&'a (dyn RdpdrBackendFactory + Send)>;
#[cfg(not(feature = "rdpdr"))]
pub(crate) type RdpdrFactoryRef<'a> = core::marker::PhantomData<&'a ()>;

/// RDPDR device classes permitted on one connection after any gateway policy.
#[cfg(feature = "rdpdr")]
#[derive(Clone, Copy, Debug)]
struct RdpdrDevicePolicy {
    allowed: bool,
    drives: bool,
    printers: bool,
    ports: bool,
}
#[cfg(not(feature = "rdpdr"))]
#[derive(Clone, Copy, Debug)]
struct RdpdrDevicePolicy;

impl RdpdrDevicePolicy {
    #[cfg(feature = "rdpdr")]
    const ALLOW_ALL: Self = Self {
        allowed: true,
        drives: true,
        printers: true,
        ports: true,
    };
    #[cfg(not(feature = "rdpdr"))]
    const ALLOW_ALL: Self = Self;
}

#[cfg(all(
    feature = "gateway",
    any(feature = "clipboard", feature = "rdpdr", feature = "usb", feature = "pnp")
))]
const HTTP_TUNNEL_REDIR_DISABLE_ALL: u32 = 0x4000_0000;
#[cfg(all(feature = "gateway", feature = "rdpdr"))]
const HTTP_TUNNEL_REDIR_DISABLE_DRIVE: u32 = 0x0000_0001;
#[cfg(all(feature = "gateway", feature = "rdpdr"))]
const HTTP_TUNNEL_REDIR_DISABLE_PRINTER: u32 = 0x0000_0002;
#[cfg(all(feature = "gateway", feature = "rdpdr"))]
const HTTP_TUNNEL_REDIR_DISABLE_PORT: u32 = 0x0000_0004;
#[cfg(all(feature = "gateway", feature = "clipboard"))]
const HTTP_TUNNEL_REDIR_DISABLE_CLIPBOARD: u32 = 0x0000_0008;
/// MS-TSGU `HTTP_TUNNEL_REDIR_DISABLE_PNP`, which governs MS-RDPEPNP and RemoteFX USB redirection.
#[cfg(all(feature = "gateway", any(feature = "usb", feature = "pnp")))]
const HTTP_TUNNEL_REDIR_DISABLE_PNP: u32 = 0x0000_0010;

#[cfg(all(
    feature = "gateway",
    any(feature = "clipboard", feature = "rdpdr", feature = "usb", feature = "pnp")
))]
#[derive(Clone, Copy)]
struct GatewayRedirectionPolicy {
    flags: Option<u32>,
}

#[cfg(all(
    feature = "gateway",
    any(feature = "clipboard", feature = "rdpdr", feature = "usb", feature = "pnp")
))]
impl GatewayRedirectionPolicy {
    fn from_flags(flags: Option<u32>) -> Self {
        Self { flags }
    }

    fn from_rpch_flags(flags: ironrdp_mstsgu::GwRpchRedirectionFlags) -> Self {
        if flags.enable_all {
            return Self::from_flags(None);
        }
        let mut mapped_flags = 0;
        if flags.disable_all {
            mapped_flags |= HTTP_TUNNEL_REDIR_DISABLE_ALL;
        }
        #[cfg(feature = "rdpdr")]
        if flags.drive_disabled {
            mapped_flags |= HTTP_TUNNEL_REDIR_DISABLE_DRIVE;
        }
        #[cfg(feature = "rdpdr")]
        if flags.printer_disabled {
            mapped_flags |= HTTP_TUNNEL_REDIR_DISABLE_PRINTER;
        }
        #[cfg(feature = "rdpdr")]
        if flags.port_disabled {
            mapped_flags |= HTTP_TUNNEL_REDIR_DISABLE_PORT;
        }
        #[cfg(feature = "clipboard")]
        if flags.clipboard_disabled {
            mapped_flags |= HTTP_TUNNEL_REDIR_DISABLE_CLIPBOARD;
        }
        #[cfg(any(feature = "usb", feature = "pnp"))]
        if flags.pnp_disabled {
            mapped_flags |= HTTP_TUNNEL_REDIR_DISABLE_PNP;
        }
        Self::from_flags(Some(mapped_flags))
    }

    #[cfg(feature = "clipboard")]
    fn disables_clipboard(self) -> bool {
        self.disables(HTTP_TUNNEL_REDIR_DISABLE_CLIPBOARD)
    }

    #[cfg(feature = "rdpdr")]
    fn disables_drive(self) -> bool {
        self.disables(HTTP_TUNNEL_REDIR_DISABLE_DRIVE)
    }

    #[cfg(feature = "rdpdr")]
    fn disables_printer(self) -> bool {
        self.disables(HTTP_TUNNEL_REDIR_DISABLE_PRINTER)
    }

    #[cfg(feature = "rdpdr")]
    fn disables_port(self) -> bool {
        self.disables(HTTP_TUNNEL_REDIR_DISABLE_PORT)
    }

    #[cfg(any(feature = "usb", feature = "pnp"))]
    fn disables_pnp(self) -> bool {
        self.disables(HTTP_TUNNEL_REDIR_DISABLE_PNP)
    }

    #[cfg(any(feature = "clipboard", feature = "rdpdr", feature = "usb", feature = "pnp"))]
    fn flags(self) -> Option<u32> {
        self.flags
    }

    #[cfg(any(feature = "clipboard", feature = "rdpdr", feature = "usb", feature = "pnp"))]
    fn disables_all(self) -> bool {
        self.flags
            .is_some_and(|flags| flags & HTTP_TUNNEL_REDIR_DISABLE_ALL != 0)
    }

    fn disables(self, disabled_flag: u32) -> bool {
        self.flags.is_some_and(|flags| flags & disabled_flag != 0) || self.disables_all()
    }
}

#[cfg(feature = "rdpdr")]
#[derive(Debug)]
struct RdpdrBackendBuildError(Box<dyn core::error::Error + Send + Sync>);

#[cfg(feature = "rdpdr")]
impl core::fmt::Display for RdpdrBackendBuildError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.0.fmt(f)
    }
}

#[cfg(feature = "rdpdr")]
impl core::error::Error for RdpdrBackendBuildError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        Some(self.0.as_ref())
    }
}

#[cfg(feature = "rdpdr")]
fn build_rdpdr_channel(
    factory: RdpdrFactoryRef<'_>,
    config: &crate::config::RdpdrConfig,
    policy: RdpdrDevicePolicy,
) -> ConnectorResult<Option<ironrdp_rdpdr::Rdpdr>> {
    if !config.enabled {
        return Ok(None);
    }
    let Some(factory) = factory else {
        return Ok(None);
    };

    let product = factory
        .build_rdpdr_backend()
        .map_err(|error| ironrdp_connector::custom_err!("build RDPDR backend", RdpdrBackendBuildError(error)))?;
    let drive_hotplug = policy.drives && product.drive_hotplug();
    let mut printers = if policy.printers && config.printers {
        product.printers().to_vec()
    } else {
        Vec::new()
    };
    // Keep a lone printer the session default, as before multi-printer products. With several
    // printers, the factory decides; MS-RDPEPC 2.2.2.1 allows at most one default.
    if let [only] = printers.as_mut_slice()
        && !only.is_default()
    {
        *only = only.clone().with_default(true);
    }
    let printer_cache_store = product.printer_cache_store().cloned();
    let ports = if policy.ports && config.ports {
        product.ports().to_vec()
    } else {
        Vec::new()
    };
    let (backend, initial_drives) = product.into_parts();
    // Gateway drive and printer restrictions do not apply to smartcard redirection, which shares RDPDR.
    let initial_drives = if policy.drives { initial_drives } else { Vec::new() };

    #[cfg(feature = "smartcard")]
    let smartcard = config.smartcard;
    #[cfg(not(feature = "smartcard"))]
    let smartcard = false;

    for (index, printer) in printers.iter().enumerate() {
        let collides_with_drive = initial_drives
            .iter()
            .any(|drive| drive.device_id() == printer.device_id());
        let collides_with_smartcard = smartcard && printer.device_id() == 0;
        let collides_with_printer = printers[..index]
            .iter()
            .any(|previous| previous.device_id() == printer.device_id());
        if collides_with_drive || collides_with_smartcard || collides_with_printer {
            return Err(ironrdp_connector::custom_err!(
                "build RDPDR channel",
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "RDPDR printer device ID is already configured"
                )
            ));
        }
    }

    for (index, port) in ports.iter().enumerate() {
        let device_id = port.device_id();
        let collides = initial_drives.iter().any(|drive| drive.device_id() == device_id)
            || (smartcard && device_id == 0)
            || printers.iter().any(|printer| printer.device_id() == device_id)
            || ports[..index].iter().any(|previous| previous.device_id() == device_id);
        if collides {
            return Err(ironrdp_connector::custom_err!(
                "build RDPDR channel",
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "RDPDR port device ID is already configured"
                )
            ));
        }
    }

    if initial_drives.is_empty() && !smartcard && !drive_hotplug && printers.is_empty() && ports.is_empty() {
        return Ok(None);
    }

    let initial_drives = initial_drives
        .into_iter()
        .map(RdpdrDrive::into_parts)
        .collect::<Vec<_>>();

    // Do not advertise drive capability for smartcard-only products.
    // Skipping `with_drives` omits CAP_DRIVE_REDIRECT, so later
    // `Rdpdr::add_dynamic_drive` hot-plug is unavailable on that session.
    // Prefer attaching an empty drive list only when drive hot-plug is required.
    let mut rdpdr_channel = ironrdp_rdpdr::Rdpdr::new(backend, "IronRDP".to_owned());
    if !initial_drives.is_empty() || drive_hotplug {
        rdpdr_channel = rdpdr_channel.with_drives(Some(initial_drives));
    }
    if let Some(store) = printer_cache_store.filter(|_| !printers.is_empty()) {
        rdpdr_channel = rdpdr_channel.with_printer_cache_store(store);
    }
    for printer in printers {
        rdpdr_channel = rdpdr_channel.with_redirected_printer(printer);
    }
    for port in ports {
        rdpdr_channel = rdpdr_channel.with_port(port);
    }

    #[cfg(feature = "smartcard")]
    let rdpdr_channel = if smartcard {
        rdpdr_channel.with_smartcard(0)
    } else {
        rdpdr_channel
    };

    Ok(Some(rdpdr_channel))
}

#[cfg(any(feature = "sound", feature = "rdpdr"))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RdpsndBackendKind {
    #[cfg(feature = "sound")]
    Playback,
    #[cfg(feature = "rdpdr")]
    Noop,
}

#[cfg(any(feature = "sound", feature = "rdpdr"))]
fn rdpsnd_backend_kind(audio_playback: bool, rdpdr_attached: bool) -> Option<RdpsndBackendKind> {
    match (audio_playback, rdpdr_attached) {
        #[cfg(feature = "sound")]
        (true, _) => Some(RdpsndBackendKind::Playback),
        #[cfg(feature = "rdpdr")]
        (_, true) => Some(RdpsndBackendKind::Noop),
        _ => None,
    }
}

/// GCC Client Cluster Data advertising server redirection support, as mstsc always sends it
/// ([MS-RDPBCGR] 2.2.1.3.5).
///
/// The session ID requests the administrative session (0) or the session a redirection named.
/// Redirection version 6 implies multitransport support, so version 5 is advertised without UDP, as FreeRDP does.
///
/// [MS-RDPBCGR]: https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpbcgr/
fn client_cluster_data(config: &Config, enable_udp: bool) -> ironrdp_pdu::gcc::ClientClusterData {
    use ironrdp_pdu::gcc::{ClientClusterData, RedirectionFlags, RedirectionVersion};

    let redirected_session_id = config.redirection.as_ref().map(|hop| hop.session_id);
    let mut flags = RedirectionFlags::REDIRECTION_SUPPORTED;
    if config.administrative_session || redirected_session_id.is_some() {
        flags |= RedirectionFlags::REDIRECTED_SESSION_FIELD_VALID;
    }
    if matches!(
        config.connector.credentials,
        ironrdp_connector::Credentials::SmartCard { .. }
    ) {
        flags |= RedirectionFlags::REDIRECTED_SMARTCARD;
    }

    ClientClusterData {
        flags,
        redirection_version: if enable_udp {
            RedirectionVersion::V6
        } else {
            RedirectionVersion::V5
        },
        redirected_session_id: redirected_session_id.unwrap_or(0),
    }
}

#[cfg(feature = "udp")]
fn reliable_udp_multitransport_flags(enabled: bool) -> Option<ironrdp_pdu::gcc::MultiTransportFlags> {
    enabled.then_some(
        ironrdp_pdu::gcc::MultiTransportFlags::TRANSPORT_TYPE_UDP_FECR
            | ironrdp_pdu::gcc::MultiTransportFlags::SOFT_SYNC_TCP_TO_UDP,
    )
}

#[cfg(feature = "dvc-pipe-proxy")]
struct ReservedDvcPipeProxy {
    proxy: DvcNamedPipeProxy,
    active: Arc<AtomicBool>,
}

#[cfg(feature = "dvc-pipe-proxy")]
impl Drop for ReservedDvcPipeProxy {
    fn drop(&mut self) {
        self.active.store(false, Ordering::Release);
    }
}

#[cfg(feature = "dvc-pipe-proxy")]
ironrdp_core::impl_as_any!(ReservedDvcPipeProxy);

#[cfg(feature = "dvc-pipe-proxy")]
impl ironrdp_dvc::DvcProcessor for ReservedDvcPipeProxy {
    fn channel_name(&self) -> &str {
        self.proxy.channel_name()
    }

    fn max_message_size(&self) -> Option<usize> {
        self.proxy.max_message_size()
    }

    fn start(&mut self, channel_id: u32) -> ironrdp_pdu::PduResult<Vec<ironrdp_dvc::DvcMessage>> {
        self.proxy.start(channel_id)
    }

    fn process(&mut self, channel_id: u32, payload: &[u8]) -> ironrdp_pdu::PduResult<Vec<ironrdp_dvc::DvcMessage>> {
        self.proxy.process(channel_id, payload)
    }

    fn close(&mut self, channel_id: u32) {
        self.proxy.close(channel_id);
    }
}

#[cfg(feature = "dvc-pipe-proxy")]
impl ironrdp_dvc::DvcClientProcessor for ReservedDvcPipeProxy {}

#[cfg(feature = "dvc-pipe-proxy")]
struct DvcPipeProxyListener {
    channel_name: String,
    pipe_name: String,
    sender: RdpInputSender,
    active: Arc<AtomicBool>,
}

#[cfg(feature = "dvc-pipe-proxy")]
impl ironrdp_dvc::DvcChannelListener for DvcPipeProxyListener {
    fn channel_name(&self) -> &str {
        &self.channel_name
    }

    fn create(
        &mut self,
        _channel_id: ironrdp_dvc::DynamicChannelId,
    ) -> Option<Box<dyn ironrdp_dvc::DvcClientProcessor>> {
        if self.active.swap(true, Ordering::AcqRel) {
            debug!(
                channel_name = %self.channel_name,
                pipe_name = %self.pipe_name,
                "Rejecting overlapping DVC pipe proxy open while the pipe endpoint is already active"
            );
            return None;
        }
        let sender = self.sender.protocol_sender().clone();
        let proxy = DvcNamedPipeProxy::new_async(&self.channel_name, &self.pipe_name, move |channel_id, messages| {
            let sender = sender.clone();
            async move {
                sender
                    .send(RdpInputEvent::SendDvcMessages { channel_id, messages })
                    .await
                    .map_err(|_| pdu_other_err!("send DVC messages to the event loop"))?;
                Ok(())
            }
        });
        Some(Box::new(ReservedDvcPipeProxy {
            proxy,
            active: Arc::clone(&self.active),
        }))
    }
}

/// Build a fully wired [`ironrdp_connector::ClientConnector`] with all feature-gated channels attached.
///
/// This helper is used by all transport paths.
/// The CLIPRDR and RDPDR backends are built here for each connection attempt.
#[expect(
    clippy::too_many_arguments,
    reason = "the connector combines independent channel factories, carrier capabilities, and reconnect state"
)]
fn build_connector(
    config: &Config,
    client_addr: SocketAddr,
    event_senders: (&RdpInputSender, &crate::output_channel::OutputEventSender),
    cliprdr_factory: CliprdrFactoryRef<'_>,
    rdpdr_factory: RdpdrFactoryRef<'_>,
    rdpdr_policy: RdpdrDevicePolicy,
    pnp_allowed: bool,
    enable_udp: bool,
    auto_reconnect_cookie: Option<&ServerAutoReconnect>,
) -> ConnectorResult<ironrdp_connector::ClientConnector> {
    let (input_sender, output_event_sender) = event_senders;

    // `input_sender` is only consumed by the optional DVC wirings below, and `cliprdr_factory`
    // only by the optional CLIPRDR attachment; discard them explicitly when those are compiled out.
    #[cfg(not(any(
        feature = "dvc-pipe-proxy",
        all(windows, feature = "dvc-com-plugin"),
        feature = "sound",
        all(windows, feature = "webauthn"),
        all(windows, feature = "camera"),
        feature = "usb",
        feature = "entra-auth"
    )))]
    let _ = input_sender;
    #[cfg(not(feature = "clipboard"))]
    let _ = cliprdr_factory;
    #[cfg(not(feature = "rdpdr"))]
    let _ = (rdpdr_factory, rdpdr_policy);
    #[cfg(not(any(feature = "usb", feature = "pnp")))]
    let _ = pnp_allowed;

    // The client-side compositor (ironrdp-egfx) holds the surface pixel state and
    // the session drains it into the framebuffer, so the graphics pipeline's
    // per-command rendering callbacks are unused here. The graphics pipeline
    // advertises the AVC capability sets only when the H.264 decoder starts, and AVC444
    // only when it returns YUV planes. The decoder starts during the connection sequence
    // and is awaited when the graphics channel opens, so a slow start does not delay
    // connecting.
    let mut drdynvc = ironrdp_dvc::DrdynvcClient::new()
        .with_dynamic_channel(DisplayControlClient::new(|_| Ok(Vec::new())))
        .with_dynamic_channel(EchoClient::new())
        .with_dynamic_channel(RdpeiClient::new(
            config.channels.max_touch_contacts,
            CsReadyFlags::ENABLE_MULTIPEN_INJECTION,
            RdpInputProtocolVersion::V300,
        ));

    // Match the GCC capability flag when a server probes the graphics DVC.
    if config.connector.support_dyn_vc_gfx_protocol {
        let h264_decoders = config.channels.h264_decoder.as_ref();
        let h264_decoder = h264_decoders.map(crate::h264::H264DecoderFactory::create_in_background);
        let handler = EgfxHandler { output: output_event_sender.clone(), confirmed: false };
        let mut egfx = GraphicsPipelineClient::new(Box::new(handler), h264_decoder);
        if let Some(decoders) = h264_decoders.cloned() {
            egfx = egfx.with_h264_decoder_factory(Box::new(move || decoders.create()));
        }
        if let Some(path) = config.channels.egfx_persistent_cache.as_ref().filter(|_| config.redirection.is_none()) {
            debug!("Using a persistent graphics cache for this RDP target");
            egfx = egfx.with_persistent_cache(Box::new(crate::egfx_cache::FilePersistentCache::new(path)));
        }
        drdynvc.attach_dynamic_channel(egfx);
    }

    if config.channels.mouse_cursor {
        drdynvc = drdynvc.with_dynamic_channel(ironrdp_rdpemsc::MouseCursorClient::new());
    }

    #[cfg(feature = "core-input")]
    if config.channels.core_input {
        drdynvc = drdynvc.with_dynamic_channel(CoreInputClient::new());
    }

    #[cfg(feature = "location")]
    if config.channels.location {
        drdynvc = drdynvc.with_dynamic_channel(LocationClient::new());
    }

    #[cfg(feature = "telemetry")]
    if config.channels.telemetry {
        drdynvc = drdynvc.with_dynamic_channel(ironrdp_rdpet::client::TelemetryClient::new());
    }

    #[cfg(feature = "text-input")]
    if config.channels.text_input {
        drdynvc = crate::text_input::attach(drdynvc);
    }

    #[cfg(feature = "multipoint")]
    if let Some(settings) = &config.channels.multipoint {
        let (audio_level, drive_letter) = settings.processors(output_event_sender);
        drdynvc = drdynvc
            .with_dynamic_channel(audio_level)
            .with_dynamic_channel(drive_letter);
    }

    #[cfg(feature = "w365")]
    let channel_events = || {
        Box::new(ChannelEvents {
            output_event_sender: output_event_sender.clone(),
        })
    };

    #[cfg(feature = "w365")]
    if let Some(launch_uri) = &config.channels.virtual_desktop_switch {
        match ironrdp_w365::vdcswitch::pdu::LaunchUri::new(launch_uri.clone()) {
            Ok(launch_uri) => {
                drdynvc = drdynvc.with_dynamic_channel(VdcSwitchClient::new(launch_uri, channel_events()));
            }
            Err(error) => warn!(%error, "Not registering the virtual desktop control channel"),
        }
    }

    #[cfg(feature = "w365")]
    {
        // Windows App refuses the battery channel in RemoteApp sessions.
        if config.channels.battery_status && !config.connector.remote_application_mode {
            drdynvc = drdynvc.with_dynamic_channel(BatteryStatusClient::new(channel_events()));
        }
        if config.channels.power_request {
            drdynvc = drdynvc.with_dynamic_channel(PowerRequestClient::new(channel_events()));
        }
        if config.channels.screen_capture {
            drdynvc = drdynvc.with_dynamic_channel(ScreenCaptureClient::new(channel_events()));
        }
    }

    #[cfg(feature = "entra-auth")]
    if config.channels.interactive_entra_auth {
        drdynvc = drdynvc.with_dynamic_channel(crate::interactive_entra::InteractiveEntraAuthChannel::new(
            config.destination.name().to_owned(),
            input_sender.clone(),
            output_event_sender.clone(),
        ));
    }

    #[cfg(all(windows, feature = "vmconnect"))]
    if config.vmconnect_framebuffer_redirection() {
        let output_event_sender = output_event_sender.clone();
        drdynvc = drdynvc.with_dynamic_channel(ironrdp_vmconnect::FrameBufferClient::new(
            move |buffer, width, height| {
                let event = RdpOutputEvent::Image {
                    buffer,
                    width: NonZeroU16::new(width).expect("fbr validates nonzero width"),
                    height: NonZeroU16::new(height).expect("fbr validates nonzero height"),
                };
                // `Image` is `DropPolicy::LatestOnly` (see `RdpOutputEvent::drop_policy`), so
                // `try_send` always succeeds: a full queue is impossible for this variant, it
                // always just replaces whatever frame was pending. The `Full` arm below is
                // unreachable for this call site but kept for the (unlikely) case this
                // closure is ever reused for a `MustDeliver` event.
                match output_event_sender.try_send(event) {
                    Ok(()) => {}
                    Err(mpsc::error::TrySendError::Full(_)) => {
                        trace!("Dropping a Hyper-V FBR frame because the output queue is full");
                    }
                    Err(mpsc::error::TrySendError::Closed(_)) => {
                        debug!("Dropping a Hyper-V FBR frame because the output queue is closed");
                    }
                }
            },
        ));
    }

    // Attach DVC pipe proxies.
    #[cfg(feature = "dvc-pipe-proxy")]
    for proxy in &config.dvc_pipe_proxies {
        let channel_name = proxy.channel_name.clone();
        let pipe_name = proxy.pipe_name.clone();
        trace!(%channel_name, %pipe_name, "Creating DVC pipe proxy");
        drdynvc = drdynvc.with_listener(DvcPipeProxyListener {
            channel_name,
            pipe_name,
            sender: input_sender.clone(),
            active: Arc::new(AtomicBool::new(false)),
        });
    }

    // WebAuthn uses the Windows system plugin only. This path never falls back to a different
    // authenticator implementation, and replies are scoped to the channel generation.
    #[cfg(all(windows, feature = "webauthn"))]
    if config.channels.webauthn {
        let sender = input_sender.clone();
        let listener = crate::system_webauthn::listener(
            config.webauthn_parent_hwnd(),
            config.properties().remote_application_mode().unwrap_or(false),
            move |reply| {
                sender.try_send(RdpInputEvent::SystemWebAuthn(reply))
                    .map_err(|_| pdu_other_err!("send Windows WebAuthn reply"))?;
                Ok(())
            },
        );
        match listener {
            Ok(Some(listener)) => {
                drdynvc = drdynvc.with_listener(listener);
                output_event_sender.defer(RdpOutputEvent::WebAuthnAvailable(true));
            }
            Ok(None) | Err(_) => {
                warn!("Windows WebAuthn system channel is unavailable");
                output_event_sender.defer(RdpOutputEvent::WebAuthnAvailable(false));
            }
        }
    }

    // Load additional DVC COM plugins (Windows + dvc-com-plugin feature).
    #[cfg(all(windows, feature = "dvc-com-plugin"))]
    {
        for plugin_path in &config.dvc_plugins {
            #[cfg(all(windows, feature = "webauthn"))]
            if config.channels.webauthn
                && plugin_path
                    .file_name()
                    .is_some_and(|file_name| file_name.to_string_lossy().eq_ignore_ascii_case("webauthn.dll"))
            {
                debug!(
                    dll = %plugin_path.display(),
                    "Skipping explicit webauthn.dll plugin; already handled by webauthn feature"
                );
                continue;
            }

            info!(dll = %plugin_path.display(), "Loading DVC COM plugin");
            let sender_clone = input_sender.clone();
            match load_dvc_plugin_listeners(plugin_path, move || {
                let sender = sender_clone.clone();
                Box::new(move |channel_id, messages| {
                    sender
                        .try_send(RdpInputEvent::SendDvcMessages { channel_id, messages })
                        .map_err(|_| pdu_other_err!("send COM DVC messages to the event loop"))?;
                    Ok(())
                })
            }) {
                Ok(listeners) => {
                    for listener in listeners {
                        info!(channel_name = %listener.channel_name(), "Registered COM DVC channel listener");
                        drdynvc = drdynvc.with_listener(listener);
                    }
                }
                Err(e) => {
                    error!(dll = %plugin_path.display(), error = %e, "Failed to load DVC COM plugin");
                }
            }
        }
    }

    // Attach user-defined DVC channels from the extension registry.
    for attach_dvc in &config.extensions.dvc_channels {
        attach_dvc(&mut drdynvc, &config.properties);
    }

    // MS-RDPEVOR video optimized remoting and MS-RDPEGT geometry tracking.
    #[cfg(feature = "video")]
    {
        drdynvc = crate::video::attach(drdynvc, &config.channels.video, config.channels.h264_decoder.as_ref());
    }

    // MS-RDPECAM camera redirection.
    #[cfg(all(windows, feature = "camera"))]
    {
        drdynvc = crate::camera::attach(drdynvc, &config.channels.cameras, input_sender);
    }
    #[cfg(all(not(windows), feature = "camera"))]
    if config.channels.cameras.is_enabled() {
        warn!("Camera redirection is not supported on this platform");
    }

    // AUDIO_INPUT (MS-RDPEAI) microphone capture DVC.
    #[cfg(feature = "sound")]
    if config.channels.audio_capture {
        drdynvc = drdynvc.with_listener(crate::audio::AudioInputListener {
            sender: input_sender.clone(),
            config: config.channels.audio.clone(),
        });
    }

    // URBDRC (MS-RDPEUSB) USB device redirection.
    #[cfg(feature = "usb")]
    {
        #[cfg(windows)]
        let explicit = config.channels.runtime_usb;
        #[cfg(not(windows))]
        let explicit = false;

        #[cfg(windows)]
        input_sender.replace_runtime_usb(None);
        if explicit {
            #[cfg(windows)]
            if pnp_allowed {
                let (listener, control) = crate::urbdrc::runtime_urbdrc_listener(input_sender.clone());
                input_sender.replace_runtime_usb(Some(Arc::new(control)));
                drdynvc = drdynvc.with_listener(listener);
            }
        } else if let Some(usb) = config.channels.usb.as_ref().filter(|usb| pnp_allowed && usb.is_enabled()) {
            drdynvc = drdynvc.with_listener(crate::urbdrc::urbdrc_listener(usb, input_sender.clone()));
        }
    }

    // MS-RDPEPNP Plug and Play device redirection.
    #[cfg(feature = "pnp")]
    if let Some(pnp) = config.channels.pnp.as_ref().filter(|_| pnp_allowed) {
        drdynvc = crate::pnp::attach(drdynvc, pnp, input_sender);
    }

    // Audio output: one backend for the static RDPSND channel and the AUDIO_PLAYBACK_DVC channels.
    #[cfg(feature = "sound")]
    let playback = (config.channels.sound && config.connector.enable_audio_playback)
        .then(|| crate::audio::SharedPlayback::new(
            &config.channels.audio, input_sender.session_status.playback.clone(),
        ));
    #[cfg(feature = "sound")]
    if let Some(playback) = &playback {
        drdynvc = crate::audio::attach_playback(drdynvc, playback, config.audio_quality_mode.into_rdpsnd());
    }

    // Clone the connector config so we can apply runtime overrides before handing it to the
    // connector.  We want to set `enable_audio_playback` consistently with `channels.sound`.
    let mut connector_config = config.connector.clone();
    #[cfg(feature = "udp")]
    {
        connector_config.multitransport_flags = reliable_udp_multitransport_flags(enable_udp);
    }
    #[cfg(not(feature = "udp"))]
    let _ = enable_udp;

    // If sound is disabled at runtime (or the feature is off) ensure the connector doesn't
    // advertise audio support, which would confuse the server.
    #[cfg(not(feature = "sound"))]
    {
        connector_config.enable_audio_playback = false;
        connector_config.enable_audio_capture = false;
    }
    #[cfg(feature = "sound")]
    if !config.channels.sound {
        connector_config.enable_audio_playback = false;
    }
    #[cfg(feature = "sound")]
    {
        connector_config.enable_audio_capture = config.channels.audio_capture;
    }

    // Honor the runtime QOI/QOIZ codec toggles. Both codecs are compiled in and advertised by
    // default, but can be disabled at runtime; when disabled we drop them from the advertised
    // bitmap codec list so the server won't negotiate them.
    #[cfg(any(feature = "qoi", feature = "qoiz"))]
    if let Some(bitmap) = connector_config.bitmap.as_mut() {
        use ironrdp_pdu::rdp::capability_sets::CodecProperty;

        bitmap.codecs.0.retain(|codec| match codec.property {
            #[cfg(feature = "qoi")]
            CodecProperty::Qoi => config.channels.qoi,
            #[cfg(feature = "qoiz")]
            CodecProperty::QoiZ => config.channels.qoiz,
            _ => true,
        });
    }

    #[cfg(any(feature = "sound", feature = "rdpdr"))]
    let audio_playback = connector_config.enable_audio_playback;
    let rail_client = if connector_config.remote_application_mode {
        let rail_client = RailClient::new(
            connector_config.client_build,
            connector_config.desktop_size.width,
            connector_config.desktop_size.height,
        );
        let mut rail_client = if let Some(flags) = config.rail_client_status_flags {
            rail_client.with_client_status_flags(flags)
        } else {
            rail_client
        };
        if let Some(parameters) = config.rail_system_parameters.clone() {
            rail_client = rail_client
                .with_system_parameters(parameters)
                .map_err(|error| ironrdp_connector::custom_err!("RAIL system parameters", error))?;
        }
        Some(rail_client)
    } else {
        None
    };

    let server_audio = matches!(
        config.properties().audio_mode(),
        Ok(Some(ironrdp_cfg::AudioMode::PlayOnServer))
    );
    #[cfg(all(windows, feature = "private-dvc-pipe"))]
    if let Some(private_dvc) = &input_sender.private_dvc {
        private_dvc.attach(&mut drdynvc, config, input_sender)?;
    }

    let connector = ironrdp_connector::ClientConnector::new(connector_config, client_addr)
        .with_server_audio(server_audio);
    let mut connector = match config.remote_guard_mode {
        crate::config::RemoteGuardMode::Disabled => connector.with_static_channel(drdynvc),
        #[cfg(feature = "remote-guard")]
        crate::config::RemoteGuardMode::Negotiate => connector.with_remote_guard_ntlm(drdynvc, None)?,
        #[cfg(feature = "remote-guard")]
        crate::config::RemoteGuardMode::Ntlm => connector.with_remote_guard_ntlm_only(drdynvc, None)?,
        #[cfg(feature = "remote-guard")]
        crate::config::RemoteGuardMode::Kerberos => connector.with_remote_guard(drdynvc)?,
        #[cfg(not(feature = "remote-guard"))]
        _ => {
            return Err(ironrdp_connector::general_err!(
                "remote credential guard requires the experimental remote-guard build feature"
            ));
        }
    };

    #[cfg(feature = "entra-auth")]
    if config.entra_auth.is_some() {
        connector = connector.with_entra_auth();
    }

    #[cfg(all(windows, feature = "vmconnect"))]
    if config.restricted_admin {
        connector = connector.with_restricted_admin()?;
    }

    if let Some(load_balance_info) = &config.load_balance_info {
        connector = connector.with_load_balance_info(load_balance_info.clone());
    }

    connector = connector.with_cluster_data(client_cluster_data(config, enable_udp));

    if !config.remote_guard_mode.is_enabled()
        && let Some(password_cookie) = config.redirection.as_ref().and_then(|hop| hop.password_cookie.clone())
    {
        connector = connector.with_redirection_password_cookie(password_cookie);
    }

    if let Some(rail_client) = rail_client {
        connector = connector.with_static_channel(rail_client);
    }

    #[cfg(feature = "rdpdr")]
    let rdpdr_channel = if rdpdr_policy.allowed {
        build_rdpdr_channel(rdpdr_factory, &config.channels.rdpdr, rdpdr_policy)?.or_else(|| {
            config
                .channels
                .rdpdr
                .enabled
                .then(|| ironrdp_rdpdr::Rdpdr::new(Box::new(ironrdp_rdpdr::NoopRdpdrBackend), "IronRDP".to_owned()))
        })
    } else {
        None
    };
    #[cfg(feature = "rdpdr")]
    input_sender.set_rdpdr_drive_hotplug_available(
        rdpdr_channel
            .as_ref()
            .is_some_and(ironrdp_rdpdr::Rdpdr::drive_hotplug_available),
    );

    // Windows servers only issue RDPDR traffic when RDPSND is also advertised.
    #[cfg(any(feature = "sound", feature = "rdpdr"))]
    {
        #[cfg(feature = "rdpdr")]
        let rdpdr_attached = rdpdr_channel.is_some();
        #[cfg(not(feature = "rdpdr"))]
        let rdpdr_attached = false;

        if let Some(kind) = rdpsnd_backend_kind(audio_playback, rdpdr_attached) {
            match kind {
                #[cfg(feature = "sound")]
                RdpsndBackendKind::Playback => {
                    // INVARIANT: `audio_playback` is `config.channels.sound && connector.enable_audio_playback`,
                    // the condition that created `playback`, so the static channel and the dynamic
                    // channels drive the same backend.
                    let playback = playback.expect("the shared playback backend exists when audio playback is enabled");
                    connector = connector.with_static_channel(
                        ironrdp_rdpsnd::client::Rdpsnd::new(Box::new(playback))
                            .with_quality_mode(config.audio_quality_mode.into_rdpsnd())
                            .with_clock(crate::audio::clock()),
                    );
                }
                #[cfg(feature = "rdpdr")]
                RdpsndBackendKind::Noop => {
                    connector = connector.with_static_channel(
                        ironrdp_rdpsnd::client::Rdpsnd::new(Box::new(ironrdp_rdpsnd::client::NoopRdpsndBackend))
                            .with_quality_mode(config.audio_quality_mode.into_rdpsnd()),
                    );
                }
            }
        }
    }

    #[cfg(feature = "rdpdr")]
    if let Some(rdpdr_channel) = rdpdr_channel {
        connector = connector.with_static_channel(rdpdr_channel);
    }

    // Attach CLIPRDR (clipboard redirection). The backend is built fresh per connection.
    #[cfg(feature = "clipboard")]
    if let Some(factory) = cliprdr_factory {
        let backend = factory.build_cliprdr_backend();
        connector.attach_static_channel(
            ironrdp_cliprdr::Cliprdr::new(backend).with_policy(config.channels.clipboard_policy),
        );
    }

    // Attach user-defined static channels from the extension registry.
    for attach_sc in &config.extensions.static_channels {
        attach_sc(&mut connector, &config.properties);
    }

    if let Some(cookie) = auto_reconnect_cookie {
        if config.remote_guard_mode.is_enabled() {
            return Err(ironrdp_connector::general_err!(
                "remote credential guard does not support auto-reconnect cookies"
            ));
        }
        connector = connector.with_auto_reconnect_cookie(cookie.clone());
    }

    Ok(connector)
}

// ── Transport-specific connect helpers ────────────────────────────────────────

pub(crate) trait AsyncReadWrite: AsyncRead + AsyncWrite {}
impl<T> AsyncReadWrite for T where T: AsyncRead + AsyncWrite {}
pub(crate) type UpgradedFramed = ironrdp_tokio::TokioFramed<Box<dyn AsyncReadWrite + Unpin + Send + Sync>>;

// mstsc's input handler reads this threshold from the `EventsAtOnce` property, whose default is 10.
const INPUT_BATCH_EVENT_LIMIT: usize = 10;

struct FastPathInputBatcher {
    interval: Duration,
    last_send: tokio::time::Instant,
    pending: SmallVec<[FastPathInputEvent; INPUT_BATCH_EVENT_LIMIT]>,
}

impl FastPathInputBatcher {
    fn new(interval: Option<Duration>, now: tokio::time::Instant) -> Self {
        Self {
            interval: interval.unwrap_or(Duration::ZERO),
            last_send: now,
            pending: SmallVec::new(),
        }
    }

    fn deadline(&self) -> Option<tokio::time::Instant> {
        (!self.pending.is_empty()).then_some(self.last_send + self.interval)
    }

    fn queue(
        &mut self,
        events: impl IntoIterator<Item = FastPathInputEvent>,
        now: tokio::time::Instant,
    ) -> Option<SmallVec<[FastPathInputEvent; INPUT_BATCH_EVENT_LIMIT]>> {
        let mut force = false;
        for event in events {
            // Pure pointer movement may wait for the interval; relative moves are batched, never merged,
            // so their deltas still add up on the server.
            force |= !matches!(
                event,
                FastPathInputEvent::MouseEvent(MousePdu {
                    flags: PointerFlags::MOVE,
                    number_of_wheel_rotation_units: 0,
                    ..
                }) | FastPathInputEvent::MouseEventRel(MouseRelPdu {
                    flags: PointerRelFlags::MOVE,
                    ..
                })
            );
            self.pending.push(event);
        }
        if force
            || self.interval.is_zero()
            || self.pending.len() >= INPUT_BATCH_EVENT_LIMIT
            || now.duration_since(self.last_send) >= self.interval
        {
            self.flush(now)
        } else {
            None
        }
    }

    fn queue_forced(
        &mut self,
        events: impl IntoIterator<Item = FastPathInputEvent>,
        now: tokio::time::Instant,
    ) -> SmallVec<[FastPathInputEvent; INPUT_BATCH_EVENT_LIMIT]> {
        self.pending.extend(events);
        self.flush(now).unwrap_or_default()
    }

    fn flush(&mut self, now: tokio::time::Instant) -> Option<SmallVec<[FastPathInputEvent; INPUT_BATCH_EVENT_LIMIT]>> {
        if self.pending.is_empty() {
            return None;
        }
        self.last_send = now;
        Some(core::mem::take(&mut self.pending))
    }
}

#[derive(Default)]
pub(crate) struct UdpTunnel {
    #[cfg(feature = "udp")]
    transport: Option<ironrdp_rdpeudp_tokio::UdpTransport>,
    #[cfg(feature = "udp")]
    bootstrap: Option<UdpBootstrapConfig>,
    #[cfg(feature = "udp")]
    attempted_protocols: Vec<ironrdp_pdu::rdp::multitransport::RequestedProtocol>,
}

#[cfg(feature = "udp")]
#[derive(Clone)]
struct UdpBootstrapConfig {
    peer: SocketAddr,
    server_name: String,
    offer_version: ironrdp_rdpeudp::pdu::UdpVersion,
    tls: ironrdp_rdpeudp_tokio::UdpTlsConfig,
}

#[cfg(feature = "udp")]
#[derive(Default)]
struct UdpBootstrapState {
    transport: Option<ironrdp_rdpeudp_tokio::UdpTransport>,
    attempted_protocols: Vec<ironrdp_pdu::rdp::multitransport::RequestedProtocol>,
}

#[cfg(feature = "udp")]
async fn bootstrap_udp_transport(
    request: ironrdp_pdu::rdp::multitransport::MultitransportRequestPdu,
    config: UdpBootstrapConfig,
) -> ConnectorResult<ironrdp_rdpeudp_tokio::UdpTransport> {
    let mut bootstrap = ironrdp_rdpeudp_tokio::MultitransportBootstrap::new(request);
    bootstrap
        .connect(
            config.peer,
            config.server_name,
            ironrdp_rdpeudp::ConnectionConfig {
                offer_version: config.offer_version,
                ..ironrdp_rdpeudp::ConnectionConfig::default()
            },
            config.tls,
        )
        .await
        .map_err(|error| {
            let failure = match error.kind() {
                ironrdp_rdpeudp_tokio::UdpTransportErrorKind::Socket(_) => "socket",
                ironrdp_rdpeudp_tokio::UdpTransportErrorKind::Handshake(_) => "handshake",
                ironrdp_rdpeudp_tokio::UdpTransportErrorKind::HandshakeTimeout => "handshake-timeout",
                ironrdp_rdpeudp_tokio::UdpTransportErrorKind::Tls(_) => "tls",
                ironrdp_rdpeudp_tokio::UdpTransportErrorKind::TlsTimeout => "tls-timeout",
                ironrdp_rdpeudp_tokio::UdpTransportErrorKind::Rdpemt(_) => "rdpemt",
                ironrdp_rdpeudp_tokio::UdpTransportErrorKind::TunnelTimeout => "tunnel-timeout",
                ironrdp_rdpeudp_tokio::UdpTransportErrorKind::TunnelRejected { .. } => "tunnel-rejected",
                ironrdp_rdpeudp_tokio::UdpTransportErrorKind::DriverPanic => "driver-panic",
                ironrdp_rdpeudp_tokio::UdpTransportErrorKind::Driver(_) => "driver",
                ironrdp_rdpeudp_tokio::UdpTransportErrorKind::UnsupportedProtocol { .. } => "unsupported-protocol",
                ironrdp_rdpeudp_tokio::UdpTransportErrorKind::PayloadTooLarge { .. } => "payload-too-large",
                _ => "unknown",
            };
            warn!(failure, "UDP multitransport bootstrap failed");
            ironrdp_connector::custom_err!("UDP multitransport bootstrap", error)
        })?;
    bootstrap
        .take_transport()
        .ok_or_else(|| ironrdp_connector::general_err!("successful UDP bootstrap did not produce a transport"))
}

pub(crate) type ConnectOutput = (ConnectionOutcome, UpgradedFramed, UdpTunnel);

/// Opens a TCP connection, abandoning each resolved address after `attempt_timeout`.
async fn connect_tcp(dest: &str, attempt_timeout: Option<Duration>) -> io::Result<TcpStream> {
    let Some(attempt_timeout) = attempt_timeout else {
        let stream = TcpStream::connect(dest).await?;
        let _ = stream.set_nodelay(true);
        return Ok(stream);
    };

    let mut last_error = None;
    for address in tokio::net::lookup_host(dest).await? {
        match tokio::time::timeout(attempt_timeout, TcpStream::connect(address)).await {
            Ok(Ok(stream)) => {
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Ok(Err(error)) => last_error = Some(error),
            Err(_) => {
                last_error = Some(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("{address} did not accept the connection within {attempt_timeout:?}"),
                ));
            }
        }
    }
    Err(last_error.unwrap_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("{dest} resolved to no address"))))
}

fn is_restricted_admin(config: &Config) -> bool {
    #[cfg(all(windows, feature = "vmconnect"))]
    {
        config.restricted_admin
    }
    #[cfg(not(all(windows, feature = "vmconnect")))]
    {
        let _ = config;
        false
    }
}

/// Direct TCP → TLS connection (no gateway).
async fn connect_direct(
    config: &Config,
    input_sender: &RdpInputSender,
    output_event_sender: &crate::output_channel::OutputEventSender,
    cliprdr_factory: CliprdrFactoryRef<'_>,
    rdpdr_factory: RdpdrFactoryRef<'_>,
    auto_reconnect_cookie: Option<&ServerAutoReconnect>,
) -> ConnectorResult<ConnectOutput> {
    let socket = tcp_connect_destination(config)
        .await
        .map_err(|error| ironrdp_connector::custom_err!("TCP connect", error))?;
    match connect_direct_on_socket_with_tls(
        config,
        socket,
        input_sender,
        output_event_sender,
        cliprdr_factory,
        rdpdr_factory,
        auto_reconnect_cookie,
        false,
        false,
    )
    .await
    {
        Ok(output) => Ok(output),
        Err(error)
            if !is_restricted_admin(config)
                && config.connector.enable_credssp
                && !config.connector.enable_standard_rdp_security
                && is_hybrid_ex_fallback_retryable_error(&error) =>
        {
            debug!("HYBRID_EX negotiation/early-auth failed; retrying with HYBRID (CredSSP)");
            let socket = tcp_connect_destination(config)
                .await
                .map_err(|error| ironrdp_connector::custom_err!("TCP connect", error))?;
            connect_direct_on_socket_with_tls(
                config,
                socket,
                input_sender,
                output_event_sender,
                cliprdr_factory,
                rdpdr_factory,
                auto_reconnect_cookie,
                false,
                true,
            )
            .await
        }
        Err(error) if !is_restricted_admin(config) && is_tls_compat_retryable_error(&error) => {
            debug!("TLS upgrade reset/rejected by peer; retrying with TLS 1.2 compatibility mode");
            let socket = tcp_connect_destination(config)
                .await
                .map_err(|error| ironrdp_connector::custom_err!("TCP connect", error))?;
            connect_direct_on_socket_with_tls(
                config,
                socket,
                input_sender,
                output_event_sender,
                cliprdr_factory,
                rdpdr_factory,
                auto_reconnect_cookie,
                true,
                false,
            )
            .await
        }
        Err(error) => Err(error),
    }
}

async fn connect_direct_on_socket(
    config: &Config,
    socket: (TcpStream, bool),
    input_sender: &RdpInputSender,
    output_event_sender: &crate::output_channel::OutputEventSender,
    cliprdr_factory: CliprdrFactoryRef<'_>,
    rdpdr_factory: RdpdrFactoryRef<'_>,
    auto_reconnect_cookie: Option<&ServerAutoReconnect>,
) -> ConnectorResult<ConnectOutput> {
    connect_direct_on_socket_with_tls(
        config,
        socket,
        input_sender,
        output_event_sender,
        cliprdr_factory,
        rdpdr_factory,
        auto_reconnect_cookie,
        false,
        false,
    )
    .await
}

#[expect(
    clippy::too_many_arguments,
    reason = "transport connect helper carries tls/protocol fallback flags"
)]
async fn connect_direct_on_socket_with_tls(
    config: &Config,
    (stream, direct_route): (TcpStream, bool),
    input_sender: &RdpInputSender,
    output_event_sender: &crate::output_channel::OutputEventSender,
    cliprdr_factory: CliprdrFactoryRef<'_>,
    rdpdr_factory: RdpdrFactoryRef<'_>,
    auto_reconnect_cookie: Option<&ServerAutoReconnect>,
    tls_compat: bool,
    force_no_hybrid_ex: bool,
) -> ConnectorResult<ConnectOutput> {
    #[cfg(feature = "vmconnect")]
    let pcb_deadline = tokio::time::Instant::now() + ironrdp_vmconnect::PCB_TRANSMIT_DEADLINE;
    let route = if direct_route { ConnectionRoute::Direct } else { ConnectionRoute::Proxy };
    report_connection_stage(output_event_sender, ConnectionStage::Target(route)).await?;
    let client_addr = stream
        .local_addr()
        .map_err(|e| ironrdp_connector::custom_err!("get socket local address", e))?;
    let framed = ironrdp_tokio::TokioFramed::new(stream);
    #[cfg(feature = "udp")]
    let enable_udp = direct_route && config.udp_transport_enabled && !config.connector.enable_standard_rdp_security && {
        #[cfg(feature = "vmconnect")]
        {
            config.vm_id().is_none()
        }
        #[cfg(not(feature = "vmconnect"))]
        {
            true
        }
    };
    #[cfg(not(feature = "udp"))]
    let enable_udp = { let _ = direct_route; false };
    #[cfg(feature = "udp")]
    let udp_peer = if enable_udp {
        Some(
            framed
                .get_inner()
                .0
                .peer_addr()
                .map_err(|e| ironrdp_connector::custom_err!("get socket peer address", e))?,
        )
    } else {
        None
    };

    let connector = build_connector(
        config,
        client_addr,
        (input_sender, output_event_sender),
        cliprdr_factory,
        rdpdr_factory,
        RdpdrDevicePolicy::ALLOW_ALL,
        true,
        enable_udp,
        auto_reconnect_cookie,
    )?;
    #[cfg(feature = "vmconnect")]
    if config.vm_id().is_some() {
        return Box::pin(vmconnect_handshake_and_finalize(
            framed,
            connector,
            config,
            pcb_deadline,
        ))
        .await;
    }
    #[cfg(not(feature = "udp"))]
    let udp_peer = None;
    Box::pin(security_upgrade_and_finalize_with_tls(
        framed,
        connector,
        config,
        output_event_sender,
        udp_peer,
        tls_compat,
        force_no_hybrid_ex,
    ))
    .await
}

/// Opens the TCP connection of a direct transport.
///
/// After a server redirection, the target's hosts are tried in order of preference.
async fn tcp_connect_destination(config: &Config) -> io::Result<(TcpStream, bool)> {
    let port = config.destination.port();
    let hosts = config
        .redirection
        .as_ref()
        .map(|hop| hop.connect_hosts.as_slice())
        .filter(|hosts| !hosts.is_empty());
    let Some(hosts) = hosts else {
        return if let Some(connect) = &config.tcp_connector {
            connect(config.destination.name().to_owned(), port, config.tcp_connect_attempt_timeout).await
        } else {
            connect_tcp(&config.destination.to_string(), config.tcp_connect_attempt_timeout).await.map(|stream| (stream, true))
        };
    };

    let mut last_error = None;
    for host in hosts {
        // Bracket IPv6 literals so the host and port stay separable.
        let address = if host.contains(':') && !host.starts_with('[') {
            format!("[{host}]:{port}")
        } else {
            format!("{host}:{port}")
        };
        let result = if let Some(connect) = &config.tcp_connector {
            connect(host.to_owned(), port, config.tcp_connect_attempt_timeout).await
        } else {
            connect_tcp(&address, config.tcp_connect_attempt_timeout).await.map(|stream| (stream, true))
        };
        match result {
            Ok(stream) => {
                debug!(%host, port, "Connected to the redirection target");
                return Ok(stream);
            }
            Err(error) => {
                debug!(%host, port, %error, "Redirection target host is unreachable");
                last_error = Some(error);
            }
        }
    }
    Err(last_error.unwrap_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no redirection target host")))
}

/// Windows named-pipe RDP stream (e.g. Windows Sandbox `\\.\pipe\{VMId}`).
///
/// Opens a duplex byte-mode client pipe and runs the connector. When TLS/CredSSP are disabled
/// (Sandbox NamedPipe default), negotiation stays on PROTOCOL_RDP with ENCRYPTION_LEVEL_NONE.
#[cfg(windows)]
async fn connect_named_pipe(
    config: &Config,
    pipe_path: &str,
    input_sender: &RdpInputSender,
    output_event_sender: &crate::output_channel::OutputEventSender,
    cliprdr_factory: CliprdrFactoryRef<'_>,
    rdpdr_factory: RdpdrFactoryRef<'_>,
    auto_reconnect_cookie: Option<&ServerAutoReconnect>,
) -> ConnectorResult<ConnectOutput> {
    use tokio::net::windows::named_pipe::ClientOptions;

    let path = if pipe_path.starts_with(r"\\.\pipe\") || pipe_path.starts_with(r"\\?\pipe\") {
        pipe_path.to_owned()
    } else {
        format!(r"\\.\pipe\{pipe_path}")
    };

    info!(%path, "Connecting over Windows named pipe");

    let stream = ClientOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .map_err(|e| ironrdp_connector::custom_err!("named pipe connect", e))?;

    // Named pipes have no socket address; use a dummy loopback address for Client Info.
    let client_addr = SocketAddr::from(([127, 0, 0, 1], 0));
    let framed = ironrdp_tokio::TokioFramed::new(stream);
    let connector = build_connector(
        config,
        client_addr,
        (input_sender, output_event_sender),
        cliprdr_factory,
        rdpdr_factory,
        RdpdrDevicePolicy::ALLOW_ALL,
        true,
        false,
        auto_reconnect_cookie,
    )?;

    Box::pin(security_upgrade_and_finalize(framed, connector, config, output_event_sender, None)).await
}

/// RDS gateway TCP → gateway auth → TLS connection.
#[cfg(feature = "gateway")]
async fn connect_gateway(
    config: &mut Config,
    gw: &crate::config::GatewayConfig,
    input_sender: &RdpInputSender,
    output_event_sender: &crate::output_channel::OutputEventSender,
    cliprdr_factory: CliprdrFactoryRef<'_>,
    rdpdr_factory: RdpdrFactoryRef<'_>,
    auto_reconnect_cookie: Option<&ServerAutoReconnect>,
) -> ConnectorResult<ConnectOutput> {
    #[cfg(feature = "entra-auth")]
    if config.properties.get::<i64>("gatewaybrokeringtype") == Some(1) {
        return crate::avd::connect_avd_gateway(
            config,
            gw,
            input_sender,
            output_event_sender,
            cliprdr_factory,
            rdpdr_factory,
            auto_reconnect_cookie,
        )
        .await;
    }

    let gw_target = gateway_connect_target(config, gw);

    let (gw_stream, client_addr) = ironrdp_mstsgu::GwClient::connect_with_port_and_certificate_validation(
        &gw_target,
        &config.connector.client_name,
        config.destination.port(),
        config.certificate_validation(),
        config.certificate_validation_callback().cloned(),
    )
    .await
    .map_err(|e| ironrdp_connector::custom_err!("GW connect", e))?;

    let tunnel_policy = gw_stream.tunnel_policy().clone();
    finish_gateway_connection(
        config,
        gw_stream,
        GatewayConnectionInfo {
            client_addr,
            tunnel_policy: GatewayTunnelPolicy::Http(tunnel_policy),
            udp_peer: None,
        },
        (input_sender, output_event_sender),
        cliprdr_factory,
        rdpdr_factory,
        auto_reconnect_cookie,
    )
    .await
}

#[cfg(feature = "gateway")]
async fn connect_gateway_rpch(
    config: &Config,
    gw: &crate::config::GatewayConfig,
    input_sender: &RdpInputSender,
    output_event_sender: &crate::output_channel::OutputEventSender,
    cliprdr_factory: CliprdrFactoryRef<'_>,
    rdpdr_factory: RdpdrFactoryRef<'_>,
    auto_reconnect_cookie: Option<&ServerAutoReconnect>,
) -> ConnectorResult<ConnectOutput> {
    let gw_target = gateway_connect_target(config, gw);
    let (gw_stream, client_addr) = ironrdp_mstsgu::RpchStream::connect_with_port_and_certificate_validation(
        &gw_target,
        &config.connector.client_name,
        config.destination.port(),
        config.certificate_validation(),
        config.certificate_validation_callback().cloned(),
    )
    .await
    .map_err(|e| ironrdp_connector::custom_err!("RPCH gateway connect", e))?;
    let redirection_flags = gw_stream.redirection_flags();
    let gw_stream = SyncGatewayStream(std::sync::Mutex::new(gw_stream));
    finish_gateway_connection(
        config,
        gw_stream,
        GatewayConnectionInfo {
            client_addr,
            tunnel_policy: GatewayTunnelPolicy::Rpch(redirection_flags),
            udp_peer: None,
        },
        (input_sender, output_event_sender),
        cliprdr_factory,
        rdpdr_factory,
        auto_reconnect_cookie,
    )
    .await
}

#[cfg(feature = "gateway")]
fn gateway_connect_target(config: &Config, gw: &crate::config::GatewayConfig) -> ironrdp_mstsgu::GwConnectTarget {
    ironrdp_mstsgu::GwConnectTarget {
        gw_endpoint: gw.endpoint.clone(),
        gw_user: gw.username.clone(),
        gw_pass: gw.password.clone(),
        smart_card: {
            #[cfg(all(windows, feature = "smartcard-logon"))]
            { config.gateway_smart_card.clone().map(Box::new) }
            #[cfg(not(all(windows, feature = "smartcard-logon")))]
            { None }
        },
        server: config.destination.name().to_owned(),
    }
}

#[cfg(feature = "gateway")]
pub(crate) enum GatewayTunnelPolicy {
    Http(ironrdp_mstsgu::GwTunnelPolicy),
    Rpch(ironrdp_mstsgu::GwRpchRedirectionFlags),
}

#[cfg(feature = "gateway")]
pub(crate) struct GatewayConnectionInfo {
    pub(crate) client_addr: SocketAddr,
    pub(crate) tunnel_policy: GatewayTunnelPolicy,
    pub(crate) udp_peer: Option<SocketAddr>,
}

#[cfg(feature = "gateway")]
pub(crate) struct SyncGatewayStream<S>(pub(crate) std::sync::Mutex<S>);

#[cfg(feature = "gateway")]
impl<S> SyncGatewayStream<S> {
    fn get_mut(&mut self) -> io::Result<&mut S> {
        self.0
            .get_mut()
            .map_err(|_| io::Error::other("gateway stream mutex poisoned"))
    }
}

#[cfg(feature = "gateway")]
impl<S: AsyncRead + Unpin> AsyncRead for SyncGatewayStream<S> {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        match self.get_mut().get_mut() {
            Ok(stream) => Pin::new(stream).poll_read(cx, buf),
            Err(error) => Poll::Ready(Err(error)),
        }
    }
}

#[cfg(feature = "gateway")]
impl<S: AsyncWrite + Unpin> AsyncWrite for SyncGatewayStream<S> {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        match self.get_mut().get_mut() {
            Ok(stream) => Pin::new(stream).poll_write(cx, buf),
            Err(error) => Poll::Ready(Err(error)),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut().get_mut() {
            Ok(stream) => Pin::new(stream).poll_flush(cx),
            Err(error) => Poll::Ready(Err(error)),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut().get_mut() {
            Ok(stream) => Pin::new(stream).poll_shutdown(cx),
            Err(error) => Poll::Ready(Err(error)),
        }
    }
}

#[cfg(feature = "gateway")]
pub(crate) async fn finish_gateway_connection<S>(
    config: &Config,
    gw_stream: S,
    connection_info: GatewayConnectionInfo,
    event_senders: (&RdpInputSender, &crate::output_channel::OutputEventSender),
    cliprdr_factory: CliprdrFactoryRef<'_>,
    rdpdr_factory: RdpdrFactoryRef<'_>,
    auto_reconnect_cookie: Option<&ServerAutoReconnect>,
) -> ConnectorResult<ConnectOutput>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static,
{
    let GatewayConnectionInfo {
        client_addr,
        tunnel_policy,
        udp_peer,
    } = connection_info;
    let (input_sender, output_event_sender) = event_senders;
    let route = match &tunnel_policy {
        GatewayTunnelPolicy::Http(_) => ConnectionRoute::GatewayHttp,
        GatewayTunnelPolicy::Rpch(_) => ConnectionRoute::GatewayRpch,
    };
    report_connection_stage(output_event_sender, ConnectionStage::Target(route)).await?;
    #[cfg(any(feature = "clipboard", feature = "rdpdr", feature = "usb", feature = "pnp"))]
    let gateway_redirection_policy = match tunnel_policy {
        GatewayTunnelPolicy::Http(policy) => GatewayRedirectionPolicy::from_flags(policy.redirection_flags),
        GatewayTunnelPolicy::Rpch(flags) => GatewayRedirectionPolicy::from_rpch_flags(flags),
    };
    #[cfg(feature = "clipboard")]
    let cliprdr_factory = {
        if gateway_redirection_policy.disables_clipboard() && cliprdr_factory.is_some() {
            debug!(
                redirection_flags = ?gateway_redirection_policy.flags(),
                "Suppressing CLIPRDR due to gateway device-redirection policy"
            );
        }
        (!gateway_redirection_policy.disables_clipboard())
            .then_some(cliprdr_factory)
            .flatten()
    };
    #[cfg(feature = "rdpdr")]
    let rdpdr_policy = RdpdrDevicePolicy {
        allowed: !gateway_redirection_policy.disables_all(),
        drives: !gateway_redirection_policy.disables_drive(),
        printers: !gateway_redirection_policy.disables_printer(),
        ports: !gateway_redirection_policy.disables_port(),
    };
    #[cfg(feature = "rdpdr")]
    let rdpdr_factory = {
        if rdpdr_factory.is_some() {
            let redirection_flags = gateway_redirection_policy.flags();
            if gateway_redirection_policy.disables_all() {
                debug!(
                    ?redirection_flags,
                    "Suppressing RDPDR due to gateway device-redirection policy"
                );
            } else {
                if !rdpdr_policy.drives {
                    debug!(
                        ?redirection_flags,
                        "Suppressing RDPDR drive redirection due to gateway device-redirection policy"
                    );
                }
                if !rdpdr_policy.printers {
                    debug!(
                        ?redirection_flags,
                        "Suppressing RDPDR printer redirection due to gateway device-redirection policy"
                    );
                }
                if !rdpdr_policy.ports {
                    debug!(
                        ?redirection_flags,
                        "Suppressing RDPDR port redirection due to gateway device-redirection policy"
                    );
                }
            }
        }
        (!gateway_redirection_policy.disables_all())
            .then_some(rdpdr_factory)
            .flatten()
    };
    #[cfg(not(feature = "rdpdr"))]
    let rdpdr_policy = RdpdrDevicePolicy::ALLOW_ALL;
    #[cfg(any(feature = "usb", feature = "pnp"))]
    let pnp_allowed = {
        let allowed = !gateway_redirection_policy.disables_pnp();
        #[cfg(feature = "usb")]
        if !allowed && config.channels.usb.is_some() {
            debug!(
                redirection_flags = ?gateway_redirection_policy.flags(),
                "Suppressing URBDRC USB redirection due to gateway device-redirection policy"
            );
        }
        #[cfg(feature = "pnp")]
        if !allowed && config.channels.pnp.is_some() {
            debug!(
                redirection_flags = ?gateway_redirection_policy.flags(),
                "Suppressing PnP device redirection due to gateway device-redirection policy"
            );
        }
        allowed
    };
    #[cfg(not(any(feature = "usb", feature = "pnp")))]
    let pnp_allowed = true;
    #[cfg(not(any(feature = "clipboard", feature = "rdpdr", feature = "usb", feature = "pnp")))]
    match tunnel_policy {
        GatewayTunnelPolicy::Http(_policy) => {}
        GatewayTunnelPolicy::Rpch(_flags) => {}
    }

    let framed = ironrdp_tokio::TokioFramed::new(gw_stream);

    let connector = build_connector(
        config,
        client_addr,
        (input_sender, output_event_sender),
        cliprdr_factory,
        rdpdr_factory,
        rdpdr_policy,
        pnp_allowed,
        udp_peer.is_some(),
        auto_reconnect_cookie,
    )?;
    #[cfg(feature = "vmconnect")]
    if config.vm_id().is_some() {
        // The Hyper-V TCP connection is created by the gateway during channel-create, so
        // the MS-RDPEPS PCB deadline starts once that channel is established.
        let pcb_deadline = tokio::time::Instant::now() + ironrdp_vmconnect::PCB_TRANSMIT_DEADLINE;
        return Box::pin(vmconnect_handshake_and_finalize(
            framed,
            connector,
            config,
            pcb_deadline,
        ))
        .await;
    }
    Box::pin(security_upgrade_and_finalize_with_tls(
        framed,
        connector,
        config,
        output_event_sender,
        udp_peer,
        false,
        false,
    ))
    .await
}

#[cfg(feature = "rustls")]
struct TrustedRdCleanPath {
    policy: crate::rdcleanpath_probe::ProbePolicy,
    proxy_token: zeroize::Zeroizing<String>,
}

#[cfg(feature = "rustls")]
async fn connect_trusted_rdcleanpath(
    config: &Config,
    route: TrustedRdCleanPath,
    (input, output): (&RdpInputSender, &crate::output_channel::OutputEventSender),
    cliprdr_factory: CliprdrFactoryRef<'_>,
    rdpdr_factory: RdpdrFactoryRef<'_>,
) -> ConnectorResult<ConnectOutput> {
    let operation = async {
        report_connection_stage(output, ConnectionStage::Target(ConnectionRoute::Proxy)).await?;
        let url = route.policy.proxy();
        let hostname = url.host_str().ok_or_else(|| ironrdp_connector::general_err!("missing RD Clean Path proxy host"))?;
        let port = url.port_or_known_default().unwrap_or(443);
        let tcp = if let Some(connect) = &config.tcp_connector {
            connect(hostname.to_owned(), port, config.tcp_connect_attempt_timeout).await
                .map_err(|error| ironrdp_connector::custom_err!("RD Clean Path proxy TCP", error))?
                .0
        } else {
            TcpStream::connect((hostname, port)).await
                .map_err(|error| ironrdp_connector::custom_err!("RD Clean Path proxy TCP", error))?
        };
        let local_addr = tcp.local_addr()
            .map_err(|error| ironrdp_connector::custom_err!("RD Clean Path local TCP address", error))?;
        let (tls, _) = ironrdp_tls::upgrade_with_certificate_validation(
            tcp, hostname, ironrdp_tls::CertificateValidation::Strict,
        ).await.map_err(|error| ironrdp_connector::custom_err!("RD Clean Path proxy TLS", error))?;
        let ws_config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
            .max_message_size(Some(4 * 1024 * 1024))
            .max_frame_size(Some(4 * 1024 * 1024));
        let (socket, _) = tokio_tungstenite::client_async_with_config(url.as_str(), tls, Some(ws_config))
            .await.map_err(|_| ironrdp_connector::general_err!("RD Clean Path proxy WebSocket rejected the upgrade"))?;
        let connector = build_connector(
            config, local_addr, (input, output), cliprdr_factory, rdpdr_factory,
            RdpdrDevicePolicy::ALLOW_ALL, true, false, None,
        )?;
        Ok::<_, ironrdp_connector::ConnectorError>((socket, connector))
    };
    // The route owns its non-reusable token. Keep it out of the proxy handshake.
    let (socket, connector) = tokio::time::timeout(Duration::from_secs(15), operation).await
        .map_err(|_| ironrdp_connector::general_err!("RD Clean Path proxy connection timed out"))??;
    finish_trusted_rdcleanpath(socket, connector, route, config, output).await
}

#[cfg(feature = "rustls")]
async fn finish_trusted_rdcleanpath<S>(
    mut socket: tokio_tungstenite::WebSocketStream<S>,
    mut connector: ironrdp_connector::ClientConnector,
    route: TrustedRdCleanPath,
    config: &Config,
    output: &crate::output_channel::OutputEventSender,
) -> ConnectorResult<ConnectOutput>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static,
{
    use ironrdp_connector::Sequence as _;
    use ironrdp_pdu::nego::SecurityProtocol;
    use futures_util::{SinkExt as _, StreamExt as _};
    use tokio_tungstenite::tungstenite::Message;
    use zeroize::{Zeroize as _, Zeroizing};

    if route.policy.target() != &config.destination {
        return Err(ironrdp_connector::general_err!("RD Clean Path target mismatch"));
    }

    // X.224 normally includes the username as a cookie. Restore credentials only in memory.
    let credentials = std::mem::replace(&mut connector.config.credentials,
        ironrdp_connector::Credentials::UsernamePassword { username: String::new(), password: String::new() });
    connector.config.enable_tls = false;
    let mut x224 = WriteBuf::new();
    let negotiation = connector.step_no_input(&mut x224);
    connector.config.credentials = credentials;
    connector.config.enable_tls = true;
    negotiation?;

    let TrustedRdCleanPath { policy, mut proxy_token } = route;
    let mut request = ironrdp_rdcleanpath::RDCleanPathPdu::new_request(
        x224.filled().to_vec(), config.destination.to_string(), String::new(), None,
    ).map_err(|_| ironrdp_connector::general_err!("could not build RD Clean Path request"))?;
    request.proxy_auth = Some(std::mem::take(&mut *proxy_token));
    drop(proxy_token);
    let encoded = request.to_der().map(Zeroizing::new);
    request.proxy_auth.zeroize();
    drop(request);
    let encoded = encoded.map_err(|_| ironrdp_connector::general_err!("could not encode RD Clean Path request"))?;

    let packet = tokio_tungstenite::tungstenite::Bytes::from_owner(encoded);
    tokio::time::timeout(Duration::from_secs(15), socket.send(
        tokio_tungstenite::tungstenite::Message::Binary(packet)
    )).await.map_err(|_| ironrdp_connector::general_err!("RD Clean Path request timed out"))?
        .map_err(|_| ironrdp_connector::general_err!("could not send RD Clean Path request"))?;
    // Validate the complete WebSocket message before turning the transport
    // into a byte stream. The adapter can retain an unread message suffix
    // that would not be visible in TokioFramed's own buffer.
    let response = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            match socket.next().await {
                Some(Ok(Message::Binary(response)))
                    if (1..=crate::rdcleanpath_probe::MAX_RESPONSE_BYTES).contains(&response.len()) =>
                {
                    return Ok(response);
                }
                Some(Ok(Message::Ping(_))) => {
                    socket.flush().await.map_err(|_| {
                        ironrdp_connector::general_err!("could not acknowledge RD Clean Path proxy ping")
                    })?;
                }
                Some(Ok(Message::Pong(_))) => {}
                _ => return Err(ironrdp_connector::general_err!("invalid RD Clean Path proxy response message")),
            }
        }
    }).await.map_err(|_| ironrdp_connector::general_err!("RD Clean Path probe timed out"))??;
    let (protocol, x224_response) = policy.inspect_relay_response(
        policy.proxy(), &config.destination, &response,
    ).map_err(|_| ironrdp_connector::general_err!("RD Clean Path proxy metadata did not match the target policy"))?;
    if !matches!(protocol, SecurityProtocol::HYBRID | SecurityProtocol::HYBRID_EX) {
        return Err(ironrdp_connector::general_err!("RD Clean Path requires CredSSP"));
    }
    let target_key = policy.pinned_target_key()
        .ok_or_else(|| ironrdp_connector::general_err!("RD Clean Path target pin has no usable public key"))?;
    x224.clear();
    connector.step(&x224_response, None, &mut x224)?;
    let should_upgrade = ironrdp_tokio::skip_connect_begin(&mut connector);
    let upgraded = ironrdp_tokio::mark_as_upgraded(should_upgrade, &mut connector);
    output.send(RdpOutputEvent::NegotiatedSecurity(protocol)).await
        .map_err(|_| ironrdp_connector::general_err!("RD Clean Path output closed"))?;

    let mut framed = ironrdp_tokio::TokioFramed::new(crate::ws::binary_websocket_compat(socket));
    let result = ironrdp_tokio::connect_finalize(
        upgraded, connector, &mut framed, &mut AuthNetworkClient::default(),
        (&config.destination).into(), target_key, config.kerberos_config.clone(),
    ).await?;
    let (stream, bytes) = framed.into_inner();
    let stream: Box<dyn AsyncReadWrite + Unpin + Send + Sync> = Box::new(stream);
    Ok((result, ironrdp_tokio::TokioFramed::new_with_leftover(stream, bytes), UdpTunnel::default()))
}

/// RDCleanPath WebSocket → RDCleanPath handshake connection.
async fn connect_rdcleanpath_transport(
    config: &Config,
    rdcp: &RDCleanPathConfig,
    input_sender: &RdpInputSender,
    output_event_sender: &crate::output_channel::OutputEventSender,
    cliprdr_factory: CliprdrFactoryRef<'_>,
    rdpdr_factory: RdpdrFactoryRef<'_>,
    auto_reconnect_cookie: Option<&ServerAutoReconnect>,
) -> ConnectorResult<ConnectOutput> {
    if config.remote_guard_mode.is_enabled() {
        return Err(ironrdp_connector::general_err!(
            "remote credential guard requires a validated TLS connection to the RDP server and is not supported with RDCleanPath"
        ));
    }
    let hostname = rdcp
        .url
        .host_str()
        .ok_or_else(|| ironrdp_connector::general_err!("host missing from the URL"))?;
    let port = rdcp.url.port_or_known_default().unwrap_or(443);

    let socket = TcpStream::connect((hostname, port))
        .await
        .map_err(|e| ironrdp_connector::custom_err!("TCP connect", e))?;
    socket
        .set_nodelay(true)
        .map_err(|e| ironrdp_connector::custom_err!("set TCP_NODELAY", e))?;
    let client_addr = socket
        .local_addr()
        .map_err(|e| ironrdp_connector::custom_err!("get socket local address", e))?;

    let (ws, _) = tokio_tungstenite::client_async_tls(rdcp.url.as_str(), socket)
        .await
        .map_err(|e| ironrdp_connector::custom_err!("WS connect", e))?;
    let ws = crate::ws::websocket_compat(ws);
    let mut framed = ironrdp_tokio::TokioFramed::new(ws);

    let mut connector = build_connector(
        config,
        client_addr,
        (input_sender, output_event_sender),
        cliprdr_factory,
        rdpdr_factory,
        RdpdrDevicePolicy::ALLOW_ALL,
        true,
        false,
        auto_reconnect_cookie,
    )?;

    let destination = config.destination.to_string();
    let mut network_client = AuthNetworkClient::default();
    let server_name = ironrdp_connector::ServerName::from(&config.destination);
    let (upgraded, server_public_key) = rdcleanpath_handshake(
        &mut framed,
        &mut connector,
        &mut network_client,
        RDCleanPathHandshakeParams {
            server_name: server_name.clone(),
            destination,
            proxy_auth_token: rdcp.auth_token.clone(),
            #[cfg(feature = "vmconnect")]
            vmconnect: config
                .vm_id()
                .zip(config.vmconnect_mode())
                .map(|(id, mode)| (id.to_owned(), mode)),
            kerberos_config: config.kerberos_config.clone(),
        },
    )
    .await?;

    let connection_result = ironrdp_tokio::connect_finalize(
        upgraded,
        connector,
        &mut framed,
        &mut network_client,
        server_name,
        server_public_key,
        config.kerberos_config.clone(),
    )
    .await?;

    let (ws, leftover_bytes) = framed.into_inner();
    let erased_stream: Box<dyn AsyncReadWrite + Unpin + Send + Sync> = Box::new(ws);
    let upgraded_framed = ironrdp_tokio::TokioFramed::new_with_leftover(erased_stream, leftover_bytes);

    Ok((connection_result, upgraded_framed, UdpTunnel::default()))
}

// ── Shared security upgrade + finalize ────────────────────────────────────────

fn require_empty_plaintext_buffer(buffer: &[u8]) -> ConnectorResult<()> {
    if !buffer.is_empty() {
        return Err(ironrdp_connector::general_err!("unexpected plaintext at the RDP TLS boundary"));
    }
    Ok(())
}

#[cfg(feature = "rustls")]
fn is_tls_compat_retryable_error(error: &ConnectorError) -> bool {
    use std::error::Error as _;

    if !error.report().to_string().contains("[TLS upgrade]") {
        return false;
    }
    let mut cause = error.source();
    while let Some(err) = cause {
        if let Some(io_err) = err.downcast_ref::<io::Error>() {
            if matches!(
                io_err.kind(),
                io::ErrorKind::ConnectionReset
                    | io::ErrorKind::UnexpectedEof
                    | io::ErrorKind::BrokenPipe
                    | io::ErrorKind::ConnectionAborted
            ) {
                return true;
            }
        }
        let msg = err.to_string().to_ascii_lowercase();
        if msg.contains("handshakefailure")
            || msg.contains("handshake failure")
            || msg.contains("protocolversion")
            || msg.contains("protocol version")
            || msg.contains("insufficientsecurity")
            || msg.contains("internalerror")
            || msg.contains("decodeerror")
        {
            return true;
        }
        cause = err
            .downcast_ref::<io::Error>()
            .and_then(io::Error::get_ref)
            .map(|inner| inner as &(dyn std::error::Error + 'static))
            .or_else(|| err.source());
    }
    false
}

#[cfg(not(feature = "rustls"))]
fn is_tls_compat_retryable_error(_error: &ConnectorError) -> bool {
    false
}

fn is_hybrid_ex_fallback_retryable_error(error: &ConnectorError) -> bool {
    let text = error.report().to_string().to_ascii_lowercase();
    if text.contains("earlyuserauth")
        || text.contains("early user auth")
        || text.contains("hybrid_ex")
        || text.contains("hybridex")
    {
        return true;
    }
    if text.contains("credssp") && (text.contains("unexpected eof") || text.contains("connection reset")) {
        return true;
    }
    false
}

fn is_egfx_dvc_error(error: &SessionError) -> bool {
    let text = error.report().to_string().to_ascii_lowercase();
    text.contains("egfx")
        || text.contains("rdpgfx")
        || text.contains("graphics pipeline")
        || text.contains("avc420")
        || text.contains("avc444")
}

fn modifier_release_events() -> [FastPathInputEvent; 8] {
    use ironrdp_pdu::input::fast_path::KeyboardFlags;
    let rel = KeyboardFlags::RELEASE;
    let ext_rel = KeyboardFlags::EXTENDED | KeyboardFlags::RELEASE;
    [
        FastPathInputEvent::KeyboardEvent(rel, 0x2A),
        FastPathInputEvent::KeyboardEvent(rel, 0x36),
        FastPathInputEvent::KeyboardEvent(rel, 0x1D),
        FastPathInputEvent::KeyboardEvent(ext_rel, 0x1D),
        FastPathInputEvent::KeyboardEvent(rel, 0x38),
        FastPathInputEvent::KeyboardEvent(ext_rel, 0x38),
        FastPathInputEvent::KeyboardEvent(ext_rel, 0x5B),
        FastPathInputEvent::KeyboardEvent(ext_rel, 0x5C),
    ]
}

async fn security_upgrade_and_finalize<S>(
    framed: ironrdp_tokio::TokioFramed<S>,
    connector: ironrdp_connector::ClientConnector,
    config: &Config,
    output_event_sender: &crate::output_channel::OutputEventSender,
    udp_peer: Option<SocketAddr>,
) -> ConnectorResult<ConnectOutput>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static,
{
    security_upgrade_and_finalize_with_tls(framed, connector, config, output_event_sender, udp_peer, false, false).await
}

async fn security_upgrade_and_finalize_with_tls<S>(
    mut framed: ironrdp_tokio::TokioFramed<S>,
    mut connector: ironrdp_connector::ClientConnector,
    config: &Config,
    output_event_sender: &crate::output_channel::OutputEventSender,
    #[cfg_attr(
        not(feature = "udp"),
        expect(
            unused_variables,
            reason = "the UDP endpoint is used only when UDP support is compiled in"
        )
    )]
    udp_peer: Option<SocketAddr>,
    #[cfg_attr(
        not(feature = "rustls"),
        expect(
            unused_variables,
            reason = "TLS 1.2 compatibility fallback is used only with the rustls backend"
        )
    )]
    tls_compat: bool,
    force_no_hybrid_ex: bool,
) -> ConnectorResult<ConnectOutput>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static,
{
    #[cfg(all(windows, feature = "vmconnect"))]
    if config.restricted_admin
        && (config.certificate_validation() != ironrdp_tls::CertificateValidation::Strict
            || config.certificate_validation_callback().is_some()
            || !matches!(&config.transport, Transport::Direct)
            || config.redirection.is_some())
    {
        return Err(ironrdp_connector::general_err!("Restricted Admin requires strict TLS for its original direct endpoint"));
    }

    if force_no_hybrid_ex
        && config.connector.enable_credssp
        && !config.connector.enable_standard_rdp_security
    {
        use ironrdp_pdu::nego::SecurityProtocol;
        let protocol = if config.connector.enable_tls {
            SecurityProtocol::HYBRID | SecurityProtocol::SSL
        } else {
            SecurityProtocol::HYBRID
        };
        let mut init_buf = WriteBuf::new();
        connector.initiate_with_security_protocol(protocol, &mut init_buf)?;
        framed
            .write_all(init_buf.filled())
            .await
            .map_err(|e| ironrdp_connector::custom_err!("write HYBRID initiation", e))?;
    }

    let should_upgrade = ironrdp_tokio::connect_begin(&mut framed, &mut connector).await?;
    if let ironrdp_connector::ClientConnectorState::EnhancedSecurityUpgrade { selected_protocol } = &connector.state {
        output_event_sender.send(RdpOutputEvent::NegotiatedSecurity(*selected_protocol)).await
            .map_err(|_| ironrdp_connector::general_err!("RDP security negotiation output closed"))?;
    }

    // Only the explicit standard-RDP opt-in (NamedPipe / local plain transports) skips TLS.
    // A bare `enable_tls = false` + `enable_credssp = false` still fails earlier in the connector.
    if config.connector.enable_standard_rdp_security && !config.connector.enable_tls && !config.connector.enable_credssp
    {
        debug!("Skipping TLS upgrade (standard RDP security / plain transport)");
        let upgraded = ironrdp_tokio::mark_as_upgraded(should_upgrade, &mut connector);
        let (stream, leftover_bytes) = framed.into_inner();
        let erased_stream: Box<dyn AsyncReadWrite + Unpin + Send + Sync> = Box::new(stream);
        let mut upgraded_framed = ironrdp_tokio::TokioFramed::new_with_leftover(erased_stream, leftover_bytes);

        let connection_result = ironrdp_tokio::connect_finalize(
            upgraded,
            connector,
            &mut upgraded_framed,
            &mut AuthNetworkClient::default(),
            (&config.destination).into(),
            Vec::new(),
            config.kerberos_config.clone(),
        )
        .await?;

        return Ok((connection_result, upgraded_framed, UdpTunnel::default()));
    }

    debug!("TLS upgrade");

    let (initial_stream, leftover_bytes) = framed.into_inner();
    require_empty_plaintext_buffer(&leftover_bytes)?;

    // The UDP transport presents the same server certificate, so it is validated the same way.
    let callback =
        redirection_certificate_callback(config).or_else(|| config.certificate_validation_callback().cloned());
    let tls_upgrade = {
        #[cfg(feature = "rustls")]
        if tls_compat {
            if let Some(callback) = callback.clone() {
                ironrdp_tls::upgrade_compat_with_certificate_validation_callback_for_endpoint(
                    initial_stream,
                    config.destination.name(),
                    &config.destination.to_string(),
                    callback,
                )
                .await
            } else {
                ironrdp_tls::upgrade_compat_with_certificate_validation(
                    initial_stream,
                    config.destination.name(),
                    config.certificate_validation(),
                )
                .await
            }
        } else if let Some(callback) = callback.clone() {
            ironrdp_tls::upgrade_with_certificate_validation_callback_for_endpoint(
                initial_stream,
                config.destination.name(),
                &config.destination.to_string(),
                callback,
            )
            .await
        } else {
            ironrdp_tls::upgrade_with_certificate_validation(
                initial_stream,
                config.destination.name(),
                config.certificate_validation(),
            )
            .await
        }
        #[cfg(not(feature = "rustls"))]
        if let Some(callback) = callback.clone() {
            ironrdp_tls::upgrade_with_certificate_validation_callback_for_endpoint(
                initial_stream,
                config.destination.name(),
                &config.destination.to_string(),
                callback,
            )
            .await
        } else {
            ironrdp_tls::upgrade_with_certificate_validation(
                initial_stream,
                config.destination.name(),
                config.certificate_validation(),
            )
            .await
        }
    };
    let (tls_stream, tls_cert) = tls_upgrade.map_err(|e| ironrdp_connector::custom_err!("TLS upgrade", e))?;
    warn_on_unexpected_target_certificate(config, &tls_cert);

    let upgraded = ironrdp_tokio::mark_as_upgraded(should_upgrade, &mut connector);

    let erased_stream: Box<dyn AsyncReadWrite + Unpin + Send + Sync> = Box::new(tls_stream);
    let mut upgraded_framed = ironrdp_tokio::TokioFramed::new(erased_stream);

    #[cfg(feature = "entra-auth")]
    if let Some(auth) = &config.entra_auth {
        perform_entra_auth(&mut upgraded_framed, &mut connector, auth).await?;
    }

    let server_public_key = ironrdp_tls::extract_tls_server_public_key(&tls_cert)
        .ok_or_else(|| ironrdp_connector::general_err!("unable to extract tls server public key"))?
        .to_owned();

    #[cfg(all(windows, feature = "vmconnect"))]
    if config.restricted_admin {
        ironrdp_vmconnect::perform_restricted_admin(
            &mut upgraded_framed,
            &mut connector,
            (&config.destination).into(),
            &server_public_key,
        ).await?;
    }

    #[cfg(feature = "udp")]
    if let Some(udp_peer) = udp_peer {
        let mut udp_state = UdpBootstrapState::default();
        let udp_config = UdpBootstrapConfig {
            peer: udp_peer,
            server_name: config.destination.name().to_owned(),
            offer_version: config.udp_offer_version,
            tls: ironrdp_rdpeudp_tokio::UdpTlsConfig {
                certificate_validation: config.certificate_validation,
                certificate_validation_callback: callback,
                certificate_validation_endpoint: config.destination.to_string(),
            },
        };
        let connection_result = ironrdp_tokio::connect_finalize_with_multitransport(
            upgraded,
            connector,
            &mut upgraded_framed,
            &mut AuthNetworkClient::default(),
            (&config.destination).into(),
            server_public_key,
            config.kerberos_config.clone(),
            async |request: ironrdp_pdu::rdp::multitransport::MultitransportRequestPdu, soft_sync: bool| {
                if udp_state.attempted_protocols.contains(&request.requested_protocol) {
                    return Ok(ironrdp_connector::MultitransportResult::Failure(
                        MultitransportResponsePdu::E_ABORT,
                    ));
                }
                udp_state.attempted_protocols.push(request.requested_protocol);

                if !soft_sync {
                    warn!(
                        request_id = request.request_id,
                        requested_protocol = ?request.requested_protocol,
                        "Rejecting multitransport request without Soft-Sync"
                    );
                    return Ok(ironrdp_connector::MultitransportResult::Failure(
                        MultitransportResponsePdu::E_ABORT,
                    ));
                }

                match bootstrap_udp_transport(request, udp_config.clone()).await {
                    Ok(transport) => {
                        udp_state.transport = Some(transport);
                        Ok(ironrdp_connector::MultitransportResult::Success)
                    }
                    Err(error) => {
                        warn!(%error, "Reliable UDP bootstrap failed; continuing with TCP");
                        Ok(ironrdp_connector::MultitransportResult::Failure(
                            MultitransportResponsePdu::E_ABORT,
                        ))
                    }
                }
            },
        )
        .await?;
        let udp_tunnel = UdpTunnel {
            transport: udp_state.transport,
            bootstrap: Some(udp_config),
            attempted_protocols: udp_state.attempted_protocols,
        };
        return Ok((connection_result, upgraded_framed, udp_tunnel));
    }

    let connection_result = ironrdp_tokio::connect_finalize(
        upgraded,
        connector,
        &mut upgraded_framed,
        &mut AuthNetworkClient::default(),
        (&config.destination).into(),
        server_public_key,
        config.kerberos_config.clone(),
    )
    .await?;

    Ok((connection_result, upgraded_framed, UdpTunnel::default()))
}

/// Validation callback that accepts the target certificate reported by a server redirection
/// ([MS-RDPBCGR] 2.2.13.1.2), on top of the configured validation.
///
/// Returns `None` when no target certificate is known or validation is disabled anyway.
///
/// [MS-RDPBCGR]: https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpbcgr/
fn redirection_certificate_callback(config: &Config) -> Option<ironrdp_tls::CertificateValidationCallback> {
    if config.remote_guard_mode.is_enabled() {
        return None;
    }
    #[cfg(feature = "entra-auth")]
    if config.entra_auth.is_some() && config.properties.get::<i64>("gatewaybrokeringtype") != Some(1) {
        return None;
    }
    let target_certificate = config.redirection.as_ref()?.target_certificate.clone()?;
    // The native-tls backend rejects validation callbacks, so it keeps ordinary strict validation.
    if cfg!(feature = "native-tls") || config.certificate_validation() != ironrdp_tls::CertificateValidation::Strict {
        return None;
    }
    let fallback = config.certificate_validation_callback().cloned();
    Some(Arc::new(move |certificate: &[u8], endpoint: &str, error: &str| {
        if certificate == target_certificate.as_slice() {
            info!(%endpoint, %error, "Accepting the target certificate reported by the redirecting server");
            return true;
        }
        fallback
            .as_ref()
            .is_some_and(|callback| callback(certificate, endpoint, error))
    }))
}

/// Reports a redirection target whose certificate differs from the one the redirecting server reported, when
/// certificate validation does not check it.
fn warn_on_unexpected_target_certificate(config: &Config, tls_cert: &x509_cert::Certificate) {
    use x509_cert::der::Encode as _;

    let Some(expected) = config
        .redirection
        .as_ref()
        .and_then(|hop| hop.target_certificate.as_ref())
    else {
        return;
    };
    let Ok(certificate) = tls_cert.to_der() else {
        return;
    };
    if certificate != *expected {
        warn!(
            server = %config.destination,
            "The redirection target presented a certificate other than the one the redirecting server reported"
        );
    }
}

#[cfg(feature = "entra-auth")]
async fn perform_entra_auth<S>(
    framed: &mut ironrdp_tokio::TokioFramed<S>,
    connector: &mut ironrdp_connector::ClientConnector,
    auth: &crate::entra::EntraAuthSession,
) -> ConnectorResult<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static,
{
    use ironrdp_tokio::{FramedWrite as _, single_sequence_step};
    use zeroize::Zeroize as _;

    let aad_nonce = acquire_entra_aad_nonce(auth).await?;
    let mut output = WriteBuf::new();
    while connector.should_perform_entra_auth() {
        if let Some(server_nonce) = connector.entra_server_nonce().map(str::to_owned) {
            let assertion = auth.assertion(&server_nonce, &aad_nonce).await.map_err(|error| {
                <ironrdp_connector::ConnectorError as ironrdp_connector::ConnectorErrorExt>::reason(
                    "create Entra RDP assertion",
                    error.to_string(),
                )
            })?;
            let written = connector.submit_entra_assertion(assertion.as_str(), &mut output)?;
            if let Some(size) = written.size() {
                debug_assert_eq!(size, output.filled_len());
                let write_result = framed.write_all(output.filled()).await;
                output.filled_mut().zeroize();
                output.clear();
                write_result.map_err(|error| {
                    ironrdp_connector::custom_err!("write Entra RDS AAD authentication request", error)
                })?;
            }
        } else {
            single_sequence_step(framed, connector, &mut output).await?;
            output.filled_mut().zeroize();
            output.clear();
        }
    }

    Ok(())
}

#[cfg(feature = "entra-auth")]
async fn acquire_entra_aad_nonce(auth: &crate::entra::EntraAuthSession) -> ConnectorResult<String> {
    auth.acquire_aad_nonce().await.map_err(|error| {
        <ironrdp_connector::ConnectorError as ironrdp_connector::ConnectorErrorExt>::reason(
            "acquire Entra AAD nonce",
            error.to_string(),
        )
    })
}

/// Hyper-V console connect via ironrdp-vmconnect, then shared RDP tail.
#[cfg(feature = "vmconnect")]
async fn vmconnect_handshake_and_finalize<S>(
    mut framed: ironrdp_tokio::TokioFramed<S>,
    mut connector: ironrdp_connector::ClientConnector,
    config: &Config,
    pcb_deadline: tokio::time::Instant,
) -> ConnectorResult<ConnectOutput>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static,
{
    let vm_id = config
        .vm_id()
        .ok_or_else(|| ironrdp_connector::general_err!("vmconnect path requires a VM ID"))?;
    let mode = config
        .vmconnect_mode()
        .ok_or_else(|| ironrdp_connector::general_err!("vmconnect path requires a console mode"))?;

    // MS-RDPEPS: complete PCB within ten seconds of TCP connection creation.
    let pcb_sent = tokio::time::timeout_at(
        pcb_deadline,
        ironrdp_vmconnect::send_preconnection_blob(&mut framed, vm_id, mode),
    )
    .await
    .map_err(|_| ironrdp_connector::general_err!("timed out writing preconnection blob"))??;

    debug!("TLS upgrade");

    let (initial_stream, leftover_bytes) = framed.into_inner();
    require_empty_plaintext_buffer(&leftover_bytes)?;
    // Authenticate the Hyper-V host before passing its stream to CredSSP.
    let tls_upgrade = if let Some(callback) = config.certificate_validation_callback().cloned() {
        ironrdp_tls::upgrade_with_certificate_validation_callback_for_endpoint(
            initial_stream,
            config.destination.name(),
            &config.destination.to_string(),
            callback,
        )
        .await
    } else {
        ironrdp_tls::upgrade_with_certificate_validation(
            initial_stream,
            config.destination.name(),
            config.certificate_validation(),
        )
        .await
    };
    let (tls_stream, tls_cert) = tls_upgrade.map_err(|e| ironrdp_connector::custom_err!("TLS upgrade", e))?;

    let erased_stream: Box<dyn AsyncReadWrite + Unpin + Send + Sync> = Box::new(tls_stream);
    let mut upgraded_framed = ironrdp_tokio::TokioFramed::new(erased_stream);

    let server_public_key = ironrdp_tls::extract_tls_server_public_key(&tls_cert)
        .ok_or_else(|| ironrdp_connector::general_err!("unable to extract tls server public key"))?
        .to_owned();

    let mut network_client = AuthNetworkClient::default();
    let server_name = ironrdp_connector::ServerName::from(&config.destination);
    #[cfg(windows)]
    let upgraded = if config.vmconnect_current_user() {
        ironrdp_vmconnect::connect_front_with_current_user(
            pcb_sent,
            &mut upgraded_framed,
            &mut connector,
            server_name.clone(),
            &server_public_key,
        )
        .await?
    } else {
        ironrdp_vmconnect::connect_front(
            pcb_sent,
            &mut upgraded_framed,
            &mut connector,
            &mut network_client,
            server_name.clone(),
            &server_public_key,
            config.kerberos_config.clone(),
        )
        .await?
    };
    #[cfg(not(windows))]
    let upgraded = ironrdp_vmconnect::connect_front(
        pcb_sent,
        &mut upgraded_framed,
        &mut connector,
        &mut network_client,
        server_name.clone(),
        &server_public_key,
        config.kerberos_config.clone(),
    )
    .await?;

    let connection_result = ironrdp_tokio::connect_finalize(
        upgraded,
        connector,
        &mut upgraded_framed,
        &mut network_client,
        server_name,
        server_public_key,
        config.kerberos_config.clone(),
    )
    .await?;

    Ok((connection_result, upgraded_framed, UdpTunnel::default()))
}

// ── RDCleanPath handshake ─────────────────────────────────────────────────────

struct RDCleanPathHandshakeParams {
    server_name: ironrdp_connector::ServerName,
    destination: String,
    proxy_auth_token: String,
    #[cfg(feature = "vmconnect")]
    vmconnect: Option<(String, ironrdp_vmconnect::Mode)>,
    kerberos_config: Option<ironrdp_connector::credssp::KerberosConfig>,
}

async fn rdcleanpath_handshake<S, N>(
    framed: &mut ironrdp_tokio::Framed<S>,
    connector: &mut ironrdp_connector::ClientConnector,
    network_client: &mut N,
    params: RDCleanPathHandshakeParams,
) -> ConnectorResult<(ironrdp_tokio::Upgraded, Vec<u8>)>
where
    S: ironrdp_tokio::FramedRead + FramedWrite,
    N: ironrdp_tokio::NetworkClient,
{
    use ironrdp_connector::Sequence as _;
    use x509_cert::der::Decode as _;

    #[derive(Clone, Copy, Debug)]
    struct RDCleanPathHint;
    const RDCLEANPATH_HINT: RDCleanPathHint = RDCleanPathHint;

    impl ironrdp_pdu::PduHint for RDCleanPathHint {
        fn find_size(&self, bytes: &[u8]) -> ironrdp_core::DecodeResult<Option<(bool, usize)>> {
            match ironrdp_rdcleanpath::RDCleanPathPdu::detect(bytes) {
                ironrdp_rdcleanpath::DetectionResult::Detected { total_length, .. } => Ok(Some((true, total_length))),
                ironrdp_rdcleanpath::DetectionResult::NotEnoughBytes => Ok(None),
                ironrdp_rdcleanpath::DetectionResult::Failed => {
                    Err(ironrdp_core::other_err!("RDCleanPathHint", "detection failed"))
                }
            }
        }
    }

    let RDCleanPathHandshakeParams {
        server_name,
        destination,
        proxy_auth_token,
        #[cfg(feature = "vmconnect")]
        vmconnect,
        kerberos_config,
    } = params;

    #[cfg(feature = "vmconnect")]
    let request_vmconnect = vmconnect.is_some();
    #[cfg(not(feature = "vmconnect"))]
    let request_vmconnect = false;

    let mut buf = WriteBuf::new();
    info!("Begin RDCleanPath connection procedure");

    {
        let rdcleanpath_req = {
            #[cfg(feature = "vmconnect")]
            if let Some((vm_id, mode)) = vmconnect {
                let pcb_payload = ironrdp_vmconnect::preconnection_blob_payload(&vm_id, mode)?;
                ironrdp_rdcleanpath::RDCleanPathPdu::new_vmconnect_request(destination, proxy_auth_token, pcb_payload)
                    .map_err(|e| ironrdp_connector::custom_err!("build VMConnect RDCleanPath request", e))?
            } else {
                build_ordinary_rdcleanpath_request(connector, &mut buf, destination, proxy_auth_token)?
            }
            #[cfg(not(feature = "vmconnect"))]
            {
                build_ordinary_rdcleanpath_request(connector, &mut buf, destination, proxy_auth_token)?
            }
        };
        debug!(
            destination = ?rdcleanpath_req.destination,
            has_preconnection_blob = rdcleanpath_req.preconnection_blob.is_some(),
            has_x224_connection_pdu = rdcleanpath_req.x224_connection_pdu.is_some(),
            "Send RDCleanPath request"
        );
        let rdcleanpath_req = rdcleanpath_req
            .to_der()
            .map_err(|e| ironrdp_connector::custom_err!("encode RDCleanPath request", e))?;
        framed
            .write_all(&rdcleanpath_req)
            .await
            .map_err(|e| ironrdp_connector::custom_err!("couldn't write RDCleanPath request", e))?;
    }

    {
        let rdcleanpath_res = framed
            .read_by_hint(&RDCLEANPATH_HINT)
            .await
            .map_err(|e| ironrdp_connector::custom_err!("read RDCleanPath response", e))?;
        let rdcleanpath_res = ironrdp_rdcleanpath::RDCleanPathPdu::from_der(&rdcleanpath_res)
            .map_err(|e| ironrdp_connector::custom_err!("decode RDCleanPath response", e))?;
        debug!(message = ?rdcleanpath_res, "Received RDCleanPath PDU");

        let (x224_connection_response, server_cert_chain) = match (
            request_vmconnect,
            rdcleanpath_res
                .into_message()
                .map_err(|e| ironrdp_connector::custom_err!("invalid RDCleanPath PDU", e))?,
        ) {
            (_, ironrdp_rdcleanpath::RDCleanPathMessage::Request { .. })
            | (_, ironrdp_rdcleanpath::RDCleanPathMessage::VmConnectRequest { .. }) => {
                return Err(ironrdp_connector::general_err!(
                    "received unexpected RDCleanPath type (request)"
                ));
            }
            (
                false,
                ironrdp_rdcleanpath::RDCleanPathMessage::Response {
                    x224_connection_response,
                    server_cert_chain,
                    server_addr: _,
                },
            ) => (Some(x224_connection_response), server_cert_chain),
            (
                true,
                ironrdp_rdcleanpath::RDCleanPathMessage::VmConnectResponse {
                    server_cert_chain,
                    server_addr: _,
                },
            ) => (None, server_cert_chain),
            (true, ironrdp_rdcleanpath::RDCleanPathMessage::Response { .. }) => {
                return Err(ironrdp_connector::general_err!(
                    "response from RDCleanPath includes X.224 for a VMConnect request"
                ));
            }
            (false, ironrdp_rdcleanpath::RDCleanPathMessage::VmConnectResponse { .. }) => {
                return Err(ironrdp_connector::general_err!(
                    "response from RDCleanPath is missing X.224 for an ordinary request"
                ));
            }
            (_, ironrdp_rdcleanpath::RDCleanPathMessage::GeneralErr(error)) => {
                return Err(ironrdp_connector::custom_err!("received RDCleanPath error", error));
            }
            (
                _,
                ironrdp_rdcleanpath::RDCleanPathMessage::NegotiationErr {
                    x224_connection_response,
                },
            ) => {
                if let Ok(x224_confirm) = ironrdp_core::decode::<
                    ironrdp_pdu::x224::X224<ironrdp_pdu::nego::ConnectionConfirm>,
                >(&x224_connection_response)
                {
                    if let ironrdp_pdu::nego::ConnectionConfirm::Failure { code } = x224_confirm.0 {
                        let negotiation_failure = ironrdp_connector::NegotiationFailure::from(code);
                        return Err(ironrdp_connector::ConnectorError::new(
                            "RDP negotiation failed",
                            ironrdp_connector::ConnectorErrorKind::Negotiation(negotiation_failure),
                        ));
                    }
                }
                return Err(ironrdp_connector::general_err!(
                    "received RDCleanPath negotiation error"
                ));
            }
        };

        let server_cert = server_cert_chain
            .into_iter()
            .next()
            .ok_or_else(|| ironrdp_connector::general_err!("server cert chain missing from rdcleanpath response"))?;

        let cert = x509_cert::Certificate::from_der(server_cert.as_bytes())
            .map_err(|e| ironrdp_connector::custom_err!("server cert decode", e))?;

        let server_public_key = cert
            .tbs_certificate()
            .subject_public_key_info()
            .subject_public_key
            .as_bytes()
            .ok_or_else(|| ironrdp_connector::general_err!("subject public key BIT STRING is not aligned"))?
            .to_owned();

        let upgraded = match x224_connection_response {
            Some(x224_connection_response) => {
                let ironrdp_connector::ClientConnectorState::ConnectionInitiationWaitConfirm { .. } = connector.state
                else {
                    return Err(ironrdp_connector::general_err!(
                        "invalid connector state (wait confirm)"
                    ));
                };
                debug_assert!(connector.next_pdu_hint().is_some());

                buf.clear();
                let written = connector.step(x224_connection_response.as_bytes(), None, &mut buf)?;
                debug_assert!(written.is_nothing());

                let should_upgrade = ironrdp_tokio::skip_connect_begin(connector);
                ironrdp_tokio::mark_as_upgraded(should_upgrade, connector)
            }
            None => {
                #[cfg(feature = "vmconnect")]
                {
                    ironrdp_vmconnect::connect_front(
                        ironrdp_vmconnect::pcb_sent_via_proxy(),
                        framed,
                        connector,
                        network_client,
                        server_name,
                        &server_public_key,
                        kerberos_config,
                    )
                    .await?
                }
                #[cfg(not(feature = "vmconnect"))]
                {
                    let _ = (framed, network_client, server_name, kerberos_config);
                    return Err(ironrdp_connector::general_err!(
                        "vmconnect response from RDCleanPath requires the vmconnect feature"
                    ));
                }
            }
        };

        Ok((upgraded, server_public_key))
    }
}

fn build_ordinary_rdcleanpath_request(
    connector: &mut ironrdp_connector::ClientConnector,
    buf: &mut WriteBuf,
    destination: String,
    proxy_auth_token: String,
) -> ConnectorResult<ironrdp_rdcleanpath::RDCleanPathPdu> {
    use ironrdp_connector::Sequence as _;

    let ironrdp_connector::ClientConnectorState::ConnectionInitiationSendRequest = connector.state else {
        return Err(ironrdp_connector::general_err!(
            "invalid connector state (send request)"
        ));
    };
    debug_assert!(connector.next_pdu_hint().is_none());
    let written = connector.step_no_input(buf)?;
    let x224_pdu_len = written.size().expect("written size");
    debug_assert_eq!(x224_pdu_len, buf.filled_len());
    let x224_pdu = buf.filled().to_vec();
    ironrdp_rdcleanpath::RDCleanPathPdu::new_request(x224_pdu, destination, proxy_auth_token, None)
        .map_err(|e| ironrdp_connector::custom_err!("new RDCleanPath request", e))
}

// ── Active session ────────────────────────────────────────────────────────────

enum RdpControlFlow {
    ReconnectWithNewSize {
        width: u16,
        height: u16,
        monitor_layout: Option<ClientMonitorData>,
        reason: DisplayResizeFallbackReason,
    },
    AutoReconnectCookieRejected,
    DisableEgfxAndReconnect,
    TransportFailure { error: SessionError, udp_lost: bool },
    TerminatedGracefully(GracefulDisconnectReason),
    ServerRedirection(Box<ServerRedirectionPdu>),
}

impl RdpControlFlow {
    fn transport_failure(error: SessionError) -> Self {
        Self::TransportFailure { error, udp_lost: false }
    }

    fn udp_failure(error: SessionError) -> Self {
        Self::TransportFailure { error, udp_lost: true }
    }
}

struct ActiveSessionIteration {
    outputs: Vec<ActiveStageOutput>,
    dvc_batch: Option<DvcMessageBatch>,
    /// The tunnel the DVC batch answers a request from. MS-RDPEDYC responses go back on the
    /// transport their request arrived on, which the Soft-Sync routing table cannot tell for a
    /// Create Request received on the tunnel and declined: that channel is never bound.
    reply_tunnel: Option<SoftSyncTunnelType>,
}

impl ActiveSessionIteration {
    fn outputs(outputs: Vec<ActiveStageOutput>) -> Self {
        Self {
            outputs,
            dvc_batch: None,
            reply_tunnel: None,
        }
    }

    fn dvc(dvc_batch: DvcMessageBatch) -> Self {
        Self {
            outputs: Vec::new(),
            dvc_batch: Some(dvc_batch),
            reply_tunnel: None,
        }
    }

    fn with_outputs(dvc_batch: DvcMessageBatch, outputs: Vec<ActiveStageOutput>) -> Self {
        Self {
            outputs,
            dvc_batch: Some(dvc_batch),
            reply_tunnel: None,
        }
    }

    fn tunnel(
        tunnel_type: SoftSyncTunnelType,
        (dvc_batch, outputs): (DvcMessageBatch, Vec<ActiveStageOutput>),
    ) -> Self {
        Self {
            outputs,
            dvc_batch: Some(dvc_batch),
            reply_tunnel: Some(tunnel_type),
        }
    }
}

/// Sends input through the selected transport. Negotiated sessions can use MS-RDPECI if ready.
fn process_input(
    active_stage: &mut ActiveStage,
    image: &mut DecodedImage,
    events: &[FastPathInputEvent],
    transport: InputTransport,
) -> SessionResult<ActiveSessionIteration> {
    if transport != InputTransport::Negotiated {
        return Ok(ActiveSessionIteration::outputs(active_stage.process_slowpath_input(image, events)?));
    }
    #[cfg(feature = "core-input")]
    if let Some(dvc) = active_stage
        .get_dvc::<CoreInputClient>()
        .filter(|dvc| dvc.processor().ready())
    {
        let messages = dvc
            .processor()
            .encode_input(dvc.channel_id(), events)
            .map_err(SessionError::pdu)?;
        let batch = DvcMessageBatch::try_new(dvc.channel_id(), messages).map_err(SessionError::pdu)?;
        let outputs = active_stage.process_input_pointer(image, events)?.into_iter().collect();
        return Ok(ActiveSessionIteration::with_outputs(batch, outputs));
    }
    Ok(ActiveSessionIteration::outputs(
        active_stage.process_fastpath_input(image, events)?,
    ))
}

/// Completes at `deadline`, or never without one.
async fn sleep_until_deadline(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => core::future::pending().await,
    }
}

/// Runs a request against the RAIL channel processor and turns its messages into session outputs.
///
/// Failures and a session without RAIL are logged with `request` and produce no output.
fn rail_request_outputs(
    active_stage: &mut ActiveStage,
    request: &'static str,
    send: impl FnOnce(&mut RailClient) -> ironrdp_pdu::PduResult<RailSvcMessages>,
) -> Vec<ActiveStageOutput> {
    let Some(rail_client) = active_stage.get_svc_processor_mut::<RailClient>() else {
        warn!(request, "Unable to send RAIL request because RAIL is disabled");
        return Vec::new();
    };
    let messages = match send(rail_client) {
        Ok(messages) => messages,
        Err(error) => {
            warn!(%error, request, "Unable to queue RAIL request");
            return Vec::new();
        }
    };
    match active_stage.process_svc_processor_messages(messages) {
        Ok(frame) => (!frame.is_empty())
            .then_some(ActiveStageOutput::ResponseFrame(frame))
            .into_iter()
            .collect(),
        Err(error) => {
            warn!(%error, request, "Unable to process RAIL request");
            Vec::new()
        }
    }
}

#[cfg(feature = "rdpdr")]
fn poll_deferred_rdpdr_output(active_stage: &mut ActiveStage) -> SessionResult<Option<ActiveStageOutput>> {
    let messages = match active_stage.get_svc_processor_mut::<ironrdp_rdpdr::Rdpdr>() {
        Some(rdpdr) => rdpdr
            .poll_deferred_messages()
            .map_err(|error| ironrdp_session::custom_err!("poll deferred RDPDR messages", error))?,
        None => Vec::new(),
    };
    if messages.is_empty() {
        Ok(None)
    } else {
        Ok(Some(ActiveStageOutput::ResponseFrame(
            active_stage.process_svc_messages_by_name(&ironrdp_rdpdr::Rdpdr::NAME, messages)?,
        )))
    }
}

#[cfg(feature = "usb")]
fn urbdrc_iteration(
    active_stage: &mut ActiveStage,
    event: ironrdp_rdpeusb_native::UrbdrcEvent,
) -> SessionResult<ActiveSessionIteration> {
    Ok(match crate::urbdrc::process_urbdrc_event(active_stage, event)? {
        Some((batch, None)) => ActiveSessionIteration::dvc(batch),
        Some((batch, Some(tunnel))) => ActiveSessionIteration::tunnel(tunnel, (batch, Vec::new())),
        None => ActiveSessionIteration::outputs(Vec::new()),
    })
}

#[cfg(feature = "pnp")]
fn pnp_iteration(
    active_stage: &mut ActiveStage,
    request: ironrdp_rdpepnp::client::UplinkRequest,
) -> SessionResult<ActiveSessionIteration> {
    let drdynvc = active_stage.get_svc_processor_mut::<ironrdp_dvc::DrdynvcClient>();
    Ok(match crate::pnp::process_uplink_request(drdynvc, request)? {
        Some((batch, None)) => ActiveSessionIteration::dvc(batch),
        Some((batch, Some(tunnel))) => ActiveSessionIteration::tunnel(tunnel, (batch, Vec::new())),
        None => ActiveSessionIteration::outputs(Vec::new()),
    })
}

#[cfg(feature = "rdpdr")]
fn process_rdpdr_drive_change(
    active_stage: &mut ActiveStage,
    device_id: u32,
    name: Option<String>,
) -> SessionResult<Vec<ActiveStageOutput>> {
    let Some(rdpdr) = active_stage.get_svc_processor_mut::<ironrdp_rdpdr::Rdpdr>() else {
        warn!(device_id, "Ignoring dynamic drive change because RDPDR is disabled");
        return Ok(Vec::new());
    };
    // A channel built without drive capability (smartcard-only, or drives forbidden by gateway
    // policy) must not gain it from a drive event queued before server negotiation.
    if name.is_some() && !rdpdr.drive_hotplug_available() {
        warn!(
            device_id,
            "Ignoring dynamic drive because drive redirection is unavailable"
        );
        return Ok(Vec::new());
    }
    let messages = match name {
        Some(name) => rdpdr.add_dynamic_drive(device_id, name),
        None => rdpdr.remove_drive(device_id),
    };
    let messages = match messages {
        Ok(messages) => messages,
        Err(error) => {
            warn!(device_id, %error, "Unable to apply dynamic RDPDR drive change");
            return Ok(Vec::new());
        }
    };
    if messages.is_empty() {
        return Ok(Vec::new());
    }

    let frame = active_stage.process_svc_messages_by_name(&ironrdp_rdpdr::Rdpdr::NAME, messages)?;
    if frame.is_empty() {
        Ok(Vec::new())
    } else {
        Ok(vec![ActiveStageOutput::ResponseFrame(frame)])
    }
}

fn pack_desktop_update(
    image: &DecodedImage,
    width: NonZeroU16,
    height: NonZeroU16,
    region: InclusiveRectangle,
) -> SessionResult<DesktopUpdate> {
    let region_width = region
        .right
        .checked_sub(region.left)
        .and_then(|width| width.checked_add(1))
        .ok_or_else(|| ironrdp_session::general_err!("invalid desktop update horizontal bounds"))?;
    let region_height = region
        .bottom
        .checked_sub(region.top)
        .and_then(|height| height.checked_add(1))
        .ok_or_else(|| ironrdp_session::general_err!("invalid desktop update vertical bounds"))?;
    if region.right >= width.get() || region.bottom >= height.get() {
        return Err(ironrdp_session::general_err!(
            "desktop update exceeds framebuffer bounds"
        ));
    }

    let pixel_count = usize::from(region_width)
        .checked_mul(usize::from(region_height))
        .ok_or_else(|| ironrdp_session::general_err!("desktop update pixel count overflow"))?;
    let mut buffer = Vec::new();
    buffer
        .try_reserve_exact(pixel_count)
        .map_err(|_| ironrdp_session::general_err!("allocate desktop update buffer"))?;

    let source_width = NonZeroUsize::from(width).get();
    let left = usize::from(region.left);
    let row_pixel_count = usize::from(region_width);
    for y in region.top..=region.bottom {
        let pixel_offset = usize::from(y)
            .checked_mul(source_width)
            .and_then(|offset| offset.checked_add(left))
            .ok_or_else(|| ironrdp_session::general_err!("desktop update source offset overflow"))?;
        let byte_offset = pixel_offset
            .checked_mul(4)
            .ok_or_else(|| ironrdp_session::general_err!("desktop update byte offset overflow"))?;
        let byte_len = row_pixel_count
            .checked_mul(4)
            .ok_or_else(|| ironrdp_session::general_err!("desktop update row length overflow"))?;
        let byte_end = byte_offset
            .checked_add(byte_len)
            .ok_or_else(|| ironrdp_session::general_err!("desktop update row end overflow"))?;
        let row = image
            .data()
            .get(byte_offset..byte_end)
            .ok_or_else(|| ironrdp_session::general_err!("desktop update source row is out of bounds"))?;
        buffer.extend(row.chunks_exact(4).map(|pixel| {
            let r = pixel[0];
            let g = pixel[1];
            let b = pixel[2];
            u32::from_be_bytes([0, r, g, b])
        }));
    }

    DesktopUpdate::new(buffer, width, height, region)
        .ok_or_else(|| ironrdp_session::general_err!("packed desktop update is inconsistent"))
}

#[expect(
    clippy::too_many_arguments,
    reason = "the active loop owns independent transport, input, clipboard, and cancellation sources"
)]
async fn active_session(
    framed: UpgradedFramed,
    connection_result: ConnectionResult,
    #[cfg(feature = "udp")] mut udp_tunnel: UdpTunnel,
    #[cfg(not(feature = "udp"))] _udp_tunnel: UdpTunnel,
    initial_rail_execute: Option<ExecutePdu>,
    output_event_sender: &crate::output_channel::OutputEventSender,
    desktop_update_enabled: bool,
    resize_reconnect: bool,
    force_slow_path_input: bool,
    input_event_receiver: &mut mpsc::Receiver<RdpInputEvent>,
    protocol_event_receiver: &mut mpsc::Receiver<RdpInputEvent>,
    clipboard_event_receiver: &mut mpsc::UnboundedReceiver<RdpInputEvent>,
    close_receiver: &mut watch::Receiver<bool>,
    graceful_close_receiver: &mut watch::Receiver<bool>,
    input_send_interval: Option<Duration>,
    fake_events_interval: Option<Duration>,
    auto_reconnect_cookie: &mut Option<ServerAutoReconnect>,
    reconnect_attempt: &mut u32,
    session_status: &SessionStatus,
    #[cfg(all(windows, feature = "private-dvc-pipe"))]
    private_dvc: Option<&PrivateDvcAccess>,
    #[cfg(feature = "usb")]
    runtime_usb: Option<Arc<ironrdp_rdpeusb_native::RuntimeUsbControl>>,
    #[cfg(feature = "telemetry")] connection_started: Instant,
) -> SessionResult<RdpControlFlow> {
    let (mut reader, mut writer) = split_tokio_framed(framed);
    let desktop_size = connection_result.desktop_size;
    let mut input_transport = InputTransport::from_server_flags(connection_result.input_flags, force_slow_path_input);
    if !send_active_output_event(output_event_sender, RdpOutputEvent::InputTransport(input_transport), close_receiver).await? {
        return Ok(RdpControlFlow::TerminatedGracefully(GracefulDisconnectReason::UserInitiated));
    }
    let multitransport_soft_sync = connection_result.multitransport_soft_sync();
    let mut refresh_rect_support = connection_result.refresh_rect_support;
    let mut suppress_output_support = connection_result.suppress_output_support;
    let window_support_level = connection_result.window_support_level;
    let mut image = DecodedImage::new(PixelFormat::RgbA32, desktop_size.width, desktop_size.height);
    let mut desktop_update_extent = None;

    // We retain the factory to drive the Deactivation-Reactivation Sequence locally.
    let activation_factory = connection_result.activation_factory;

    let mut active_stage = ActiveStageBuilder {
        static_channels: connection_result.static_channels,
        user_channel_id: connection_result.user_channel_id,
        io_channel_id: connection_result.io_channel_id,
        message_channel_id: connection_result.message_channel_id,
        share_id: connection_result.share_id,
        compression_type: connection_result.compression_type,
        enable_server_pointer: connection_result.enable_server_pointer,
        pointer_software_rendering: connection_result.pointer_software_rendering,
    }
    .build();
    #[cfg(feature = "udp")]
    if udp_tunnel.transport.is_some() {
        active_stage.enable_reliable_udp_dvc_tunnel()?;
        trace!("Reliable UDP tunnel established; awaiting DVC Soft-Sync");
        if !send_active_output_event(output_event_sender, RdpOutputEvent::UdpSideband(true), close_receiver).await? {
            return Ok(RdpControlFlow::TerminatedGracefully(GracefulDisconnectReason::UserInitiated));
        }
    }
    active_stage.set_window_support_level(window_support_level);
    #[cfg(feature = "experimental-classic-glyph")]
    if connection_result.classic_glyphs_advertised && !active_stage.enable_experimental_glyph_orders() {
        return Err(ironrdp_session::general_err!("cannot apply negotiated FastIndex capabilities"));
    }
    if let Some(execute) = initial_rail_execute {
        let rail_client = active_stage
            .get_svc_processor_mut::<RailClient>()
            .ok_or_else(|| ironrdp_session::general_err!("RemoteApp launch requested without a RAIL static channel"))?;
        rail_client
            .queue_execute(execute)
            .map_err(|error| ironrdp_session::custom_err!("queue initial RemoteApp launch", error))?;
    }

    // Timer interval for driving clipboard lock timeouts.
    let mut cleanup_interval = tokio::time::interval(Duration::from_secs(5));
    #[cfg(feature = "rdpdr")]
    let mut rdpdr_deferred_interval = tokio::time::interval(Duration::from_millis(50));

    // Anti-idle: track the time of the last real input and the last known mouse position so we can
    // synthesize a no-op mouse move when the session has been idle for too long. Default to the
    // middle of the screen so a synthetic move before any real input doesn't snap the pointer to a
    // corner.
    let now = tokio::time::Instant::now();
    let mut last_input = now;
    let mut last_rx_at = now;
    let mut watchdog_probe_sent_at: Option<tokio::time::Instant> = None;
    let mut watchdog_interval = tokio::time::interval(Duration::from_secs(4));
    watchdog_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut display_control_disabled = false;
    let mut last_mouse_pos = (desktop_size.width / 2, desktop_size.height / 2);
    let mut input_batcher = FastPathInputBatcher::new(input_send_interval, now);
    let mut fake_events_interval =
        fake_events_interval.map(|interval| tokio::time::interval(core::cmp::max(interval, Duration::from_secs(1))));
    let mut resize_queue = ResizeQueue::default();
    let mut rail_queue_release_deadline = None;
    let mut graceful_shutdown_sent = false;
    let mut post_logon_redraw_requested = false;
    #[cfg(feature = "clipboard")]
    let mut clipboard_status_reported = None;
    #[cfg(feature = "sound")]
    let mut playback_status_reported = None;
    let mut pending_udp_payload: Option<Vec<u8>> = None;
    let mut initial_outputs = if *graceful_close_receiver.borrow_and_update() {
        graceful_shutdown_sent = true;
        Some(active_stage.graceful_shutdown()?)
    } else {
        None
    };

    if *close_receiver.borrow_and_update() {
        return Ok(RdpControlFlow::TerminatedGracefully(
            GracefulDisconnectReason::UserInitiated,
        ));
    }
    #[cfg(not(any(feature = "clipboard", feature = "usb", feature = "pnp")))]
    let _ = clipboard_event_receiver;

    let mut rdpei_input_state = None;
    #[cfg(feature = "telemetry")]
    let mut connection_telemetry = crate::telemetry::ConnectionTelemetry::new(connection_started);

    // Dropping the set cancels any outstanding sideband setup on session exit.
    #[cfg(feature = "udp")]
    let mut udp_bootstrap = tokio::task::JoinSet::<(u32, ConnectorResult<ironrdp_rdpeudp_tokio::UdpTransport>)>::new();
    // Drop before JoinSet so a synchronous verifier also observes cancellation.
    #[cfg(feature = "udp")]
    let udp_certificate_scope = ironrdp_tls::CertificateDecisionScope::default();
    let disconnect_reason = 'outer: loop {
        let resize_deadline = resize_queue.deadline();
        // In-place resize can make the server enter activation before the
        // client receives Deactivate All. Keep ordinary input in its bounded
        // queue until the resize finishes or reaches its deadline. Protocol uplinks
        // use a separate bounded queue and keep draining during activation.
        let input_ready = resize_reconnect || resize_queue.in_flight.is_none();
        let input_batch_deadline = if input_ready { input_batcher.deadline() } else { None };
        #[cfg(feature = "video")]
        let video_deadline = crate::video::deadline(&active_stage);
        #[cfg(not(feature = "video"))]
        let video_deadline: Option<tokio::time::Instant> = None;
        let mut malformed_bitmap_redraw_queued = false;
        let clipboard_event = async {
            #[cfg(any(feature = "clipboard", feature = "usb", feature = "pnp"))]
            {
                clipboard_event_receiver.recv().await
            }
            #[cfg(not(any(feature = "clipboard", feature = "usb", feature = "pnp")))]
            {
                core::future::pending::<Option<RdpInputEvent>>().await
            }
        };
        let rdpdr_deferred = async {
            #[cfg(feature = "rdpdr")]
            rdpdr_deferred_interval.tick().await;
            #[cfg(not(feature = "rdpdr"))]
            core::future::pending::<()>().await;
        };
        let buffered_udp_iteration = if initial_outputs.is_none() && active_stage.reliable_udp_dvc_tunnel_in_use() {
            match pending_udp_payload.take() {
                Some(payload) => Some(ActiveSessionIteration::tunnel(
                    SoftSyncTunnelType::RELIABLE_UDP,
                    active_stage.process_dvc_tunnel(&mut image, SoftSyncTunnelType::RELIABLE_UDP, &payload)?,
                )),
                None => None,
            }
        } else {
            None
        };
        let mut iteration = if let Some(outputs) = initial_outputs.take() {
            ActiveSessionIteration::outputs(outputs)
        } else if let Some(iteration) = buffered_udp_iteration {
            iteration
        } else {
            #[cfg(feature = "udp")]
            if active_stage.reliable_udp_dvc_tunnel_in_use() && udp_tunnel.transport.is_none() {
                return Ok(RdpControlFlow::udp_failure(ironrdp_session::general_err!(
                    "reliable UDP tunnel closed"
                )));
            }
            tokio::select! {
                _ = close_receiver.changed() => {
                    break 'outer GracefulDisconnectReason::UserInitiated;
                }
                _ = graceful_close_receiver.changed() => {
                    let outputs = if *graceful_close_receiver.borrow_and_update() && !graceful_shutdown_sent {
                        graceful_shutdown_sent = true;
                        active_stage.graceful_shutdown()?
                    } else {
                        Vec::new()
                    };
                    ActiveSessionIteration::outputs(outputs)
                }
                result = async {
                    #[cfg(feature = "udp")]
                    {
                        match udp_bootstrap.join_next().await {
                            Some(result) => result,
                            None => core::future::pending().await,
                        }
                    }
                    #[cfg(not(feature = "udp"))]
                    core::future::pending::<()>().await
                } => {
                    #[cfg(feature = "udp")]
                    if let Ok((request_id, result)) = result {
                        let (outcome, transport) = match result {
                            Ok(transport) => (ironrdp_connector::MultitransportResult::Success, Some(transport)),
                            Err(error) => {
                                warn!(request_id, %error, "Reliable UDP bootstrap failed; continuing with TCP");
                                (ironrdp_connector::MultitransportResult::Failure(MultitransportResponsePdu::E_ABORT), None)
                            }
                        };
                        if let Some(response) = outcome.response_pdu(request_id, multitransport_soft_sync) {
                            let frame = active_stage.encode_multitransport_response(&response)?;
                            let Some(result) = cancelable_operation(writer.write_all(&frame), close_receiver).await else {
                                break 'outer GracefulDisconnectReason::UserInitiated;
                            };
                            if let Err(error) = result {
                                return Ok(RdpControlFlow::transport_failure(ironrdp_session::custom_err!(
                                    "write multitransport response", error
                                )));
                            }
                        }
                        if let Some(transport) = transport {
                            udp_tunnel.transport = Some(transport);
                            active_stage.enable_reliable_udp_dvc_tunnel()?;
                            if !send_active_output_event(output_event_sender, RdpOutputEvent::UdpSideband(true), close_receiver).await? {
                                break 'outer GracefulDisconnectReason::UserInitiated;
                            }
                        }
                    } else if let Err(error) = result {
                        warn!(%error, "Reliable UDP bootstrap task stopped; continuing with TCP");
                    }
                    #[cfg(not(feature = "udp"))]
                    let _ = result;
                    ActiveSessionIteration::outputs(Vec::new())
                }
                frame = reader.read_pdu() => {
                    let (action, payload) = match frame {
                        Ok(frame) => frame,
                        Err(error) if is_transport_read_error(&error) => {
                            return Ok(RdpControlFlow::transport_failure(
                                ironrdp_session::custom_err!("read frame", error),
                            ));
                        }
                        Err(error) => return Err(ironrdp_session::custom_err!("read frame", error)),
                    };
                    trace!(target: "ironrdp_client::rdp::wire_frame", ?action, frame_length = payload.len(), "Frame received");
                    last_rx_at = tokio::time::Instant::now();
                    watchdog_probe_sent_at = None;
                    let mut outputs = match active_stage.process(&mut image, action, &payload, reader.last_read_at()) {
                        Ok(outputs) => outputs,
                        Err(error) if is_egfx_dvc_error(&error) => {
                            warn!(%error, "EGFX dynamic channel decode error; falling back to bitmap mode");
                            return Ok(RdpControlFlow::DisableEgfxAndReconnect);
                        }
                        Err(error) => return Err(error),
                    };
                    #[cfg(feature = "experimental-classic-glyph")]
                    if let Some(rejection) = active_stage.take_classic_glyph_rejection() {
                        warn!(?rejection, "FastIndex disabled for this activation");
                        if !send_active_output_event(
                            output_event_sender,
                            RdpOutputEvent::ClassicGlyphRejected(rejection),
                            close_receiver,
                        ).await? {
                            return Ok(RdpControlFlow::TerminatedGracefully(
                                GracefulDisconnectReason::UserInitiated,
                            ));
                        }
                    }
                    #[cfg(feature = "rdpdr")]
                    if let Some(output) = poll_deferred_rdpdr_output(&mut active_stage)? {
                        outputs.push(output);
                    }
                    if outputs.iter().any(|output| matches!(output, ActiveStageOutput::AutoReconnectFailed)) {
                        *auto_reconnect_cookie = None;
                        session_status.set_auto_reconnect_cookie_available(false);
                        if *reconnect_attempt != 0 {
                            return Ok(RdpControlFlow::AutoReconnectCookieRejected);
                        }
                    }
                    if *reconnect_attempt != 0
                        && outputs.iter().any(|output| {
                            matches!(
                                output,
                                ActiveStageOutput::SaveSessionInfo { .. }
                                    | ActiveStageOutput::GraphicsUpdate(_)
                                    | ActiveStageOutput::PointerDefault
                                    | ActiveStageOutput::PointerHidden
                                    | ActiveStageOutput::PointerPosition { .. }
                                    | ActiveStageOutput::PointerBitmap(_)
                            )
                        })
                    {
                        if !send_active_output_event(
                            output_event_sender,
                            RdpOutputEvent::AutoReconnected,
                            close_receiver,
                        )
                        .await?
                        {
                            return Ok(RdpControlFlow::TerminatedGracefully(
                                GracefulDisconnectReason::UserInitiated,
                            ));
                        }
                        let release_events = modifier_release_events();
                        let release_outputs = if input_transport != InputTransport::Negotiated {
                            active_stage.process_slowpath_input(&mut image, &release_events)
                        } else {
                            active_stage.process_fastpath_input(&mut image, &release_events)
                        };
                        if let Ok(release_outputs) = release_outputs {
                            outputs.extend(release_outputs);
                        }
                        *reconnect_attempt = 0;
                    }
                    if active_stage.take_bitmap_recovery_request() {
                        let redraw_frames = active_stage.request_full_redraw(
                            image.width(),
                            image.height(),
                            refresh_rect_support,
                            suppress_output_support,
                        )?;
                        malformed_bitmap_redraw_queued = !redraw_frames.is_empty();
                        outputs.extend(redraw_frames.into_iter().map(ActiveStageOutput::ResponseFrame));
                    }
                    ActiveSessionIteration::outputs(outputs)
                }
                udp_payload = async {
                    #[cfg(feature = "udp")]
                    {
                        match (udp_tunnel.transport.as_mut(), pending_udp_payload.is_none()) {
                            (Some(transport), true) => transport.recv().await,
                            (Some(_), false) | (None, _) => {
                                core::future::pending::<Option<Vec<u8>>>().await
                            }
                        }
                    }
                    #[cfg(not(feature = "udp"))]
                    {
                        core::future::pending::<Option<Vec<u8>>>().await
                    }
                } => {
                    match udp_payload {
                    None => {
                        if active_stage.reliable_udp_dvc_tunnel_in_use() {
                            return Ok(RdpControlFlow::udp_failure(
                                ironrdp_session::general_err!("reliable UDP tunnel closed"),
                            ));
                        }
                        #[cfg(feature = "udp")]
                        {
                            udp_tunnel.transport = None;
                        }
                        active_stage.disable_reliable_udp_dvc_tunnel()?;
                        warn!("Reliable UDP tunnel closed before Soft-Sync; continuing with TCP");
                        if !send_active_output_event(output_event_sender, RdpOutputEvent::UdpSideband(false), close_receiver).await? {
                            return Ok(RdpControlFlow::TerminatedGracefully(GracefulDisconnectReason::UserInitiated));
                        }
                        ActiveSessionIteration::outputs(Vec::new())
                    }
                    Some(payload) if payload.is_empty() => {
                        trace!("Ignoring reliable UDP tunnel PDU without higher-layer data");
                        ActiveSessionIteration::outputs(Vec::new())
                    }
                    Some(payload) => {
                        last_rx_at = tokio::time::Instant::now();
                        watchdog_probe_sent_at = None;
                        if active_stage.reliable_udp_dvc_tunnel_in_use() {
                            ActiveSessionIteration::tunnel(
                                SoftSyncTunnelType::RELIABLE_UDP,
                                active_stage.process_dvc_tunnel(
                                    &mut image,
                                    SoftSyncTunnelType::RELIABLE_UDP,
                                    &payload,
                                )?,
                            )
                        } else {
                            // The server can send on UDP immediately after its Soft-Sync request,
                            // before the independently ordered request arrives over TCP. Stop
                            // polling here so the transport retains subsequent ordered payloads.
                            pending_udp_payload = Some(payload);
                            ActiveSessionIteration::outputs(Vec::new())
                        }
                    }
                    }
                }
                clipboard_event = clipboard_event => {
                    #[cfg(any(feature = "clipboard", feature = "usb", feature = "pnp"))]
                    {
                        match clipboard_event {
                            #[cfg(feature = "clipboard")]
                            Some(RdpInputEvent::Clipboard(event)) => {
                                ActiveSessionIteration::outputs(process_clipboard_message(&mut active_stage, event)?)
                            }
                            #[cfg(feature = "usb")]
                            Some(RdpInputEvent::Urbdrc(event)) => match urbdrc_iteration(&mut active_stage, event) {
                                Ok(iteration) => iteration,
                                Err(error) => {
                                    warn!(%error, "Ignoring non-fatal URBDRC channel error to preserve RDP session");
                                    ActiveSessionIteration::outputs(Vec::new())
                                }
                            },
                            #[cfg(feature = "pnp")]
                            Some(RdpInputEvent::Pnp(request)) => match pnp_iteration(&mut active_stage, request) {
                                Ok(iteration) => iteration,
                                Err(error) => {
                                    warn!(%error, "Ignoring non-fatal PnP channel error to preserve RDP session");
                                    ActiveSessionIteration::outputs(Vec::new())
                                }
                            },
                            // Only clipboard, USB and PnP events are queued on this channel.
                            Some(_) => ActiveSessionIteration::outputs(Vec::new()),
                            None => return Err(ironrdp_session::general_err!("clipboard event channel closed")),
                        }
                    }
                    #[cfg(not(any(feature = "clipboard", feature = "usb", feature = "pnp")))]
                    {
                        let _ = clipboard_event;
                        unreachable!("clipboard receive is pending without the clipboard feature")
                    }
                }
                input_event = async {
                    tokio::select! {
                        event = input_event_receiver.recv(), if input_ready => event,
                        event = protocol_event_receiver.recv() => event,
                    }
                } => {
                    let input_event = input_event.ok_or_else(|| ironrdp_session::general_err!("GUI is stopped"))?;

                    last_input = tokio::time::Instant::now();
                    if input_event.is_user_input() {
                        session_status.record_user_input_sent();
                    }

                    match input_event {
                    resize_event @ (RdpInputEvent::Resize { .. } | RdpInputEvent::MonitorLayout(_)) => {
                        let request = match resize_event {
                            RdpInputEvent::Resize { width, height, scale_factor, physical_size } => {
                                let width = u32::from(width);
                                let height = u32::from(height);
                                // TODO: Make adjust_display_size take and return width and height as u16.
                                // From the function's doc comment, the width and height values must be less than or equal to 8192 pixels.
                                // Therefore, we can remove unnecessary casts from u16 to u32 and back.
                                let (width, height) = MonitorLayoutEntry::adjust_display_size(width, height);
                                debug!(
                                    target: "ironrdp_client::rdp::trace_metadata",
                                    width, height, "Desktop resize requested"
                                );
                                ResizeRequest {
                                    width: u16::try_from(width).unwrap_or(u16::MAX),
                                    height: u16::try_from(height).unwrap_or(u16::MAX),
                                    scale_factor,
                                    physical_size,
                                    layout: None,
                                }
                            }
                            RdpInputEvent::MonitorLayout(layout) => {
                                trace!(monitor_count = layout.monitors().len(), "Monitor layout event");
                                ResizeRequest::from_layout(layout)
                            }
                            _ => {
                                continue 'outer;
                            }
                        };
                        let mut request = request;
                        if display_control_disabled {
                            let reason = DisplayResizeFallbackReason::DisplayControlUnavailable;
                            if resize_reconnect {
                                return Ok(request.reconnect_with_new_size(reason));
                            }
                            if !report_skipped_resize(output_event_sender, close_receiver, &request, reason).await? {
                                break 'outer GracefulDisconnectReason::UserInitiated;
                            }
                            ActiveSessionIteration::outputs(Vec::new())
                        } else if resize_queue.in_flight.is_some() || active_stage.display_control_ready() == Some(false) {
                            resize_queue.defer(request);
                            ActiveSessionIteration::outputs(Vec::new())
                        } else if let Some(dvc_batch) = request.prepare(&mut active_stage) {
                            match dvc_batch {
                                Err(error) if request.layout.is_some() => {
                                    if !report_rejected_monitor_layout(output_event_sender, close_receiver, &error).await? {
                                        return Ok(RdpControlFlow::TerminatedGracefully(
                                            GracefulDisconnectReason::UserInitiated,
                                        ));
                                    }
                                    ActiveSessionIteration::outputs(Vec::new())
                                }
                                Err(error) => {
                                    debug!(%error, "Display Control rejected the resize layout; disabling DisplayControl for session");
                                    display_control_disabled = true;
                                    if !report_skipped_resize(output_event_sender, close_receiver, &request, DisplayResizeFallbackReason::LayoutRejected).await? {
                                        break 'outer GracefulDisconnectReason::UserInitiated;
                                    }
                                    ActiveSessionIteration::outputs(Vec::new())
                                }
                                Ok(dvc_batch) => {
                                    let (width, height) = (request.width, request.height);
                                    resize_queue.mark_in_flight(request);
                                    let mut outputs = Vec::new();
                                    if let Some(messages) = active_stage
                                        .get_svc_processor_mut::<RailClient>()
                                        .map(|rail_client| rail_client.update_desktop_size(width, height))
                                    {
                                        let frame = active_stage.process_svc_processor_messages(messages)?;
                                        if !frame.is_empty() {
                                            outputs.push(ActiveStageOutput::ResponseFrame(frame));
                                        }
                                    }
                                    ActiveSessionIteration::with_outputs(dvc_batch, outputs)
                                }
                            }
                        } else {
                            let reason = DisplayResizeFallbackReason::DisplayControlUnavailable;
                            if resize_reconnect {
                                return Ok(request.reconnect_with_new_size(reason));
                            }
                            if !report_skipped_resize(output_event_sender, close_receiver, &request, reason).await? {
                                break 'outer GracefulDisconnectReason::UserInitiated;
                            }
                            ActiveSessionIteration::outputs(Vec::new())
                        }
                    }
                    RdpInputEvent::FastPath(events) => {
                        if tracing::event_enabled!(target: "ironrdp_client::rdp::trace_metadata", tracing::Level::TRACE) {
                            let keyboard = events.iter().filter(|event| matches!(
                                event, FastPathInputEvent::KeyboardEvent(..) | FastPathInputEvent::UnicodeKeyboardEvent(..)
                            )).count();
                            let pointer = events.iter().filter(|event| matches!(
                                event, FastPathInputEvent::MouseEvent(_) | FastPathInputEvent::MouseEventEx(_) | FastPathInputEvent::MouseEventRel(_)
                            )).count();
                            trace!(
                                target: "ironrdp_client::rdp::trace_metadata",
                                keyboard, pointer, total = events.len(), "Input accepted by engine"
                            );
                        }
                        for event in &events {
                            if let FastPathInputEvent::MouseEvent(mouse) = event {
                                last_mouse_pos = (mouse.x_position, mouse.y_position);
                            }
                        }
                        match input_batcher.queue(events, tokio::time::Instant::now()) {
                            Some(events) => process_input(&mut active_stage, &mut image, &events, input_transport)?,
                            None => ActiveSessionIteration::outputs(Vec::new()),
                        }
                    }
                    RdpInputEvent::Touch(event) => {
                        trace!(frames = event.frames.len(), "RDPEI touch event");
                        match active_stage.prepare_rdpei_touch(event) {
                            Some(Ok(batch)) => ActiveSessionIteration::dvc(batch),
                            Some(Err(error)) => {
                                // Surface encode failures so producers can resync contact state.
                                warn!(%error, "Failed to encode RDPEI touch event");
                                ActiveSessionIteration::outputs(Vec::new())
                            }
                            None => {
                                // Channel missing / not ready / suspended: warn rather than
                                // silently dropping, which desynchronizes the contact FSM.
                                warn!("Dropping RDPEI touch event: channel unavailable, not ready, or suspended");
                                ActiveSessionIteration::outputs(Vec::new())
                            }
                        }
                    }
                    RdpInputEvent::Pen(event) => {
                        trace!(frames = event.frames.len(), "RDPEI pen event");
                        match active_stage.prepare_rdpei_pen(event) {
                            Some(Ok(batch)) => ActiveSessionIteration::dvc(batch),
                            Some(Err(error)) => {
                                warn!(%error, "Failed to encode RDPEI pen event");
                                ActiveSessionIteration::outputs(Vec::new())
                            }
                            None => {
                                debug!(
                                    "Dropping RDPEI pen event: channel not ready, suspended, or pen disallowed"
                                );
                                ActiveSessionIteration::outputs(Vec::new())
                            }
                        }
                    }
                    RdpInputEvent::DismissHoveringTouchContact { contact_id } => {
                        trace!(contact_id, "RDPEI dismiss hovering touch contact");
                        match active_stage.prepare_rdpei_dismiss_hovering(contact_id) {
                            Some(Ok(batch)) => ActiveSessionIteration::dvc(batch),
                            Some(Err(error)) => {
                                warn!(%error, "Failed to encode RDPEI dismiss hovering");
                                ActiveSessionIteration::outputs(Vec::new())
                            }
                            None => ActiveSessionIteration::outputs(Vec::new()),
                        }
                    }
                    RdpInputEvent::Close => ActiveSessionIteration::outputs(active_stage.graceful_shutdown()?),
                    RdpInputEvent::SuppressOutput(pdu) => {
                        if suppress_output_support {
                            let mut frame = WriteBuf::new();
                            match active_stage.encode_static(&mut frame, ShareDataPdu::SuppressOutput(pdu)) {
                                Ok(_) => ActiveSessionIteration::outputs(vec![ActiveStageOutput::ResponseFrame(
                                    frame.into_inner(),
                                )]),
                                Err(error) => {
                                    warn!(%error, "Failed to encode SuppressOutputPdu");
                                    ActiveSessionIteration::outputs(Vec::new())
                                }
                            }
                        } else {
                            ActiveSessionIteration::outputs(Vec::new())
                        }
                    }
                    #[cfg(feature = "clipboard")]
                    RdpInputEvent::Clipboard(event) => {
                        ActiveSessionIteration::outputs(process_clipboard_message(&mut active_stage, event)?)
                    }
                    #[cfg(all(windows, feature = "camera"))]
                    RdpInputEvent::CameraSample(sample) => match sample.into_messages() {
                        Some((channel_id, messages)) => ActiveSessionIteration::dvc(
                            DvcMessageBatch::try_new(channel_id, messages).map_err(SessionError::pdu)?,
                        ),
                        None => ActiveSessionIteration::outputs(Vec::new()),
                    },
                    #[cfg(all(windows, feature = "private-dvc-pipe"))]
                    RdpInputEvent::PrivateDvcWrite(write) => {
                        let Some(access) = private_dvc else { continue; };
                        let revoked = write.revocation();
                        let Some(frame) = access.dispatch(write, |id, messages| {
                            let batch = DvcMessageBatch::try_new(id, messages).map_err(SessionError::pdu)?;
                            active_stage.encode_dvc_messages(batch.into_messages())
                        }) else { continue; };
                        let frame = frame?;
                        // A revoked, partially written multiplexed frame cannot be resumed.
                        // Terminate the carrier if cancellation wins during this write.
                        let write = tokio::select! {
                            biased;
                            () = revoked => None,
                            result = cancelable_operation(writer.write_all(&frame), close_receiver) => result,
                        };
                        let Some(result) = write else {
                            return Ok(RdpControlFlow::TerminatedGracefully(GracefulDisconnectReason::UserInitiated));
                        };
                        if let Err(error) = result {
                            return Ok(RdpControlFlow::transport_failure(ironrdp_session::custom_err!(
                                "write private DVC response", error
                            )));
                        }
                        ActiveSessionIteration::outputs(Vec::new())
                    }
                    RdpInputEvent::SendDvcMessages { channel_id, messages } => {
                        #[cfg(all(windows, feature = "private-dvc-pipe"))]
                        if private_dvc.is_some_and(|access| access.owns_channel(channel_id)) {
                            continue;
                        }
                        trace!(channel_id, ?messages, "Send DVC messages");
                        ActiveSessionIteration::dvc(
                            DvcMessageBatch::try_new(channel_id, messages).map_err(SessionError::pdu)?,
                        )
                    }
                    #[cfg(all(windows, feature = "webauthn"))]
                    RdpInputEvent::SystemWebAuthn(reply) => match reply.into_messages() {
                        Some((channel_id, messages)) => ActiveSessionIteration::dvc(
                            DvcMessageBatch::try_new(channel_id, messages).map_err(SessionError::pdu)?,
                        ),
                        None => ActiveSessionIteration::outputs(Vec::new()),
                    },
                    #[cfg(feature = "pnp")]
                    RdpInputEvent::Pnp(request) => pnp_iteration(&mut active_stage, request)?,
                    RdpInputEvent::SendStaticChannelData { channel_name, data } => {
                        #[cfg(all(windows, feature = "private-dvc-pipe"))]
                        if private_dvc.is_some() && channel_name.as_bytes().eq_ignore_ascii_case(b"drdynvc\0") {
                            continue;
                        }
                        let outputs = match active_stage.process_svc_messages_by_name(&channel_name, vec![SvcMessage::from(data)]) {
                            Ok(frame) => vec![ActiveStageOutput::ResponseFrame(frame)],
                            Err(error) => {
                                warn!(?channel_name, %error, "Unable to send static channel data");
                                Vec::new()
                            }
                        };
                        ActiveSessionIteration::outputs(outputs)
                    }
                    #[cfg(feature = "rdpdr")]
                    RdpInputEvent::AddRdpdrDrive { device_id, name } => {
                        ActiveSessionIteration::outputs(process_rdpdr_drive_change(&mut active_stage, device_id, Some(name))?)
                    }
                    #[cfg(feature = "rdpdr")]
                    RdpInputEvent::RemoveRdpdrDrive { device_id } => {
                        ActiveSessionIteration::outputs(process_rdpdr_drive_change(&mut active_stage, device_id, None)?)
                    }
                    #[cfg(feature = "location")]
                    RdpInputEvent::Location(request) => {
                        if request.is_cancelled_or_expired() {
                            ActiveSessionIteration::outputs(Vec::new())
                        } else {
                            let (latitude, longitude, altitude) = request.coordinates();
                            let prepared = match active_stage.get_dvc::<LocationClient>() {
                                None => Err(LocationInputError::ChannelUnavailable),
                                Some(dvc) if !dvc.processor().ready() => Err(LocationInputError::ChannelNotReady),
                                Some(dvc) => {
                                    let channel_id = dvc.channel_id();
                                    dvc.processor()
                                        .prepare_location(latitude, longitude, altitude)
                                        .map_err(|_| {
                                            warn!("Unable to encode location update");
                                            LocationInputError::EncodingFailed
                                        })
                                        .and_then(|(prepared, messages)| {
                                            DvcMessageBatch::try_new(channel_id, messages)
                                                .map(|batch| (prepared, batch))
                                                .map_err(|_| {
                                                    warn!("Unable to prepare location update");
                                                    LocationInputError::EncodingFailed
                                                })
                                        })
                                }
                            };

                            match prepared {
                                Err(error) => {
                                    request.complete(Err(error));
                                    ActiveSessionIteration::outputs(Vec::new())
                                }
                                Ok((prepared, batch)) => {
                                    if request.try_commit() {
                                        if let Some(mut dvc) = active_stage.get_dvc_mut::<LocationClient>() {
                                            dvc.processor_mut().commit_location(prepared);
                                            request.send_response(Ok(()));
                                            ActiveSessionIteration::dvc(batch)
                                        } else {
                                            request.send_response(Err(LocationInputError::ChannelUnavailable));
                                            ActiveSessionIteration::outputs(Vec::new())
                                        }
                                    } else {
                                        ActiveSessionIteration::outputs(Vec::new())
                                    }
                                }
                            }
                        }
                    }
                    #[cfg(feature = "text-input")]
                    RdpInputEvent::CommitText(text) => match crate::text_input::commit_text(&mut active_stage, &text) {
                        Some(batch) => ActiveSessionIteration::dvc(batch),
                        None => ActiveSessionIteration::outputs(Vec::new()),
                    },
                    #[cfg(feature = "w365")]
                    RdpInputEvent::SwitchToCloud => {
                        let batch = match active_stage.get_dvc::<VdcSwitchClient>() {
                            None => {
                                warn!("Virtual desktop control channel is not registered");
                                None
                            }
                            Some(dvc) => dvc
                                .processor()
                                .request_switch_to_cloud()
                                .and_then(|messages| DvcMessageBatch::try_new(dvc.channel_id(), messages))
                                .inspect_err(|error| warn!(%error, "Unable to request a switch to the cloud desktop"))
                                .ok(),
                        };
                        match batch {
                            Some(batch) => ActiveSessionIteration::dvc(batch),
                            None => ActiveSessionIteration::outputs(Vec::new()),
                        }
                    }
                    #[cfg(feature = "w365")]
                    RdpInputEvent::BatteryStatus(info) => {
                        let batch = match active_stage.get_dvc_mut::<BatteryStatusClient>() {
                            None => {
                                // `RdpOutputEvent::BatteryStatusRequested` asks for a reading again once the channel opens.
                                trace!("Dropping a battery reading because the battery status channel is not open");
                                None
                            }
                            Some(mut dvc) => {
                                let channel_id = dvc.channel_id();
                                dvc.processor_mut()
                                    .update_battery(info)
                                    .and_then(|messages| DvcMessageBatch::try_new(channel_id, messages))
                                    .inspect_err(|error| warn!(%error, "Unable to send a battery update"))
                                    .ok()
                            }
                        };
                        match batch {
                            Some(batch) => ActiveSessionIteration::dvc(batch),
                            None => ActiveSessionIteration::outputs(Vec::new()),
                        }
                    }
                    #[cfg(feature = "w365")]
                    RdpInputEvent::UploadScreenCapture { image_type, image } => {
                        let upload = match active_stage.get_dvc_mut::<ScreenCaptureClient>() {
                            None => {
                                warn!("Screen capture channel is not open");
                                None
                            }
                            Some(mut dvc) => {
                                let channel_id = dvc.channel_id();
                                dvc.processor_mut()
                                    .upload(image_type, image)
                                    .and_then(|(capture_id, messages)| {
                                        DvcMessageBatch::try_new(channel_id, messages).map(|batch| (capture_id, batch))
                                    })
                                    .inspect_err(|error| warn!(%error, "Unable to upload a screen capture"))
                                    .ok()
                            }
                        };
                        let event = RdpOutputEvent::ScreenCaptureUploaded {
                            capture_id: upload.as_ref().map(|(capture_id, _)| *capture_id),
                        };
                        if !send_active_output_event(output_event_sender, event, close_receiver).await? {
                            return Ok(RdpControlFlow::TerminatedGracefully(
                                GracefulDisconnectReason::UserInitiated,
                            ));
                        }
                        match upload {
                            Some((_, batch)) => ActiveSessionIteration::dvc(batch),
                            None => ActiveSessionIteration::outputs(Vec::new()),
                        }
                    }
                    #[cfg(all(windows, feature = "camera"))]
                    RdpInputEvent::Camera(event) => match crate::camera::process_hotplug(&mut active_stage, *event) {
                        Some(batch) => ActiveSessionIteration::dvc(batch),
                        None => ActiveSessionIteration::outputs(Vec::new()),
                    },
                    RdpInputEvent::RailExecute(execute) => {
                        let executable = execute.executable.clone();
                        let flags = execute.flags;
                        let (messages, failure_reason) = match active_stage.get_svc_processor_mut::<RailClient>() {
                            Some(rail_client) => match rail_client.queue_execute(execute) {
                                Ok(messages) => (Some(messages), None),
                                Err(error) => {
                                    warn!(%error, "Unable to queue RAIL Execute request");
                                    (None, Some(RailExecuteFailureReason::QueueRejected))
                                }
                            },
                            None => {
                                warn!("Unable to queue RAIL Execute request because RAIL is disabled");
                                (None, Some(RailExecuteFailureReason::RailUnavailable))
                            }
                        };
                        let outputs = match messages {
                            Some(messages) => match active_stage.process_svc_processor_messages(messages) {
                                Ok(frame) => (!frame.is_empty())
                                    .then_some(ActiveStageOutput::ResponseFrame(frame))
                                    .into_iter()
                                    .collect(),
                                Err(error) => {
                                    warn!(%error, "Unable to process RAIL Execute request");
                                    if !send_active_output_event(
                                        output_event_sender,
                                        RdpOutputEvent::RailExecuteFailed {
                                            executable,
                                            flags,
                                            reason: RailExecuteFailureReason::MessageProcessingFailed,
                                        },
                                        close_receiver,
                                    )
                                    .await?
                                    {
                                        return Ok(RdpControlFlow::TerminatedGracefully(
                                            GracefulDisconnectReason::UserInitiated,
                                        ));
                                    }
                                    Vec::new()
                                }
                            },
                            None => {
                                let reason = failure_reason.expect("RAIL Execute failure reason must be recorded");
                                if !send_active_output_event(
                                    output_event_sender,
                                    RdpOutputEvent::RailExecuteFailed {
                                        executable,
                                        flags,
                                        reason,
                                    },
                                    close_receiver,
                                )
                                .await?
                                {
                                    return Ok(RdpControlFlow::TerminatedGracefully(
                                        GracefulDisconnectReason::UserInitiated,
                                    ));
                                }
                                Vec::new()
                            }
                        };
                        ActiveSessionIteration::outputs(outputs)
                    }
                    RdpInputEvent::RailSystemParameters(parameters) => {
                        ActiveSessionIteration::outputs(rail_request_outputs(
                            &mut active_stage,
                            "RAIL system parameters",
                            |rail_client| rail_client.update_system_parameters(parameters),
                        ))
                    }
                    RdpInputEvent::Rail(event) => ActiveSessionIteration::outputs(rail_request_outputs(
                        &mut active_stage,
                        "RAIL input",
                        |rail_client| rail_client.queue_input(event),
                    )),
                    #[cfg(feature = "usb")]
                    RdpInputEvent::Urbdrc(event) => urbdrc_iteration(&mut active_stage, event)?,
                    }
                }
                _ = cleanup_interval.tick() => {
                // Drive clipboard lock timeout cleanup.
                #[cfg(feature = "clipboard")]
                let outputs = if let Some(cliprdr_client) = active_stage.get_svc_processor_mut::<ironrdp_cliprdr::CliprdrClient>() {
                    match cliprdr_client.drive_timeouts() {
                        Ok(svc_messages) => {
                            let frame = active_stage.process_svc_processor_messages(svc_messages)?;
                            if !frame.is_empty() {
                                vec![ActiveStageOutput::ResponseFrame(frame)]
                            } else {
                                Vec::new()
                            }
                        }
                        Err(e) => {
                            warn!(error = %e, "Clipboard timeout cleanup failed");
                            Vec::new()
                        }
                    }
                } else {
                    Vec::new()
                };
                #[cfg(not(feature = "clipboard"))]
                let outputs = Vec::new();
                ActiveSessionIteration::outputs(outputs)
                }
                _ = rdpdr_deferred => {
                    #[cfg(feature = "rdpdr")]
                    let outputs = {
                        poll_deferred_rdpdr_output(&mut active_stage)?.into_iter().collect()
                    };
                    #[cfg(not(feature = "rdpdr"))]
                    let outputs = Vec::new();
                    ActiveSessionIteration::outputs(outputs)
                }
                _ = async {
                match resize_deadline {
                    Some(deadline) => tokio::time::sleep_until(deadline).await,
                    None => core::future::pending().await,
                }
                } => {
                if let Some((request, reason)) = resize_queue.timed_out_request(tokio::time::Instant::now()) {
                    if resize_reconnect {
                        return Ok(request.reconnect_with_new_size(reason));
                    }
                    resize_queue = ResizeQueue::default();
                    if !report_skipped_resize(output_event_sender, close_receiver, &request, reason).await? {
                        break 'outer GracefulDisconnectReason::UserInitiated;
                    }
                }
                ActiveSessionIteration::outputs(Vec::new())
                }
                _ = watchdog_interval.tick() => {
                    let idle = last_rx_at.elapsed();
                    if let Some(probed_at) = watchdog_probe_sent_at {
                        if probed_at.elapsed() >= Duration::from_secs(READ_WATCHDOG_PROBE_GRACE_SECS)
                            && idle >= Duration::from_secs(READ_WATCHDOG_IDLE_SECS + READ_WATCHDOG_PROBE_GRACE_SECS)
                        {
                            let err = io::Error::new(
                                io::ErrorKind::TimedOut,
                                "RDP server did not respond to liveness probe",
                            );
                            return Ok(RdpControlFlow::transport_failure(ironrdp_session::custom_err!(
                                "read watchdog dead-peer timeout",
                                err
                            )));
                        }
                        ActiveSessionIteration::outputs(Vec::new())
                    } else if idle >= Duration::from_secs(READ_WATCHDOG_IDLE_SECS) {
                        watchdog_probe_sent_at = Some(tokio::time::Instant::now());
                        let frames = active_stage
                            .request_full_redraw(1, 1, refresh_rect_support, suppress_output_support)
                            .unwrap_or_default();
                        ActiveSessionIteration::outputs(
                            frames.into_iter().map(ActiveStageOutput::ResponseFrame).collect(),
                        )
                    } else {
                        ActiveSessionIteration::outputs(Vec::new())
                    }
                }
                _ = async {
                    match rail_queue_release_deadline {
                        Some(deadline) => tokio::time::sleep_until(deadline).await,
                        None => core::future::pending().await,
                    }
                } => {
                    rail_queue_release_deadline = None;
                    let messages = active_stage
                        .get_svc_processor_mut::<RailClient>()
                        .map(RailClient::release_queued_after_handshake)
                        .transpose()
                        .map_err(|error| ironrdp_session::custom_err!("RAIL", error))?;
                    let outputs = match messages {
                        Some(messages) => {
                            let frame = active_stage.process_svc_processor_messages(messages)?;
                            (!frame.is_empty())
                                .then_some(ActiveStageOutput::ResponseFrame(frame))
                                .into_iter()
                                .collect()
                        }
                        None => Vec::new(),
                    };
                    ActiveSessionIteration::outputs(outputs)
                }
                _ = sleep_until_deadline(video_deadline) => {
                    // Due video pictures are composited below.
                    ActiveSessionIteration::outputs(Vec::new())
                }
                _ = sleep_until_deadline(input_batch_deadline) => {
                    match input_batcher.flush(tokio::time::Instant::now()) {
                        Some(events) => process_input(&mut active_stage, &mut image, &events, input_transport)?,
                        None => ActiveSessionIteration::outputs(Vec::new()),
                    }
                }
                _ = async { match fake_events_interval.as_mut() {
                Some(interval) => interval.tick().await,
                None => core::future::pending().await,
                }} => {
                // Anti-idle: synthesize a no-op mouse move if the session has been idle for at least
                // the configured interval, keeping the connection alive without user interaction.
                if fake_events_interval.as_ref().map_or(Duration::MAX, |i| i.period()) <= last_input.elapsed() {
                    last_input = tokio::time::Instant::now();
                    let mut events = SmallVec::<[FastPathInputEvent; 2]>::new();
                    events.push(FastPathInputEvent::MouseEvent(MousePdu {
                        flags: PointerFlags::MOVE,
                        number_of_wheel_rotation_units: 0,
                        x_position: last_mouse_pos.0,
                        y_position: last_mouse_pos.1,
                    }));
                    let events = input_batcher.queue_forced(events, tokio::time::Instant::now());
                    process_input(&mut active_stage, &mut image, &events, input_transport)?
                } else {
                    ActiveSessionIteration::outputs(Vec::new())
                }
                }
            }
        };

        #[cfg(feature = "telemetry")]
        {
            // The report waits for an iteration without another dynamic channel batch.
            // UNTESTED: no test drives the session loop; `ConnectionTelemetry::step` tests cover `can_send`.
            let can_send = iteration
                .dvc_batch
                .as_ref()
                .is_none_or(|batch| batch.messages().is_empty());
            if let Some(batch) = connection_telemetry.report(&active_stage, can_send) {
                iteration.dvc_batch = Some(batch);
                // A tunneled request's reply route does not apply to the telemetry report.
                iteration.reply_tunnel = None;
            }
        }

        #[cfg(feature = "video")]
        if crate::video::present(
            &mut active_stage,
            &mut image,
            &mut iteration.outputs,
            &mut iteration.dvc_batch,
        )? {
            // A tunneled request's reply route does not apply to the video notifications.
            iteration.reply_tunnel = None;
        }

        crate::mouse_cursor::present(&mut active_stage, &mut image, &mut iteration.outputs)?;

        #[cfg(feature = "text-input")]
        if crate::text_input::flush(&mut active_stage, &mut iteration.outputs, &mut iteration.dvc_batch)? {
            // Text input replies travel on their own channel, whatever produced the iteration.
            iteration.reply_tunnel = None;
        }

        if let Some(batch) = iteration.dvc_batch {
            let channel_id = batch.channel_id();
            let messages = batch.into_messages();
            #[cfg(feature = "udp")]
            let route_over_udp = iteration.reply_tunnel == Some(SoftSyncTunnelType::RELIABLE_UDP)
                || active_stage.dvc_tunnel_for_channel(channel_id) == Some(SoftSyncTunnelType::RELIABLE_UDP);
            #[cfg(not(feature = "udp"))]
            let route_over_udp = {
                let _ = (channel_id, iteration.reply_tunnel);
                false
            };
            if route_over_udp {
                #[cfg(feature = "udp")]
                {
                    let Some(transport) = udp_tunnel.transport.as_ref() else {
                        return Ok(RdpControlFlow::udp_failure(ironrdp_session::general_err!(
                            "reliable UDP tunnel is unavailable for a Soft-Sync channel"
                        )));
                    };
                    for message in messages {
                        let payload = message
                            .encode_unframed_pdu()
                            .map_err(|error| ironrdp_session::custom_err!("encode tunneled DVC message", error))?;
                        let Some(result) = cancelable_operation(transport.send(payload), close_receiver).await else {
                            return Ok(RdpControlFlow::TerminatedGracefully(
                                GracefulDisconnectReason::UserInitiated,
                            ));
                        };
                        if let Err(error) = result {
                            return Ok(RdpControlFlow::udp_failure(ironrdp_session::custom_err!(
                                "write reliable UDP tunnel data",
                                error
                            )));
                        }
                    }
                }
            } else {
                let frame = active_stage.encode_dvc_messages(messages)?;
                // Preserve DVC-before-associated-output ordering, notably Display Control
                // resize before the corresponding RAIL desktop-size update.
                iteration.outputs.insert(0, ActiveStageOutput::ResponseFrame(frame));
            }
        }

        let mut desktop_damage_regions = active_stage.take_damage_regions();
        let mut desktop_damage_delivered = false;
        for out in iteration.outputs {
            match out {
                ActiveStageOutput::AutoReconnectCookie(cookie) => {
                    *auto_reconnect_cookie = Some(cookie);
                    session_status.set_auto_reconnect_cookie_available(true);
                    debug!("Received a Server Auto-Reconnect Cookie");
                }
                // The status pre-scan above discarded the reconnect state before
                // success can be reported; this output has no host-facing event.
                ActiveStageOutput::AutoReconnectFailed => {}
                ActiveStageOutput::ServerRedirection(redirection) => {
                    return Ok(RdpControlFlow::ServerRedirection(redirection));
                }
                ActiveStageOutput::ResponseFrame(frame) => {
                    let Some(result) = cancelable_operation(writer.write_all(&frame), close_receiver).await else {
                        return Ok(RdpControlFlow::TerminatedGracefully(
                            GracefulDisconnectReason::UserInitiated,
                        ));
                    };
                    if let Err(error) = result {
                        return Ok(RdpControlFlow::transport_failure(ironrdp_session::custom_err!(
                            "write response",
                            error
                        )));
                    }
                }
                ActiveStageOutput::GraphicsReset { width, height, size_changed } => {
                    let requested = resize_queue.complete_graphics_resize((width, height), size_changed);
                    if (size_changed || requested.is_some())
                        && !send_active_output_event(
                            output_event_sender,
                            RdpOutputEvent::DesktopGeometry { width, height },
                            close_receiver,
                        ).await?
                    {
                        return Ok(RdpControlFlow::TerminatedGracefully(GracefulDisconnectReason::UserInitiated));
                    }
                    if let Some(request) = requested
                        && (request.width, request.height) != (width, height)
                        && !report_skipped_resize(
                            output_event_sender, close_receiver, &request, DisplayResizeFallbackReason::DifferentSizeApplied,
                        ).await?
                    {
                        return Ok(RdpControlFlow::TerminatedGracefully(GracefulDisconnectReason::UserInitiated));
                    }
                }
                ActiveStageOutput::GraphicsUpdate(region) => {
                    let width =
                        NonZeroU16::new(image.width()).ok_or_else(|| ironrdp_session::general_err!("width is zero"))?;
                    let height = NonZeroU16::new(image.height())
                        .ok_or_else(|| ironrdp_session::general_err!("height is zero"))?;
                    if desktop_update_enabled {
                        if desktop_damage_delivered {
                            continue;
                        }
                        desktop_damage_delivered = true;
                        let extent = (width, height);
                        if desktop_update_extent != Some(extent) {
                            desktop_update_extent = Some(extent);
                            let update = pack_desktop_update(
                                &image,
                                width,
                                height,
                                InclusiveRectangle {
                                    left: 0,
                                    top: 0,
                                    right: width.get() - 1,
                                    bottom: height.get() - 1,
                                },
                            )?;
                            if !send_active_output_event(
                                output_event_sender,
                                RdpOutputEvent::DesktopUpdate(update),
                                close_receiver,
                            )
                            .await?
                            {
                                return Ok(RdpControlFlow::TerminatedGracefully(
                                    GracefulDisconnectReason::UserInitiated,
                                ));
                            }
                            desktop_damage_regions.clear();
                        } else {
                            if desktop_damage_regions.is_empty() {
                                desktop_damage_regions.push(region);
                            }
                            for region in desktop_damage_regions.drain(..) {
                                let update = pack_desktop_update(&image, width, height, region)?;
                                if !send_active_output_event(
                                    output_event_sender,
                                    RdpOutputEvent::DesktopUpdate(update),
                                    close_receiver,
                                )
                                .await?
                                {
                                    return Ok(RdpControlFlow::TerminatedGracefully(
                                        GracefulDisconnectReason::UserInitiated,
                                    ));
                                }
                            }
                        }
                        continue;
                    }

                    let buffer = pack_desktop_update(
                        &image,
                        width,
                        height,
                        InclusiveRectangle {
                            left: 0,
                            top: 0,
                            right: width.get() - 1,
                            bottom: height.get() - 1,
                        },
                    )?
                    .buffer;
                    if !send_active_output_event(
                        output_event_sender,
                        RdpOutputEvent::Image { buffer, width, height },
                        close_receiver,
                    )
                    .await?
                    {
                        return Ok(RdpControlFlow::TerminatedGracefully(
                            GracefulDisconnectReason::UserInitiated,
                        ));
                    }
                }
                ActiveStageOutput::PointerDefault => {
                    if !send_active_output_event(output_event_sender, RdpOutputEvent::PointerDefault, close_receiver)
                        .await?
                    {
                        return Ok(RdpControlFlow::TerminatedGracefully(
                            GracefulDisconnectReason::UserInitiated,
                        ));
                    }
                }
                ActiveStageOutput::PointerHidden => {
                    if !send_active_output_event(output_event_sender, RdpOutputEvent::PointerHidden, close_receiver)
                        .await?
                    {
                        return Ok(RdpControlFlow::TerminatedGracefully(
                            GracefulDisconnectReason::UserInitiated,
                        ));
                    }
                }
                ActiveStageOutput::PointerPosition { x, y } => {
                    if !send_active_output_event(
                        output_event_sender,
                        RdpOutputEvent::PointerPosition { x, y },
                        close_receiver,
                    )
                    .await?
                    {
                        return Ok(RdpControlFlow::TerminatedGracefully(
                            GracefulDisconnectReason::UserInitiated,
                        ));
                    }
                }
                ActiveStageOutput::PointerBitmap(pointer) => {
                    if !send_active_output_event(
                        output_event_sender,
                        RdpOutputEvent::PointerBitmap(pointer),
                        close_receiver,
                    )
                    .await?
                    {
                        return Ok(RdpControlFlow::TerminatedGracefully(
                            GracefulDisconnectReason::UserInitiated,
                        ));
                    }
                }
                ActiveStageOutput::MonitorLayout(monitors) => {
                    if !send_active_output_event(
                        output_event_sender,
                        RdpOutputEvent::MonitorLayout(monitors),
                        close_receiver,
                    )
                    .await?
                    {
                        return Ok(RdpControlFlow::TerminatedGracefully(
                            GracefulDisconnectReason::UserInitiated,
                        ));
                    }
                }
                ActiveStageOutput::WindowingOrders(orders) => {
                    if !send_active_output_event(
                        output_event_sender,
                        RdpOutputEvent::WindowingOrders(orders),
                        close_receiver,
                    )
                    .await?
                    {
                        return Ok(RdpControlFlow::TerminatedGracefully(
                            GracefulDisconnectReason::UserInitiated,
                        ));
                    }
                }
                ActiveStageOutput::WindowSurfaceUpdates(updates) => {
                    if !send_active_output_event(
                        output_event_sender,
                        RdpOutputEvent::WindowSurfaceUpdates(updates),
                        close_receiver,
                    )
                    .await?
                    {
                        return Ok(RdpControlFlow::TerminatedGracefully(
                            GracefulDisconnectReason::UserInitiated,
                        ));
                    }
                }
                ActiveStageOutput::SaveSessionInfo { logon_complete: true } => {
                    if !post_logon_redraw_requested {
                        post_logon_redraw_requested = true;
                        let redraw_frames = active_stage.request_full_redraw(
                            image.width(),
                            image.height(),
                            refresh_rect_support,
                            suppress_output_support,
                        )?;
                        let redraw_requested = !redraw_frames.is_empty();

                        for frame in redraw_frames {
                            let Some(result) = cancelable_operation(writer.write_all(&frame), close_receiver).await
                            else {
                                return Ok(RdpControlFlow::TerminatedGracefully(
                                    GracefulDisconnectReason::UserInitiated,
                                ));
                            };
                            if let Err(error) = result {
                                return Ok(RdpControlFlow::transport_failure(ironrdp_session::custom_err!(
                                    "write post-logon redraw request",
                                    error
                                )));
                            }
                        }

                        if redraw_requested
                            && !send_active_output_event(
                                output_event_sender,
                                RdpOutputEvent::PostLogonDisplayRedraw,
                                close_receiver,
                            )
                            .await?
                        {
                            return Ok(RdpControlFlow::TerminatedGracefully(
                                GracefulDisconnectReason::UserInitiated,
                            ));
                        }
                    }
                    #[cfg(feature = "usb")]
                    if let Some(control) = &runtime_usb {
                        control.login_completed();
                    }
                    if !send_active_output_event(output_event_sender, RdpOutputEvent::LoginComplete, close_receiver)
                        .await?
                    {
                        return Ok(RdpControlFlow::TerminatedGracefully(
                            GracefulDisconnectReason::UserInitiated,
                        ));
                    }
                }
                ActiveStageOutput::SaveSessionInfo { logon_complete: false } => {}
                ActiveStageOutput::SessionId(session_id) => {
                    if !send_active_output_event(
                        output_event_sender,
                        RdpOutputEvent::RemoteSessionId(session_id),
                        close_receiver,
                    )
                    .await?
                    {
                        return Ok(RdpControlFlow::TerminatedGracefully(
                            GracefulDisconnectReason::UserInitiated,
                        ));
                    }
                }
                ActiveStageOutput::DeactivateAll => {
                    // Deactivation-Reactivation Sequence:
                    // https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpbcgr/dfc234ce-481a-4674-9a5d-2a7bafb14432
                    debug!("Executing Deactivation-Reactivation Sequence");
                    let mut connection_activation = activation_factory.create();
                    let mut buf = WriteBuf::new();
                    'activation_seq: loop {
                        let step = single_sequence_step_read(&mut reader, &mut connection_activation, &mut buf);
                        let step_deadline = tokio::time::Instant::now() + DISPLAY_CONTROL_READY_TIMEOUT;
                        let written = if let Some(in_flight) = resize_queue.in_flight.as_ref() {
                            match cancelable_operation(
                                tokio::time::timeout_at(step_deadline, step),
                                close_receiver,
                            )
                            .await
                            {
                                Some(Ok(result)) => {
                                    last_rx_at = tokio::time::Instant::now();
                                    watchdog_probe_sent_at = None;
                                    result
                                }
                                Some(Err(_)) => {
                                    if !resize_reconnect {
                                        let error = io::Error::new(io::ErrorKind::TimedOut, "RDP reactivation timed out");
                                        return Ok(RdpControlFlow::transport_failure(ironrdp_session::custom_err!(
                                            "read deactivation-reactivation sequence step",
                                            error
                                        )));
                                    }
                                    let request = resize_queue
                                        .pending
                                        .as_ref()
                                        .map_or(&in_flight.request, |pending| &pending.request);
                                    return Ok(request
                                        .reconnect_with_new_size(DisplayResizeFallbackReason::ReactivationTimedOut));
                                }
                                None => {
                                    return Ok(RdpControlFlow::TerminatedGracefully(
                                        GracefulDisconnectReason::UserInitiated,
                                    ));
                                }
                            }
                        } else {
                            match cancelable_operation(
                                tokio::time::timeout_at(step_deadline, step),
                                close_receiver,
                            )
                            .await
                            {
                                Some(Ok(result)) => {
                                    last_rx_at = tokio::time::Instant::now();
                                    watchdog_probe_sent_at = None;
                                    result
                                }
                                Some(Err(_)) => {
                                    let error = io::Error::new(io::ErrorKind::TimedOut, "RDP reactivation timed out");
                                    return Ok(RdpControlFlow::transport_failure(ironrdp_session::custom_err!(
                                        "read deactivation-reactivation sequence step",
                                        error
                                    )));
                                }
                                None => {
                                    return Ok(RdpControlFlow::TerminatedGracefully(
                                        GracefulDisconnectReason::UserInitiated,
                                    ));
                                }
                            }
                        };
                        let written = match written {
                            Ok(written) => written,
                            Err(error) if is_transport_session_error(&error) => {
                                return Ok(RdpControlFlow::transport_failure(ironrdp_session::custom_err!(
                                    "read deactivation-reactivation sequence step",
                                    error
                                )));
                            }
                            Err(error) => {
                                return Err(ironrdp_session::custom_err!(
                                    "read deactivation-reactivation sequence step",
                                    error
                                ));
                            }
                        };
                        if written.size().is_some() {
                            let Some(result) =
                                cancelable_operation(writer.write_all(buf.filled()), close_receiver).await
                            else {
                                return Ok(RdpControlFlow::TerminatedGracefully(
                                    GracefulDisconnectReason::UserInitiated,
                                ));
                            };
                            if let Err(error) = result {
                                return Ok(RdpControlFlow::transport_failure(ironrdp_session::custom_err!(
                                    "write deactivation-reactivation sequence step",
                                    error
                                )));
                            }
                        }
                        if let ConnectionActivationState::Redirected { redirection } =
                            connection_activation.connection_activation_state()
                        {
                            return Ok(RdpControlFlow::ServerRedirection(redirection));
                        }
                        if let ConnectionActivationState::Finalized {
                            desktop_size,
                            share_id,
                            input_flags,
                            enable_server_pointer,
                            pointer_software_rendering,
                            static_channel_chunk_size,
                            refresh_rect_support: reactivated_refresh_rect_support,
                            suppress_output_support: reactivated_suppress_output_support,
                            window_support_level,
                            ..
                        } = connection_activation.connection_activation_state()
                        {
                            debug!(?desktop_size, "Deactivation-Reactivation Sequence completed");
                            image = DecodedImage::new(PixelFormat::RgbA32, desktop_size.width, desktop_size.height);
                            desktop_update_extent = None;
                            let requested_resize = resize_queue.in_flight.as_ref().map(|pending| pending.request.clone());
                            resize_queue.completed();
                            if let Some(request) = requested_resize
                                && (request.width, request.height) != (desktop_size.width, desktop_size.height)
                                && !report_skipped_resize(
                                    output_event_sender, close_receiver, &request, DisplayResizeFallbackReason::DifferentSizeApplied,
                                ).await?
                            {
                                return Ok(RdpControlFlow::TerminatedGracefully(GracefulDisconnectReason::UserInitiated));
                            }
                            if !active_stage.reactivate(
                                connection_activation.io_channel_id(),
                                connection_activation.user_channel_id(),
                                share_id,
                                enable_server_pointer,
                                pointer_software_rendering,
                                static_channel_chunk_size,
                            ) {
                                return Err(ironrdp_session::general_err!("invalid static channel chunk size"));
                            }
                            active_stage.set_window_support_level(window_support_level);
                            #[cfg(feature = "experimental-classic-glyph")]
                            if connection_activation.classic_glyphs_advertised() && !active_stage.enable_experimental_glyph_orders() {
                                return Err(ironrdp_session::general_err!("cannot apply reactivated FastIndex capabilities"));
                            }
                            if !send_active_output_event(
                                output_event_sender,
                                RdpOutputEvent::DesktopGeometry {
                                    width: desktop_size.width,
                                    height: desktop_size.height,
                                },
                                close_receiver,
                            ).await?
                            {
                                return Ok(RdpControlFlow::TerminatedGracefully(GracefulDisconnectReason::UserInitiated));
                            }
                            input_transport = InputTransport::from_server_flags(input_flags, force_slow_path_input);
                            if !send_active_output_event(
                                output_event_sender,
                                RdpOutputEvent::InputTransport(input_transport),
                                close_receiver,
                            ).await?
                            {
                                return Ok(RdpControlFlow::TerminatedGracefully(GracefulDisconnectReason::UserInitiated));
                            }
                            if !send_active_output_event(
                                output_event_sender,
                                RdpOutputEvent::ServerInputFlags(input_flags),
                                close_receiver,
                            )
                            .await?
                            {
                                return Ok(RdpControlFlow::TerminatedGracefully(
                                    GracefulDisconnectReason::UserInitiated,
                                ));
                            }
                            if let Some(monitor_layout) = connection_activation.monitor_layout()
                                && !send_active_output_event(
                                    output_event_sender,
                                    RdpOutputEvent::MonitorLayout(monitor_layout.monitors),
                                    close_receiver,
                                )
                                .await?
                            {
                                return Ok(RdpControlFlow::TerminatedGracefully(
                                    GracefulDisconnectReason::UserInitiated,
                                ));
                            }
                            if let Some(messages) =
                                active_stage.get_svc_processor_mut::<RailClient>().map(|rail_client| {
                                    rail_client.update_desktop_size(desktop_size.width, desktop_size.height)
                                })
                            {
                                let frame = active_stage.process_svc_processor_messages(messages)?;
                                if !frame.is_empty() {
                                    let Some(result) =
                                        cancelable_operation(writer.write_all(&frame), close_receiver).await
                                    else {
                                        return Ok(RdpControlFlow::TerminatedGracefully(
                                            GracefulDisconnectReason::UserInitiated,
                                        ));
                                    };
                                    if let Err(error) = result {
                                        return Ok(RdpControlFlow::transport_failure(ironrdp_session::custom_err!(
                                            "write RAIL desktop size update",
                                            error
                                        )));
                                    }
                                }
                            }
                            refresh_rect_support = reactivated_refresh_rect_support;
                            suppress_output_support = reactivated_suppress_output_support;
                            break 'activation_seq;
                        }
                    }
                }
                ActiveStageOutput::MultitransportRequest(request) => {
                    #[cfg(feature = "udp")]
                    {
                        use ironrdp_pdu::rdp::multitransport::RequestedProtocol;
                        let protocol = request.requested_protocol;
                        if !udp_tunnel.attempted_protocols.contains(&protocol) {
                            udp_tunnel.attempted_protocols.push(protocol);
                            if multitransport_soft_sync && protocol == RequestedProtocol::UdpFecR {
                                if let Some(mut config) = udp_tunnel.bootstrap.clone() {
                                    config.tls.certificate_validation_callback = config.tls.certificate_validation_callback
                                        .map(|callback| udp_certificate_scope.token().wrap(callback));
                                    let request_id = request.request_id;
                                    udp_bootstrap.spawn(async move {
                                        (request_id, bootstrap_udp_transport(request, config).await)
                                    });
                                    continue;
                                }
                            }
                        }
                    }
                    debug!(request_id = request.request_id, ?request.requested_protocol, "Declining multitransport request");
                    let outcome = ironrdp_connector::MultitransportResult::Failure(MultitransportResponsePdu::E_ABORT);

                    if let Some(response) = outcome.response_pdu(request.request_id, multitransport_soft_sync) {
                        let frame = active_stage.encode_multitransport_response(&response)?;
                        let Some(result) = cancelable_operation(writer.write_all(&frame), close_receiver).await else {
                            return Ok(RdpControlFlow::TerminatedGracefully(
                                GracefulDisconnectReason::UserInitiated,
                            ));
                        };
                        if let Err(error) = result {
                            return Ok(RdpControlFlow::transport_failure(ironrdp_session::custom_err!(
                                "write multitransport response",
                                error
                            )));
                        }
                    }
                }
                ActiveStageOutput::AutoDetect(request) => {
                    debug!(?request, "Auto-detect");
                    if let AutoDetectRequest::NetworkCharacteristicsResult {
                        base_rtt_ms,
                        bandwidth_kbps,
                        average_rtt_ms,
                        ..
                    } = request
                        && !send_active_output_event(
                            output_event_sender,
                            RdpOutputEvent::NetworkCharacteristics {
                                base_rtt_ms,
                                bandwidth_kbps,
                                average_rtt_ms,
                            },
                            close_receiver,
                        )
                        .await?
                    {
                        return Ok(RdpControlFlow::TerminatedGracefully(
                            GracefulDisconnectReason::UserInitiated,
                        ));
                    }
                }
                ActiveStageOutput::LogonErrors(errors) => {
                    debug!(?errors, "Server logon error notification");
                    if !send_active_output_event(
                        output_event_sender,
                        RdpOutputEvent::LogonError(errors),
                        close_receiver,
                    )
                    .await?
                    {
                        return Ok(RdpControlFlow::TerminatedGracefully(
                            GracefulDisconnectReason::UserInitiated,
                        ));
                    }
                }
                ActiveStageOutput::Terminate(reason) => break 'outer reason,
            }
        }

        #[cfg(feature = "clipboard")]
        {
            let status = match active_stage.get_svc_processor_mut::<ironrdp_cliprdr::CliprdrClient>() {
                Some(clipboard) if clipboard.is_ready() => Some(true),
                Some(_) if now.elapsed() < Duration::from_secs(10) => None,
                _ => Some(false),
            };
            if let Some(ready) = status
                && clipboard_status_reported != status
            {
                clipboard_status_reported = status;
                let event = if ready { RdpOutputEvent::ClipboardReady } else { RdpOutputEvent::ClipboardUnavailable };
                if !send_active_output_event(output_event_sender, event, close_receiver).await? {
                    return Ok(RdpControlFlow::TerminatedGracefully(GracefulDisconnectReason::UserInitiated));
                }
            }
        }

        #[cfg(feature = "sound")]
        if let Some(status) = session_status.playback.status(now.elapsed())
            && playback_status_reported != Some(status)
        {
            playback_status_reported = Some(status);
            if !send_active_output_event(output_event_sender, RdpOutputEvent::AudioPlayback(status), close_receiver).await? {
                return Ok(RdpControlFlow::TerminatedGracefully(GracefulDisconnectReason::UserInitiated));
            }
        }

        let current_rdpei_input_state = active_stage.rdpei_input_state();
        if rdpei_input_state != Some(current_rdpei_input_state) {
            rdpei_input_state = Some(current_rdpei_input_state);
            debug!(state = ?current_rdpei_input_state, "RDPEI input state changed");
            if !send_active_output_event(
                output_event_sender,
                RdpOutputEvent::RdpeiInputState(current_rdpei_input_state),
                close_receiver,
            )
            .await?
            {
                return Ok(RdpControlFlow::TerminatedGracefully(
                    GracefulDisconnectReason::UserInitiated,
                ));
            }
        }

        if malformed_bitmap_redraw_queued
            && !send_active_output_event(
                output_event_sender,
                RdpOutputEvent::MalformedBitmapDisplayRedraw,
                close_receiver,
            )
            .await?
        {
            return Ok(RdpControlFlow::TerminatedGracefully(
                GracefulDisconnectReason::UserInitiated,
            ));
        }

        for event in active_stage
            .get_svc_processor_mut::<RailClient>()
            .map(RailClient::take_events)
            .unwrap_or_default()
        {
            let output_event = match event {
                RailEvent::Handshake {
                    handshake_ex_flags,
                    initialization_message_count,
                    queued_execute_count,
                } => {
                    rail_queue_release_deadline = Some(tokio::time::Instant::now() + Duration::from_millis(250));
                    RdpOutputEvent::RailHandshake {
                        handshake_ex_flags,
                        initialization_message_count,
                        queued_execute_count,
                    }
                }
                RailEvent::DesktopSynchronized { released_execute_count } => {
                    RdpOutputEvent::RailDesktopSynchronized { released_execute_count }
                }
                RailEvent::PostHandshakeQueueReleased { released_execute_count } => {
                    RdpOutputEvent::RailPostHandshakeQueueReleased { released_execute_count }
                }
                RailEvent::ExecuteResult(result) => RdpOutputEvent::RailExecuteResult(result),
                RailEvent::ApplicationId {
                    window_id,
                    application_id,
                    process_id,
                    process_image_name,
                } => RdpOutputEvent::RailApplicationId {
                    window_id,
                    application_id,
                    process_id,
                    process_image_name,
                },
                RailEvent::Control(control) => RdpOutputEvent::RailControl(control),
            };
            if !send_active_output_event(output_event_sender, output_event, close_receiver).await? {
                return Ok(RdpControlFlow::TerminatedGracefully(
                    GracefulDisconnectReason::UserInitiated,
                ));
            }
        }

        // Events dynamic channel handlers raised during this iteration.
        if !output_event_sender
            .send_deferred(close_receiver)
            .await
            .map_err(|error| ironrdp_session::custom_err!("output_event_sender", error))?
        {
            return Ok(RdpControlFlow::TerminatedGracefully(
                GracefulDisconnectReason::UserInitiated,
            ));
        }

        if resize_queue.in_flight.is_none()
            && let Some(pending) = resize_queue.pending.as_ref()
        {
            let mut request = pending.request.clone();
            match active_stage.display_control_ready() {
                Some(true) => 'pending_resize: {
                    let batch = match request
                        .prepare(&mut active_stage)
                        .ok_or_else(|| ironrdp_session::general_err!("Display Control became unavailable"))?
                    {
                        Err(error) if request.layout.is_some() => {
                            resize_queue.pending = None;
                            if !report_rejected_monitor_layout(output_event_sender, close_receiver, &error).await? {
                                return Ok(RdpControlFlow::TerminatedGracefully(
                                    GracefulDisconnectReason::UserInitiated,
                                ));
                            }
                            break 'pending_resize;
                        }
                        Err(error) => {
                            resize_queue.pending = None;
                            debug!(%error, "Display Control rejected the deferred resize layout");
                            if !report_skipped_resize(output_event_sender, close_receiver, &request, DisplayResizeFallbackReason::LayoutRejected).await? {
                                return Ok(RdpControlFlow::TerminatedGracefully(GracefulDisconnectReason::UserInitiated));
                            }
                            break 'pending_resize;
                        }
                        Ok(batch) => batch,
                    };
                    resize_queue.pending = None;
                    resize_queue.mark_in_flight(request);
                    let channel_id = batch.channel_id();
                    let messages = batch.into_messages();
                    #[cfg(feature = "udp")]
                    let route_over_udp =
                        active_stage.dvc_tunnel_for_channel(channel_id) == Some(SoftSyncTunnelType::RELIABLE_UDP);
                    #[cfg(not(feature = "udp"))]
                    let route_over_udp = {
                        let _ = channel_id;
                        false
                    };
                    if route_over_udp {
                        #[cfg(feature = "udp")]
                        {
                            let Some(transport) = udp_tunnel.transport.as_ref() else {
                                return Ok(RdpControlFlow::udp_failure(ironrdp_session::general_err!(
                                    "reliable UDP tunnel is unavailable for a Soft-Sync channel"
                                )));
                            };
                            for message in messages {
                                let payload = message
                                    .encode_unframed_pdu()
                                    .map_err(|error| ironrdp_session::custom_err!("encode tunneled resize", error))?;
                                let Some(result) = cancelable_operation(transport.send(payload), close_receiver).await
                                else {
                                    return Ok(RdpControlFlow::TerminatedGracefully(
                                        GracefulDisconnectReason::UserInitiated,
                                    ));
                                };
                                if let Err(error) = result {
                                    return Ok(RdpControlFlow::udp_failure(ironrdp_session::custom_err!(
                                        "write pending resize over reliable UDP",
                                        error
                                    )));
                                }
                            }
                        }
                    } else {
                        let response_frame = active_stage.encode_dvc_messages(messages)?;
                        let Some(result) =
                            cancelable_operation(writer.write_all(&response_frame), close_receiver).await
                        else {
                            return Ok(RdpControlFlow::TerminatedGracefully(
                                GracefulDisconnectReason::UserInitiated,
                            ));
                        };
                        if let Err(error) = result {
                            return Ok(RdpControlFlow::transport_failure(ironrdp_session::custom_err!(
                                "write pending resize",
                                error
                            )));
                        }
                    }
                }
                None => {
                    let reason = DisplayResizeFallbackReason::DisplayControlUnavailable;
                    if resize_reconnect {
                        return Ok(request.reconnect_with_new_size(reason));
                    }
                    resize_queue.pending = None;
                    if !report_skipped_resize(output_event_sender, close_receiver, &request, reason).await? {
                        break 'outer GracefulDisconnectReason::UserInitiated;
                    }
                }
                Some(false) => {}
            }
        }
    };

    Ok(RdpControlFlow::TerminatedGracefully(disconnect_reason))
}

async fn report_skipped_resize(
    output: &crate::output_channel::OutputEventSender,
    close: &mut watch::Receiver<bool>,
    request: &ResizeRequest,
    reason: DisplayResizeFallbackReason,
) -> SessionResult<bool> {
    send_active_output_event(output, RdpOutputEvent::DisplayResizeSkipped {
        width: request.width,
        height: request.height,
        reason,
    }, close).await
}

#[cfg(feature = "clipboard")]
fn process_clipboard_message(
    active_stage: &mut ActiveStage,
    event: ClipboardMessage,
) -> SessionResult<Vec<ActiveStageOutput>> {
    let Some(cliprdr_client) = active_stage.get_svc_processor_mut::<ironrdp_cliprdr::CliprdrClient>() else {
        warn!("Clipboard event received, but Cliprdr is not available");
        return Ok(Vec::new());
    };

    // Messages the backend queued for the previous channel can reach a new one before it is ready
    // (the input queue outlives reconnections): they are dropped rather than ending the session.
    let needs_ready = matches!(
        event,
        ClipboardMessage::SendInitiateFileCopy(_)
            | ClipboardMessage::SendFormatData(_)
            | ClipboardMessage::SendInitiatePaste(_)
            | ClipboardMessage::SendFileContentsRequest(_)
            | ClipboardMessage::SendFileContentsResponse(_)
    );
    if needs_ready && !cliprdr_client.is_ready() {
        warn!("Dropping a clipboard message sent before the channel is ready");
        return Ok(Vec::new());
    }

    let svc_messages = match event {
        ClipboardMessage::SendInitiateCopy(formats) => cliprdr_client.initiate_copy(&formats),
        ClipboardMessage::SendInitiateFileCopy(files) => cliprdr_client.initiate_file_copy(files),
        ClipboardMessage::SendFormatData(response) => cliprdr_client.submit_format_data(response),
        ClipboardMessage::SendInitiatePaste(format) => cliprdr_client.initiate_paste(format),
        ClipboardMessage::SendFileContentsRequest(request) => cliprdr_client.request_file_contents(request),
        ClipboardMessage::SendFileContentsResponse(response) => cliprdr_client.submit_file_contents(response),
        ClipboardMessage::Error(error) => {
            error!("Clipboard backend error: {error}");
            return Ok(Vec::new());
        }
    };

    let svc_messages = match svc_messages {
        Ok(messages) => messages,
        Err(error) => {
            warn!(%error, "Ignoring non-fatal CLIPRDR error to preserve RDP session");
            return Ok(Vec::new());
        }
    };

    match active_stage.process_svc_processor_messages(svc_messages) {
        Ok(frame) => Ok(vec![ActiveStageOutput::ResponseFrame(frame)]),
        Err(error) => {
            warn!(%error, "Ignoring non-fatal CLIPRDR encoding error to preserve RDP session");
            Ok(Vec::new())
        }
    }
}

#[cfg(feature = "__test")]
pub(crate) fn __test_build_connector(
    config: &Config,
    auto_reconnect_cookie: Option<&ServerAutoReconnect>,
) -> ConnectorResult<ironrdp_connector::ClientConnector> {
    let (output, _receiver) = crate::output_channel::output_channel(1);
    __test_build_connector_with_output(config, auto_reconnect_cookie, &output)
}

#[cfg(feature = "__test")]
pub(crate) fn __test_build_connector_with_output(
    config: &Config,
    auto_reconnect_cookie: Option<&ServerAutoReconnect>,
    output_sender: &crate::output_channel::OutputEventSender,
) -> ConnectorResult<ironrdp_connector::ClientConnector> {
    #[cfg(feature = "clipboard")]
    let cliprdr_factory: CliprdrFactoryRef<'static> = None;
    #[cfg(not(feature = "clipboard"))]
    let cliprdr_factory: CliprdrFactoryRef<'static> = core::marker::PhantomData;

    #[cfg(feature = "rdpdr")]
    let rdpdr_factory: RdpdrFactoryRef<'static> = None;
    #[cfg(not(feature = "rdpdr"))]
    let rdpdr_factory: RdpdrFactoryRef<'static> = core::marker::PhantomData;

    let (input_sender, _input_receiver) = RdpInputSender::channel(1);
    build_connector(
        config,
        SocketAddr::from(([192, 0, 2, 1], 3389)),
        (&input_sender, output_sender),
        cliprdr_factory,
        rdpdr_factory,
        RdpdrDevicePolicy::ALLOW_ALL,
        true,
        false,
        auto_reconnect_cookie,
    )
}

#[cfg(feature = "__test")]
pub(crate) fn __test_process_input(
    active_stage: &mut ActiveStage,
    image: &mut DecodedImage,
    events: &[FastPathInputEvent],
) -> SessionResult<(Option<DvcMessageBatch>, Vec<ActiveStageOutput>)> {
    let iteration = process_input(active_stage, image, events, InputTransport::Negotiated)?;
    Ok((iteration.dvc_batch, iteration.outputs))
}

#[cfg(test)]
mod tests {
    #[test]
    fn tls_upgrade_requires_an_empty_plaintext_buffer() {
        assert!(super::require_empty_plaintext_buffer(&[]).is_ok());
        let error = super::require_empty_plaintext_buffer(&[0]).unwrap_err();
        assert!(error.to_string().contains("unexpected plaintext at the RDP TLS boundary"));
    }

    #[cfg(feature = "rdpdr")]
    use core::any::TypeId;
    #[cfg(feature = "rdpdr")]
    use core::sync::atomic::AtomicUsize;

    #[cfg(feature = "rdpdr")]
    use ironrdp_core::encode_vec;
    use ironrdp_pdu::input::fast_path::KeyboardFlags;
    #[cfg(feature = "rdpdr")]
    use ironrdp_rdpdr::RdpdrBackend;
    #[cfg(feature = "rdpdr")]
    use ironrdp_rdpdr::pdu::RdpdrPdu;
    #[cfg(feature = "rdpdr")]
    use ironrdp_rdpdr::pdu::efs::{
        CapabilityMessage, CoreCapability, CoreCapabilityKind, DeviceControlRequest, DeviceType,
        ServerDeviceAnnounceResponse, ServerDriveIoRequest, VERSION_MINOR_12, VersionAndIdPdu, VersionAndIdPduKind,
    };
    #[cfg(feature = "rdpdr")]
    use ironrdp_rdpdr::pdu::esc::{ScardCall, ScardIoCtlCode};
    #[cfg(feature = "rdpdr")]
    use ironrdp_svc::{StaticChannelSet, SvcProcessor as _};

    use super::*;

    fn mouse_move(x: u16, y: u16) -> FastPathInputEvent {
        FastPathInputEvent::MouseEvent(MousePdu {
            flags: PointerFlags::MOVE,
            number_of_wheel_rotation_units: 0,
            x_position: x,
            y_position: y,
        })
    }

    #[test]
    fn input_batcher_delays_mouse_moves_until_the_minimum_interval() {
        let start = tokio::time::Instant::now();
        let mut batcher = FastPathInputBatcher::new(Some(Duration::from_millis(100)), start);

        assert!(batcher.queue([mouse_move(1, 1)], start).is_none());
        assert_eq!(batcher.deadline(), Some(start + Duration::from_millis(100)));
        assert!(
            batcher
                .queue([mouse_move(2, 2)], start + Duration::from_millis(99))
                .is_none()
        );

        let events = batcher
            .flush(start + Duration::from_millis(100))
            .expect("pending mouse movement");
        assert_eq!(events.as_slice(), [mouse_move(1, 1), mouse_move(2, 2)]);
        assert_eq!(batcher.deadline(), None);
    }

    #[test]
    fn input_batcher_keeps_every_relative_move_and_sends_relative_buttons_immediately() {
        let start = tokio::time::Instant::now();
        let mut batcher = FastPathInputBatcher::new(Some(Duration::from_millis(100)), start);
        let relative_move = |x_delta, y_delta| {
            FastPathInputEvent::MouseEventRel(MouseRelPdu {
                flags: PointerRelFlags::MOVE,
                x_delta,
                y_delta,
            })
        };
        let relative_press = FastPathInputEvent::MouseEventRel(MouseRelPdu {
            flags: PointerRelFlags::DOWN | PointerRelFlags::BUTTON1,
            x_delta: 0,
            y_delta: 0,
        });

        assert!(batcher.queue([relative_move(3, -2)], start).is_none());
        assert!(
            batcher
                .queue([relative_move(-1, 4)], start + Duration::from_millis(1))
                .is_none()
        );
        let events = batcher
            .queue([relative_press], start + Duration::from_millis(2))
            .expect("a relative button event forces the pending batch");
        assert_eq!(
            events.as_slice(),
            [relative_move(3, -2), relative_move(-1, 4), relative_press]
        );
    }

    #[test]
    fn input_batcher_sends_forced_and_full_batches_immediately() {
        let start = tokio::time::Instant::now();
        let mut batcher = FastPathInputBatcher::new(Some(Duration::from_millis(100)), start);
        assert!(batcher.queue([mouse_move(1, 1)], start).is_none());

        let events = batcher
            .queue(
                [FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x1e)],
                start + Duration::from_millis(1),
            )
            .expect("keyboard input forces the pending batch");
        assert_eq!(events.len(), 2);

        let events = batcher
            .queue(
                (0..INPUT_BATCH_EVENT_LIMIT).map(|position| {
                    let position = u16::try_from(position).expect("test event count fits in u16");
                    mouse_move(position, position)
                }),
                start + Duration::from_millis(2),
            )
            .expect("the native event-count threshold forces the batch");
        assert_eq!(events.len(), INPUT_BATCH_EVENT_LIMIT);

        assert!(
            batcher
                .queue([mouse_move(20, 20)], start + Duration::from_millis(3))
                .is_none()
        );
        let events = batcher.queue_forced([mouse_move(20, 20)], start + Duration::from_millis(4));
        assert_eq!(events.as_slice(), [mouse_move(20, 20), mouse_move(20, 20)]);
        assert_eq!(batcher.deadline(), None);
    }

    #[cfg(feature = "location")]
    #[test]
    fn nonblocking_location_poll_and_cancel_observe_queue_commit() {
        let (sender, mut receiver) = RdpInputSender::channel(1);
        let delivery = sender.try_send_location(45.5, -73.5, 100, Duration::from_secs(2)).unwrap();
        assert_eq!(delivery.try_result(), None);
        let RdpInputEvent::Location(request) = receiver.try_recv().unwrap() else {
            panic!("expected location request");
        };
        delivery.cancel();
        assert!(!request.try_commit());
        assert_eq!(delivery.try_result(), Some(Err(LocationDeliveryError::Timeout)));

        let delivery = sender.try_send_location(45.5, -73.5, 100, Duration::from_secs(2)).unwrap();
        let RdpInputEvent::Location(request) = receiver.try_recv().unwrap() else {
            panic!("expected location request");
        };
        request.complete(Ok(()));
        delivery.cancel();
        assert_eq!(delivery.try_result(), Some(Ok(Ok(()))));
    }

    #[cfg(feature = "location")]
    #[test]
    fn location_delivery_timeout_cancels_queued_request() {
        let (sender, mut receiver) = RdpInputSender::channel(1);
        let delivery = sender
            .try_send_location(45.5, -73.5, 100, Duration::ZERO)
            .expect("queue location request");

        assert_eq!(delivery.wait(), Err(LocationDeliveryError::Timeout));
        let RdpInputEvent::Location(request) = receiver.try_recv().expect("queued location request") else {
            panic!("expected location request");
        };
        assert!(request.is_cancelled_or_expired());
    }

    #[cfg(feature = "location")]
    #[test]
    fn committed_location_delivery_wins_timeout_race() {
        let (sender, mut receiver) = RdpInputSender::channel(1);
        let delivery = sender
            .try_send_location(45.5, -73.5, 100, Duration::from_secs(1))
            .expect("queue location request");
        let RdpInputEvent::Location(request) = receiver.try_recv().expect("queued location request") else {
            panic!("expected location request");
        };
        request.complete(Ok(()));

        assert_eq!(delivery.wait(), Ok(Ok(())));
    }

    #[cfg(feature = "rdpdr")]
    #[derive(Debug)]
    struct TestRdpdrBackend {
        instance: usize,
        deferred_messages: Vec<SvcMessage>,
        dynamic_drive_count: Arc<AtomicUsize>,
    }

    #[cfg(feature = "rdpdr")]
    impl TestRdpdrBackend {
        fn new(instance: usize) -> Self {
            Self {
                instance,
                deferred_messages: Vec::new(),
                dynamic_drive_count: Arc::new(AtomicUsize::new(0)),
            }
        }

        fn with_deferred_message() -> Self {
            Self {
                instance: 0,
                deferred_messages: vec![SvcMessage::from(RdpdrPdu::EmptyResponse)],
                dynamic_drive_count: Arc::new(AtomicUsize::new(0)),
            }
        }
    }

    #[cfg(feature = "rdpdr")]
    ironrdp_core::impl_as_any!(TestRdpdrBackend);

    #[cfg(feature = "rdpdr")]
    impl RdpdrBackend for TestRdpdrBackend {
        fn handle_server_device_announce_response(
            &mut self,
            _pdu: ServerDeviceAnnounceResponse,
        ) -> ironrdp_pdu::PduResult<()> {
            Ok(())
        }

        fn handle_scard_call(
            &mut self,
            _req: DeviceControlRequest<ScardIoCtlCode>,
            _call: ScardCall,
        ) -> ironrdp_pdu::PduResult<Vec<SvcMessage>> {
            Ok(Vec::new())
        }

        fn handle_drive_io_request(&mut self, _req: ServerDriveIoRequest) -> ironrdp_pdu::PduResult<Vec<SvcMessage>> {
            Ok(Vec::new())
        }

        fn poll_deferred_messages(&mut self) -> ironrdp_pdu::PduResult<Vec<SvcMessage>> {
            Ok(core::mem::take(&mut self.deferred_messages))
        }

        fn add_drive(&mut self, _device_id: u32) -> ironrdp_pdu::PduResult<()> {
            self.dynamic_drive_count.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        fn remove_drive(&mut self, _device_id: u32) -> ironrdp_pdu::PduResult<Vec<SvcMessage>> {
            self.dynamic_drive_count.fetch_sub(1, Ordering::SeqCst);
            Ok(Vec::new())
        }
    }

    #[cfg(feature = "rdpdr")]
    #[derive(Debug)]
    struct CountingRdpdrFactory {
        builds: AtomicUsize,
        initial_drives: Vec<RdpdrDrive>,
        drive_hotplug: bool,
        printers: Vec<RdpdrPrinter>,
        ports: Vec<RdpdrPort>,
    }

    #[cfg(feature = "rdpdr")]
    impl CountingRdpdrFactory {
        fn new(initial_drives: Vec<RdpdrDrive>) -> Self {
            Self {
                builds: AtomicUsize::new(0),
                initial_drives,
                drive_hotplug: false,
                printers: Vec::new(),
                ports: Vec::new(),
            }
        }

        fn with_port(mut self, port: RdpdrPort) -> Self {
            self.ports.push(port);
            self
        }

        fn with_drive_hotplug(mut self) -> Self {
            self.drive_hotplug = true;
            self
        }

        fn with_printer(mut self, printer: RdpdrPrinter) -> Self {
            self.printers.push(printer);
            self
        }
    }

    #[cfg(feature = "rdpdr")]
    impl RdpdrBackendFactory for CountingRdpdrFactory {
        fn build_rdpdr_backend(&self) -> RdpdrBackendFactoryResult<RdpdrBackendProduct> {
            let instance = self.builds.fetch_add(1, Ordering::SeqCst) + 1;
            Ok(
                RdpdrBackendProduct::new(Box::new(TestRdpdrBackend::new(instance)), self.initial_drives.clone())
                    .with_drive_hotplug(self.drive_hotplug)
                    .with_printers(self.printers.clone())
                    .with_ports(self.ports.clone()),
            )
        }
    }

    #[cfg(all(feature = "clipboard", feature = "rdpdr"))]
    fn no_cliprdr_factory() -> CliprdrFactoryRef<'static> {
        None
    }

    #[cfg(all(not(feature = "clipboard"), feature = "rdpdr"))]
    fn no_cliprdr_factory() -> CliprdrFactoryRef<'static> {
        core::marker::PhantomData
    }

    #[cfg(feature = "rdpdr")]
    fn test_config() -> Config {
        crate::config::ConfigBuilder::new()
            .with_destination(crate::config::Destination::from_parts("127.0.0.1", 3389))
            .with_username("user")
            .with_password("password")
            .with_client_build(1)
            .with_client_dir(r"C:\")
            .with_platform(ironrdp_pdu::rdp::capability_sets::MajorPlatformType::WINDOWS)
            .with_client_name("client")
            .with_rdpdr(true)
            .build()
            .expect("test configuration should build")
    }

    #[cfg(all(windows, feature = "smartcard-logon"))]
    fn synthetic_gateway_card(username: &str, der_marker: u8) -> WindowsSmartCardCredentials {
        WindowsSmartCardCredentials {
            username: username.to_owned(),
            pin: "synthetic-role-pin".to_owned(),
            certificate: vec![der_marker],
            private_key: None,
            reader_name: "synthetic-reader".to_owned(),
            card_name: None,
            container_name: Some("synthetic-container".to_owned()),
            csp_name: Some("Microsoft Smart Card Key Storage Provider".to_owned()),
        }
    }

    #[cfg(all(windows, feature = "smartcard-logon"))]
    #[test]
    fn independent_gateway_card_is_scoped_to_http_gateway_only() {
        use crate::config::GatewayConfig;
        const GATEWAY: &str = "gateway.example.org:8443";
        let mut config = test_config();
        config.channels.rdpdr.smartcard = true;
        config.transport = Transport::Gateway(GatewayConfig {
            endpoint: GATEWAY.to_owned(),
            username: "gateway-card@example.org".to_owned(),
            password: String::new(),
            prefer_direct: false,
        });
        let (output, _events) = crate::output_channel::output_channel(8);
        let client = RdpClient::new(config, output)
            .with_windows_smart_card(synthetic_gateway_card("target-card@example.org", 1), false)
            .unwrap()
            .with_windows_gateway_smart_card(
                GATEWAY,
                synthetic_gateway_card("gateway-card@example.org", 2),
            )
            .unwrap();
        let ironrdp_connector::Credentials::SmartCard {
            config: Some(target_card),
            ..
        } = &client.config.connector.credentials
        else {
            panic!("RDP target lost its own smart card");
        };
        assert_eq!(target_card.certificate, [1]);
        let Transport::Gateway(gateway) = &client.config.transport else {
            panic!("gateway transport changed");
        };
        let target = gateway_connect_target(&client.config, gateway);
        assert_eq!(target.gw_endpoint, GATEWAY);
        assert!(target.gw_pass.is_empty());
        let gateway_card = target.smart_card.as_ref().unwrap();
        assert_eq!(gateway_card.username, "gateway-card@example.org");
        assert_eq!(gateway_card.certificate, [2]);
        assert!(!format!("{target:?}").contains("synthetic-role-pin"));
    }

    #[cfg(all(windows, feature = "smartcard-logon"))]
    #[test]
    fn independent_gateway_card_rejects_endpoint_mismatch_password_and_rpch() {
        use crate::config::GatewayConfig;
        const GATEWAY: &str = "gateway.example.org:8443";
        let base_gateway = GatewayConfig {
            endpoint: GATEWAY.to_owned(),
            username: String::new(),
            password: String::new(),
            prefer_direct: false,
        };
        for (transport, endpoint) in [
            (Transport::Direct, GATEWAY),
            (Transport::GatewayRpch(base_gateway.clone()), GATEWAY),
            (Transport::Gateway(base_gateway.clone()), "other.example.org:8443"),
            (
                Transport::Gateway(GatewayConfig {
                    password: "synthetic-password".to_owned(),
                    ..base_gateway.clone()
                }),
                GATEWAY,
            ),
            (
                Transport::Gateway(GatewayConfig {
                    username: "another-account@example.org".to_owned(),
                    ..base_gateway.clone()
                }),
                GATEWAY,
            ),
        ] {
            let mut config = test_config();
            config.transport = transport;
            let (output, _events) = crate::output_channel::output_channel(8);
            assert!(
                RdpClient::new(config, output)
                    .with_windows_gateway_smart_card(
                        endpoint,
                        synthetic_gateway_card("gateway-card@example.org", 2),
                    )
                    .is_err()
            );
        }
    }

    fn resize_request(width: u16, height: u16) -> ResizeRequest {
        ResizeRequest {
            width,
            height,
            scale_factor: 100,
            physical_size: None,
            layout: None,
        }
    }

    #[cfg(feature = "udp")]
    #[test]
    fn reliable_udp_advertises_only_the_supported_soft_sync_transport() {
        assert!(reliable_udp_multitransport_flags(false).is_none());
        assert_eq!(
            reliable_udp_multitransport_flags(true),
            Some(
                ironrdp_pdu::gcc::MultiTransportFlags::TRANSPORT_TYPE_UDP_FECR
                    | ironrdp_pdu::gcc::MultiTransportFlags::SOFT_SYNC_TCP_TO_UDP
            )
        );
    }

    // oracle: regression #2202 (RPCH printer restrictions must not disable other device classes).
    #[cfg(all(feature = "gateway", feature = "rdpdr"))]
    #[test]
    fn rpch_gateway_printer_restriction_preserves_other_device_classes() {
        let policy = GatewayRedirectionPolicy::from_rpch_flags(ironrdp_mstsgu::GwRpchRedirectionFlags {
            printer_disabled: true,
            ..Default::default()
        });

        assert!(policy.disables_printer());
        assert!(!policy.disables_drive());
        assert!(!policy.disables_port());
        assert!(!policy.disables_all());
        #[cfg(feature = "clipboard")]
        assert!(!policy.disables_clipboard());
    }

    // oracle: regression #2202 (RPCH port restrictions must not disable other device classes).
    #[cfg(all(feature = "gateway", feature = "rdpdr"))]
    #[test]
    fn rpch_gateway_port_restriction_preserves_other_device_classes() {
        let policy = GatewayRedirectionPolicy::from_rpch_flags(ironrdp_mstsgu::GwRpchRedirectionFlags {
            port_disabled: true,
            ..Default::default()
        });

        assert!(policy.disables_port());
        assert!(!policy.disables_drive());
        assert!(!policy.disables_printer());
        assert!(!policy.disables_all());
        #[cfg(feature = "clipboard")]
        assert!(!policy.disables_clipboard());
    }

    #[cfg(all(feature = "gateway", feature = "clipboard", feature = "rdpdr"))]
    #[test]
    fn gateway_redirection_policy_interprets_flags() {
        let no_policy = GatewayRedirectionPolicy::from_flags(None);
        assert!(!no_policy.disables_clipboard());
        assert!(!no_policy.disables_drive());

        let enable_all = GatewayRedirectionPolicy::from_flags(Some(0x8000_0000));
        assert!(!enable_all.disables_clipboard());
        assert!(!enable_all.disables_drive());

        let disable_clipboard = GatewayRedirectionPolicy::from_flags(Some(HTTP_TUNNEL_REDIR_DISABLE_CLIPBOARD));
        assert!(disable_clipboard.disables_clipboard());
        assert!(!disable_clipboard.disables_drive());

        let disable_drive = GatewayRedirectionPolicy::from_flags(Some(HTTP_TUNNEL_REDIR_DISABLE_DRIVE));
        assert!(!disable_drive.disables_clipboard());
        assert!(disable_drive.disables_drive());
        assert!(!disable_drive.disables_printer());

        let disable_printer = GatewayRedirectionPolicy::from_flags(Some(HTTP_TUNNEL_REDIR_DISABLE_PRINTER));
        assert!(!disable_printer.disables_clipboard());
        assert!(!disable_printer.disables_drive());
        assert!(disable_printer.disables_printer());
        assert!(!disable_printer.disables_port());

        let disable_port = GatewayRedirectionPolicy::from_flags(Some(HTTP_TUNNEL_REDIR_DISABLE_PORT));
        assert!(disable_port.disables_port());
        assert!(!disable_port.disables_drive());
        assert!(!disable_port.disables_printer());

        let disable_all = GatewayRedirectionPolicy::from_flags(Some(
            HTTP_TUNNEL_REDIR_DISABLE_ALL | HTTP_TUNNEL_REDIR_DISABLE_CLIPBOARD,
        ));
        assert!(disable_all.disables_clipboard());
        assert!(disable_all.disables_drive());
        assert!(disable_all.disables_printer());
        assert!(disable_all.disables_port());
        assert!(disable_all.disables_all());
    }

    // oracle: spec MS-TSGU §2.2.5.3.7 (HTTP_TUNNEL_REDIR_DISABLE_PNP, HTTP_TUNNEL_REDIR_DISABLE_ALL)
    #[cfg(all(feature = "gateway", any(feature = "usb", feature = "pnp")))]
    #[test]
    fn gateway_redirection_policy_governs_pnp_and_usb() {
        assert!(!GatewayRedirectionPolicy::from_flags(None).disables_pnp());
        assert!(!GatewayRedirectionPolicy::from_flags(Some(0x8000_0000)).disables_pnp());
        assert!(GatewayRedirectionPolicy::from_flags(Some(HTTP_TUNNEL_REDIR_DISABLE_PNP)).disables_pnp());
        assert!(GatewayRedirectionPolicy::from_flags(Some(HTTP_TUNNEL_REDIR_DISABLE_ALL)).disables_pnp());
    }

    // oracle: spec MS-TSGU §2.2.9.2.1.5 (pnpRedirectionDisabled, disableAllRedirection)
    #[cfg(all(feature = "gateway", any(feature = "usb", feature = "pnp")))]
    #[test]
    fn rpch_gateway_policy_governs_pnp_and_usb() {
        let rpch = |flags| GatewayRedirectionPolicy::from_rpch_flags(flags);
        assert!(!rpch(ironrdp_mstsgu::GwRpchRedirectionFlags::default()).disables_pnp());
        assert!(
            rpch(ironrdp_mstsgu::GwRpchRedirectionFlags {
                pnp_disabled: true,
                ..Default::default()
            })
            .disables_pnp()
        );
        assert!(
            rpch(ironrdp_mstsgu::GwRpchRedirectionFlags {
                disable_all: true,
                ..Default::default()
            })
            .disables_pnp()
        );
        assert!(
            !rpch(ironrdp_mstsgu::GwRpchRedirectionFlags {
                printer_disabled: true,
                ..Default::default()
            })
            .disables_pnp()
        );
    }

    #[test]
    fn resize_queue_coalesces_later_requests_until_reactivation() {
        let first = resize_request(1024, 768);
        let latest = resize_request(1600, 900);
        let mut queue = ResizeQueue::default();
        queue.mark_in_flight(first);
        let deadline = queue.deadline().expect("in-flight resize must have a deadline");
        queue.defer(latest.clone());

        assert_eq!(
            queue.timed_out_request(deadline),
            Some((latest.clone(), DisplayResizeFallbackReason::ReactivationTimedOut))
        );
        queue.completed();
        assert!(queue.in_flight.is_none());
        assert_eq!(
            queue.pending.as_ref().map(|pending| pending.request.clone()),
            Some(latest)
        );
    }

    #[test]
    fn monitor_layout_requests_fall_back_to_the_matching_gcc_monitors() {
        let layout = DisplayControlMonitorLayout::new(&[
            MonitorLayoutEntry::new_primary(1920, 1080).unwrap(),
            MonitorLayoutEntry::new_secondary(1080, 1920)
                .unwrap()
                .with_position(1920, -420)
                .unwrap(),
        ])
        .unwrap();
        let request = ResizeRequest::from_layout(layout);
        assert_eq!((request.width, request.height), (3000, 1920));

        let RdpControlFlow::ReconnectWithNewSize {
            width,
            height,
            monitor_layout,
            ..
        } = request.reconnect_with_new_size(DisplayResizeFallbackReason::DisplayControlUnavailable)
        else {
            panic!("expected a reconnection");
        };
        assert_eq!((width, height), (3000, 1920));
        let monitors = monitor_layout.expect("a layout request carries monitors").monitors;
        assert_eq!(monitors.len(), 2);
        assert_eq!(
            (monitors[0].left, monitors[0].top, monitors[0].right, monitors[0].bottom),
            (0, 0, 1919, 1079)
        );
        assert!(monitors[0].flags.contains(MonitorFlags::PRIMARY));
        assert_eq!(
            (monitors[1].left, monitors[1].top, monitors[1].right, monitors[1].bottom),
            (1920, -420, 2999, 1499)
        );
        assert!(monitors[1].flags.is_empty());

        // A plain resize clears any topology a previous layout fallback configured.
        let RdpControlFlow::ReconnectWithNewSize { monitor_layout, .. } =
            resize_request(1024, 768).reconnect_with_new_size(DisplayResizeFallbackReason::DisplayControlUnavailable)
        else {
            panic!("expected a reconnection");
        };
        assert!(monitor_layout.is_none());
    }

    #[test]
    fn monitor_layout_fallback_respects_the_virtual_desktop_limit() {
        let monitors = (0..5)
            .map(|index| {
                let entry = if index == 0 {
                    MonitorLayoutEntry::new_primary(8192, 200).unwrap()
                } else {
                    MonitorLayoutEntry::new_secondary(8192, 200).unwrap()
                };
                entry.with_position(index * 8192, 0).unwrap()
            })
            .collect::<Vec<_>>();
        let request = ResizeRequest::from_layout(DisplayControlMonitorLayout::new(&monitors).unwrap());

        let RdpControlFlow::ReconnectWithNewSize {
            width,
            height,
            monitor_layout,
            ..
        } = request.reconnect_with_new_size(DisplayResizeFallbackReason::DisplayControlUnavailable)
        else {
            panic!("expected a reconnection");
        };
        assert!(monitor_layout.is_none());
        assert_eq!((width, height), (8192, 200));
    }

    #[test]
    fn monitor_layout_fallback_fits_the_gcc_monitor_limit() {
        let monitors = (0..17)
            .map(|index| {
                let entry = if index == 0 {
                    MonitorLayoutEntry::new_primary(200, 200).unwrap()
                } else {
                    MonitorLayoutEntry::new_secondary(200, 200).unwrap()
                };
                entry.with_position(index * 200, 0).unwrap()
            })
            .collect::<Vec<_>>();
        let request = ResizeRequest::from_layout(DisplayControlMonitorLayout::new(&monitors).unwrap());

        let RdpControlFlow::ReconnectWithNewSize {
            width,
            height,
            monitor_layout,
            ..
        } = request.reconnect_with_new_size(DisplayResizeFallbackReason::DisplayControlUnavailable)
        else {
            panic!("expected a reconnection");
        };
        let monitors = monitor_layout.expect("the reduced layout is still valid").monitors;
        assert_eq!(monitors.len(), MONITOR_COUNT_MAX);
        assert!(monitors[0].flags.contains(MonitorFlags::PRIMARY));
        assert_eq!((width, height), (3200, 200));
    }

    #[test]
    fn resize_queue_times_out_while_waiting_for_display_control_capabilities() {
        let request = resize_request(1280, 720);
        let mut queue = ResizeQueue::default();
        queue.defer(request.clone());
        let deadline = queue.deadline().expect("pending resize must have a deadline");

        assert_eq!(queue.timed_out_request(deadline - Duration::from_millis(1)), None);
        assert_eq!(
            queue.timed_out_request(deadline),
            Some((request, DisplayResizeFallbackReason::CapabilitiesTimedOut))
        );
    }

    #[test]
    fn auto_reconnect_policy_allows_without_cookie_and_respects_its_limit() {
        let policy = AutoReconnectPolicy::new(2);

        assert_eq!(policy.next_attempt(0, false), Some(1));
        assert_eq!(policy.next_attempt(0, true), Some(1));
        assert_eq!(policy.next_attempt(1, true), Some(2));
        assert_eq!(policy.next_attempt(2, true), None);
    }

    #[test]
    fn zero_auto_reconnect_limit_disables_retries() {
        assert_eq!(AutoReconnectPolicy::new(0).next_attempt(0, true), None);
    }

    #[test]
    fn protocol_decode_errors_do_not_trigger_auto_reconnect() {
        let decode_error = ironrdp_pdu::find_size(&[0x01]).expect_err("invalid fast-path action must fail");
        let protocol_error = io::Error::other(decode_error);

        assert!(!is_transport_read_error(&protocol_error));
        assert!(is_transport_read_error(&io::Error::from(
            io::ErrorKind::ConnectionReset
        )));

        let transport_error = ironrdp_session::custom_err!(
            "read activation",
            ironrdp_connector::custom_err!("read frame", io::Error::from(io::ErrorKind::ConnectionReset))
        );
        assert!(is_transport_session_error(&transport_error));

        let protocol_error = ironrdp_session::custom_err!(
            "read activation",
            ironrdp_connector::custom_err!("read frame", protocol_error)
        );
        assert!(!is_transport_session_error(&protocol_error));
    }

    #[test]
    fn input_sender_bounds_events_but_close_bypasses_the_queue() {
        let (sender, mut receiver, _, mut close_receiver, _) = RdpInputSender::channel_with_close_signal(1);
        sender
            .try_send(RdpInputEvent::Resize {
                width: 1024,
                height: 768,
                scale_factor: 100,
                physical_size: None,
            })
            .expect("the first event fits");
        assert!(
            sender
                .try_send(RdpInputEvent::Resize {
                    width: 1280,
                    height: 720,
                    scale_factor: 100,
                    physical_size: None,
                })
                .is_err()
        );

        sender.request_close();
        assert!(close_receiver.has_changed().expect("close sender is alive"));
        assert!(*close_receiver.borrow_and_update());
        assert!(matches!(receiver.try_recv(), Ok(RdpInputEvent::Resize { .. })));
    }

    #[test]
    fn graceful_close_bypasses_the_input_queue_without_cancelling_the_session() {
        let (sender, mut receiver, _, close_receiver, mut graceful_close_receiver) =
            RdpInputSender::channel_with_close_signal(1);
        sender
            .try_send(RdpInputEvent::Resize {
                width: 1024,
                height: 768,
                scale_factor: 100,
                physical_size: None,
            })
            .expect("the first event fits");

        sender.request_graceful_close();

        assert!(!close_receiver.has_changed().expect("close sender is alive"));
        assert!(
            graceful_close_receiver
                .has_changed()
                .expect("graceful close sender is alive")
        );
        assert!(*graceful_close_receiver.borrow_and_update());
        assert!(matches!(receiver.try_recv(), Ok(RdpInputEvent::Resize { .. })));
    }

    #[test]
    fn session_status_counts_only_user_input() {
        let keyboard = RdpInputEvent::FastPath(
            [FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x1e)]
                .into_iter()
                .collect(),
        );
        assert!(keyboard.is_user_input());
        assert!(RdpInputEvent::DismissHoveringTouchContact { contact_id: 1 }.is_user_input());
        // oracle: mutant CommitText left out of is_user_input
        #[cfg(feature = "text-input")]
        assert!(RdpInputEvent::CommitText("a".to_owned()).is_user_input());
        assert!(!RdpInputEvent::Close.is_user_input());
        assert!(
            !RdpInputEvent::Resize {
                width: 1024,
                height: 768,
                scale_factor: 100,
                physical_size: None,
            }
            .is_user_input()
        );

        let (sender, _receiver) = RdpInputSender::channel(1);
        assert_eq!(sender.last_user_input_sent(), None);
        assert!(!sender.auto_reconnect_cookie_available());

        let before = Instant::now();
        sender.session_status.record_user_input_sent();
        sender.session_status.set_auto_reconnect_cookie_available(true);
        let clone = sender.clone();
        assert!(clone.last_user_input_sent().is_some_and(|sent| sent >= before));
        assert!(clone.auto_reconnect_cookie_available());
        sender.session_status.set_auto_reconnect_cookie_available(false);
        assert!(!clone.auto_reconnect_cookie_available());
    }

    #[test]
    fn tcp_connect_attempt_timeout_connects_to_a_listening_address() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime");
        runtime.block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind a loopback listener");
            let address = listener.local_addr().expect("listener address").to_string();

            connect_tcp(&address, Some(Duration::from_secs(5)))
                .await
                .expect("connect with an attempt timeout");
            connect_tcp(&address, None)
                .await
                .expect("connect without an attempt timeout");

            drop(listener);
            assert!(connect_tcp(&address, Some(Duration::from_secs(5))).await.is_err());
        });
    }

    #[cfg(feature = "rdpdr")]
    #[test]
    fn disabled_rdpdr_does_not_build_a_backend() {
        let factory = CountingRdpdrFactory::new(vec![RdpdrDrive::new(42, "fixtures".to_owned())]);
        let config = crate::config::RdpdrConfig {
            enabled: false,
            #[cfg(feature = "smartcard")]
            smartcard: false,
            drives: Default::default(),
            ports: true,
            printers: true,
        };

        assert!(
            build_rdpdr_channel(Some(&factory), &config, RdpdrDevicePolicy::ALLOW_ALL)
                .expect("disabled RDPDR should not fail")
                .is_none()
        );
        assert_eq!(factory.builds.load(Ordering::SeqCst), 0);
    }

    #[cfg(feature = "rdpdr")]
    #[test]
    fn empty_rdpdr_product_omits_the_channel() {
        let factory = CountingRdpdrFactory::new(Vec::new());
        // Default RdpdrConfig enables smartcard when the feature is on; disable it so
        // this case still covers an empty drive product with no smartcard device.
        let config = crate::config::RdpdrConfig {
            enabled: true,
            #[cfg(feature = "smartcard")]
            smartcard: false,
            drives: Default::default(),
            ports: true,
            printers: true,
        };

        assert!(
            build_rdpdr_channel(Some(&factory), &config, RdpdrDevicePolicy::ALLOW_ALL)
                .expect("empty RDPDR product should not fail")
                .is_none()
        );
        assert_eq!(factory.builds.load(Ordering::SeqCst), 1);
    }

    #[cfg(feature = "rdpdr")]
    #[test]
    fn printer_only_rdpdr_product_attaches_the_channel() {
        let factory = CountingRdpdrFactory::new(Vec::new()).with_printer(
            RdpdrPrinter::new(42, "Office Printer".to_owned(), "Office Driver".to_owned()).with_network(false),
        );
        let config = crate::config::RdpdrConfig {
            enabled: true,
            #[cfg(feature = "smartcard")]
            smartcard: false,
            drives: Default::default(),
            ports: true,
            printers: true,
        };

        let mut rdpdr = build_rdpdr_channel(Some(&factory), &config, RdpdrDevicePolicy::ALLOW_ALL)
            .expect("printer-only RDPDR product should build")
            .expect("printer metadata keeps the RDPDR channel attached");
        let client_id = 0x1234_5678;
        rdpdr
            .process(
                &encode_vec(&RdpdrPdu::VersionAndIdPdu(VersionAndIdPdu {
                    version_major: 1,
                    version_minor: VERSION_MINOR_12,
                    client_id,
                    kind: VersionAndIdPduKind::ServerAnnounceRequest,
                }))
                .expect("encode server announce"),
            )
            .expect("process server announce");
        rdpdr
            .process(
                &encode_vec(&RdpdrPdu::CoreCapability(CoreCapability {
                    capabilities: vec![CapabilityMessage::new_general(0), CapabilityMessage::new_printer()],
                    kind: CoreCapabilityKind::ServerCoreCapabilityRequest,
                }))
                .expect("encode server capability"),
            )
            .expect("process server capability");
        assert!(
            rdpdr
                .process(
                    &encode_vec(&RdpdrPdu::VersionAndIdPdu(VersionAndIdPdu {
                        version_major: 1,
                        version_minor: VERSION_MINOR_12,
                        client_id,
                        kind: VersionAndIdPduKind::ServerClientIdConfirm,
                    }))
                    .expect("encode client ID confirm"),
                )
                .expect("process client ID confirm")
                .is_empty()
        );

        let announcements = rdpdr
            .process(&encode_vec(&RdpdrPdu::UserLoggedon).expect("encode user logged on"))
            .expect("process user logged on");
        assert_eq!(announcements.len(), 1);
        let wire = announcements[0]
            .encode_unframed_pdu()
            .expect("encode printer announcement");
        assert_eq!(
            u32::from_le_bytes(wire[8..12].try_into().unwrap()),
            u32::from(DeviceType::Print)
        );
        assert_eq!(u32::from_le_bytes(wire[12..16].try_into().unwrap()), 42);
        assert_eq!(
            u32::from_le_bytes(wire[28..32].try_into().unwrap()),
            ironrdp_rdpdr::pdu::efs::RDPDR_PRINTER_ANNOUNCE_FLAG_DEFAULTPRINTER
        );
    }

    #[cfg(feature = "rdpdr")]
    fn announce_rdpdr_printers(rdpdr: &mut ironrdp_rdpdr::Rdpdr) -> Vec<u8> {
        let client_id = 0x1234_5678;
        for pdu in [
            RdpdrPdu::VersionAndIdPdu(VersionAndIdPdu {
                version_major: 1,
                version_minor: VERSION_MINOR_12,
                client_id,
                kind: VersionAndIdPduKind::ServerAnnounceRequest,
            }),
            RdpdrPdu::CoreCapability(CoreCapability {
                capabilities: vec![CapabilityMessage::new_general(0), CapabilityMessage::new_printer()],
                kind: CoreCapabilityKind::ServerCoreCapabilityRequest,
            }),
            RdpdrPdu::VersionAndIdPdu(VersionAndIdPdu {
                version_major: 1,
                version_minor: VERSION_MINOR_12,
                client_id,
                kind: VersionAndIdPduKind::ServerClientIdConfirm,
            }),
        ] {
            rdpdr
                .process(&encode_vec(&pdu).expect("encode server PDU"))
                .expect("process server PDU");
        }
        let announcements = rdpdr
            .process(&encode_vec(&RdpdrPdu::UserLoggedon).expect("encode user logged on"))
            .expect("process user logged on");
        assert_eq!(announcements.len(), 1);
        announcements[0]
            .encode_unframed_pdu()
            .expect("encode printer announcement")
    }

    /// Returns `(device ID, flags)` for each printer in a device-list announcement.
    #[cfg(feature = "rdpdr")]
    fn announced_printer_flags(wire: &[u8]) -> Vec<(u32, u32)> {
        let read_u32 = |offset: usize| u32::from_le_bytes(wire[offset..offset + 4].try_into().unwrap());
        let count = read_u32(4);
        let mut offset = 8;
        let mut printers = Vec::new();
        for _ in 0..count {
            let device_data_length = usize::try_from(read_u32(offset + 16)).unwrap();
            printers.push((read_u32(offset + 4), read_u32(offset + 20)));
            offset += 20 + device_data_length;
        }
        printers
    }

    #[cfg(feature = "rdpdr")]
    #[test]
    fn rdpdr_announces_several_printers_with_a_single_default() {
        let factory = CountingRdpdrFactory::new(Vec::new())
            .with_printer(RdpdrPrinter::new(41, "First".to_owned(), "Driver".to_owned()).with_network(false))
            .with_printer(
                RdpdrPrinter::new(42, "Second".to_owned(), "Driver".to_owned())
                    .with_network(false)
                    .with_default(true),
            )
            .with_printer(
                RdpdrPrinter::new(43, "Third".to_owned(), "Driver".to_owned())
                    .with_network(false)
                    .with_default(true),
            );
        let config = crate::config::RdpdrConfig {
            enabled: true,
            #[cfg(feature = "smartcard")]
            smartcard: false,
            ports: true,
            printers: true,
            drives: Default::default(),
        };

        let mut rdpdr = build_rdpdr_channel(Some(&factory), &config, RdpdrDevicePolicy::ALLOW_ALL)
            .expect("printer product should build")
            .expect("printers keep the RDPDR channel attached");
        let wire = announce_rdpdr_printers(&mut rdpdr);

        assert_eq!(
            announced_printer_flags(&wire),
            vec![
                (41, 0),
                (42, ironrdp_rdpdr::pdu::efs::RDPDR_PRINTER_ANNOUNCE_FLAG_DEFAULTPRINTER),
                (43, 0),
            ]
        );
    }

    #[cfg(feature = "rdpdr")]
    #[test]
    fn rdpdr_does_not_promote_a_default_among_several_printers() {
        let factory = CountingRdpdrFactory::new(Vec::new())
            .with_printer(RdpdrPrinter::new(41, "First".to_owned(), "Driver".to_owned()).with_network(false))
            .with_printer(RdpdrPrinter::new(42, "Second".to_owned(), "Driver".to_owned()).with_network(false));
        let config = crate::config::RdpdrConfig {
            enabled: true,
            #[cfg(feature = "smartcard")]
            smartcard: false,
            ports: true,
            printers: true,
            drives: Default::default(),
        };

        let mut rdpdr = build_rdpdr_channel(Some(&factory), &config, RdpdrDevicePolicy::ALLOW_ALL)
            .expect("printer product should build")
            .expect("printers keep the RDPDR channel attached");

        assert_eq!(
            announced_printer_flags(&announce_rdpdr_printers(&mut rdpdr)),
            vec![(41, 0), (42, 0)]
        );
    }

    #[cfg(feature = "rdpdr")]
    #[test]
    fn rdpdr_config_without_printers_omits_printer_only_channel() {
        let factory = CountingRdpdrFactory::new(Vec::new()).with_printer(RdpdrPrinter::new(
            42,
            "Office Printer".to_owned(),
            "Office Driver".to_owned(),
        ));
        let config = crate::config::RdpdrConfig {
            enabled: true,
            #[cfg(feature = "smartcard")]
            smartcard: false,
            ports: true,
            printers: false,
            drives: Default::default(),
        };

        assert!(
            build_rdpdr_channel(Some(&factory), &config, RdpdrDevicePolicy::ALLOW_ALL)
                .expect("printer-disabled RDPDR should not fail")
                .is_none()
        );
    }

    #[cfg(feature = "rdpdr")]
    #[test]
    fn rdpdr_rejects_duplicate_printer_and_drive_device_ids() {
        let factory = CountingRdpdrFactory::new(vec![RdpdrDrive::new(42, "drive".to_owned())]).with_printer(
            RdpdrPrinter::new(42, "Office Printer".to_owned(), "Office Driver".to_owned()),
        );
        let config = crate::config::RdpdrConfig {
            enabled: true,
            #[cfg(feature = "smartcard")]
            smartcard: false,
            drives: Default::default(),
            ports: true,
            printers: true,
        };

        assert!(build_rdpdr_channel(Some(&factory), &config, RdpdrDevicePolicy::ALLOW_ALL).is_err());
    }

    #[cfg(feature = "rdpdr")]
    #[test]
    fn hotplug_only_rdpdr_product_negotiates_drive_capability() {
        let factory = CountingRdpdrFactory::new(Vec::new()).with_drive_hotplug();
        let config = crate::config::RdpdrConfig {
            enabled: true,
            #[cfg(feature = "smartcard")]
            smartcard: false,
            drives: Default::default(),
            ports: true,
            printers: true,
        };

        let mut rdpdr = build_rdpdr_channel(Some(&factory), &config, RdpdrDevicePolicy::ALLOW_ALL)
            .expect("hotplug-only RDPDR product should not fail")
            .expect("hotplug-only product should build a channel");
        let server_capability = RdpdrPdu::CoreCapability(CoreCapability {
            capabilities: vec![CapabilityMessage::new_general(0), CapabilityMessage::new_drive()],
            kind: CoreCapabilityKind::ServerCoreCapabilityRequest,
        });
        rdpdr
            .process(&encode_vec(&server_capability).expect("encode server capability"))
            .expect("process server capability");
        assert!(
            rdpdr
                .add_dynamic_drive(42, "E:".to_owned())
                .expect("hotplug capability was configured before negotiation")
                .is_empty()
        );
        assert_eq!(factory.builds.load(Ordering::SeqCst), 1);
    }

    #[cfg(feature = "rdpdr")]
    const DRIVES_RESTRICTED: RdpdrDevicePolicy = RdpdrDevicePolicy {
        allowed: true,
        drives: false,
        printers: true,
        ports: true,
    };

    #[cfg(feature = "rdpdr")]
    #[test]
    fn port_products_are_gated_by_config_gateway_policy_and_device_ids() {
        let com3 = || RdpdrPort::new(7, RdpdrPortKind::Serial, "COM3".to_owned()).expect("valid port name");
        let config = |ports| crate::config::RdpdrConfig {
            enabled: true,
            #[cfg(feature = "smartcard")]
            smartcard: false,
            drives: Default::default(),
            ports,
            printers: true,
        };

        let factory = CountingRdpdrFactory::new(Vec::new()).with_port(com3());
        assert!(
            build_rdpdr_channel(Some(&factory), &config(true), RdpdrDevicePolicy::ALLOW_ALL)
                .expect("port-only RDPDR should build")
                .is_some()
        );
        assert!(
            build_rdpdr_channel(Some(&factory), &config(false), RdpdrDevicePolicy::ALLOW_ALL)
                .expect("disabled ports should not fail")
                .is_none()
        );
        let ports_restricted = RdpdrDevicePolicy {
            allowed: true,
            drives: true,
            printers: true,
            ports: false,
        };
        assert!(
            build_rdpdr_channel(Some(&factory), &config(true), ports_restricted)
                .expect("port-restricted RDPDR should not fail")
                .is_none()
        );

        let colliding = CountingRdpdrFactory::new(vec![RdpdrDrive::new(7, "fixtures".to_owned())]).with_port(com3());
        assert!(build_rdpdr_channel(Some(&colliding), &config(true), RdpdrDevicePolicy::ALLOW_ALL).is_err());
    }

    #[cfg(feature = "rdpdr")]
    #[test]
    fn printer_restricted_rdpdr_without_other_devices_omits_the_channel() {
        let factory = CountingRdpdrFactory::new(Vec::new()).with_printer(RdpdrPrinter::new(
            42,
            "Office Printer".to_owned(),
            "Office Driver".to_owned(),
        ));
        let config = crate::config::RdpdrConfig {
            enabled: true,
            #[cfg(feature = "smartcard")]
            smartcard: false,
            drives: Default::default(),
            ports: true,
            printers: true,
        };
        let policy = RdpdrDevicePolicy {
            allowed: true,
            drives: true,
            printers: false,
            ports: true,
        };

        assert!(
            build_rdpdr_channel(Some(&factory), &config, policy)
                .expect("printer-restricted RDPDR should not fail")
                .is_none()
        );
        assert_eq!(factory.builds.load(Ordering::SeqCst), 1);
    }

    #[cfg(feature = "rdpdr")]
    #[test]
    fn drive_restricted_rdpdr_without_smartcard_omits_the_channel() {
        let factory = CountingRdpdrFactory::new(vec![RdpdrDrive::new(42, "fixtures".to_owned())]);
        let config = crate::config::RdpdrConfig {
            enabled: true,
            #[cfg(feature = "smartcard")]
            smartcard: false,
            drives: Default::default(),
            ports: true,
            printers: true,
        };

        assert!(
            build_rdpdr_channel(Some(&factory), &config, DRIVES_RESTRICTED)
                .expect("drive-restricted RDPDR should not fail")
                .is_none()
        );
        assert_eq!(factory.builds.load(Ordering::SeqCst), 1);
    }

    #[cfg(all(feature = "rdpdr", feature = "smartcard"))]
    #[test]
    fn drive_restricted_rdpdr_preserves_smartcard_redirection() {
        let factory = CountingRdpdrFactory::new(vec![RdpdrDrive::new(42, "fixtures".to_owned())]);
        let config = crate::config::RdpdrConfig {
            enabled: true,
            smartcard: true,
            drives: Default::default(),
            ports: true,
            printers: true,
        };

        let mut rdpdr = build_rdpdr_channel(Some(&factory), &config, DRIVES_RESTRICTED)
            .expect("drive-restricted RDPDR should not fail")
            .expect("smartcard-only product should build a channel");

        assert_eq!(factory.builds.load(Ordering::SeqCst), 1);
        assert!(
            rdpdr
                .downcast_backend::<TestRdpdrBackend>()
                .expect("test backend should be retained")
                .instance
                >= 1
        );

        let client_id = 0x1234_5678;
        let server_announce = RdpdrPdu::VersionAndIdPdu(VersionAndIdPdu {
            version_major: 1,
            version_minor: VERSION_MINOR_12,
            client_id,
            kind: VersionAndIdPduKind::ServerAnnounceRequest,
        });
        assert_eq!(
            rdpdr
                .process(&encode_vec(&server_announce).expect("encode server announce"))
                .expect("process server announce")
                .len(),
            2
        );

        let client_confirm = RdpdrPdu::VersionAndIdPdu(VersionAndIdPdu {
            version_major: 1,
            version_minor: VERSION_MINOR_12,
            client_id,
            kind: VersionAndIdPduKind::ServerClientIdConfirm,
        });
        let announcements = rdpdr
            .process(&encode_vec(&client_confirm).expect("encode client ID confirm"))
            .expect("process client ID confirm");
        assert_eq!(announcements.len(), 1);
        let wire = announcements[0]
            .encode_unframed_pdu()
            .expect("encode device announcement");
        assert_eq!(
            u16::from_le_bytes(wire[2..4].try_into().expect("device announcement packet ID")),
            u16::from(ironrdp_rdpdr::pdu::PacketId::CoreDevicelistAnnounce)
        );
        assert_eq!(u32::from_le_bytes(wire[4..8].try_into().expect("device count")), 1);
        assert_eq!(
            u32::from_le_bytes(wire[8..12].try_into().expect("device type")),
            u32::from(DeviceType::Smartcard)
        );
        assert_eq!(u32::from_le_bytes(wire[12..16].try_into().expect("device ID")), 0);

        let server_capability = RdpdrPdu::CoreCapability(CoreCapability {
            capabilities: vec![
                CapabilityMessage::new_general(0),
                CapabilityMessage::new_drive(),
                CapabilityMessage::new_smartcard(),
            ],
            kind: CoreCapabilityKind::ServerCoreCapabilityRequest,
        });
        let capability_response = rdpdr
            .process(&encode_vec(&server_capability).expect("encode server capability"))
            .expect("process server capability");
        assert_eq!(capability_response.len(), 1);
        assert_eq!(
            capability_response[0]
                .encode_unframed_pdu()
                .expect("encode client capability"),
            encode_vec(&RdpdrPdu::CoreCapability(CoreCapability::new_response(vec![
                CapabilityMessage::new_general(1),
                CapabilityMessage::new_smartcard(),
            ])))
            .expect("encode expected client capability")
        );

        assert!(
            rdpdr
                .process(&encode_vec(&RdpdrPdu::UserLoggedon).expect("encode user logged on"))
                .expect("process user logged on")
                .is_empty()
        );
    }

    #[cfg(feature = "rdpdr")]
    #[test]
    fn rdpdr_factory_builds_a_fresh_backend_for_each_attempt() {
        let factory = CountingRdpdrFactory::new(vec![RdpdrDrive::new(42, "fixtures".to_owned())]);
        let config = crate::config::RdpdrConfig {
            enabled: true,
            #[cfg(feature = "smartcard")]
            smartcard: false,
            drives: Default::default(),
            ports: true,
            printers: true,
        };

        let first = build_rdpdr_channel(Some(&factory), &config, RdpdrDevicePolicy::ALLOW_ALL)
            .expect("first connection attempt should build")
            .expect("first product contains a filesystem device");
        let second = build_rdpdr_channel(Some(&factory), &config, RdpdrDevicePolicy::ALLOW_ALL)
            .expect("second connection attempt should build")
            .expect("second product contains a filesystem device");

        assert_eq!(factory.builds.load(Ordering::SeqCst), 2);
        assert_eq!(
            first
                .downcast_backend::<TestRdpdrBackend>()
                .expect("first test backend should be retained")
                .instance,
            1
        );
        assert_eq!(
            second
                .downcast_backend::<TestRdpdrBackend>()
                .expect("second test backend should be retained")
                .instance,
            2
        );
    }

    #[cfg(feature = "rdpdr")]
    #[test]
    fn rdpdr_announces_the_factory_device_metadata() {
        let factory = CountingRdpdrFactory::new(vec![RdpdrDrive::new(42, "fixtures".to_owned())]);
        let config = crate::config::RdpdrConfig {
            enabled: true,
            #[cfg(feature = "smartcard")]
            smartcard: false,
            drives: Default::default(),
            ports: true,
            printers: true,
        };
        let mut rdpdr = build_rdpdr_channel(Some(&factory), &config, RdpdrDevicePolicy::ALLOW_ALL)
            .expect("RDPDR channel should build")
            .expect("product contains a filesystem device");
        let client_id = 0x1234_5678;

        let server_announce = RdpdrPdu::VersionAndIdPdu(VersionAndIdPdu {
            version_major: 1,
            version_minor: VERSION_MINOR_12,
            client_id,
            kind: VersionAndIdPduKind::ServerAnnounceRequest,
        });
        assert_eq!(
            rdpdr
                .process(&encode_vec(&server_announce).expect("encode server announce"))
                .expect("process server announce")
                .len(),
            2
        );

        let client_confirm = RdpdrPdu::VersionAndIdPdu(VersionAndIdPdu {
            version_major: 1,
            version_minor: VERSION_MINOR_12,
            client_id,
            kind: VersionAndIdPduKind::ServerClientIdConfirm,
        });
        assert!(
            rdpdr
                .process(&encode_vec(&client_confirm).expect("encode client ID confirm"))
                .expect("process client ID confirm")
                .is_empty()
        );
        let announcements = rdpdr
            .process(&encode_vec(&RdpdrPdu::UserLoggedon).expect("encode user logged on"))
            .expect("process user logged on");
        assert_eq!(announcements.len(), 1);

        let wire = announcements[0]
            .encode_unframed_pdu()
            .expect("encode device announcement");
        assert_eq!(
            u16::from_le_bytes(wire[2..4].try_into().expect("device announcement packet ID")),
            u16::from(ironrdp_rdpdr::pdu::PacketId::CoreDevicelistAnnounce)
        );
        assert_eq!(u32::from_le_bytes(wire[4..8].try_into().expect("device count")), 1);
        assert_eq!(u32::from_le_bytes(wire[12..16].try_into().expect("device ID")), 42);

        // Native Windows servers read the filesystem announce name as 8-bit characters.
        let expected_name = b"fixtures\0";
        assert_eq!(
            usize::try_from(u32::from_le_bytes(wire[24..28].try_into().expect("device data length")))
                .expect("device data length fits usize"),
            expected_name.len()
        );
        assert_eq!(&wire[28..], expected_name);
    }

    #[cfg(all(windows, feature = "dvc-pipe-proxy"))]
    fn pipe_proxy_test_connector(
        channel_name: &str,
        pipe_name: &str,
        input: &RdpInputSender,
    ) -> (ironrdp_connector::ClientConnector, ironrdp_dvc::DrdynvcServer) {
        use ironrdp_dvc::{DrdynvcClient, DrdynvcServer};
        use ironrdp_svc::SvcProcessor as _;

        #[cfg(feature = "clipboard")]
        let cliprdr_factory: CliprdrFactoryRef<'static> = None;
        #[cfg(not(feature = "clipboard"))]
        let cliprdr_factory: CliprdrFactoryRef<'static> = core::marker::PhantomData;

        #[cfg(feature = "rdpdr")]
        let rdpdr_factory: RdpdrFactoryRef<'static> = None;
        #[cfg(not(feature = "rdpdr"))]
        let rdpdr_factory: RdpdrFactoryRef<'static> = core::marker::PhantomData;

        let mut config = crate::config::ConfigBuilder::new()
            .with_destination(crate::config::Destination::from_parts("127.0.0.1", 3389))
            .with_username("user")
            .with_password("password")
            .with_client_build(1)
            .with_client_dir(r"C:\")
            .with_platform(ironrdp_pdu::rdp::capability_sets::MajorPlatformType::WINDOWS)
            .with_client_name("client")
            .build()
            .expect("test configuration should build");
        config.dvc_pipe_proxies.push(crate::config::DvcProxyInfo {
            channel_name: channel_name.to_owned(),
            pipe_name: pipe_name.to_owned(),
        });
        let (output, _output_rx) = crate::output_channel::output_channel(4);
        let mut connector = build_connector(
            &config,
            SocketAddr::from(([127, 0, 0, 1], 0)),
            (input, &output),
            cliprdr_factory,
            rdpdr_factory,
            RdpdrDevicePolicy::ALLOW_ALL,
            false,
            false,
            None,
        )
        .unwrap();
        let client = connector.get_static_channel_processor_mut::<DrdynvcClient>().unwrap();
        let mut server = DrdynvcServer::new();
        for request in server.start().unwrap() {
            for response in client.process(&request.encode_unframed_pdu().unwrap()).unwrap() {
                server.process(&response.encode_unframed_pdu().unwrap()).unwrap();
            }
        }
        (connector, server)
    }

    // oracle: mutant consuming a pipe proxy listener on its first opening, rejecting every subsequent DVC.
    #[cfg(all(windows, feature = "dvc-pipe-proxy"))]
    #[test]
    fn configured_pipe_proxy_can_be_reopened_on_the_same_connection() {
        use ironrdp_core::impl_as_any;
        use ironrdp_dvc::pdu::{CreationStatus, DrdynvcClientPdu, DrdynvcServerPdu};
        use ironrdp_dvc::{DrdynvcClient, DvcMessage, DvcProcessor, DvcServerProcessor};
        use ironrdp_pdu::PduResult;
        use ironrdp_svc::SvcProcessor as _;

        let pipe_name = format!("ironrdp-proxy-reopen-{}", std::process::id());
        let (input, _input_rx) = RdpInputSender::channel(4);
        let (mut connector, mut server) = pipe_proxy_test_connector("factory-proxy", &pipe_name, &input);
        let client = connector.get_static_channel_processor_mut::<DrdynvcClient>().unwrap();
        for _ in 0..2 {
            let request = server.create_channel(Peer).unwrap();
            let wire = request.encode_unframed_pdu().unwrap();
            let DrdynvcServerPdu::Create(request) = ironrdp_core::decode(&wire).unwrap() else {
                panic!("expected create request");
            };
            let id = request.channel_id();
            let responses = client.process(&wire).unwrap();
            assert_eq!(responses.len(), 1);
            let response = responses[0].encode_unframed_pdu().unwrap();
            let DrdynvcClientPdu::Create(response_pdu) = ironrdp_core::decode(&response).unwrap() else {
                panic!("expected create response");
            };
            assert_eq!(response_pdu.creation_status(), CreationStatus::OK);
            server.process(&response).unwrap();
            assert!(server.is_channel_opened(id));

            let overlapping = server.create_channel(Peer).unwrap();
            let overlapping_wire = overlapping.encode_unframed_pdu().unwrap();
            let DrdynvcServerPdu::Create(overlapping_request) = ironrdp_core::decode(&overlapping_wire).unwrap() else {
                panic!("expected overlapping create request");
            };
            let overlapping_id = overlapping_request.channel_id();
            let overlapping_responses = client.process(&overlapping_wire).unwrap();
            assert_eq!(overlapping_responses.len(), 1);
            let overlapping_response = overlapping_responses[0].encode_unframed_pdu().unwrap();
            let DrdynvcClientPdu::Create(overlapping_response_pdu) =
                ironrdp_core::decode(&overlapping_response).unwrap()
            else {
                panic!("expected overlapping create response");
            };
            assert_eq!(overlapping_response_pdu.creation_status(), CreationStatus::NO_LISTENER);
            server.process(&overlapping_response).unwrap();
            assert!(!server.is_channel_opened(overlapping_id));
            assert!(server.is_channel_opened(id));

            let close = server.close_channel(id).unwrap();
            client.process(&close.encode_unframed_pdu().unwrap()).unwrap();
        }
        return;

        struct Peer;
        impl_as_any!(Peer);
        impl DvcProcessor for Peer {
            fn channel_name(&self) -> &str {
                "factory-proxy"
            }
            fn start(&mut self, _channel_id: u32) -> PduResult<Vec<DvcMessage>> {
                Ok(Vec::new())
            }
            fn process(&mut self, _channel_id: u32, _payload: &[u8]) -> PduResult<Vec<DvcMessage>> {
                Ok(Vec::new())
            }
        }
        impl DvcServerProcessor for Peer {}
    }

    // oracle: mutant dropping stream bytes when the bounded RDP input queue is full.
    #[cfg(all(windows, feature = "dvc-pipe-proxy"))]
    #[tokio::test]
    async fn configured_pipe_proxy_waits_for_input_capacity_without_losing_bytes() {
        use ironrdp_core::encode_vec;
        use ironrdp_dvc::DrdynvcClient;
        use ironrdp_dvc::pdu::{CreateRequestPdu, DrdynvcClientPdu, DrdynvcDataPdu, DrdynvcServerPdu};
        use ironrdp_svc::SvcProcessor as _;
        use tokio::io::AsyncWriteExt as _;
        use tokio::net::windows::named_pipe::ClientOptions;

        let name = format!("ironrdp-proxy-backpressure-{}", std::process::id());
        let (input, mut input_rx) = RdpInputSender::channel(1);
        input
            .try_send(RdpInputEvent::SendDvcMessages {
                channel_id: 99,
                messages: Vec::new(),
            })
            .unwrap();
        let (mut connector, _server) = pipe_proxy_test_connector("backpressure-proxy", &name, &input);
        let client = connector.get_static_channel_processor_mut::<DrdynvcClient>().unwrap();
        let create = DrdynvcServerPdu::Create(CreateRequestPdu::new(7, "backpressure-proxy".to_owned()));
        client.process(&encode_vec(&create).unwrap()).unwrap();
        let mut pipe = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                match ClientOptions::new().open(format!(r"\\.\pipe\{name}")) {
                    Ok(pipe) => break pipe,
                    Err(error) if error.raw_os_error() == Some(2) => {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    Err(error) => panic!("open local proxy pipe: {error}"),
                }
            }
        })
        .await
        .unwrap();
        let expected: Vec<u8> = (0..=250).cycle().take(1024 * 1024).collect();
        let payload = expected.clone();
        let write = tokio::spawn(async move {
            pipe.write_all(&payload).await.unwrap();
            pipe.flush().await.unwrap();
            pipe
        });
        tokio::time::sleep(Duration::from_millis(200)).await;
        input_rx.recv().await.unwrap();
        let received = tokio::time::timeout(Duration::from_secs(5), async {
            let mut received = Vec::new();
            while received.len() < expected.len() {
                let RdpInputEvent::SendDvcMessages { channel_id, messages } = input_rx.recv().await.unwrap() else {
                    panic!("expected forwarded pipe bytes");
                };
                assert_eq!(channel_id, 7);
                for message in messages {
                    let pdu = ironrdp_core::decode(&message.encode_unframed_pdu().unwrap()).unwrap();
                    match pdu {
                        DrdynvcClientPdu::Data(DrdynvcDataPdu::DataFirst(data)) => {
                            received.extend_from_slice(data.data())
                        }
                        DrdynvcClientPdu::Data(DrdynvcDataPdu::Data(data)) => received.extend_from_slice(data.data()),
                        _ => panic!("expected uncompressed DVC data"),
                    }
                }
            }
            received
        })
        .await
        .unwrap();
        assert_eq!(received, expected);
        let _pipe = write.await.unwrap();
    }

    #[cfg(feature = "rdpdr")]
    #[test]
    fn in_place_resize_uses_protocol_queue_independent_of_user_input() {
        let (output, _output_rx) = crate::output_channel::output_channel(8);
        let mut client = RdpClient::new(test_config(), output).with_in_place_resize_only();
        let input = client.input_sender();
        for _ in 0..RDP_INPUT_EVENT_QUEUE_CAPACITY {
            input.try_send(RdpInputEvent::FastPath(SmallVec::new())).unwrap();
        }
        input.try_send(RdpInputEvent::Resize {
            width: 1024,
            height: 768,
            scale_factor: 100,
            physical_size: None,
        }).unwrap();
        assert!(matches!(
            client.protocol_event_receiver.try_recv().unwrap(),
            RdpInputEvent::Resize { width: 1024, height: 768, .. }
        ));
        assert!(matches!(client.input_event_receiver.try_recv().unwrap(), RdpInputEvent::FastPath(_)));
    }

    #[cfg(all(windows, feature = "rdpdr", feature = "location", feature = "camera"))]
    fn open_resize_test_camera(
        dvc: ironrdp_dvc::DrdynvcClient,
        input: RdpInputSender,
    ) -> (ironrdp_dvc::DrdynvcClient, ironrdp_rdpecam::SampleSink) {
        use ironrdp_dvc::pdu::{CreateRequestPdu, DataPdu, DrdynvcDataPdu, DrdynvcServerPdu};
        use ironrdp_rdpecam::pdu::{DeviceMessage, DevicePdu, EnumerationPdu};
        use ironrdp_rdpecam::{
            CameraBackend, CameraRedirectionSession, DeviceClient, DeviceDescriptor, ErrorCode,
            MediaFormat, MediaType, ProtocolVersion, SampleSink, StartStreamInfo,
            StreamDescription,
        };

        struct Camera {
            media_type: MediaType,
            sink: Option<SampleSink>,
        }

        impl CameraBackend for Camera {
            fn activate(&mut self) -> Result<(), ErrorCode> {
                Ok(())
            }
            fn deactivate(&mut self) -> Result<(), ErrorCode> {
                Ok(())
            }
            fn streams(&mut self) -> Result<Vec<StreamDescription>, ErrorCode> {
                Ok(vec![StreamDescription::color(true, false)])
            }
            fn media_types(&mut self, _: u8) -> Result<Vec<MediaType>, ErrorCode> {
                Ok(vec![self.media_type])
            }
            fn current_media_type(&mut self, _: u8) -> Result<MediaType, ErrorCode> {
                Ok(self.media_type)
            }
            fn start_streams(
                &mut self,
                _: &[StartStreamInfo],
                sink: SampleSink,
            ) -> Result<(), ErrorCode> {
                self.sink = Some(sink);
                Ok(())
            }
            fn stop_streams(&mut self) -> Result<(), ErrorCode> {
                self.shutdown();
                Ok(())
            }
            fn shutdown(&mut self) {
                if let Some(sink) = self.sink.take() {
                    sink.revoke();
                }
            }
        }

        let name = "RDCamera_ResizeFixture";
        let session = CameraRedirectionSession::new();
        let device = session
            .select_device(DeviceDescriptor::new("Fixture camera".into(), name.into()).unwrap())
            .unwrap();
        let enumeration = session.enumeration_client(vec![device.clone()]).unwrap();
        let media_type = MediaType::new(MediaFormat::Rgb24, 2, 2, 30, 1, 1, 1, 0).unwrap();
        let listener = device.listener_with_guarded_uplink(
            move || {
                Some(Camera {
                    media_type,
                    sink: None,
                })
            },
            Arc::new(move |sample| {
                input
                    .try_send(RdpInputEvent::CameraSample(Box::new(sample)))
                    .unwrap();
                Ok(())
            }),
        );
        let mut dvc = dvc
            .with_dynamic_channel(enumeration)
            .with_listener(listener);
        let version = ProtocolVersion::V1;
        let camera_request = |request| encode_vec(&DeviceMessage::new(version, request)).unwrap();
        for (channel, name, messages) in [
            (
                3,
                ironrdp_rdpecam::ENUMERATION_CHANNEL_NAME,
                vec![encode_vec(&EnumerationPdu::SelectVersionResponse(version)).unwrap()],
            ),
            (
                4,
                name,
                vec![
                    camera_request(DevicePdu::ActivateDeviceRequest),
                    camera_request(DevicePdu::StartStreamsRequest(vec![StartStreamInfo {
                        stream_index: 0,
                        media_type,
                    }])),
                    camera_request(DevicePdu::SampleRequest(0)),
                ],
            ),
        ] {
            let create = DrdynvcServerPdu::Create(CreateRequestPdu::new(channel, name.to_owned()));
            dvc.process(&encode_vec(&create).unwrap()).unwrap();
            for bytes in messages {
                let data =
                    DrdynvcServerPdu::Data(DrdynvcDataPdu::Data(DataPdu::new(channel, bytes)));
                dvc.process(&encode_vec(&data).unwrap()).unwrap();
            }
        }
        let sink = dvc
            .get_dvc_by_channel_id::<DeviceClient<Camera>>(4)
            .unwrap()
            .processor()
            .with_backend(|camera| camera.sink.clone())
            .unwrap()
            .unwrap();
        (dvc, sink)
    }

    #[cfg(all(feature = "rdpdr", feature = "location"))]
    #[tokio::test]
    async fn active_resize_delivers_protocol_events_and_coalesces_pending_sizes() {
        use ironrdp_connector::DesktopSize;
        use ironrdp_connector::connection_activation::ConnectionActivationFactory;
        use ironrdp_core::{Decode as _, ReadCursor, decode};
        use ironrdp_displaycontrol::pdu::DisplayControlPdu;
        use ironrdp_dvc::DrdynvcClient;
        use ironrdp_dvc::pdu::{
            CreateRequestPdu, DataPdu, DrdynvcClientPdu, DrdynvcDataPdu, DrdynvcServerPdu,
        };
        use ironrdp_pdu::{mcs::McsMessage, rdp::vc::ChannelPduHeader, x224::X224};
        use ironrdp_rdpel::pdu::{LocationPdu, ReadyPdu};

        let mut dvc = DrdynvcClient::new()
            .with_dynamic_channel(DisplayControlClient::new(|_| Ok(Vec::new())))
            .with_dynamic_channel(LocationClient::new());
        let display_caps =
            DisplayControlPdu::Caps(DisplayControlCapabilities::new(1, 3840, 2400).unwrap());
        let location_ready = LocationPdu::ServerReady(ReadyPdu::v1());
        for (id, name, ready) in [
            (
                1,
                ironrdp_displaycontrol::CHANNEL_NAME,
                encode_vec(&display_caps).unwrap(),
            ),
            (
                2,
                ironrdp_rdpel::CHANNEL_NAME,
                encode_vec(&location_ready).unwrap(),
            ),
        ] {
            for pdu in [
                DrdynvcServerPdu::Create(CreateRequestPdu::new(id, name.to_owned())),
                DrdynvcServerPdu::Data(DrdynvcDataPdu::Data(DataPdu::new(id, ready))),
            ] {
                dvc.process(&encode_vec(&pdu).unwrap()).unwrap();
            }
        }
        let (output, mut outputs) = crate::output_channel::output_channel(16);
        let mut client = RdpClient::new(test_config(), output).with_in_place_resize_only();
        let input = client.input_sender();
        #[cfg(all(windows, feature = "camera"))]
        let (dvc, camera) = open_resize_test_camera(dvc, input.clone());
        let mut channels = StaticChannelSet::new();
        assert!(channels.insert(dvc).is_none());
        assert!(
            channels
                .attach_channel_id(TypeId::of::<DrdynvcClient>(), 1004)
                .is_none()
        );

        let status = Arc::clone(&input.session_status);
        let connection = ConnectionResult {
            classic_glyphs_advertised: false,
            io_channel_id: 1003,
            user_channel_id: 1001,
            message_channel_id: None,
            share_id: 1,
            static_channels: channels,
            desktop_size: DesktopSize {
                width: 800,
                height: 600,
            },
            input_flags: InputFlags::FASTPATH_INPUT,
            enable_server_pointer: false,
            pointer_software_rendering: false,
            refresh_rect_support: false,
            suppress_output_support: false,
            window_support_level: None,
            monitor_layout: None,
            activation_factory: ConnectionActivationFactory::new(
                client.config.connector.clone(),
                1003,
                1001,
            ),
            compression_type: None,
        };
        let (stream, peer) = tokio::io::duplex(4096);
        let stream: Box<dyn AsyncReadWrite + Unpin + Send + Sync> = Box::new(stream);
        let mut peer = ironrdp_tokio::TokioFramed::new(peer);
        let mut cookie = None;
        let mut attempts = 0;

        let session = active_session(
            ironrdp_tokio::TokioFramed::new(stream),
            connection,
            UdpTunnel::default(),
            None,
            &client.output_event_sender,
            true,
            false,
            false,
            &mut client.input_event_receiver,
            &mut client.protocol_event_receiver,
            &mut client.clipboard_event_receiver,
            &mut client.close_receiver,
            &mut client.graceful_close_receiver,
            None,
            None,
            &mut cookie,
            &mut attempts,
            &status,
            #[cfg(all(windows, feature = "private-dvc-pipe"))]
            None,
            #[cfg(feature = "usb")]
            None,
            #[cfg(feature = "telemetry")]
            Instant::now(),
        );
        let exercise = async {
            let resize = |width, height| {
                input
                    .try_send(RdpInputEvent::Resize {
                        width,
                        height,
                        scale_factor: 100,
                        physical_size: None,
                    })
                    .unwrap()
            };
            let decode_dvc = |bytes: &[u8]| {
                let X224(McsMessage::SendDataRequest(request)) =
                    decode::<X224<McsMessage<'_>>>(bytes).unwrap()
                else {
                    panic!("expected client channel data")
                };
                assert_eq!(request.channel_id, 1004);
                let mut payload = ReadCursor::new(&request.user_data);
                ChannelPduHeader::decode(&mut payload).unwrap();
                let DrdynvcClientPdu::Data(pdu) = DrdynvcClientPdu::decode(&mut payload).unwrap()
                else {
                    panic!("expected a dynamic-channel data message")
                };
                let channel_id = pdu.channel_id();
                let DrdynvcDataPdu::Data(pdu) = pdu else {
                    panic!("expected an unfragmented message")
                };
                (channel_id, pdu)
            };

            let uplink_deadline = tokio::time::Instant::now() + Duration::from_secs(2);
            resize(1024, 768);
            let (_, frame) = peer.read_pdu().await.unwrap();
            let (channel_id, first) = decode_dvc(&frame);
            assert_eq!(channel_id, 1);
            assert!(matches!(
                decode::<DisplayControlPdu>(first.data()).unwrap(),
                DisplayControlPdu::MonitorLayout(_)
            ));

            // The peer keeps the stream open without confirming the first resize.
            resize(1152, 864);
            resize(1280, 720);
            let delivery = input
                .try_send_location(0.0, 0.0, 0, Duration::from_secs(2))
                .unwrap();
            let (_, frame) = tokio::time::timeout_at(uplink_deadline, peer.read_pdu())
                .await
                .expect("location should be written before the resize expires")
                .unwrap();
            let (channel_id, location) = decode_dvc(&frame);
            assert_eq!(channel_id, 2);
            assert!(matches!(
                decode::<LocationPdu>(location.data()).unwrap(),
                LocationPdu::BaseLocation3d(_)
            ));
            assert_eq!(delivery.try_result(), Some(Ok(Ok(()))));

            #[cfg(all(windows, feature = "camera"))]
            {
                use ironrdp_rdpecam::pdu::{DeviceMessage, DevicePdu};
                let fixture = vec![0x55; 12];
                assert_eq!(
                    camera.send_sample(0, fixture.clone()),
                    ironrdp_rdpecam::SampleDelivery::Sent
                );
                let (_, frame) = tokio::time::timeout_at(uplink_deadline, peer.read_pdu())
                    .await
                    .expect("camera sample should be written while resizing")
                    .unwrap();
                let (channel_id, sample) = decode_dvc(&frame);
                assert_eq!(channel_id, 4);
                assert_eq!(
                    decode::<DeviceMessage>(sample.data()).unwrap().pdu,
                    DevicePdu::SampleResponse {
                        stream_index: 0,
                        sample: fixture
                    },
                );
            }

            #[cfg(all(windows, feature = "webauthn"))]
            {
                let owner = Arc::new(());
                let data = b"synthetic WebAuthn reply";
                let packet = DrdynvcClientPdu::Data(DrdynvcDataPdu::Data(DataPdu::new(
                    5,
                    data.to_vec(),
                )));
                let reply = crate::SystemWebAuthnReply::test_reply(
                    5,
                    &owner,
                    vec![SvcMessage::from(encode_vec(&packet).unwrap())],
                );
                input
                    .try_send(RdpInputEvent::SystemWebAuthn(reply))
                    .unwrap();
                let (_, frame) = tokio::time::timeout_at(uplink_deadline, peer.read_pdu())
                    .await
                    .expect("WebAuthn reply should be written while resizing")
                    .unwrap();
                let (channel_id, reply) = decode_dvc(&frame);
                assert_eq!(channel_id, 5);
                assert_eq!(reply.data(), data);
            }

            loop {
                if let RdpOutputEvent::DisplayResizeSkipped {
                    width,
                    height,
                    reason,
                } = outputs.recv().await.unwrap()
                {
                    assert_eq!((width, height), (1280, 720));
                    assert_eq!(reason, DisplayResizeFallbackReason::ReactivationTimedOut);
                    break;
                }
            }
            input.request_close();
        };

        let (result, ()) = tokio::time::timeout(Duration::from_secs(8), async {
            tokio::join!(session, exercise)
        })
        .await
        .expect("active-session exercise did not complete");
        assert!(matches!(
            result.unwrap(),
            RdpControlFlow::TerminatedGracefully(GracefulDisconnectReason::UserInitiated)
        ));
    }

    #[cfg(feature = "rdpdr")]
    #[test]
    fn gateway_disables_placeholder_rdpdr_and_rdpsnd_together() {
        let mut config = test_config();
        config.connector.enable_audio_playback = false;
        let (input, _input_rx) = RdpInputSender::channel(1);
        let (output, _output_rx) = crate::output_channel::output_channel(1);
        let mut connector = build_connector(
            &config,
            SocketAddr::from(([127, 0, 0, 1], 0)),
            (&input, &output),
            no_cliprdr_factory(),
            None,
            RdpdrDevicePolicy { allowed: false, ..RdpdrDevicePolicy::ALLOW_ALL },
            true,
            false,
            None,
        ).unwrap();
        assert!(connector.get_static_channel_processor_mut::<ironrdp_rdpdr::Rdpdr>().is_none());
        assert!(connector.get_static_channel_processor_mut::<ironrdp_rdpsnd::client::Rdpsnd>().is_none());
    }

    #[cfg(feature = "rdpdr")]
    #[test]
    fn rdpdr_static_channel_is_attached_with_rdpsnd() {
        let factory = CountingRdpdrFactory::new(vec![RdpdrDrive::new(42, "fixtures".to_owned())]);
        let config = test_config();
        let (input_sender, _) = RdpInputSender::channel(1);
        let (output_event_sender, _) = crate::output_channel::output_channel(1);
        let mut connector = build_connector(
            &config,
            SocketAddr::from(([127, 0, 0, 1], 0)),
            (&input_sender, &output_event_sender),
            no_cliprdr_factory(),
            Some(&factory),
            RdpdrDevicePolicy::ALLOW_ALL,
            true,
            false,
            None,
        )
        .expect("RDPDR connector should build");

        assert!(input_sender.rdpdr_drive_hotplug_available());
        assert!(
            connector
                .get_static_channel_processor::<ironrdp_rdpdr::Rdpdr>()
                .is_some()
        );
        assert!(
            connector
                .get_static_channel_processor::<ironrdp_rdpsnd::client::Rdpsnd>()
                .is_some()
        );
    }

    #[cfg(feature = "rdpdr")]
    #[test]
    fn noop_rdpdr_fallback_does_not_report_drive_hotplug() {
        let config = test_config();
        let (input_sender, _) = RdpInputSender::channel(1);
        let (output_event_sender, _) = crate::output_channel::output_channel(1);
        let mut connector = build_connector(
            &config,
            SocketAddr::from(([127, 0, 0, 1], 0)),
            (&input_sender, &output_event_sender),
            no_cliprdr_factory(),
            None,
            RdpdrDevicePolicy::ALLOW_ALL,
            true,
            false,
            None,
        )
        .expect("Noop RDPDR connector should build");

        assert!(!input_sender.rdpdr_drive_hotplug_available());
        assert!(
            connector
                .get_static_channel_processor::<ironrdp_rdpdr::Rdpdr>()
                .is_some()
        );
    }

    #[cfg(feature = "rdpdr")]
    #[test]
    fn deferred_rdpdr_messages_use_the_static_channel() {
        let mut static_channels = StaticChannelSet::new();
        assert!(
            static_channels
                .insert(ironrdp_rdpdr::Rdpdr::new(
                    Box::new(TestRdpdrBackend::with_deferred_message()),
                    "test".to_owned(),
                ))
                .is_none()
        );
        assert!(
            static_channels
                .attach_channel_id(TypeId::of::<ironrdp_rdpdr::Rdpdr>(), 1005)
                .is_none()
        );
        let mut active_stage = ActiveStageBuilder {
            static_channels,
            user_channel_id: 1001,
            io_channel_id: 1003,
            message_channel_id: None,
            share_id: 0,
            compression_type: None,
            enable_server_pointer: false,
            pointer_software_rendering: false,
        }
        .build();

        let output = poll_deferred_rdpdr_output(&mut active_stage)
            .expect("deferred RDPDR messages should encode")
            .expect("deferred RDPDR message should produce a static-channel frame");
        let ActiveStageOutput::ResponseFrame(frame) = output else {
            panic!("expected a static-channel response frame");
        };
        assert!(!frame.is_empty());
        assert!(
            poll_deferred_rdpdr_output(&mut active_stage)
                .expect("polling an empty backend should succeed")
                .is_none()
        );
    }

    #[cfg(feature = "rdpdr")]
    #[test]
    fn dynamic_drives_do_not_enable_drive_capability() {
        let backend = TestRdpdrBackend::new(0);
        let dynamic_drive_count = Arc::clone(&backend.dynamic_drive_count);
        let mut static_channels = StaticChannelSet::new();
        assert!(
            static_channels
                .insert(ironrdp_rdpdr::Rdpdr::new(Box::new(backend), "test".to_owned()))
                .is_none()
        );
        let mut active_stage = ActiveStageBuilder {
            static_channels,
            user_channel_id: 1001,
            io_channel_id: 1003,
            message_channel_id: None,
            share_id: 0,
            compression_type: None,
            enable_server_pointer: false,
            pointer_software_rendering: false,
        }
        .build();

        assert!(
            process_rdpdr_drive_change(&mut active_stage, 7, Some("E:".to_owned()))
                .expect("a rejected dynamic drive is not an error")
                .is_empty()
        );
        assert_eq!(dynamic_drive_count.load(Ordering::SeqCst), 0);
        assert!(
            !active_stage
                .get_svc_processor::<ironrdp_rdpdr::Rdpdr>()
                .expect("RDPDR channel")
                .drive_hotplug_available()
        );
    }

    #[cfg(feature = "rdpdr")]
    #[test]
    fn dynamic_drive_changes_reach_the_rdpdr_processor() {
        let backend = TestRdpdrBackend::new(0);
        let dynamic_drive_count = Arc::clone(&backend.dynamic_drive_count);
        let mut static_channels = StaticChannelSet::new();
        assert!(
            static_channels
                .insert(ironrdp_rdpdr::Rdpdr::new(Box::new(backend), "test".to_owned()).with_drives(None))
                .is_none()
        );
        let mut active_stage = ActiveStageBuilder {
            static_channels,
            user_channel_id: 1001,
            io_channel_id: 1003,
            message_channel_id: None,
            share_id: 0,
            compression_type: None,
            enable_server_pointer: false,
            pointer_software_rendering: false,
        }
        .build();

        assert!(
            process_rdpdr_drive_change(&mut active_stage, 7, Some("E:".to_owned()))
                .expect("dynamic add is accepted before post-logon announcement")
                .is_empty()
        );
        assert_eq!(dynamic_drive_count.load(Ordering::SeqCst), 1);

        assert!(
            process_rdpdr_drive_change(&mut active_stage, 7, None)
                .expect("dynamic removal is accepted")
                .is_empty()
        );
        assert_eq!(dynamic_drive_count.load(Ordering::SeqCst), 0);
    }

    #[cfg(feature = "clipboard")]
    #[test]
    fn clipboard_messages_bypass_the_bounded_input_queue() {
        let (sender, _input_receiver, mut clipboard_receiver, _, _) = RdpInputSender::channel_with_close_signal(1);
        sender
            .try_send(RdpInputEvent::Resize {
                width: 1024,
                height: 768,
                scale_factor: 100,
                physical_size: None,
            })
            .expect("the first event fits");

        sender
            .send_clipboard(ClipboardMessage::Error(Box::new(io::Error::other(
                "test clipboard message",
            ))))
            .expect("clipboard messages use a dedicated queue");

        assert!(matches!(
            clipboard_receiver.try_recv(),
            Ok(RdpInputEvent::Clipboard(ClipboardMessage::Error(_)))
        ));
    }

    // oracle: mutant (orders dropped or altered between the session loop and the output consumer)
    #[tokio::test]
    async fn windowing_orders_are_delivered_to_the_output_consumer() {
        let deleted_window = ironrdp_pdu::window::WindowingOrder::Window(ironrdp_pdu::window::WindowOrder {
            window_id: 7,
            is_new: false,
            body: ironrdp_pdu::window::WindowOrderBody::Deleted,
        });
        let (output_sender, mut output_receiver) = crate::output_channel::output_channel(1);
        let (_close_sender, mut close_receiver) = watch::channel(false);

        assert!(
            send_active_output_event(
                &output_sender,
                RdpOutputEvent::WindowingOrders(vec![deleted_window.clone()]),
                &mut close_receiver,
            )
            .await
            .expect("deliver windowing orders")
        );
        assert!(matches!(
            output_receiver.recv().await,
            Some(RdpOutputEvent::WindowingOrders(orders)) if orders == [deleted_window]
        ));
    }

    #[tokio::test]
    async fn local_rail_execute_failure_is_delivered_without_terminating_the_session() {
        let (output_sender, mut output_receiver) = crate::output_channel::output_channel(1);
        let (_close_sender, mut close_receiver) = watch::channel(false);

        assert!(
            send_active_output_event(
                &output_sender,
                RdpOutputEvent::RailExecuteFailed {
                    executable: "notepad.exe".to_owned(),
                    flags: 0,
                    reason: RailExecuteFailureReason::QueueRejected,
                },
                &mut close_receiver,
            )
            .await
            .expect("deliver local RAIL Execute failure")
        );
        assert!(matches!(
            output_receiver.recv().await,
            Some(RdpOutputEvent::RailExecuteFailed {
                executable,
                flags: 0,
                reason: RailExecuteFailureReason::QueueRejected,
            }) if executable == "notepad.exe"
        ));
    }

    #[tokio::test]
    async fn output_send_is_cancelled_when_the_consumer_is_backpressured() {
        let (output_sender, _output_receiver) = crate::output_channel::output_channel(1);
        output_sender
            .try_send(RdpOutputEvent::Connected)
            .expect("the first output event fills the queue");
        let (close_sender, mut close_receiver) = watch::channel(false);

        let send = send_cancellable_output_event(&output_sender, RdpOutputEvent::LoginComplete, &mut close_receiver);
        let close = async {
            tokio::task::yield_now().await;
            close_sender.send_replace(true);
        };
        let (delivered, ()) = tokio::join!(send, close);

        assert!(!delivered.expect("cancellation is not an output error"));
    }

    // oracle: mutant channel handler events dropped or reordered when the output queue is full (this client's choice)
    #[cfg(feature = "w365")]
    #[tokio::test]
    async fn deferred_events_wait_out_a_full_queue_in_order() {
        let (output_sender, mut output_receiver) = crate::output_channel::output_channel(1);
        output_sender
            .try_send(RdpOutputEvent::Connected)
            .expect("the first output event fills the queue");
        let (_close_sender, mut close_receiver) = watch::channel(false);
        let mut handler = ChannelEvents {
            output_event_sender: output_sender.clone(),
        };
        handler.power_requests_changed(true);
        handler.power_requests_changed(false);

        let send = output_sender.send_deferred(&mut close_receiver);
        let receive = async {
            let mut received = Vec::new();
            for _ in 0..3 {
                let event = tokio::time::timeout(Duration::from_secs(5), output_receiver.recv())
                    .await
                    .expect("a dropped event never arrives");
                received.push(event.expect("output channel is open"));
            }
            received
        };
        let (delivered, received) = tokio::join!(send, receive);

        assert!(delivered.expect("output channel is open"));
        assert!(matches!(
            received.as_slice(),
            [
                RdpOutputEvent::Connected,
                RdpOutputEvent::PowerRequestsChanged { active: true },
                RdpOutputEvent::PowerRequestsChanged { active: false },
            ]
        ));
    }

    // oracle: mutant a cancelled flush dropping the event it was waiting to send (this client's choice)
    #[cfg(feature = "w365")]
    #[tokio::test]
    async fn cancelled_deferred_flush_keeps_the_waiting_event() {
        let (output_sender, mut output_receiver) = crate::output_channel::output_channel(1);
        output_sender
            .try_send(RdpOutputEvent::Connected)
            .expect("the first output event fills the queue");
        let (close_sender, mut close_receiver) = watch::channel(false);
        let mut handler = ChannelEvents {
            output_event_sender: output_sender.clone(),
        };
        handler.power_requests_changed(true);

        let send = output_sender.send_deferred(&mut close_receiver);
        let close = async {
            tokio::task::yield_now().await;
            close_sender.send_replace(true);
        };
        let (delivered, ()) = tokio::join!(send, close);
        assert!(!delivered.expect("cancellation is not an output error"));

        let (_close_sender, mut close_receiver) = watch::channel(false);
        assert!(matches!(output_receiver.recv().await, Some(RdpOutputEvent::Connected)));
        assert!(
            output_sender
                .send_deferred(&mut close_receiver)
                .await
                .expect("output channel is open")
        );
        assert!(matches!(
            output_receiver.recv().await,
            Some(RdpOutputEvent::PowerRequestsChanged { active: true })
        ));
    }

    #[cfg(all(feature = "sound", feature = "rdpdr"))]
    #[test]
    fn rdpsnd_backend_kind_prefers_playback_over_noop() {
        assert_eq!(rdpsnd_backend_kind(true, true), Some(RdpsndBackendKind::Playback));
        assert_eq!(rdpsnd_backend_kind(true, false), Some(RdpsndBackendKind::Playback));
        assert_eq!(rdpsnd_backend_kind(false, true), Some(RdpsndBackendKind::Noop));
        assert_eq!(rdpsnd_backend_kind(false, false), None);
    }

    #[cfg(all(feature = "sound", not(feature = "rdpdr")))]
    #[test]
    fn rdpsnd_backend_kind_playback_only_without_rdpdr() {
        assert_eq!(rdpsnd_backend_kind(true, false), Some(RdpsndBackendKind::Playback));
        assert_eq!(rdpsnd_backend_kind(false, false), None);
    }

    #[test]
    fn retryable_connection_error_classifies_dns_and_gateway_errors() {
        #[cfg(windows)]
        {
            assert!(is_retryable_connection_error(&io::Error::from_raw_os_error(11001)));
            assert!(is_retryable_connection_error(&io::Error::from_raw_os_error(11002)));
            assert!(is_retryable_connection_error(&io::Error::from_raw_os_error(11004)));
        }
        #[cfg(feature = "gateway")]
        {
            assert!(is_retryable_connection_error(&ironrdp_mstsgu::Error::new(
                "http",
                ironrdp_mstsgu::GwErrorKind::HttpStatus(503),
            )));
            assert!(is_retryable_connection_error(&ironrdp_mstsgu::Error::new(
                "eof",
                ironrdp_mstsgu::GwErrorKind::PacketEof,
            )));
            assert!(is_retryable_connection_error(&ironrdp_mstsgu::Error::new(
                "closed",
                ironrdp_mstsgu::GwErrorKind::StreamClosed,
            )));
            assert!(!is_retryable_connection_error(&ironrdp_mstsgu::Error::new(
                "auth",
                ironrdp_mstsgu::GwErrorKind::HttpStatus(401),
            )));
            assert!(!is_retryable_connection_error(&ironrdp_mstsgu::Error::new(
                "auth",
                ironrdp_mstsgu::GwErrorKind::HttpStatus(403),
            )));
            assert!(!is_retryable_connection_error(&ironrdp_mstsgu::Error::new(
                "ChannelClose",
                ironrdp_mstsgu::GwErrorKind::GatewayCode(0x8007_59D8),
            )));
            assert!(!is_retryable_connection_error(&ironrdp_mstsgu::Error::new(
                "invalid proxy URL",
                ironrdp_mstsgu::GwErrorKind::Connect,
            )));
        }
    }

    #[test]
    fn auto_reconnect_backoff_grows_and_caps() {
        let d1 = auto_reconnect_backoff(1);
        let d2 = auto_reconnect_backoff(2);
        let d3 = auto_reconnect_backoff(3);
        let d4 = auto_reconnect_backoff(4);
        let d8 = auto_reconnect_backoff(8);
        assert!(d1 < Duration::from_millis(80));
        assert!(d2 >= Duration::from_millis(800) && d2 <= Duration::from_millis(1200));
        assert!(d3 >= Duration::from_millis(1600) && d3 <= Duration::from_millis(2400));
        assert!(d4 >= Duration::from_millis(3200) && d4 <= Duration::from_millis(4800));
        assert!(d8 >= Duration::from_millis(24_000) && d8 <= Duration::from_millis(36_000));
    }

    #[test]
    fn modifier_release_covers_all_eight_modifier_keys() {
        let events = modifier_release_events();
        assert_eq!(events.len(), 8);
    }

    #[test]
    fn egfx_and_hybrid_ex_classifiers_detect_expected_errors() {
        assert!(is_egfx_dvc_error(&ironrdp_session::general_err!(
            "rdpgfx surface decode failed"
        )));
        assert!(!is_egfx_dvc_error(&ironrdp_session::general_err!(
            "unrelated session error"
        )));
        assert!(is_hybrid_ex_fallback_retryable_error(
            &ironrdp_connector::general_err!("HYBRID_EX EarlyUserAuthResult failed")
        ));
        assert!(!is_hybrid_ex_fallback_retryable_error(
            &ironrdp_connector::general_err!("invalid username or password")
        ));
    }
}

#[cfg(all(test, feature = "rustls"))]
#[path = "cloud_transport_tests.rs"]
mod cloud_transport_tests;

#[cfg(all(test, feature = "rustls"))]
#[path = "trusted_rdcleanpath_tests.rs"]
mod trusted_rdcleanpath_tests;
