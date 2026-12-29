use anyhow::{bail, Context, Result};
use des::{
    cipher::{generic_array::GenericArray, BlockEncrypt, KeyInit},
    Des,
};
use flate2::{Decompress, FlushDecompress};
use quasar_base::remote_surface::RgbaRegion;
use std::{
    collections::VecDeque,
    io::{Read, Write},
    net::{Shutdown, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

const AUTH_NONE_LABEL: &str = "Без аутентификации";
#[derive(Debug)]
pub(crate) struct RfbText(pub &'static str);
impl std::fmt::Display for RfbText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(crate::i18n::text(self.0))
    }
}
impl std::error::Error for RfbText {}
#[derive(Debug)]
enum RfbFailure {
    Rejected(String),
    SecurityType(u32),
    Methods(Vec<u8>),
    Version(u8, u8),
    Subtypes(Vec<u32>),
    Subtype(u32),
    Authentication(Option<String>),
    Size(u16, u16),
    Zrle(u8),
    Encoding(i32),
    Message(u8),
    Clipboard(anyhow::Error),
    Write(std::io::Error),
    TightMethod(u8),
    TightFilter(u8),
}
impl std::fmt::Display for RfbFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            Self::Rejected(reason) => crate::tr_format!("msg.8c2a6524ebab7b65", reason),
            Self::SecurityType(method) => {
                crate::tr_format!("msg.1a94af5b0835a184", method = method)
            }
            Self::Methods(methods) => crate::tr_format!("msg.3e84ee8e8a7da8c1", methods = methods),
            Self::Version(major, version) => {
                crate::tr_format!("msg.b5b09f3eaa5c8831", major = major, version = version)
            }
            Self::Subtypes(subtypes) => {
                crate::tr_format!("msg.d9deae65e102cba1", subtypes = subtypes)
            }
            Self::Subtype(subtype) => crate::tr_format!("msg.6ad435fe018887b6", subtype = subtype),
            Self::Authentication(reason) => {
                let reason = reason
                    .as_deref()
                    .unwrap_or_else(|| crate::i18n::text("msg.88834745daabb925"));
                crate::tr_format!("msg.31a419b47c94ab70", reason = reason)
            }
            Self::Size(width, height) => {
                crate::tr_format!("msg.c232ea6f56e97f75", height = height, width = width)
            }
            Self::Zrle(encoding) => crate::tr_format!("msg.0d4eb1884565f218", encoding = encoding),
            Self::Encoding(encoding) => {
                crate::tr_format!("msg.b3ca6f3dbda88fce", encoding = encoding)
            }
            Self::Message(kind) => crate::tr_format!("msg.3ee0dd4b3a8decdf", kind = kind),
            Self::Clipboard(error) => crate::tr_format!("msg.5d32fd0d3f39f3e4", error = error),
            Self::Write(error) => crate::tr_format!("msg.78e145e89d8ff64b", error = error),
            Self::TightMethod(method) => crate::tr_format!("msg.d329eb9a67a3eaa1", method = method),
            Self::TightFilter(filter) => crate::tr_format!("msg.d2bf3a783eaad9af", filter = filter),
        };
        f.write_str(&text)
    }
}
impl std::error::Error for RfbFailure {}

fn send_failure(send: &mpsc::SyncSender<Event>, error: anyhow::Error) {
    let error = Arc::new(error);
    let original = format!("{error:#}");
    let _ = send.try_send(Event::ErrorDetail {
        original: original.clone(),
        error,
    });
    let _ = send.try_send(Event::Error(original));
    crate::ui_widgets::wake_ui();
}

pub(crate) fn classify_error(error: &anyhow::Error) -> quasar_base::connection_errors::FailureCategory {
    use quasar_base::connection_errors::FailureCategory;
    for cause in error.chain() {
        if let Some(failure) = cause.downcast_ref::<RfbFailure>() {
            match failure {
                RfbFailure::Authentication(_) | RfbFailure::Rejected(_) => {
                    return FailureCategory::AuthInvalidCredentials;
                }
                RfbFailure::SecurityType(_)
                | RfbFailure::Methods(_)
                | RfbFailure::Version(_, _)
                | RfbFailure::Subtypes(_)
                | RfbFailure::Subtype(_) => {
                    return FailureCategory::ProtocolModeMismatch;
                }
                RfbFailure::Write(io_err) => {
                    return if io_err.kind() == std::io::ErrorKind::TimedOut {
                        FailureCategory::DeadPeerTimeout
                    } else {
                        FailureCategory::TransientNetwork
                    };
                }
                _ => {}
            }
        }
        if let Some(text) = cause.downcast_ref::<RfbText>() {
            match text.0 {
                "msg.efdfb28539c04e04" => return FailureCategory::UserCancelled,
                "msg.aa3d096bcc31c8a3" | "msg.db9fa50fc7be46ef" => {
                    return FailureCategory::ProtocolModeMismatch;
                }
                _ => {}
            }
        }
        if let Some(tls_err) = cause.downcast_ref::<rustls::Error>() {
            if matches!(tls_err, rustls::Error::InvalidCertificate(_)) {
                return FailureCategory::TlsCertificateUntrusted;
            }
        }
        if let Some(io_err) = cause.downcast_ref::<std::io::Error>() {
            if io_err.kind() == std::io::ErrorKind::TimedOut {
                return FailureCategory::DeadPeerTimeout;
            }
            if matches!(
                io_err.kind(),
                std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::BrokenPipe
                    | std::io::ErrorKind::UnexpectedEof
                    | std::io::ErrorKind::ConnectionRefused
                    | std::io::ErrorKind::NotConnected
            ) {
                return FailureCategory::TransientNetwork;
            }
        }
    }
    let lower = format!("{error:#}").to_ascii_lowercase();
    if lower.contains("unexpected eof")
        || lower.contains("connection reset")
        || lower.contains("broken pipe")
    {
        return FailureCategory::TransientNetwork;
    }
    if lower.contains("timed out") || lower.contains("timeout") || lower.contains("keepalive") {
        return FailureCategory::DeadPeerTimeout;
    }
    if lower.contains("invalidcertificate")
        || lower.contains("badcertificate")
        || lower.contains("unknownissuer")
        || lower.contains("certificate")
        || lower.contains("сертификат")
    {
        return FailureCategory::TlsCertificateUntrusted;
    }
    if lower.contains("authentication")
        || lower.contains("аутентификац")
        || lower.contains("permission denied")
        || lower.contains("access denied")
    {
        return FailureCategory::AuthInvalidCredentials;
    }
    FailureCategory::TransientNetwork
}

pub(crate) fn is_nonfatal_error(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<RfbFailure>()
            .is_some_and(|failure| matches!(failure, RfbFailure::Clipboard(_)))
            || cause
                .downcast_ref::<RfbText>()
                .is_some_and(|text| text.0 == "msg.2b080663c66f4176")
    })
}

#[derive(Default)]
struct FrameSlot {
    in_channel: bool,
    pending: Option<(u16, u16, Vec<u8>)>,
    recycle: Option<Vec<u8>>,
    dirty_region: Option<RgbaRegion>,
    dirty_dimensions: (u16, u16),
}

struct CursorUpdate {
    width: u16,
    height: u16,
    x: u16,
    y: u16,
    rgba: Vec<u8>,
}

#[derive(Default)]
struct CursorSlot {
    in_channel: bool,
    pending: Option<CursorUpdate>,
}

fn union_region(existing: Option<RgbaRegion>, next: RgbaRegion) -> RgbaRegion {
    match existing {
        Some(prev) => RgbaRegion {
            left: prev.left.min(next.left),
            top: prev.top.min(next.top),
            right: prev.right.max(next.right),
            bottom: prev.bottom.max(next.bottom),
        },
        None => next,
    }
}

fn copy_pixels_fallible(pixels: &[u8], reuse: Option<Vec<u8>>) -> Result<Vec<u8>> {
    if let Some(mut buf) = reuse {
        if buf.capacity() >= pixels.len() {
            buf.clear();
            buf.extend_from_slice(pixels);
            return Ok(buf);
        }
    }
    let mut buf = Vec::new();
    buf.try_reserve_exact(pixels.len())
        .context(RfbText("msg.6d6bc46683b051c9"))?;
    buf.extend_from_slice(pixels);
    Ok(buf)
}

fn publish_frame(
    frame: &Framebuffer,
    send: &SyncSender<Event>,
    frame_slot: &Mutex<FrameSlot>,
    paused: &AtomicBool,
    dirty_region: Option<RgbaRegion>,
) -> Result<bool> {
    let reuse = {
        let mut slot = frame_slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if slot.in_channel {
            slot.pending
                .take()
                .map(|(_, _, pixels)| pixels)
                .or_else(|| slot.recycle.take())
        } else {
            slot.recycle.take()
        }
    };
    let rgba = copy_pixels_fallible(&frame.pixels, reuse)?;
    let mut slot = frame_slot
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let full = RgbaRegion {
        left: 0,
        top: 0,
        right: frame.width,
        bottom: frame.height,
    };
    if slot.dirty_dimensions != (frame.width, frame.height) {
        slot.dirty_dimensions = (frame.width, frame.height);
        slot.dirty_region = Some(full);
    } else {
        let next = dirty_region.unwrap_or(full);
        slot.dirty_region = Some(union_region(slot.dirty_region, next));
    }
    if !slot.in_channel {
        match send.try_send(Event::Frame {
            width: frame.width,
            height: frame.height,
            rgba,
        }) {
            Ok(()) => {
                slot.in_channel = true;
            }
            Err(mpsc::TrySendError::Full(Event::Frame {
                width,
                height,
                rgba,
            })) => {
                slot.pending = Some((width, height, rgba));
            }
            Err(mpsc::TrySendError::Full(_)) => {}
            Err(mpsc::TrySendError::Disconnected(_)) => return Ok(false),
        }
    } else if let Some((_, _, old)) = slot.pending.replace((frame.width, frame.height, rgba)) {
        if old.capacity() == frame.pixels.len() {
            slot.recycle = Some(old);
        }
    }
    drop(slot);
    if !paused.load(Ordering::Acquire) {
        crate::ui_widgets::wake_ui();
    }
    Ok(true)
}

fn publish_cursor(
    update: CursorUpdate,
    send: &SyncSender<Event>,
    cursor_slot: &Mutex<CursorSlot>,
) {
    let mut slot = cursor_slot
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !slot.in_channel {
        match send.try_send(Event::Cursor {
            width: update.width,
            height: update.height,
            x: update.x,
            y: update.y,
            rgba: update.rgba,
        }) {
            Ok(()) => {
                slot.in_channel = true;
            }
            Err(mpsc::TrySendError::Full(Event::Cursor {
                width,
                height,
                x,
                y,
                rgba,
            })) => {
                slot.pending = Some(CursorUpdate {
                    width,
                    height,
                    x,
                    y,
                    rgba,
                });
            }
            Err(_) => {}
        }
    } else {
        slot.pending = Some(update);
    }
    drop(slot);
    crate::ui_widgets::wake_ui();
}
const AUTH_VNC_LABEL: &str = "VNC Authentication";
const AUTH_TLS_VNC_LABEL: &str = "VeNCrypt X.509 · VNC Authentication";
const AUTH_TLS_NONE_LABEL: &str = "VeNCrypt X.509 · без пароля";
const AUTH_TLS_PLAIN_LABEL: &str = "VeNCrypt X.509 · логин и пароль";
use zeroize::Zeroizing;

const MAX_PIXELS: usize = 64 * 1024 * 1024;
const MAX_TEXT: usize = 4 * 1024 * 1024;
const MAX_CONTROL_REPLIES: usize = 128;
const HEARTBEAT_IDLE_INTERVAL: Duration = Duration::from_secs(15);
const HEARTBEAT_DEAD_PEER_TIMEOUT: Duration = Duration::from_secs(15);
const READ_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VncLinkMetrics {
    pub rtt_ms: Option<u32>,
    pub bytes_per_sec: u64,
}

type Outbound = crossbeam_channel::Sender<OutboundMessage>;
enum OutboundMessage {
    Bytes(Zeroizing<Vec<u8>>),
    Clipboard(Zeroizing<String>),
    SetPaused(bool),
    SetJpegQuality(Option<u8>),
}

pub(super) enum ControlReply {
    Bytes(Zeroizing<Vec<u8>>),
    ClipboardControl(clipboard::Control),
    UpdateRequest {
        width: u16,
        height: u16,
        incremental: bool,
    },
    Heartbeat {
        width: u16,
        height: u16,
    },
}

#[derive(Clone)]
pub(super) struct ControlOutbound {
    queue: Arc<Mutex<VecDeque<ControlReply>>>,
    wake: crossbeam_channel::Sender<()>,
}

pub(super) struct ControlInbound {
    queue: Arc<Mutex<VecDeque<ControlReply>>>,
    wake: crossbeam_channel::Receiver<()>,
}

impl ControlOutbound {
    pub(super) fn new() -> (Self, ControlInbound) {
        let queue = Arc::new(Mutex::new(VecDeque::new()));
        let (wake_tx, wake_rx) = crossbeam_channel::bounded(1);
        (
            Self {
                queue: queue.clone(),
                wake: wake_tx,
            },
            ControlInbound {
                queue,
                wake: wake_rx,
            },
        )
    }

    pub(super) fn push(&self, reply: ControlReply) {
        let mut queue = self
            .queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match &reply {
            ControlReply::UpdateRequest {
                width,
                height,
                incremental,
            } => {
                let (w, h, inc) = (*width, *height, *incremental);
                let mut replaced = false;
                for existing in queue.iter_mut() {
                    if let ControlReply::UpdateRequest {
                        incremental: prev_inc,
                        ..
                    } = existing
                    {
                        *existing = ControlReply::UpdateRequest {
                            width: w,
                            height: h,
                            incremental: *prev_inc && inc,
                        };
                        replaced = true;
                        break;
                    }
                }
                if !replaced {
                    if queue.len() >= MAX_CONTROL_REPLIES {
                        let _ = queue.pop_front();
                    }
                    queue.push_back(reply);
                }
            }
            ControlReply::Heartbeat { .. } => {
                if !queue
                    .iter()
                    .any(|existing| matches!(existing, ControlReply::Heartbeat { .. }))
                {
                    if queue.len() >= MAX_CONTROL_REPLIES {
                        let _ = queue.pop_front();
                    }
                    queue.push_back(reply);
                }
            }
            _ => {
                if queue.len() >= MAX_CONTROL_REPLIES {
                    let _ = queue.pop_front();
                }
                queue.push_back(reply);
            }
        }
        drop(queue);
        let _ = self.wake.try_send(());
    }
}

impl ControlInbound {
    pub(super) fn try_pop(&self) -> Option<ControlReply> {
        self.queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pop_front()
    }

    pub(super) fn wake_rx(&self) -> &crossbeam_channel::Receiver<()> {
        &self.wake
    }
}
#[path = "rfb_clipboard.rs"]
mod clipboard;
#[path = "rfb_tight.rs"]
mod tight;
#[path = "vnc_tls.rs"]
pub(crate) mod vnc_tls;
pub use vnc_tls::{Request as CertificateRequest, Trust as CertificateTrust};

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TlsPolicy {
    Auto,
    Required,
    Disabled,
}

pub struct Options {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub shared: bool,
    pub jpeg_quality: Option<u8>,
    pub tls: TlsPolicy,
    pub ssh: Option<crate::session::Session>,
    pub agent_socket: Option<std::path::PathBuf>,
}

pub enum Event {
    Ssh(crate::sftp::Event),
    Connected {
        name: String,
        width: u16,
        height: u16,
        authentication: &'static str,
        encrypted: bool,
    },
    Frame {
        width: u16,
        height: u16,
        rgba: Vec<u8>,
    },
    Cursor {
        width: u16,
        height: u16,
        x: u16,
        y: u16,
        rgba: Vec<u8>,
    },
    Clipboard(String),
    Bell,
    ErrorDetail {
        original: String,
        error: Arc<anyhow::Error>,
    },
    Error(String),
    Disconnected,
}

pub struct Connection {
    pub events: Receiver<Event>,
    pub certificates: Receiver<CertificateRequest>,
    outbound: Outbound,
    stop: Arc<AtomicBool>,
    socket: Arc<Mutex<Option<TcpStream>>>,
    clipboard_utf8: Arc<AtomicBool>,
    clipboard_pending: Arc<AtomicBool>,
    frame_slot: Arc<Mutex<FrameSlot>>,
    cursor_slot: Arc<Mutex<CursorSlot>>,
    paused: Arc<AtomicBool>,
    #[allow(dead_code)]
    update_stopped: Arc<AtomicBool>,
    metrics: Arc<Mutex<VncLinkMetrics>>,
    last_traffic: Arc<Mutex<Option<Instant>>>,
    #[allow(dead_code)]
    dimensions: Arc<Mutex<(u16, u16)>>,
    last_request_sent: Arc<Mutex<Option<Instant>>>,
}

impl Connection {
    

    pub(crate) fn take_latest_frame(
        &self,
        saw_channel_frame: bool,
    ) -> Option<(u16, u16, Vec<u8>)> {
        let mut slot = self
            .frame_slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if saw_channel_frame {
            slot.in_channel = false;
        }
        slot.pending.take()
    }

    pub(crate) fn take_dirty_region(&self) -> Option<RgbaRegion> {
        let mut slot = self
            .frame_slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        slot.dirty_region.take()
    }

    pub(crate) fn take_latest_cursor(
        &self,
        saw_channel_cursor: bool,
    ) -> Option<(u16, u16, u16, u16, Vec<u8>)> {
        let mut slot = self
            .cursor_slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if saw_channel_cursor {
            slot.in_channel = false;
        }
        slot.pending
            .take()
            .map(|c| (c.width, c.height, c.x, c.y, c.rgba))
    }

    pub(crate) fn recycle_frame(&self, pixels: Vec<u8>) {
        let mut slot = self
            .frame_slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        slot.recycle = Some(pixels);
    }

    pub fn start(options: Options, password: Zeroizing<String>) -> Self {
        let (send, events) = mpsc::sync_channel(256);
        let (cert_out, certificates) = mpsc::sync_channel(4);
        let certificate_sender = if options.tls == TlsPolicy::Disabled {
            cert_out
        } else {
            let (raw_cert_tx, raw_cert_rx) = mpsc::sync_channel(4);
            let _ = thread::Builder::new()
                .name("codebase-vnc-cert-events".into())
                .spawn(move || {
                    while let Ok(request) = raw_cert_rx.recv() {
                        if cert_out.send(request).is_err() {
                            break;
                        }
                        crate::ui_widgets::wake_ui();
                    }
                });
            raw_cert_tx
        };
        let (outbound, receive) = crossbeam_channel::bounded::<OutboundMessage>(256);
        let (control_out, control_in) = ControlOutbound::new();
        let stop = Arc::new(AtomicBool::new(false));
        let socket = Arc::new(Mutex::new(None));
        let clipboard_utf8 = Arc::new(AtomicBool::new(false));
        let thread_clipboard = clipboard_utf8.clone();
        let clipboard_pending = Arc::new(AtomicBool::new(false));
        let thread_clipboard_pending = clipboard_pending.clone();
        let frame_slot = Arc::new(Mutex::new(FrameSlot::default()));
        let thread_frame_slot = frame_slot.clone();
        let cursor_slot = Arc::new(Mutex::new(CursorSlot::default()));
        let thread_cursor_slot = cursor_slot.clone();
        let paused = Arc::new(AtomicBool::new(false));
        let thread_paused = paused.clone();
        let update_stopped = Arc::new(AtomicBool::new(false));
        let thread_update_stopped = update_stopped.clone();
        let metrics = Arc::new(Mutex::new(VncLinkMetrics::default()));
        let thread_metrics = metrics.clone();
        let last_traffic = Arc::new(Mutex::new(None));
        let thread_last_traffic = last_traffic.clone();
        let dimensions = Arc::new(Mutex::new((0u16, 0u16)));
        let thread_dimensions = dimensions.clone();
        let last_request_sent = Arc::new(Mutex::new(None));
        let thread_last_request = last_request_sent.clone();
        let thread_stop = stop.clone();
        let thread_socket = socket.clone();
        let thread_control = control_out.clone();
        thread::spawn(move || {
            let result = (|| -> Result<()> {
                let (host, port) = (options.host.clone(), options.port);
                if host.is_empty() || host.chars().any(char::is_whitespace) || port == 0 {
                    bail!(RfbText("msg.14cc770757ec6e7d"));
                }
                let (mut transport, _ssh_forward) = if let Some(profile) = options.ssh.clone() {
                    let (ssh_send, ssh_receive) = mpsc::channel();
                    let ssh_events = send.clone();
                    thread::Builder::new()
                        .name("codebase-vnc-ssh-events".into())
                        .spawn(move || {
                            while let Ok(event) = ssh_receive.recv() {
                                if ssh_events.send(Event::Ssh(event)).is_err() {
                                    break;
                                }
                                crate::ui_widgets::wake_ui();
                            }
                        })?;
                    let forward = crate::sftp::forward(
                        &profile,
                        &host,
                        port,
                        &crate::sftp::EventSender::new(ssh_send),
                        &thread_stop,
                        &thread_socket,
                        options.agent_socket.as_deref(),
                    )
                    .context(RfbText("msg.21a27ef4e52d1b57"))?;
                    (forward.stream.try_clone()?, Some(forward))
                } else {
                    if thread_stop.load(Ordering::Relaxed) {
                        bail!(RfbText("msg.efdfb28539c04e04"));
                    }
                    (
                        crate::network_proxy::connect(&host, port, Duration::from_secs(10))
                            .context(RfbText("msg.46abb1c11744b150"))?,
                        None,
                    )
                };
                *thread_socket
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) =
                    Some(transport.try_clone()?);
                if thread_stop.load(Ordering::Relaxed) {
                    bail!(RfbText("msg.efdfb28539c04e04"));
                }
                if options.ssh.is_some() {
                    transport.set_nodelay(true)?;
                } else {
                    let _ = quasar_base::net_keepalive::configure_persistent_socket(
                        &transport,
                        quasar_base::net_keepalive::DEFAULT_KEEPALIVE_SECS,
                    );
                }
                transport.set_read_timeout(Some(Duration::from_secs(15)))?;
                transport.set_write_timeout(Some(Duration::from_secs(15)))?;
                let negotiated =
                    negotiate(&mut transport, &options, &certificate_sender, &thread_stop)?;
                let report = {
                    let send = send.clone();
                    move |message: String| {
                        let _ = send.try_send(Event::Error(message));
                        crate::ui_widgets::wake_ui();
                    }
                };
                let encrypted = negotiated.tls.is_some();
                let mut stream = if let Some(setup) = negotiated.tls.clone() {
                    let tunnel = vnc_tls::connect(transport, setup, thread_stop.clone(), report)
                        .context(RfbText("msg.fb2dd06df553f25d"))?;
                    *thread_socket
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) =
                        Some(tunnel.client.try_clone()?);
                    tunnel.client
                } else {
                    transport
                };
                stream.set_read_timeout(Some(Duration::from_secs(15)))?;
                stream.set_write_timeout(Some(Duration::from_secs(15)))?;
                let (frame, name, authentication) = finish(
                    &mut stream,
                    &negotiated,
                    options.shared,
                    options.jpeg_quality,
                    password.as_str(),
                    &options.username,
                )?;
                drop(password);
                *thread_dimensions
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) =
                    (frame.width, frame.height);
                send.send(Event::Connected {
                    name,
                    width: frame.width,
                    height: frame.height,
                    authentication,
                    encrypted,
                })?;
                crate::ui_widgets::wake_ui();
                stream.set_read_timeout(Some(READ_TIMEOUT))?;
                let mut writer = stream.try_clone()?;
                let writer_stop = thread_stop.clone();
                let writer_send = send.clone();
                let writer_dimensions = thread_dimensions.clone();
                let writer_update_stopped = thread_update_stopped.clone();
                thread::spawn(move || {
                    let mut clipboard = clipboard::Writer::new(thread_clipboard.clone());
                    let mut was_paused = false;
                    let write_packets = |writer: &mut TcpStream,
                                         packets: Vec<Zeroizing<Vec<u8>>>,
                                         writer_send: &SyncSender<Event>|
                     -> bool {
                        for bytes in packets {
                            if let Err(error) = writer.write_all(&bytes) {
                                let _ = writer.shutdown(Shutdown::Both);
                                send_failure(writer_send, RfbFailure::Write(error).into());
                                return false;
                            }
                        }
                        true
                    };
                    'writer: while !writer_stop.load(Ordering::Relaxed) {
                        while let Some(reply) = control_in.try_pop() {
                            let packets = match reply {
                                ControlReply::Bytes(bytes) => Ok(vec![bytes]),
                                ControlReply::ClipboardControl(control) => {
                                    clipboard.control(control)
                                }
                                ControlReply::UpdateRequest {
                                    width,
                                    height,
                                    incremental,
                                } => Ok(vec![Zeroizing::new(update_request(
                                    width,
                                    height,
                                    incremental,
                                ))]),
                                ControlReply::Heartbeat { width, height } => Ok(vec![
                                    Zeroizing::new(update_request(width, height, true)),
                                ]),
                            };
                            match packets {
                                Ok(packets) => {
                                    if !write_packets(&mut writer, packets, &writer_send) {
                                        break 'writer;
                                    }
                                }
                                Err(error) => {
                                    send_failure(
                                        &writer_send,
                                        RfbFailure::Clipboard(error).into(),
                                    );
                                }
                            }
                        }
                        if writer_stop.load(Ordering::Relaxed) {
                            break;
                        }
                        let received_user: Option<OutboundMessage>;
                        crossbeam_channel::select! {
                            recv(control_in.wake_rx()) -> _ => {
                                continue 'writer;
                            }
                            recv(receive) -> msg => {
                                match msg {
                                    Ok(message) => received_user = Some(message),
                                    Err(_) => break 'writer,
                                }
                            }
                            default(Duration::from_millis(200)) => {
                                continue 'writer;
                            }
                        }
                        if let Some(message) = received_user {
                            let clipboard_offer =
                                matches!(&message, OutboundMessage::Clipboard(_));
                            let packets = match message {
                                OutboundMessage::Bytes(bytes) => Ok(vec![bytes]),
                                OutboundMessage::Clipboard(text) => clipboard.offer(text),
                                OutboundMessage::SetPaused(is_paused) => {
                                    let prev_paused = was_paused;
                                    was_paused = is_paused;
                                    if !is_paused {
                                        let stopped =
                                            writer_update_stopped.swap(false, Ordering::SeqCst);
                                        if prev_paused || stopped {
                                            let (w, h) = *writer_dimensions
                                                .lock()
                                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                                            if w > 0 && h > 0 {
                                                Ok(vec![Zeroizing::new(update_request(
                                                    w, h, true,
                                                ))])
                                            } else {
                                                Ok(Vec::new())
                                            }
                                        } else {
                                            Ok(Vec::new())
                                        }
                                    } else {
                                        Ok(Vec::new())
                                    }
                                }
                                OutboundMessage::SetJpegQuality(quality) => {
                                    Ok(vec![Zeroizing::new(set_encodings_packet(quality))])
                                }
                            };
                            let packets = match packets {
                                Ok(packets) => packets,
                                Err(error) => {
                                    if clipboard_offer {
                                        thread_clipboard_pending
                                            .store(false, Ordering::Release);
                                    }
                                    send_failure(
                                        &writer_send,
                                        RfbFailure::Clipboard(error).into(),
                                    );
                                    continue;
                                }
                            };
                            if !write_packets(&mut writer, packets, &writer_send) {
                                break 'writer;
                            }
                            if clipboard_offer {
                                thread_clipboard_pending.store(false, Ordering::Release);
                            }
                        }
                    }
                    thread_clipboard.store(false, Ordering::Release);
                    thread_clipboard_pending.store(false, Ordering::Release);
                });
                *thread_last_request
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Instant::now());
                thread_control.push(ControlReply::UpdateRequest {
                    width: frame.width,
                    height: frame.height,
                    incremental: false,
                });
                read_messages(
                    &mut stream,
                    frame,
                    &send,
                    &thread_control,
                    &thread_stop,
                    true,
                    &thread_frame_slot,
                    &thread_cursor_slot,
                    &thread_paused,
                    &thread_update_stopped,
                    &thread_metrics,
                    &thread_last_traffic,
                    &thread_dimensions,
                    &thread_last_request,
                )
            })();
            let stopped_by_caller = thread_stop.swap(true, Ordering::AcqRel);
            {
                let socket = thread_socket
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if let Some(socket) = socket.as_ref() {
                    let _ = socket.shutdown(Shutdown::Both);
                }
            }
            if !stopped_by_caller {
                if let Err(error) = result {
                    send_failure(&send, error);
                }
            }
            let _ = send.try_send(Event::Disconnected);
            crate::ui_widgets::wake_ui();
        });
        Self {
            events,
            certificates,
            outbound,
            stop,
            socket,
            clipboard_utf8,
            clipboard_pending,
            frame_slot,
            cursor_slot,
            paused,
            update_stopped,
            metrics,
            last_traffic,
            dimensions,
            last_request_sent,
        }
    }

    pub fn set_paused(&self, paused: bool) -> Result<()> {
        self.outbound
            .try_send(OutboundMessage::SetPaused(paused))
            .map_err(|_| anyhow::anyhow!(RfbText("msg.2b080663c66f4176")))?;
        self.paused.store(paused, Ordering::SeqCst);
        Ok(())
    }

    pub fn set_jpeg_quality(&self, quality: Option<u8>) -> Result<()> {
        self.outbound
            .try_send(OutboundMessage::SetJpegQuality(quality.map(|q| q.min(9))))
            .map_err(|_| anyhow::anyhow!(RfbText("msg.2b080663c66f4176")))
    }

    pub fn link_metrics(&self) -> VncLinkMetrics {
        let mut snapshot = *self
            .metrics
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let idle = (*self
            .last_traffic
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner))
        .is_some_and(|at| at.elapsed() > Duration::from_secs(2));
        if idle {
            snapshot.bytes_per_sec = 0;
        }
        snapshot
    }

    fn send(&self, bytes: Vec<u8>) -> Result<()> {
        self.outbound
            .try_send(OutboundMessage::Bytes(Zeroizing::new(bytes)))
            .map_err(|_| anyhow::anyhow!(RfbText("msg.2b080663c66f4176")))
    }

    pub fn key(&self, symbol: u32, down: bool) -> Result<()> {
        self.keys(&[(symbol, down)])
    }

    pub fn keys(&self, events: &[(u32, bool)]) -> Result<()> {
        let mut bytes = Vec::with_capacity(8 * events.len());
        for &(symbol, down) in events {
            bytes.extend([4, u8::from(down), 0, 0]);
            bytes.extend(symbol.to_be_bytes());
        }
        self.send(bytes)
    }

    pub fn pointer(&self, x: u16, y: u16, buttons: u8) -> Result<()> {
        let mut bytes = vec![5, buttons];
        bytes.extend(x.to_be_bytes());
        bytes.extend(y.to_be_bytes());
        self.send(bytes)
    }

    pub fn clipboard(&self, text: &str) -> Result<()> {
        clipboard::validate(text, self.utf8_clipboard())?;
        if self.clipboard_pending.swap(true, Ordering::AcqRel) {
            bail!(RfbText("msg.2c14f30778077aac"));
        }
        match self
            .outbound
            .try_send(OutboundMessage::Clipboard(Zeroizing::new(text.to_owned())))
        {
            Ok(()) => Ok(()),
            Err(_) => {
                self.clipboard_pending.store(false, Ordering::Release);
                bail!(RfbText("msg.c84332f67bddd034"))
            }
        }
    }

    pub fn utf8_clipboard(&self) -> bool {
        self.clipboard_utf8.load(Ordering::Acquire)
    }

    pub fn refresh(&self, width: u16, height: u16) -> Result<()> {
        let prev = self
            .last_request_sent
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .replace(Instant::now());
        if let Err(err) = self.send(update_request(width, height, false)) {
            *self
                .last_request_sent
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = prev;
            return Err(err);
        }
        Ok(())
    }

    pub fn type_text(&self, text: &str) -> Result<()> {
        if text.len() > 64 * 1024 {
            bail!(RfbText("msg.61053eb520bfd44a"));
        }
        let mut message = Vec::new();
        for symbol in text_symbols(text) {
            for down in [1, 0] {
                message.extend([4, down, 0, 0]);
                message.extend(symbol.to_be_bytes());
            }
        }
        if message.is_empty() {
            return Ok(());
        }
        self.send(message)
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let socket = self
            .socket
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(socket) = socket.as_ref() {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }
}

fn read<const N: usize>(stream: &mut impl Read) -> Result<[u8; N]> {
    let mut bytes = [0; N];
    stream.read_exact(&mut bytes)?;
    Ok(bytes)
}
fn byte(stream: &mut impl Read) -> Result<u8> {
    Ok(read::<1>(stream)?[0])
}
fn word(stream: &mut impl Read) -> Result<u16> {
    Ok(u16::from_be_bytes(read(stream)?))
}
fn long(stream: &mut impl Read) -> Result<u32> {
    Ok(u32::from_be_bytes(read(stream)?))
}

fn text(stream: &mut impl Read) -> Result<Vec<u8>> {
    let length = long(stream)? as usize;
    if length > MAX_TEXT {
        bail!(RfbText("msg.5429a6f7f78e3b68"));
    }
    let mut bytes = vec![0; length];
    stream.read_exact(&mut bytes)?;
    Ok(bytes)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Auth {
    None,
    Vnc,
    Plain,
}

struct Negotiated {
    auth: Auth,
    minor: u8,
    label: &'static str,
    tls: Option<vnc_tls::Setup>,
}

fn parse_rfb_version(version: &[u8; 12]) -> Result<u8> {
    if &version[..4] != b"RFB " || version[7] != b'.' || version[11] != b'\n' {
        bail!(RfbText("msg.37fa5abc3bb70076"));
    }
    if !version[4..7].iter().all(|b| b.is_ascii_digit())
        || !version[8..11].iter().all(|b| b.is_ascii_digit())
    {
        bail!(RfbText("msg.37fa5abc3bb70076"));
    }
    let major: u16 = std::str::from_utf8(&version[4..7])
        .ok()
        .and_then(|s| s.parse().ok())
        .context(RfbText("msg.37fa5abc3bb70076"))?;
    let minor: u16 = std::str::from_utf8(&version[8..11])
        .ok()
        .and_then(|s| s.parse().ok())
        .context(RfbText("msg.37fa5abc3bb70076"))?;
    if major < 3 || (major == 3 && minor < 3) {
        bail!(RfbText("msg.37fa5abc3bb70076"));
    }
    Ok(if major > 3 || minor >= 8 {
        8
    } else if minor == 7 {
        7
    } else {
        3
    })
}

fn negotiate(
    stream: &mut TcpStream,
    options: &Options,
    certificates: &SyncSender<CertificateRequest>,
    stop: &AtomicBool,
) -> Result<Negotiated> {
    let version = read::<12>(stream)?;
    let minor = parse_rfb_version(&version)?;
    stream.write_all(match minor {
        8 => b"RFB 003.008\n",
        7 => b"RFB 003.007\n",
        _ => b"RFB 003.003\n",
    })?;
    if minor == 3 {
        let method = long(stream)?;
        if method == 0 {
            bail!(RfbFailure::Rejected(
                String::from_utf8_lossy(&text(stream)?).into_owned()
            ));
        }
        if method == 19 && options.tls != TlsPolicy::Disabled {
            return vencrypt(stream, options, minor, certificates, stop);
        }
        if options.tls == TlsPolicy::Required {
            bail!(RfbText("msg.aa3d096bcc31c8a3"));
        }
        return Ok(match method {
            1 => Negotiated {
                auth: Auth::None,
                minor,
                label: AUTH_NONE_LABEL,
                tls: None,
            },
            2 => Negotiated {
                auth: Auth::Vnc,
                minor,
                label: AUTH_VNC_LABEL,
                tls: None,
            },
            _ => bail!(RfbFailure::SecurityType(method)),
        });
    }
    let count = byte(stream)? as usize;
    if count == 0 {
        bail!(RfbFailure::Rejected(
            String::from_utf8_lossy(&text(stream)?).into_owned()
        ));
    }
    let mut methods = vec![0; count];
    stream.read_exact(&mut methods)?;
    if methods.contains(&19) && options.tls != TlsPolicy::Disabled {
        stream.write_all(&[19])?;
        return vencrypt(stream, options, minor, certificates, stop);
    }
    if options.tls == TlsPolicy::Required {
        bail!(RfbText("msg.aa3d096bcc31c8a3"));
    }
    let chosen = if methods.contains(&2) {
        2
    } else if methods.contains(&1) {
        1
    } else {
        bail!(RfbFailure::Methods(methods))
    };
    stream.write_all(&[chosen])?;
    Ok(Negotiated {
        auth: if chosen == 2 { Auth::Vnc } else { Auth::None },
        minor,
        label: if chosen == 2 {
            AUTH_VNC_LABEL
        } else {
            AUTH_NONE_LABEL
        },
        tls: None,
    })
}

fn select_vencrypt_subtype(subtypes: &[u32], username: &str) -> Result<(u32, Auth, &'static str)> {
    if !username.is_empty() && subtypes.contains(&262) {
        Ok((262u32, Auth::Plain, AUTH_TLS_PLAIN_LABEL))
    } else if subtypes.contains(&261) {
        Ok((261, Auth::Vnc, AUTH_TLS_VNC_LABEL))
    } else if subtypes.contains(&260) {
        Ok((260, Auth::None, AUTH_TLS_NONE_LABEL))
    } else if subtypes.iter().any(|subtype| (257..=259).contains(subtype)) {
        bail!(RfbText("msg.db9fa50fc7be46ef"));
    } else {
        bail!(RfbFailure::Subtypes(subtypes.to_vec()));
    }
}

fn encode_plain_auth(username: &str, password: &str) -> Result<Zeroizing<Vec<u8>>> {
    const MAX_PLAIN_FIELD: usize = 64 * 1024;
    if username.len() > MAX_PLAIN_FIELD || password.len() > MAX_PLAIN_FIELD {
        bail!(RfbText("msg.5429a6f7f78e3b68"));
    }
    let user_len = u32::try_from(username.len())
        .map_err(|_| anyhow::anyhow!(RfbText("msg.5429a6f7f78e3b68")))?;
    let pass_len = u32::try_from(password.len())
        .map_err(|_| anyhow::anyhow!(RfbText("msg.5429a6f7f78e3b68")))?;
    let mut message = Zeroizing::new(Vec::with_capacity(8 + username.len() + password.len()));
    message.extend(user_len.to_be_bytes());
    message.extend(pass_len.to_be_bytes());
    message.extend_from_slice(username.as_bytes());
    message.extend_from_slice(password.as_bytes());
    Ok(message)
}

fn vencrypt(
    stream: &mut TcpStream,
    options: &Options,
    minor: u8,
    certificates: &SyncSender<CertificateRequest>,
    stop: &AtomicBool,
) -> Result<Negotiated> {
    let major = byte(stream)?;
    let version = byte(stream)?;
    if major != 0 || version != 2 {
        bail!(RfbFailure::Version(major, version));
    }
    stream.write_all(&[0, 2])?;
    if byte(stream)? != 0 {
        bail!(RfbText("msg.a784f019ae8210c7"));
    }
    let count = byte(stream)? as usize;
    if count == 0 {
        bail!(RfbText("msg.2a09a0bf76b2b370"));
    }
    let mut raw = vec![0u8; count * 4];
    stream.read_exact(&mut raw)?;
    let subtypes: Vec<u32> = raw
        .chunks_exact(4)
        .map(|chunk| u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
        .collect();
    let (subtype, auth, label) = select_vencrypt_subtype(&subtypes, &options.username)?;
    stream.write_all(&subtype.to_be_bytes())?;
    if byte(stream)? == 0 {
        bail!(RfbFailure::Subtype(subtype));
    }
    if stop.load(Ordering::Relaxed) {
        bail!(RfbText("msg.efdfb28539c04e04"));
    }
    let server_name = options
        .host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(&options.host)
        .to_owned();
    let base_endpoint = if server_name.contains(':') {
        format!("[{server_name}]:{}", options.port)
    } else {
        format!("{server_name}:{}", options.port)
    };
    let endpoint = if let Some(ssh) = &options.ssh {
        format!(
            "{base_endpoint} (SSH {}@{}:{})",
            ssh.user, ssh.host, ssh.port
        )
    } else {
        base_endpoint
    };
    let pin_key = vnc_tls::pin_key(&options.host, options.port, options.ssh.as_ref());
    Ok(Negotiated {
        auth,
        minor,
        label,
        tls: Some(vnc_tls::Setup {
            server_name,
            endpoint,
            pin_key,
            requests: certificates.clone(),
        }),
    })
}

fn finish(
    stream: &mut TcpStream,
    negotiated: &Negotiated,
    shared: bool,
    jpeg_quality: Option<u8>,
    password: &str,
    username: &str,
) -> Result<(Framebuffer, String, &'static str)> {
    match negotiated.auth {
        Auth::Vnc => {
            let mut key = Zeroizing::new([0u8; 8]);
            for (out, input) in key.iter_mut().zip(password.as_bytes().iter().take(8)) {
                *out = input.reverse_bits();
            }
            let cipher = Des::new_from_slice(&key[..])
                .map_err(|_| anyhow::anyhow!(RfbText("msg.04930f7feeee984f")))?;
            let mut challenge = Zeroizing::new(read::<16>(stream)?);
            for block in challenge.chunks_exact_mut(8) {
                cipher.encrypt_block(GenericArray::from_mut_slice(block));
            }
            stream.write_all(&challenge[..])?;
        }
        Auth::Plain => {
            let message = encode_plain_auth(username, password)?;
            stream.write_all(&message)?;
        }
        Auth::None => {}
    }
    if negotiated.tls.is_some() || negotiated.auth != Auth::None || negotiated.minor == 8 {
        if long(stream)? != 0 {
            let reason = if negotiated.minor == 8 {
                Some(String::from_utf8_lossy(&text(stream)?).into_owned())
            } else {
                None
            };
            bail!(RfbFailure::Authentication(reason));
        }
    }
    stream.write_all(&[u8::from(shared)])?;
    let width = word(stream)?;
    let height = word(stream)?;
    let _server_format = read::<16>(stream)?;
    let name = String::from_utf8_lossy(&text(stream)?)
        .chars()
        .take(512)
        .collect();
    let frame = Framebuffer::new(width, height)?;
    stream.write_all(&[
        0, 0, 0, 0, 32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0,
    ])?;
    stream.write_all(&set_encodings_packet(jpeg_quality))?;
    Ok((frame, name, negotiated.label))
}

fn set_encodings_packet(jpeg_quality: Option<u8>) -> Vec<u8> {
    let mut encodings = vec![
        7i32,
        16,
        5,
        2,
        1,
        0,
        -223,
        -308,
        -312,
        -239,
        -224,
        clipboard::ENCODING,
    ];
    if let Some(quality) = jpeg_quality {
        encodings.push(-32 + i32::from(quality.min(9)));
    }
    let mut bytes = vec![2, 0];
    bytes.extend((encodings.len() as u16).to_be_bytes());
    for encoding in encodings {
        bytes.extend(encoding.to_be_bytes());
    }
    bytes
}

pub fn text_symbols(text: &str) -> Vec<u32> {
    let mut symbols = Vec::new();
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        symbols.push(match character {
            '\r' => {
                if characters.peek() == Some(&'\n') {
                    characters.next();
                }
                0xff0d
            }
            '\n' => 0xff0d,
            '\t' => 0xff09,
            '\u{8}' => 0xff08,
            '\u{1b}' => 0xff1b,
            c if c as u32 <= 255 => c as u32,
            c => 0x0100_0000 | c as u32,
        });
    }
    symbols
}

fn update_request(width: u16, height: u16, incremental: bool) -> Vec<u8> {
    let mut bytes = vec![3, u8::from(incremental), 0, 0, 0, 0];
    bytes.extend(width.to_be_bytes());
    bytes.extend(height.to_be_bytes());
    bytes
}

#[derive(Clone, Copy)]
struct Rect {
    x: u16,
    y: u16,
    width: u16,
    height: u16,
}

struct Framebuffer {
    width: u16,
    height: u16,
    pixels: Vec<u8>,
}

impl Framebuffer {
    fn new(width: u16, height: u16) -> Result<Self> {
        let count = width as usize * height as usize;
        if count == 0 || count > MAX_PIXELS {
            bail!(RfbFailure::Size(width, height));
        }
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(count * 4)
            .context(RfbText("msg.6d6bc46683b051c9"))?;
        pixels.resize(count * 4, 0);
        for pixel in pixels.chunks_exact_mut(4) {
            pixel[3] = 255;
        }
        Ok(Self {
            width,
            height,
            pixels,
        })
    }

    fn validate(&self, rect: Rect) -> Result<()> {
        if rect.x as u32 + rect.width as u32 > self.width as u32
            || rect.y as u32 + rect.height as u32 > self.height as u32
        {
            bail!(RfbText("msg.1a71810cbe4f8cd0"));
        }
        Ok(())
    }

    fn fill(&mut self, rect: Rect, color: [u8; 4]) -> Result<()> {
        self.validate(rect)?;
        for y in rect.y as usize..rect.y as usize + rect.height as usize {
            let start = (y * self.width as usize + rect.x as usize) * 4;
            for pixel in self.pixels[start..start + rect.width as usize * 4].chunks_exact_mut(4) {
                pixel.copy_from_slice(&color);
            }
        }
        Ok(())
    }

    fn raw(&mut self, stream: &mut impl Read, rect: Rect) -> Result<()> {
        self.validate(rect)?;
        let mut row = vec![0; rect.width as usize * 4];
        for y in rect.y as usize..rect.y as usize + rect.height as usize {
            stream.read_exact(&mut row)?;
            let start = (y * self.width as usize + rect.x as usize) * 4;
            for (source, target) in row
                .chunks_exact(4)
                .zip(self.pixels[start..start + row.len()].chunks_exact_mut(4))
            {
                target.copy_from_slice(&[source[2], source[1], source[0], 255]);
            }
        }
        Ok(())
    }

    fn copy(&mut self, rect: Rect, source_x: u16, source_y: u16) -> Result<()> {
        self.validate(rect)?;
        self.validate(Rect {
            x: source_x,
            y: source_y,
            ..rect
        })?;
        for index in 0..rect.height as usize {
            let row = if source_y < rect.y {
                rect.height as usize - 1 - index
            } else {
                index
            };
            let source = ((source_y as usize + row) * self.width as usize + source_x as usize) * 4;
            let destination = ((rect.y as usize + row) * self.width as usize + rect.x as usize) * 4;
            self.pixels
                .copy_within(source..source + rect.width as usize * 4, destination);
        }
        Ok(())
    }

    fn resize(&mut self, width: u16, height: u16) -> Result<()> {
        let mut next = Self::new(width, height)?;
        let row_bytes = self.width.min(width) as usize * 4;
        for y in 0..self.height.min(height) as usize {
            next.pixels[y * width as usize * 4..y * width as usize * 4 + row_bytes]
                .copy_from_slice(
                    &self.pixels
                        [y * self.width as usize * 4..y * self.width as usize * 4 + row_bytes],
                );
        }
        *self = next;
        Ok(())
    }
}

fn pixel(stream: &mut impl Read) -> Result<[u8; 4]> {
    let bytes = read::<4>(stream)?;
    Ok([bytes[2], bytes[1], bytes[0], 255])
}

fn subrect(parent: Rect, x: u16, y: u16, width: u16, height: u16) -> Result<Rect> {
    if x as u32 + width as u32 > parent.width as u32
        || y as u32 + height as u32 > parent.height as u32
    {
        bail!(RfbText("msg.33cfc9ce033db8de"));
    }
    Ok(Rect {
        x: parent.x + x,
        y: parent.y + y,
        width,
        height,
    })
}

fn rre(stream: &mut impl Read, frame: &mut Framebuffer, rect: Rect) -> Result<()> {
    let count = long(stream)?;
    if count > 1_000_000 {
        bail!(RfbText("msg.958dee0367ab7b5f"));
    }
    frame.fill(rect, pixel(stream)?)?;
    for _ in 0..count {
        let color = pixel(stream)?;
        let x = word(stream)?;
        let y = word(stream)?;
        let width = word(stream)?;
        let height = word(stream)?;
        frame.fill(subrect(rect, x, y, width, height)?, color)?;
    }
    Ok(())
}

fn hextile(stream: &mut impl Read, frame: &mut Framebuffer, rect: Rect) -> Result<()> {
    let mut background = None;
    let mut foreground = None;
    for y in (0..rect.height).step_by(16) {
        for x in (0..rect.width).step_by(16) {
            let tile = subrect(
                rect,
                x,
                y,
                (rect.width - x).min(16),
                (rect.height - y).min(16),
            )?;
            let flags = byte(stream)?;
            if flags & 1 != 0 {
                frame.raw(stream, tile)?;
                background = None;
                foreground = None;
                continue;
            }
            if flags & !31 != 0 || flags & 20 == 20 {
                bail!(RfbText("msg.3b1b0edbbf818010"));
            }
            if flags & 2 != 0 {
                background = Some(pixel(stream)?);
            }
            if flags & 4 != 0 {
                foreground = Some(pixel(stream)?);
            }
            frame.fill(tile, background.context(RfbText("msg.f2f9b39145ed576e"))?)?;
            if flags & 8 != 0 {
                for _ in 0..byte(stream)? {
                    let color = if flags & 16 != 0 {
                        pixel(stream)?
                    } else {
                        foreground.context(RfbText("msg.f0541a68550acedf"))?
                    };
                    let position = byte(stream)?;
                    let size = byte(stream)?;
                    frame.fill(
                        subrect(
                            tile,
                            (position >> 4) as u16,
                            (position & 15) as u16,
                            (size >> 4) as u16 + 1,
                            (size & 15) as u16 + 1,
                        )?,
                        color,
                    )?;
                }
            }
            if flags & 16 != 0 {
                foreground = None;
            }
        }
    }
    Ok(())
}

fn cursor(
    stream: &mut impl Read,
    rect: Rect,
    send: &SyncSender<Event>,
    cursor_slot: &Mutex<CursorSlot>,
) -> Result<()> {
    let count = rect.width as usize * rect.height as usize;
    if count > 1024 * 1024 {
        bail!(RfbText("msg.fb2f374aaa1421dd"));
    }
    if count > 0 && (rect.x >= rect.width || rect.y >= rect.height) {
        bail!(RfbText("msg.be3cc824bfa4d212"));
    }
    let mut rgba = vec![0; count * 4];
    for target in rgba.chunks_exact_mut(4) {
        target.copy_from_slice(&pixel(stream)?);
    }
    let stride = (rect.width as usize + 7) / 8;
    let mut mask = vec![0; stride * rect.height as usize];
    stream.read_exact(&mut mask)?;
    for y in 0..rect.height as usize {
        for x in 0..rect.width as usize {
            rgba[(y * rect.width as usize + x) * 4 + 3] =
                if mask[y * stride + x / 8] & (0x80 >> (x % 8)) != 0 {
                    255
                } else {
                    0
                };
        }
    }
    publish_cursor(
        CursorUpdate {
            width: rect.width,
            height: rect.height,
            x: rect.x,
            y: rect.y,
            rgba,
        },
        send,
        cursor_slot,
    );
    Ok(())
}

fn compact_pixel(stream: &mut impl Read) -> Result<[u8; 4]> {
    let bytes = read::<3>(stream)?;
    Ok([bytes[2], bytes[1], bytes[0], 255])
}

fn run_length(stream: &mut impl Read, remaining: usize) -> Result<usize> {
    let mut length = 1usize;
    loop {
        let value = byte(stream)? as usize;
        length = length
            .checked_add(value)
            .context(RfbText("msg.2def9dac0352a93b"))?;
        if length > remaining {
            bail!(RfbText("msg.d94c581c9bb8d4b8"));
        }
        if value != 255 {
            return Ok(length);
        }
    }
}

fn inflate_zrle(stream: &mut impl Read, decoder: &mut Decompress, rect: Rect) -> Result<Vec<u8>> {
    let tiles = ((rect.width as usize + 63) / 64) * ((rect.height as usize + 63) / 64);
    let limit = rect.width as usize * rect.height as usize * 4 + tiles * 512 + 64;
    let max_compressed = limit
        .saturating_add((limit / 16_384).saturating_mul(5))
        .saturating_add(1024)
        .min(MAX_PIXELS * 4 + 1024 * 1024);
    let length = long(stream)? as usize;
    if length > max_compressed {
        bail!(RfbText("msg.39d64766071b8146"));
    }
    let mut limited = stream.by_ref().take(length as u64);
    let mut input_buf = [0u8; 64 * 1024];
    let mut in_pos = 0usize;
    let mut in_len = 0usize;
    let mut decoded = Vec::new();
    let mut chunk = [0u8; 64 * 1024];
    loop {
        if in_pos == in_len && limited.limit() > 0 {
            let read_len = loop {
                match limited.read(&mut input_buf) {
                    Ok(n) => break n,
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(error) => return Err(error.into()),
                }
            };
            if read_len == 0 {
                return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into());
            }
            in_pos = 0;
            in_len = read_len;
        }
        let before_in = decoder.total_in();
        let before_out = decoder.total_out();
        decoder.decompress(
            &input_buf[in_pos..in_len],
            &mut chunk,
            FlushDecompress::Sync,
        )?;
        let consumed = (decoder.total_in() - before_in) as usize;
        let produced = (decoder.total_out() - before_out) as usize;
        in_pos += consumed;
        if produced > limit.saturating_sub(decoded.len()) {
            bail!(RfbText("msg.e8dedc10553acdad"));
        }
        decoded.try_reserve(produced)?;
        decoded.extend_from_slice(&chunk[..produced]);
        if limited.limit() == 0 && in_pos == in_len && produced < chunk.len() {
            break;
        }
        if consumed == 0 && produced == 0 {
            bail!(RfbText("msg.85b545ef524a75ee"));
        }
    }
    Ok(decoded)
}

fn zrle(
    stream: &mut impl Read,
    frame: &mut Framebuffer,
    rect: Rect,
    decoder: &mut Decompress,
) -> Result<()> {
    let decoded = inflate_zrle(stream, decoder, rect)?;
    let mut input = std::io::Cursor::new(decoded.as_slice());
    for y in (0..rect.height).step_by(64) {
        for x in (0..rect.width).step_by(64) {
            let tile = subrect(
                rect,
                x,
                y,
                (rect.width - x).min(64),
                (rect.height - y).min(64),
            )?;
            let count = tile.width as usize * tile.height as usize;
            let encoding = byte(&mut input)?;
            let mut pixels = vec![[0u8; 4]; count];
            match encoding {
                0 => {
                    for pixel in &mut pixels {
                        *pixel = compact_pixel(&mut input)?;
                    }
                }
                1 => pixels.fill(compact_pixel(&mut input)?),
                2..=16 => {
                    let mut palette = Vec::new();
                    for _ in 0..encoding {
                        palette.push(compact_pixel(&mut input)?);
                    }
                    let bits: usize = if encoding == 2 {
                        1
                    } else if encoding <= 4 {
                        2
                    } else {
                        4
                    };
                    for row in 0..tile.height as usize {
                        let mut packed = 0u8;
                        for col in 0..tile.width as usize {
                            if (col * bits) % 8 == 0 {
                                packed = byte(&mut input)?;
                            }
                            let shift = 8 - bits - (col * bits) % 8;
                            let index = ((packed as usize >> shift) & ((1 << bits) - 1)) as usize;
                            pixels[row * tile.width as usize + col] = *palette
                                .get(index)
                                .context(RfbText("msg.0aa8ff0847c771ee"))?;
                        }
                    }
                }
                128 => {
                    let mut position = 0;
                    while position < count {
                        let color = compact_pixel(&mut input)?;
                        let run = run_length(&mut input, count - position)?;
                        pixels[position..position + run].fill(color);
                        position += run;
                    }
                }
                130..=255 => {
                    let mut palette = Vec::new();
                    for _ in 0..encoding - 128 {
                        palette.push(compact_pixel(&mut input)?);
                    }
                    let mut position = 0;
                    while position < count {
                        let index = byte(&mut input)?;
                        let color = *palette
                            .get((index & 127) as usize)
                            .context(RfbText("msg.6006aefee202e65f"))?;
                        let run = if index & 128 != 0 {
                            run_length(&mut input, count - position)?
                        } else {
                            1
                        };
                        pixels[position..position + run].fill(color);
                        position += run;
                    }
                }
                _ => bail!(RfbFailure::Zrle(encoding)),
            }
            for row in 0..tile.height as usize {
                let destination =
                    ((tile.y as usize + row) * frame.width as usize + tile.x as usize) * 4;
                for (column, color) in pixels
                    [row * tile.width as usize..(row + 1) * tile.width as usize]
                    .iter()
                    .enumerate()
                {
                    frame.pixels[destination + column * 4..destination + column * 4 + 4]
                        .copy_from_slice(color);
                }
            }
        }
    }
    if input.position() as usize != decoded.len() {
        bail!(RfbText("msg.2f67e9b83c354db1"));
    }
    Ok(())
}

struct CountingReader<'a, R: ?Sized> {
    inner: &'a mut R,
    bytes: u64,
    stop: &'a AtomicBool,
    last_rx: Instant,
    mid_message_timeout: Duration,
}

impl<R: Read + ?Sized> Read for CountingReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let started = Instant::now();
        loop {
            match self.inner.read(buf) {
                Ok(count) => {
                    if count > 0 {
                        self.bytes = self.bytes.saturating_add(count as u64);
                        self.last_rx = Instant::now();
                    }
                    return Ok(count);
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    if self.stop.load(Ordering::Relaxed) {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::ConnectionAborted,
                            "VNC stopped",
                        ));
                    }
                    if started.elapsed() >= self.mid_message_timeout {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::TimedOut,
                            "VNC read timed out mid-message",
                        ));
                    }
                }
                Err(error) => return Err(error),
            }
        }
    }
}

fn read_message_kind(
    reader: &mut CountingReader<'_, impl Read + ?Sized>,
) -> std::io::Result<Option<u8>> {
    let mut buf = [0u8; 1];
    loop {
        match reader.inner.read(&mut buf) {
            Ok(0) => {
                return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof));
            }
            Ok(_) => {
                reader.bytes = reader.bytes.saturating_add(1);
                reader.last_rx = Instant::now();
                return Ok(Some(buf[0]));
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(error),
        }
    }
}

fn client_fence_packet(flags: u32, payload: &[u8]) -> Zeroizing<Vec<u8>> {
    let len = payload.len().min(64);
    let mut reply = Zeroizing::new(Vec::with_capacity(9 + len));
    reply.extend_from_slice(&[248, 0, 0, 0]);
    reply.extend_from_slice(&flags.to_be_bytes());
    reply.push(len as u8);
    reply.extend_from_slice(&payload[..len]);
    reply
}

fn read_messages(
    stream: &mut impl Read,
    frame: Framebuffer,
    send: &SyncSender<Event>,
    control: &ControlOutbound,
    stop: &AtomicBool,
    allow_jpeg: bool,
    frame_slot: &Mutex<FrameSlot>,
    cursor_slot: &Mutex<CursorSlot>,
    paused: &AtomicBool,
    update_stopped: &AtomicBool,
    metrics: &Mutex<VncLinkMetrics>,
    last_traffic: &Mutex<Option<Instant>>,
    dimensions: &Mutex<(u16, u16)>,
    last_request_sent: &Mutex<Option<Instant>>,
) -> Result<()> {
    read_messages_with_timers(
        stream,
        frame,
        send,
        control,
        stop,
        allow_jpeg,
        frame_slot,
        cursor_slot,
        paused,
        update_stopped,
        metrics,
        last_traffic,
        dimensions,
        last_request_sent,
        HEARTBEAT_IDLE_INTERVAL,
        HEARTBEAT_DEAD_PEER_TIMEOUT,
    )
}

#[allow(clippy::too_many_arguments)]
fn read_messages_with_timers(
    stream: &mut impl Read,
    mut frame: Framebuffer,
    send: &SyncSender<Event>,
    control: &ControlOutbound,
    stop: &AtomicBool,
    allow_jpeg: bool,
    frame_slot: &Mutex<FrameSlot>,
    cursor_slot: &Mutex<CursorSlot>,
    paused: &AtomicBool,
    update_stopped: &AtomicBool,
    metrics: &Mutex<VncLinkMetrics>,
    last_traffic: &Mutex<Option<Instant>>,
    dimensions: &Mutex<(u16, u16)>,
    last_request_sent: &Mutex<Option<Instant>>,
    heartbeat_idle: Duration,
    dead_peer_timeout: Duration,
) -> Result<()> {
    let mut reader = CountingReader {
        inner: stream,
        bytes: 0,
        stop,
        last_rx: Instant::now(),
        mid_message_timeout: dead_peer_timeout,
    };
    let mut zrle_decoder = Decompress::new(true);
    let mut tight_decoder = tight::Decoder::new(allow_jpeg);
    let mut window_start = Instant::now();
    let mut window_bytes = 0u64;
    let mut smoothed_rtt_ms: Option<u32> = None;
    let mut heartbeat_sent: Option<Instant> = None;
    let mut server_supports_fence = false;
    while !stop.load(Ordering::Relaxed) {
        let start_bytes = reader.bytes;
        let kind = match read_message_kind(&mut reader)? {
            Some(kind) => {
                heartbeat_sent = None;
                kind
            }
            None => {
                if stop.load(Ordering::Relaxed) {
                    return Ok(());
                }
                if let Some(sent_at) = heartbeat_sent {
                    if sent_at.elapsed() >= dead_peer_timeout {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::TimedOut,
                            "VNC keepalive timeout: peer did not respond",
                        )
                        .into());
                    }
                } else if reader.last_rx.elapsed() >= heartbeat_idle {
                    let now = Instant::now();
                    heartbeat_sent = Some(now);
                    *last_request_sent
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(now);
                    if server_supports_fence {
                        control.push(ControlReply::Bytes(client_fence_packet(0x8000_0000, &[])));
                    } else {
                        control.push(ControlReply::Heartbeat {
                            width: frame.width.min(1),
                            height: frame.height.min(1),
                        });
                    }
                }
                continue;
            }
        };
        match kind {
            0 => {
                if let Some(sent) = last_request_sent
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .take()
                {
                    let sample_ms = sent.elapsed().as_millis().min(u32::MAX as u128) as u32;
                    smoothed_rtt_ms = Some(match smoothed_rtt_ms {
                        Some(prev) => (prev.saturating_mul(3).saturating_add(sample_ms)) / 4,
                        None => sample_ms,
                    });
                    let mut m = metrics
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    m.rtt_ms = smoothed_rtt_ms;
                }
                byte(&mut reader)?;
                let count = word(&mut reader)?;
                let mut resized = false;
                let mut dirty = false;
                let mut dirty_region: Option<RgbaRegion> = None;
                for _ in 0..count {
                    let rect = Rect {
                        x: word(&mut reader)?,
                        y: word(&mut reader)?,
                        width: word(&mut reader)?,
                        height: word(&mut reader)?,
                    };
                    let encoding = i32::from_be_bytes(read(&mut reader)?);
                    if encoding == -224 {
                        break;
                    }
                    if encoding == -223 {
                        frame.resize(rect.width, rect.height)?;
                        *dimensions
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner) =
                            (frame.width, frame.height);
                        resized = true;
                        dirty = true;
                        dirty_region = Some(RgbaRegion {
                            left: 0,
                            top: 0,
                            right: frame.width,
                            bottom: frame.height,
                        });
                        continue;
                    }
                    if encoding == -308 {
                        let screens = byte(&mut reader)? as usize;
                        let _pad = read::<3>(&mut reader)?;
                        let mut screen_data = vec![0u8; screens * 16];
                        reader.read_exact(&mut screen_data)?;
                        if rect.width > 0 && rect.height > 0 {
                            frame.resize(rect.width, rect.height)?;
                            *dimensions
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner) =
                                (frame.width, frame.height);
                            resized = true;
                            dirty = true;
                            dirty_region = Some(RgbaRegion {
                                left: 0,
                                top: 0,
                                right: frame.width,
                                bottom: frame.height,
                            });
                        }
                        continue;
                    }
                    if encoding == -239 {
                        cursor(&mut reader, rect, send, cursor_slot)?;
                        continue;
                    }
                    frame.validate(rect)?;
                    if rect.width > 0 && rect.height > 0 {
                        dirty = true;
                        let region = RgbaRegion {
                            left: rect.x,
                            top: rect.y,
                            right: rect.x.saturating_add(rect.width),
                            bottom: rect.y.saturating_add(rect.height),
                        };
                        dirty_region = Some(union_region(dirty_region, region));
                    }
                    match encoding {
                        0 => frame.raw(&mut reader, rect)?,
                        1 => {
                            let x = word(&mut reader)?;
                            let y = word(&mut reader)?;
                            frame.copy(rect, x, y)?;
                        }
                        2 => rre(&mut reader, &mut frame, rect)?,
                        5 => hextile(&mut reader, &mut frame, rect)?,
                        7 => tight_decoder.rectangle(&mut reader, &mut frame, rect)?,
                        16 => zrle(&mut reader, &mut frame, rect, &mut zrle_decoder)?,
                        _ => bail!(RfbFailure::Encoding(encoding)),
                    }
                }
                if dirty {
                    if !publish_frame(&frame, send, frame_slot, paused, dirty_region)? {
                        return Ok(());
                    }
                }
                if !paused.load(Ordering::SeqCst) {
                    update_stopped.store(false, Ordering::SeqCst);
                    let now = Instant::now();
                    *last_traffic
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(now);
                    let msg_bytes = reader.bytes.saturating_sub(start_bytes);
                    window_bytes = window_bytes.saturating_add(msg_bytes);
                    let elapsed = window_start.elapsed();
                    if elapsed >= Duration::from_secs(1) {
                        let bps = ((window_bytes as f64) / elapsed.as_secs_f64()).round() as u64;
                        let mut m = metrics
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        m.rtt_ms = smoothed_rtt_ms;
                        m.bytes_per_sec = bps;
                        window_start = now;
                        window_bytes = 0;
                    } else {
                        let mut m = metrics
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        m.rtt_ms = smoothed_rtt_ms;
                        if m.bytes_per_sec == 0 && window_bytes > 0 {
                            let ms = elapsed.as_millis().max(1) as u64;
                            m.bytes_per_sec = window_bytes.saturating_mul(1000) / ms;
                        }
                    }
                    if resized {
                        *last_request_sent
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner) =
                            Some(Instant::now());
                    }
                    control.push(ControlReply::UpdateRequest {
                        width: frame.width,
                        height: frame.height,
                        incremental: !resized,
                    });
                } else {
                    update_stopped.store(true, Ordering::SeqCst);
                    if !paused.load(Ordering::SeqCst)
                        && update_stopped.swap(false, Ordering::SeqCst)
                    {
                        if resized {
                            *last_request_sent
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner) =
                                Some(Instant::now());
                        }
                        control.push(ControlReply::UpdateRequest {
                            width: frame.width,
                            height: frame.height,
                            incremental: !resized,
                        });
                    }
                }
            }
            1 => {
                byte(&mut reader)?;
                word(&mut reader)?;
                let count = word(&mut reader)? as usize;
                let mut colors = vec![0; count * 6];
                reader.read_exact(&mut colors)?;
            }
            2 => {
                let _ = send.try_send(Event::Bell);
                crate::ui_widgets::wake_ui();
            }
            3 => {
                read::<3>(&mut reader)?;
                clipboard::receive(&mut reader, send, control)?;
                crate::ui_widgets::wake_ui();
            }
            248 => {
                server_supports_fence = true;
                let _pad = read::<3>(&mut reader)?;
                let flags = long(&mut reader)?;
                let len = byte(&mut reader)? as usize;
                if len > 64 {
                    bail!(RfbFailure::Message(248));
                }
                let mut payload = vec![0u8; len];
                reader.read_exact(&mut payload)?;
                if flags & 0x8000_0000 != 0 {
                    control.push(ControlReply::Bytes(client_fence_packet(
                        flags & 0x0000_0007,
                        &payload,
                    )));
                } else if let Some(sent) = last_request_sent
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .take()
                {
                    let sample_ms = sent.elapsed().as_millis().min(u32::MAX as u128) as u32;
                    smoothed_rtt_ms = Some(match smoothed_rtt_ms {
                        Some(prev) => (prev.saturating_mul(3).saturating_add(sample_ms)) / 4,
                        None => sample_ms,
                    });
                    let mut m = metrics
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    m.rtt_ms = smoothed_rtt_ms;
                }
            }
            kind => bail!(RfbFailure::Message(kind)),
        }
    }
    Ok(())
}




