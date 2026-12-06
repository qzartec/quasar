mod ping_monitor;
#[derive(Debug)]
pub(crate) struct NetworkError(pub &'static str);
impl std::fmt::Display for NetworkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(crate::i18n::text(self.0))
    }
}
impl std::error::Error for NetworkError {}
use crate::network_probe::{self, Echo, Port};
use anyhow::{bail, ensure, Context, Result};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    net::{IpAddr, Ipv4Addr},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::Duration,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Subnet {
    pub ip: Ipv4Addr,
    pub prefix: u8,
    pub interface: String,
    pub gateway: String,
}
impl Subnet {
    fn from_cidr(value: &str) -> Result<Self> {
        let invalid = || NetworkError("msg.69a654b303c706de");
        let (ip, prefix) = value.trim().split_once('/').ok_or_else(invalid)?;
        let subnet = Self {
            ip: ip.parse().map_err(|_| invalid())?,
            prefix: prefix.parse().map_err(|_| invalid())?,
            interface: String::new(),
            gateway: String::new(),
        };
        subnet.bounds()?;
        let mask = u32::MAX << (32 - subnet.prefix);
        Ok(Self {
            ip: Ipv4Addr::from(u32::from(subnet.ip) & mask),
            ..subnet
        })
    }
    fn bounds(&self) -> Result<(u32, u32)> {
        ensure!(
            (1..=32).contains(&self.prefix),
            crate::network_diagnostics::NetworkError("msg.555439f12dbaa087")
        );
        let mask = u32::MAX << (32 - self.prefix);
        let first = u32::from(self.ip) & mask;
        let last = first | !mask;
        ensure!(
            local(self.ip) && local(Ipv4Addr::from(first)) && local(Ipv4Addr::from(last)),
            crate::network_diagnostics::NetworkError("msg.59a912a275a398d6")
        );
        Ok(if self.prefix < 31 {
            (first + 1, last - 1)
        } else {
            (first, last)
        })
    }
    fn contains(&self, ip: Ipv4Addr) -> bool {
        self.bounds()
            .is_ok_and(|(a, b)| (a..=b).contains(&u32::from(ip)))
    }
    fn label(&self) -> String {
        if self.interface.is_empty() {
            format!("{}/{}", self.ip, self.prefix)
        } else {
            format!("{}/{} · {}", self.ip, self.prefix, self.interface)
        }
    }
}
fn local(ip: Ipv4Addr) -> bool {
    ip.is_private() || ip.is_link_local()
}

fn resolve_target(target: &str, stop: &AtomicBool) -> Result<IpAddr> {
    let trimmed = target.trim().trim_matches(['[', ']']);
    if let Ok(ip) = trimmed.parse::<IpAddr>() {
        ensure!(
            !stop.load(Ordering::Relaxed),
            crate::network_diagnostics::NetworkError("msg.d2531350c71e2e66")
        );
        let valid = match ip {
            IpAddr::V4(v4) => !v4.is_unspecified() && !v4.is_multicast() && !v4.is_broadcast(),
            IpAddr::V6(v6) => !v6.is_unspecified() && !v6.is_multicast(),
        };
        ensure!(valid, crate::network_diagnostics::NetworkError("msg.f3589c9aafffa0c0"));
        return Ok(ip);
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let lookup = tokio::net::lookup_host((trimmed, 0));
        tokio::pin!(lookup);
        let deadline = tokio::time::sleep(Duration::from_secs(8));
        tokio::pin!(deadline);
        loop {
            ensure!(!stop.load(Ordering::Relaxed), crate::network_diagnostics::NetworkError("msg.d2531350c71e2e66"));
            tokio::select! {
                result = &mut lookup => {
                    let addrs: Vec<IpAddr> = result
                        .context(crate::network_diagnostics::NetworkError("msg.1e1bc20e781eb375"))?
                        .map(|a| a.ip())
                        .collect();
                    let v4 = addrs.iter().copied().find(|ip| matches!(ip, IpAddr::V4(v4) if !v4.is_unspecified() && !v4.is_multicast() && !v4.is_broadcast()));
                    let v6 = addrs.iter().copied().find(|ip| matches!(ip, IpAddr::V6(v6) if !v6.is_unspecified() && !v6.is_multicast()));
                    return v4.or(v6).context(crate::network_diagnostics::NetworkError("msg.f3589c9aafffa0c0"));
                },
                _ = &mut deadline => bail!(crate::network_diagnostics::NetworkError("msg.fbd8ea24db55a279")),
                _ = tokio::time::sleep(Duration::from_millis(50)) => {}
            }
        }
    })
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Host {
    pub ip: String,
    pub mac: String,
    pub name: String,
    pub subnet: String,
    pub interface: String,
    #[serde(default)]
    pub system: String,
    #[serde(default)]
    pub addresses: Vec<String>,
    pub discovery: String,
    pub latency_ms: Option<u32>,
    pub ports: Vec<Port>,
    pub observed: String,
    #[serde(skip)]
    pub(crate) discovery_key: Option<&'static str>,
    #[serde(skip)]
    pub(crate) system_hint: Option<SystemHint>,
}

#[derive(Clone, Debug)]
pub(crate) enum SystemHint {
    Banner(&'static str),
    WindowsServices,
}
impl SystemHint {
    fn display(&self) -> String {
        match self {
            Self::Banner(system) => crate::tr_format!("msg.b7fef74dcd23909f", system = system),
            Self::WindowsServices => crate::i18n::text("msg.fa8902327284016b").into(),
        }
    }
}
impl Host {
    fn localize(&mut self) {
        if let Some(key) = self.discovery_key {
            self.discovery = crate::i18n::text(key).to_owned();
        }
        if let Some(hint) = &self.system_hint {
            self.system = hint.display();
        }
    }
}

enum ScanTask {
    Discover(Ipv4Addr, Subnet),
    Ports(Ipv4Addr, u16, u16),
    Information(Ipv4Addr),
}
struct ScanPlan {
    addresses: Vec<(Ipv4Addr, Subnet)>,
    subnets: Vec<Subnet>,
    ports: bool,
    information: bool,
    first: u16,
    last: u16,
    worker_count: usize,
    manual: bool,
}

fn scan_addresses(subnets: &[Subnet]) -> Result<Vec<(Ipv4Addr, Subnet)>> {
    const ADDRESS_LIMIT: usize = 65_536;
    let mut addresses = BTreeMap::new();
    for subnet in subnets {
        let (first, last) = subnet.bounds()?;
        ensure!(
            (last - first) < ADDRESS_LIMIT as u32,
            NetworkError("msg.4b78b0b81fae6250")
        );
        for address in first..=last {
            addresses
                .entry(Ipv4Addr::from(address))
                .or_insert_with(|| subnet.clone());
            ensure!(
                addresses.len() <= ADDRESS_LIMIT,
                NetworkError("msg.2275631de40e7979")
            );
        }
    }
    ensure!(!addresses.is_empty(), NetworkError("msg.2275631de40e7979"));
    Ok(addresses.into_iter().collect())
}
trait TopologyBackend: Sync {
    fn link_address(&self, ip: Ipv4Addr) -> Option<String>;
    fn echo(&self, ip: Ipv4Addr) -> Result<Echo>;
    fn probe(&self, ip: Ipv4Addr, port: u16, timeout: Duration, information: bool) -> Option<Port>;
    fn name(&self, ip: Ipv4Addr) -> Option<String>;
    fn neighbors(&self, stop: &AtomicBool) -> BTreeMap<String, (String, String)>;
}
struct RealTopology;
impl TopologyBackend for RealTopology {
    fn link_address(&self, ip: Ipv4Addr) -> Option<String> {
        network_probe::link_address(ip)
    }
    fn echo(&self, ip: Ipv4Addr) -> Result<Echo> {
        network_probe::echo(IpAddr::V4(ip), 64, 450)
    }
    fn probe(&self, ip: Ipv4Addr, port: u16, timeout: Duration, information: bool) -> Option<Port> {
        network_probe::probe(IpAddr::V4(ip), port, timeout, information)
    }
    fn name(&self, ip: Ipv4Addr) -> Option<String> {
        network_probe::netbios_name(ip)
    }
    fn neighbors(&self, stop: &AtomicBool) -> BTreeMap<String, (String, String)> {
        neighbors(stop)
    }
}
fn run_topology(
    plan: ScanPlan,
    stop: &AtomicBool,
    send: &mpsc::Sender<Event>,
    backend: &impl TopologyBackend,
) -> Result<()> {
    let ScanPlan {
        addresses,
        subnets,
        ports,
        information,
        first,
        last,
        worker_count,
        manual,
    } = plan;
    ensure!(
        first > 0 && first <= last,
        crate::network_diagnostics::NetworkError("msg.738c0a74f7070d20")
    );
    let workers = worker_count.clamp(1, 100);
    let total = addresses.len();
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let hosts = Mutex::new(BTreeMap::<Ipv4Addr, Host>::new());
    let _ = send.send(Event::Stage(1, 0, total));
    thread::scope(|scope| {
        for _ in 0..workers {
            let (addresses, next, done, hosts) = (&addresses, &next, &done, &hosts);
            scope.spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some((ip, subnet)) = addresses.get(index) else {
                        break;
                    };
                    let mac = if manual {
                        None
                    } else {
                        backend.link_address(*ip)
                    };
                    let own = !manual && *ip == subnet.ip;
                    let echo = if manual || mac.is_some() || own {
                        backend
                            .echo(*ip)
                            .ok()
                            .filter(|e| e.status == 0 && e.ip == ip.to_string())
                    } else {
                        None
                    };
                    if mac.is_some() || own || (manual && echo.is_some()) {
                        let discovery_key = if own {
                            "msg.be3e636ed8980e91"
                        } else if manual {
                            "msg.75e38a3c567f5baf"
                        } else {
                            "msg.a98c891870237de9"
                        };
                        let host = Host {
                            ip: ip.to_string(),
                            mac: mac.unwrap_or_default(),
                            subnet: subnet.label(),
                            interface: subnet.interface.clone(),
                            discovery: crate::i18n::text(discovery_key).into(),
                            discovery_key: Some(discovery_key),
                            latency_ms: echo.and_then(|e| e.rtt_ms),
                            observed: chrono::Utc::now().to_rfc3339(),
                            ..Default::default()
                        };
                        hosts
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .insert(*ip, host);
                    }
                    let count = done.fetch_add(1, Ordering::Relaxed) + 1;
                    let _ = send.send(Event::Stage(1, count, total));
                }
            });
        }
    });
    ensure!(
        !stop.load(Ordering::Relaxed),
        crate::network_diagnostics::NetworkError("msg.bf9060c43cea4af8")
    );
    let mut discovered = hosts.lock().unwrap_or_else(|e| e.into_inner());
    let gateway_macs: Vec<_> = subnets
        .iter()
        .filter_map(|s| s.gateway.parse::<Ipv4Addr>().ok())
        .filter_map(|ip| {
            discovered
                .get(&ip)
                .filter(|h| !h.mac.is_empty())
                .map(|h| (ip, h.mac.clone()))
        })
        .collect();
    discovered.retain(|ip, h| {
        !gateway_macs.iter().any(|(gateway, mac)| {
            ip != gateway && h.mac == *mac && !subnets.iter().any(|s| s.ip == *ip)
        })
    });
    let mut unique = BTreeMap::<String, Host>::new();
    for (_, host) in std::mem::take(&mut *discovered) {
        let key = if host.mac.is_empty() {
            host.ip.clone()
        } else {
            host.mac.to_uppercase()
        };
        if let Some(previous) = unique.get_mut(&key) {
            previous.addresses.push(host.ip);
        } else {
            unique.insert(key, host);
        }
    }
    for (_, host) in unique {
        let Ok(ip) = host.ip.parse() else {
            continue;
        };
        let _ = send.send(Event::Host(host.clone()));
        discovered.insert(ip, host);
    }
    drop(discovered);
    let port_count = usize::from(last) - usize::from(first) + 1;
    let host_count = hosts.lock().unwrap_or_else(|e| e.into_inner()).len();
    let checks = if ports { host_count * port_count } else { 0 };
    ensure!(
        checks <= 1_048_576,
        crate::network_diagnostics::NetworkError("msg.658fc729391126a1")
    );
    let mut tasks = Vec::new();
    for ip in hosts.lock().unwrap_or_else(|e| e.into_inner()).keys() {
        if information {
            tasks.push(ScanTask::Information(*ip));
        }
        if ports {
            for start in (u32::from(first)..=u32::from(last)).step_by(8) {
                tasks.push(ScanTask::Ports(
                    *ip,
                    start as u16,
                    (start + 7).min(u32::from(last)) as u16,
                ));
            }
        }
    }
    let _ = send.send(Event::Stage(1, total, total));
    let _ = send.send(Event::Stage(2, 0, checks));
    let _ = send.send(Event::Stage(3, 0, if information { host_count } else { 0 }));
    let next = AtomicUsize::new(0);
    let port_done = AtomicUsize::new(0);
    let info_done = AtomicUsize::new(0);
    thread::scope(|scope| {
        for _ in 0..workers {
            let (next, tasks, hosts, port_done, info_done) =
                (&next, &tasks, &hosts, &port_done, &info_done);
            scope.spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(task) = tasks.get(index) else { break };
                    match *task {
                        ScanTask::Information(ip) => {
                            let name = backend.name(ip).unwrap_or_default();
                            if let Some(h) = hosts
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .get_mut(&ip)
                            {
                                h.name = name;
                                let _ = send.send(Event::Host(h.clone()));
                            }
                            let n = info_done.fetch_add(1, Ordering::Relaxed) + 1;
                            let _ = send.send(Event::Stage(3, n, host_count));
                        }
                        ScanTask::Ports(ip, from, to) => {
                            for port in from..=to {
                                if stop.load(Ordering::Relaxed) {
                                    break;
                                }
                                if let Some(port) =
                                    backend.probe(ip, port, Duration::from_millis(200), information)
                                {
                                    if let Some(h) = hosts
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .get_mut(&ip)
                                    {
                                        if let Some((hint, stronger)) =
                                            system_hint(std::slice::from_ref(&port))
                                        {
                                            if h.system.is_empty() || stronger {
                                                h.system = hint.display();
                                                h.system_hint = Some(hint);
                                            }
                                        }
                                        let mut update = h.clone();
                                        update.ports = vec![port];
                                        let _ = send.send(Event::Host(update));
                                    }
                                }
                                let n = port_done.fetch_add(1, Ordering::Relaxed) + 1;
                                if n % 32 == 0 || n == checks {
                                    let _ = send.send(Event::Stage(2, n, checks));
                                }
                            }
                        }
                        ScanTask::Discover(..) => unreachable!(),
                    }
                }
            });
        }
    });
    ensure!(
        !stop.load(Ordering::Relaxed),
        crate::network_diagnostics::NetworkError("msg.bf9060c43cea4af8")
    );
    Ok(())
}
fn system_hint(ports: &[Port]) -> Option<(SystemHint, bool)> {
    let banners = ports
        .iter()
        .map(|p| p.banner.to_lowercase())
        .collect::<Vec<_>>()
        .join(" ");
    for (marker, system) in [
        ("ubuntu", "Ubuntu"),
        ("debian", "Debian"),
        ("windows", "Windows"),
        ("freebsd", "FreeBSD"),
    ] {
        if banners.contains(marker) {
            return Some((SystemHint::Banner(system), true));
        }
    }
    if ports
        .iter()
        .any(|p| matches!(p.port, 135 | 139 | 445 | 3389 | 5985 | 5986))
    {
        return Some((SystemHint::WindowsServices, false));
    }
    None
}

#[derive(Clone, Default, Serialize)]
pub(crate) struct ExportFeedback {
    pub busy: bool,
    pub serial: u64,
    pub message: String,
    pub error: bool,
}
#[derive(Clone, Default, Serialize)]
pub(crate) struct Snapshot {
    pub hosts: Vec<Host>,
    pub subnets: Vec<Subnet>,
    pub trace: Vec<Echo>,
    pub status: String,
    pub scanning: bool,
    pub tracing: bool,
    pub analyzing: bool,
    pub export: ExportFeedback,
}

#[derive(Default)]
enum ScanStatus {
    #[default]
    Empty,
    Discovering,
    InterfacesStopped,
    Progress {
        done: usize,
        total: usize,
        found: usize,
    },
    Complete(usize),
    Stopped,
}
impl ScanStatus {
    fn display(&self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Discovering => crate::i18n::text("msg.7274def61155be8b").into(),
            Self::InterfacesStopped => crate::i18n::text("msg.90dae2bf7bd0a56b").into(),
            Self::Progress { done, total, found } => {
                crate::tr_format!("msg.f032cb8d12966d6e", found, done = done, total = total)
            }
            Self::Complete(count) => crate::tr_format!("msg.678cd903bba0fb6e", count),
            Self::Stopped => crate::i18n::text("msg.3028fa0907c0ffb8").into(),
        }
    }
}
#[derive(Default)]
enum ExportMessage {
    #[default]
    Empty,
    Saved,
    Canceled,
    Failed(anyhow::Error),
}
impl ExportMessage {
    fn display(&self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Saved => crate::i18n::text("msg.e68702f64aa95aee").into(),
            Self::Canceled => crate::i18n::text("msg.1637675005db4afb").into(),
            Self::Failed(error) => crate::tr_format!("msg.b6275a2c78df29a4", error = error),
        }
    }
}

enum Event {
    Subnets(Result<Vec<Subnet>>),
    Host(Host),
    Progress(usize, usize),
    Finished(Result<()>),
    Echo(Result<Echo>),
    Geo(Result<(String, usize)>),
    Stage(usize, usize, usize),
    Resolved(String),
    PingResolved(IpAddr),
}
#[derive(Clone, Debug, PartialEq)]
enum PingLine {
    
    Start {
        time: String,
        address: String,
    },
    Reply {
        time: String,
        sequence: u64,
        target: String,
        ip: String,
        rtt: u32,
        status: u32,
    },
}
impl PingLine {
    fn display(&self) -> String {
        match self {
            
            Self::Start { time, address } => {
                crate::tr_format!("msg.df68e998433ca7bd", time, address)
            }
            Self::Reply {
                time,
                sequence,
                target,
                ip,
                rtt,
                status,
            } => {
                let message = if *status == 0 {
                    if target == ip {
                        crate::tr_format!("msg.3f5f57046cf1b78a", ip, rtt)
                    } else {
                        crate::tr_format!(
                            "msg.7b9cd626e1db49b4",
                            target = target,
                            ip = ip,
                            rtt = rtt
                        )
                    }
                } else if *status == 11010 {
                    crate::tr_format!("msg.19b2ae22513f9a6d", target)
                } else {
                    format!(
                        "{}: {} (ICMP {})",
                        target,
                        network_probe::status_text(*status),
                        status
                    )
                };
                format!("[{time}] #{sequence:06}  {message}")
            }
        }
    }
    
    
}
struct Job<T = Event> {
    cancel: Arc<AtomicBool>,
    receive: mpsc::Receiver<T>,
}
impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

pub(crate) struct Manager {
    pub visible: bool,
    pub ping_visible: bool,
    pub trace_visible: bool,
    pub map_visible: bool,
    ping_monitor: ping_monitor::Monitor,
    ping_address: String,
    active_ping_ip: String,
    trace_address: String,
    hop_limit: u8,
    subnets: Vec<Subnet>,
    selected: BTreeSet<usize>,
    cidr: String,
    hosts: Vec<Host>,
    ports: bool,
    information: bool,
    job: Option<Job>,
    ping: Option<Job>,
    trace_job: Option<Job>,
    ping_rtt: RttStats,
    scan_threads: usize,
    trace: Vec<Echo>,
    ping_log: VecDeque<PingLine>,
    ping_sent: u64,
    ping_received: u64,
    error: String,
    error_detail: Option<(String, anyhow::Error)>,
    status: ScanStatus,
    shared: Arc<Mutex<Snapshot>>,
    web: Option<crate::network_map::Server>,
    port_from: u16,
    port_to: u16,
    results_visible: bool,
    stages: [(usize, usize); 4],
    active_stage: usize,
    topology_done: bool,
    trace_completed: bool,
    map_ready: bool,
    topology_view: crate::network_embedded::View,
    trace_view: crate::network_embedded::View,
    geo: Option<Job>,
    map_points: String,
    export_job: Option<mpsc::Receiver<Result<bool>>>,
    export_task: Option<crate::network_xlsx::ExportTask>,
    export_requested: bool,
    export_feedback: ExportFeedback,
    export_message: ExportMessage,
    snapshot_dirty: bool,
    snapshot_language: Option<crate::i18n::Language>,
}
impl Default for Manager {
    fn default() -> Self {
        Self {
            visible: Default::default(),
            ping_visible: Default::default(),
            trace_visible: Default::default(),
            map_visible: Default::default(),
            ping_monitor: Default::default(),
            ping_address: Default::default(),
            active_ping_ip: Default::default(),
            trace_address: Default::default(),
            hop_limit: 64,
            subnets: Default::default(),
            selected: Default::default(),
            cidr: Default::default(),
            hosts: Default::default(),
            ports: true,
            information: true,
            job: Default::default(),
            ping: Default::default(),
            trace_job: Default::default(),
            ping_rtt: Default::default(),
            scan_threads: 10,
            trace: Default::default(),
            ping_log: Default::default(),
            ping_sent: Default::default(),
            ping_received: Default::default(),
            error: Default::default(),
            error_detail: None,
            status: Default::default(),
            shared: Default::default(),
            web: Default::default(),
            port_from: 1,
            port_to: 1000,
            results_visible: Default::default(),
            stages: Default::default(),
            active_stage: Default::default(),
            topology_done: Default::default(),
            trace_completed: Default::default(),
            map_ready: Default::default(),
            topology_view: Default::default(),
            trace_view: Default::default(),
            geo: Default::default(),
            export_job: Default::default(),
            export_task: None,
            export_requested: false,
            export_feedback: Default::default(),
            export_message: Default::default(),
            map_points: Default::default(),
            snapshot_dirty: true,
            snapshot_language: None,
        }
    }
}

#[derive(Default)]
struct RttStats {
    count: u64,
    sum: u64,
    min: Option<u32>,
    max: Option<u32>,
}
impl RttStats {
    fn record(&mut self, echo: &Echo) {
        if echo.status == 0 {
            if let Some(rtt) = echo.rtt_ms {
                self.count += 1;
                self.sum += u64::from(rtt);
                self.min = Some(self.min.map_or(rtt, |v| v.min(rtt)));
                self.max = Some(self.max.map_or(rtt, |v| v.max(rtt)));
            }
        }
    }
    fn text(&self) -> String {
        if self.count == 0 {
            crate::i18n::text("msg.8b94e8fda48cea06").into()
        } else {
            crate::tr_format!(
                "msg.07ae81eb70dc8e9a",
                self.sum as f64 / self.count as f64,
                self.min.unwrap_or(0),
                self.max.unwrap_or(0)
            )
        }
    }
    fn average(&self) -> Option<f64> {
        (self.count > 0).then(|| self.sum as f64 / self.count as f64)
    }
    fn minimum(&self) -> Option<u32> {
        self.min
    }
    fn maximum(&self) -> Option<u32> {
        self.max
    }
}

fn trace_route(
    ip: IpAddr,
    limit: u8,
    stop: &AtomicBool,
    mut probe: impl FnMut(u8) -> Result<Echo>,
    mut emit: impl FnMut(Echo) -> bool,
) -> Result<()> {
    for ttl in 1..=limit.max(1) {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let reply = probe(ttl)?;
        let reached = reply.status == 0 && reply.ip == ip.to_string();
        if stop.load(Ordering::Relaxed) || !emit(reply) || reached {
            break;
        }
    }
    Ok(())
}

#[cfg(windows)]
pub(crate) fn windows_powershell_path() -> std::path::PathBuf {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buffer = vec![0u16; 260];
    let mut len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) };
    if len as usize >= buffer.len() {
        buffer.resize(len as usize + 1, 0);
        len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) };
    }
    if len > 0 && (len as usize) < buffer.len() {
        let dir = std::ffi::OsString::from_wide(&buffer[..len as usize]);
        return std::path::PathBuf::from(dir).join("WindowsPowerShell\\v1.0\\powershell.exe");
    }
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    std::path::PathBuf::from(root).join("System32\\WindowsPowerShell\\v1.0\\powershell.exe")
}

fn hidden_command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    let mut command = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    command
}
#[cfg(windows)]
fn system_json(script: &str, stop: &AtomicBool) -> Result<Vec<u8>> {
    use std::io::Read;
    let child = hidden_command(windows_powershell_path())
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    struct Child(std::process::Child);
    impl Drop for Child {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut child = Child(child);
    let stdout = child
        .0
        .stdout
        .take()
        .context(crate::network_diagnostics::NetworkError(
            "msg.63463398c075fd95",
        ))?;
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout
            .take(1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map(|_| bytes)
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    let status = loop {
        if stop.load(Ordering::Relaxed) || std::time::Instant::now() >= deadline {
            let _ = child.0.kill();
            break child.0.wait()?;
        }
        if let Some(status) = child.0.try_wait()? {
            break status;
        }
        thread::sleep(Duration::from_millis(25));
    };
    let bytes = reader.join().map_err(|_| {
        anyhow::anyhow!(crate::network_diagnostics::NetworkError(
            "msg.2e7b3737352f999a"
        ))
    })??;
    ensure!(
        !stop.load(Ordering::Relaxed),
        crate::network_diagnostics::NetworkError("msg.6862e8da8c9759e1")
    );
    ensure!(
        status.success(),
        crate::network_diagnostics::NetworkError("msg.bf255c2d306942fd")
    );
    ensure!(
        bytes.len() <= 1024 * 1024,
        crate::network_diagnostics::NetworkError("msg.952bfd45f2b6e518")
    );
    Ok(bytes)
}
fn discover_subnets(stop: &AtomicBool) -> Result<Vec<Subnet>> {
    #[cfg(windows)]
    {
        let script = "$ErrorActionPreference='Stop';[Console]::OutputEncoding=[Text.UTF8Encoding]::new(); $rows=@(Get-NetIPAddress -AddressFamily IPv4 | Where-Object { $_.AddressState -eq 'Preferred' -and $_.InterfaceAlias -notmatch 'Loopback' } | ForEach-Object { $g=Get-NetRoute -InterfaceIndex $_.InterfaceIndex -DestinationPrefix '0.0.0.0/0' -ErrorAction SilentlyContinue | Select-Object -First 1; @{ip=$_.IPAddress;prefix=[int]$_.PrefixLength;interface=$_.InterfaceAlias;gateway=[string]$g.NextHop} }); ConvertTo-Json -InputObject $rows -Compress";
        let output = system_json(script, stop)?;
        let mut subnets: Vec<Subnet> = serde_json::from_slice(&output).context(
            crate::network_diagnostics::NetworkError("msg.4348d1f36064e1d7"),
        )?;
        subnets.retain(|s| s.bounds().is_ok());
        subnets.sort_by_key(|s| (s.ip, s.prefix));
        ensure!(
            !subnets.is_empty(),
            crate::network_diagnostics::NetworkError("msg.5004b0d043df4792")
        );
        Ok(subnets)
    }
    #[cfg(not(windows))]
    {
        bail!(crate::network_diagnostics::NetworkError(
            "msg.12ac11962842d0a9"
        ))
    }
}
fn neighbors(stop: &AtomicBool) -> BTreeMap<String, (String, String)> {
    #[cfg(windows)]
    {
        let script = "[Console]::OutputEncoding=[Text.UTF8Encoding]::new(); @(Get-NetNeighbor -AddressFamily IPv4 -ErrorAction SilentlyContinue | Where-Object { $_.LinkLayerAddress -and $_.LinkLayerAddress -ne '00-00-00-00-00-00' } | ForEach-Object { @{ip=$_.IPAddress;mac=$_.LinkLayerAddress;state=[string]$_.State} }) | ConvertTo-Json -Compress";
        if let Ok(output) = system_json(script, stop) {
            if let Ok(rows) = serde_json::from_slice::<Vec<serde_json::Value>>(&output) {
                return rows
                    .into_iter()
                    .filter_map(|r| {
                        Some((
                            r["ip"].as_str()?.into(),
                            (r["mac"].as_str()?.into(), r["state"].as_str()?.into()),
                        ))
                    })
                    .collect();
            }
        }
    }
    BTreeMap::new()
}

impl Manager {
    const TRACE_WINDOW_ID: &'static str = "network-trace";

    pub(crate) fn focus_trace(ctx: &egui::Context) {
        crate::ui_dialogs::focus_existing_dialog(ctx, egui::Id::new(Self::TRACE_WINDOW_ID));
    }

    fn set_network_error(&mut self, error: anyhow::Error) {
        self.error = error.to_string();
        self.error_detail = Some((self.error.clone(), error));
    }
    fn display_error(&self) -> String {
        self.error_detail
            .as_ref()
            .filter(|(original, _)| *original == self.error)
            .map(|(_, error)| error.to_string())
            .unwrap_or_else(|| self.error.clone())
    }
    
    
    
    pub(crate) fn open_ping(&mut self, ip: &str) {
        self.ping_visible = true;
        self.ping_address = ip.into();
        self.ping_monitor.open(ip);
    }

    fn close_ping(&mut self) {
        self.ping_visible = false;
        self.ping = None;
        self.ping_monitor.stop();
    }

    pub(crate) fn ping_menu_item(&mut self, ui: &mut egui::Ui) {
        let label = crate::i18n::text("msg.906055e56391a936");
        if crate::navigation_menu::window_item(ui, label, self.ping_visible, true).clicked() {
            if self.ping_visible {
                self.close_ping();
            } else {
                self.open_ping("");
            }
            ui.close_menu();
        }
    }

    pub(crate) fn open_trace(&mut self, map: bool) {
        self.trace_visible = true;
        self.map_visible = map;
    }

    fn close_trace(&mut self) {
        self.trace_visible = false;
        self.trace_job = None;
        self.geo = None;
        self.trace_view = Default::default();
        self.snapshot_dirty = true;
    }

    pub(crate) fn trace_menu_item(&mut self, ui: &mut egui::Ui, map: bool) {
        let label = crate::i18n::text(if map { "msg.c46aa4cf35cbe90f" } else { "msg.5e472e4e9f363779" });
        let open = self.trace_visible && self.map_visible == map;
        if crate::navigation_menu::window_item(ui, label, open, true).clicked() {
            if open {
                self.close_trace();
            } else {
                self.open_trace(map);
                Self::focus_trace(ui.ctx());
            }
            ui.close_menu();
        }
    }
    fn load_subnets(&mut self) {
        if self.job.is_some() {
            return;
        }
        let (send, receive) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        match thread::Builder::new()
            .name("network-interfaces".into())
            .spawn(move || {
                let _ = send.send(Event::Subnets(discover_subnets(&stop)));
            }) {
            Ok(_) => {
                self.job = Some(Job { cancel, receive });
                self.snapshot_dirty = true;
            }
            Err(e) => self.error = e.to_string(),
        }
    }
    fn start(&mut self) {
        if self.job.is_some() {
            return;
        }
        let manual = !self.cidr.trim().is_empty();
        let subnets = if manual {
            match Subnet::from_cidr(&self.cidr) {
                Ok(subnet) => vec![subnet],
                Err(error) => {
                    self.set_network_error(error);
                    return;
                }
            }
        } else {
            self.selected
                .iter()
                .filter_map(|index| self.subnets.get(*index).cloned())
                .collect()
        };
        let ports = self.ports;
        let information = self.information;
        let first = self.port_from.max(1);
        let last = if self.port_to == 0 {
            1000
        } else {
            self.port_to
        };
        if ports && first > last {
            self.set_network_error(NetworkError("msg.8824c01acd866bc9").into());
            return;
        }
        self.topology_done = false;
        self.stages = [(0, 1); 4];
        self.stages[0] = (1, 1);
        self.active_stage = 1;
        let (send, receive) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let worker_count = if self.scan_threads == 0 {
            10
        } else {
            self.scan_threads.clamp(1, 100)
        };
        let launch = thread::Builder::new()
            .name("local-topology".into())
            .spawn(move || {
                let outcome = scan_addresses(&subnets).and_then(|addresses| {
                    run_topology(
                        ScanPlan {
                            addresses,
                            subnets,
                            ports,
                            information,
                            first,
                            last,
                            worker_count,
                            manual,
                        },
                        &stop,
                        &send,
                        &RealTopology,
                    )
                });

                let _ = send.send(Event::Finished(outcome));
            });
        match launch {
            Ok(_) => {
                self.hosts.clear();
                self.error.clear();
                self.status = ScanStatus::Discovering;
                self.job = Some(Job { cancel, receive });
                self.snapshot_dirty = true;
            }
            Err(e) => self.error = e.to_string(),
        }
    }
    fn address_input(&mut self, ui: &mut egui::Ui, trace: bool) -> egui::Response {
        let address = if trace {
            &mut self.trace_address
        } else {
            &mut self.ping_address
        };
        let id = ui.make_persistent_id(if trace {
            "trace-address"
        } else {
            "ping-address"
        });
        let response = ui.add(
            egui::TextEdit::singleline(address)
                .id(id)
                .desired_width(f32::INFINITY),
        );
        if trace && self.map_visible && (response.clicked() || response.gained_focus()) {
            crate::network_embedded::View::focus_editor(ui.ctx());
        }
        
        if response.changed() {
            if trace {
                self.trace_job = None;
                self.geo = None;
                self.trace_completed = false;
                self.map_ready = false;
                self.trace.clear();
                self.map_points.clear();
                self.error.clear();
                self.error_detail = None;
                self.snapshot_dirty = true;
                if let Some(web) = &self.web {
                    web.set_points("");
                }
            } else {
                self.ping = None;
            }
        }
        response
    }
    fn start_echo(&mut self, trace: bool) {
        let target = if trace {
            self.trace_address.trim().to_owned()
        } else {
            self.ping_address.trim().to_owned()
        };
        if !valid_echo_target(&target) {
            self.set_network_error(NetworkError("msg.cff4d5d0f201a792").into());
            return;
        }
        let requested = target.clone();
        self.error.clear();
        let hop_limit = if self.hop_limit == 0 {
            64
        } else {
            self.hop_limit
        };
        let (send, receive) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let launch = thread::Builder::new()
            .name(if trace { "icmp-trace" } else { "icmp-ping" }.into())
            .spawn(move || {
                let ip = match resolve_target(&target, &stop) {
                    Ok(ip) => ip,
                    Err(e) => {
                        let _ = send.send(Event::Finished(Err(e)));
                        return;
                    }
                };
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                let _ = send.send(Event::Resolved(ip.to_string()));
                if trace {
                    let result = trace_route(
                        ip,
                        hop_limit,
                        &stop,
                        |ttl| network_probe::echo(ip, ttl, 1000),
                        |echo| send.send(Event::Echo(Ok(echo))).is_ok(),
                    );
                    let _ = send.send(Event::Finished(result));
                    return;
                }
                while !stop.load(Ordering::Relaxed) {
                    let result = network_probe::echo(ip, 64, 1000);
                    let failed = result.is_err();
                    if send.send(Event::Echo(result)).is_err() || failed {
                        break;
                    }
                    for _ in 0..10 {
                        if stop.load(Ordering::Relaxed) {
                            break;
                        }
                        thread::sleep(Duration::from_millis(100));
                    }
                }
                let _ = send.send(Event::Finished(Ok(())));
            });
        if let Err(e) = launch {
            self.error = e.to_string();
            return;
        }
        let job = Some(Job { cancel, receive });
        if trace {
            self.geo = None;
            self.trace_completed = false;
            self.map_ready = false;
            self.trace.clear();
            self.trace_job = job;
            self.snapshot_dirty = true;
            self.map_points.clear();
        } else {
            self.active_ping_ip = requested.clone();
            self.ping_log.push_back(PingLine::Start {
                time: chrono::Local::now().format("%H:%M:%S%.3f %:z").to_string(),
                address: requested,
            });
            self.ping_sent = 0;
            self.ping_received = 0;
            self.ping_rtt = Default::default();
            self.ping = job;
        }
    }
    fn open_web(&mut self) {
        if self.web.is_none() {
            self.snapshot_dirty = true;
            self.sync_shared_snapshot();
            match crate::network_map::Server::start(self.shared.clone()) {
                Ok(server) => self.web = Some(server),
                Err(e) => {
                    self.error = e.to_string();
                    return;
                }
            }
        }
    }

    fn sync_shared_snapshot(&mut self) {
        let current_language = crate::i18n::language();
        if !self.snapshot_dirty && self.snapshot_language == Some(current_language) {
            return;
        }
        self.export_feedback.message = self.export_message.display();
        if let Ok(mut shared) = self.shared.lock() {
            let mut hosts = self.hosts.clone();
            for host in &mut hosts {
                host.localize();
                for port in &mut host.ports {
                    if port.own_description {
                        port.description = port.display_description().to_owned();
                    }
                }
            }
            *shared = Snapshot {
                hosts,
                subnets: self.subnets.clone(),
                trace: self.trace.clone(),
                status: self.status.display(),
                scanning: self.job.is_some(),
                tracing: self.trace_job.is_some(),
                analyzing: self.geo.is_some(),
                export: self.export_feedback.clone(),
            };
            self.snapshot_dirty = false;
            self.snapshot_language = Some(current_language);
        }
    }

    pub(crate) fn poll(&mut self, scanner: &mut crate::network_scan::Manager) {
        self.ping_monitor.poll();
        if let Some(receive) = &self.export_job {
            let result = match receive.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => Some(Err(anyhow::anyhow!(
                    crate::network_diagnostics::NetworkError("msg.338fa715e4c37d54")
                ))),
            };
            if let Some(result) = result {
                self.export_job = None;
                self.export_feedback.busy = false;
                self.export_feedback.serial = self.export_feedback.serial.wrapping_add(1);
                self.export_feedback.error = result.is_err();
                self.export_message = match result {
                    Ok(true) => ExportMessage::Saved,
                    Ok(false) => ExportMessage::Canceled,
                    Err(error) => ExportMessage::Failed(error),
                };
                self.snapshot_dirty = true;
            }
        }
        if let Some(web) = &mut self.web {
            while let Ok((action, ip)) = web.actions.try_recv() {
                if action == "storage-error" {
                    self.error = ip;
                    continue;
                }
                if action == "stop-topology" {
                    if let Some(job) = &self.job {
                        job.cancel.store(true, Ordering::Relaxed);
                    }
                    continue;
                }
                if action == "stop-map" {
                    self.trace_job = None;
                    self.geo = None;
                    self.trace_completed = false;
                    self.snapshot_dirty = true;
                    continue;
                }
                if action == "export-xlsx" {
                    if self.export_job.is_none()
                        && self.export_task.is_none()
                        && !self.export_requested
                        && !self.hosts.is_empty()
                    {
                        self.export_feedback.busy = true;
                        self.export_message = ExportMessage::Empty;
                        self.export_requested = true;
                        self.snapshot_dirty = true;
                    }
                    continue;
                }
                if !self
                    .subnets
                    .iter()
                    .any(|s| ip.parse::<Ipv4Addr>().is_ok_and(|a| s.contains(a)))
                    && !self.hosts.iter().any(|host| host.ip == ip)
                    && !self.trace.iter().any(|hop| hop.ip == ip)
                {
                    continue;
                }
                match action.as_str() {
                    "scan" => scanner.open_host(&ip),
                    "ping" => {
                        self.ping_address = ip.clone();
                        self.ping_visible = true;
                        self.ping_monitor.open(&ip);
                    }
                    "trace" => {
                        self.trace_address = ip;
                        self.trace_visible = true;
                    }
                    _ => {}
                }
            }
        }
        for kind in 0..4 {
            let slot = match kind {
                0 => &mut self.job,
                1 => &mut self.ping,
                2 => &mut self.trace_job,
                _ => &mut self.geo,
            };
            let mut finished = false;
            if let Some(job) = slot.as_ref() {
                for _ in 0..512 {
                    let event = match job.receive.try_recv() {
                        Ok(v) => v,
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(_) => {
                            finished = true;
                            break;
                        }
                    };
                    if kind != 1 {
                        self.snapshot_dirty = true;
                    }
                    match event {
                        Event::Subnets(result) => {
                            finished = true;
                            if job.cancel.load(Ordering::Relaxed) {
                                self.status = ScanStatus::InterfacesStopped;
                                continue;
                            }
                            match result {
                                Ok(subnets) => {
                                    self.subnets = subnets;
                                    self.selected = (0..self.subnets.len()).collect();
                                }
                                Err(e) => {
                                    self.error = e.to_string();
                                    self.error_detail = Some((self.error.clone(), e));
                                }
                            }
                        }
                        Event::Host(host) => {
                            if let Some(previous) = self.hosts.iter_mut().find(|h| h.ip == host.ip)
                            {
                                if !host.mac.is_empty() {
                                    previous.mac = host.mac;
                                }
                                if !host.name.is_empty() {
                                    previous.name = host.name;
                                }
                                if !host.system.is_empty() {
                                    previous.system = host.system;
                                    previous.system_hint = host.system_hint;
                                }
                                for port in host.ports {
                                    if !previous.ports.iter().any(|p| p.port == port.port) {
                                        previous.ports.push(port);
                                    }
                                }
                                previous.ports.sort_by_key(|p| p.port);
                            } else {
                                self.hosts.push(host);
                            }
                        }
                        Event::Progress(done, total) => {
                            self.status = ScanStatus::Progress {
                                done,
                                total,
                                found: self.hosts.len(),
                            }
                        }
                        Event::Stage(index, done, total) => {
                            self.active_stage = index;
                            self.stages[index] = (done, total.max(1));
                        }
                        Event::Resolved(ip) => {
                            if kind == 1 {
                                self.active_ping_ip = ip;
                            }
                        }
                        Event::PingResolved(_) => {}
                        Event::Finished(result) => {
                            finished = true;
                            let cancelled = job.cancel.load(Ordering::Relaxed);
                            if kind == 0 {
                                self.topology_done = result.is_ok() && !cancelled;
                                if self.topology_done {
                                    self.results_visible = true;
                                    self.status = ScanStatus::Complete(self.hosts.len());
                                } else {
                                    self.status = ScanStatus::Stopped;
                                }
                            }
                            if kind == 2 {
                                self.trace_completed =
                                    result.is_ok() && !cancelled && self.error.is_empty();
                            }
                            if let Err(e) = result {
                                if !cancelled {
                                    self.error = e.to_string();
                                    self.error_detail = Some((self.error.clone(), e));
                                }
                            }
                        }
                        Event::Echo(result) => match result {
                            Ok(echo) if kind == 1 => {
                                self.ping_sent += 1;
                                self.ping_rtt.record(&echo);
                                if echo.status == 0 {
                                    self.ping_received += 1;
                                }
                                self.ping_log.push_back(PingLine::Reply {
                                    time: chrono::Local::now()
                                        .format("%H:%M:%S%.3f %:z")
                                        .to_string(),
                                    sequence: self.ping_sent,
                                    target: self.active_ping_ip.clone(),
                                    ip: echo.ip,
                                    rtt: echo.rtt_ms.unwrap_or_default(),
                                    status: echo.status,
                                });
                                if self.ping_log.len() > 10_000 {
                                    self.ping_log.pop_front();
                                }
                            }
                            Ok(echo) => self.trace.push(echo),
                            Err(e) => {
                                self.error = e.to_string();
                                self.error_detail = Some((self.error.clone(), e));
                                finished = true;
                            }
                        },
                        Event::Geo(result) => {
                            finished = true;
                            match result {
                                Ok((points, failures)) => {
                                    self.map_points = points;
                                    self.map_ready = true;
                                    if failures > 0 {
                                        self.error = crate::tr_format!(
                                            "msg.3a191928628e9fba",
                                            count = failures
                                        );
                                    }
                                }
                                Err(e) => {
                                    self.error = e.to_string();
                                    self.error_detail = Some((self.error.clone(), e));
                                }
                            }
                        }
                    }
                }
            }
            if finished {
                *slot = None;
                if kind != 1 {
                    self.snapshot_dirty = true;
                }
            }
        }
        if self.map_visible
            && self.trace_completed
            && self.geo.is_none()
            && !self.map_ready
            && self.error.is_empty()
        {
            self.start_geo();
        }
        if self.web.is_some() {
            self.sync_shared_snapshot();
            if let Some(web) = &self.web {
                web.set_points(&self.map_points);
            }
        }
    }
    pub(crate) fn show_with_broker(
        &mut self,
        ctx: &egui::Context,
        scanner: &mut crate::network_scan::Manager,
        mut broker: Option<&mut crate::file_picker_broker::Broker>,
    ) {
        if !self.results_visible {
            self.export_requested = false;
            if self.export_task.take().is_some() || self.export_feedback.busy {
                self.export_feedback.busy = false;
                self.export_feedback.serial = self.export_feedback.serial.wrapping_add(1);
                self.export_feedback.error = false;
                self.export_message = ExportMessage::Canceled;
                self.snapshot_dirty = true;
            }
        }
        if let Some(task) = &mut self.export_task {
            if let Some(result) = task.poll(ctx) {
                self.export_task = None;
                self.export_feedback.busy = false;
                self.export_feedback.serial = self.export_feedback.serial.wrapping_add(1);
                self.export_feedback.error = result.is_err();
                self.export_message = match result {
                    Ok(true) => ExportMessage::Saved,
                    Ok(false) => ExportMessage::Canceled,
                    Err(error) => ExportMessage::Failed(error),
                };
                self.snapshot_dirty = true;
            }
        }
        if !self.results_visible {
            self.topology_view.hide();
        }
        if !self.trace_visible || !self.map_visible {
            self.trace_view.hide();
        }
        if self.visible {
            if self.port_from == 0 {
                self.port_from = 1;
            }
            if self.port_to == 0 {
                self.port_to = 1000;
            }
            if self.subnets.is_empty()
                && self.cidr.trim().is_empty()
                && self.job.is_none()
                && self.error.is_empty()
            {
                self.load_subnets();
            }
            let mut open = true;
            crate::ui_dialogs::Window::new("msg.ad8b443d19becb9a")
                .open(&mut open)
                .default_size([1350., 800.])
                .show(ctx, |ui| {
                    ui.add_enabled_ui(self.job.is_none(), |ui| {
                        ui.horizontal(|ui| {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.24ee71c3e41eb1bb"),
                            );
                            ui.add(
                                egui::TextEdit::singleline(&mut self.cidr)
                                    .hint_text("10.8.200.0/24")
                                    .char_limit(32)
                                    .desired_width(ui.available_width()),
                            );
                        });
                        let render_interfaces = |this: &mut Self, ui: &mut egui::Ui| {
                            ui.add_enabled_ui(this.cidr.trim().is_empty(), |ui| {
                                ui.horizontal(|ui| {
                                    ui.strong(crate::i18n::text("msg.8a89b9398ccaf534"));
                                    if crate::ui_widgets::icon_button(
                                        ui,
                                        crate::ui_widgets::Icon::Refresh,
                                        crate::i18n::text("msg.a1f81e9d49c484ee"),
                                        false,
                                        true,
                                    )
                                    .clicked()
                                    {
                                        this.load_subnets();
                                    }
                                });
                                let row =
                                    ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
                                egui::ScrollArea::vertical()
                                    .id_salt("topology-interfaces")
                                    .max_height(row * 5.)
                                    .show(ui, |ui| {
                                        for (index, subnet) in this.subnets.iter().enumerate() {
                                            let mut selected = this.selected.contains(&index);
                                            if ui
                                                .checkbox(&mut selected, subnet.label())
                                                .changed()
                                            {
                                                if selected {
                                                    this.selected.insert(index);
                                                } else {
                                                    this.selected.remove(&index);
                                                }
                                            }
                                        }
                                    });
                            });
                        };
                        let render_options = |this: &mut Self, ui: &mut egui::Ui| {
                            ui.strong(crate::i18n::text("msg.75160b86a8958a52"));
                            if this.scan_threads == 0 {
                                this.scan_threads = 10;
                            }
                            ui.horizontal(|ui| {
                                crate::ui_widgets::field_label(
                                    ui,
                                    crate::i18n::text("msg.2856dbdd6200e0ec"),
                                );
                                ui.add(
                                    egui::DragValue::new(&mut this.scan_threads).range(1..=100),
                                );
                            });
                            ui.checkbox(
                                &mut this.ports,
                                crate::i18n::text("msg.db7e0a8aab4b3656"),
                            );
                            if this.ports {
                                ui.horizontal_wrapped(|ui| {
                                    ui.horizontal(|ui| {
                                        crate::ui_widgets::field_label(
                                            ui,
                                            crate::i18n::text("msg.b8a32aa1071af7d4"),
                                        );
                                        ui.add(
                                            egui::DragValue::new(&mut this.port_from)
                                                .range(1..=65535),
                                        );
                                    });
                                    ui.horizontal(|ui| {
                                        crate::ui_widgets::field_label(
                                            ui,
                                            crate::i18n::text("msg.102dcd5d8636066d"),
                                        );
                                        ui.add(
                                            egui::DragValue::new(&mut this.port_to)
                                                .range(1..=65535),
                                        );
                                    });
                                });
                            }
                            ui.checkbox(
                                &mut this.information,
                                crate::i18n::text("msg.5a3a5e80788bf797"),
                            );
                        };
                        if ui.available_width() >= 600. {
                            crate::ui_widgets::resizable_columns(
                                ui,
                                "topology-parameters",
                                2,
                                |panes| {
                                    render_interfaces(self, &mut panes[0]);
                                    render_options(self, &mut panes[1]);
                                },
                            );
                        } else {
                            render_interfaces(self, ui);
                            ui.add_space(6.);
                            render_options(self, ui);
                        }
                    });
                    ui.separator();
                    ui.heading(crate::i18n::text("msg.225077c6d4791e69"));
                    for (index, label) in [
                        (1, crate::i18n::text("msg.9651da75621ba01a")),
                        (2, crate::i18n::text("msg.689f381eaa270b57")),
                        (3, crate::i18n::text("msg.2bd33d44821b835e")),
                    ] {
                        let selected = index < 2
                            || (index == 2 && self.ports)
                            || (index == 3 && self.information);
                        let (done, total) = if index == 0 && !self.subnets.is_empty() {
                            (1, 1)
                        } else {
                            self.stages[index]
                        };
                        let completed =
                            selected && (self.topology_done || (total > 0 && done >= total));
                        let active = self.job.is_some() && self.active_stage == index;
                        let text = if completed {
                            crate::tr_format!("msg.ae4c603a6461fef5", label = label)
                        } else if !selected {
                            crate::tr_format!("msg.262bb807da1c2794", label = label)
                        } else if active {
                            crate::tr_format!("msg.26a854cfe825ce8d", label = label)
                        } else {
                            crate::tr_format!("msg.b301c47b103a643b", label = label)
                        };
                        let rich = egui::RichText::new(text);
                        ui.label(if completed {
                            rich.strong()
                        } else if active {
                            rich
                        } else {
                            rich.weak()
                        });
                        ui.add(
                            egui::ProgressBar::new(if completed {
                                1.
                            } else if total > 0 {
                                done as f32 / total as f32
                            } else {
                                0.
                            })
                            .text(if completed {
                                "100%".into()
                            } else {
                                format!("{done} / {total}")
                            }),
                        );
                    }
                    if self.topology_done {
                        ui.strong(crate::i18n::text("msg.ef05d57959cfde50"));
                    } else {
                        ui.label(self.status.display());
                    }
                    crate::ui_widgets::error_notification(ui, &self.display_error());
                    crate::ui_widgets::bottom_actions(ui, |ui| {
                        if self.job.is_some() {
                            if crate::ui_widgets::primary_action(
                                ui,
                                crate::i18n::text("msg.3396400da0c46e24"),
                            )
                            .clicked()
                            {
                                if let Some(job) = &self.job {
                                    job.cancel.store(true, Ordering::Relaxed);
                                }
                            }
                        } else if crate::ui_widgets::primary_enabled(
                            ui,
                            crate::i18n::text("msg.4bf43dbdc5e2a046"),
                            (!self.cidr.trim().is_empty() || !self.selected.is_empty())
                                && (!self.ports || self.port_from <= self.port_to),
                        )
                        .clicked()
                        {
                            self.start();
                        }
                        if ui
                            .button(crate::i18n::text("msg.24735a7161d9deb5"))
                            .clicked()
                        {
                            self.results_visible = true;
                        }
                    });
                });
            self.visible = open;
            if !open && !self.results_visible {
                self.job = None;
                self.snapshot_dirty = true;
            }
        }
        if self.results_visible {
            self.open_web();
            let mut open = true;
            crate::ui_dialogs::Window::new("msg.571bde60049e9756")
                .open(&mut open)
                .default_size([1350., 800.])
                .body_scroll(false)
                .show(ctx, |ui| {
                    if self.export_requested {
                        self.export_requested = false;
                        let hosts = self.hosts.clone();
                        let task = broker
                            .as_deref_mut()
                            .ok_or_else(|| {
                                anyhow::anyhow!(crate::network_diagnostics::NetworkError(
                                    "msg.cc993a7d4be5ccd4"
                                ))
                            })
                            .and_then(|broker| {
                                crate::network_xlsx::ExportTask::start(
                                    ui.ctx(),
                                    broker,
                                    ui.ctx().viewport_id(),
                                    move || {
                                        let mut hosts = hosts;
                                        for host in &mut hosts {
                                            host.localize();
                                        }
                                        crate::network_map::table_rows(&hosts)
                                    },
                                    true,
                                    "network-observatory",
                                )
                            });
                        match task {
                            Ok(task) => self.export_task = Some(task),
                            Err(error) => {
                                self.export_feedback.busy = false;
                                self.export_feedback.serial =
                                    self.export_feedback.serial.wrapping_add(1);
                                self.export_feedback.error = true;
                                self.export_message = ExportMessage::Failed(error);
                                self.snapshot_dirty = true;
                            }
                        }
                    }
                    if let Some(web) = &self.web {
                        let height = ui.available_height().max(1.);
                        if let Err(error) = self.topology_view.show(ui, &web.url(false), height) {
                            ui.put(ui.max_rect(), egui::Label::new(error.to_string()).wrap());
                        }
                    } else {
                        crate::ui_widgets::error_notification(ui, &self.display_error());
                    }
                });
            self.results_visible = open;
            if !open {
                self.topology_view = Default::default();
                self.export_task = None;
                self.export_requested = false;
                self.export_feedback.busy = false;
                if !self.visible {
                    self.job = None;
                }
                self.snapshot_dirty = true;
            }
        }
        if self.ping_visible {
            let mut open = true;
            crate::ui_dialogs::Window::new("msg.906055e56391a936")
                .open(&mut open)
                .default_size([850., 500.])
                .body_scroll(false)
                .show(ctx, |ui| {
                    self.ping_monitor.show(ui, broker.as_deref_mut());
                });
            if !open {
                self.close_ping();
            }
        }
        if self.trace_visible {
            let mut open = true;
            crate::ui_dialogs::Window::new_display(if self.map_visible {
                crate::i18n::text("msg.c46aa4cf35cbe90f")
            } else {
                crate::i18n::text("msg.5e472e4e9f363779")
            })
            .id(egui::Id::new(Self::TRACE_WINDOW_ID))
            .open(&mut open)
            .default_size([1050., 750.])
            .body_scroll(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    crate::ui_widgets::field_label(ui, crate::i18n::text("msg.fbfb1f2a14061ca9"));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let active = self.trace_job.is_some() || self.geo.is_some();
                        let action = crate::ui_widgets::primary_action(
                            ui,
                            if active {
                                crate::i18n::text("msg.44e56520e6c71027")
                            } else if self.map_visible {
                                crate::i18n::text("msg.c46aa4cf35cbe90f")
                            } else {
                                crate::i18n::text("msg.5e472e4e9f363779")
                            },
                        );
                        
                        if action.clicked() {
                            if active {
                                self.trace_job = None;
                                self.geo = None;
                                self.trace_completed = false;
                                self.snapshot_dirty = true;
                            } else {
                                self.start_echo(true);
                            }
                        }
                        self.address_input(ui, true);
                    });
                });
                if self.hop_limit == 0 {
                    self.hop_limit = 64;
                }
                ui.horizontal(|ui| {
                    crate::ui_widgets::field_label(ui, crate::i18n::text("msg.a6a5561fbc798051"));
                    ui.add_enabled(
                        self.trace_job.is_none(),
                        egui::DragValue::new(&mut self.hop_limit).range(1..=255),
                    );
                    ui.small(crate::i18n::text("msg.5b518734f467aa4b"));
                });
                let progress = if self.trace_completed {
                    1.
                } else {
                    self.trace.len() as f32 / self.hop_limit as f32
                };
                let message = if self.geo.is_some() {
                    crate::i18n::text("msg.dbafb2290c8c84bc").into()
                } else if self.trace_completed {
                    if self.trace.last().is_some_and(|e| e.status == 0) {
                        crate::i18n::text("msg.72fdb57069194698").into()
                    } else {
                        crate::tr_format!("msg.5ab7cbbfde1c9df0", self.hop_limit)
                    }
                } else if self.trace_job.is_some() {
                    crate::tr_format!("msg.ba01e1465e054646", self.trace.len(), self.hop_limit)
                } else {
                    crate::i18n::text("msg.1ef46b0f937daaab").into()
                };
                ui.add(egui::ProgressBar::new(progress).text(message));
                if self.trace_completed && self.trace.len() == 1 && self.trace[0].status == 0 {
                    ui.small(crate::i18n::text("msg.aae7693e13cdb9bf"));
                }
                if self.map_visible {
                    ui.small(crate::i18n::text("msg.9f690875045c4487"));
                }
                let height = (ui.available_height() - 12.).max(40.);
                let (area, _) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), height),
                    egui::Sense::hover(),
                );
                if self.map_visible {
                    let panes =
                        crate::ui_widgets::resizable_pair(ui, "traceroute-table-map", area, true);
                    let mut table = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(panes[0])
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                    );
                    table.set_clip_rect(panes[0].intersect(ui.clip_rect()));
                    self.trace_rows(&mut table, panes[0].height());
                    self.open_web();
                    let mut map = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(panes[1])
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                    );
                    map.set_clip_rect(panes[1].intersect(ui.clip_rect()));
                    if let Some(web) = &self.web {
                        if let Err(e) =
                            self.trace_view
                                .show(&mut map, &web.url(true), panes[1].height())
                        {
                            self.error = e.to_string();
                        }
                    }
                } else {
                    let mut table = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(area)
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                    );
                    table.set_clip_rect(area.intersect(ui.clip_rect()));
                    self.trace_rows(&mut table, area.height());
                }
                crate::ui_widgets::error_notification(ui, &self.display_error());
            });
            if !open {
                self.close_trace();
            }
        }
        if self.job.is_some()
            || self.ping.is_some()
            || self.trace_job.is_some()
            || self.geo.is_some()
            || self.export_job.is_some()
        {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }
    fn trace_rows(&self, ui: &mut egui::Ui, height: f32) {
        let row = ui.text_style_height(&egui::TextStyle::Monospace).max(20.) + 4.;
        let widths = [0.08, 0.30, 0.14, 0.48];
        let available = (ui.available_width() - 3. * ui.spacing().item_spacing.x).max(80.);
        ui.horizontal(|ui| {
            for (index, title) in [
                crate::i18n::text("msg.170e3242e0d0cd73"),
                crate::i18n::text("msg.da82e80563d75a61"),
                crate::i18n::text("msg.38e0c13192b60a70"),
                crate::i18n::text("msg.4997a5143d9fa486"),
            ]
            .iter()
            .enumerate()
            {
                ui.add_sized(
                    [available * widths[index], row],
                    egui::Label::new(egui::RichText::new(*title).strong()).truncate(),
                );
            }
        });
        egui::ScrollArea::vertical()
            .id_salt("traceroute-all-hops")
            .auto_shrink([false, false])
            .max_height((height - row - ui.spacing().item_spacing.y).max(0.))
            .min_scrolled_height(0.)
            .stick_to_bottom(true)
            .show_rows(ui, row, self.trace.len(), |ui, range| {
                for hop in &self.trace[range] {
                    let cells = [
                        hop.ttl.to_string(),
                        if hop.ip.is_empty() {
                            "*".into()
                        } else {
                            hop.ip.clone()
                        },
                        hop.rtt_ms
                            .map(|r| r.to_string())
                            .unwrap_or_else(|| "*".into()),
                        format!(
                            "{} ({})",
                            network_probe::status_text(hop.status),
                            hop.status
                        ),
                    ];
                    ui.horizontal(|ui| {
                        for (index, text) in cells.iter().enumerate() {
                            ui.add_sized(
                                [available * widths[index], row],
                                egui::Label::new(egui::RichText::new(text).monospace()).truncate(),
                            )
                            .on_hover_text(text);
                        }
                    });
                }
            });
    }
    fn start_geo(&mut self) {
        let hops = self.trace.clone();
        let (send, receive) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        match thread::Builder::new()
            .name("trace-geolocation".into())
            .spawn(move || {
                let result = crate::network_map::locate_online(&hops, &stop);
                let _ = send.send(Event::Geo(result));
            }) {
            Ok(_) => {
                self.geo = Some(Job { cancel, receive });
                self.snapshot_dirty = true;
            }
            Err(e) => self.error = e.to_string(),
        }
    }
}

fn valid_echo_target(target: &str) -> bool {
    if target.is_empty() || target.len() > 253 {
        return false;
    }
    if target.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    if target.trim_matches(['[', ']']).parse::<IpAddr>().is_ok() {
        let has_open = target.starts_with('[');
        let has_close = target.ends_with(']');
        return has_open == has_close;
    }
    !target
        .chars()
        .any(|c| matches!(c, '/' | '\\' | ':' | '@' | '[' | ']'))
}








