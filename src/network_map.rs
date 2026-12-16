use crate::{
    network_diagnostics::{Host, Snapshot},
    network_probe::Echo,
};
use anyhow::{ensure, Context, Result};
use std::{
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr, TcpListener},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::Duration,
};

fn localized_dictionary(language: crate::i18n::Language) -> (String, String) {
    const MAP_MESSAGES: &[&str] = &[
        "msg.b6f0062f738c0f93",
        "msg.98eb6ad462d2b96e",
        "msg.86add09b46454ed2",
        "msg.c204f557b9df5c11",
        "msg.0276529624052791",
        "msg.93fd1e0f9feb3098",
        "msg.d2367711ef9d7eb4",
        "msg.100ee941812ea2cc",
        "msg.de3eec674f5115d9",
        "msg.a51d7a486a9846a5",
        "msg.1bdd351d09b9a321",
        "msg.1f6a06fa65dde010",
        "msg.f859a812a1fdd863",
        "msg.c2866252b59a4d31",
        "msg.b41cfcbbc1a61528",
        "msg.af3441c64f220428",
        "msg.19f9b9f56e02c012",
        "msg.cccb00cea4481153",
        "msg.a7a4033657e89fc9",
        "msg.a8462b5f920646e2",
        "msg.87cb1172f2cd5834",
        "msg.2db4957c9423643a",
        "msg.3af945a694d91a30",
        "msg.339b5c69bb7f0b9f",
        "msg.da82e80563d75a61",
        "msg.1f6368e6ecc0aa62",
        "msg.1da7e9372e2f45a2",
        "msg.517c6d91fcdb0055",
        "msg.2635aebaee9f81cf",
        "msg.928d49a775f02595",
        "msg.38e0c13192b60a70",
        "msg.773a69332e58c610",
        "msg.33349ca745908b00",
        "msg.2f9f12b836018c19",
        "msg.accd672b7bb2b3f9",
        "msg.f1fdf285e928b551",
        "msg.e3c3ea3a8510c52f",
        "msg.62eaf3a314470060",
        "msg.180f58ab975323f9",
        "msg.215816bf42103f1f",
        "msg.3338e93b547a813e",
        "msg.5278f65bf45ffe64",
        "msg.ae8c99cb764611be",
        "msg.5920b24e456741f9",
        "msg.d3de4ffa8c98187f",
        "msg.4e2cb6746fae6e48",
        "msg.039b8ca86b6c1682",
        "msg.e88fdd0ee8bcfc3b",
        "msg.70c1a6f8e950e6e8",
        "msg.44160456d205712d",
        "msg.f7d5de19bdbbfee5",
        "msg.f2fde0e2e526d4a3",
        "msg.074415c7fee7ba22",
        "msg.7afa4a009b67e23d",
        "msg.3028fa0907c0ffb8",
        "msg.4f872de7f488c196",
        "msg.0b2c6867d9fe8eb5",
        "msg.a69b4f1277535a6b",
        "msg.a0fd8b165a1385f6",
    ];
    let entries: std::collections::BTreeMap<&str, &str> = MAP_MESSAGES
        .iter()
        .copied()
        .map(|key| (key, crate::i18n::text_in(language, key)))
        .collect();
    let json = serde_json::to_string(&entries)
        .unwrap_or_else(|_| "{}".into())
        .replace('&', "\\u0026")
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    (language.code().to_owned(), json)
}
fn localized_html() -> String {
    let selected = crate::i18n::language();
    let (language, json) = localized_dictionary(selected);
    let fields = [
        ("__MAP_TITLE__", "msg.b6f0062f738c0f93"),
        ("__MAP_SUBTITLE__", "msg.98eb6ad462d2b96e"),
        ("__MAP_GRAPH__", "msg.86add09b46454ed2"),
        ("__MAP_LIST__", "msg.93fd1e0f9feb3098"),
        ("__MAP_MOTION__", "msg.d2367711ef9d7eb4"),
        ("__MAP_RESET__", "msg.de3eec674f5115d9"),
        ("__MAP_STOP__", "msg.a51d7a486a9846a5"),
        ("__MAP_STATUS__", "msg.1bdd351d09b9a321"),
        ("__MAP_EMPTY__", "msg.1f6a06fa65dde010"),
        ("__MAP_SEARCH__", "msg.f859a812a1fdd863"),
        ("__MAP_INTERFACES__", "msg.c2866252b59a4d31"),
        ("__MAP_SERVICES__", "msg.b41cfcbbc1a61528"),
        ("__MAP_EXPORT__", "msg.cccb00cea4481153"),
        ("__MAP_CLOSE__", "msg.a7a4033657e89fc9"),
        ("__MAP_SCAN__", "msg.a8462b5f920646e2"),
        ("__MAP_PING__", "msg.87cb1172f2cd5834"),
        ("__MAP_TRACE__", "msg.2db4957c9423643a"),
        ("__MAP_NOTE_ONE__", "msg.3af945a694d91a30"),
        ("__MAP_NOTE_TWO__", "msg.339b5c69bb7f0b9f"),
    ];
    let mut replacements: Vec<(&str, String)> = fields
        .iter()
        .map(|(token, key)| {
            let text = crate::i18n::text_in(selected, key);
            let escaped = text
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('"', "&quot;")
                .replace('\'', "&#39;");
            (*token, escaped)
        })
        .collect();
    replacements.push(("__QZARTEC_MAP_LANGUAGE__", language));
    replacements.push(("__QZARTEC_MAP_DICTIONARY__", json));
    let mut rest = include_str!("network_map.html");
    let mut html = String::with_capacity(rest.len());
    while let Some((offset, token, value)) = replacements
        .iter()
        .filter_map(|(token, value)| rest.find(token).map(|offset| (offset, *token, value)))
        .min_by_key(|(offset, _, _)| *offset)
    {
        html.push_str(&rest[..offset]);
        html.push_str(value);
        rest = &rest[offset + token.len()..];
    }
    html.push_str(rest);
    html
}

pub(crate) fn table_rows(hosts: &[Host]) -> Vec<Vec<String>> {
    let mut rows = vec![[
        crate::i18n::text("msg.da82e80563d75a61"),
        "MAC",
        crate::i18n::text("msg.1da7e9372e2f45a2"),
        crate::i18n::text("msg.517c6d91fcdb0055"),
        crate::i18n::text("msg.2635aebaee9f81cf"),
        crate::i18n::text("msg.928d49a775f02595"),
        crate::i18n::text("msg.38e0c13192b60a70"),
        crate::i18n::text("msg.773a69332e58c610"),
        crate::i18n::text("msg.33349ca745908b00"),
        crate::i18n::text("msg.2f9f12b836018c19"),
    ]
    .map(str::to_owned)
    .to_vec()];
    let mut ordered: Vec<_> = hosts.iter().collect();
    ordered.sort_by_key(|h| match h.ip.parse::<IpAddr>() {
        Ok(IpAddr::V4(v4)) => (0u8, u128::from(u32::from(v4))),
        Ok(IpAddr::V6(v6)) => (1u8, u128::from(v6)),
        Err(_) => (2u8, u128::MAX),
    });
    rows.extend(ordered.into_iter().map(|h| {
        vec![
            h.ip.clone(),
            h.mac.clone(),
            h.name.clone(),
            h.interface.clone(),
            h.subnet.clone(),
            h.discovery.clone(),
            h.latency_ms.map(|v| v.to_string()).unwrap_or_default(),
            h.ports
                .iter()
                .map(|p| {
                    if p.service.is_empty() || p.service.eq_ignore_ascii_case("unknown") {
                        p.port.to_string()
                    } else {
                        format!("{} {}", p.port, p.service)
                    }
                })
                .collect::<Vec<_>>()
                .join(", "),
            h.system.clone(),
            h.addresses.join(", "),
        ]
    }));
    rows
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = (bytes[i + 1] as char).to_digit(16)?;
            let lo = (bytes[i + 2] as char).to_digit(16)?;
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

pub(crate) struct Server {
    address: String,
    token: String,
    cancel: Arc<AtomicBool>,
    points: Arc<Mutex<String>>,
    pub actions: mpsc::Receiver<(String, String)>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}
impl Server {
    pub(crate) fn url(&self, map: bool) -> String {
        format!(
            "http://{}/{}/?view={}",
            self.address,
            self.token,
            if map { "map" } else { "topology" }
        )
    }
    pub(crate) fn set_points(&self, value: &str) {
        if let Ok(mut points) = self.points.lock() {
            if *points != value {
                *points = value.into();
            }
        }
    }
    pub(crate) fn start(snapshot: Arc<Mutex<Snapshot>>) -> Result<Self> {
        if !crate::enterprise_policy::current().allow_online_maps {
            anyhow::bail!(crate::i18n::text("msg.596ebff47c93b467"));
        }
        use rand_core::RngCore;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?.to_string();
        let authority = address.clone();
        let mut bytes = [0u8; 24];
        rand_core::OsRng
            .try_fill_bytes(&mut bytes)
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.789475d4c1885b0b")))?;
        let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let secret = token.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let points = Arc::new(Mutex::new(String::new()));
        let geo = points.clone();
        let (send, actions) = mpsc::channel();
        thread::Builder::new().name("network-map-loopback".into()).spawn(move || {
            let (mut positions_snapshot, loaded) = crate::storage::JsonSnapshot::load::<std::collections::BTreeMap<String,[f32;3]>>("network-node-positions.json");
            let mut positions = match loaded {
                Ok(positions) => positions,
                Err(error) => { let _ = send.send(("storage-error".into(), format!("{error:#}"))); Default::default() },
            };
            while !stop.load(Ordering::Relaxed) {
                let (mut socket, peer) = match listener.accept() { Ok(v) => v, Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => { thread::sleep(Duration::from_millis(25)); continue; }, Err(_) => break };
                if !peer.ip().is_loopback() { continue; }
                if socket.set_nonblocking(false).is_err() { continue; }
                let _ = socket.set_read_timeout(Some(Duration::from_millis(300))); let _ = socket.set_write_timeout(Some(Duration::from_millis(500)));
                let mut request = Vec::new(); let mut chunk = [0u8; 1024];
                while request.len() < 8192 && !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    match socket.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => request.extend_from_slice(&chunk[..n]),
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
                let request = String::from_utf8_lossy(&request); let mut lines = request.lines();
                let first: Vec<_> = lines.next().unwrap_or("").split_whitespace().collect();
                let headers: Vec<_> = lines.filter_map(|line| line.split_once(':')).map(|(k,v)| (k.to_ascii_lowercase(),v.trim())).collect();
                let host_ok = headers.iter().any(|(k,v)| k == "host" && *v == authority);
                let origin_ok = headers.iter().filter(|(k,_)| k == "origin").all(|(_,v)| *v == format!("http://{authority}"));
                let path = first.get(1).copied().unwrap_or(""); let prefix = format!("/{secret}/");
                let (status, mime, body) = if first.first() != Some(&"GET") || !host_ok || !origin_ok || !path.starts_with(&prefix) {
                    ("403 Forbidden", "text/plain", "Forbidden".to_owned())
                } else {
                    let route = path.strip_prefix(&prefix).unwrap().split('?').next().unwrap_or("");
                    match route {
                        "" => ("200 OK", "text/html; charset=utf-8", localized_html()),
                        "language" => { let (language, dictionary) = localized_dictionary(crate::i18n::language());
                            ("200 OK", "application/json", format!("{{\"language\":\"{language}\",\"dictionary\":{dictionary}}}")) },
                        "data" => ("200 OK", "application/json", snapshot.lock().ok().and_then(|s| serde_json::to_string(&*s).ok()).unwrap_or_else(|| "{}".into())),
                        "positions" => ("200 OK","application/json",serde_json::to_string(&positions).unwrap_or_else(|_|"{}".into())),
                        "points" => ("200 OK", "application/json", geo.lock().ok().filter(|p| !p.is_empty()).map(|p| p.clone()).unwrap_or_else(|| "[]".into())),
                        "export-xlsx" => {let _=send.send(("export-xlsx".into(),String::new()));("200 OK","application/json","{\"queued\":true}".into())},
                        "stop-topology" | "stop-map" => { let _ = send.send((route.into(),String::new())); ("200 OK","application/json","{\"queued\":true}".into()) },
                        _ => {
                            let pieces: Vec<_> = route.split('/').collect();
                            if pieces.len() == 5 && pieces[0] == "position" {
                                if let Some(decoded_ip) = percent_decode(pieces[1]) {
                                    if snapshot
                                        .lock()
                                        .is_ok_and(|s| s.hosts.iter().any(|h| h.ip == decoded_ip))
                                    {
                                        let values: Vec<_> = pieces[2..]
                                            .iter()
                                            .filter_map(|v| {
                                                v.parse::<f32>()
                                                    .ok()
                                                    .filter(|n| n.is_finite() && n.abs() <= 10000.)
                                            })
                                            .collect();
                                        if values.len() == 3 && positions.len() < 65536 {
                                            let mut updated = positions.clone();
                                            updated.insert(
                                                decoded_ip,
                                                [values[0], values[1], values[2]],
                                            );
                                            match positions_snapshot
                                                .save("network-node-positions.json", &updated)
                                            {
                                                Ok(()) => positions = updated,
                                                Err(error) => {
                                                    let _ = send.send((
                                                        "storage-error".into(),
                                                        format!("{error:#}"),
                                                    ));
                                                }
                                            }
                                        }
                                        ("200 OK", "application/json", "{}".into())
                                    } else {
                                        ("404 Not Found", "text/plain", "Not found".into())
                                    }
                                } else {
                                    ("404 Not Found", "text/plain", "Not found".into())
                                }
                            } else if pieces.len() == 2
                                && matches!(pieces[0], "scan" | "ping" | "trace")
                            {
                                if let Some(ip) = percent_decode(pieces[1])
                                    .and_then(|s| s.parse::<IpAddr>().ok())
                                {
                                    let _ = send.send((pieces[0].into(), ip.to_string()));
                                    ("200 OK", "application/json", "{\"queued\":true}".into())
                                } else {
                                    ("404 Not Found", "text/plain", "Not found".into())
                                }
                            } else {
                                ("404 Not Found", "text/plain", "Not found".into())
                            }
                        }
                    }
                };
                let csp = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'; img-src https://tile.openstreetmap.org; base-uri 'none'; frame-ancestors 'none'; form-action 'none'";
                let header = format!("HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: strict-origin-when-cross-origin\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: {csp}\r\nConnection: close\r\n\r\n",body.len());
                let _ = socket.write_all(header.as_bytes()); let _ = socket.write_all(body.as_bytes());
            }
        })?;
        Ok(Self {
            address,
            token,
            cancel,
            points,
            actions,
        })
    }
}

fn public_hop(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !ip.is_private()
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !ip.is_unspecified()
                && !ip.is_multicast()
                && !ip.is_broadcast()
                && !ip.is_documentation()
                && a > 0
                && a < 224
                && !(a == 100 && (64..=127).contains(&b))
                && !(a == 198 && (18..=19).contains(&b))
                && !(a == 192 && b == 0 && c == 0)
        }
        IpAddr::V6(ip) => {
            if let Some(v4) = ip.to_ipv4_mapped() {
                return public_hop(IpAddr::V4(v4));
            }
            let seg = ip.segments();
            let is_ula = (seg[0] & 0xfe00) == 0xfc00;
            let is_link_local = (seg[0] & 0xffc0) == 0xfe80;
            let is_doc = seg[0] == 0x2001 && seg[1] == 0x0db8;
            !ip.is_loopback()
                && !ip.is_unspecified()
                && !ip.is_multicast()
                && !is_ula
                && !is_link_local
                && !is_doc
        }
    }
}

pub(crate) fn build_connection_http_client(
    builder: reqwest::ClientBuilder,
) -> Result<reqwest::Client> {
    let active = crate::network_proxy::connection_proxy_active()?;
    if !active {
        return Ok(builder.no_proxy().build()?);
    }
    let (route, password) = crate::network_proxy::connection_snapshot();
    if !route.enabled {
        return Ok(builder.no_proxy().build()?);
    }
    ensure!(
        route.user.is_empty() || !password.is_empty(),
        crate::i18n::text("msg.c02ee1f80acd485a")
    );
    let scheme = match (route.kind, route.remote_dns) {
        (crate::network_proxy::Kind::Http, _) => "http",
        (crate::network_proxy::Kind::Socks4, false) => "socks4",
        (crate::network_proxy::Kind::Socks4, true) => "socks4a",
        (crate::network_proxy::Kind::Socks5, false) => "socks5",
        (crate::network_proxy::Kind::Socks5, true) => "socks5h",
    };
    let host = if route.host.contains(':') && !route.host.starts_with('[') {
        format!("[{}]", route.host)
    } else {
        route.host.clone()
    };
    let url = format!("{scheme}://{host}:{}", route.port);
    let mut proxy = reqwest::Proxy::all(&url)?;
    if !route.user.is_empty() {
        proxy = proxy.basic_auth(&route.user, &password);
    }
    if !route.bypass.trim().is_empty() {
        proxy = proxy.no_proxy(reqwest::NoProxy::from_string(&route.bypass));
    }
    Ok(builder.no_proxy().proxy(proxy).build()?)
}

fn responding_address(hop: &Echo) -> Option<IpAddr> {
    if hop.ttl == 0 || hop.status == 11010 {
        return None;
    }
    hop.ip
        .parse::<IpAddr>()
        .ok()
        .filter(|ip| !ip.is_unspecified())
}

fn route_points(
    hops: &[&Echo],
    locations: &std::collections::BTreeMap<String, Option<serde_json::Value>>,
) -> Vec<serde_json::Value> {
    let mut points = Vec::with_capacity(hops.len());
    let mut ordered = hops.to_vec();
    ordered.sort_by_key(|h| h.ttl);
    for hop in ordered {
        let mut point = locations
            .get(&hop.ip)
            .and_then(|p| p.clone())
            .unwrap_or_else(|| serde_json::json!({}));
        point["ip"] = hop.ip.clone().into();
        point["ttl"] = hop.ttl.into();
        point["rtt"] = hop.rtt_ms.into();
        point["status"] = hop.status.into();
        points.push(point);
    }
    points
}



async fn online_location(
    client: &reqwest::Client,
    ip: &str,
    stop: &AtomicBool,
) -> Result<serde_json::Value> {
    if !crate::enterprise_policy::current().allow_online_maps {
        anyhow::bail!(crate::i18n::text("msg.596ebff47c93b467"));
    }
    let request = async {
        let url = format!("https://ipwho.is/{ip}");
        
        let mut response = client.get(url).send().await?.error_for_status()?;
        ensure!(
            response.content_length().unwrap_or(0) <= 32768,
            crate::i18n::text("msg.cdd57e6104b05d40")
        );
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            bytes.extend_from_slice(&chunk);
            ensure!(
                bytes.len() <= 32768,
                crate::i18n::text("msg.cdd57e6104b05d40")
            );
        }
        let value: serde_json::Value = serde_json::from_slice(&bytes)?;
        ensure!(
            value["success"] == true && value["ip"].as_str() == Some(ip),
            crate::i18n::text("msg.25384b182cf14dbf")
        );
        let lat = value["latitude"]
            .as_f64()
            .context(crate::i18n::text("msg.aa39d414bc5ceb07"))?;
        let lon = value["longitude"]
            .as_f64()
            .context(crate::i18n::text("msg.171e1cdd07233644"))?;
        ensure!(
            lat.is_finite() && lon.is_finite() && lat.abs() <= 90. && lon.abs() <= 180.,
            crate::i18n::text("msg.ae9e7cf5331f0f67")
        );
        Ok(
            serde_json::json!({"lat":lat,"lon":lon,"city":value["city"].as_str().unwrap_or(""),"country":value["country"].as_str().unwrap_or("")}),
        )
    };
    tokio::pin!(request);
    loop {
        ensure!(
            !stop.load(Ordering::Relaxed),
            crate::i18n::text("msg.7ac22c51deecfb37")
        );
        tokio::select! {result=&mut request=>return result,_=tokio::time::sleep(Duration::from_millis(50))=>{}}
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn locate_online(hops: &[Echo], stop: &AtomicBool) -> Result<(String, usize)> {
    let (points, failures, _) = locate_online_detailed(hops, stop)?;
    Ok((points, failures))
}

pub(crate) fn locate_online_detailed(
    hops: &[Echo],
    stop: &AtomicBool,
) -> Result<(String, usize, Option<String>)> {
    if !crate::enterprise_policy::current().allow_online_maps {
        anyhow::bail!(crate::i18n::text("msg.596ebff47c93b467"));
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let res = runtime.block_on(async {
        let client = build_connection_http_client(
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(5))
                .timeout(Duration::from_secs(8))
                .user_agent("Qzartec-Terminal/0.1.0 (Trace-on-Map)"),
        )?;
        let mut failures = 0usize;
        let mut first_error: Option<String> = None;
        let mut cache = std::collections::BTreeMap::<String, Option<serde_json::Value>>::new();
        ensure!(
            !stop.load(Ordering::Relaxed),
            crate::i18n::text("msg.7ac22c51deecfb37")
        );
        let mut responders = Vec::new();
        for hop in hops {
            ensure!(
                !stop.load(Ordering::Relaxed),
                crate::i18n::text("msg.7ac22c51deecfb37")
            );
            let Some(address) = responding_address(hop) else {
                continue;
            };
            responders.push(hop);
            if !public_hop(address) {
                continue;
            }
            if !cache.contains_key(&hop.ip) {
                let result = online_location(&client, &hop.ip, stop).await;
                match result {
                    Ok(value) => {
                        cache.insert(hop.ip.clone(), Some(value));
                    }
                    Err(err) => {
                        failures += 1;
                        if first_error.is_none() {
                            first_error = Some(err.to_string());
                        }
                        cache.insert(hop.ip.clone(), None);
                    }
                }
            }
        }
        ensure!(
            !stop.load(Ordering::Relaxed),
            crate::i18n::text("msg.7ac22c51deecfb37")
        );
        Ok((
            serde_json::to_string(&route_points(&responders, &cache))?,
            failures,
            first_error,
        ))
    });
    runtime.shutdown_background();
    res
}




