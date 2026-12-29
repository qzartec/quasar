use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::Read,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

#[cfg(windows)]
#[derive(Debug)]
struct IcmpError(std::io::Error);
#[cfg(windows)]
impl std::fmt::Display for IcmpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ICMP: {}", self.0)
    }
}
#[cfg(windows)]
impl std::error::Error for IcmpError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}

pub(crate) fn service(port: u16) -> (&'static str, &'static str) {
    match port {
        20 => ("ftp-data", crate::i18n::text("msg.1ed643e2a14ef567")),
        21 => ("ftp", crate::i18n::text("msg.544f9c1eeb73a77d")),
        22 => ("ssh", crate::i18n::text("msg.70bbaf5412a92bb5")),
        23 => ("telnet", crate::i18n::text("msg.a7ea9f4aeb0c87da")),
        25 | 587 => ("smtp", crate::i18n::text("msg.108b38965250dfd8")),
        53 => ("dns", crate::i18n::text("msg.998e17f0cf8d658b")),
        80 | 8000 | 8080 => ("http", crate::i18n::text("msg.fc5feb8fe3a8bb6c")),
        110 => ("pop3", crate::i18n::text("msg.5c5bcd3ea86356fd")),
        111 => ("rpcbind", crate::i18n::text("msg.788be4acc0e88c58")),
        135 => ("msrpc", "Microsoft RPC"),
        139 => ("netbios-ssn", crate::i18n::text("msg.84601abdd33dc595")),
        143 => ("imap", crate::i18n::text("msg.dea372f581ce169c")),
        389 => ("ldap", crate::i18n::text("msg.0b466c9b3ad41074")),
        443 | 8443 => ("https", crate::i18n::text("msg.11cd1d41ce13d22a")),
        445 => ("smb", crate::i18n::text("msg.a9135fdc7cdb2cf8")),
        465 => ("smtps", crate::i18n::text("msg.df5d00be00dae00b")),
        636 => ("ldaps", crate::i18n::text("msg.27800411ad30f82c")),
        990 => ("ftps", crate::i18n::text("msg.013dc1d27536b340")),
        993 => ("imaps", crate::i18n::text("msg.5e003e726bc2e49e")),
        995 => ("pop3s", crate::i18n::text("msg.b78bc74fed54ef97")),
        1433 => ("mssql", "Microsoft SQL Server"),
        1521 => ("oracle", crate::i18n::text("msg.ad4f438f7ca34b2b")),
        2049 => ("nfs", crate::i18n::text("msg.f3181d055950c3b4")),
        2375 | 2376 => ("docker", crate::i18n::text("msg.8b0cc73d36bdf0d6")),
        3306 => ("mysql", "MySQL / MariaDB"),
        3389 => ("rdp", crate::i18n::text("msg.027b01c206a8c4d7")),
        5432 => ("postgresql", "PostgreSQL"),
        5985 | 5986 => ("winrm", crate::i18n::text("msg.65d0a0b2a3f3b55c")),
        5900..=5999 => ("vnc", crate::i18n::text("msg.115a0ffa53264c6a")),
        6379 => ("redis", "Redis"),
        6443 => ("kubernetes", crate::i18n::text("msg.0e69a028438b8f4e")),
        9200 => ("elasticsearch", crate::i18n::text("msg.c5aaf91653d168ee")),
        27017 => ("mongodb", "MongoDB"),
        _ => ("unknown", crate::i18n::text("msg.37e4be8daf0ecad0")),
    }
}



#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Port {
    pub ip: String,
    pub port: u16,
    pub protocol: String,
    pub service: String,
    pub description: String,
    pub latency_ms: f64,
    pub banner: String,
    pub observed: String,
    #[serde(skip)]
    pub own_description: bool,
}
impl Port {
    pub(crate) fn display_description(&self) -> &str {
        if self.own_description {
            service(self.port).1
        } else {
            &self.description
        }
    }
}
pub(crate) fn probe(ip: IpAddr, port: u16, timeout: Duration, information: bool) -> Option<Port> {
    let start = Instant::now();
    let mut socket = TcpStream::connect_timeout(&SocketAddr::from((ip, port)), timeout).ok()?;
    let elapsed = start.elapsed();
    let mut banner = String::new();
    if information && matches!(port, 21 | 22 | 25 | 110 | 143 | 587) {
        let _ = socket.set_read_timeout(Some(timeout.min(Duration::from_millis(300))));
        let mut data = [0u8; 1024];
        if let Ok(count) = socket.read(&mut data) {
            banner = decode_greeting(&data[..count]);
        }
    }
    let (service, description) = service(port);
    Some(Port {
        ip: ip.to_string(),
        port,
        protocol: "TCP".into(),
        service: service.into(),
        description: description.into(),
        latency_ms: elapsed.as_secs_f64() * 1000.,
        banner,
        observed: chrono::Utc::now().to_rfc3339(),
        own_description: true,
    })
}

const CANARY_POOL: [u16; 8] = [54327, 59183, 63419, 49871, 61297, 57829, 52433, 64151];

pub(crate) fn pick_canary_ports(exclude_from: u16, exclude_to: u16) -> [u16; 3] {
    let mut chosen = [0u16; 3];
    let mut count = 0usize;
    for &port in &CANARY_POOL {
        if !(exclude_from..=exclude_to).contains(&port) {
            chosen[count] = port;
            count += 1;
            if count == 3 {
                return chosen;
            }
        }
    }
    for &port in &CANARY_POOL {
        if !chosen[..count].contains(&port) {
            chosen[count] = port;
            count += 1;
            if count == 3 {
                return chosen;
            }
        }
    }
    chosen
}

pub(crate) fn is_tcp_catch_all<F>(
    canaries: &[u16; 3],
    timeout: Duration,
    mut probe_port: F,
) -> bool
where
    F: FnMut(u16, Duration) -> bool,
{
    canaries.iter().all(|&port| probe_port(port, timeout))
}

pub(crate) const DISCOVERY_TCP_PORTS: [u16; 8] = [22, 80, 443, 445, 3389, 21, 8080, 8443];

#[derive(Clone, Debug)]
pub(crate) enum DiscoveryTcpResult {
    Open(Port),
    Refused(u32),
    Silent,
}

fn port_from_connect(ip: IpAddr, port: u16, elapsed: Duration) -> Port {
    let (svc, description) = service(port);
    Port {
        ip: ip.to_string(),
        port,
        protocol: "TCP".into(),
        service: svc.into(),
        description: description.into(),
        latency_ms: elapsed.as_secs_f64() * 1000.,
        banner: String::new(),
        observed: chrono::Utc::now().to_rfc3339(),
        own_description: true,
    }
}

pub(crate) fn probe_popular_tcp(
    ip: IpAddr,
    ports: &[u16],
    timeout: Duration,
) -> DiscoveryTcpResult {
    if ports.is_empty() {
        return DiscoveryTcpResult::Silent;
    }
    if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
    {
        return runtime.block_on(async {
            let mut set = tokio::task::JoinSet::new();
            for &port in ports {
                let target = SocketAddr::from((ip, port));
                set.spawn(async move {
                    let started = Instant::now();
                    match tokio::time::timeout(timeout, tokio::net::TcpStream::connect(target))
                        .await
                    {
                        Ok(Ok(_stream)) => Some((port, started.elapsed(), true)),
                        Ok(Err(err)) if err.kind() == std::io::ErrorKind::ConnectionRefused => {
                            Some((port, started.elapsed(), false))
                        }
                        _ => None,
                    }
                });
            }
            let mut first_refused: Option<u32> = None;
            while let Some(joined) = set.join_next().await {
                if let Ok(Some((port, elapsed, open))) = joined {
                    if open {
                        set.abort_all();
                        return DiscoveryTcpResult::Open(port_from_connect(ip, port, elapsed));
                    }
                    let ms = elapsed.as_millis().min(u32::MAX as u128) as u32;
                    first_refused = Some(first_refused.map_or(ms, |prev| prev.min(ms)));
                }
            }
            match first_refused {
                Some(ms) => DiscoveryTcpResult::Refused(ms),
                None => DiscoveryTcpResult::Silent,
            }
        });
    }
    let mut first_refused: Option<u32> = None;
    for &port in ports {
        let started = Instant::now();
        match TcpStream::connect_timeout(&SocketAddr::from((ip, port)), timeout) {
            Ok(_) => return DiscoveryTcpResult::Open(port_from_connect(ip, port, started.elapsed())),
            Err(err) if err.kind() == std::io::ErrorKind::ConnectionRefused => {
                let ms = started.elapsed().as_millis().min(u32::MAX as u128) as u32;
                first_refused = Some(first_refused.map_or(ms, |prev| prev.min(ms)));
            }
            Err(_) => {}
        }
    }
    match first_refused {
        Some(ms) => DiscoveryTcpResult::Refused(ms),
        None => DiscoveryTcpResult::Silent,
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct MulticastHost {
    pub name: String,
    pub hint: String,
    pub discovery_key: &'static str,
}

fn sanitize_multicast_text(raw: &str, max_len: usize) -> String {
    raw.chars()
        .map(|c| if matches!(c, '\r' | '\n' | '\t') { ' ' } else { c })
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(max_len)
        .collect()
}

pub(crate) fn parse_ssdp_response(text: &str) -> (String, String) {
    let mut server = String::new();
    let mut st = String::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let value = sanitize_multicast_text(value, 128);
        if value.is_empty() {
            continue;
        }
        if key.eq_ignore_ascii_case("server") && server.is_empty() {
            server = value;
        } else if key.eq_ignore_ascii_case("st") && st.is_empty() {
            st = value;
        }
    }
    let name = if !server.is_empty() {
        server
            .split_whitespace()
            .find(|tok| !tok.to_ascii_lowercase().starts_with("upnp/"))
            .unwrap_or(&server)
            .to_owned()
    } else if let Some(rest) = st.strip_prefix("urn:schemas-upnp-org:device:") {
        rest.split(':').next().unwrap_or_default().to_owned()
    } else {
        String::new()
    };
    (sanitize_multicast_text(&name, 64), server)
}

fn build_mdns_ptr_query(name: &str) -> Vec<u8> {
    let mut packet = vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for label in name.split('.').filter(|s| !s.is_empty()) {
        let bytes = label.as_bytes();
        if bytes.len() <= 63 {
            packet.push(bytes.len() as u8);
            packet.extend_from_slice(bytes);
        }
    }
    packet.push(0);
    packet.extend_from_slice(&[0x00, 0x0c, 0x80, 0x01]);
    packet
}

fn read_dns_name(packet: &[u8], start: usize) -> Option<(String, usize)> {
    let mut offset = start;
    let mut end_offset = None;
    let mut labels = Vec::new();
    let mut jumps = 0usize;
    loop {
        let len = *packet.get(offset)?;
        if len == 0 {
            let final_next = end_offset.unwrap_or(offset + 1);
            return Some((labels.join("."), final_next));
        }
        if len & 0xc0 == 0xc0 {
            let b2 = *packet.get(offset + 1)?;
            let ptr = (((len & 0x3f) as usize) << 8) | (b2 as usize);
            if ptr >= packet.len() || jumps >= 16 {
                return None;
            }
            if end_offset.is_none() {
                end_offset = Some(offset + 2);
            }
            offset = ptr;
            jumps += 1;
            continue;
        }
        if len > 63 {
            return None;
        }
        let next = offset.checked_add(1)?.checked_add(len as usize)?;
        let slice = packet.get(offset + 1..next)?;
        labels.push(String::from_utf8_lossy(slice).into_owned());
        offset = next;
        if labels.len() > 32 {
            return None;
        }
    }
}

fn clean_mdns_name(raw: &str) -> Option<String> {
    let trimmed = raw
        .trim()
        .trim_end_matches('.')
        .strip_suffix(".local")
        .or_else(|| raw.trim().trim_end_matches('.').strip_suffix(".LOCAL"))
        .unwrap_or_else(|| raw.trim().trim_end_matches('.'));
    let cleaned = sanitize_multicast_text(trimmed, 96);
    if cleaned.is_empty()
        || cleaned.starts_with('_')
        || cleaned.contains("._tcp")
        || cleaned.contains("._udp")
        || cleaned.parse::<IpAddr>().is_ok()
    {
        return None;
    }
    Some(cleaned)
}

pub(crate) fn parse_mdns_hostname(packet: &[u8]) -> Option<String> {
    if packet.len() < 12 || packet[2] & 0x80 == 0 {
        return None;
    }
    let qdcount = u16::from_be_bytes([packet[4], packet[5]]).min(32);
    let rrcount = u16::from_be_bytes([packet[6], packet[7]])
        .saturating_add(u16::from_be_bytes([packet[8], packet[9]]))
        .saturating_add(u16::from_be_bytes([packet[10], packet[11]]))
        .min(64);
    let mut offset = 12usize;
    for _ in 0..qdcount {
        let (_, next) = read_dns_name(packet, offset)?;
        offset = next.checked_add(4)?;
    }
    let mut srv_name = None;
    let mut a_name = None;
    let mut ptr_name = None;
    for _ in 0..rrcount {
        let (owner, next) = read_dns_name(packet, offset)?;
        let header = packet.get(next..next.checked_add(10)?)?;
        let rtype = u16::from_be_bytes([header[0], header[1]]);
        let rdlength = u16::from_be_bytes([header[8], header[9]]) as usize;
        let rdata_start = next + 10;
        let rdata_end = rdata_start.checked_add(rdlength)?;
        if rdata_end > packet.len() {
            break;
        }
        match rtype {
            33 if rdlength > 6 && srv_name.is_none() => {
                if let Some((target, _)) = read_dns_name(packet, rdata_start + 6) {
                    srv_name = clean_mdns_name(&target);
                }
            }
            1 if rdlength == 4 && a_name.is_none() => {
                a_name = clean_mdns_name(&owner);
            }
            12 if ptr_name.is_none() => {
                if let Some((target, _)) = read_dns_name(packet, rdata_start) {
                    if let Some(instance) = target.split("._").next() {
                        ptr_name = clean_mdns_name(instance);
                    }
                }
            }
            _ => {}
        }
        offset = rdata_end;
    }
    srv_name.or(a_name).or(ptr_name)
}

pub(crate) fn discover_multicast_hosts(
    local_ips: &[Ipv4Addr],
    stop: &AtomicBool,
) -> BTreeMap<Ipv4Addr, MulticastHost> {
    let mut bind_ips: Vec<Ipv4Addr> = local_ips
        .iter()
        .copied()
        .filter(|ip| !ip.is_unspecified() && !ip.is_loopback())
        .collect();
    bind_ips.sort();
    bind_ips.dedup();
    if bind_ips.is_empty() {
        bind_ips.push(Ipv4Addr::UNSPECIFIED);
    }
    let ssdp_ips = bind_ips.clone();
    let mdns_ips = bind_ips;
    std::thread::scope(|scope| {
        let ssdp_task = scope.spawn(move || {
            let mut found = BTreeMap::<Ipv4Addr, MulticastHost>::new();
            let request = b"M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 1\r\nST: ssdp:all\r\n\r\n";
            let mut sockets = Vec::new();
            for bind_ip in ssdp_ips {
                if let Ok(sock) = std::net::UdpSocket::bind((bind_ip, 0)) {
                    let _ = sock.set_read_timeout(Some(Duration::from_millis(50)));
                    let _ = sock.set_multicast_ttl_v4(2);
                    let _ = sock.send_to(request, (Ipv4Addr::new(239, 255, 255, 250), 1900));
                    sockets.push(sock);
                }
            }
            if sockets.is_empty() {
                return found;
            }
            let deadline = Instant::now() + Duration::from_millis(380);
            let mut buf = [0u8; 2048];
            while Instant::now() < deadline && !stop.load(Ordering::Relaxed) {
                let mut any = false;
                for sock in &sockets {
                    while let Ok((len, SocketAddr::V4(src))) = sock.recv_from(&mut buf) {
                        any = true;
                        let text = String::from_utf8_lossy(&buf[..len]);
                        let (name, hint) = parse_ssdp_response(&text);
                        let entry = found.entry(*src.ip()).or_insert_with(|| MulticastHost {
                            name: String::new(),
                            hint: String::new(),
                            discovery_key: "msg.69950a67bd327485",
                        });
                        if entry.name.is_empty() && !name.is_empty() {
                            entry.name = name;
                        }
                        if entry.hint.is_empty() && !hint.is_empty() {
                            entry.hint = hint;
                        }
                        if Instant::now() >= deadline || stop.load(Ordering::Relaxed) {
                            break;
                        }
                    }
                }
                if !any && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
            found
        });
        let mdns_task = scope.spawn(move || {
            let mut found = BTreeMap::<Ipv4Addr, MulticastHost>::new();
            let queries = [
                build_mdns_ptr_query("_services._dns-sd._udp.local"),
                build_mdns_ptr_query("_workstation._tcp.local"),
                build_mdns_ptr_query("_http._tcp.local"),
                build_mdns_ptr_query("_ssh._tcp.local"),
                build_mdns_ptr_query("_smb._tcp.local"),
            ];
            let mut sockets = Vec::new();
            for bind_ip in mdns_ips {
                if let Ok(sock) = std::net::UdpSocket::bind((bind_ip, 0)) {
                    let _ = sock.set_read_timeout(Some(Duration::from_millis(50)));
                    let _ = sock.set_multicast_ttl_v4(255);
                    for query in &queries {
                        let _ = sock.send_to(query, (Ipv4Addr::new(224, 0, 0, 251), 5353));
                    }
                    sockets.push(sock);
                }
            }
            if sockets.is_empty() {
                return found;
            }
            let deadline = Instant::now() + Duration::from_millis(380);
            let mut buf = [0u8; 2048];
            while Instant::now() < deadline && !stop.load(Ordering::Relaxed) {
                let mut any = false;
                for sock in &sockets {
                    while let Ok((len, SocketAddr::V4(src))) = sock.recv_from(&mut buf) {
                        any = true;
                        let name = parse_mdns_hostname(&buf[..len]).unwrap_or_default();
                        let entry = found.entry(*src.ip()).or_insert_with(|| MulticastHost {
                            name: String::new(),
                            hint: String::new(),
                            discovery_key: "msg.dcad4cc4fb749b28",
                        });
                        if entry.name.is_empty() && !name.is_empty() {
                            entry.name = name;
                        }
                        if Instant::now() >= deadline || stop.load(Ordering::Relaxed) {
                            break;
                        }
                    }
                }
                if !any && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
            found
        });
        let mut combined = ssdp_task.join().unwrap_or_default();
        for (ip, mdns) in mdns_task.join().unwrap_or_default() {
            combined
                .entry(ip)
                .and_modify(|existing| {
                    if !mdns.name.is_empty() {
                        existing.name = mdns.name.clone();
                        existing.discovery_key = mdns.discovery_key;
                    }
                })
                .or_insert(mdns);
        }
        combined
    })
}

pub(crate) fn netbios_name(ip: Ipv4Addr) -> Option<String> {
    let socket = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket
        .set_read_timeout(Some(Duration::from_millis(200)))
        .ok()?;
    socket.connect((ip, 137)).ok()?;
    let mut request = vec![0x51, 0x5a, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 32];
    for byte in [b'*'].into_iter().chain([0; 15]) {
        request.extend([b'A' + (byte >> 4), b'A' + (byte & 15)]);
    }
    request.extend([0, 0, 0x21, 0, 1]);
    socket.send(&request).ok()?;
    let mut data = [0; 4096];
    let count = socket.recv(&mut data).ok()?;
    let data = &data[..count];
    if data.len() < 12 || data[..2] != request[..2] || data[2] & 0x80 == 0 {
        return None;
    }
    fn skip(data: &[u8], offset: &mut usize) -> Option<()> {
        for _ in 0..128 {
            let length = *data.get(*offset)?;
            *offset += 1;
            if length == 0 {
                return Some(());
            }
            if length & 0xc0 == 0xc0 {
                data.get(*offset)?;
                *offset += 1;
                return Some(());
            }
            if length > 63 {
                return None;
            }
            *offset = offset.checked_add(length as usize)?;
            if *offset > data.len() {
                return None;
            }
        }
        None
    }
    let mut offset = 12;
    let questions = u16::from_be_bytes([data[4], data[5]]).min(32);
    for _ in 0..questions {
        skip(data, &mut offset)?;
        offset = offset.checked_add(4)?;
    }
    for _ in 0..u16::from_be_bytes([data[6], data[7]]).min(32) {
        skip(data, &mut offset)?;
        let header = data.get(offset..offset.checked_add(10)?)?;
        let kind = u16::from_be_bytes([header[0], header[1]]);
        let length = u16::from_be_bytes([header[8], header[9]]) as usize;
        offset += 10;
        let payload = data.get(offset..offset.checked_add(length)?)?;
        offset += length;
        if kind != 0x21 || payload.is_empty() {
            continue;
        }
        for name in payload[1..].chunks_exact(18).take(payload[0] as usize) {
            if name[15] == 0 && name[16] & 0x80 == 0 {
                let value = String::from_utf8_lossy(&name[..15])
                    .trim()
                    .chars()
                    .filter(|c| !c.is_control())
                    .collect::<String>();
                if !value.is_empty() {
                    return Some(value);
                }
            }
        }
    }
    None
}

fn sanitize_dns_name(raw: &str, ip: IpAddr) -> Option<String> {
    let cleaned: String = raw.chars().filter(|c| !c.is_control()).collect();
    let name = cleaned.trim().trim_end_matches('.');
    if !name.is_empty() && name != ip.to_string() {
        Some(name.to_owned())
    } else {
        None
    }
}

pub(crate) fn reverse_dns_timeout(ip: IpAddr, timeout: Duration) -> Option<String> {
    if let IpAddr::V4(v4) = ip {
        if let Some(name) = netbios_name(v4).filter(|name| name != &v4.to_string()) {
            return Some(name);
        }
    }
    static ACTIVE_PTR: AtomicUsize = AtomicUsize::new(0);
    if ACTIVE_PTR.fetch_add(1, Ordering::AcqRel) >= 16 {
        ACTIVE_PTR.fetch_sub(1, Ordering::AcqRel);
        return None;
    }
    let (tx, rx) = mpsc::channel();
    if std::thread::Builder::new()
        .name("network-ptr".into())
        .spawn(move || {
            let result = reverse_dns_ptr(ip);
            ACTIVE_PTR.fetch_sub(1, Ordering::AcqRel);
            let _ = tx.send(result);
        })
        .is_err()
    {
        ACTIVE_PTR.fetch_sub(1, Ordering::AcqRel);
        return None;
    }
    rx.recv_timeout(timeout).ok().flatten()
}

fn reverse_dns_ptr(ip: IpAddr) -> Option<String> {
    #[cfg(windows)]
    {
        use std::ffi::CStr;
        use std::sync::OnceLock;
        use windows_sys::Win32::Networking::WinSock::{
            getnameinfo, WSAStartup, AF_INET, AF_INET6, IN6_ADDR, IN6_ADDR_0, IN_ADDR, IN_ADDR_0,
            NI_NAMEREQD, SOCKADDR_IN, SOCKADDR_IN6, SOCKADDR_IN6_0, WSADATA,
        };
        static WINSOCK: OnceLock<bool> = OnceLock::new();
        let ready = *WINSOCK.get_or_init(|| {
            let mut data: WSADATA = unsafe { std::mem::zeroed() };
            unsafe { WSAStartup(0x0202, &mut data) == 0 }
        });
        if ready {
            let mut host = [0u8; 256];
            let rc = match ip {
                IpAddr::V4(v4) => {
                    let addr = SOCKADDR_IN {
                        sin_family: AF_INET as u16,
                        sin_port: 0,
                        sin_addr: IN_ADDR {
                            S_un: IN_ADDR_0 {
                                S_addr: u32::from_ne_bytes(v4.octets()),
                            },
                        },
                        sin_zero: [0; 8],
                    };
                    unsafe {
                        getnameinfo(
                            (&addr as *const SOCKADDR_IN).cast(),
                            std::mem::size_of::<SOCKADDR_IN>() as i32,
                            host.as_mut_ptr(),
                            host.len() as u32,
                            std::ptr::null_mut(),
                            0,
                            NI_NAMEREQD as i32,
                        )
                    }
                }
                IpAddr::V6(v6) => {
                    let addr = SOCKADDR_IN6 {
                        sin6_family: AF_INET6 as u16,
                        sin6_port: 0,
                        sin6_flowinfo: 0,
                        sin6_addr: IN6_ADDR {
                            u: IN6_ADDR_0 { Byte: v6.octets() },
                        },
                        Anonymous: SOCKADDR_IN6_0 { sin6_scope_id: 0 },
                    };
                    unsafe {
                        getnameinfo(
                            (&addr as *const SOCKADDR_IN6).cast(),
                            std::mem::size_of::<SOCKADDR_IN6>() as i32,
                            host.as_mut_ptr(),
                            host.len() as u32,
                            std::ptr::null_mut(),
                            0,
                            NI_NAMEREQD as i32,
                        )
                    }
                }
            };
            if rc == 0 {
                if let Some(name) = CStr::from_bytes_until_nul(&host)
                    .ok()
                    .and_then(|c| c.to_str().ok())
                    .and_then(|raw| sanitize_dns_name(raw, ip))
                {
                    return Some(name);
                }
            }
        }
        return None;
    }
    #[cfg(unix)]
    {
        use std::ffi::CStr;
        let mut host = [0 as libc::c_char; 256];
        let rc = match ip {
            IpAddr::V4(v4) => {
                let mut addr: libc::sockaddr_in = unsafe { std::mem::zeroed() };
                addr.sin_family = libc::AF_INET as libc::sa_family_t;
                addr.sin_addr = libc::in_addr {
                    s_addr: u32::from_ne_bytes(v4.octets()),
                };
                unsafe {
                    libc::getnameinfo(
                        (&addr as *const libc::sockaddr_in).cast(),
                        std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
                        host.as_mut_ptr(),
                        host.len() as libc::socklen_t,
                        std::ptr::null_mut(),
                        0,
                        libc::NI_NAMEREQD,
                    )
                }
            }
            IpAddr::V6(v6) => {
                let mut addr: libc::sockaddr_in6 = unsafe { std::mem::zeroed() };
                addr.sin6_family = libc::AF_INET6 as libc::sa_family_t;
                addr.sin6_addr = libc::in6_addr {
                    s6_addr: v6.octets(),
                };
                unsafe {
                    libc::getnameinfo(
                        (&addr as *const libc::sockaddr_in6).cast(),
                        std::mem::size_of::<libc::sockaddr_in6>() as libc::socklen_t,
                        host.as_mut_ptr(),
                        host.len() as libc::socklen_t,
                        std::ptr::null_mut(),
                        0,
                        libc::NI_NAMEREQD,
                    )
                }
            }
        };
        if rc == 0 {
            if let Some(name) = unsafe { CStr::from_ptr(host.as_ptr()) }
                .to_str()
                .ok()
                .and_then(|raw| sanitize_dns_name(raw, ip))
            {
                return Some(name);
            }
        }
        None
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = ip;
        None
    }
}

pub(crate) fn reverse_dns(ip: IpAddr) -> Option<String> {
    if let Some(name) = reverse_dns_ptr(ip) {
        return Some(name);
    }
    match ip {
        IpAddr::V4(v4) => netbios_name(v4).filter(|name| name != &v4.to_string()),
        IpAddr::V6(_) => None,
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Echo {
    pub ip: String,
    pub status: u32,
    pub rtt_ms: Option<u32>,
    pub ttl: u8,
}

pub(crate) fn status_text(code: u32) -> &'static str {
    match code {
        0 => crate::i18n::text("msg.a4e2bdddacf3e830"),
        11002 => crate::i18n::text("msg.2b892d370b903117"),
        11003 => crate::i18n::text("msg.66f95e3d17a20d25"),
        11004 => crate::i18n::text("msg.3546143c1f607012"),
        11005 => crate::i18n::text("msg.2c5caf355d67338e"),
        11009 => crate::i18n::text("msg.8e9b989f24bfe0ea"),
        11010 => crate::i18n::text("msg.e947adec989bdc74"),
        11013 => crate::i18n::text("msg.f98a5f88ee566aed"),
        11014 => crate::i18n::text("msg.c2ec01d09330a47f"),
        11015 => crate::i18n::text("msg.17c98d4a8cc302fc"),
        11018 => crate::i18n::text("msg.3f7144c6d6321164"),
        11050 => crate::i18n::text("msg.e8c86eaf46348054"),
        _ => crate::i18n::text("msg.a129a65034faabc0"),
    }
}
#[cfg(windows)]
#[repr(C, packed)]
struct Ipv6AddressEx {
    sin6_port: u16,
    sin6_flowinfo: u32,
    sin6_addr: [u8; 16],
    sin6_scope_id: u32,
}

#[cfg(windows)]
#[repr(C)]
struct Icmp6Reply {
    address: Ipv6AddressEx,
    status: u32,
    rtt: u32,
}

#[cfg(windows)]
pub(crate) fn echo(ip: IpAddr, ttl: u8, timeout: u32) -> Result<Echo> {
    match ip {
        IpAddr::V4(v4) => echo_v4(v4, ttl, timeout),
        IpAddr::V6(v6) => echo_v6(v6, ttl, timeout),
    }
}

#[cfg(windows)]
#[repr(C)]
#[derive(Clone, Copy)]
struct RequestOptions {
    ttl: u8,
    tos: u8,
    flags: u8,
    options_size: u8,
    options_data: *mut u8,
}

#[cfg(windows)]
#[repr(C)]
#[derive(Clone, Copy)]
struct ReplyOptions {
    ttl: u8,
    tos: u8,
    flags: u8,
    options_size: u8,
    #[cfg(target_pointer_width = "64")]
    options_data: u32,
    #[cfg(not(target_pointer_width = "64"))]
    options_data: *mut u8,
}

#[cfg(windows)]
#[repr(C)]
struct Reply {
    address: u32,
    status: u32,
    rtt: u32,
    size: u16,
    reserved: u16,
    #[cfg(target_pointer_width = "64")]
    data: u32,
    #[cfg(not(target_pointer_width = "64"))]
    data: *mut std::ffi::c_void,
    options: ReplyOptions,
}

#[cfg(windows)]
fn echo_v4(ip: Ipv4Addr, ttl: u8, timeout: u32) -> Result<Echo> {
    use std::ffi::c_void;
    #[link(name = "iphlpapi")]
    extern "system" {
        fn IcmpCreateFile() -> isize;
        fn IcmpCloseHandle(handle: isize) -> i32;
        fn IcmpSendEcho(
            handle: isize,
            destination: u32,
            request: *const c_void,
            size: u16,
            options: *const RequestOptions,
            reply: *mut c_void,
            reply_size: u32,
            timeout: u32,
        ) -> u32;
    }
    let handle = unsafe { IcmpCreateFile() };
    if handle == -1 {
        bail!(IcmpError(std::io::Error::last_os_error()));
    }
    struct Guard(isize);
    impl Drop for Guard {
        fn drop(&mut self) {
            unsafe {
                IcmpCloseHandle(self.0);
            }
        }
    }
    let guard = Guard(handle);
    let options = RequestOptions {
        ttl,
        tos: 0,
        flags: 0,
        options_size: 0,
        options_data: std::ptr::null_mut(),
    };
    let payload = [0x51u8; 32];
    let mut buffer = vec![0u64; 128];
    let count = unsafe {
        IcmpSendEcho(
            guard.0,
            u32::from_ne_bytes(ip.octets()),
            payload.as_ptr().cast(),
            payload.len() as u16,
            &options,
            buffer.as_mut_ptr().cast(),
            (buffer.len() * 8) as u32,
            timeout,
        )
    };
    if count == 0 {
        let error = std::io::Error::last_os_error();
        if let Some(status) = error
            .raw_os_error()
            .filter(|code| (11002..=11050).contains(code))
        {
            return Ok(Echo {
                ip: String::new(),
                status: status as u32,
                rtt_ms: None,
                ttl,
            });
        }
        bail!(IcmpError(error));
    }
    let reply = unsafe { &*buffer.as_ptr().cast::<Reply>() };
    Ok(Echo {
        ip: Ipv4Addr::from(reply.address.to_ne_bytes()).to_string(),
        status: reply.status,
        rtt_ms: matches!(reply.status, 0 | 11013).then_some(reply.rtt),
        ttl,
    })
}

#[cfg(windows)]
fn echo_v6(ip: Ipv6Addr, ttl: u8, timeout: u32) -> Result<Echo> {
    use std::ffi::c_void;
    use windows_sys::Win32::Networking::WinSock::{
        AF_INET6, IN6_ADDR, IN6_ADDR_0, SOCKADDR_IN6, SOCKADDR_IN6_0,
    };
    #[repr(C)]
    struct IpOptionInformation {
        ttl: u8,
        tos: u8,
        flags: u8,
        options_size: u8,
        options_data: *mut u8,
    }
    #[link(name = "iphlpapi")]
    extern "system" {
        fn Icmp6CreateFile() -> isize;
        fn IcmpCloseHandle(handle: isize) -> i32;
        fn Icmp6SendEcho2(
            handle: isize,
            event: *mut c_void,
            apc_routine: *mut c_void,
            apc_context: *mut c_void,
            source: *const SOCKADDR_IN6,
            destination: *const SOCKADDR_IN6,
            request: *const c_void,
            request_size: u16,
            options: *const IpOptionInformation,
            reply_buffer: *mut c_void,
            reply_size: u32,
            timeout: u32,
        ) -> u32;
    }
    let handle = unsafe { Icmp6CreateFile() };
    if handle == -1 {
        bail!(IcmpError(std::io::Error::last_os_error()));
    }
    struct Guard(isize);
    impl Drop for Guard {
        fn drop(&mut self) {
            unsafe {
                IcmpCloseHandle(self.0);
            }
        }
    }
    let guard = Guard(handle);
    let source = SOCKADDR_IN6 {
        sin6_family: AF_INET6 as u16,
        sin6_port: 0,
        sin6_flowinfo: 0,
        sin6_addr: IN6_ADDR {
            u: IN6_ADDR_0 {
                Byte: Ipv6Addr::UNSPECIFIED.octets(),
            },
        },
        Anonymous: SOCKADDR_IN6_0 { sin6_scope_id: 0 },
    };
    let destination = SOCKADDR_IN6 {
        sin6_family: AF_INET6 as u16,
        sin6_port: 0,
        sin6_flowinfo: 0,
        sin6_addr: IN6_ADDR {
            u: IN6_ADDR_0 { Byte: ip.octets() },
        },
        Anonymous: SOCKADDR_IN6_0 { sin6_scope_id: 0 },
    };
    let options = IpOptionInformation {
        ttl,
        tos: 0,
        flags: 0,
        options_size: 0,
        options_data: std::ptr::null_mut(),
    };
    let payload = [0x51u8; 32];
    let mut buffer = vec![0u64; 128];
    let count = unsafe {
        Icmp6SendEcho2(
            guard.0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &source,
            &destination,
            payload.as_ptr().cast(),
            payload.len() as u16,
            &options,
            buffer.as_mut_ptr().cast(),
            (buffer.len() * 8) as u32,
            timeout,
        )
    };
    if count == 0 {
        let error = std::io::Error::last_os_error();
        if let Some(status) = error
            .raw_os_error()
            .filter(|code| (11002..=11050).contains(code))
        {
            return Ok(Echo {
                ip: String::new(),
                status: status as u32,
                rtt_ms: None,
                ttl,
            });
        }
        bail!(IcmpError(error));
    }
    let reply = unsafe { &*buffer.as_ptr().cast::<Icmp6Reply>() };
    let responder = Ipv6Addr::from(reply.address.sin6_addr);
    Ok(Echo {
        ip: responder.to_string(),
        status: reply.status,
        rtt_ms: matches!(reply.status, 0 | 11013).then_some(reply.rtt),
        ttl,
    })
}

#[cfg(target_os = "linux")]
fn linux_ping_program() -> &'static str {
    if std::path::Path::new("/usr/bin/ping").exists() {
        "/usr/bin/ping"
    } else {
        "ping"
    }
}

#[cfg(target_os = "linux")]
fn wait_child_with_stop(
    child: &mut std::process::Child,
    deadline: Instant,
    stop: &AtomicBool,
) -> Result<Option<std::process::ExitStatus>> {
    loop {
        if stop.load(Ordering::Relaxed) || Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(None);
        }
        match child.try_wait()? {
            Some(status) => return Ok(Some(status)),
            None => std::thread::sleep(Duration::from_millis(15)),
        }
    }
}

pub(crate) fn echo_replied_with_stop(ip: IpAddr, stop: &AtomicBool) -> bool {
    if stop.load(Ordering::Relaxed) {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        let family = if ip.is_ipv6() { "-6" } else { "-4" };
        let Ok(mut child) = std::process::Command::new(linux_ping_program())
            .args([family, "-n", "-q", "-c", "1", "-W", "1", "-w", "2", "--"])
            .arg(ip.to_string())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        else {
            return false;
        };
        let deadline = Instant::now() + Duration::from_millis(2500);
        wait_child_with_stop(&mut child, deadline, stop)
            .ok()
            .flatten()
            .is_some_and(|status| status.success())
    }
    #[cfg(not(target_os = "linux"))]
    {
        echo_with_stop(ip, 64, 1000, stop).is_ok_and(|reply| reply.status == 0)
    }
}

pub(crate) fn echo_replied(ip: IpAddr) -> bool {
    let never = AtomicBool::new(false);
    echo_replied_with_stop(ip, &never)
}
#[allow(dead_code)]
fn parse_hop_ip_token(tok: &str) -> Option<IpAddr> {
    let stripped = tok.trim_matches(|c| c == '(' || c == ')');
    stripped.parse::<IpAddr>().ok().or_else(|| {
        stripped
            .strip_suffix(':')
            .map(|t| t.trim_matches(|c| c == '(' || c == ')'))
            .and_then(|t| t.parse::<IpAddr>().ok())
    })
}

#[allow(dead_code)]
fn linux_ping_timeout_echo(ttl: u8) -> Echo {
    Echo {
        ip: String::new(),
        status: 11010,
        rtt_ms: None,
        ttl,
    }
}

#[allow(dead_code)]
fn parse_linux_ping_output(_ip: IpAddr, stdout: &str) -> Option<Echo> {
    for line in stdout.lines() {
        let lower = line.to_ascii_lowercase();
        if lower.contains("time exceeded")
            || lower.contains("time to live exceeded")
            || lower.contains("hop limit")
        {
            if let Some(hop_ip) = line.split_whitespace().find_map(parse_hop_ip_token) {
                return Some(Echo {
                    ip: hop_ip.to_string(),
                    status: 11013,
                    rtt_ms: None,
                    ttl: 0,
                });
            }
        }
        if lower.contains("destination host unreachable") || lower.contains("host unreachable") {
            let hop = line
                .split_whitespace()
                .find_map(parse_hop_ip_token)
                .map(|a| a.to_string())
                .unwrap_or_default();
            return Some(Echo {
                ip: hop,
                status: 11003,
                rtt_ms: None,
                ttl: 0,
            });
        }
        if lower.contains("destination net unreachable") || lower.contains("network is unreachable")
        {
            let hop = line
                .split_whitespace()
                .find_map(parse_hop_ip_token)
                .map(|a| a.to_string())
                .unwrap_or_default();
            return Some(Echo {
                ip: hop,
                status: 11002,
                rtt_ms: None,
                ttl: 0,
            });
        }
        let Some(from_pos) = lower.find("bytes from ") else {
            continue;
        };
        if (!lower.contains("ttl=") && !lower.contains("hlim=")) || !lower.contains("time=") {
            continue;
        }
        let Some(responder) = lower[from_pos + "bytes from ".len()..]
            .split_whitespace()
            .take(3)
            .find_map(parse_hop_ip_token)
        else {
            continue;
        };
        let mut ttl = None;
        for key in ["ttl=", "hlim="] {
            if let Some(rest) = lower.split(key).nth(1) {
                if let Some(value) = rest.split_whitespace().next().and_then(|s| s.parse::<u8>().ok()) {
                    ttl = Some(value);
                }
            }
        }
        let mut rtt_ms = None;
        if let Some(rest) = lower.split("time=").nth(1) {
            if let Some(value) = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<f64>().ok())
            {
                rtt_ms = Some(value.round().max(0.0) as u32);
            }
        }
        if let (Some(ttl), Some(rtt_ms)) = (ttl, rtt_ms) {
            return Some(Echo {
                ip: responder.to_string(),
                status: 0,
                rtt_ms: Some(rtt_ms),
                ttl,
            });
        }
    }
    None
}

#[allow(dead_code)]
fn finalize_linux_ping_echo(mut echo: Echo, ttl: u8, elapsed_ms: u32) -> Echo {
    echo.ttl = ttl;
    if matches!(echo.status, 11013 | 11002 | 11003) && echo.rtt_ms.is_none() {
        echo.rtt_ms = Some(elapsed_ms);
    }
    echo
}

#[cfg(target_os = "linux")]
pub(crate) fn echo_with_stop(
    ip: IpAddr,
    ttl: u8,
    timeout: u32,
    stop: &AtomicBool,
) -> Result<Echo> {
    if stop.load(Ordering::Relaxed) {
        return Ok(linux_ping_timeout_echo(ttl));
    }
    let family = if ip.is_ipv6() { "-6" } else { "-4" };
    let wait_num = ((timeout.max(1000) + 999) / 1000).clamp(1, 30);
    let wait_secs = wait_num.to_string();
    let deadline_secs = (wait_num + 1).min(31).to_string();
    let ttl_arg = ttl.max(1).to_string();
    let started = std::time::Instant::now();
    let mut child = std::process::Command::new(linux_ping_program())
        .env("LC_ALL", "C")
        .args([
            family,
            "-n",
            "-c",
            "1",
            "-t",
            &ttl_arg,
            "-W",
            &wait_secs,
            "-w",
            &deadline_secs,
            "--",
        ])
        .arg(ip.to_string())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    let hard_deadline = started + Duration::from_millis(u64::from(wait_num) * 1000 + 1500);
    let Some(status) = wait_child_with_stop(&mut child, hard_deadline, stop)? else {
        return Ok(linux_ping_timeout_echo(ttl));
    };
    let elapsed_ms = started.elapsed().as_millis().min(u32::MAX as u128) as u32;
    let mut stdout_bytes = Vec::new();
    if let Some(mut out) = child.stdout.take() {
        let _ = out.take(64 * 1024).read_to_end(&mut stdout_bytes);
    }
    let mut stderr_bytes = Vec::new();
    if let Some(mut err) = child.stderr.take() {
        let _ = err.take(64 * 1024).read_to_end(&mut stderr_bytes);
    }
    let stdout = String::from_utf8_lossy(&stdout_bytes);
    let stderr = String::from_utf8_lossy(&stderr_bytes);
    if let Some(echo) =
        parse_linux_ping_output(ip, &stdout).or_else(|| parse_linux_ping_output(ip, &stderr))
    {
        return Ok(finalize_linux_ping_echo(echo, ttl, elapsed_ms));
    }
    if status.success()
        && (stdout.contains("1 received") || stdout.contains("1 packets received"))
    {
        return Ok(Echo {
            ip: ip.to_string(),
            status: 0,
            rtt_ms: Some(elapsed_ms),
            ttl,
        });
    }
    Ok(linux_ping_timeout_echo(ttl))
}

#[cfg(target_os = "linux")]
pub(crate) fn echo(ip: IpAddr, ttl: u8, timeout: u32) -> Result<Echo> {
    let never = AtomicBool::new(false);
    echo_with_stop(ip, ttl, timeout, &never)
}

#[cfg(windows)]
pub(crate) fn echo_with_stop(
    ip: IpAddr,
    ttl: u8,
    timeout: u32,
    stop: &AtomicBool,
) -> Result<Echo> {
    if stop.load(Ordering::Relaxed) {
        return Ok(Echo {
            ip: String::new(),
            status: 11010,
            rtt_ms: None,
            ttl,
        });
    }
    echo(ip, ttl, timeout)
}

#[cfg(not(any(windows, target_os = "linux")))]
pub(crate) fn echo_with_stop(
    ip: IpAddr,
    ttl: u8,
    timeout: u32,
    stop: &AtomicBool,
) -> Result<Echo> {
    if stop.load(Ordering::Relaxed) {
        return Ok(linux_ping_timeout_echo(ttl));
    }
    echo(ip, ttl, timeout)
}

#[cfg(not(any(windows, target_os = "linux")))]
pub(crate) fn echo(_ip: IpAddr, _ttl: u8, _timeout: u32) -> Result<Echo> {
    bail!(crate::network_diagnostics::NetworkError(
        "msg.5eeef06cc896e643"
    ))
}



fn decode_greeting(data: &[u8]) -> String {
    let decoded = if let Ok(text) = std::str::from_utf8(data) {
        text.trim_start_matches('\u{feff}').to_owned()
    } else if data.starts_with(&[0xff, 0xfe]) {
        encoding_rs::UTF_16LE.decode(&data[2..]).0.into_owned()
    } else if data.starts_with(&[0xfe, 0xff]) {
        encoding_rs::UTF_16BE.decode(&data[2..]).0.into_owned()
    } else {
        [
            encoding_rs::WINDOWS_1251,
            encoding_rs::IBM866,
            encoding_rs::KOI8_R,
            encoding_rs::WINDOWS_1252,
        ]
        .into_iter()
        .map(|e| e.decode(data).0.into_owned())
        .max_by_key(|s| {
            s.chars()
                .map(|c| {
                    if c == '\u{fffd}' || c.is_control() {
                        -20
                    } else if "оеаинтсрвлкмдпуяыьгзбчйхжшюцщэфёОЕАИНТСРВЛКМДПУ".contains(c)
                    {
                        3
                    } else if c.is_ascii() {
                        1
                    } else if ('\u{2500}'..='\u{259f}').contains(&c) {
                        -8
                    } else {
                        0
                    }
                })
                .sum::<i32>()
        })
        .unwrap_or_default()
    };
    decoded
        .chars()
        .map(|c| {
            if matches!(c, '\n' | '\r' | '\t') {
                ' '
            } else {
                c
            }
        })
        .filter(|c| !c.is_control())
        .take(512)
        .collect()
}



#[cfg(windows)]
#[repr(C)]
struct NeighborRow {
    address: [u32; 7],
    index: u32,
    luid: u64,
    mac: [u8; 32],
    length: u32,
    state: i32,
    flags: u8,
    padding: [u8; 3],
    last_reachable: u32,
}
#[allow(dead_code)]
fn normalize_unicast_mac(raw: &str) -> Option<String> {
    let parts: Vec<&str> = raw.trim().split([':', '-']).collect();
    if parts.len() != 6 {
        return None;
    }
    let mut bytes = [0u8; 6];
    for (idx, part) in parts.iter().enumerate() {
        if part.len() != 2 {
            return None;
        }
        bytes[idx] = u8::from_str_radix(part, 16).ok()?;
    }
    if bytes.iter().all(|b| *b == 0) || bytes[0] & 1 != 0 {
        return None;
    }
    Some(
        bytes
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join("-"),
    )
}

#[allow(dead_code)]
fn parse_linux_arp_entry(ip: Ipv4Addr, proc_net_arp: &str) -> Option<String> {
    let target = ip.to_string();
    for line in proc_net_arp.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 4 && cols[0] == target {
            if cols[2] == "0x0" {
                continue;
            }
            if let Some(mac) = normalize_unicast_mac(cols[3]) {
                return Some(mac);
            }
        }
    }
    None
}

#[allow(dead_code)]
fn parse_linux_neigh_entry(ip: Ipv4Addr, output: &str) -> Option<(String, bool)> {
    let target = ip.to_string();
    for line in output.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.first().copied() != Some(target.as_str()) {
            continue;
        }
        if tokens
            .iter()
            .any(|t| matches!(*t, "FAILED" | "INCOMPLETE" | "NOARP" | "NONE"))
        {
            continue;
        }
        if let Some(pos) = tokens.iter().position(|t| *t == "lladdr") {
            if let Some(raw_mac) = tokens.get(pos + 1) {
                if let Some(mac) = normalize_unicast_mac(raw_mac) {
                    let fresh = tokens
                        .iter()
                        .any(|t| matches!(*t, "REACHABLE" | "PERMANENT"));
                    return Some((mac, fresh));
                }
            }
        }
    }
    None
}

#[allow(dead_code)]
fn parse_linux_neigh_mac(ip: Ipv4Addr, output: &str) -> Option<String> {
    parse_linux_neigh_entry(ip, output).map(|(mac, _)| mac)
}

#[cfg(target_os = "linux")]
fn query_linux_neigh(ip: Ipv4Addr) -> Option<Option<(String, bool)>> {
    let output = std::process::Command::new("ip")
        .env("LC_ALL", "C")
        .args(["-4", "neigh", "show", &ip.to_string()])
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(parse_linux_neigh_entry(
        ip,
        &String::from_utf8_lossy(&output.stdout),
    ))
}

#[cfg(target_os = "linux")]
fn lookup_linux_proc_arp(ip: Ipv4Addr) -> Option<String> {
    std::fs::read_to_string("/proc/net/arp")
        .ok()
        .and_then(|text| parse_linux_arp_entry(ip, &text))
}

pub(crate) fn link_address(ip: Ipv4Addr) -> Option<String> {
    #[cfg(windows)]
    {
        #[link(name = "iphlpapi")]
        extern "system" {
            fn GetBestInterface(destination: u32, index: *mut u32) -> u32;
            fn ResolveIpNetEntry2(row: *mut NeighborRow, source: *const std::ffi::c_void) -> u32;
        }
        let mut row: NeighborRow = unsafe { std::mem::zeroed() };
        row.address[0] = 2;
        row.address[1] = u32::from_ne_bytes(ip.octets());
        if unsafe { GetBestInterface(row.address[1], &mut row.index) } != 0 {
            return None;
        }
        if unsafe { ResolveIpNetEntry2(&mut row, std::ptr::null()) } != 0
            || row.length != 6
            || row.state < 2
            || row.flags & 2 != 0
        {
            return None;
        }
        let bytes = &row.mac[..6];
        if bytes.iter().all(|b| *b == 0) || bytes[0] & 1 != 0 {
            return None;
        }
        return Some(
            bytes
                .iter()
                .map(|b| format!("{b:02X}"))
                .collect::<Vec<_>>()
                .join("-"),
        );
    }
    #[cfg(target_os = "linux")]
    {
        match query_linux_neigh(ip) {
            Some(Some((mac, true))) => return Some(mac),
            Some(Some((mac, false))) => {
                if echo(IpAddr::V4(ip), 64, 250)
                    .is_ok_and(|e| e.status == 0 && e.ip == ip.to_string())
                {
                    return Some(mac);
                }
                let canaries = pick_canary_ports(1, 1000);
                if matches!(
                    probe_popular_tcp(
                        IpAddr::V4(ip),
                        &DISCOVERY_TCP_PORTS,
                        Duration::from_millis(120)
                    ),
                    DiscoveryTcpResult::Open(_)
                ) && !is_tcp_catch_all(&canaries, Duration::from_millis(150), |port, timeout| {
                    probe(IpAddr::V4(ip), port, timeout, false).is_some()
                }) {
                    return Some(mac);
                }
                if let Some(Some((fresh_mac, true))) = query_linux_neigh(ip) {
                    return Some(fresh_mac);
                }
                return None;
            }
            Some(None) => {
                if let Ok(sock) = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) {
                    let _ = sock.set_nonblocking(true);
                    let _ = sock.send_to(&[0u8; 1], (ip, 9));
                }
                for delay_ms in [25u64, 60, 120] {
                    std::thread::sleep(Duration::from_millis(delay_ms));
                    if let Some(Some((mac, true))) = query_linux_neigh(ip) {
                        return Some(mac);
                    }
                }
                return None;
            }
            None => {
                if let Ok(sock) = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) {
                    let _ = sock.set_nonblocking(true);
                    let _ = sock.send_to(&[0u8; 1], (ip, 9));
                }
                for delay_ms in [25u64, 60, 120] {
                    std::thread::sleep(Duration::from_millis(delay_ms));
                    if let Some(mac) = lookup_linux_proc_arp(ip) {
                        return Some(mac);
                    }
                }
                return None;
            }
        }
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = ip;
        None
    }
}



