use eframe::egui;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    net::{IpAddr, ToSocketAddrs},
    sync::{mpsc, Arc, Condvar, Mutex, OnceLock},
    time::{Duration, Instant},
};

struct Entry {
    state: Option<Probe>,
    last_probe: Option<Instant>,
    pending: bool,
    jump_spec: Option<String>,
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
    ViaJump,
}

impl Probe {
    pub(crate) fn color(self) -> egui::Color32 {
        match self {
            Self::Replied => egui::Color32::from_rgb(70, 190, 90),
            Self::NoReply => egui::Color32::from_rgb(220, 70, 70),
            Self::ViaJump => egui::Color32::from_rgb(100, 160, 220),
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

fn is_ip_literal(host: &str) -> bool {
    host.trim_matches(['[', ']']).parse::<IpAddr>().is_ok()
}

pub(crate) fn parse_first_jump_hop(jump_spec: &str) -> Option<(String, u16)> {
    let first = jump_spec.split(',').next()?.trim();
    if first.is_empty() {
        return None;
    }
    let host_port = first
        .rsplit_once('@')
        .map(|(_, rhs)| rhs)
        .unwrap_or(first)
        .trim();
    if host_port.is_empty() {
        return None;
    }
    if let Some(rest) = host_port.strip_prefix('[') {
        let (addr, after) = rest.split_once(']')?;
        let port = after
            .strip_prefix(':')
            .and_then(|p| p.parse::<u16>().ok())
            .map(normalize_port)
            .unwrap_or(DEFAULT_SSH_PORT);
        return (!addr.is_empty()).then(|| (addr.to_owned(), port));
    }
    if let Some((h, p)) = host_port.rsplit_once(':') {
        if let Ok(port) = p.parse::<u16>() {
            return (!h.is_empty()).then(|| (h.to_owned(), normalize_port(port)));
        }
    }
    Some((host_port.to_owned(), DEFAULT_SSH_PORT))
}

struct DnsResolveRequest {
    host: String,
    reply: mpsc::SyncSender<Vec<IpAddr>>,
}

struct DnsResolvePool {
    queue: Arc<(Mutex<VecDeque<DnsResolveRequest>>, Condvar)>,
}

fn dns_resolve_pool() -> &'static DnsResolvePool {
    static POOL: OnceLock<DnsResolvePool> = OnceLock::new();
    POOL.get_or_init(DnsResolvePool::start)
}

impl DnsResolvePool {
    fn start() -> Self {
        let queue = Arc::new((
            Mutex::new(VecDeque::<DnsResolveRequest>::new()),
            Condvar::new(),
        ));
        for idx in 0..DNS_POOL_WORKERS {
            let queue = Arc::clone(&queue);
            let _ = std::thread::Builder::new()
                .name(format!("reachability-dns-{idx}"))
                .spawn(move || loop {
                    let req = {
                        let (lock, cvar) = &*queue;
                        let mut items = lock
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        loop {
                            if let Some(req) = items.pop_front() {
                                break req;
                            }
                            items = cvar
                                .wait(items)
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                        }
                    };
                    let addrs = resolve_host_sync(&req.host);
                    let _ = req.reply.try_send(addrs);
                });
        }
        Self { queue }
    }

    fn resolve_timeout(&self, host: &str, timeout: Duration) -> Vec<IpAddr> {
        let (tx, rx) = mpsc::sync_channel(1);
        let (lock, cvar) = &*self.queue;
        {
            let mut items = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if items.len() >= MAX_DNS_QUEUE {
                return Vec::new();
            }
            items.push_back(DnsResolveRequest {
                host: host.to_owned(),
                reply: tx,
            });
            cvar.notify_one();
        }
        rx.recv_timeout(timeout).unwrap_or_default()
    }
}

fn resolve_host_sync(trimmed: &str) -> Vec<IpAddr> {
    let mut v4s = Vec::new();
    let mut v6s = Vec::new();
    if let Ok(addrs) = (trimmed, 0).to_socket_addrs() {
        for addr in addrs {
            match addr.ip() {
                IpAddr::V4(v4) => {
                    let ip = IpAddr::V4(v4);
                    if v4s.len() < 2 && !v4s.contains(&ip) {
                        v4s.push(ip);
                    }
                }
                IpAddr::V6(v6) => {
                    let ip = IpAddr::V6(v6);
                    if v6s.len() < 2 && !v6s.contains(&ip) {
                        v6s.push(ip);
                    }
                }
            }
            if v4s.len() >= 2 && v6s.len() >= 2 {
                break;
            }
        }
    }
    v4s.extend(v6s);
    v4s
}

struct ProbeTask {
    key: EndpointKey,
    port: u16,
    mode: MonitorMode,
    jump_spec: Option<String>,
    generation: u64,
    send: mpsc::Sender<(EndpointKey, u64, Instant, Probe)>,
}

struct ProbePool {
    queue: Arc<(Mutex<VecDeque<ProbeTask>>, Condvar)>,
}

fn probe_pool() -> &'static ProbePool {
    static POOL: OnceLock<ProbePool> = OnceLock::new();
    POOL.get_or_init(ProbePool::start)
}

impl ProbePool {
    fn start() -> Self {
        let queue = Arc::new((Mutex::new(VecDeque::<ProbeTask>::new()), Condvar::new()));
        for idx in 0..PROBE_POOL_WORKERS {
            let queue = Arc::clone(&queue);
            let _ = std::thread::Builder::new()
                .name(format!("reachability-probe-{idx}"))
                .spawn(move || loop {
                    let task = {
                        let (lock, cvar) = &*queue;
                        let mut items = lock
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        loop {
                            if let Some(task) = items.pop_front() {
                                break task;
                            }
                            items = cvar
                                .wait(items)
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                        }
                    };
                    let (started, result) = if let Some(jump) = task.jump_spec.as_deref() {
                        probe_jump_with_mode(jump, task.mode)
                    } else {
                        probe_with_mode(&task.key.0, task.port, task.mode)
                    };
                    let _ = task.send.send((task.key, task.generation, started, result));
                });
        }
        Self { queue }
    }

    fn schedule(&self, task: ProbeTask) {
        let (lock, cvar) = &*self.queue;
        let mut items = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        items.push_back(task);
        cvar.notify_one();
    }
}

pub struct Monitor {
    entries: HashMap<EndpointKey, Entry>,
    
    mode: MonitorMode,
    generation: u64,
    send: mpsc::Sender<(EndpointKey, u64, Instant, Probe)>,
    receive: mpsc::Receiver<(EndpointKey, u64, Instant, Probe)>,
}
const INTERVAL: Duration = Duration::from_secs(10);
const TCP_PROBE_TIMEOUT: Duration = Duration::from_millis(750);
const DNS_LOOKUP_TIMEOUT: Duration = Duration::from_secs(3);
const DEFAULT_SSH_PORT: u16 = 22;
const MAX_PENDING_TOTAL: usize = 12;
const MAX_PENDING_DNS: usize = 4;
const DNS_POOL_WORKERS: usize = 4;
const PROBE_POOL_WORKERS: usize = 8;
const MAX_DNS_QUEUE: usize = 64;
impl Default for Monitor {
    fn default() -> Self {
        let (send, receive) = mpsc::channel();
        Self {
            entries: HashMap::new(),
            
            mode: MonitorMode::default(),
            generation: 0,
            send,
            receive,
        }
    }
}
impl Monitor {
    

    pub fn set_mode(&mut self, mode: MonitorMode) {
        self.mode = mode;
    }

    

    

    

    #[allow(dead_code)]
    pub fn on_network_change(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        for entry in self.entries.values_mut() {
            entry.last_probe = None;
            entry.pending = false;
        }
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
            jump_spec: None,
        });
        self.launch(&key, Instant::now());
    }

    pub fn watch_endpoints(&mut self, endpoints: &[(String, u16)]) {
        self.watch_endpoints_with_jumps(endpoints, &[]);
    }

    #[allow(dead_code)]
    pub fn watch_endpoints_with_jumps(
        &mut self,
        endpoints: &[(String, u16)],
        jump_endpoints: &[(String, u16, String)],
    ) {
        let mut open: HashSet<EndpointKey> = endpoints
            .iter()
            .map(|(host, port)| (host.clone(), normalize_port(*port)))
            .collect();
        for (host, port, _) in jump_endpoints {
            open.insert((host.clone(), normalize_port(*port)));
        }
        if !crate::enterprise_policy::current().allow_ping {
            self.poll_endpoints(&open);
            return;
        }
        for (host, port) in endpoints {
            let key = (host.clone(), normalize_port(*port));
            self.entries
                .entry(key)
                .and_modify(|entry| entry.jump_spec = None)
                .or_insert(Entry {
                    state: None,
                    last_probe: None,
                    pending: false,
                    jump_spec: None,
                });
        }
        for (host, port, jump) in jump_endpoints {
            let key = (host.clone(), normalize_port(*port));
            let jump_trimmed = jump.trim().to_owned();
            let jump_opt = (!jump_trimmed.is_empty()).then_some(jump_trimmed);
            self.entries
                .entry(key)
                .and_modify(|entry| {
                    if entry.jump_spec != jump_opt {
                        entry.jump_spec = jump_opt.clone();
                        entry.last_probe = None;
                    }
                })
                .or_insert(Entry {
                    state: None,
                    last_probe: None,
                    pending: false,
                    jump_spec: jump_opt,
                });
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
        let tooltip = match entry.state {
            Some(Probe::Replied) => crate::i18n::text("msg.22d8da1e9f673237"),
            Some(Probe::NoReply) => crate::i18n::text("msg.3b321c01924fbd0b"),
            Some(Probe::NoIpv4) => crate::i18n::text("msg.5cefaf75e3799b7c"),
            Some(Probe::SkippedProxy) => crate::i18n::text("msg.de39ffc71b1208b1"),
            Some(Probe::ViaJump) => crate::i18n::text("msg.ea08e28552763d71"),
            None => crate::i18n::text("msg.f5450962ed55a54b"),
        };
        let color = entry.state.map_or(egui::Color32::GRAY, Probe::color);
        let (rect, response) = ui.allocate_exact_size(egui::vec2(14., 20.), egui::Sense::hover());
        ui.painter().circle_filled(rect.center(), 4., color);
        response.on_hover_text(tooltip);
    }

    

    

    

    fn launch(&mut self, key: &EndpointKey, now: Instant) {
        if !crate::enterprise_policy::current().allow_ping {
            return;
        }
        let (host, port) = key;
        let jump_spec = self.entries.get(key).and_then(|entry| entry.jump_spec.clone());
        let effective_host = jump_spec
            .as_deref()
            .and_then(parse_first_jump_hop)
            .map(|(h, _)| h)
            .unwrap_or_else(|| host.clone());
        if jump_spec.is_none()
            && crate::network_proxy::connection_uses_proxy(effective_host.trim_matches(['[', ']']))
        {
            if let Some(entry) = self.entries.get_mut(key) {
                entry.state = Some(Probe::SkippedProxy);
                entry.last_probe = Some(now);
                entry.pending = false;
            }
            return;
        }
        let pending_total = self.entries.values().filter(|entry| entry.pending).count();
        if pending_total >= MAX_PENDING_TOTAL {
            return;
        }
        let needs_dns = !is_ip_literal(&effective_host);
        if needs_dns {
            let pending_dns = self
                .entries
                .iter()
                .filter(|((k_host, _), entry)| {
                    if !entry.pending {
                        return false;
                    }
                    let target_host = entry
                        .jump_spec
                        .as_deref()
                        .and_then(parse_first_jump_hop)
                        .map(|(h, _)| h)
                        .unwrap_or_else(|| k_host.clone());
                    !is_ip_literal(&target_host)
                })
                .count();
            if pending_dns >= MAX_PENDING_DNS {
                return;
            }
        }
        let Some(entry) = self.entries.get_mut(key) else {
            return;
        };
        if !entry.ready(now) {
            return;
        }
        entry.pending = true;
        probe_pool().schedule(ProbeTask {
            key: key.clone(),
            port: *port,
            mode: self.mode,
            jump_spec,
            generation: self.generation,
            send: self.send.clone(),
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
        for (key, generation, started, state) in self.receive.try_iter() {
            if generation != self.generation {
                continue;
            }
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

pub(crate) fn probe_jump_with_mode(jump_spec: &str, mode: MonitorMode) -> (Instant, Probe) {
    if !crate::enterprise_policy::current().allow_ping {
        return (Instant::now(), Probe::SkippedProxy);
    }
    let Some((jump_host, jump_port)) = parse_first_jump_hop(jump_spec) else {
        return (Instant::now(), Probe::ViaJump);
    };
    if crate::network_proxy::connection_uses_proxy(jump_host.trim_matches(['[', ']'])) {
        return (Instant::now(), Probe::ViaJump);
    }
    let (started, result) = probe_with_mode(&jump_host, jump_port, mode);
    let mapped = match result {
        Probe::Replied | Probe::SkippedProxy | Probe::NoIpv4 => Probe::ViaJump,
        Probe::NoReply => Probe::NoReply,
        Probe::ViaJump => Probe::ViaJump,
    };
    (started, mapped)
}

fn probe_candidates(
    candidates: &[IpAddr],
    port: u16,
    mode: MonitorMode,
    mut echo_fn: impl FnMut(IpAddr) -> bool,
) -> Probe {
    if candidates.is_empty() {
        return Probe::NoIpv4;
    }
    for &ip in candidates {
        let ok = match mode {
            MonitorMode::IcmpOnly => echo_fn(ip),
            MonitorMode::TcpPort => tcp_port_replied(ip, port, TCP_PROBE_TIMEOUT),
            MonitorMode::AutoIcmpThenTcp => {
                echo_fn(ip) || tcp_port_replied(ip, port, TCP_PROBE_TIMEOUT)
            }
        };
        if ok {
            return Probe::Replied;
        }
    }
    Probe::NoReply
}

fn probe_with_echo(
    host: &str,
    port: u16,
    mode: MonitorMode,
    echo_fn: impl FnMut(IpAddr) -> bool,
) -> (Instant, Probe) {
    if !crate::enterprise_policy::current().allow_ping {
        return (Instant::now(), Probe::SkippedProxy);
    }
    let trimmed = host.trim_matches(['[', ']']);
    if crate::network_proxy::connection_uses_proxy(trimmed) {
        return (Instant::now(), Probe::SkippedProxy);
    }
    let candidates = if let Ok(ip) = trimmed.parse::<IpAddr>() {
        vec![ip]
    } else {
        dns_resolve_pool().resolve_timeout(trimmed, DNS_LOOKUP_TIMEOUT)
    };
    let started = Instant::now();
    let result = probe_candidates(&candidates, port, mode, echo_fn);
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

