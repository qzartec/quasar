use anyhow::{ensure, Context, Result};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    net::{TcpStream, ToSocketAddrs},
    sync::{mpsc, OnceLock, RwLock},
    time::Duration,
};
use zeroize::Zeroizing;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    #[default]
    Http,
    Socks4,
    Socks5,
}
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Route {
    pub enabled: bool,
    pub kind: Kind,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub remote_dns: bool,
    pub bypass: String,
}
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub connection: Route,
    pub ai: Route,
}
#[derive(Clone, Default)]
struct Runtime {
    settings: Settings,
    passwords: [Zeroizing<String>; 2],
    empty_vault_keys: [Option<String>; 2],
    revision: u64,
    load_error: Option<String>,
}
static STATE: OnceLock<RwLock<Runtime>> = OnceLock::new();
fn state() -> &'static RwLock<Runtime> {
    STATE.get_or_init(|| {
        let (settings, load_error) = match crate::storage::load("proxy.json") {
            Ok(s) => (s, None),
            Err(e) => (
                Settings::default(),
                Some(crate::tr_format!("msg.5f4167eee7549ac8", e = e)),
            ),
        };
        RwLock::new(Runtime {
            settings,
            load_error,
            ..Default::default()
        })
    })
}
fn read_state() -> std::sync::RwLockReadGuard<'static, Runtime> {
    state()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
fn write_state() -> std::sync::RwLockWriteGuard<'static, Runtime> {
    state()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
pub fn ai_direct_route_available() -> Result<bool> {
    let runtime = read_state();
    ensure!(
        runtime.load_error.is_none(),
        ProxyText("msg.73cf178176201931")
    );
    Ok(!runtime.settings.ai.enabled)
}

pub fn ai_binding() -> String {
    use sha2::{Digest, Sha256};
    let s = read_state();
    let encoded = serde_json::to_vec(&s.settings).unwrap_or_default();
    format!("proxy:{}:{:x}", s.revision, Sha256::digest(encoded))
}
pub fn ai_route_label() -> String {
    let runtime = read_state();
    if runtime.load_error.is_some() {
        return crate::i18n::text("msg.376a1d9e9769f304").into();
    }
    let route = &runtime.settings.ai;
    if !route.enabled {
        return crate::i18n::text("msg.a84cac774fc63e03").into();
    }
    let kind = match route.kind {
        Kind::Http => "HTTP CONNECT",
        Kind::Socks4 => {
            if route.remote_dns {
                "SOCKS4a"
            } else {
                "SOCKS4"
            }
        }
        Kind::Socks5 => "SOCKS5",
    };
    if route.bypass.trim().is_empty() {
        crate::tr_format!(
            "msg.177d5aba02fb39fc",
            kind = kind,
            host = route.host,
            port = route.port
        )
    } else {
        crate::tr_format!(
            "msg.e4f2fd5933e11897",
            kind = kind,
            host = route.host,
            port = route.port
        )
    }
}
pub fn connection_enabled() -> bool {
    let s = read_state();
    s.load_error.is_some() || s.settings.connection.enabled
}
pub fn connection_uses_proxy(host: &str) -> bool {
    let s = read_state();
    s.load_error.is_some()
        || (s.settings.connection.enabled && !s.settings.connection.bypasses(host))
}
pub fn require_direct_transport(host: &str, protocol: &str) -> Result<()> {
    let s = read_state();
    ensure!(s.load_error.is_none(), ProxyText("msg.73cf178176201931"));
    ensure!(
        !s.settings.connection.enabled || s.settings.connection.bypasses(host),
        ProxyDirectError(protocol.to_owned())
    );
    Ok(())
}
pub fn credentials_ready() -> bool {
    let s = read_state();
    !s.settings.connection.enabled
        || s.settings.connection.user.is_empty()
        || !s.passwords[0].is_empty()
}
pub(crate) fn connection_vault_key() -> Option<String> {
    let s = read_state();
    let route = &s.settings.connection;
    (route.enabled && !route.user.is_empty()).then(|| vault_key(route, 0))
}
pub(crate) fn connection_vault_load_pending(vault: &crate::vault::Manager) -> bool {
    if credentials_ready() || !vault.is_unlocked() {
        return false;
    }
    let Some(key) = connection_vault_key() else {
        return false;
    };
    if !vault.has_key(&key) {
        return false;
    }
    read_state().empty_vault_keys[0].as_deref() != Some(key.as_str())
}
impl Route {
    fn validate(&self) -> Result<()> {
        if !self.enabled {
            return Ok(());
        }
        ensure!(
            !self.host.is_empty()
                && self.host.len() <= 253
                && !self
                    .host
                    .chars()
                    .any(|c| c.is_control() || c.is_whitespace() || "/@?#".contains(c)),
            ProxyText("msg.3d06c3f4370978b5")
        );
        ensure!(self.port > 0, ProxyText("msg.ae481a88a9d8d862"));
        ensure!(
            self.kind != Kind::Socks4 || self.user.is_empty(),
            ProxyText("msg.866666c14500cf31")
        );
        ensure!(
            self.user.len() <= 255 && !self.user.chars().any(char::is_control),
            ProxyText("msg.a3f64cdfef2e216f")
        );
        Ok(())
    }
    pub(crate) fn bypasses(&self, host: &str) -> bool {
        let host = host.trim().trim_matches(['[', ']']);
        let host_lower = host.to_ascii_lowercase();
        self.bypass
            .split([',', ';', '\n'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .any(|s| {
                let entry = s.trim_matches(['[', ']']);
                if entry == "*" {
                    return true;
                }
                if let Some(prefix) = entry.strip_suffix('*') {
                    if !prefix.is_empty()
                        && host_lower.starts_with(&prefix.to_ascii_lowercase())
                    {
                        return true;
                    }
                }
                host.eq_ignore_ascii_case(entry.trim_start_matches('.'))
                    || (entry.starts_with('.')
                        && host_lower.ends_with(&entry.to_ascii_lowercase()))
            })
    }
    fn url(&self) -> Result<url::Url> {
        self.validate()?;
        let scheme = match self.kind {
            Kind::Http => "http",
            Kind::Socks4 => {
                if self.remote_dns {
                    "socks4a"
                } else {
                    "socks4"
                }
            }
            Kind::Socks5 => {
                if self.remote_dns {
                    "socks5h"
                } else {
                    "socks5"
                }
            }
        };
        let mut u = url::Url::parse(&format!("{scheme}://localhost"))?;
        let trimmed_host = self.host.trim().trim_matches(['[', ']']);
        let url_host = if trimmed_host.contains(':') {
            format!("[{trimmed_host}]")
        } else {
            trimmed_host.to_owned()
        };
        u.set_host(Some(&url_host))
            .map_err(|_| anyhow::anyhow!(ProxyText("msg.e31b36a585be3873")))?;
        u.set_port(Some(self.port))
            .map_err(|_| anyhow::anyhow!(ProxyText("msg.024e67a8536439c4")))?;
        Ok(u)
    }
}
pub(crate) fn direct(host: &str, port: u16, timeout: Duration) -> Result<TcpStream> {
    direct_cancellable(host, port, timeout, None)
}

fn check_cancel(cancel: Option<&std::sync::atomic::AtomicBool>) -> Result<()> {
    if cancel.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire)) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::ConnectionAborted,
            ProxyText("msg.fdd2c17f0c709572"),
        )
        .into());
    }
    Ok(())
}

fn direct_cancellable(
    host: &str,
    port: u16,
    timeout: Duration,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<TcpStream> {
    check_cancel(cancel).context(ProxyText("msg.fc74ca6c8d04412b"))?;
    let deadline = std::time::Instant::now() + timeout;
    let addresses = (host, port).to_socket_addrs()?;
    check_cancel(cancel).context(ProxyText("msg.fc74ca6c8d04412b"))?;
    let remaining = deadline.saturating_duration_since(std::time::Instant::now());
    if remaining.is_zero() {
        return Err(std::io::Error::from(std::io::ErrorKind::TimedOut))
            .context(ProxyText("msg.fc74ca6c8d04412b"));
    }
    dial_addresses(addresses, remaining, || check_cancel(cancel))
        .context(ProxyText("msg.fc74ca6c8d04412b"))
}

pub(crate) fn dial_addresses(
    addresses: impl Iterator<Item = std::net::SocketAddr>,
    timeout: Duration,
    mut check_cancel: impl FnMut() -> Result<()>,
) -> Result<TcpStream> {
    let addresses: Vec<_> = addresses.take(8).collect();
    let deadline = std::time::Instant::now() + timeout;
    let mut last = None;
    for (index, address) in addresses.iter().enumerate() {
        check_cancel()?;
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        let share = remaining / (addresses.len() - index) as u32;
        if share.is_zero() {
            return Err(std::io::Error::from(std::io::ErrorKind::TimedOut).into());
        }
        match TcpStream::connect_timeout(address, share) {
            Ok(s) => return Ok(s),
            Err(e) => last = Some(e),
        }
    }
    Err(last
        .map(anyhow::Error::from)
        .unwrap_or_else(|| anyhow::anyhow!(ProxyText("msg.1f7fa5c9e07bb2f2"))))
}
struct DeadlineSocket<'a> {
    socket: TcpStream,
    deadline: std::time::Instant,
    cancel: Option<&'a std::sync::atomic::AtomicBool>,
}
impl DeadlineSocket<'_> {
    fn check_cancel(&self) -> std::io::Result<()> {
        if self
            .cancel
            .is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire))
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionAborted,
                ProxyText("msg.fdd2c17f0c709572"),
            ));
        }
        Ok(())
    }
    fn remaining(&self) -> std::io::Result<Duration> {
        self.check_cancel()?;
        self.deadline
            .checked_duration_since(std::time::Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    ProxyText("msg.23f0e90943d21b08"),
                )
            })
    }
}
impl Read for DeadlineSocket<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        loop {
            let remaining = self.remaining()?;
            let slice = if self.cancel.is_some() {
                remaining.min(Duration::from_millis(100))
            } else {
                remaining
            };
            self.socket.set_read_timeout(Some(slice))?;
            match self.socket.read(bytes) {
                Err(err)
                    if self.cancel.is_some()
                        && matches!(
                            err.kind(),
                            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                        )
                        && std::time::Instant::now() < self.deadline =>
                {
                    continue;
                }
                result => return result,
            }
        }
    }
}
impl Write for DeadlineSocket<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        loop {
            let remaining = self.remaining()?;
            let slice = if self.cancel.is_some() {
                remaining.min(Duration::from_millis(100))
            } else {
                remaining
            };
            self.socket.set_write_timeout(Some(slice))?;
            match self.socket.write(bytes) {
                Err(err)
                    if self.cancel.is_some()
                        && matches!(
                            err.kind(),
                            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                        )
                        && std::time::Instant::now() < self.deadline =>
                {
                    continue;
                }
                result => return result,
            }
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.socket.flush()
    }
}
pub fn connect(host: &str, port: u16, timeout: Duration) -> Result<TcpStream> {
    let (_, result) = connect_with_route(host, port, timeout);
    result
}

pub(crate) fn connect_with_route(
    host: &str,
    port: u16,
    timeout: Duration,
) -> (bool, Result<TcpStream>) {
    let snapshot = read_state().clone();
    connect_snapshot_cancellable(&snapshot, host, port, timeout, None)
}

pub(crate) fn connect_with_route_cancellable(
    host: &str,
    port: u16,
    timeout: Duration,
    cancel: &std::sync::atomic::AtomicBool,
) -> (bool, Result<TcpStream>) {
    let snapshot = read_state().clone();
    connect_snapshot_cancellable(&snapshot, host, port, timeout, Some(cancel))
}

pub(crate) fn connect_snapshot_route(
    host: &str,
    port: u16,
    timeout: Duration,
) -> (bool, Option<(Route, Zeroizing<String>)>, Result<TcpStream>) {
    let snapshot = read_state().clone();
    let (using_proxy, result) = connect_snapshot_cancellable(&snapshot, host, port, timeout, None);
    let route = if using_proxy && snapshot.load_error.is_none() {
        Some((snapshot.settings.connection, snapshot.passwords[0].clone()))
    } else {
        None
    };
    (using_proxy, route, result)
}

fn connect_snapshot(
    snapshot: &Runtime,
    host: &str,
    port: u16,
    timeout: Duration,
) -> (bool, Result<TcpStream>) {
    connect_snapshot_cancellable(snapshot, host, port, timeout, None)
}

fn connect_snapshot_cancellable(
    snapshot: &Runtime,
    host: &str,
    port: u16,
    timeout: Duration,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> (bool, Result<TcpStream>) {
    let route = &snapshot.settings.connection;
    let unbracketed_host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    let using_proxy = route.enabled && !route.bypasses(unbracketed_host);
    if snapshot.load_error.is_some() {
        return (using_proxy, Err(ProxyText("msg.4fa07c67460397ef").into()));
    }
    (
        using_proxy,
        connect_route_cancellable(route, &snapshot.passwords[0], host, port, timeout, cancel),
    )
}
pub(crate) fn connect_explicit_route(
    route: &Route,
    password: &str,
    host: &str,
    port: u16,
    timeout: Duration,
) -> Result<TcpStream> {
    connect_route_cancellable(route, password, host, port, timeout, None)
}

pub(crate) fn connect_route(
    route: &Route,
    password: &str,
    host: &str,
    port: u16,
    timeout: Duration,
) -> Result<TcpStream> {
    connect_route_cancellable(route, password, host, port, timeout, None)
}

fn connect_route_cancellable(
    route: &Route,
    password: &str,
    host: &str,
    port: u16,
    timeout: Duration,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<TcpStream> {
    let host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    if !route.enabled || route.bypasses(host) {
        return direct_cancellable(host, port, timeout, cancel);
    }
    check_cancel(cancel)?;
    route.validate()?;
    ensure!(
        route.user.is_empty() || !password.is_empty(),
        ProxyText("msg.650e5c4f0eadae75")
    );
    let proxy_host = route.host.trim().trim_matches(['[', ']']);
    let socket = direct_cancellable(proxy_host, route.port, timeout, cancel)
        .context(ProxyText("msg.e89e69d511a405bd"))?;
    let mut socket = DeadlineSocket {
        socket,
        deadline: std::time::Instant::now() + timeout,
        cancel,
    };
    match route.kind {
        Kind::Http => {
            use base64::Engine;
            let authority = if host.contains(':') {
                format!("[{host}]:{port}")
            } else {
                format!("{host}:{port}")
            };
            ensure!(
                !authority
                    .chars()
                    .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '/' | '?' | '#')),
                ProxyText("msg.3f7144c6d6321164")
            );
            let mut request = Zeroizing::new(format!(
                "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n"
            ));
            if !route.user.is_empty() {
                let raw = Zeroizing::new(format!("{}:{password}", route.user));
                let encoded = Zeroizing::new(
                    base64::engine::general_purpose::STANDARD.encode(raw.as_bytes()),
                );
                request.push_str("Proxy-Authorization: Basic ");
                request.push_str(&encoded);
                request.push_str("\r\n");
            }
            request.push_str("\r\n");
            socket.write_all(request.as_bytes())?;
            let status = {
                let mut final_status = 0u16;
                for _ in 0..5 {
                    let mut response = Vec::new();
                    while !response.ends_with(b"\r\n\r\n") {
                        ensure!(response.len() < 16384, ProxyText("msg.025e2d7aa49b36ec"));
                        let mut b = [0];
                        socket.read_exact(&mut b)?;
                        response.push(b[0]);
                    }
                    let mut headers = [httparse::EMPTY_HEADER; 64];
                    let mut parsed = httparse::Response::new(&mut headers);
                    let parsed_status = parsed
                        .parse(&response)
                        .context(ProxyText("msg.9444dcbebc66c73e"))?;
                    ensure!(
                        parsed_status.is_complete(),
                        ProxyText("msg.9444dcbebc66c73e")
                    );
                    let code = parsed.code.unwrap_or(0);
                    if (100..200).contains(&code) {
                        continue;
                    }
                    final_status = code;
                    break;
                }
                final_status
            };
            ensure!((200..300).contains(&status), ProxyResponse::Http(status));
        }
        Kind::Socks4 => {
            ensure!(route.user.is_empty(), ProxyText("msg.73897f6fec12dcb1"));
            ensure!(
                !host.is_empty()
                    && host.len() <= 253
                    && !host
                        .chars()
                        .any(|c| c.is_control() || c.is_whitespace() || "/@?#".contains(c)),
                ProxyText("msg.a64717deecaf0021")
            );
            socket.check_cancel()?;
            let (address, domain) = match host.parse::<std::net::IpAddr>() {
                Ok(std::net::IpAddr::V4(address)) => (address, None),
                Ok(std::net::IpAddr::V6(_)) => {
                    anyhow::bail!(ProxyText("msg.68158c347d0069f1"))
                }
                Err(_) if route.remote_dns => (std::net::Ipv4Addr::new(0, 0, 0, 1), Some(host)),
                Err(_) => {
                    let address = (host, port)
                        .to_socket_addrs()?
                        .find_map(|addr| match addr.ip() {
                            std::net::IpAddr::V4(v4) => Some(v4),
                            std::net::IpAddr::V6(_) => None,
                        })
                        .context(ProxyText("msg.2835779e23a2229d"))?;
                    (address, None)
                }
            };
            ensure!(
                domain.is_some()
                    || !address.octets().starts_with(&[0, 0, 0])
                    || address.is_unspecified(),
                ProxyText("msg.d6377beeae3a068a")
            );
            let mut request = vec![4, 1];
            request.extend_from_slice(&port.to_be_bytes());
            request.extend_from_slice(&address.octets());
            request.push(0);
            if let Some(domain) = domain {
                request.extend_from_slice(domain.as_bytes());
                request.push(0);
            }
            socket.write_all(&request)?;
            let mut response = [0; 8];
            socket.read_exact(&mut response)?;
            ensure!(response[0] == 0, ProxyText("msg.ab938b27fbf50d1f"));
            ensure!(response[1] == 90, ProxyResponse::Socks4(response[1]));
        }
        Kind::Socks5 => {
            let auth = !route.user.is_empty();
            socket.write_all(if auth { &[5, 1, 2] } else { &[5, 1, 0] })?;
            let mut reply = [0; 2];
            socket.read_exact(&mut reply)?;
            ensure!(
                reply == [5, if auth { 2 } else { 0 }],
                ProxyText("msg.b50ece1f5a8dc339")
            );
            if auth {
                ensure!(password.len() <= 255, ProxyText("msg.9f8ef764cf7c9bbf"));
                let mut msg = Zeroizing::new(vec![1, route.user.len() as u8]);
                msg.extend_from_slice(route.user.as_bytes());
                msg.push(password.len() as u8);
                msg.extend_from_slice(password.as_bytes());
                socket.write_all(&msg)?;
                socket.read_exact(&mut reply)?;
                ensure!(reply == [1, 0], ProxyText("msg.bbd20ef7f8775abc"));
            }
            let mut req = vec![5, 1, 0];
            let ip = host.parse::<std::net::IpAddr>().ok().or_else(|| {
                if route.remote_dns {
                    None
                } else {
                    (host, port).to_socket_addrs().ok()?.next().map(|a| a.ip())
                }
            });
            match ip {
                Some(std::net::IpAddr::V4(ip)) => {
                    req.push(1);
                    req.extend_from_slice(&ip.octets());
                }
                Some(std::net::IpAddr::V6(ip)) => {
                    req.push(4);
                    req.extend_from_slice(&ip.octets());
                }
                None => {
                    ensure!(
                        route.remote_dns && host.len() <= 255,
                        ProxyText("msg.e72232acc3435599")
                    );
                    req.extend_from_slice(&[3, host.len() as u8]);
                    req.extend_from_slice(host.as_bytes());
                }
            }
            req.extend_from_slice(&port.to_be_bytes());
            socket.write_all(&req)?;
            let mut head = [0; 4];
            socket.read_exact(&mut head)?;
            ensure!(
                head[0] == 5 && head[1] == 0 && head[2] == 0,
                ProxyResponse::Socks(head[1])
            );
            let n = match head[3] {
                1 => 4,
                4 => 16,
                3 => {
                    let mut n = [0];
                    socket.read_exact(&mut n)?;
                    usize::from(n[0])
                }
                _ => anyhow::bail!(ProxyText("msg.06dbc8639a37b6e2")),
            };
            socket.read_exact(&mut vec![0; n + 2])?;
        }
    }
    socket.socket.set_read_timeout(None)?;
    socket.socket.set_write_timeout(None)?;
    Ok(socket.socket)
}
pub fn ai_client(builder: reqwest::ClientBuilder) -> Result<reqwest::ClientBuilder> {
    let s = read_state();
    ensure!(s.load_error.is_none(), ProxyText("msg.73cf178176201931"));
    let r = &s.settings.ai;
    if !r.enabled {
        return Ok(builder.no_proxy());
    }
    r.validate()?;
    ensure!(
        r.user.is_empty() || !s.passwords[1].is_empty(),
        ProxyText("msg.599c7eabefa974b3")
    );
    let mut p = reqwest::Proxy::all(r.url()?.as_str())?;
    if !r.user.is_empty() {
        p = p.basic_auth(&r.user, &s.passwords[1]);
    }
    if !r.bypass.trim().is_empty() {
        p = p.no_proxy(reqwest::NoProxy::from_string(&r.bypass));
    }
    Ok(builder.no_proxy().proxy(p))
}
pub fn configure_command(
    command: &mut std::process::Command,
    ai: bool,
) -> Result<Option<HttpBridge>> {
    let s = read_state();
    ensure!(s.load_error.is_none(), ProxyText("msg.73cf178176201931"));
    for key in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "NO_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
        "no_proxy",
    ] {
        command.env_remove(key);
    }
    let i = usize::from(ai);
    let r = if ai {
        &s.settings.ai
    } else {
        &s.settings.connection
    };
    let mut bridge = None;
    if r.enabled {
        ensure!(
            r.user.is_empty() || !s.passwords[i].is_empty(),
            ProxyText("msg.49a6bf6952ced3dc")
        );
        let mut u = r.url()?;
        if !r.user.is_empty() {
            let proxy = HttpBridge::start_route(r.clone(), s.passwords[i].clone())?;
            u = url::Url::parse(&proxy.url())?;
            bridge = Some(proxy);
        }
        for key in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
        ] {
            command.env(key, u.as_str());
        }
        command
            .env("NO_PROXY", &r.bypass)
            .env("no_proxy", &r.bypass);
    }
    Ok(bridge)
}
#[derive(Debug)]
struct ProxyText(&'static str);
impl std::fmt::Display for ProxyText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(crate::i18n::text(self.0))
    }
}
impl std::error::Error for ProxyText {}
#[derive(Debug)]
struct ProxyDirectError(String);
impl std::fmt::Display for ProxyDirectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let protocol = &self.0;
        f.write_str(&crate::tr_format!(
            "msg.57caf9a3491ac621",
            protocol = protocol
        ))
    }
}
impl std::error::Error for ProxyDirectError {}
#[derive(Debug)]
enum ProxyResponse {
    Http(u16),
    Socks4(u8),
    Socks(u8),
}
impl std::fmt::Display for ProxyResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            Self::Http(status) => crate::tr_format!("msg.8d36e283635cee7d", status = status),
            Self::Socks4(code) => crate::tr_format!("msg.343906a54db35445", code),
            Self::Socks(code) => crate::tr_format!("msg.100c7378592b6c8f", code),
        };
        f.write_str(&text)
    }
}
impl std::error::Error for ProxyResponse {}

#[derive(Default)]
enum ProxyResult {
    #[default]
    Empty,
    Phrase(&'static str),
    Failure(anyhow::Error),
    External(String),
}
impl ProxyResult {
    fn display(&self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Phrase(key) => crate::i18n::text(key).to_owned(),
            Self::Failure(error) => format!("{error:#}"),
            Self::External(value) => value.clone(),
        }
    }
}

#[derive(Default)]
pub struct Manager {
    pub open: bool,
    draft: Settings,
    passwords: [Zeroizing<String>; 2],
    loaded: bool,
    result: [ProxyResult; 2],
    pending: [Option<mpsc::Receiver<ProxyResult>>; 2],
    startup: bool,
    load_queue: std::collections::VecDeque<String>,
    requested_load: [Option<(u64, u64)>; 2],
    last_vault_revision: u64,
    unlock_requested: bool,
    vault_was_unlocked: bool,
    save_queue: std::collections::VecDeque<(String, String, crate::vault::Credentials, u64)>,
}
impl Manager {
    pub(crate) fn flush_save_queue(&mut self, vault: &mut crate::vault::Manager) {
        if !vault.is_unlocked() {
            return;
        }
        while let Some((key, label, credentials, _)) = self.save_queue.pop_front() {
            if !credentials.is_empty() {
                let _ = vault.store(key, label, credentials);
            }
        }
    }

    pub fn ui(&mut self, ctx: &egui::Context, vault: &mut crate::vault::Manager) {
        if self.vault_was_unlocked && !vault.is_unlocked() {
            self.vault_locked();
        }
        self.vault_was_unlocked = vault.is_unlocked();
        let vault_rev = vault.vault_revision();
        if vault_rev != self.last_vault_revision {
            self.last_vault_revision = vault_rev;
            self.requested_load = Default::default();
            let mut s = write_state();
            s.empty_vault_keys = Default::default();
        }
        if vault.is_unlocked() {
            let s = read_state();
            let revision = s.revision;
            for (i, r) in [&s.settings.connection, &s.settings.ai]
                .into_iter()
                .enumerate()
            {
                if r.enabled && !r.user.is_empty() && s.passwords[i].is_empty() {
                    let key = vault_key(r, i);
                    let stamp = (revision, vault_rev);
                    if vault.has_key(&key)
                        && self.requested_load[i] != Some(stamp)
                        && !self.load_queue.contains(&key)
                        && !self.save_queue.iter().any(|(k, _, _, _)| k == &key)
                    {
                        self.load_queue.push_back(key);
                        self.requested_load[i] = Some(stamp);
                    }
                }
            }
        }
        self.startup_unlock(vault);
        let current_epoch = vault.cancellation_epoch();
        while self.save_queue.front().is_some_and(|(_, _, creds, epoch)| {
            creds.is_empty() || (current_epoch != *epoch && current_epoch != 0)
        }) {
            if let Some((key, _, creds, epoch)) = self.save_queue.pop_front() {
                if !creds.is_empty() && current_epoch != epoch && current_epoch != 0 {
                    for i in 0..2 {
                        let draft = if i == 0 {
                            &self.draft.connection
                        } else {
                            &self.draft.ai
                        };
                        if key == vault_key(draft, i) {
                            self.result[i] = ProxyResult::Phrase("msg.a5b4b9686b8c7202");
                        }
                    }
                }
            }
        }
        if let Some((key, label, credentials, _)) = self.save_queue.front() {
            if vault.available() {
                if vault.store(key.clone(), label.clone(), credentials.clone()) {
                    if let Some((key, _, credentials, _)) = self.save_queue.pop_front() {
                        let mut runtime = write_state();
                        for i in 0..2 {
                            let route = if i == 0 {
                                &runtime.settings.connection
                            } else {
                                &runtime.settings.ai
                            };
                            if key == vault_key(route, i) {
                                runtime.passwords[i] = Zeroizing::new(credentials.password.clone());
                                runtime.revision = runtime.revision.wrapping_add(1);
                            }
                            let draft = if i == 0 {
                                &self.draft.connection
                            } else {
                                &self.draft.ai
                            };
                            if key == vault_key(draft, i) {
                                self.passwords[i] = Zeroizing::new(credentials.password.clone());
                                self.result[i] = ProxyResult::Phrase("msg.7d4a75a46561c1f4");
                            }
                        }
                    }
                } else if let Some((key, _, _, _)) = self.save_queue.pop_front() {
                    for i in 0..2 {
                        let draft = if i == 0 {
                            &self.draft.connection
                        } else {
                            &self.draft.ai
                        };
                        if key == vault_key(draft, i) {
                            self.result[i] = ProxyResult::Phrase("msg.a5b4b9686b8c7202");
                        }
                    }
                }
            } else if !vault.is_unlocked() {
                vault.visible = true;
            }
        }
        if !self.open {
            return;
        }
        if !self.loaded {
            let s = read_state();
            self.draft = s.settings.clone();
            self.passwords = s.passwords.clone();
            if let Some(error) = &s.load_error {
                self.result[0] = ProxyResult::External(error.clone());
            }
            self.loaded = true;
        }
        for i in 0..2 {
            if let Some(rx) = &self.pending[i] {
                if let Ok(result) = rx.try_recv() {
                    self.result[i] = result;
                    self.pending[i] = None;
                }
            }
        }
        let mut open = self.open;
        let mut close = false;
        crate::ui_dialogs::Window::new("msg.a68ee4167406a050")
            .open(&mut open)
            .default_size([960.0, 540.0])
            .body_scroll(false)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let column_count = if ui.available_width() >= 780.0 { 2 } else { 1 };
                    crate::ui_widgets::resizable_columns(
                        ui,
                        "network-proxy",
                        column_count,
                        |columns| {
                            for i in 0..2 {
                                let ui = &mut columns[i % column_count];
                                ui.heading(if i == 0 {
                                    crate::i18n::text("msg.9b57441f9a0b24c0")
                                } else {
                                    crate::i18n::text("msg.e90e13b7d70803a7")
                                });
                                let r = if i == 0 {
                                    &mut self.draft.connection
                                } else {
                                    &mut self.draft.ai
                                };
                                ui.checkbox(
                                    &mut r.enabled,
                                    crate::i18n::text("msg.6d44e73dcf3947e4"),
                                );
                                ui.add_enabled_ui(r.enabled, |ui| {
                                    egui::ComboBox::from_id_salt(("proxy-kind", i))
                                        .width(ui.available_width())
                                        .selected_text(match r.kind {
                                            Kind::Http => "HTTP CONNECT",
                                            Kind::Socks4 => "SOCKS4",
                                            Kind::Socks5 => "SOCKS5",
                                        })
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(
                                                &mut r.kind,
                                                Kind::Http,
                                                "HTTP CONNECT",
                                            );
                                            ui.selectable_value(
                                                &mut r.kind,
                                                Kind::Socks4,
                                                "SOCKS4",
                                            );
                                            ui.selectable_value(
                                                &mut r.kind,
                                                Kind::Socks5,
                                                "SOCKS5",
                                            );
                                        });
                                    ui.horizontal(|ui| {
                                        crate::ui_widgets::field_label(
                                            ui,
                                            crate::i18n::text("msg.da82e80563d75a61"),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.add(
                                                    egui::DragValue::new(&mut r.port)
                                                        .range(1..=65535),
                                                );
                                                crate::ui_widgets::field_label(
                                                    ui,
                                                    crate::i18n::text("msg.90947197f86bfdea"),
                                                );
                                                ui.add(
                                                    egui::TextEdit::singleline(&mut r.host)
                                                        .desired_width(ui.available_width()),
                                                );
                                            },
                                        );
                                    });
                                    ui.horizontal(|ui| {
                                        let spacing = ui.spacing().item_spacing.x;
                                        let half = ((ui.available_width() - spacing) * 0.5)
                                            .max(crate::ui_widgets::CONTROL);
                                        ui.allocate_ui_with_layout(
                                            egui::vec2(half, crate::ui_widgets::CONTROL),
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| {
                                                ui.set_min_width(half);
                                                crate::ui_widgets::field_label(
                                                    ui,
                                                    crate::i18n::text("msg.cc93ce7d6dd9b05f"),
                                                );
                                                ui.add(
                                                    egui::TextEdit::singleline(&mut r.user)
                                                        .desired_width(ui.available_width()),
                                                );
                                            },
                                        );
                                        let rest = ui.available_width();
                                        ui.allocate_ui_with_layout(
                                            egui::vec2(rest, crate::ui_widgets::CONTROL),
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| {
                                                ui.set_min_width(rest);
                                                crate::ui_widgets::field_label(
                                                    ui,
                                                    crate::i18n::text("msg.e0da7568a07f1483"),
                                                );
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        if crate::ui_widgets::icon_button(
                                                            ui,
                                                            crate::ui_widgets::Icon::Vault,
                                                            crate::i18n::text(
                                                                "msg.21ad6639e17daf9c",
                                                            ),
                                                            false,
                                                            true,
                                                        )
                                                        .clicked()
                                                        {
                                                            vault.request_key(vault_key(r, i));
                                                        }
                                                        ui.add(
                                                            egui::TextEdit::singleline(
                                                                &mut *self.passwords[i],
                                                            )
                                                            .password(true)
                                                            .desired_width(f32::INFINITY),
                                                        );
                                                    },
                                                );
                                            },
                                        );
                                    });
                                    let can_save_proxy_password = !self.passwords[i].is_empty()
                                        && !r.host.trim().is_empty()
                                        && !r.user.trim().is_empty();
                                    if crate::ui_widgets::save_button(
                                        ui,
                                        crate::i18n::text("msg.b3c1c7e12a3d5c6c"),
                                        can_save_proxy_password,
                                    ) {
                                        let mut credentials = crate::vault::Credentials::default();
                                        credentials.password = self.passwords[i].to_string();
                                        self.save_queue.push_back((
                                            vault_key(r, i),
                                            format!("Proxy · {}:{} · {}", r.host, r.port, r.user),
                                            credentials,
                                            vault.cancellation_epoch(),
                                        ));
                                        if !vault.is_unlocked() {
                                            vault.visible = true;
                                        }
                                        self.result[i] =
                                            ProxyResult::Phrase("msg.8a1e6557b53a3584");
                                    }
                                    ui.checkbox(
                                        &mut r.remote_dns,
                                        crate::i18n::text("msg.6464d9794cee2bb7"),
                                    );
                                    ui.label(crate::i18n::text("msg.b8213a86c6ba5587"));
                                    ui.text_edit_singleline(&mut r.bypass);
                                });
                                if ui
                                    .add_enabled(
                                        self.pending[i].is_none(),
                                        egui::Button::new(crate::i18n::text(
                                            "msg.93275ac8c51758a6",
                                        )),
                                    )
                                    .clicked()
                                {
                                    let route = r.clone();
                                    let password = self.passwords[i].clone();
                                    let (tx, rx) = mpsc::channel();
                                    self.pending[i] = Some(rx);
                                    self.result[i] = ProxyResult::Phrase("msg.50ff0b2d84fc9063");
                                    std::thread::spawn(move || {
                                        let result = connect_route(
                                            &route,
                                            &password,
                                            "example.com",
                                            443,
                                            Duration::from_secs(10),
                                        );
                                        let _ = tx.send(match result {
                                            Ok(_) => ProxyResult::Phrase("msg.19366747842c8a4e"),
                                            Err(e) => ProxyResult::Failure(e),
                                        });
                                    });
                                }
                                ui.label(self.result[i].display());
                                ui.separator();
                            }
                        },
                    );
                    ui.small(crate::i18n::text("msg.e469f231b061ed05"));
                    crate::ui_widgets::bottom_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.a7a4033657e89fc9"))
                            .clicked()
                        {
                            close = true;
                        }
                        if crate::ui_widgets::save_button(
                            ui,
                            crate::i18n::text("msg.b4d30cae52894cf0"),
                            true,
                        ) {
                            let valid = self
                                .draft
                                .connection
                                .validate()
                                .and_then(|_| self.draft.ai.validate());
                            match valid
                                .and_then(|_| crate::storage::save("proxy.json", &self.draft))
                            {
                                Ok(()) => {
                                    let old_settings = {
                                        let mut s = write_state();
                                        let previous = s.settings.clone();
                                        s.settings = self.draft.clone();
                                        s.load_error = None;
                                        s.passwords = self.passwords.clone();
                                        s.empty_vault_keys = Default::default();
                                        s.revision = s.revision.wrapping_add(1);
                                        previous
                                    };
                                    self.requested_load = Default::default();
                                    self.result[0] = ProxyResult::Phrase("msg.8211d27fa9c82c9d");
                                    for (i, (old_route, route)) in [
                                        (&old_settings.connection, &self.draft.connection),
                                        (&old_settings.ai, &self.draft.ai),
                                    ]
                                    .into_iter()
                                    .enumerate()
                                    {
                                        if route.enabled
                                            && !route.user.is_empty()
                                            && !self.passwords[i].is_empty()
                                        {
                                            let mut credentials =
                                                crate::vault::Credentials::default();
                                            credentials.password = self.passwords[i].to_string();
                                            self.save_queue.push_back((
                                                vault_key(route, i),
                                                format!(
                                                    "Proxy · {}:{} · {}",
                                                    route.host, route.port, route.user
                                                ),
                                                credentials,
                                                vault.cancellation_epoch(),
                                            ));
                                        } else if old_route.enabled
                                            && !old_route.user.is_empty()
                                            && route.enabled
                                            && !route.user.is_empty()
                                        {
                                            let old_key = vault_key(old_route, i);
                                            let new_key = vault_key(route, i);
                                            if old_key != new_key {
                                                vault.offer_key_migration(
                                                    old_key,
                                                    new_key,
                                                    format!(
                                                        "Proxy · {}:{} · {}",
                                                        route.host, route.port, route.user
                                                    ),
                                                    false,
                                                );
                                            }
                                        }
                                    }
                                }
                                Err(e) => self.result[0] = ProxyResult::Failure(e),
                            }
                        }
                    });
                });
            });
        if close {
            open = false;
        }
        if !open {
            self.passwords = Default::default();
            self.draft = Settings::default();
            self.loaded = false;
        }
        self.open = open;
        if self.pending.iter().any(Option::is_some) {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
}



pub fn connection_binding() -> String {
    use sha2::{Digest, Sha256};
    let s = read_state();
    if !s.settings.connection.enabled && s.load_error.is_none() {
        return String::new();
    }
    let encoded = serde_json::to_vec(&s.settings.connection).unwrap_or_default();
    format!("{:x}", Sha256::digest(encoded))
}
pub fn connection_snapshot() -> (Route, Zeroizing<String>) {
    let s = read_state();
    (s.settings.connection.clone(), s.passwords[0].clone())
}
fn vault_key(route: &Route, index: usize) -> String {
    use sha2::{Digest, Sha256};
    let encoded = serde_json::to_vec(&(
        route.kind,
        route.host.to_ascii_lowercase(),
        route.port,
        &route.user,
    ))
    .unwrap_or_default();
    format!("proxy:{}:{:x}", index, Sha256::digest(encoded))
}
pub fn clear_passwords() {
    let mut s = write_state();
    s.empty_vault_keys = Default::default();
    if s.passwords.iter().any(|p| !p.is_empty()) {
        s.passwords = Default::default();
        s.revision = s.revision.wrapping_add(1);
    }
}
impl Manager {
    pub fn vault_locked(&mut self) {
        self.passwords = Default::default();
        self.loaded = false;
        self.save_queue.clear();
        self.load_queue.clear();
        self.requested_load = Default::default();
        self.unlock_requested = false;
        clear_passwords();
    }
    fn startup_unlock(&mut self, vault: &mut crate::vault::Manager) {
        if !self.startup {
            self.startup = true;
            let s = read_state();
            for (i, r) in [&s.settings.connection, &s.settings.ai]
                .into_iter()
                .enumerate()
            {
                if r.enabled && !r.user.is_empty() {
                    self.load_queue.push_back(vault_key(r, i));
                }
            }
        }
        if !self.load_queue.is_empty() && (vault.available() || !self.unlock_requested) {
            if let Some(key) = self.load_queue.pop_front() {
                self.unlock_requested = true;
                vault.request_key(key);
            }
        }
    }
    pub fn accept_retrieved(&mut self, retrieved: &crate::vault::Retrieved) -> bool {
        if !retrieved.key.starts_with("proxy:") {
            return false;
        }
        let mut s = write_state();
        for i in 0..2 {
            let r = if i == 0 {
                &s.settings.connection
            } else {
                &s.settings.ai
            };
            if retrieved.key == vault_key(r, i) {
                if retrieved.credentials.password.is_empty() {
                    s.empty_vault_keys[i] = Some(retrieved.key.clone());
                } else {
                    s.passwords[i] = Zeroizing::new(retrieved.credentials.password.clone());
                    s.empty_vault_keys[i] = None;
                    s.revision = s.revision.wrapping_add(1);
                }
            }
            let draft = if i == 0 {
                &self.draft.connection
            } else {
                &self.draft.ai
            };
            if retrieved.key == vault_key(draft, i) {
                self.passwords[i] = Zeroizing::new(retrieved.credentials.password.clone());
                self.result[i] = ProxyResult::Phrase("msg.05f8ae268a8764f6");
            }
        }
        true
    }
}
pub fn ssh_option(
    command: &mut portable_pty::CommandBuilder,
    host: &str,
    port: u16,
    jump: &str,
) -> Result<Option<String>> {
    let s = read_state();
    ssh_option_for(&s, command, host, port, jump)
}
#[derive(Serialize, Deserialize)]
struct StdioProxyPayload {
    route: Route,
    password: String,
    hops: Vec<(String, u16, String)>,
    target: (String, u16),
}

fn random_hex_token(byte_len: usize) -> Zeroizing<String> {
    use rand_core::RngCore;
    let mut bytes = Zeroizing::new(vec![0u8; byte_len]);
    rand_core::OsRng.fill_bytes(&mut bytes);
    let mut hex = Zeroizing::new(String::with_capacity(byte_len * 2));
    for byte in bytes.iter() {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

pub(crate) fn restrict_file_to_current_user(path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
    }
    #[cfg(windows)]
    {
        use std::{
            ffi::c_void,
            os::windows::{
                ffi::OsStrExt,
                io::{AsRawHandle, FromRawHandle, OwnedHandle},
            },
        };
        use windows_sys::Win32::{
            Foundation::LocalFree,
            Security::{
                Authorization::{
                    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                },
                GetTokenInformation, SetFileSecurityW, TokenUser, DACL_SECURITY_INFORMATION,
                OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, TOKEN_QUERY,
                TOKEN_USER,
            },
            System::Threading::{GetCurrentProcess, OpenProcessToken},
        };
        struct LocalMemory(*mut c_void);
        impl Drop for LocalMemory {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    unsafe {
                        LocalFree(self.0);
                    }
                }
            }
        }
        unsafe {
            let mut token = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return Err(std::io::Error::last_os_error());
            }
            let token = OwnedHandle::from_raw_handle(token as _);
            let mut required = 0u32;
            GetTokenInformation(
                token.as_raw_handle() as _,
                TokenUser,
                std::ptr::null_mut(),
                0,
                &mut required,
            );
            if required == 0 {
                return Err(std::io::Error::last_os_error());
            }
            let mut storage =
                vec![0usize; (required as usize).div_ceil(std::mem::size_of::<usize>())];
            if GetTokenInformation(
                token.as_raw_handle() as _,
                TokenUser,
                storage.as_mut_ptr() as _,
                required,
                &mut required,
            ) == 0
            {
                return Err(std::io::Error::last_os_error());
            }
            let user = &*(storage.as_ptr() as *const TOKEN_USER);
            let mut text = std::ptr::null_mut();
            if ConvertSidToStringSidW(user.User.Sid, &mut text) == 0 {
                return Err(std::io::Error::last_os_error());
            }
            let text_mem = LocalMemory(text as _);
            let mut len = 0usize;
            while *text.add(len) != 0 {
                len += 1;
            }
            let sid = String::from_utf16(std::slice::from_raw_parts(text, len)).map_err(|_| {
                std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid user SID")
            })?;
            drop(text_mem);
            let sddl: Vec<u16> = format!("O:{sid}D:P(A;;FA;;;{sid})")
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let wide: Vec<u16> = path
                .as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            let mut descriptor = std::ptr::null_mut();
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                1,
                &mut descriptor,
                std::ptr::null_mut(),
            ) == 0
            {
                return Err(std::io::Error::last_os_error());
            }
            let descriptor = LocalMemory(descriptor);
            if SetFileSecurityW(
                wide.as_ptr(),
                DACL_SECURITY_INFORMATION
                    | PROTECTED_DACL_SECURITY_INFORMATION
                    | OWNER_SECURITY_INFORMATION,
                descriptor.0,
            ) == 0
            {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        Ok(())
    }
}

pub(crate) fn write_one_time_secret_file(prefix: &str, payload: &[u8]) -> Result<std::path::PathBuf> {
    let token = random_hex_token(16);
    let path = std::env::temp_dir().join(format!("{prefix}-{}.tmp", token.as_str()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&path)?;
    if let Err(error) = restrict_file_to_current_user(&path)
        .and_then(|()| file.write_all(payload))
        .and_then(|()| file.flush())
    {
        drop(file);
        let _ = std::fs::remove_file(&path);
        return Err(error.into());
    }
    Ok(path)
}

pub(crate) fn read_and_delete_one_time_secret_file(
    path: &std::path::Path,
    max_bytes: usize,
) -> Result<Zeroizing<Vec<u8>>> {
    ensure!(
        !path.as_os_str().is_empty(),
        crate::i18n::text("msg.da6d3f6b3ea6e32c")
    );
    let meta = std::fs::symlink_metadata(path)?;
    ensure!(
        meta.file_type().is_file(),
        crate::i18n::text("msg.57967f0106033496")
    );
    let read_result = (|| -> Result<Zeroizing<Vec<u8>>> {
        let mut file = std::fs::File::open(path)?;
        let mut buf = Zeroizing::new(Vec::new());
        std::io::Read::by_ref(&mut file)
            .take((max_bytes + 1) as u64)
            .read_to_end(&mut buf)?;
        ensure!(
            buf.len() <= max_bytes,
            crate::i18n::text("msg.57967f0106033496")
        );
        Ok(buf)
    })();
    let _ = std::fs::remove_file(path);
    read_result
}

fn quote_proxy_command_arg_unix(value: &str) -> Result<String> {
    ensure!(
        !value.chars().any(char::is_control),
        crate::i18n::text("msg.57967f0106033496")
    );
    let escaped = value.replace('%', "%%").replace('\'', "'\\''");
    Ok(format!("'{escaped}'"))
}

fn quote_proxy_command_arg_windows(value: &str) -> Result<String> {
    ensure!(
        !value.contains(['"', '\r', '\n', '\0']),
        crate::i18n::text("msg.57967f0106033496")
    );
    Ok(format!("\"{}\"", value.replace('%', "%%")))
}

pub(crate) fn quote_proxy_command_arg(value: &str) -> Result<String> {
    #[cfg(windows)]
    {
        quote_proxy_command_arg_windows(value)
    }
    #[cfg(not(windows))]
    {
        quote_proxy_command_arg_unix(value)
    }
}

fn format_ssh_destination(host: &str, port: u16) -> String {
    let bare = host.trim().trim_matches(['[', ']']);
    if bare.contains(':') {
        format!("[{bare}]:{port}")
    } else {
        format!("{bare}:{port}")
    }
}

struct SecretFileGuard(Option<std::path::PathBuf>);
impl SecretFileGuard {
    fn new(path: std::path::PathBuf) -> Self {
        Self(Some(path))
    }
    fn path(&self) -> &std::path::Path {
        self.0
            .as_deref()
            .unwrap_or_else(|| std::path::Path::new(""))
    }
    fn disarm(mut self) -> std::path::PathBuf {
        self.0.take().unwrap_or_default()
    }
}
impl Drop for SecretFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

pub(crate) fn ssh_option_for_route(
    route: &Route,
    password: &str,
    host: &str,
    port: u16,
) -> Result<(String, std::path::PathBuf)> {
    route.validate()?;
    let exe = std::env::current_exe()?;
    let exe = exe
        .to_str()
        .context(crate::i18n::text("msg.d6d940cd497eaa49"))?;
    let payload = StdioProxyPayload {
        route: route.clone(),
        password: password.to_owned(),
        hops: Vec::new(),
        target: (host.trim().trim_matches(['[', ']']).to_owned(), port),
    };
    let encoded = Zeroizing::new(serde_json::to_vec(&payload)?);
    let payload_guard =
        SecretFileGuard::new(write_one_time_secret_file("qzartec-net-proxy", &encoded)?);
    let payload_path_str = payload_guard
        .path()
        .to_str()
        .context(crate::i18n::text("msg.d6d940cd497eaa49"))?;
    let option = format_network_proxy_command(exe, payload_path_str)?;
    Ok((option, payload_guard.disarm()))
}

pub(crate) fn cleanup_proxy_option_file(option: &str) {
    for flag in ["--network-proxy-stdio ", "--ssh-proxy-stdio "] {
        if let Some((_, rest)) = option.split_once(flag) {
            let trimmed = rest.trim();
            let unquoted = trimmed
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .or_else(|| trimmed.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
                .unwrap_or(trimmed)
                .replace("%%", "%")
                .replace("'\\''", "'");
            if !unquoted.is_empty() {
                let path = std::path::Path::new(&unquoted);
                if path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| {
                        n.starts_with("qzartec-net-proxy-") || n.starts_with("qzartec-ssh-proxy-")
                    })
                {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
    }
}

fn format_network_proxy_command(exe: &str, payload_path: &str) -> Result<String> {
    Ok(format!(
        "ProxyCommand={} --network-proxy-stdio {}",
        quote_proxy_command_arg(exe)?,
        quote_proxy_command_arg(payload_path)?
    ))
}

pub fn validate_ssh_option(host: &str, port: u16, jump: &str) -> Result<()> {
    validate_ssh_option_for(&read_state(), host, port, jump)
}

fn validate_ssh_option_for(s: &Runtime, host: &str, _port: u16, jump: &str) -> Result<()> {
    ensure!(
        s.load_error.is_none(),
        crate::i18n::text("msg.73cf178176201931")
    );
    if !s.settings.connection.enabled {
        return Ok(());
    }
    let hops = crate::sftp::jump::parse(jump)?;
    let target_host = host.trim().trim_matches(['[', ']']);
    let effective_host = hops
        .first()
        .map(|h| h.host.as_str())
        .unwrap_or(target_host);
    if s.settings.connection.bypasses(effective_host) {
        return Ok(());
    }
    s.settings.connection.validate()?;
    let exe = std::env::current_exe()?;
    let exe = exe
        .to_str()
        .context(crate::i18n::text("msg.d6d940cd497eaa49"))?;
    let _ = format_network_proxy_command(exe, "validate")?;
    Ok(())
}

pub(crate) fn current_connection_route() -> Result<Option<(Route, Zeroizing<String>)>> {
    let s = read_state();
    ensure!(
        s.load_error.is_none(),
        crate::i18n::text("msg.73cf178176201931")
    );
    if !s.settings.connection.enabled {
        return Ok(None);
    }
    s.settings.connection.validate()?;
    Ok(Some((
        s.settings.connection.clone(),
        s.passwords[0].clone(),
    )))
}

pub fn connection_proxy_active() -> Result<bool> {
    let s = read_state();
    ensure!(
        s.load_error.is_none(),
        ProxyText("msg.73cf178176201931")
    );
    Ok(s.settings.connection.enabled)
}

fn ssh_option_for(
    s: &Runtime,
    command: &mut portable_pty::CommandBuilder,
    host: &str,
    port: u16,
    jump: &str,
) -> Result<Option<String>> {
    ensure!(
        s.load_error.is_none(),
        crate::i18n::text("msg.73cf178176201931")
    );
    if !s.settings.connection.enabled {
        command.env(
            "QZARTEC_PROXY_ROUTE",
            serde_json::to_string(&Route::default())?,
        );
        command.env("QZARTEC_PROXY_PASSWORD", "");
        return Ok(None);
    }
    let hops: Vec<_> = crate::sftp::jump::parse(jump)?
        .into_iter()
        .map(|s| (s.host, s.port, s.user))
        .collect();
    let target_host = host.trim().trim_matches(['[', ']']);
    let effective_host = hops
        .first()
        .map(|(h, _, _)| h.as_str())
        .unwrap_or(target_host);
    if s.settings.connection.bypasses(effective_host) {
        return Ok(None);
    }
    s.settings.connection.validate()?;
    let exe = std::env::current_exe()?;
    let exe = exe
        .to_str()
        .context(crate::i18n::text("msg.d6d940cd497eaa49"))?;
    command.env_remove("QZARTEC_PROXY_PASSWORD");
    command.env_remove("QZARTEC_PROXY_ROUTE");
    command.env_remove("QZARTEC_PROXY_HOPS");
    command.env_remove("QZARTEC_PROXY_TARGET");
    let payload = StdioProxyPayload {
        route: s.settings.connection.clone(),
        password: s.passwords[0].as_str().to_owned(),
        hops,
        target: (target_host.to_owned(), port),
    };
    let encoded = Zeroizing::new(serde_json::to_vec(&payload)?);
    let payload_guard =
        SecretFileGuard::new(write_one_time_secret_file("qzartec-net-proxy", &encoded)?);
    let payload_path_str = payload_guard
        .path()
        .to_str()
        .context(crate::i18n::text("msg.d6d940cd497eaa49"))?;
    let option = format_network_proxy_command(exe, payload_path_str)?;
    let _ = payload_guard.disarm();
    Ok(Some(option))
}
pub fn run_from_args() -> Result<()> {
    own_stdio_process_tree()?;
    let (host, port, route, mut hops, password) = if let Some(payload_arg) =
        std::env::args_os().nth(2)
    {
        let raw = read_and_delete_one_time_secret_file(
            std::path::Path::new(&payload_arg),
            64 * 1024,
        )?;
        let payload: StdioProxyPayload = serde_json::from_slice(&raw)?;
        (
            payload.target.0,
            payload.target.1,
            payload.route,
            payload.hops,
            Zeroizing::new(payload.password),
        )
    } else {
        let (host, port): (String, u16) = serde_json::from_str(
            &std::env::var("QZARTEC_PROXY_TARGET")
                .context(crate::i18n::text("msg.da6d3f6b3ea6e32c"))?,
        )?;
        let route: Route = serde_json::from_str(
            &std::env::var("QZARTEC_PROXY_ROUTE")
                .context(crate::i18n::text("msg.a81e0cdef1f72f64"))?,
        )?;
        let hops: Vec<(String, u16, String)> = serde_json::from_str(
            &std::env::var("QZARTEC_PROXY_HOPS").unwrap_or_else(|_| "[]".into()),
        )?;
        let password = Zeroizing::new(std::env::var("QZARTEC_PROXY_PASSWORD").unwrap_or_default());
        std::env::remove_var("QZARTEC_PROXY_PASSWORD");
        std::env::remove_var("QZARTEC_PROXY_ROUTE");
        (host, port, route, hops, password)
    };
    let host = host.trim().trim_matches(['[', ']']).to_owned();
    ensure!(hops.len() <= 8, crate::i18n::text("msg.55b941e230c22682"));
    if let Some((gateway, gateway_port, user)) = hops.pop() {
        let destination = format_ssh_destination(&host, port);
        let executable = std::env::current_exe()?;
        let executable = executable
            .to_str()
            .context(crate::i18n::text("msg.d6d940cd497eaa49"))?;
        let next_payload = StdioProxyPayload {
            route,
            password: password.as_str().to_owned(),
            hops,
            target: (gateway.trim().trim_matches(['[', ']']).to_owned(), gateway_port),
        };
        let encoded = Zeroizing::new(serde_json::to_vec(&next_payload)?);
        let next_guard =
            SecretFileGuard::new(write_one_time_secret_file("qzartec-net-proxy", &encoded)?);
        let next_file_str = next_guard
            .path()
            .to_str()
            .context(crate::i18n::text("msg.d6d940cd497eaa49"))?;
        let mut command = std::process::Command::new("ssh");
        command
            .args([
                "-W",
                &destination,
                "-p",
                &gateway_port.to_string(),
                "-l",
                &user,
                "-o",
                "ProxyUseFdpass=no",
                "-o",
                "ServerAliveInterval=15",
                "-o",
                "ServerAliveCountMax=3",
                "-o",
                "TCPKeepAlive=yes",
                "-o",
            ])
            .arg(format_network_proxy_command(executable, next_file_str)?)
            .arg("-o")
            .arg(format!("HostName={gateway}"))
            .arg("--")
            .arg(&gateway)
            .env_remove("QZARTEC_PROXY_PASSWORD")
            .env_remove("QZARTEC_PROXY_ROUTE")
            .env_remove("QZARTEC_PROXY_HOPS")
            .env_remove("QZARTEC_PROXY_TARGET");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        let status = crate::process_tree::run_stdio_child(command);
        drop(next_guard);
        return status;
    }
    relay_stdio(connect_route(
        &route,
        &password,
        &host,
        port,
        Duration::from_secs(10),
    )?)
}
pub(crate) fn relay_stdio(mut socket: TcpStream) -> Result<()> {
    let _ = crate::sftp::enable_tcp_keepalive(&socket, crate::session::DEFAULT_KEEPALIVE_SECONDS);
    socket.set_read_timeout(Some(Duration::from_millis(200)))?;
    let mut upstream = socket.try_clone()?;
    let stdin_eof = std::sync::Arc::new(std::sync::Mutex::new(None::<std::time::Instant>));
    let stdin_eof_bg = std::sync::Arc::clone(&stdin_eof);
    let stdin_worker = std::thread::Builder::new()
        .name("proxy-stdin".into())
        .spawn(move || {
            let _ = std::io::copy(&mut std::io::stdin().lock(), &mut upstream);
            let _ = upstream.shutdown(std::net::Shutdown::Write);
            if let Ok(mut slot) = stdin_eof_bg.lock() {
                *slot = Some(std::time::Instant::now());
            }
        })?;
    let mut out = std::io::stdout().lock();
    let mut bytes = [0; 32768];
    let result = loop {
        match socket.read(&mut bytes) {
            Ok(0) => break Ok(()),
            Ok(n) => {
                out.write_all(&bytes[..n])?;
                out.flush()?;
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                ) =>
            {
                let eof_expired = stdin_eof
                    .lock()
                    .ok()
                    .and_then(|slot| *slot)
                    .is_some_and(|at| at.elapsed() >= Duration::from_millis(1500));
                if eof_expired {
                    break Ok(());
                }
                continue;
            }
            Err(e) => break Err(e.into()),
        }
    };
    let _ = socket.shutdown(std::net::Shutdown::Both);
    drop(stdin_worker);
    result
}

pub fn own_stdio_process_tree() -> Result<()> {
    #[cfg(all(windows, not(test)))]
    {
        let tree = crate::process_tree::ProcessTree::attach_pid(std::process::id())?;
        std::mem::forget(tree);
    }
    Ok(())
}
pub struct HttpBridge {
    port: u16,
    token: Zeroizing<String>,
    expected_auth: Zeroizing<String>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    sockets: BridgeSockets,
}
type BridgeSockets =
    std::sync::Arc<std::sync::Mutex<std::collections::HashMap<u64, Vec<TcpStream>>>>;
impl HttpBridge {
    pub fn start() -> Result<Self> {
        let snapshot = read_state().clone();
        ensure!(
            snapshot.load_error.is_none(),
            ProxyText("msg.73cf178176201931")
        );
        Self::start_inner(None)
    }
    fn start_route(route: Route, password: Zeroizing<String>) -> Result<Self> {
        if route.enabled {
            route.validate()?;
        }
        Self::start_inner(Some((route, password)))
    }
    fn start_inner(fixed: Option<(Route, Zeroizing<String>)>) -> Result<Self> {
        if let Some((route, _)) = &fixed {
            if route.enabled {
                route.validate()?;
            }
        }
        use base64::Engine;
        use std::sync::{
            atomic::{AtomicBool, AtomicUsize, Ordering},
            Arc, Mutex,
        };
        let token = random_hex_token(16);
        let raw_credentials = Zeroizing::new(format!("quasar:{}", token.as_str()));
        let expected_auth = Zeroizing::new(format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(raw_credentials.as_bytes())
        ));
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let sockets: BridgeSockets = Arc::new(Mutex::new(Default::default()));
        let listener_stop = stop.clone();
        let listener_sockets = sockets.clone();
        let listener_auth = expected_auth.clone();
        let active = Arc::new(AtomicUsize::new(0));
        std::thread::Builder::new().name("proxy-http-listener".into()).spawn(move||{
            let mut next=0u64;
            while !listener_stop.load(Ordering::Acquire){
                match listener.accept(){
                    Ok((mut incoming,peer))=>{
                        if !peer.ip().is_loopback() || active.load(Ordering::Acquire)>=32{continue}
                        next=next.wrapping_add(1);let id=next;
                        let sockets=listener_sockets.clone();let stop=listener_stop.clone();let count=active.clone();
                        let resolved = match &fixed {
                            Some((route, password)) => Ok((route.clone(), password.clone())),
                            None => {
                                let state = read_state();
                                if state.load_error.is_some() {
                                    Err(anyhow::Error::new(ProxyText("msg.73cf178176201931")))
                                } else {
                                    Ok((state.settings.connection.clone(), state.passwords[0].clone()))
                                }
                            }
                        };
                        let auth=listener_auth.clone();
                        count.fetch_add(1,Ordering::AcqRel);
                        if let Ok(copy)=incoming.try_clone(){sockets.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(id,vec![copy]);}
                        std::thread::spawn(move||{
                            let outcome = resolved.and_then(|(route, password)| {
                                bridge_connection(&mut incoming,id,&sockets,&stop,&route,&password,auth.as_str())
                            });
                            if let Err(error)=outcome{
                                let response = if matches!(error.downcast_ref::<ProxyResponse>(),Some(ProxyResponse::Http(407))) {
                                    b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"QUASAR\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".as_slice()
                                } else { b"HTTP/1.1 502 Proxy connection failed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".as_slice() };
                                let _=incoming.write_all(response);
                            }
                            if let Some(streams)=sockets.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&id){for s in streams{let _=s.shutdown(std::net::Shutdown::Both);}}
                            count.fetch_sub(1,Ordering::AcqRel);
                        });
                    }
                    Err(e) if e.kind()==std::io::ErrorKind::WouldBlock=>std::thread::sleep(Duration::from_millis(10)),
                    Err(_)=>break,
                }
            }
        })?;
        Ok(Self {
            port,
            token,
            expected_auth,
            stop,
            sockets,
        })
    }
    pub fn port(&self) -> u16 {
        self.port
    }
    pub fn token(&self) -> &str {
        self.token.as_str()
    }
    pub fn auth_header(&self) -> String {
        self.expected_auth.as_str().to_owned()
    }
    pub fn url(&self) -> String {
        format!("http://quasar:{}@127.0.0.1:{}", self.token.as_str(), self.port)
    }
}
fn bridge_connection(
    incoming: &mut TcpStream,
    id: u64,
    sockets: &BridgeSockets,
    stop: &std::sync::atomic::AtomicBool,
    route: &Route,
    password: &str,
    expected_auth: &str,
) -> Result<()> {
    use std::sync::atomic::Ordering;
    incoming.set_write_timeout(Some(Duration::from_secs(5)))?;
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut header = Vec::new();
    while !header.ends_with(b"\r\n\r\n") {
        ensure!(
            !stop.load(Ordering::Acquire),
            crate::i18n::text("msg.fdd2c17f0c709572")
        );
        ensure!(
            header.len() < 16384,
            crate::i18n::text("msg.fffbcfed4bbbef50")
        );
        incoming.set_read_timeout(Some(
            deadline
                .checked_duration_since(std::time::Instant::now())
                .filter(|d| !d.is_zero())
                .context(crate::i18n::text("msg.b13e00d60d5adbfa"))?,
        ))?;
        let mut b = [0];
        incoming.read_exact(&mut b)?;
        header.push(b[0]);
    }
    let mut fields = [httparse::EMPTY_HEADER; 64];
    let mut req = httparse::Request::new(&mut fields);
    ensure!(
        req.parse(&header)?.is_complete(),
        crate::i18n::text("msg.32a4605106f023f6")
    );
    {
        use subtle::ConstantTimeEq;
        let authorized = req
            .headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case("proxy-authorization"))
            .is_some_and(|h| bool::from(h.value.trim_ascii().ct_eq(expected_auth.as_bytes())));
        if !authorized {
            return Err(anyhow::Error::new(ProxyResponse::Http(407)));
        }
    }
    let method = req
        .method
        .context(crate::i18n::text("msg.e8427a1bd4728297"))?;
    let target = req
        .path
        .context(crate::i18n::text("msg.142bc710ebadef35"))?;
    let tunnel = method == "CONNECT";
    let url = url::Url::parse(&if tunnel {
        format!("https://{target}")
    } else {
        target.to_owned()
    })?;
    ensure!(
        url.username().is_empty() && url.password().is_none() && url.fragment().is_none(),
        crate::i18n::text("msg.70c979e7903b95dd")
    );
    if tunnel {
        ensure!(
            url.path() == "/" && url.query().is_none(),
            crate::i18n::text("msg.980bb2e93d9fa5e4")
        );
    } else {
        ensure!(
            url.scheme() == "http",
            crate::i18n::text("msg.51005d4619a3ee04")
        );
    }
    let host = url
        .host_str()
        .context(crate::i18n::text("msg.6e81e8535a212534"))?;
    let mut outgoing = connect_route_cancellable(
        route,
        password,
        host,
        url.port_or_known_default()
            .context(crate::i18n::text("msg.ae6789f1b44da8a8"))?,
        Duration::from_secs(10),
        Some(stop),
    )?;
    {
        let mut all = sockets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        ensure!(
            !stop.load(Ordering::Acquire),
            crate::i18n::text("msg.fdd2c17f0c709572")
        );
        all.entry(id).or_default().push(outgoing.try_clone()?);
    }
    if tunnel {
        incoming.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")?;
    } else {
        let path = if let Some(query) = url.query() {
            format!("{}?{query}", url.path())
        } else {
            url.path().to_owned()
        };
        write!(outgoing, "{method} {path} HTTP/1.1\r\n")?;
        for h in req.headers.iter() {
            if ![
                "proxy-authorization",
                "proxy-connection",
                "connection",
                "host",
            ]
            .iter()
            .any(|key| h.name.eq_ignore_ascii_case(key))
            {
                outgoing.write_all(h.name.as_bytes())?;
                outgoing.write_all(b": ")?;
                outgoing.write_all(h.value)?;
                outgoing.write_all(b"\r\n")?;
            }
        }
        let authority = &url[url::Position::BeforeHost..url::Position::AfterPort];
        write!(outgoing, "Host: {authority}\r\nConnection: close\r\n\r\n")?;
    }
    incoming.set_read_timeout(None)?;
    incoming.set_write_timeout(None)?;
    let mut read_in = incoming.try_clone()?;
    let mut write_out = outgoing.try_clone()?;
    let upstream = std::thread::spawn(move || {
        let _ = std::io::copy(&mut read_in, &mut write_out);
        let _ = write_out.shutdown(std::net::Shutdown::Write);
    });
    let _ = std::io::copy(&mut outgoing, incoming);
    let _ = incoming.shutdown(std::net::Shutdown::Both);
    let _ = outgoing.shutdown(std::net::Shutdown::Both);
    let _ = upstream.join();
    Ok(())
}
impl Drop for HttpBridge {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        for streams in self
            .sockets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
        {
            for s in streams {
                let _ = s.shutdown(std::net::Shutdown::Both);
            }
        }
    }
}
pub fn connect_gateway(host: &str, port: u16, timeout: Duration) -> Result<TcpStream> {
    if let Ok(serialized) = std::env::var("QZARTEC_PROXY_ROUTE") {
        let route: Route = serde_json::from_str(&serialized)?;
        let password = Zeroizing::new(std::env::var("QZARTEC_PROXY_PASSWORD").unwrap_or_default());
        connect_route(&route, &password, host, port, timeout)
    } else {
        direct(host, port, timeout)
    }
}





