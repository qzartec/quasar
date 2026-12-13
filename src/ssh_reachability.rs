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

pub struct Monitor {
    entries: HashMap<String, Entry>,
    send: mpsc::Sender<(String, Instant, Probe)>,
    receive: mpsc::Receiver<(String, Instant, Probe)>,
}
const INTERVAL: Duration = Duration::from_secs(10);
impl Default for Monitor {
    fn default() -> Self {
        let (send, receive) = mpsc::channel();
        Self {
            entries: HashMap::new(),
            send,
            receive,
        }
    }
}
impl Monitor {
    pub(crate) fn watch(&mut self, hosts: &HashSet<&str>) {
        for &host in hosts {
            if !self.entries.contains_key(host) {
                self.entries.insert(host.to_owned(), Entry {
                    state: None,
                    last_probe: None,
                    pending: false,
                });
            }
        }
        self.poll(hosts);
    }

    pub(crate) fn state(&self, host: &str) -> Option<Probe> {
        self.entries.get(host).and_then(|entry| entry.state)
    }

    pub fn start(&mut self, host: &str) {
        self.entries.entry(host.to_owned()).or_insert(Entry {
            state: None,
            last_probe: None,
            pending: false,
        });
        self.launch(host, Instant::now());
    }
    fn launch(&mut self, host: &str, now: Instant) {
        if crate::network_proxy::connection_uses_proxy(host.trim_matches(['[', ']'])) {
            if let Some(entry) = self.entries.get_mut(host) {
                entry.state = Some(Probe::SkippedProxy);
                entry.last_probe = Some(now);
                entry.pending = false;
            }
            return;
        }
        if self.entries.values().filter(|entry| entry.pending).count() >= 8 {
            return;
        }
        let Some(entry) = self.entries.get_mut(host) else {
            return;
        };
        if !entry.ready(now) {
            return;
        }
        entry.pending = true;
        let host = host.to_owned();
        let send = self.send.clone();
        std::thread::spawn(move || {
            let (started, result) = probe(&host);
            let _ = send.send((host, started, result));
        });
    }
    pub fn poll(&mut self, open_hosts: &HashSet<&str>) {
        for (host, started, state) in self.receive.try_iter() {
            if let Some(entry) = self.entries.get_mut(&host) {
                entry.state = Some(state);
                entry.last_probe = Some(started);
                entry.pending = false;
            }
        }
        let now = Instant::now();
        self.entries
            .retain(|host, entry| open_hosts.contains(host.as_str()) || !entry.ready(now));
        let mut due: Vec<_> = self
            .entries
            .iter()
            .filter(|(host, entry)| open_hosts.contains(host.as_str()) && entry.ready(now))
            .map(|(host, entry)| (host.clone(), entry.last_probe))
            .collect();
        due.sort_unstable_by_key(|(_, last_probe)| *last_probe);
        for (host, _) in due {
            self.launch(&host, now);
        }
    }
    pub fn indicator(&self, ui: &mut egui::Ui, host: &str) {
        let Some(entry) = self.entries.get(host) else {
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
}

fn probe(host: &str) -> (Instant, Probe) {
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
        Some(ip) if crate::network_probe::echo_replied(ip) => Probe::Replied,
        Some(_) => Probe::NoReply,
        None => Probe::NoIpv4,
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

