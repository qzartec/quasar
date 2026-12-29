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
    let res = runtime.block_on(async {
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
    });
    runtime.shutdown_background();
    res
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
const CATCH_ALL_ERROR_KEY: &str = "msg.ace8194008762970";
const TCP_CATCH_ALL_WARNING_KEY: &str = "msg.8bb55a3bce5ed6af";
const DISCOVERY_TCP_KEY: &str = "msg.12dfdbc4da456b6c";
const DISCOVERY_TCP_RST_KEY: &str = "msg.8d2ff9681de0a054";

fn interface_tokens(name: &str) -> Vec<String> {
    name.to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|tok| !tok.is_empty())
        .map(str::to_owned)
        .collect()
}

fn token_with_optional_digits(token: &str, prefix: &str) -> bool {
    token == prefix
        || (token.starts_with(prefix)
            && token.len() > prefix.len()
            && token[prefix.len()..].bytes().all(|b| b.is_ascii_digit()))
}

pub(crate) fn is_l3_tunnel_interface(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if [
        "wintun",
        "wireguard",
        "tailscale",
        "zerotier",
        "happ",
        "xray",
        "sing-box",
        "singbox",
        "mihomo",
        "clash",
        "hiddify",
        "v2ray",
        "nekoray",
        "outline",
        "openvpn",
        "nordlynx",
        "mullvad",
        "proton",
        "amnezia",
        "hamachi",
        "radmin",
        "cloudflare",
        "warp",
        "vpn",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
    {
        return true;
    }
    interface_tokens(&lower).iter().any(|tok| {
        token_with_optional_digits(tok, "tun")
            || token_with_optional_digits(tok, "utun")
            || token_with_optional_digits(tok, "wg")
            || token_with_optional_digits(tok, "zt")
            || token_with_optional_digits(tok, "ppp")
    })
}

pub(crate) fn is_virtual_or_vpn_interface(name: &str) -> bool {
    if is_l3_tunnel_interface(name) {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    if lower.starts_with("br-")
        || [
            "vethernet",
            "hyper-v",
            "wsl",
            "docker",
            "podman",
            "virbr",
            "vboxnet",
            "vmnet",
            "veth",
            "flannel",
            "calico",
            "teredo",
            "isatap",
            "loopback",
        ]
        .iter()
        .any(|marker| lower.contains(marker))
    {
        return true;
    }
    interface_tokens(&lower).iter().any(|tok| {
        token_with_optional_digits(tok, "tap") || token_with_optional_digits(tok, "cni")
    })
}

fn is_tun_subnet(subnet: &Subnet) -> bool {
    subnet.gateway.trim() == "0.0.0.0" || is_l3_tunnel_interface(&subnet.interface)
}

fn default_selected_subnets(subnets: &[Subnet]) -> BTreeSet<usize> {
    let mut selected = BTreeSet::new();
    let mut total_addrs = 0usize;
    for (index, subnet) in subnets.iter().enumerate() {
        if subnet.ip.is_link_local()
            || !(20..=30).contains(&subnet.prefix)
            || subnet.gateway.trim() == "0.0.0.0"
            || is_virtual_or_vpn_interface(&subnet.interface)
        {
            continue;
        }
        let Ok((first, last)) = subnet.bounds() else {
            continue;
        };
        let count = (last - first) as usize + 1;
        if selected.is_empty() || total_addrs.saturating_add(count) <= 4096 {
            selected.insert(index);
            total_addrs = total_addrs.saturating_add(count);
        }
    }
    if !selected.is_empty() {
        return selected;
    }
    for (index, subnet) in subnets.iter().enumerate() {
        if !subnet.ip.is_link_local()
            && (16..=30).contains(&subnet.prefix)
            && subnet.gateway.trim() != "0.0.0.0"
            && !is_virtual_or_vpn_interface(&subnet.interface)
            && subnet.bounds().is_ok_and(|(a, b)| (b - a) < 65_536)
        {
            selected.insert(index);
            return selected;
        }
    }
    if let Some((index, _)) = subnets
        .iter()
        .enumerate()
        .find(|(_, s)| s.bounds().is_ok_and(|(a, b)| (b - a) < 65_536))
    {
        selected.insert(index);
    }
    selected
}

#[cfg_attr(not(test), allow(dead_code))]
trait TopologyBackend: Sync {
    fn link_address(&self, ip: Ipv4Addr) -> Option<String>;
    fn echo(&self, ip: Ipv4Addr) -> Result<Echo>;
    fn probe(&self, ip: Ipv4Addr, port: u16, timeout: Duration, information: bool) -> Option<Port>;
    fn probe_popular(
        &self,
        ip: Ipv4Addr,
        ports: &[u16],
        timeout: Duration,
    ) -> network_probe::DiscoveryTcpResult {
        for &port in ports {
            if let Some(found) = self.probe(ip, port, timeout, false) {
                return network_probe::DiscoveryTcpResult::Open(found);
            }
        }
        network_probe::DiscoveryTcpResult::Silent
    }
    fn discover_multicast(
        &self,
        _local_ips: &[Ipv4Addr],
        _stop: &AtomicBool,
    ) -> BTreeMap<Ipv4Addr, network_probe::MulticastHost> {
        BTreeMap::new()
    }
    fn name(&self, ip: Ipv4Addr) -> Option<String>;
    #[allow(dead_code)]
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
    fn probe_popular(
        &self,
        ip: Ipv4Addr,
        ports: &[u16],
        timeout: Duration,
    ) -> network_probe::DiscoveryTcpResult {
        network_probe::probe_popular_tcp(IpAddr::V4(ip), ports, timeout)
    }
    fn discover_multicast(
        &self,
        local_ips: &[Ipv4Addr],
        stop: &AtomicBool,
    ) -> BTreeMap<Ipv4Addr, network_probe::MulticastHost> {
        network_probe::discover_multicast_hosts(local_ips, stop)
    }
    fn name(&self, ip: Ipv4Addr) -> Option<String> {
        network_probe::reverse_dns_timeout(IpAddr::V4(ip), Duration::from_millis(400))
    }
    fn neighbors(&self, stop: &AtomicBool) -> BTreeMap<String, (String, String)> {
        neighbors(stop)
    }
}

fn sample_indices(len: usize, limit: usize) -> Vec<usize> {
    if len == 0 || limit == 0 {
        return Vec::new();
    }
    if len <= limit {
        return (0..len).collect();
    }
    if limit == 1 {
        return vec![0];
    }
    if limit == 2 {
        return vec![0, len - 1];
    }
    vec![0, len / 2, len - 1]
}

fn sample_tcp_catch_all(
    ips: &[Ipv4Addr],
    canaries: &[u16; 3],
    timeout: Duration,
    backend: &impl TopologyBackend,
) -> bool {
    let picked: Vec<Ipv4Addr> = sample_indices(ips.len(), 3)
        .into_iter()
        .map(|idx| ips[idx])
        .collect();
    if picked.is_empty() {
        return false;
    }
    let required = if picked.len() >= 2 { 2 } else { 1 };
    let mut hits = 0usize;
    for ip in picked {
        if network_probe::is_tcp_catch_all(canaries, timeout, |port, t| {
            backend.probe(ip, port, t, false).is_some()
        }) {
            hits += 1;
            if hits >= required {
                return true;
            }
        }
    }
    false
}

fn system_hint_from_text(text: &str) -> Option<SystemHint> {
    let lower = text.to_ascii_lowercase();
    for (marker, system) in [
        ("ubuntu", "Ubuntu"),
        ("debian", "Debian"),
        ("windows", "Windows"),
        ("freebsd", "FreeBSD"),
    ] {
        if lower.contains(marker) {
            return Some(SystemHint::Banner(system));
        }
    }
    None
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
    let port_count = usize::from(last) - usize::from(first) + 1;
    let discovery_canaries = network_probe::pick_canary_ports(first, last);
    let multicast_hosts = if manual {
        BTreeMap::new()
    } else {
        let local_ips: Vec<Ipv4Addr> = subnets
            .iter()
            .filter(|s| !is_tun_subnet(s))
            .map(|s| s.ip)
            .collect();
        backend.discover_multicast(&local_ips, stop)
    };
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let hosts = Mutex::new(BTreeMap::<Ipv4Addr, Host>::new());
    let rst_candidates = Mutex::new(BTreeMap::<Ipv4Addr, (Subnet, u32)>::new());
    let silent_l3_count = AtomicUsize::new(0);
    let tcp_intercepted_discovery = AtomicUsize::new(0);
    let early_checked = AtomicBool::new(false);
    let early_intercepted = AtomicBool::new(false);
    let _ = send.send(Event::Stage(1, 0, total));
    thread::scope(|scope| {
        for _ in 0..workers {
            let (
                addresses,
                subnets,
                multicast_hosts,
                next,
                done,
                hosts,
                rst_candidates,
                silent_l3_count,
                tcp_intercepted_discovery,
                early_checked,
                early_intercepted,
            ) = (
                &addresses,
                &subnets,
                &multicast_hosts,
                &next,
                &done,
                &hosts,
                &rst_candidates,
                &silent_l3_count,
                &tcp_intercepted_discovery,
                &early_checked,
                &early_intercepted,
            );
            scope.spawn(move || {
                while !stop.load(Ordering::Relaxed) && !early_intercepted.load(Ordering::Acquire) {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some((ip, subnet)) = addresses.get(index) else {
                        break;
                    };
                    let l3_mode = manual || is_tun_subnet(subnet);
                    let mac = if manual {
                        None
                    } else {
                        backend.link_address(*ip)
                    };
                    let own = !manual && *ip == subnet.ip;
                    let mcast = (!manual).then(|| multicast_hosts.get(ip)).flatten();
                    let echo = if l3_mode || mac.is_some() || own || mcast.is_some() {
                        backend
                            .echo(*ip)
                            .ok()
                            .filter(|e| e.status == 0 && e.ip == ip.to_string())
                    } else {
                        None
                    };
                    if mac.is_some() || own || (l3_mode && echo.is_some()) || mcast.is_some() {
                        let discovery_key = if own {
                            "msg.be3e636ed8980e91"
                        } else if mac.is_some() {
                            "msg.a98c891870237de9"
                        } else if l3_mode && echo.is_some() {
                            "msg.75e38a3c567f5baf"
                        } else if let Some(m) = mcast {
                            m.discovery_key
                        } else {
                            "msg.a98c891870237de9"
                        };
                        let mut host = Host {
                            ip: ip.to_string(),
                            mac: mac.unwrap_or_default(),
                            name: mcast.map(|m| m.name.clone()).unwrap_or_default(),
                            subnet: subnet.label(),
                            interface: subnet.interface.clone(),
                            discovery: crate::i18n::text(discovery_key).into(),
                            discovery_key: Some(discovery_key),
                            latency_ms: echo.and_then(|e| e.rtt_ms),
                            observed: chrono::Utc::now().to_rfc3339(),
                            ..Default::default()
                        };
                        if let Some(hint) = mcast.and_then(|m| system_hint_from_text(&m.hint)) {
                            host.system = hint.display();
                            host.system_hint = Some(hint);
                        }
                        hosts
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .insert(*ip, host);
                    } else if l3_mode && !stop.load(Ordering::Relaxed) {
                        match backend.probe_popular(
                            *ip,
                            &network_probe::DISCOVERY_TCP_PORTS,
                            Duration::from_millis(150),
                        ) {
                            network_probe::DiscoveryTcpResult::Open(port) => {
                                if network_probe::is_tcp_catch_all(
                                    &discovery_canaries,
                                    Duration::from_millis(150),
                                    |p, t| backend.probe(*ip, p, t, false).is_some(),
                                ) {
                                    let hits = tcp_intercepted_discovery
                                        .fetch_add(1, Ordering::AcqRel)
                                        + 1;
                                    if hits >= 2 || (total <= 4 && hits >= 1) {
                                        early_intercepted.store(true, Ordering::Release);
                                    }
                                } else {
                                    let mut host = Host {
                                        ip: ip.to_string(),
                                        mac: String::new(),
                                        subnet: subnet.label(),
                                        interface: subnet.interface.clone(),
                                        discovery: crate::i18n::text(DISCOVERY_TCP_KEY).into(),
                                        discovery_key: Some(DISCOVERY_TCP_KEY),
                                        latency_ms: Some(port.latency_ms.round().max(0.0) as u32),
                                        ports: vec![port],
                                        observed: chrono::Utc::now().to_rfc3339(),
                                        ..Default::default()
                                    };
                                    if let Some((hint, _)) = system_hint(&host.ports) {
                                        host.system = hint.display();
                                        host.system_hint = Some(hint);
                                    }
                                    hosts
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .insert(*ip, host);
                                }
                            }
                            network_probe::DiscoveryTcpResult::Refused(rtt_ms) => {
                                silent_l3_count.fetch_add(1, Ordering::Relaxed);
                                rst_candidates
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .insert(*ip, (subnet.clone(), rtt_ms));
                            }
                            network_probe::DiscoveryTcpResult::Silent => {
                                silent_l3_count.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    }
                    let count = done.fetch_add(1, Ordering::Relaxed) + 1;
                    let _ = send.send(Event::Stage(1, count, total));
                    if l3_mode
                        && total >= 32
                        && count >= 24
                        && !early_checked.swap(true, Ordering::AcqRel)
                    {
                        let sample_ips: Vec<Ipv4Addr> = hosts
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .iter()
                            .filter(|(addr, h)| {
                                h.mac.is_empty() && !subnets.iter().any(|s| s.ip == **addr)
                            })
                            .map(|(addr, _)| *addr)
                            .collect();
                        if sample_ips.len() >= 22
                            && sample_tcp_catch_all(
                                &sample_ips,
                                &discovery_canaries,
                                Duration::from_millis(200),
                                backend,
                            )
                        {
                            early_intercepted.store(true, Ordering::Release);
                        }
                    }
                }
            });
        }
    });
    if early_intercepted.load(Ordering::Acquire) {
        bail!(crate::network_diagnostics::NetworkError(
            CATCH_ALL_ERROR_KEY
        ));
    }
    ensure!(
        !stop.load(Ordering::Relaxed),
        crate::network_diagnostics::NetworkError("msg.bf9060c43cea4af8")
    );
    let mut discovered = hosts.lock().unwrap_or_else(|e| e.into_inner());
    let rst_map = std::mem::take(&mut *rst_candidates.lock().unwrap_or_else(|e| e.into_inner()));
    let silent_total = silent_l3_count.load(Ordering::Relaxed);
    let rst_count = rst_map.len();
    let spoofed_rst = (total >= 16 && silent_total > 0 && rst_count * 100 >= silent_total * 50)
        || (total >= 16 && rst_count >= 12 && rst_count * 100 >= total * 35);
    if rst_count > 0 && !spoofed_rst {
        let rst_ips: Vec<Ipv4Addr> = rst_map.keys().copied().collect();
        if !sample_tcp_catch_all(
            &rst_ips,
            &discovery_canaries,
            Duration::from_millis(150),
            backend,
        ) {
            for (ip, (subnet, rtt_ms)) in rst_map {
                discovered.entry(ip).or_insert_with(|| Host {
                    ip: ip.to_string(),
                    mac: String::new(),
                    subnet: subnet.label(),
                    interface: subnet.interface,
                    discovery: crate::i18n::text(DISCOVERY_TCP_RST_KEY).into(),
                    discovery_key: Some(DISCOVERY_TCP_RST_KEY),
                    latency_ms: Some(rtt_ms),
                    observed: chrono::Utc::now().to_rfc3339(),
                    ..Default::default()
                });
            }
        }
    }
    let empty_mac_non_own: Vec<Ipv4Addr> = discovered
        .iter()
        .filter(|(ip, h)| h.mac.is_empty() && !subnets.iter().any(|s| s.ip == **ip))
        .map(|(ip, _)| *ip)
        .collect();
    if !empty_mac_non_own.is_empty()
        && empty_mac_non_own.len() * 100 >= total * 85
        && (total >= 16 || (manual && ports && port_count >= 16))
        && sample_tcp_catch_all(
            &empty_mac_non_own,
            &discovery_canaries,
            Duration::from_millis(200),
            backend,
        )
    {
        bail!(crate::network_diagnostics::NetworkError(
            CATCH_ALL_ERROR_KEY
        ));
    }
    if total >= 60 && empty_mac_non_own.len() * 100 >= total * 98 {
        bail!(crate::network_diagnostics::NetworkError(
            CATCH_ALL_ERROR_KEY
        ));
    }
    let gateway_ips: BTreeSet<Ipv4Addr> = subnets
        .iter()
        .filter_map(|s| s.gateway.parse::<Ipv4Addr>().ok())
        .collect();
    let gateway_macs: Vec<_> = gateway_ips
        .iter()
        .filter_map(|ip| {
            discovered
                .get(ip)
                .filter(|h| !h.mac.is_empty())
                .map(|h| (*ip, h.mac.to_ascii_uppercase()))
        })
        .collect();
    discovered.retain(|ip, h| {
        !gateway_macs.iter().any(|(gateway, mac)| {
            ip != gateway
                && h.mac.eq_ignore_ascii_case(mac)
                && !subnets.iter().any(|s| s.ip == *ip)
        })
    });
    if total >= 16 {
        let mut mac_ips = BTreeMap::<String, Vec<Ipv4Addr>>::new();
        for (&ip, host) in discovered.iter() {
            if !host.mac.is_empty() && !subnets.iter().any(|s| s.ip == ip) {
                mac_ips
                    .entry(host.mac.to_ascii_uppercase())
                    .or_default()
                    .push(ip);
            }
        }
        let mut flood_keepers = BTreeMap::<String, Ipv4Addr>::new();
        for (mac, ips) in mac_ips {
            if ips.len() >= 8 && ips.len() * 100 >= total * 50 {
                let keeper = ips
                    .iter()
                    .copied()
                    .find(|ip| gateway_ips.contains(ip))
                    .unwrap_or(ips[0]);
                flood_keepers.insert(mac, keeper);
            }
        }
        if !flood_keepers.is_empty() {
            discovered.retain(|ip, h| {
                if h.mac.is_empty() || subnets.iter().any(|s| s.ip == *ip) {
                    return true;
                }
                match flood_keepers.get(&h.mac.to_ascii_uppercase()) {
                    Some(keeper) => ip == keeper,
                    None => true,
                }
            });
        }
    }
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
    let host_ips: Vec<Ipv4Addr> = hosts
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .keys()
        .copied()
        .collect();
    let host_count = host_ips.len();
    let checks = if ports { host_count * port_count } else { 0 };
    ensure!(
        checks <= 1_048_576,
        crate::network_diagnostics::NetworkError("msg.658fc729391126a1")
    );
    let _ = send.send(Event::Stage(1, total, total));
    let _ = send.send(Event::Stage(2, 0, checks));
    let _ = send.send(Event::Stage(3, 0, if information { host_count } else { 0 }));
    if ports && checks > 0 {
        let _ = send.send(Event::Stage(2, 0, checks));
        let intercepted_hosts = Mutex::new(BTreeSet::<Ipv4Addr>::new());
        let port_done = AtomicUsize::new(0);
        if port_count >= 16 {
            let next_canary = AtomicUsize::new(0);
            thread::scope(|scope| {
                for _ in 0..workers.min(host_count) {
                    let (host_ips, next_canary, intercepted_hosts, port_done) =
                        (&host_ips, &next_canary, &intercepted_hosts, &port_done);
                    scope.spawn(move || {
                        while !stop.load(Ordering::Relaxed) {
                            let idx = next_canary.fetch_add(1, Ordering::Relaxed);
                            let Some(&ip) = host_ips.get(idx) else {
                                break;
                            };
                            if network_probe::is_tcp_catch_all(
                                &discovery_canaries,
                                Duration::from_millis(200),
                                |port, timeout| backend.probe(ip, port, timeout, false).is_some(),
                            ) {
                                intercepted_hosts
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .insert(ip);
                                let n = port_done.fetch_add(port_count, Ordering::Relaxed)
                                    + port_count;
                                let _ = send.send(Event::Stage(2, n.min(checks), checks));
                            }
                        }
                    });
                }
            });
            ensure!(
                !stop.load(Ordering::Relaxed),
                crate::network_diagnostics::NetworkError("msg.bf9060c43cea4af8")
            );
        }
        let mut port_tasks = Vec::new();
        {
            let skipped = intercepted_hosts
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            for &ip in &host_ips {
                if skipped.contains(&ip) {
                    continue;
                }
                for start in (u32::from(first)..=u32::from(last)).step_by(8) {
                    port_tasks.push(ScanTask::Ports(
                        ip,
                        start as u16,
                        (start + 7).min(u32::from(last)) as u16,
                    ));
                }
            }
        }
        let host_port_stats = Mutex::new(BTreeMap::<Ipv4Addr, (usize, usize)>::new());
        let next = AtomicUsize::new(0);
        thread::scope(|scope| {
            for _ in 0..workers {
                let (next, port_tasks, hosts, port_done, intercepted_hosts, host_port_stats) = (
                    &next,
                    &port_tasks,
                    &hosts,
                    &port_done,
                    &intercepted_hosts,
                    &host_port_stats,
                );
                scope.spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(task) = port_tasks.get(index) else {
                            break;
                        };
                        let ScanTask::Ports(ip, from, to) = *task else {
                            unreachable!()
                        };
                        let chunk_len = usize::from(to) - usize::from(from) + 1;
                        if intercepted_hosts
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .contains(&ip)
                        {
                            let n =
                                port_done.fetch_add(chunk_len, Ordering::Relaxed) + chunk_len;
                            if n % 32 == 0 || n >= checks {
                                let _ = send.send(Event::Stage(2, n.min(checks), checks));
                            }
                            continue;
                        }
                        for port in from..=to {
                            if stop.load(Ordering::Relaxed) {
                                break;
                            }
                            if intercepted_hosts
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .contains(&ip)
                            {
                                let remaining = usize::from(to) - usize::from(port) + 1;
                                let n = port_done.fetch_add(remaining, Ordering::Relaxed)
                                    + remaining;
                                if n % 32 == 0 || n >= checks {
                                    let _ = send.send(Event::Stage(2, n.min(checks), checks));
                                }
                                break;
                            }
                            let probed = backend.probe(
                                ip,
                                port,
                                Duration::from_millis(200),
                                information,
                            );
                            let mut tripped_flood = false;
                            let mut is_intercepted = false;
                            if port_count >= 64 {
                                let mut stats = host_port_stats
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner());
                                let entry = stats.entry(ip).or_insert((0, 0));
                                entry.0 += 1;
                                if probed.is_some() {
                                    entry.1 += 1;
                                }
                                if entry.1 >= 64 && entry.1 * 100 >= entry.0 * 80 {
                                    tripped_flood = intercepted_hosts
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .insert(ip);
                                    is_intercepted = true;
                                } else {
                                    is_intercepted = intercepted_hosts
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .contains(&ip);
                                }
                            }
                            if tripped_flood {
                                if let Some(h) = hosts
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .get_mut(&ip)
                                {
                                    h.ports.clear();
                                }
                                let _ = send.send(Event::ClearHostPorts(ip.to_string()));
                            } else if !is_intercepted {
                                if let Some(found_port) = probed {
                                    if !intercepted_hosts
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .contains(&ip)
                                    {
                                        if let Some(h) = hosts
                                            .lock()
                                            .unwrap_or_else(|e| e.into_inner())
                                            .get_mut(&ip)
                                        {
                                            if let Some((hint, stronger)) =
                                                system_hint(std::slice::from_ref(&found_port))
                                            {
                                                if h.system.is_empty() || stronger {
                                                    h.system = hint.display();
                                                    h.system_hint = Some(hint);
                                                }
                                            }
                                            let mut update = h.clone();
                                            update.ports = vec![found_port];
                                            let _ = send.send(Event::Host(update));
                                        }
                                    }
                                }
                            }
                            let n = port_done.fetch_add(1, Ordering::Relaxed) + 1;
                            if n % 32 == 0 || n >= checks {
                                let _ = send.send(Event::Stage(2, n.min(checks), checks));
                            }
                        }
                    }
                });
            }
        });
        ensure!(
            !stop.load(Ordering::Relaxed),
            crate::network_diagnostics::NetworkError("msg.bf9060c43cea4af8")
        );
        let _ = send.send(Event::Stage(2, checks, checks));
        let intercepted_list: Vec<Ipv4Addr> = intercepted_hosts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .copied()
            .collect();
        for ip in &intercepted_list {
            if let Some(h) = hosts
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get_mut(ip)
            {
                h.ports.clear();
            }
            let _ = send.send(Event::ClearHostPorts(ip.to_string()));
        }
        let intercepted_count = intercepted_list.len();
        if intercepted_count > 0 {
            let all_empty_mac = hosts
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .values()
                .all(|h| h.mac.is_empty());
            if (manual || all_empty_mac) && intercepted_count * 100 >= host_count * 80 {
                let _ = send.send(Event::ClearHosts);
                bail!(crate::network_diagnostics::NetworkError(
                    CATCH_ALL_ERROR_KEY
                ));
            }
            let _ = send.send(Event::Warning(TCP_CATCH_ALL_WARNING_KEY));
        }
    }
    if information && host_count > 0 {
        let _ = send.send(Event::Stage(3, 0, host_count));
        let info_tasks: Vec<ScanTask> = host_ips.iter().copied().map(ScanTask::Information).collect();
        let next = AtomicUsize::new(0);
        let info_done = AtomicUsize::new(0);
        thread::scope(|scope| {
            for _ in 0..workers {
                let (next, info_tasks, hosts, info_done) =
                    (&next, &info_tasks, &hosts, &info_done);
                scope.spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(ScanTask::Information(ip)) = info_tasks.get(index) else {
                            break;
                        };
                        let name = backend.name(*ip).unwrap_or_default();
                        if let Some(h) = hosts
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .get_mut(ip)
                        {
                            if !name.is_empty() {
                                h.name = name;
                            }
                            if !h.name.is_empty() {
                                let _ = send.send(Event::Host(h.clone()));
                            }
                        }
                        let n = info_done.fetch_add(1, Ordering::Relaxed) + 1;
                        let _ = send.send(Event::Stage(3, n, host_count));
                    }
                });
            }
        });
    }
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

#[cfg_attr(not(test), allow(dead_code))]
enum Event {
    Subnets(Result<Vec<Subnet>>),
    Host(Host),
    ClearHosts,
    ClearHostPorts(String),
    Warning(&'static str),
    #[allow(dead_code)]
    Progress(usize, usize),
    Finished(Result<()>),
    Echo(Result<Echo>),
    Geo(Result<(String, usize, Option<String>)>),
    Stage(usize, usize, usize),
    Resolved(String),
    #[allow(dead_code)]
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
    trace_error: String,
    trace_error_detail: Option<(String, anyhow::Error)>,
    map_error: String,
    map_error_detail: Option<(String, anyhow::Error)>,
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
    trace_view: crate::network_embedded::View,
    native_topology: crate::network_native_view::NativeTopologyView,
    #[cfg(target_os = "linux")]
    native_map: crate::network_native_view::NativeMapView,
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
            scan_threads: 50,
            trace: Default::default(),
            ping_log: Default::default(),
            ping_sent: Default::default(),
            ping_received: Default::default(),
            error: Default::default(),
            error_detail: None,
            trace_error: Default::default(),
            trace_error_detail: None,
            map_error: Default::default(),
            map_error_detail: None,
            status: Default::default(),
            shared: Default::default(),
            web: Default::default(),
            port_from: 10,
            port_to: 500,
            results_visible: Default::default(),
            stages: Default::default(),
            active_stage: Default::default(),
            topology_done: Default::default(),
            trace_completed: Default::default(),
            map_ready: Default::default(),
            trace_view: Default::default(),
            native_topology: Default::default(),
            #[cfg(target_os = "linux")]
            native_map: Default::default(),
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
#[cfg_attr(not(test), allow(dead_code))]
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
    #[cfg_attr(not(test), allow(dead_code))]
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
        .stderr(std::process::Stdio::piped())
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
    let stderr = child.0.stderr.take();
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout
            .take(1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map(|_| bytes)
    });
    let stderr_reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(err) = stderr {
            let _ = err.take(4096).read_to_end(&mut bytes);
        }
        bytes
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
    let stderr_bytes = stderr_reader.join().unwrap_or_default();
    ensure!(
        !stop.load(Ordering::Relaxed),
        crate::network_diagnostics::NetworkError("msg.6862e8da8c9759e1")
    );
    if !status.success() {
        let base = crate::network_diagnostics::NetworkError("msg.bf255c2d306942fd").to_string();
        let detail = String::from_utf8_lossy(&stderr_bytes);
        let trimmed = detail.trim();
        if trimmed.is_empty() {
            bail!(crate::network_diagnostics::NetworkError(
                "msg.bf255c2d306942fd"
            ));
        }
        bail!("{base}: {trimmed}");
    }
    ensure!(
        bytes.len() <= 1024 * 1024,
        crate::network_diagnostics::NetworkError("msg.952bfd45f2b6e518")
    );
    Ok(bytes)
}
#[allow(dead_code)]
fn parse_linux_ip_addr_and_routes(addr_output: &str, route_output: &str) -> Vec<Subnet> {
    let mut gateways: BTreeMap<String, String> = BTreeMap::new();
    for line in route_output.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.first().copied() != Some("default") {
            continue;
        }
        let via = tokens
            .windows(2)
            .find(|w| w[0] == "via")
            .map(|w| w[1].to_owned());
        let dev = tokens
            .windows(2)
            .find(|w| w[0] == "dev")
            .map(|w| w[1].to_owned());
        if let (Some(dev), Some(via)) = (dev, via) {
            gateways.entry(dev).or_insert(via);
        }
    }
    let mut subnets = Vec::new();
    for line in addr_output.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.len() < 4 {
            continue;
        }
        let iface = tokens[1]
            .trim_end_matches(':')
            .split('@')
            .next()
            .unwrap_or("")
            .to_owned();
        if iface.is_empty() || iface == "lo" {
            continue;
        }
        let Some(inet_pos) = tokens.iter().position(|&t| t == "inet") else {
            continue;
        };
        let Some(cidr) = tokens.get(inet_pos + 1) else {
            continue;
        };
        let Some((ip_str, prefix_str)) = cidr.split_once('/') else {
            continue;
        };
        let Ok(ip) = ip_str.parse::<Ipv4Addr>() else {
            continue;
        };
        let Ok(prefix) = prefix_str.parse::<u8>() else {
            continue;
        };
        if ip.is_loopback() {
            continue;
        }
        let gateway = gateways.get(&iface).cloned().unwrap_or_default();
        let subnet = Subnet {
            ip,
            prefix,
            interface: iface,
            gateway,
        };
        if subnet.bounds().is_ok() {
            subnets.push(subnet);
        }
    }
    subnets.sort_by_key(|s| (s.ip, s.prefix));
    subnets.dedup_by(|a, b| a.ip == b.ip && a.prefix == b.prefix && a.interface == b.interface);
    subnets
}

#[allow(dead_code)]
fn parse_linux_proc_arp(content: &str) -> BTreeMap<String, (String, String)> {
    let mut out = BTreeMap::new();
    for line in content.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 4 {
            continue;
        }
        if cols[0].parse::<Ipv4Addr>().is_err() {
            continue;
        }
        let mac = cols[3].trim();
        if mac.is_empty() || mac == "00:00:00:00:00:00" {
            continue;
        }
        let state = match cols[2] {
            "0x2" => "Reachable",
            "0x6" => "Permanent",
            _ => "Stale",
        };
        out.insert(
            cols[0].to_owned(),
            (mac.to_ascii_uppercase(), state.to_owned()),
        );
    }
    out
}

#[allow(dead_code)]
fn parse_linux_ip_neigh(output: &str) -> BTreeMap<String, (String, String)> {
    let mut out = BTreeMap::new();
    for line in output.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        let Some(ip) = tokens.first().copied() else {
            continue;
        };
        if ip.parse::<Ipv4Addr>().is_err() {
            continue;
        }
        let Some(ll_pos) = tokens.iter().position(|&t| t == "lladdr") else {
            continue;
        };
        let Some(mac) = tokens.get(ll_pos + 1).copied() else {
            continue;
        };
        if mac.is_empty() || mac == "00:00:00:00:00:00" {
            continue;
        }
        let state = tokens.last().copied().unwrap_or("REACHABLE");
        out.insert(
            ip.to_owned(),
            (mac.to_ascii_uppercase(), state.to_owned()),
        );
    }
    out
}

#[allow(dead_code)]
fn filter_linux_link_subnets(subnets: Vec<Subnet>, link_output: &str) -> Vec<Subnet> {
    let mut blocked = BTreeSet::new();
    for line in link_output.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.len() < 3 {
            continue;
        }
        let iface = tokens[1]
            .trim_end_matches(':')
            .split('@')
            .next()
            .unwrap_or("");
        let flags = tokens[2].trim_matches(['<', '>']);
        let is_bad = flags.split(',').any(|flag| {
            matches!(flag, "NO-CARRIER" | "POINTOPOINT" | "NOARP" | "LOOPBACK")
        });
        if is_bad && !iface.is_empty() {
            blocked.insert(iface.to_owned());
        }
    }
    subnets
        .into_iter()
        .filter(|s| s.prefix < 32 && !blocked.contains(&s.interface))
        .collect()
}

fn discover_subnets(stop: &AtomicBool) -> Result<Vec<Subnet>> {
    #[cfg(windows)]
    {
        let script = "$ErrorActionPreference='Stop';[Console]::OutputEncoding=[Text.UTF8Encoding]::new(); $up=@(Get-NetIPInterface -AddressFamily IPv4 -ErrorAction SilentlyContinue | Where-Object { $_.ConnectionState -eq 'Connected' } | ForEach-Object { $_.ifIndex }); $rows=@(Get-NetIPAddress -AddressFamily IPv4 | Where-Object { $_.AddressState -eq 'Preferred' -and $_.InterfaceAlias -notmatch 'Loopback' -and $_.PrefixLength -lt 32 -and ($up.Count -eq 0 -or $up -contains $_.InterfaceIndex) } | ForEach-Object { $g=Get-NetRoute -InterfaceIndex $_.InterfaceIndex -DestinationPrefix '0.0.0.0/0' -ErrorAction SilentlyContinue | Select-Object -First 1; @{ip=$_.IPAddress;prefix=[int]$_.PrefixLength;interface=$_.InterfaceAlias;gateway=[string]$g.NextHop} }); ConvertTo-Json -InputObject $rows -Compress";
        let output = system_json(script, stop)?;
        let mut subnets: Vec<Subnet> = serde_json::from_slice(&output).context(
            crate::network_diagnostics::NetworkError("msg.4348d1f36064e1d7"),
        )?;
        subnets.retain(|s| s.prefix < 32 && s.bounds().is_ok());
        subnets.sort_by_key(|s| (s.ip, s.prefix));
        ensure!(
            !subnets.is_empty(),
            crate::network_diagnostics::NetworkError("msg.5004b0d043df4792")
        );
        Ok(subnets)
    }
    #[cfg(target_os = "linux")]
    {
        use std::io::Read;
        let run_ip = |args: &[&str]| -> Result<(std::process::ExitStatus, Vec<u8>, Vec<u8>)> {
            ensure!(
                !stop.load(Ordering::Relaxed),
                crate::network_diagnostics::NetworkError("msg.90dae2bf7bd0a56b")
            );
            let mut child = std::process::Command::new("ip")
                .env("LC_ALL", "C")
                .args(args)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .context(crate::network_diagnostics::NetworkError(
                    "msg.4348d1f36064e1d7",
                ))?;
            let stdout = child.stdout.take();
            let stderr = child.stderr.take();
            let out_t = thread::spawn(move || {
                let mut buf = Vec::new();
                if let Some(s) = stdout {
                    let _ = s.take(1024 * 1024).read_to_end(&mut buf);
                }
                buf
            });
            let err_t = thread::spawn(move || {
                let mut buf = Vec::new();
                if let Some(s) = stderr {
                    let _ = s.take(4096).read_to_end(&mut buf);
                }
                buf
            });
            let deadline = std::time::Instant::now() + Duration::from_secs(15);
            let mut timed_out = false;
            let status = loop {
                if stop.load(Ordering::Relaxed) {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_t.join();
                    let _ = err_t.join();
                    bail!(crate::network_diagnostics::NetworkError(
                        "msg.90dae2bf7bd0a56b"
                    ));
                }
                if std::time::Instant::now() >= deadline {
                    timed_out = true;
                    let _ = child.kill();
                    break child.wait()?;
                }
                if let Some(status) = child.try_wait()? {
                    break status;
                }
                thread::sleep(Duration::from_millis(25));
            };
            let out_bytes = out_t.join().unwrap_or_default();
            let err_bytes = err_t.join().unwrap_or_default();
            ensure!(
                !timed_out,
                crate::network_diagnostics::NetworkError("msg.4348d1f36064e1d7")
            );
            Ok((status, out_bytes, err_bytes))
        };
        let (addr_status, addr_stdout, addr_stderr) = run_ip(&["-4", "-o", "addr", "show", "up"])?;
        if !addr_status.success() {
            let base = crate::network_diagnostics::NetworkError("msg.4348d1f36064e1d7").to_string();
            let detail = String::from_utf8_lossy(&addr_stderr);
            let trimmed = detail.trim();
            if trimmed.is_empty() {
                bail!(crate::network_diagnostics::NetworkError(
                    "msg.4348d1f36064e1d7"
                ));
            }
            bail!("{base}: {trimmed}");
        }
        let route_out = run_ip(&["-4", "route", "show", "default"])
            .ok()
            .filter(|(s, _, _)| s.success())
            .map(|(_, o, _)| String::from_utf8_lossy(&o).into_owned())
            .unwrap_or_default();
        let link_out = run_ip(&["-o", "link", "show"])
            .ok()
            .filter(|(s, _, _)| s.success())
            .map(|(_, o, _)| String::from_utf8_lossy(&o).into_owned())
            .unwrap_or_default();
        let parsed = parse_linux_ip_addr_and_routes(
            &String::from_utf8_lossy(&addr_stdout),
            &route_out,
        );
        let subnets = if link_out.is_empty() {
            parsed.into_iter().filter(|s| s.prefix < 32).collect()
        } else {
            let filtered = filter_linux_link_subnets(parsed.clone(), &link_out);
            if filtered.is_empty() {
                parsed.into_iter().filter(|s| s.prefix < 32).collect()
            } else {
                filtered
            }
        };
        ensure!(
            !subnets.is_empty(),
            crate::network_diagnostics::NetworkError("msg.5004b0d043df4792")
        );
        Ok(subnets)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = stop;
        bail!(crate::network_diagnostics::NetworkError(
            "msg.12ac11962842d0a9"
        ))
    }
}
#[allow(dead_code)]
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
        BTreeMap::new()
    }
    #[cfg(target_os = "linux")]
    {
        let mut map = std::fs::read_to_string("/proc/net/arp")
            .map(|content| parse_linux_proc_arp(&content))
            .unwrap_or_default();
        if !stop.load(Ordering::Relaxed) {
            if let Ok(output) = std::process::Command::new("ip")
                .env("LC_ALL", "C")
                .args(["-4", "neigh", "show"])
                .stdin(std::process::Stdio::null())
                .output()
            {
                for (ip, entry) in parse_linux_ip_neigh(&String::from_utf8_lossy(&output.stdout)) {
                    map.entry(ip).or_insert(entry);
                }
            }
        }
        map
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = stop;
        BTreeMap::new()
    }
}

impl Manager {
    const TRACE_WINDOW_ID: &'static str = "network-trace";

    pub(crate) fn reset_topology_results(&mut self) {
        if self.job.is_some() {
            return;
        }
        self.hosts.clear();
        self.stages = [(0, 0); 4];
        self.active_stage = 0;
        self.topology_done = false;
        self.status = ScanStatus::Empty;
        self.error.clear();
        self.error_detail = None;
        self.results_visible = false;
        self.native_topology = Default::default();
        self.export_requested = false;
        self.export_task = None;
        self.export_feedback.busy = false;
        self.snapshot_dirty = true;
    }

    pub(crate) fn focus_trace(ctx: &egui::Context) {
        crate::ui_dialogs::focus_existing_dialog(ctx, egui::Id::unique(Self::TRACE_WINDOW_ID));
    }

    fn set_network_error(&mut self, error: anyhow::Error) {
        self.error = error.to_string();
        self.error_detail = Some((self.error.clone(), error));
    }
    fn set_trace_error(&mut self, error: anyhow::Error) {
        self.trace_error = error.to_string();
        self.trace_error_detail = Some((self.trace_error.clone(), error));
    }
    fn clear_trace_error(&mut self) {
        self.trace_error.clear();
        self.trace_error_detail = None;
    }
    fn set_map_error(&mut self, error: anyhow::Error) {
        self.map_error = error.to_string();
        self.map_error_detail = Some((self.map_error.clone(), error));
    }
    fn clear_map_error(&mut self) {
        self.map_error.clear();
        self.map_error_detail = None;
    }
    fn display_error(&self) -> String {
        self.error_detail
            .as_ref()
            .filter(|(original, _)| *original == self.error)
            .map(|(_, error)| error.to_string())
            .unwrap_or_else(|| self.error.clone())
    }
    fn display_trace_error(&self) -> String {
        self.trace_error_detail
            .as_ref()
            .filter(|(original, _)| *original == self.trace_error)
            .map(|(_, error)| error.to_string())
            .unwrap_or_else(|| self.trace_error.clone())
    }
    fn display_map_error(&self) -> String {
        self.map_error_detail
            .as_ref()
            .filter(|(original, _)| *original == self.map_error)
            .map(|(_, error)| error.to_string())
            .unwrap_or_else(|| self.map_error.clone())
    }
    fn display_trace_or_map_error(&self) -> String {
        let trace_msg = self.display_trace_error();
        let map_msg = self.display_map_error();
        if self.map_visible && !map_msg.is_empty() {
            map_msg
        } else if !trace_msg.is_empty() {
            trace_msg
        } else {
            map_msg
        }
    }
    
    
    
    
    
    pub(crate) fn open_ping(&mut self, ip: &str) {
        if !crate::enterprise_policy::current().allow_ping {
            self.set_network_error(NetworkError("msg.596ebff47c93b467").into());
            return;
        }
        self.ping_visible = true;
        self.ping_address = ip.into();
        self.ping_monitor.open(ip);
    }

    fn close_ping(&mut self) {
        self.ping_visible = false;
        self.ping = None;
        self.ping_monitor.stop();
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn ping_menu_item(&mut self, ui: &mut egui::Ui) {
        let policy = crate::enterprise_policy::current();
        if !policy.allow_ping && policy.hide_disabled_ui {
            return;
        }
        let label = crate::i18n::text("msg.906055e56391a936");
        if crate::navigation_menu::window_item(ui, label, self.ping_visible, policy.allow_ping)
            .clicked()
        {
            if self.ping_visible {
                self.close_ping();
            } else {
                self.open_ping("");
            }
            ui.close();
        }
    }

    pub(crate) fn open_trace(&mut self, map: bool) {
        let policy = crate::enterprise_policy::current();
        if !policy.allow_traceroute || (map && !policy.allow_online_maps) {
            let err: anyhow::Error = NetworkError("msg.596ebff47c93b467").into();
            if map && !policy.allow_online_maps {
                self.set_map_error(NetworkError("msg.596ebff47c93b467").into());
            } else {
                self.set_trace_error(NetworkError("msg.596ebff47c93b467").into());
            }
            self.set_network_error(err);
            return;
        }
        self.trace_visible = true;
        self.map_visible = map;
    }

    fn close_trace(&mut self) {
        self.trace_visible = false;
        self.trace_job = None;
        self.geo = None;
        self.trace_view = Default::default();
        #[cfg(target_os = "linux")]
        {
            self.native_map = Default::default();
        }
        self.snapshot_dirty = true;
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn trace_menu_item(&mut self, ui: &mut egui::Ui, map: bool) {
        let policy = crate::enterprise_policy::current();
        let allowed = policy.allow_traceroute && (!map || policy.allow_online_maps);
        if !allowed && policy.hide_disabled_ui {
            return;
        }
        let label = crate::i18n::text(if map { "msg.c46aa4cf35cbe90f" } else { "msg.5e472e4e9f363779" });
        let open = self.trace_visible && self.map_visible == map;
        if crate::navigation_menu::window_item(ui, label, open, allowed).clicked() {
            if open {
                self.close_trace();
            } else {
                self.open_trace(map);
                Self::focus_trace(ui.ctx());
            }
            ui.close();
        }
    }
    fn load_subnets(&mut self) {
        if !crate::enterprise_policy::current().allow_network_scanner {
            self.set_network_error(NetworkError("msg.596ebff47c93b467").into());
            return;
        }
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
                self.error.clear();
                self.error_detail = None;
                self.job = Some(Job { cancel, receive });
                self.snapshot_dirty = true;
            }
            Err(e) => self.error = e.to_string(),
        }
    }
    fn start(&mut self) {
        if !crate::enterprise_policy::current().allow_network_scanner {
            self.set_network_error(NetworkError("msg.596ebff47c93b467").into());
            return;
        }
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
        let first = if self.port_from == 0 {
            10
        } else {
            self.port_from
        };
        let last = if self.port_to == 0 {
            500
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
            50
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
                self.error_detail = None;
                self.native_topology = Default::default();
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
        let response = crate::ui_widgets::pasteable_singleline_with_id(
            ui,
            id,
            egui::TextEdit::singleline(address).desired_width(f32::INFINITY),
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
                self.clear_trace_error();
                self.clear_map_error();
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
        let policy = crate::enterprise_policy::current();
        let allowed = if trace {
            policy.allow_traceroute && (!self.map_visible || policy.allow_online_maps)
        } else {
            policy.allow_ping
        };
        if !allowed {
            self.set_trace_error(NetworkError("msg.596ebff47c93b467").into());
            self.set_network_error(NetworkError("msg.596ebff47c93b467").into());
            return;
        }
        let target = if trace {
            self.trace_address.trim().to_owned()
        } else {
            self.ping_address.trim().to_owned()
        };
        if !valid_echo_target(&target) {
            self.set_trace_error(NetworkError("msg.cff4d5d0f201a792").into());
            self.set_network_error(NetworkError("msg.cff4d5d0f201a792").into());
            return;
        }
        let requested = target.clone();
        self.error.clear();
        self.error_detail = None;
        self.clear_trace_error();
        if trace {
            self.clear_map_error();
        }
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
                        |ttl| network_probe::echo_with_stop(ip, ttl, 1000, &stop),
                        |echo| send.send(Event::Echo(Ok(echo))).is_ok(),
                    );
                    let _ = send.send(Event::Finished(result));
                    return;
                }
                while !stop.load(Ordering::Relaxed) {
                    let result = network_probe::echo_with_stop(ip, 64, 1000, &stop);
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
            self.set_trace_error(e.into());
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

    #[allow(dead_code)]
    pub(crate) fn on_network_change(&mut self) {
        self.ping_monitor.on_network_change();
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
                self.export_feedback.message = self.export_message.display();
                if let Ok(mut shared) = self.shared.lock() {
                    shared.export = self.export_feedback.clone();
                }
                self.snapshot_dirty = true;
            }
        }
        let mut web_actions = Vec::new();
        if let Some(web) = &mut self.web {
            while let Ok(item) = web.actions.try_recv() {
                web_actions.push(item);
            }
        }
        if !web_actions.is_empty() {
            for (action, ip) in web_actions {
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
                    "scan" => {
                        if crate::enterprise_policy::current().allow_network_scanner {
                            scanner.open_host(&ip);
                        }
                    }
                    "ping" => {
                        self.open_ping(&ip);
                    }
                    "trace" => {
                        if crate::enterprise_policy::current().allow_traceroute {
                            self.trace_address = ip;
                            self.open_trace(false);
                        }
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
            let mut disconnected_unexpected = false;
            if let Some(job) = slot.as_ref() {
                for _ in 0..512 {
                    let event = match job.receive.try_recv() {
                        Ok(v) => v,
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(_) => {
                            finished = true;
                            if !job.cancel.load(Ordering::Relaxed) {
                                disconnected_unexpected = true;
                            }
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
                                    self.selected = default_selected_subnets(&self.subnets);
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
                        Event::ClearHosts => {
                            self.hosts.clear();
                        }
                        Event::ClearHostPorts(ip) => {
                            if let Some(host) = self.hosts.iter_mut().find(|h| h.ip == ip) {
                                host.ports.clear();
                            }
                        }
                        Event::Warning(key) => {
                            let err: anyhow::Error = NetworkError(key).into();
                            self.error = err.to_string();
                            self.error_detail = Some((self.error.clone(), err));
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
                                    result.is_ok() && !cancelled && self.trace_error.is_empty();
                            }
                            if let Err(e) = result {
                                if !cancelled {
                                    match kind {
                                        0 => {
                                            self.error = e.to_string();
                                            self.error_detail = Some((self.error.clone(), e));
                                        }
                                        3 => {
                                            self.map_error = e.to_string();
                                            self.map_error_detail =
                                                Some((self.map_error.clone(), e));
                                        }
                                        _ => {
                                            self.trace_error = e.to_string();
                                            self.trace_error_detail =
                                                Some((self.trace_error.clone(), e));
                                        }
                                    }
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
                                self.trace_error = e.to_string();
                                self.trace_error_detail = Some((self.trace_error.clone(), e));
                                finished = true;
                            }
                        },
                        Event::Geo(result) => {
                            finished = true;
                            match result {
                                Ok((points, failures, first_error)) => {
                                    self.map_points = points;
                                    self.map_ready = true;
                                    if failures > 0 {
                                        let base = crate::tr_format!(
                                            "msg.3a191928628e9fba",
                                            count = failures
                                        );
                                        self.map_error = match first_error {
                                            Some(reason) if !reason.trim().is_empty() => {
                                                format!("{base}: {reason}")
                                            }
                                            _ => base,
                                        };
                                        self.map_error_detail = None;
                                    }
                                }
                                Err(e) => {
                                    self.map_error = e.to_string();
                                    self.map_error_detail = Some((self.map_error.clone(), e));
                                }
                            }
                        }
                    }
                }
            }
            if finished {
                *slot = None;
                if disconnected_unexpected {
                    let err: anyhow::Error = NetworkError("msg.338fa715e4c37d54").into();
                    match kind {
                        0 => {
                            self.set_network_error(err);
                            self.status = ScanStatus::Stopped;
                        }
                        3 => self.set_map_error(err),
                        _ => self.set_trace_error(err),
                    }
                }
                if kind != 1 {
                    self.snapshot_dirty = true;
                }
            }
        }
        if self.map_visible
            && crate::enterprise_policy::current().allow_online_maps
            && self.trace_completed
            && self.geo.is_none()
            && !self.map_ready
            && self.map_error.is_empty()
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
                self.export_feedback.message = self.export_message.display();
                if let Ok(mut shared) = self.shared.lock() {
                    shared.export = self.export_feedback.clone();
                }
                self.snapshot_dirty = true;
            }
        }
        if !self.trace_visible || !self.map_visible {
            self.trace_view.hide();
        }
        if self.visible {
            if self.port_from == 0 {
                self.port_from = 10;
            }
            if self.port_to == 0 {
                self.port_to = 500;
            }
            if crate::enterprise_policy::current().allow_network_scanner
                && self.subnets.is_empty()
                && self.cidr.trim().is_empty()
                && self.job.is_none()
                && self.error.is_empty()
            {
                self.load_subnets();
            }
            let mut open = true;
            crate::ui_dialogs::Window::new("msg.ad8b443d19becb9a")
                .independent(true)
                .open(&mut open)
                .default_size([1350., 800.])
                .show(ctx, |ui| {
                    ui.add_enabled_ui(self.job.is_none(), |ui| {
                        ui.horizontal(|ui| {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.24ee71c3e41eb1bb"),
                            );
                            ui.scope(|ui| {
                                ui.visuals_mut().weak_text_color =
                                    Some(egui::Color32::from_rgb(92, 96, 98));
                                crate::ui_widgets::pasteable_singleline_with_id(
                                    ui,
                                    ui.make_persistent_id("topology-cidr-input"),
                                    topology_cidr_input(&mut self.cidr, ui.available_width()),
                                );
                            });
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
                                this.scan_threads = 50;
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
                            crate::enterprise_policy::current().allow_network_scanner
                                && (!self.cidr.trim().is_empty() || !self.selected.is_empty())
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
                        let has_results = !self.hosts.is_empty()
                            || self.topology_done
                            || self.stages.iter().any(|&(done, total)| done > 0 || total > 0)
                            || !matches!(self.status, ScanStatus::Empty)
                            || !self.error.is_empty();
                        if ui
                            .add_enabled(
                                self.job.is_none() && has_results,
                                egui::Button::new(crate::i18n::text("msg.14b4afa6ab38f7e4")),
                            )
                            .clicked()
                        {
                            self.reset_topology_results();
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
            let mut open = true;
            let mut native_actions = Vec::new();
            crate::ui_dialogs::Window::new("msg.571bde60049e9756")
                .independent(true)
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
                    let status_text = self.status.display();
                    let export_msg = self.export_message.display();
                    let export_notice = (!export_msg.is_empty())
                        .then_some((export_msg.as_str(), self.export_feedback.error));
                    native_actions = self.native_topology.show(
                        ui,
                        &self.hosts,
                        &self.subnets,
                        self.job.is_some(),
                        &status_text,
                        self.export_feedback.busy,
                        export_notice,
                    );
                });
            for action in native_actions {
                match action {
                    crate::network_native_view::TopologyAction::StopScan => {
                        if let Some(job) = &self.job {
                            job.cancel.store(true, Ordering::Relaxed);
                        }
                    }
                    crate::network_native_view::TopologyAction::ExportXlsx => {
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
                    }
                    crate::network_native_view::TopologyAction::ScanHost(ip) => {
                        if crate::enterprise_policy::current().allow_network_scanner {
                            scanner.open_host(&ip);
                        }
                    }
                    crate::network_native_view::TopologyAction::PingHost(ip) => {
                        self.open_ping(&ip);
                    }
                    crate::network_native_view::TopologyAction::TraceHost(ip) => {
                        if crate::enterprise_policy::current().allow_traceroute {
                            self.trace_address = ip;
                            self.open_trace(false);
                        }
                    }
                }
            }
            self.results_visible = open;
            if !open {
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
                .independent(true)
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
            .id(egui::Id::unique(Self::TRACE_WINDOW_ID))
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
                        let addr_resp = self.address_input(ui, true);
                        if !active
                            && addr_resp.lost_focus()
                            && ui.input(|i| i.key_pressed(egui::Key::Enter))
                        {
                            self.start_echo(true);
                        }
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
                    #[cfg(not(target_os = "linux"))]
                    self.open_web();
                    let mut map = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(panes[1])
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                    );
                    map.set_clip_rect(panes[1].intersect(ui.clip_rect()));
                    #[cfg(target_os = "linux")]
                    {
                        self.native_map.show(
                            &mut map,
                            &self.map_points,
                            self.trace.len(),
                            panes[1].height(),
                        );
                    }
                    #[cfg(not(target_os = "linux"))]
                    if let Some(web) = &self.web {
                        if let Err(e) =
                            self.trace_view
                                .show(&mut map, &web.url(true), panes[1].height())
                        {
                            self.set_map_error(e);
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
                crate::ui_widgets::error_notification(ui, &self.display_trace_or_map_error());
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
            || self.export_requested
            || self.export_task.is_some()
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
                            ui.allocate_ui_with_layout(
                                egui::vec2(available * widths[index], row),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    crate::ui_widgets::copyable_table_cell(ui, text, text);
                                },
                            );
                        }
                    });
                }
            });
    }
    fn start_geo(&mut self) {
        if !crate::enterprise_policy::current().allow_online_maps {
            self.set_map_error(NetworkError("msg.596ebff47c93b467").into());
            return;
        }
        let hops = self.trace.clone();
        let (send, receive) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        match thread::Builder::new()
            .name("trace-geolocation".into())
            .spawn(move || {
                let result = crate::network_map::locate_online_detailed(&hops, &stop);
                let _ = send.send(Event::Geo(result));
            }) {
            Ok(_) => {
                self.clear_map_error();
                self.geo = Some(Job { cancel, receive });
                self.snapshot_dirty = true;
            }
            Err(e) => self.set_map_error(e.into()),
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
    if target.starts_with('[') || target.ends_with(']') {
        if target.starts_with('[') && target.ends_with(']') && target.len() > 2 {
            let inner = &target[1..target.len() - 1];
            return !inner.contains('[')
                && !inner.contains(']')
                && inner.parse::<IpAddr>().is_ok();
        }
        return false;
    }
    if target.parse::<IpAddr>().is_ok() {
        return true;
    }
    !target
        .chars()
        .any(|c| matches!(c, '/' | '\\' | ':' | '@' | '[' | ']' | '?' | '#' | '%'))
}









fn topology_cidr_input<'a>(cidr: &'a mut String, width: f32) -> egui::TextEdit<'a> {
    egui::TextEdit::singleline(cidr)
        .hint_text(
            egui::RichText::new("10.8.200.0/24").color(egui::Color32::from_rgb(92, 96, 98)),
        )
        .text_color(egui::Color32::WHITE)
        .char_limit(32)
        .desired_width(width)
}
