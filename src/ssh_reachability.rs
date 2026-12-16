use eframe::egui;
use std::{
    collections::{HashMap, HashSet},
    net::ToSocketAddrs,
    sync::mpsc,
    time::{Duration, Instant},
};

struct Entry {
    state: Option<Probe>,
    last_probe: Option<Instant>,
    pending: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MonitorMode {
    #[default]
    AutoIcmpThenTcp,
    IcmpOnly,
    TcpPort,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Probe {
    Replied,
    NoReply,
    NoIpv4,
    SkippedProxy,
}

impl Probe {
    pub(crate) fn color(self) -> egui::Color32 {
        match self {
            Self::Replied => egui::Color32::from_rgb(70, 190, 90),
            Self::NoReply => egui::Color32::from_rgb(220, 70, 70),
            Self::NoIpv4 | Self::SkippedProxy => egui::Color32::GRAY,
        }
    }
}

type EndpointKey = (String, u16);

fn normalize_port(port: u16) -> u16 {
    if port == 0 {
        DEFAULT_SSH_PORT
    } else {
        port
    }
}

pub struct Monitor {
    entries: HashMap<EndpointKey, Entry>,
    
    mode: MonitorMode,
    send: mpsc::Sender<(EndpointKey, Instant, Probe)>,
    receive: mpsc::Receiver<(EndpointKey, Instant, Probe)>,
}
const INTERVAL: Duration = Duration::from_secs(10);
const TCP_PROBE_TIMEOUT: Duration = Duration::from_millis(750);
const DEFAULT_SSH_PORT: u16 = 22;
impl Default for Monitor {
    fn default() -> Self {
        let (send, receive) = mpsc::channel();
        Self {
            entries: HashMap::new(),
            
            mode: MonitorMode::default(),
            send,
            receive,
        }
    }
}
impl Monitor {
    

    pub fn set_mode(&mut self, mode: MonitorMode) {
        self.mode = mode;
    }

    

    

    

    pub fn start_endpoint(&mut self, host: &str, port: u16) {
        if !crate::enterprise_policy::current().allow_ping {
            return;
        }
        let key = (host.to_owned(), normalize_port(port));
        self.entries.entry(key.clone()).or_insert(Entry {
            state: None,
            last_probe: None,
            pending: false,
        });
        self.launch(&key, Instant::now());
    }

    pub fn watch_endpoints(&mut self, endpoints: &[(String, u16)]) {
        let open: HashSet<EndpointKey> = endpoints
            .iter()
            .map(|(host, port)| (host.clone(), normalize_port(*port)))
            .collect();
        if !crate::enterprise_policy::current().allow_ping {
            self.poll_endpoints(&open);
            return;
        }
        for key in &open {
            if !self.entries.contains_key(key) {
                self.entries.insert(
                    key.clone(),
                    Entry {
                        state: None,
                        last_probe: None,
                        pending: false,
                    },
                );
            }
        }
        self.poll_endpoints(&open);
    }

    pub(crate) fn state_endpoint(&self, host: &str, port: u16) -> Option<Probe> {
        if !crate::enterprise_policy::current().allow_ping {
            return None;
        }
        self.entries
            .get(&(host.to_owned(), normalize_port(port)))
            .and_then(|entry| entry.state)
    }

    pub fn indicator_endpoint(&self, ui: &mut egui::Ui, host: &str, port: u16) {
        if !crate::enterprise_policy::current().allow_ping {
            return;
        }
        let Some(entry) = self.entries.get(&(host.to_owned(), normalize_port(port))) else {
            return;
        };
        let key = match entry.state {
            Some(Probe::Replied) => "msg.22d8da1e9f673237",
            Some(Probe::NoReply) => "msg.3b321c01924fbd0b",
            Some(Probe::NoIpv4) => "msg.5cefaf75e3799b7c",
            Some(Probe::SkippedProxy) => "msg.de39ffc71b1208b1",
            None => "msg.f5450962ed55a54b",
        };
        let color = entry.state.map_or(egui::Color32::GRAY, Probe::color);
        let (rect, response) = ui.allocate_exact_size(egui::vec2(14., 20.), egui::Sense::hover());
        ui.painter().circle_filled(rect.center(), 4., color);
        response.on_hover_text(crate::i18n::text(key));
    }

    

    

    

    fn launch(&mut self, key: &EndpointKey, now: Instant) {
        if !crate::enterprise_policy::current().allow_ping {
            return;
        }
        let (host, port) = key;
        if crate::network_proxy::connection_uses_proxy(host.trim_matches(['[', ']'])) {
            if let Some(entry) = self.entries.get_mut(key) {
                entry.state = Some(Probe::SkippedProxy);
                entry.last_probe = Some(now);
                entry.pending = false;
            }
            return;
        }
        if self.entries.values().filter(|entry| entry.pending).count() >= 8 {
            return;
        }
        let Some(entry) = self.entries.get_mut(key) else {
            return;
        };
        if !entry.ready(now) {
            return;
        }
        entry.pending = true;
        let port = *port;
        let mode = self.mode;
        let key_owned = key.clone();
        let send = self.send.clone();
        std::thread::spawn(move || {
            let (started, result) = probe_with_mode(&key_owned.0, port, mode);
            let _ = send.send((key_owned, started, result));
        });
    }

    pub fn poll_endpoints(&mut self, open_endpoints: &HashSet<EndpointKey>) {
        if !crate::enterprise_policy::current().allow_ping {
            while self.receive.try_recv().is_ok() {}
            for entry in self.entries.values_mut() {
                entry.state = None;
                entry.pending = false;
            }
            return;
        }
        for (key, started, state) in self.receive.try_iter() {
            if let Some(entry) = self.entries.get_mut(&key) {
                entry.state = Some(state);
                entry.last_probe = Some(started);
                entry.pending = false;
            }
        }
        let now = Instant::now();
        self.entries
            .retain(|key, entry| open_endpoints.contains(key) || !entry.ready(now));
        let mut due: Vec<_> = self
            .entries
            .iter()
            .filter(|(key, entry)| open_endpoints.contains(*key) && entry.ready(now))
            .map(|(key, entry)| (key.clone(), entry.last_probe))
            .collect();
        due.sort_unstable_by_key(|(_, last_probe)| *last_probe);
        for (key, _) in due {
            self.launch(&key, now);
        }
    }

    
}

fn tcp_port_replied(ip: std::net::IpAddr, port: u16, timeout: Duration) -> bool {
    let target = std::net::SocketAddr::new(ip, if port == 0 { DEFAULT_SSH_PORT } else { port });
    std::net::TcpStream::connect_timeout(&target, timeout).is_ok()
}



pub(crate) fn probe_with_mode(host: &str, port: u16, mode: MonitorMode) -> (Instant, Probe) {
    probe_with_echo(host, port, mode, crate::network_probe::echo_replied)
}

fn probe_with_echo(
    host: &str,
    port: u16,
    mode: MonitorMode,
    echo_fn: impl FnOnce(std::net::IpAddr) -> bool,
) -> (Instant, Probe) {
    if !crate::enterprise_policy::current().allow_ping {
        return (Instant::now(), Probe::SkippedProxy);
    }
    let trimmed = host.trim_matches(['[', ']']);
    if crate::network_proxy::connection_uses_proxy(trimmed) {
        return (Instant::now(), Probe::SkippedProxy);
    }
    let mut ipv4 = None;
    let mut ipv6 = None;
    if let Ok(ip) = trimmed.parse::<std::net::IpAddr>() {
        match ip {
            std::net::IpAddr::V4(v4) => ipv4 = Some(std::net::IpAddr::V4(v4)),
            std::net::IpAddr::V6(v6) => ipv6 = Some(std::net::IpAddr::V6(v6)),
        }
    } else if let Ok(addrs) = (trimmed, 0).to_socket_addrs() {
        for addr in addrs {
            match addr.ip() {
                std::net::IpAddr::V4(v4) if ipv4.is_none() => {
                    ipv4 = Some(std::net::IpAddr::V4(v4));
                }
                std::net::IpAddr::V6(v6) if ipv6.is_none() => {
                    ipv6 = Some(std::net::IpAddr::V6(v6));
                }
                _ => {}
            }
        }
    }
    let address = ipv4.or(ipv6);
    let started = Instant::now();
    let result = match address {
        None => Probe::NoIpv4,
        Some(ip) => match mode {
            MonitorMode::IcmpOnly => {
                if echo_fn(ip) {
                    Probe::Replied
                } else {
                    Probe::NoReply
                }
            }
            MonitorMode::TcpPort => {
                if tcp_port_replied(ip, port, TCP_PROBE_TIMEOUT) {
                    Probe::Replied
                } else {
                    Probe::NoReply
                }
            }
            MonitorMode::AutoIcmpThenTcp => {
                if echo_fn(ip) || tcp_port_replied(ip, port, TCP_PROBE_TIMEOUT) {
                    Probe::Replied
                } else {
                    Probe::NoReply
                }
            }
        },
    };
    (started, result)
}

impl Entry {
    fn ready(&self, now: Instant) -> bool {
        !self.pending
            && self
                .last_probe
                .is_none_or(|last| now.saturating_duration_since(last) >= INTERVAL)
    }
}

