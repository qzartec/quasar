use anyhow::{anyhow, bail, Result};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    io::{ErrorKind, Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs},
    time::{Duration, Instant},
};

pub const MAX_FORWARDS_PER_TAB: usize = 16;
pub const MAX_ACTIVE_STREAMS_PER_TAB: usize = 32;
pub const STREAM_BUFFER_SIZE: usize = 16 * 1024;
pub const DYNAMIC_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
pub const GRACEFUL_DRAIN_TIMEOUT: Duration = Duration::from_millis(2_500);
pub const CHANNEL_TIMEOUT_PING_THRESHOLD: Duration = Duration::from_secs(3);
pub const LIBSSH2_ERROR_EAGAIN: i32 = -37;
pub const LIBSSH2_ERROR_TIMEOUT: i32 = -9;
const MAX_HTTP_HEADER_BYTES: usize = 8 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForwardKind {
    Local,
    Remote,
    DynamicMulti,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PortForwardRule {
    pub id: String,
    pub kind: ForwardKind,
    pub bind_addr: String,
    pub local_port: u16,
    pub remote_host: String,
    pub remote_port: u16,
    pub dual_stack_loopback: bool,
    pub auto_start: bool,
    pub allow_lan_bind: bool,
}

impl Default for PortForwardRule {
    fn default() -> Self {
        Self {
            id: String::new(),
            kind: ForwardKind::Local,
            bind_addr: "127.0.0.1".to_owned(),
            local_port: 0,
            remote_host: "127.0.0.1".to_owned(),
            remote_port: 0,
            dual_stack_loopback: true,
            auto_start: false,
            allow_lan_bind: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetectedRemotePort {
    pub port: u16,
    pub bind_addr: String,
    pub process: String,
    pub container: Option<String>,
}

#[derive(Clone, Debug)]
pub enum ForwardCommand {
    Add(PortForwardRule),
    Remove(String),
    ScanRemotePorts,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForwardEvent {
    Added {
        id: String,
        bound_port: u16,
    },
    Removed {
        id: String,
    },
    Error {
        message: String,
    },
    DetectedPorts(Vec<DetectedRemotePort>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortForwardsTarget {
    pub tab_id: u64,
    pub label: String,
    pub host: Option<String>,
    pub environment: String,
    pub is_prod: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PortForwardsBinding {
    #[default]
    UnboundFirstOpen,
    Bound(PortForwardsTarget),
    TargetLost {
        last_label: String,
    },
}

#[derive(Clone, Debug)]
pub struct PortForwardsPanelState {
    pub visible: bool,
    pub binding: PortForwardsBinding,
    pub generation: u64,
    pub draft: PortForwardRule,
    pub error: String,
    pub pending_scan: bool,
    pub selected_rule_id: Option<String>,
    pub add_form_open: bool,
    pub cached_active_forwards: Vec<PortForwardRule>,
    pub cached_detected_ports: Vec<DetectedRemotePort>,
}

impl Default for PortForwardsPanelState {
    fn default() -> Self {
        Self {
            visible: false,
            binding: PortForwardsBinding::UnboundFirstOpen,
            generation: 1,
            draft: PortForwardRule::default(),
            error: String::new(),
            pending_scan: false,
            selected_rule_id: None,
            add_form_open: false,
            cached_active_forwards: Vec::new(),
            cached_detected_ports: Vec::new(),
        }
    }
}

impl PortForwardsPanelState {
    pub fn bound_tab_id(&self) -> Option<u64> {
        match &self.binding {
            PortForwardsBinding::Bound(target) => Some(target.tab_id),
            PortForwardsBinding::UnboundFirstOpen | PortForwardsBinding::TargetLost { .. } => None,
        }
    }

    

    

    

    pub fn clear_cached_state(&mut self) {
        self.error.clear();
        self.pending_scan = false;
        self.selected_rule_id = None;
        self.add_form_open = false;
        self.cached_active_forwards.clear();
        self.cached_detected_ports.clear();
        self.draft.allow_lan_bind = false;
    }

    pub fn bind_target(&mut self, target: PortForwardsTarget) -> bool {
        if self.bound_tab_id() == Some(target.tab_id) {
            self.binding = PortForwardsBinding::Bound(target);
            return false;
        }
        self.generation = self.generation.wrapping_add(1).max(1);
        self.clear_cached_state();
        self.binding = PortForwardsBinding::Bound(target);
        true
    }

    pub fn open_for_target(&mut self, target: Option<PortForwardsTarget>) -> bool {
        self.visible = true;
        if let Some(target) = target {
            self.bind_target(target)
        } else {
            self.generation = self.generation.wrapping_add(1).max(1);
            self.clear_cached_state();
            self.binding = PortForwardsBinding::UnboundFirstOpen;
            false
        }
    }

    pub fn on_target_closed(&mut self, closed_tab_id: u64) -> bool {
        let last_label = match &self.binding {
            PortForwardsBinding::Bound(target) if target.tab_id == closed_tab_id => {
                target.label.clone()
            }
            _ => return false,
        };
        self.generation = self.generation.wrapping_add(1).max(1);
        self.clear_cached_state();
        self.binding = PortForwardsBinding::TargetLost { last_label };
        true
    }

    pub fn close(&mut self) {
        self.visible = false;
        self.generation = self.generation.wrapping_add(1).max(1);
        self.clear_cached_state();
        self.binding = PortForwardsBinding::UnboundFirstOpen;
    }

    pub fn show_target_picker(
        ui: &mut egui::Ui,
        binding: &PortForwardsBinding,
        available: &[PortForwardsTarget],
    ) -> Option<PortForwardsTarget> {
        let mut chosen = None;
        let current_label = match binding {
            PortForwardsBinding::Bound(target) => target.label.as_str(),
            PortForwardsBinding::UnboundFirstOpen | PortForwardsBinding::TargetLost { .. } => {
                crate::i18n::text("msg.d7faab8e0139abda")
            }
        };
        ui.horizontal(|ui| {
            crate::ui_widgets::field_label(ui, crate::i18n::text("msg.ab71afb97f2e9ea6"));
            egui::ComboBox::from_id_salt("port-forwards-target-picker")
                .selected_text(current_label)
                .width(ui.available_width().max(140.0))
                .show_ui(ui, |ui| {
                    for candidate in available {
                        let is_selected = matches!(
                            binding,
                            PortForwardsBinding::Bound(bound) if bound.tab_id == candidate.tab_id
                        );
                        let item_label = match &candidate.host {
                            Some(host) if !host.is_empty() && !candidate.label.contains(host) => {
                                format!("{} ({host})", candidate.label)
                            }
                            _ => candidate.label.clone(),
                        };
                        if ui.selectable_label(is_selected, item_label).clicked() && !is_selected {
                            chosen = Some(candidate.clone());
                        }
                    }
                });
        });
        match binding {
            PortForwardsBinding::Bound(target) => {
                ui.horizontal_wrapped(|ui| {
                    if target.is_prod {
                        ui.colored_label(egui::Color32::LIGHT_RED, "[PROD]");
                    } else if !target.environment.is_empty() {
                        ui.colored_label(
                            egui::Color32::from_rgb(130, 195, 145),
                            format!("[{}]", target.environment),
                        );
                    }
                    if let Some(host) = target.host.as_deref().filter(|h| !h.is_empty()) {
                        ui.small(host);
                    }
                });
            }
            PortForwardsBinding::TargetLost { last_label } => {
                ui.colored_label(
                    egui::Color32::from_rgb(245, 166, 35),
                    crate::tr_format!("msg.51f123c1ab231abd", label = last_label),
                );
            }
            PortForwardsBinding::UnboundFirstOpen => {
                ui.small(crate::i18n::text("msg.aaa235de1306f3d5"));
            }
        }
        chosen
    }
}

pub fn is_lan_bind_addr(bind_addr: &str) -> bool {
    let trimmed = bind_addr.trim();
    if trimmed.is_empty() || trimmed == "*" || trimmed == "0.0.0.0" || trimmed == "::" || trimmed == "[::]" {
        return true;
    }
    let stripped = trimmed.trim_start_matches('[').trim_end_matches(']');
    stripped
        .parse::<IpAddr>()
        .is_ok_and(|ip| ip.is_unspecified())
}

pub fn validate_rule(rule: &PortForwardRule) -> Result<()> {
    let bind = rule.bind_addr.trim();
    if bind.chars().any(|c| c.is_whitespace() || c.is_control()) {
        bail!("Invalid bind address for port forward");
    }
    if is_lan_bind_addr(bind) && !rule.allow_lan_bind {
        bail!("Wildcard LAN bind address requires explicit allow_lan_bind opt-in");
    }
    if matches!(rule.kind, ForwardKind::Local | ForwardKind::Remote) {
        let host = rule.remote_host.trim();
        if host.is_empty() || host.chars().any(|c| c.is_whitespace() || c.is_control()) {
            bail!("Invalid remote host for port forward");
        }
        if rule.remote_port == 0 {
            bail!("Remote port must be between 1 and 65535");
        }
    }
    Ok(())
}

fn is_loopback_bind(bind_addr: &str) -> bool {
    let trimmed = bind_addr.trim();
    matches!(trimmed, "127.0.0.1" | "::1" | "[::1]" | "localhost")
}

fn bind_nonblocking_listener(addr: SocketAddr) -> std::io::Result<TcpListener> {
    let listener = TcpListener::bind(addr)?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

fn bind_rule_listeners(rule: &PortForwardRule) -> Result<(Vec<TcpListener>, u16)> {
    validate_rule(rule)?;
    let bind = rule.bind_addr.trim();
    let mut listeners = Vec::with_capacity(2);
    if rule.dual_stack_loopback && is_loopback_bind(bind) {
        let ipv6_first = matches!(bind, "::1" | "[::1]");
        if ipv6_first {
            let primary = bind_nonblocking_listener(SocketAddr::new(
                IpAddr::V6(Ipv6Addr::LOCALHOST),
                rule.local_port,
            ))?;
            let bound_port = primary.local_addr()?.port();
            listeners.push(primary);
            if let Ok(secondary) = bind_nonblocking_listener(SocketAddr::new(
                IpAddr::V4(Ipv4Addr::LOCALHOST),
                bound_port,
            )) {
                listeners.push(secondary);
            }
            return Ok((listeners, bound_port));
        }
        let primary = bind_nonblocking_listener(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            rule.local_port,
        ))?;
        let bound_port = primary.local_addr()?.port();
        listeners.push(primary);
        if let Ok(secondary) = bind_nonblocking_listener(SocketAddr::new(
            IpAddr::V6(Ipv6Addr::LOCALHOST),
            bound_port,
        )) {
            listeners.push(secondary);
        }
        return Ok((listeners, bound_port));
    }

    let stripped = bind.trim_start_matches('[').trim_end_matches(']');
    let addr: SocketAddr = if let Ok(ip) = stripped.parse::<IpAddr>() {
        SocketAddr::new(ip, rule.local_port)
    } else if stripped == "*" || stripped.is_empty() {
        SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), rule.local_port)
    } else {
        (stripped, rule.local_port)
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| anyhow!("Unable to resolve bind address"))?
    };
    let listener = bind_nonblocking_listener(addr)?;
    let bound_port = listener.local_addr()?.port();
    listeners.push(listener);
    Ok((listeners, bound_port))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DynamicProtocol {
    Socks5,
    Socks4,
    HttpConnect,
    HttpPlain,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DynamicTarget {
    pub host: String,
    pub port: u16,
    pub protocol: DynamicProtocol,
    pub initial_payload: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HandshakeStep {
    NeedMore,
    SendReply(Vec<u8>),
    Ready {
        target: DynamicTarget,
        reply: Vec<u8>,
    },
    TimedOut,
    Invalid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HandshakePhase {
    Sniff,
    Socks5Methods,
    Socks5Request,
    Socks4Request,
    HttpHeader,
}

pub struct DynamicHandshake {
    buf: Vec<u8>,
    started_at: Instant,
    timeout: Duration,
    phase: HandshakePhase,
}

impl DynamicHandshake {
    pub fn new(now: Instant) -> Self {
        Self::with_timeout(now, DYNAMIC_HANDSHAKE_TIMEOUT)
    }

    pub fn with_timeout(now: Instant, timeout: Duration) -> Self {
        Self {
            buf: Vec::with_capacity(512),
            started_at: now,
            timeout,
            phase: HandshakePhase::Sniff,
        }
    }

    pub fn is_timed_out(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.started_at) >= self.timeout
    }

    pub fn feed(&mut self, bytes: &[u8], now: Instant) -> HandshakeStep {
        if self.is_timed_out(now) {
            return HandshakeStep::TimedOut;
        }
        if self.buf.len().saturating_add(bytes.len()) > MAX_HTTP_HEADER_BYTES {
            return HandshakeStep::Invalid;
        }
        self.buf.extend_from_slice(bytes);
        if self.buf.is_empty() {
            return HandshakeStep::NeedMore;
        }

        if self.phase == HandshakePhase::Sniff {
            match self.buf[0] {
                0x05 => self.phase = HandshakePhase::Socks5Methods,
                0x04 => self.phase = HandshakePhase::Socks4Request,
                b'A'..=b'Z' => self.phase = HandshakePhase::HttpHeader,
                _ => {
                    return HandshakeStep::Invalid;
                }
            }
        }

        match self.phase {
            HandshakePhase::Sniff => HandshakeStep::NeedMore,
            HandshakePhase::Socks5Methods => self.parse_socks5_methods(),
            HandshakePhase::Socks5Request => self.parse_socks5_request(),
            HandshakePhase::Socks4Request => self.parse_socks4_request(),
            HandshakePhase::HttpHeader => self.parse_http_header(),
        }
    }

    fn parse_socks5_methods(&mut self) -> HandshakeStep {
        if self.buf.len() < 2 {
            return HandshakeStep::NeedMore;
        }
        let nmethods = usize::from(self.buf[1]);
        if self.buf.len() < 2 + nmethods {
            return HandshakeStep::NeedMore;
        }
        let has_no_auth = self.buf[2..2 + nmethods].contains(&0x00);
        self.buf.drain(..2 + nmethods);
        if !has_no_auth {
            return HandshakeStep::Invalid;
        }
        self.phase = HandshakePhase::Socks5Request;
        HandshakeStep::SendReply(vec![0x05, 0x00])
    }

    fn parse_socks5_request(&mut self) -> HandshakeStep {
        if self.buf.len() < 4 {
            return HandshakeStep::NeedMore;
        }
        if self.buf[0] != 0x05 {
            return HandshakeStep::Invalid;
        }
        if self.buf[1] != 0x01 {
            return HandshakeStep::Invalid;
        }
        let atyp = self.buf[3];
        let (host, header_len) = match atyp {
            0x01 => {
                if self.buf.len() < 10 {
                    return HandshakeStep::NeedMore;
                }
                let ip = Ipv4Addr::new(self.buf[4], self.buf[5], self.buf[6], self.buf[7]);
                (ip.to_string(), 10usize)
            }
            0x03 => {
                if self.buf.len() < 5 {
                    return HandshakeStep::NeedMore;
                }
                let len = usize::from(self.buf[4]);
                if len == 0 {
                    return HandshakeStep::Invalid;
                }
                let total = 5 + len + 2;
                if self.buf.len() < total {
                    return HandshakeStep::NeedMore;
                }
                let Ok(domain) = std::str::from_utf8(&self.buf[5..5 + len]) else {
                    return HandshakeStep::Invalid;
                };
                (domain.to_owned(), total)
            }
            0x04 => {
                if self.buf.len() < 22 {
                    return HandshakeStep::NeedMore;
                }
                let mut octets = [0u8; 16];
                octets.copy_from_slice(&self.buf[4..20]);
                let ip = Ipv6Addr::from(octets);
                (ip.to_string(), 22usize)
            }
            _ => {
                return HandshakeStep::Invalid;
            }
        };
        let port = u16::from_be_bytes([self.buf[header_len - 2], self.buf[header_len - 1]]);
        if port == 0 {
            return HandshakeStep::Invalid;
        }
        let leftover = self.buf.split_off(header_len);
        self.buf.clear();
        HandshakeStep::Ready {
            target: DynamicTarget {
                host,
                port,
                protocol: DynamicProtocol::Socks5,
                initial_payload: leftover,
            },
            reply: vec![0x05, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0],
        }
    }

    fn parse_socks4_request(&mut self) -> HandshakeStep {
        if self.buf.len() < 9 {
            return HandshakeStep::NeedMore;
        }
        if self.buf[1] != 0x01 {
            return HandshakeStep::Invalid;
        }
        let port = u16::from_be_bytes([self.buf[2], self.buf[3]]);
        if port == 0 {
            return HandshakeStep::Invalid;
        }
        let ip_bytes = [self.buf[4], self.buf[5], self.buf[6], self.buf[7]];
        let Some(user_end_rel) = self.buf[8..].iter().position(|&b| b == 0) else {
            return HandshakeStep::NeedMore;
        };
        let after_user = 8 + user_end_rel + 1;
        let is_socks4a = ip_bytes[0] == 0 && ip_bytes[1] == 0 && ip_bytes[2] == 0 && ip_bytes[3] != 0;
        let (host, header_len) = if is_socks4a {
            let Some(host_end_rel) = self.buf[after_user..].iter().position(|&b| b == 0) else {
                return HandshakeStep::NeedMore;
            };
            let host_slice = &self.buf[after_user..after_user + host_end_rel];
            if host_slice.is_empty() {
                return HandshakeStep::Invalid;
            }
            let Ok(domain) = std::str::from_utf8(host_slice) else {
                return HandshakeStep::Invalid;
            };
            (domain.to_owned(), after_user + host_end_rel + 1)
        } else {
            (
                Ipv4Addr::new(ip_bytes[0], ip_bytes[1], ip_bytes[2], ip_bytes[3]).to_string(),
                after_user,
            )
        };
        let leftover = self.buf.split_off(header_len);
        self.buf.clear();
        HandshakeStep::Ready {
            target: DynamicTarget {
                host,
                port,
                protocol: DynamicProtocol::Socks4,
                initial_payload: leftover,
            },
            reply: vec![0x00, 0x5A, 0, 0, 0, 0, 0, 0],
        }
    }

    fn parse_http_header(&mut self) -> HandshakeStep {
        let Some(end_pos) = self.buf.windows(4).position(|w| w == b"\r\n\r\n") else {
            return HandshakeStep::NeedMore;
        };
        let header_end = end_pos + 4;
        let Ok(header_text) = std::str::from_utf8(&self.buf[..end_pos]) else {
            return HandshakeStep::Invalid;
        };
        let mut lines = header_text.split("\r\n");
        let Some(request_line) = lines.next() else {
            return HandshakeStep::Invalid;
        };
        let mut parts = request_line.split_whitespace();
        let Some(method) = parts.next() else {
            return HandshakeStep::Invalid;
        };
        let Some(target_uri) = parts.next() else {
            return HandshakeStep::Invalid;
        };
        let Some(version) = parts.next() else {
            return HandshakeStep::Invalid;
        };
        if !version.starts_with("HTTP/1.") {
            return HandshakeStep::Invalid;
        }

        if method.eq_ignore_ascii_case("CONNECT") {
            let Some((host, port)) = parse_host_port(target_uri, 443) else {
                return HandshakeStep::Invalid;
            };
            let leftover = self.buf.split_off(header_end);
            self.buf.clear();
            return HandshakeStep::Ready {
                target: DynamicTarget {
                    host,
                    port,
                    protocol: DynamicProtocol::HttpConnect,
                    initial_payload: leftover,
                },
                reply: b"HTTP/1.1 200 Connection Established\r\n\r\n".to_vec(),
            };
        }

        let mut host_header: Option<&str> = None;
        let mut filtered_headers = Vec::new();
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                if k.eq_ignore_ascii_case("host") {
                    host_header = Some(v.trim());
                }
                if k.eq_ignore_ascii_case("proxy-connection") {
                    continue;
                }
            }
            filtered_headers.push(line);
        }

        let (host, port, origin_path) = if let Some(rest) = target_uri.strip_prefix("http://") {
            let (authority, path) = match rest.find('/') {
                Some(idx) => (&rest[..idx], &rest[idx..]),
                None => (rest, "/"),
            };
            let Some((h, p)) = parse_host_port(authority, 80) else {
                return HandshakeStep::Invalid;
            };
            (h, p, path.to_owned())
        } else if let Some(h_val) = host_header {
            let Some((h, p)) = parse_host_port(h_val, 80) else {
                return HandshakeStep::Invalid;
            };
            (h, p, target_uri.to_owned())
        } else {
            return HandshakeStep::Invalid;
        };

        let mut rewritten = Vec::with_capacity(self.buf.len());
        rewritten.extend_from_slice(format!("{method} {origin_path} {version}\r\n").as_bytes());
        for line in filtered_headers {
            rewritten.extend_from_slice(line.as_bytes());
            rewritten.extend_from_slice(b"\r\n");
        }
        rewritten.extend_from_slice(b"\r\n");
        let body = self.buf.split_off(header_end);
        rewritten.extend_from_slice(&body);
        self.buf.clear();

        HandshakeStep::Ready {
            target: DynamicTarget {
                host,
                port,
                protocol: DynamicProtocol::HttpPlain,
                initial_payload: rewritten,
            },
            reply: Vec::new(),
        }
    }
}

fn parse_host_port(authority: &str, default_port: u16) -> Option<(String, u16)> {
    let trimmed = authority.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('[') {
        let close = rest.find(']')?;
        let host = &rest[..close];
        if host.is_empty() {
            return None;
        }
        let tail = &rest[close + 1..];
        let port = if let Some(p) = tail.strip_prefix(':') {
            p.parse::<u16>().ok().filter(|&v| v > 0)?
        } else if tail.is_empty() {
            default_port
        } else {
            return None;
        };
        return Some((host.to_owned(), port));
    }
    if let Some((host, port_str)) = trimmed.rsplit_once(':') {
        if host.is_empty() || host.contains(':') {
            return None;
        }
        let port = port_str.parse::<u16>().ok().filter(|&v| v > 0)?;
        Some((host.to_owned(), port))
    } else {
        Some((trimmed.to_owned(), default_port))
    }
}

pub trait NonBlockingChannel {
    fn read_channel(&mut self, buf: &mut [u8]) -> std::io::Result<usize>;
    fn write_channel(&mut self, buf: &[u8]) -> std::io::Result<usize>;
    fn is_eof(&self) -> bool;
    fn send_eof(&mut self);
    fn close_channel(&mut self);
}

impl NonBlockingChannel for ssh2::Channel {
    fn read_channel(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.read(buf)
    }

    fn write_channel(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.write(buf)
    }

    fn is_eof(&self) -> bool {
        self.eof()
    }

    fn send_eof(&mut self) {
        let _ = ssh2::Channel::send_eof(self);
    }

    fn close_channel(&mut self) {
        let _ = self.close();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamPumpStatus {
    Idle,
    Progressed,
    Closed,
}

pub struct ActiveStream<C: NonBlockingChannel> {
    pub rule_id: String,
    tcp: TcpStream,
    channel: C,
    tcp_to_ssh: Vec<u8>,
    tcp_to_ssh_offset: usize,
    ssh_to_tcp: Vec<u8>,
    ssh_to_tcp_offset: usize,
    tcp_eof: bool,
    ssh_eof: bool,
    ssh_eof_sent: bool,
    tcp_shutdown_sent: bool,
    pub bytes_tx: u64,
    pub bytes_rx: u64,
}

impl<C: NonBlockingChannel> ActiveStream<C> {
    pub fn new(
        rule_id: String,
        tcp: TcpStream,
        channel: C,
        initial_to_ssh: Vec<u8>,
        initial_to_tcp: Vec<u8>,
    ) -> Self {
        let _ = tcp.set_nonblocking(true);
        let _ = tcp.set_nodelay(true);
        Self {
            rule_id,
            tcp,
            channel,
            tcp_to_ssh: initial_to_ssh,
            tcp_to_ssh_offset: 0,
            ssh_to_tcp: initial_to_tcp,
            ssh_to_tcp_offset: 0,
            tcp_eof: false,
            ssh_eof: false,
            ssh_eof_sent: false,
            tcp_shutdown_sent: false,
            bytes_tx: 0,
            bytes_rx: 0,
        }
    }

    pub fn has_pending_writes(&self) -> bool {
        self.tcp_to_ssh_offset < self.tcp_to_ssh.len()
            || self.ssh_to_tcp_offset < self.ssh_to_tcp.len()
    }

    pub fn pump_once(&mut self, _now: Instant) -> StreamPumpStatus {
        let mut progressed = false;

        if self.tcp_to_ssh_offset < self.tcp_to_ssh.len() {
            match self
                .channel
                .write_channel(&self.tcp_to_ssh[self.tcp_to_ssh_offset..])
            {
                Ok(0) => {
                    if self.channel.is_eof() {
                        self.ssh_eof = true;
                        self.tcp_to_ssh.clear();
                        self.tcp_to_ssh_offset = 0;
                    }
                }
                Ok(n) => {
                    self.tcp_to_ssh_offset += n;
                    self.bytes_tx = self.bytes_tx.saturating_add(n as u64);
                    progressed = true;
                    if self.tcp_to_ssh_offset >= self.tcp_to_ssh.len() {
                        self.tcp_to_ssh.clear();
                        self.tcp_to_ssh_offset = 0;
                    }
                }
                Err(err) if err.kind() == ErrorKind::WouldBlock => {}
                Err(_) => return StreamPumpStatus::Closed,
            }
        }

        if self.tcp_to_ssh.is_empty() && !self.tcp_eof {
            let mut scratch = [0u8; STREAM_BUFFER_SIZE];
            match self.tcp.read(&mut scratch) {
                Ok(0) => {
                    self.tcp_eof = true;
                    progressed = true;
                }
                Ok(n) => {
                    self.tcp_to_ssh.extend_from_slice(&scratch[..n]);
                    self.tcp_to_ssh_offset = 0;
                    progressed = true;
                    match self.channel.write_channel(&self.tcp_to_ssh) {
                        Ok(written) if written > 0 => {
                            self.tcp_to_ssh_offset = written;
                            self.bytes_tx = self.bytes_tx.saturating_add(written as u64);
                            if self.tcp_to_ssh_offset >= self.tcp_to_ssh.len() {
                                self.tcp_to_ssh.clear();
                                self.tcp_to_ssh_offset = 0;
                            }
                        }
                        Ok(_) => {}
                        Err(err) if err.kind() == ErrorKind::WouldBlock => {}
                        Err(_) => return StreamPumpStatus::Closed,
                    }
                }
                Err(err) if err.kind() == ErrorKind::WouldBlock => {}
                Err(_) => return StreamPumpStatus::Closed,
            }
        }

        if self.tcp_eof && self.tcp_to_ssh.is_empty() && !self.ssh_eof_sent {
            self.channel.send_eof();
            self.ssh_eof_sent = true;
        }

        if self.ssh_to_tcp_offset < self.ssh_to_tcp.len() {
            match self.tcp.write(&self.ssh_to_tcp[self.ssh_to_tcp_offset..]) {
                Ok(0) => return StreamPumpStatus::Closed,
                Ok(n) => {
                    self.ssh_to_tcp_offset += n;
                    self.bytes_rx = self.bytes_rx.saturating_add(n as u64);
                    progressed = true;
                    if self.ssh_to_tcp_offset >= self.ssh_to_tcp.len() {
                        self.ssh_to_tcp.clear();
                        self.ssh_to_tcp_offset = 0;
                    }
                }
                Err(err) if err.kind() == ErrorKind::WouldBlock => {}
                Err(_) => return StreamPumpStatus::Closed,
            }
        }

        if self.ssh_to_tcp.is_empty() && !self.ssh_eof {
            let mut scratch = [0u8; STREAM_BUFFER_SIZE];
            match self.channel.read_channel(&mut scratch) {
                Ok(0) => {
                    if self.channel.is_eof() {
                        self.ssh_eof = true;
                        progressed = true;
                    }
                }
                Ok(n) => {
                    self.ssh_to_tcp.extend_from_slice(&scratch[..n]);
                    self.ssh_to_tcp_offset = 0;
                    progressed = true;
                    match self.tcp.write(&self.ssh_to_tcp) {
                        Ok(written) if written > 0 => {
                            self.ssh_to_tcp_offset = written;
                            self.bytes_rx = self.bytes_rx.saturating_add(written as u64);
                            if self.ssh_to_tcp_offset >= self.ssh_to_tcp.len() {
                                self.ssh_to_tcp.clear();
                                self.ssh_to_tcp_offset = 0;
                            }
                        }
                        Ok(_) => return StreamPumpStatus::Closed,
                        Err(err) if err.kind() == ErrorKind::WouldBlock => {}
                        Err(_) => return StreamPumpStatus::Closed,
                    }
                }
                Err(err) if err.kind() == ErrorKind::WouldBlock => {}
                Err(_) => return StreamPumpStatus::Closed,
            }
        }

        if self.ssh_eof && self.ssh_to_tcp.is_empty() && !self.tcp_shutdown_sent {
            let _ = self.tcp.shutdown(Shutdown::Write);
            self.tcp_shutdown_sent = true;
        }

        if self.tcp_eof && self.ssh_eof && !self.has_pending_writes() {
            return StreamPumpStatus::Closed;
        }

        if progressed {
            StreamPumpStatus::Progressed
        } else {
            StreamPumpStatus::Idle
        }
    }

    pub fn close_now(&mut self) {
        self.channel.close_channel();
        let _ = self.tcp.shutdown(Shutdown::Both);
    }
}

pub struct StreamPool<C: NonBlockingChannel> {
    streams: Vec<ActiveStream<C>>,
}

impl<C: NonBlockingChannel> Default for StreamPool<C> {
    fn default() -> Self {
        Self::new()
    }
}

impl<C: NonBlockingChannel> StreamPool<C> {
    pub fn new() -> Self {
        Self {
            streams: Vec::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.streams.len()
    }

    pub fn is_empty(&self) -> bool {
        self.streams.is_empty()
    }

    pub fn can_accept(&self, pending_handshakes: usize) -> bool {
        self.streams.len().saturating_add(pending_handshakes) < MAX_ACTIVE_STREAMS_PER_TAB
    }

    pub fn try_push(
        &mut self,
        stream: ActiveStream<C>,
        pending_handshakes: usize,
    ) -> std::result::Result<(), ActiveStream<C>> {
        if !self.can_accept(pending_handshakes) {
            return Err(stream);
        }
        self.streams.push(stream);
        Ok(())
    }

    pub fn pump_all(&mut self, now: Instant) -> bool {
        let mut progressed = false;
        let mut idx = 0;
        while idx < self.streams.len() {
            match self.streams[idx].pump_once(now) {
                StreamPumpStatus::Progressed => {
                    progressed = true;
                    idx += 1;
                }
                StreamPumpStatus::Idle => {
                    idx += 1;
                }
                StreamPumpStatus::Closed => {
                    let mut closed = self.streams.swap_remove(idx);
                    closed.close_now();
                    progressed = true;
                }
            }
        }
        progressed
    }

    pub fn remove_by_rule(&mut self, rule_id: &str) {
        let mut idx = 0;
        while idx < self.streams.len() {
            if self.streams[idx].rule_id == rule_id {
                let mut stream = self.streams.swap_remove(idx);
                stream.close_now();
            } else {
                idx += 1;
            }
        }
    }

    pub fn clear(&mut self) {
        for mut stream in self.streams.drain(..) {
            stream.close_now();
        }
    }
}

struct PendingDynamicClient {
    rule_id: String,
    tcp: TcpStream,
    handshake: DynamicHandshake,
    pending_reply: Vec<u8>,
    pending_reply_offset: usize,
}

struct ActiveRule {
    rule: PortForwardRule,
    local_listeners: Vec<TcpListener>,
    remote_listener: Option<ssh2::Listener>,
}

struct NonBlockingGuard<'a> {
    session: &'a ssh2::Session,
    was_blocking: bool,
}

impl<'a> NonBlockingGuard<'a> {
    fn enter(session: &'a ssh2::Session, blocking: bool) -> Self {
        let was_blocking = session.is_blocking();
        session.set_blocking(blocking);
        Self {
            session,
            was_blocking,
        }
    }
}

impl Drop for NonBlockingGuard<'_> {
    fn drop(&mut self) {
        self.session.set_blocking(self.was_blocking);
    }
}

struct SessionTimeoutGuard<'a> {
    session: &'a ssh2::Session,
    previous_ms: u32,
}

impl<'a> SessionTimeoutGuard<'a> {
    fn enter(session: &'a ssh2::Session, timeout_ms: u32) -> Self {
        let previous_ms = session.timeout();
        session.set_timeout(timeout_ms);
        Self {
            session,
            previous_ms,
        }
    }
}

impl Drop for SessionTimeoutGuard<'_> {
    fn drop(&mut self) {
        self.session.set_timeout(self.previous_ms);
    }
}

const DIRECT_CHANNEL_TIMEOUT_MS: u32 = 4_000;
const REMOTE_LISTEN_TIMEOUT_MS: u32 = 4_000;
const SCAN_REMOTE_PORTS_TIMEOUT_MS: u32 = 4_000;

pub(crate) fn dynamic_connect_error_reply(protocol: DynamicProtocol, err_msg: &str) -> Vec<u8> {
    let lower = err_msg.to_ascii_lowercase();
    match protocol {
        DynamicProtocol::Socks5 => {
            let rep = if lower.contains("prohibited")
                || lower.contains("not allowed")
                || lower.contains("disabled")
                || lower.contains("denied")
            {
                0x02 // Connection not allowed by ruleset
            } else if lower.contains("refused") {
                0x05 // Connection refused
            } else {
                0x04 // Host unreachable
            };
            vec![0x05, rep, 0x00, 0x01, 0, 0, 0, 0, 0, 0]
        }
        DynamicProtocol::Socks4 => vec![0x00, 0x5B, 0, 0, 0, 0, 0, 0],
        DynamicProtocol::HttpConnect | DynamicProtocol::HttpPlain => {
            b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
        }
    }
}

fn format_direct_channel_error(host: &str, port: u16, err: &anyhow::Error) -> String {
    let raw = format!("{err:#}");
    let lower = raw.to_ascii_lowercase();
    if lower.contains("prohibited") || lower.contains("disabled") || lower.contains("denied") {
        format!("Port forward to {host}:{port} denied by server (AllowTcpForwarding disabled): {raw}")
    } else if lower.contains("refused") {
        format!("Port forward target {host}:{port} refused connection: {raw}")
    } else {
        format!("Port forward to {host}:{port} failed: {raw}")
    }
}

fn connect_remote_forward_target(host: &str, port: u16, timeout: Duration) -> Option<TcpStream> {
    let mut candidates: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()
        .ok()
        .map(|iter| iter.collect())
        .unwrap_or_default();
    if host.eq_ignore_ascii_case("localhost") {
        let v4 = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let v6 = SocketAddr::from((Ipv6Addr::LOCALHOST, port));
        if !candidates.contains(&v4) {
            candidates.push(v4);
        }
        if !candidates.contains(&v6) {
            candidates.push(v6);
        }
    }
    for addr in candidates {
        if let Ok(tcp) = TcpStream::connect_timeout(&addr, timeout) {
            let _ = tcp.set_nodelay(true);
            return Some(tcp);
        }
    }
    None
}

pub struct ForwardManager {
    rules: Vec<ActiveRule>,
    streams: StreamPool<ssh2::Channel>,
    pending_dynamic: Vec<PendingDynamicClient>,
    pending_errors: Vec<String>,
}

impl Default for ForwardManager {
    fn default() -> Self {
        Self::new()
    }
}

impl ForwardManager {
    pub fn new() -> Self {
        Self {
            rules: Vec::new(),
            streams: StreamPool::new(),
            pending_dynamic: Vec::new(),
            pending_errors: Vec::new(),
        }
    }

    pub fn active_stream_count(&self) -> usize {
        self.streams.len().saturating_add(self.pending_dynamic.len())
    }

    pub fn rule_stats(&self) -> std::collections::HashMap<String, (usize, u64, u64)> {
        let mut stats: std::collections::HashMap<String, (usize, u64, u64)> =
            std::collections::HashMap::new();
        for stream in &self.streams.streams {
            let entry = stats.entry(stream.rule_id.clone()).or_insert((0, 0, 0));
            entry.0 = entry.0.saturating_add(1);
            entry.1 = entry.1.saturating_add(stream.bytes_tx);
            entry.2 = entry.2.saturating_add(stream.bytes_rx);
        }
        for pending in &self.pending_dynamic {
            let entry = stats.entry(pending.rule_id.clone()).or_insert((0, 0, 0));
            entry.0 = entry.0.saturating_add(1);
        }
        stats
    }

    pub fn take_errors(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending_errors)
    }

    fn push_error(&mut self, msg: String) {
        if self.pending_errors.len() >= 32 {
            let _ = self.pending_errors.remove(0);
        }
        self.pending_errors.push(msg);
    }

    pub fn add_rule(
        &mut self,
        rule: PortForwardRule,
        session: Option<&ssh2::Session>,
    ) -> Result<u16> {
        validate_rule(&rule)?;
        if self.rules.len() >= MAX_FORWARDS_PER_TAB {
            bail!("Maximum port forwards per tab ({MAX_FORWARDS_PER_TAB}) reached");
        }
        if self.rules.iter().any(|entry| entry.rule.id == rule.id) {
            bail!("Port forward rule id already exists");
        }

        match rule.kind {
            ForwardKind::Local | ForwardKind::DynamicMulti => {
                let (local_listeners, bound_port) = bind_rule_listeners(&rule)?;
                self.rules.push(ActiveRule {
                    rule,
                    local_listeners,
                    remote_listener: None,
                });
                Ok(bound_port)
            }
            ForwardKind::Remote => {
                let (remote_listener, bound_port) = if let Some(sess) = session {
                    let _guard = NonBlockingGuard::enter(sess, true);
                    let _timeout = SessionTimeoutGuard::enter(sess, REMOTE_LISTEN_TIMEOUT_MS);
                    let host = if rule.bind_addr.trim().is_empty() {
                        None
                    } else {
                        Some(rule.bind_addr.trim())
                    };
                    match sess.channel_forward_listen(rule.local_port, host, None) {
                        Ok((listener, port)) => (Some(listener), port),
                        Err(err) => {
                            if err.code() == ssh2::ErrorCode::Session(LIBSSH2_ERROR_TIMEOUT) {
                                let _ = Self::send_ping(sess);
                            }
                            return Err(err.into());
                        }
                    }
                } else {
                    (None, rule.local_port)
                };
                self.rules.push(ActiveRule {
                    rule,
                    local_listeners: Vec::new(),
                    remote_listener,
                });
                Ok(bound_port)
            }
        }
    }

    pub fn remove_rule(&mut self, id: &str) -> bool {
        let Some(pos) = self.rules.iter().position(|entry| entry.rule.id == id) else {
            return false;
        };
        self.rules.remove(pos);
        self.streams.remove_by_rule(id);
        self.pending_dynamic.retain(|client| client.rule_id != id);
        true
    }

    pub fn send_ping(session: &ssh2::Session) -> Result<()> {
        match session.keepalive_send() {
            Ok(_) => Ok(()),
            Err(err) if err.code() == ssh2::ErrorCode::Session(LIBSSH2_ERROR_EAGAIN) => Ok(()),
            Err(err) => Err(err.into()),
        }
    }

    #[allow(dead_code)]
    pub fn on_session_disconnected(&mut self) {
        self.streams.clear();
        self.pending_dynamic.clear();
        for entry in &mut self.rules {
            entry.remote_listener = None;
        }
    }

    pub fn pump(&mut self, session: &ssh2::Session) -> bool {
        let now = Instant::now();
        let _guard = NonBlockingGuard::enter(session, false);
        let mut activity = false;

        activity |= self.accept_local_and_remote(session, now);
        activity |= self.pump_dynamic_handshakes(session, now);
        activity |= self.streams.pump_all(now);

        activity
    }

    fn accept_local_and_remote(&mut self, session: &ssh2::Session, now: Instant) -> bool {
        let mut activity = false;
        let mut accepted_local: Vec<(String, ForwardKind, String, u16, TcpStream)> = Vec::new();
        let mut accepted_remote: Vec<(String, String, u16, ssh2::Channel)> = Vec::new();

        for entry in &mut self.rules {
            match entry.rule.kind {
                ForwardKind::Local | ForwardKind::DynamicMulti => {
                    for listener in &entry.local_listeners {
                        loop {
                            match listener.accept() {
                                Ok((stream, _peer)) => {
                                    let _ = stream.set_nonblocking(true);
                                    let _ = stream.set_nodelay(true);
                                    accepted_local.push((
                                        entry.rule.id.clone(),
                                        entry.rule.kind.clone(),
                                        entry.rule.remote_host.clone(),
                                        entry.rule.remote_port,
                                        stream,
                                    ));
                                    activity = true;
                                }
                                Err(err) if err.kind() == ErrorKind::WouldBlock => break,
                                Err(_) => break,
                            }
                        }
                    }
                }
                ForwardKind::Remote => {
                    if let Some(listener) = entry.remote_listener.as_mut() {
                        loop {
                            match listener.accept() {
                                Ok(channel) => {
                                    accepted_remote.push((
                                        entry.rule.id.clone(),
                                        entry.rule.remote_host.clone(),
                                        entry.rule.remote_port,
                                        channel,
                                    ));
                                    activity = true;
                                }
                                Err(err)
                                    if err.code()
                                        == ssh2::ErrorCode::Session(LIBSSH2_ERROR_EAGAIN) =>
                                {
                                    break;
                                }
                                Err(err) => {
                                    if err.code()
                                        == ssh2::ErrorCode::Session(LIBSSH2_ERROR_TIMEOUT)
                                    {
                                        let _ = Self::send_ping(session);
                                    }
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        }

        for (rule_id, kind, remote_host, remote_port, tcp) in accepted_local {
            if !self.streams.can_accept(self.pending_dynamic.len()) {
                let _ = tcp.shutdown(Shutdown::Both);
                continue;
            }
            match kind {
                ForwardKind::Local => {
                    match self.open_direct_channel(session, &remote_host, remote_port, &tcp) {
                        Ok(channel) => {
                            let stream = ActiveStream::new(
                                rule_id,
                                tcp,
                                channel,
                                Vec::new(),
                                Vec::new(),
                            );
                            if let Err(mut rejected) =
                                self.streams.try_push(stream, self.pending_dynamic.len())
                            {
                                rejected.close_now();
                            }
                        }
                        Err(err) => {
                            self.push_error(format_direct_channel_error(
                                &remote_host,
                                remote_port,
                                &err,
                            ));
                            let _ = tcp.shutdown(Shutdown::Both);
                        }
                    }
                }
                ForwardKind::DynamicMulti => {
                    self.pending_dynamic.push(PendingDynamicClient {
                        rule_id,
                        tcp,
                        handshake: DynamicHandshake::new(now),
                        pending_reply: Vec::new(),
                        pending_reply_offset: 0,
                    });
                }
                ForwardKind::Remote => {}
            }
        }

        for (rule_id, target_host, target_port, mut channel) in accepted_remote {
            if !self.streams.can_accept(self.pending_dynamic.len()) {
                let _ = channel.close();
                continue;
            }
            let local_tcp = connect_remote_forward_target(
                &target_host,
                target_port,
                Duration::from_millis(500),
            );
            match local_tcp {
                Some(tcp) => {
                    let stream = ActiveStream::new(
                        rule_id,
                        tcp,
                        channel,
                        Vec::new(),
                        Vec::new(),
                    );
                    if let Err(mut rejected) =
                        self.streams.try_push(stream, self.pending_dynamic.len())
                    {
                        rejected.close_now();
                    }
                }
                None => {
                    let _ = channel.close();
                }
            }
        }

        activity
    }

    fn open_direct_channel(
        &self,
        session: &ssh2::Session,
        host: &str,
        port: u16,
        tcp: &TcpStream,
    ) -> Result<ssh2::Channel> {
        let src = tcp.peer_addr().ok().map(|addr| (addr.ip().to_string(), addr.port()));
        let src_ref = src.as_ref().map(|(ip, p)| (ip.as_str(), *p));
        let started = Instant::now();
        let _guard = NonBlockingGuard::enter(session, true);
        let _timeout = SessionTimeoutGuard::enter(session, DIRECT_CHANNEL_TIMEOUT_MS);
        match session.channel_direct_tcpip(host, port, src_ref) {
            Ok(channel) => Ok(channel),
            Err(err) => {
                if err.code() == ssh2::ErrorCode::Session(LIBSSH2_ERROR_TIMEOUT)
                    || started.elapsed() >= CHANNEL_TIMEOUT_PING_THRESHOLD
                {
                    let _ = Self::send_ping(session);
                }
                Err(err.into())
            }
        }
    }

    fn pump_dynamic_handshakes(&mut self, session: &ssh2::Session, now: Instant) -> bool {
        let mut activity = false;
        let mut idx = 0;
        while idx < self.pending_dynamic.len() {
            if self.pending_dynamic[idx].handshake.is_timed_out(now) {
                let dead = self.pending_dynamic.swap_remove(idx);
                let _ = dead.tcp.shutdown(Shutdown::Both);
                activity = true;
                continue;
            }

            if self.pending_dynamic[idx].pending_reply_offset
                < self.pending_dynamic[idx].pending_reply.len()
            {
                let client = &mut self.pending_dynamic[idx];
                match client
                    .tcp
                    .write(&client.pending_reply[client.pending_reply_offset..])
                {
                    Ok(0) => {
                        let dead = self.pending_dynamic.swap_remove(idx);
                        let _ = dead.tcp.shutdown(Shutdown::Both);
                        activity = true;
                        continue;
                    }
                    Ok(n) => {
                        client.pending_reply_offset += n;
                        activity = true;
                        if client.pending_reply_offset >= client.pending_reply.len() {
                            client.pending_reply.clear();
                            client.pending_reply_offset = 0;
                        }
                    }
                    Err(err) if err.kind() == ErrorKind::WouldBlock => {
                        idx += 1;
                        continue;
                    }
                    Err(_) => {
                        let dead = self.pending_dynamic.swap_remove(idx);
                        let _ = dead.tcp.shutdown(Shutdown::Both);
                        activity = true;
                        continue;
                    }
                }
            }

            let mut scratch = [0u8; 1024];
            let read_result = self.pending_dynamic[idx].tcp.read(&mut scratch);
            match read_result {
                Ok(0) => {
                    let dead = self.pending_dynamic.swap_remove(idx);
                    let _ = dead.tcp.shutdown(Shutdown::Both);
                    activity = true;
                }
                Ok(n) => {
                    activity = true;
                    let step = self.pending_dynamic[idx].handshake.feed(&scratch[..n], now);
                    match step {
                        HandshakeStep::NeedMore => {
                            idx += 1;
                        }
                        HandshakeStep::SendReply(reply) => {
                            self.pending_dynamic[idx].pending_reply = reply;
                            self.pending_dynamic[idx].pending_reply_offset = 0;
                            idx += 1;
                        }
                        HandshakeStep::Ready { target, reply } => {
                            let mut client = self.pending_dynamic.swap_remove(idx);
                            match self.open_direct_channel(
                                session,
                                &target.host,
                                target.port,
                                &client.tcp,
                            ) {
                                Ok(channel) => {
                                    let stream = ActiveStream::new(
                                        client.rule_id,
                                        client.tcp,
                                        channel,
                                        target.initial_payload,
                                        reply,
                                    );
                                    if let Err(mut rejected) =
                                        self.streams.try_push(stream, self.pending_dynamic.len())
                                    {
                                        rejected.close_now();
                                    }
                                }
                                Err(err) => {
                                    let msg = format_direct_channel_error(
                                        &target.host,
                                        target.port,
                                        &err,
                                    );
                                    let err_reply =
                                        dynamic_connect_error_reply(target.protocol, &msg);
                                    let _ = client.tcp.write_all(&err_reply);
                                    let _ = client.tcp.shutdown(Shutdown::Both);
                                    self.push_error(msg);
                                }
                            }
                        }
                        HandshakeStep::TimedOut | HandshakeStep::Invalid => {
                            let dead = self.pending_dynamic.swap_remove(idx);
                            let _ = dead.tcp.shutdown(Shutdown::Both);
                        }
                    }
                }
                Err(err) if err.kind() == ErrorKind::WouldBlock => {
                    idx += 1;
                }
                Err(_) => {
                    let dead = self.pending_dynamic.swap_remove(idx);
                    let _ = dead.tcp.shutdown(Shutdown::Both);
                    activity = true;
                }
            }
        }
        activity
    }

    pub fn graceful_drain(&mut self, session: Option<&ssh2::Session>, timeout: Duration) {
        for entry in &mut self.rules {
            entry.local_listeners.clear();
            entry.remote_listener = None;
        }
        self.pending_dynamic.clear();
        if let Some(sess) = session {
            let deadline = Instant::now() + timeout;
            let _guard = NonBlockingGuard::enter(sess, false);
            while !self.streams.is_empty() && Instant::now() < deadline {
                let progressed = self.streams.pump_all(Instant::now());
                if !progressed {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }
        self.shutdown_all();
    }

    pub fn shutdown_all(&mut self) {
        self.streams.clear();
        self.pending_dynamic.clear();
        self.rules.clear();
    }

    pub fn scan_remote_ports(session: &ssh2::Session) -> Result<Vec<DetectedRemotePort>> {
        let _guard = NonBlockingGuard::enter(session, true);
        let _timeout = SessionTimeoutGuard::enter(session, SCAN_REMOTE_PORTS_TIMEOUT_MS);
        let ss_out = exec_capture(session, "ss -tlnp 2>/dev/null || netstat -tlnp 2>/dev/null")
            .unwrap_or_default();
        let docker_out = exec_capture(
            session,
            "docker ps --format '{{.Names}}\\t{{.Ports}}' 2>/dev/null",
        )
        .unwrap_or_default();
        Ok(parse_remote_listening_ports(&ss_out, &docker_out))
    }
}

impl Drop for ForwardManager {
    fn drop(&mut self) {
        self.shutdown_all();
    }
}

fn exec_capture(session: &ssh2::Session, command: &str) -> Result<String> {
    let mut channel = session.channel_session()?;
    channel.exec(command)?;
    let mut output = String::new();
    let mut buf = [0u8; 4096];
    let mut total = 0usize;
    const MAX_CAPTURE: usize = 256 * 1024;
    while total < MAX_CAPTURE {
        match channel.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let take = n.min(MAX_CAPTURE - total);
                output.push_str(&String::from_utf8_lossy(&buf[..take]));
                total += take;
            }
            Err(_) => break,
        }
    }
    let _close_timeout = SessionTimeoutGuard::enter(session, 1_000);
    let _ = channel.close();
    let _ = channel.wait_close();
    Ok(output)
}

fn normalize_bind_addr(raw: &str) -> String {
    let trimmed = raw.trim().trim_start_matches('[').trim_end_matches(']');
    let without_scope = trimmed.split('%').next().unwrap_or(trimmed);
    if without_scope == "*" || without_scope.is_empty() {
        "0.0.0.0".to_owned()
    } else {
        without_scope.to_owned()
    }
}

fn split_addr_port(token: &str) -> Option<(String, u16)> {
    let (addr_part, port_part) = token.rsplit_once(':')?;
    let port = port_part.parse::<u16>().ok()?;
    if port == 0 {
        return None;
    }
    Some((normalize_bind_addr(addr_part), port))
}

fn extract_ss_process(line: &str) -> String {
    if let Some(pos) = line.find("users:((\"") {
        let rest = &line[pos + 9..];
        if let Some(end) = rest.find('"') {
            return rest[..end].to_owned();
        }
    }
    String::new()
}

fn extract_netstat_process(col: Option<&str>) -> String {
    let Some(token) = col else {
        return String::new();
    };
    let trimmed = token.trim();
    if trimmed.is_empty() || trimmed == "-" {
        return String::new();
    }
    let name = trimmed
        .split_once('/')
        .map(|(_, proc_name)| proc_name)
        .unwrap_or(trimmed);
    name.trim().trim_end_matches(':').to_owned()
}

pub fn parse_remote_listening_ports(
    ss_output: &str,
    docker_output: &str,
) -> Vec<DetectedRemotePort> {
    let mut docker_by_port: HashMap<u16, (String, String)> = HashMap::new();
    for line in docker_output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (container, ports_part) = if let Some((name, ports)) = trimmed.split_once('\t') {
            (name.trim(), ports.trim())
        } else if let Some((name, ports)) = trimmed.split_once("  ") {
            (name.trim(), ports.trim())
        } else {
            continue;
        };
        if container.is_empty() || ports_part.is_empty() {
            continue;
        }
        for mapping in ports_part.split(',') {
            let mapping = mapping.trim();
            let Some((host_side, _container_side)) = mapping.split_once("->") else {
                continue;
            };
            if let Some((bind_addr, port)) = split_addr_port(host_side.trim()) {
                if port == 22 {
                    continue;
                }
                docker_by_port
                    .entry(port)
                    .or_insert_with(|| (container.to_owned(), bind_addr));
            }
        }
    }

    let mut results: Vec<DetectedRemotePort> = Vec::new();
    let mut seen: HashSet<(u16, String)> = HashSet::new();
    let mut seen_ports: HashSet<u16> = HashSet::new();

    for line in ss_output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cols: Vec<&str> = trimmed.split_whitespace().collect();
        if cols.len() < 4 {
            continue;
        }
        let (local_col, is_netstat) = if cols[0].eq_ignore_ascii_case("LISTEN") {
            (cols.get(3).copied(), false)
        } else if (cols[0].eq_ignore_ascii_case("tcp") || cols[0].eq_ignore_ascii_case("tcp6"))
            && cols.get(1).is_some_and(|s| s.eq_ignore_ascii_case("LISTEN"))
        {
            (cols.get(4).copied(), false)
        } else if (cols[0].eq_ignore_ascii_case("tcp") || cols[0].eq_ignore_ascii_case("tcp6"))
            && cols.get(5).is_some_and(|s| s.eq_ignore_ascii_case("LISTEN"))
        {
            (cols.get(3).copied(), true)
        } else {
            (None, false)
        };
        let Some(local_addr) = local_col else {
            continue;
        };
        let Some((bind_addr, port)) = split_addr_port(local_addr) else {
            continue;
        };
        if port == 22 {
            continue;
        }
        let process = if is_netstat {
            extract_netstat_process(cols.get(6).copied())
        } else {
            extract_ss_process(trimmed)
        };
        let key = (port, process.clone());
        if !seen.insert(key) {
            continue;
        }
        let container = docker_by_port.get(&port).map(|(name, _)| name.clone());
        seen_ports.insert(port);
        results.push(DetectedRemotePort {
            port,
            bind_addr,
            process,
            container,
        });
    }

    for (port, (container, bind_addr)) in docker_by_port {
        if port == 22 || seen_ports.contains(&port) {
            continue;
        }
        let process = "docker".to_owned();
        if seen.insert((port, process.clone())) {
            results.push(DetectedRemotePort {
                port,
                bind_addr,
                process,
                container: Some(container),
            });
        }
    }

    results.sort_by(|a, b| a.port.cmp(&b.port).then_with(|| a.process.cmp(&b.process)));
    results
}


