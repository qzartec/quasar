use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    net::{TcpStream, ToSocketAddrs},
    sync::{OnceLock, RwLock},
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
pub struct Runtime {
    pub settings: Settings,
    pub passwords: [Zeroizing<String>; 2],
    pub empty_vault_keys: [Option<String>; 2],
    pub revision: u64,
    pub connection_revision: u64,
    pub load_error: Option<String>,
}
static STATE: OnceLock<RwLock<Runtime>> = OnceLock::new();
pub fn state() -> &'static RwLock<Runtime> {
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
pub fn read_state() -> std::sync::RwLockReadGuard<'static, Runtime> {
    state()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
pub fn write_state() -> std::sync::RwLockWriteGuard<'static, Runtime> {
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
pub fn connection_runtime_binding() -> String {
    use sha2::{Digest, Sha256};
    let s = read_state();
    let encoded = serde_json::to_vec(&(&s.settings.connection, s.load_error.is_some()))
        .unwrap_or_default();
    let password_digest = Sha256::digest(s.passwords[0].as_bytes());
    let mut hasher = Sha256::new();
    hasher.update(&encoded);
    hasher.update([u8::from(!s.passwords[0].is_empty())]);
    hasher.update(password_digest);
    format!(
        "conn-proxy:{}:{:x}",
        s.connection_revision,
        hasher.finalize()
    )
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
#[cfg(any(test, feature = "test-support"))]
pub fn connection_applies_to_host(host: &str) -> bool {
    connection_uses_proxy(host)
}
pub fn connection_uses_proxy_for_s3(endpoint_url: &str, region: &str, bucket: &str) -> bool {
    let endpoint = endpoint_url.trim();
    if !endpoint.is_empty() {
        return match url::Url::parse(endpoint)
            .ok()
            .and_then(|parsed| parsed.host_str().map(str::to_owned))
        {
            Some(host) => connection_uses_proxy(&host),
            None => connection_enabled(),
        };
    }
    let normalized_region = region.trim().to_ascii_lowercase();
    let base_host = if normalized_region.is_empty() {
        "s3.amazonaws.com".to_owned()
    } else {
        format!("s3.{normalized_region}.amazonaws.com")
    };
    let trimmed_bucket = bucket.trim().to_ascii_lowercase();
    let target_host = if trimmed_bucket.is_empty() {
        base_host
    } else {
        format!("{trimmed_bucket}.{base_host}")
    };
    connection_uses_proxy(&target_host)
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
pub fn connection_vault_key() -> Option<String> {
    let s = read_state();
    let route = &s.settings.connection;
    (route.enabled && !route.user.is_empty()).then(|| vault_key(route, 0))
}
pub fn connection_vault_load_pending_with(
    is_unlocked: bool,
    has_key: impl FnOnce(&str) -> bool,
) -> bool {
    if credentials_ready() || !is_unlocked {
        return false;
    }
    let Some(key) = connection_vault_key() else {
        return false;
    };
    if !has_key(&key) {
        return false;
    }
    read_state().empty_vault_keys[0].as_deref() != Some(key.as_str())
}

impl Route {
    pub fn validate(&self) -> Result<()> {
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
    pub fn bypasses(&self, host: &str) -> bool {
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
                if let Some(suffix) = entry.strip_prefix("*.") {
                    if !suffix.is_empty() {
                        let suffix_lower = suffix.to_ascii_lowercase();
                        if host_lower == suffix_lower
                            || host_lower.ends_with(&format!(".{suffix_lower}"))
                        {
                            return true;
                        }
                    }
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
    pub fn url(&self) -> Result<url::Url> {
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
pub fn direct(host: &str, port: u16, timeout: Duration) -> Result<TcpStream> {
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

fn resolve_socket_addrs_cancellable(
    host: &str,
    port: u16,
    deadline: std::time::Instant,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<Vec<std::net::SocketAddr>> {
    check_cancel(cancel)?;
    let bare = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    if let Ok(ip) = bare.parse::<std::net::IpAddr>() {
        return Ok(vec![std::net::SocketAddr::new(ip, port)]);
    }
    let remaining = deadline.saturating_duration_since(std::time::Instant::now());
    if remaining.is_zero() {
        return Err(std::io::Error::from(std::io::ErrorKind::TimedOut).into());
    }
    let host_owned = bare.to_owned();
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("quasar-proxy-dns".into())
        .spawn(move || {
            let result = (host_owned.as_str(), port)
                .to_socket_addrs()
                .map(|iter| iter.collect::<Vec<_>>());
            let _ = tx.send(result);
        })
        .map_err(anyhow::Error::from)?;
    loop {
        check_cancel(cancel)?;
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return Err(std::io::Error::from(std::io::ErrorKind::TimedOut).into());
        }
        let slice = if cancel.is_some() {
            left.min(Duration::from_millis(50))
        } else {
            left
        };
        match rx.recv_timeout(slice) {
            Ok(Ok(addrs)) => return Ok(addrs),
            Ok(Err(err)) => return Err(err.into()),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return Err(std::io::Error::other("DNS resolver worker disconnected").into());
            }
        }
    }
}

fn direct_to_deadline(
    host: &str,
    port: u16,
    deadline: std::time::Instant,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<TcpStream> {
    check_cancel(cancel).context(ProxyText("msg.fc74ca6c8d04412b"))?;
    let addresses = resolve_socket_addrs_cancellable(host, port, deadline, cancel)
        .context(ProxyText("msg.fc74ca6c8d04412b"))?;
    check_cancel(cancel).context(ProxyText("msg.fc74ca6c8d04412b"))?;
    let remaining = deadline.saturating_duration_since(std::time::Instant::now());
    if remaining.is_zero() {
        return Err(std::io::Error::from(std::io::ErrorKind::TimedOut))
            .context(ProxyText("msg.fc74ca6c8d04412b"));
    }
    dial_addresses(addresses.into_iter(), remaining, || check_cancel(cancel))
        .context(ProxyText("msg.fc74ca6c8d04412b"))
}

fn direct_cancellable(
    host: &str,
    port: u16,
    timeout: Duration,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<TcpStream> {
    let deadline = std::time::Instant::now() + timeout;
    direct_to_deadline(host, port, deadline, cancel)
}

pub fn dial_addresses(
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

pub fn connect_with_route(
    host: &str,
    port: u16,
    timeout: Duration,
) -> (bool, Result<TcpStream>) {
    let snapshot = read_state().clone();
    connect_snapshot_cancellable(&snapshot, host, port, timeout, None)
}

pub fn connect_with_route_cancellable(
    host: &str,
    port: u16,
    timeout: Duration,
    cancel: &std::sync::atomic::AtomicBool,
) -> (bool, Result<TcpStream>) {
    let snapshot = read_state().clone();
    connect_snapshot_cancellable(&snapshot, host, port, timeout, Some(cancel))
}

pub fn connect_snapshot_route(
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

#[cfg_attr(not(test), allow(dead_code))]
pub fn connect_snapshot(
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
pub fn connect_explicit_route(
    route: &Route,
    password: &str,
    host: &str,
    port: u16,
    timeout: Duration,
) -> Result<TcpStream> {
    connect_route_cancellable(route, password, host, port, timeout, None)
}

pub fn connect_route(
    route: &Route,
    password: &str,
    host: &str,
    port: u16,
    timeout: Duration,
) -> Result<TcpStream> {
    connect_route_cancellable(route, password, host, port, timeout, None)
}

fn sanitize_proxy_header_token(raw: &str, max_len: usize) -> String {
    let mut cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .to_owned();
    if cleaned.len() > max_len {
        let mut end = max_len;
        while end > 0 && !cleaned.is_char_boundary(end) {
            end -= 1;
        }
        cleaned.truncate(end);
    }
    cleaned
}

fn extract_proxy_auth_schemes(headers: &[httparse::Header<'_>]) -> Option<String> {
    let mut schemes: Vec<String> = Vec::new();
    for header in headers {
        if !header.name.eq_ignore_ascii_case("proxy-authenticate") {
            continue;
        }
        let Ok(value) = std::str::from_utf8(header.value) else {
            continue;
        };
        let scheme = value
            .trim()
            .split(|c: char| c.is_whitespace() || c == ',')
            .next()
            .unwrap_or("")
            .trim();
        let scheme = sanitize_proxy_header_token(scheme, 32);
        if !scheme.is_empty() && !schemes.iter().any(|s| s.eq_ignore_ascii_case(&scheme)) {
            schemes.push(scheme);
        }
    }
    (!schemes.is_empty()).then(|| schemes.join(", "))
}

fn is_retryable_proxy_pre_tunnel_error(error: &anyhow::Error) -> bool {
    if let Some(ProxyResponse::Http { status: 502 | 503, .. }) =
        error.downcast_ref::<ProxyResponse>()
    {
        return true;
    }
    error.chain().any(|cause| {
        cause.downcast_ref::<std::io::Error>().is_some_and(|io| {
            matches!(
                io.kind(),
                std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset
            )
        })
    })
}

fn sleep_cancellable(
    duration: Duration,
    deadline: std::time::Instant,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<()> {
    let until = (std::time::Instant::now() + duration).min(deadline);
    while std::time::Instant::now() < until {
        check_cancel(cancel)?;
        let step = until
            .saturating_duration_since(std::time::Instant::now())
            .min(Duration::from_millis(25));
        if !step.is_zero() {
            std::thread::sleep(step);
        }
    }
    check_cancel(cancel)
}

enum TargetAddr<'a> {
    Ip(std::net::IpAddr),
    Domain(&'a str),
}

fn connect_proxy_handshake_once(
    route: &Route,
    password: &str,
    proxy_host: &str,
    target: &TargetAddr<'_>,
    port: u16,
    deadline: std::time::Instant,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<TcpStream> {
    let socket = direct_to_deadline(proxy_host, route.port, deadline, cancel)
        .context(ProxyText("msg.e89e69d511a405bd"))?;
    let mut socket = DeadlineSocket {
        socket,
        deadline,
        cancel,
    };
    match route.kind {
        Kind::Http => {
            use base64::Engine;
            let host: std::borrow::Cow<'_, str> = match target {
                TargetAddr::Domain(domain) => std::borrow::Cow::Borrowed(*domain),
                TargetAddr::Ip(ip) => std::borrow::Cow::Owned(ip.to_string()),
            };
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
            let (status, reason, auth_scheme) = {
                let mut final_status = 0u16;
                let mut final_reason = String::new();
                let mut final_auth = None;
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
                    final_reason = sanitize_proxy_header_token(parsed.reason.unwrap_or(""), 96);
                    if code == 407 {
                        final_auth = extract_proxy_auth_schemes(parsed.headers);
                    }
                    break;
                }
                (final_status, final_reason, final_auth)
            };
            ensure!(
                (200..300).contains(&status),
                ProxyResponse::Http {
                    status,
                    reason,
                    auth_scheme,
                }
            );
        }
        Kind::Socks4 => {
            ensure!(route.user.is_empty(), ProxyText("msg.73897f6fec12dcb1"));
            socket.check_cancel()?;
            let (address, domain) = match target {
                TargetAddr::Ip(std::net::IpAddr::V4(v4)) => (*v4, None),
                TargetAddr::Ip(std::net::IpAddr::V6(_)) => {
                    anyhow::bail!(ProxyText("msg.68158c347d0069f1"))
                }
                TargetAddr::Domain(dom) => (std::net::Ipv4Addr::new(0, 0, 0, 1), Some(*dom)),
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
            match target {
                TargetAddr::Ip(std::net::IpAddr::V4(ip)) => {
                    req.push(1);
                    req.extend_from_slice(&ip.octets());
                }
                TargetAddr::Ip(std::net::IpAddr::V6(ip)) => {
                    req.push(4);
                    req.extend_from_slice(&ip.octets());
                }
                TargetAddr::Domain(host) => {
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

fn connect_proxy_with_fast_retry(
    route: &Route,
    password: &str,
    proxy_host: &str,
    target: &TargetAddr<'_>,
    port: u16,
    deadline: std::time::Instant,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<TcpStream> {
    match connect_proxy_handshake_once(route, password, proxy_host, target, port, deadline, cancel)
    {
        Ok(stream) => Ok(stream),
        Err(first_err) => {
            if is_retryable_proxy_pre_tunnel_error(&first_err)
                && deadline.saturating_duration_since(std::time::Instant::now())
                    > Duration::from_millis(200)
                && check_cancel(cancel).is_ok()
            {
                sleep_cancellable(Duration::from_millis(150), deadline, cancel)?;
                connect_proxy_handshake_once(
                    route, password, proxy_host, target, port, deadline, cancel,
                )
            } else {
                Err(first_err)
            }
        }
    }
}

pub fn connect_route_cancellable(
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
    let deadline = std::time::Instant::now() + timeout;
    if !route.enabled || route.bypasses(host) {
        return direct_to_deadline(host, port, deadline, cancel);
    }
    check_cancel(cancel)?;
    route.validate()?;
    ensure!(
        route.user.is_empty() || !password.is_empty(),
        ProxyText("msg.650e5c4f0eadae75")
    );
    let proxy_host = route.host.trim().trim_matches(['[', ']']);

    let targets: Vec<TargetAddr<'_>> = match route.kind {
        Kind::Http => vec![TargetAddr::Domain(host)],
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
            match host.parse::<std::net::IpAddr>() {
                Ok(std::net::IpAddr::V4(v4)) => vec![TargetAddr::Ip(std::net::IpAddr::V4(v4))],
                Ok(std::net::IpAddr::V6(_)) => anyhow::bail!(ProxyText("msg.68158c347d0069f1")),
                Err(_) if route.remote_dns => vec![TargetAddr::Domain(host)],
                Err(_) => {
                    let resolved = resolve_socket_addrs_cancellable(host, port, deadline, cancel)?;
                    let v4s: Vec<TargetAddr<'_>> = resolved
                        .into_iter()
                        .filter_map(|addr| match addr.ip() {
                            std::net::IpAddr::V4(v4) => {
                                Some(TargetAddr::Ip(std::net::IpAddr::V4(v4)))
                            }
                            std::net::IpAddr::V6(_) => None,
                        })
                        .take(8)
                        .collect();
                    ensure!(!v4s.is_empty(), ProxyText("msg.2835779e23a2229d"));
                    v4s
                }
            }
        }
        Kind::Socks5 => match host.parse::<std::net::IpAddr>() {
            Ok(ip) => vec![TargetAddr::Ip(ip)],
            Err(_) if route.remote_dns => vec![TargetAddr::Domain(host)],
            Err(_) => {
                let resolved = resolve_socket_addrs_cancellable(host, port, deadline, cancel)?;
                let ips: Vec<TargetAddr<'_>> = resolved
                    .into_iter()
                    .map(|addr| TargetAddr::Ip(addr.ip()))
                    .take(8)
                    .collect();
                ensure!(!ips.is_empty(), ProxyText("msg.e72232acc3435599"));
                ips
            }
        },
    };

    let mut last_error = None;
    for (index, target) in targets.iter().enumerate() {
        if index > 0 && std::time::Instant::now() >= deadline {
            break;
        }
        match connect_proxy_with_fast_retry(
            route, password, proxy_host, target, port, deadline, cancel,
        ) {
            Ok(stream) => return Ok(stream),
            Err(error) => {
                let can_try_next_ip = index + 1 < targets.len()
                    && matches!(
                        error.downcast_ref::<ProxyResponse>(),
                        Some(
                            ProxyResponse::Socks(0x03 | 0x04 | 0x05 | 0x06)
                                | ProxyResponse::Socks4(0x5B)
                        )
                    );
                last_error = Some(error);
                if !can_try_next_ip {
                    break;
                }
            }
        }
    }
    Err(last_error.unwrap_or_else(|| anyhow::anyhow!(ProxyText("msg.1f7fa5c9e07bb2f2"))))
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
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum ProxyEnvBlocked {
    Disabled,
    NoActiveRoute,
    HasCredentials,
}

#[allow(dead_code)]
fn normalize_no_proxy(bypass: &str) -> String {
    bypass
        .split([',', ';', '\n'])
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .collect::<Vec<_>>()
        .join(",")
}

#[allow(dead_code)]
pub fn shell_proxy_env_from_runtime(
    enabled: bool,
    runtime: &Runtime,
) -> std::result::Result<Vec<(&'static str, String)>, ProxyEnvBlocked> {
    if !enabled {
        return Err(ProxyEnvBlocked::Disabled);
    }
    if runtime.load_error.is_some() {
        return Err(ProxyEnvBlocked::NoActiveRoute);
    }
    let route = &runtime.settings.connection;
    if !route.enabled {
        return Err(ProxyEnvBlocked::NoActiveRoute);
    }
    if !route.user.trim().is_empty() || !runtime.passwords[0].is_empty() {
        return Err(ProxyEnvBlocked::HasCredentials);
    }
    let url = route.url().map_err(|_| ProxyEnvBlocked::NoActiveRoute)?;
    let proxy_value = url.as_str().trim_end_matches('/').to_owned();
    let mut env = vec![
        ("HTTP_PROXY", proxy_value.clone()),
        ("HTTPS_PROXY", proxy_value.clone()),
        ("ALL_PROXY", proxy_value.clone()),
        ("http_proxy", proxy_value.clone()),
        ("https_proxy", proxy_value.clone()),
        ("all_proxy", proxy_value),
    ];
    let no_proxy = normalize_no_proxy(&route.bypass);
    if !no_proxy.is_empty() {
        env.push(("NO_PROXY", no_proxy.clone()));
        env.push(("no_proxy", no_proxy));
    }
    Ok(env)
}

#[allow(dead_code)]
pub fn shell_proxy_env(
    enabled: bool,
) -> std::result::Result<Vec<(&'static str, String)>, ProxyEnvBlocked> {
    if !enabled {
        return Err(ProxyEnvBlocked::Disabled);
    }
    let runtime = read_state();
    shell_proxy_env_from_runtime(enabled, &runtime)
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
pub struct ProxyText(pub &'static str);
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
    Http {
        status: u16,
        reason: String,
        auth_scheme: Option<String>,
    },
    Socks4(u8),
    Socks(u8),
}

fn socks5_reply_detail(code: u8) -> &'static str {
    match code {
        0x01 => "proxy failure: general SOCKS server failure",
        0x02 => "proxy failure: connection not allowed by ruleset",
        0x03 => "target failure: network unreachable",
        0x04 => "target failure: host unreachable",
        0x05 => "target failure: connection refused",
        0x06 => "target failure: TTL expired",
        0x07 => "proxy failure: command not supported",
        0x08 => "proxy failure: address type not supported",
        _ => "proxy failure: unknown SOCKS5 reply",
    }
}

fn socks4_reply_detail(code: u8) -> &'static str {
    match code {
        0x5B => "target failure: request rejected or failed",
        0x5C => "proxy failure: identd unreachable",
        0x5D => "proxy failure: identd user mismatch",
        _ => "proxy failure: unknown SOCKS4 reply",
    }
}

impl std::fmt::Display for ProxyResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Http {
                status,
                reason,
                auth_scheme,
            } => {
                let base = crate::tr_format!("msg.8d36e283635cee7d", status = *status);
                let role = match *status {
                    407 => "proxy auth required",
                    403 | 405 | 400 => "proxy failure",
                    502 | 504 => "target/upstream failure",
                    503 => "proxy failure: service unavailable",
                    _ => "proxy response",
                };
                match (reason.is_empty(), auth_scheme.as_deref()) {
                    (false, Some(scheme)) => {
                        write!(f, "{base} ({role}: {reason}; Proxy-Authenticate: {scheme})")
                    }
                    (true, Some(scheme)) => {
                        write!(f, "{base} ({role}; Proxy-Authenticate: {scheme})")
                    }
                    (false, None) => write!(f, "{base} ({role}: {reason})"),
                    (true, None) => write!(f, "{base} ({role})"),
                }
            }
            Self::Socks4(code) => {
                let base = crate::tr_format!("msg.343906a54db35445", *code);
                write!(f, "{base} ({})", socks4_reply_detail(*code))
            }
            Self::Socks(code) => {
                let base = crate::tr_format!("msg.100c7378592b6c8f", *code);
                write!(f, "{base} ({})", socks5_reply_detail(*code))
            }
        }
    }
}
impl std::error::Error for ProxyResponse {}

#[derive(Default)]
pub enum ProxyResult {
    #[default]
    Empty,
    Phrase(&'static str),
    Failure(anyhow::Error),
    External(String),
}
impl ProxyResult {
    pub fn display(&self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Phrase(key) => crate::i18n::text(key).to_owned(),
            Self::Failure(error) => format!("{error:#}"),
            Self::External(value) => value.clone(),
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
pub fn with_test_connection_route<T>(
    route: Route,
    password: &str,
    load_error: Option<String>,
    f: impl FnOnce() -> T,
) -> T {
    static TEST_GUARD: OnceLock<std::sync::Mutex<()>> = OnceLock::new();
    let _lock = TEST_GUARD
        .get_or_init(|| std::sync::Mutex::new(()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let prev = {
        let mut s = write_state();
        let prev = (
            s.settings.clone(),
            s.passwords.clone(),
            s.empty_vault_keys.clone(),
            s.load_error.clone(),
            s.connection_revision,
        );
        s.settings.connection = route;
        s.passwords[0] = Zeroizing::new(password.to_owned());
        s.empty_vault_keys = Default::default();
        s.load_error = load_error;
        s.connection_revision = s.connection_revision.wrapping_add(1);
        prev
    };
    struct Restore(
        Option<(
            Settings,
            [Zeroizing<String>; 2],
            [Option<String>; 2],
            Option<String>,
            u64,
        )>,
    );
    impl Drop for Restore {
        fn drop(&mut self) {
            if let Some((settings, passwords, empty_vault_keys, load_error, connection_revision)) =
                self.0.take()
            {
                let mut s = write_state();
                s.settings = settings;
                s.passwords = passwords;
                s.empty_vault_keys = empty_vault_keys;
                s.load_error = load_error;
                s.connection_revision = connection_revision;
            }
        }
    }
    let _restore = Restore(Some(prev));
    f()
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
pub fn vault_key(route: &Route, index: usize) -> String {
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
    let conn_had_password = !s.passwords[0].is_empty();
    if s.passwords.iter().any(|p| !p.is_empty()) {
        s.passwords = Default::default();
        s.revision = s.revision.wrapping_add(1);
        if conn_had_password {
            s.connection_revision = s.connection_revision.wrapping_add(1);
        }
    }
}
pub fn random_hex_token(byte_len: usize) -> Zeroizing<String> {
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
pub fn current_connection_route() -> Result<Option<(Route, Zeroizing<String>)>> {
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
#[cfg_attr(not(test), allow(dead_code))]
pub struct HttpBridge {
    port: u16,
    token: Zeroizing<String>,
    #[cfg_attr(not(test), allow(dead_code))]
    expected_auth: Zeroizing<String>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    sockets: BridgeSockets,
    last_error: std::sync::Arc<std::sync::Mutex<Option<String>>>,
}
type BridgeSockets =
    std::sync::Arc<std::sync::Mutex<std::collections::HashMap<u64, Vec<TcpStream>>>>;
fn sanitize_bridge_error(
    error: &anyhow::Error,
    route_password: &str,
    local_token: &str,
    local_auth: &str,
) -> String {
    let mut text = format!("{error:#}")
        .replace(['\r', '\n', '\0'], " ")
        .trim()
        .to_owned();
    for secret in [route_password, local_token, local_auth] {
        if !secret.is_empty() {
            text = text.replace(secret, "[redacted]");
        }
    }
    if text.len() > 512 {
        let mut end = 512;
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}
#[cfg_attr(not(test), allow(dead_code))]
impl HttpBridge {
    pub fn start() -> Result<Self> {
        let snapshot = read_state().clone();
        ensure!(
            snapshot.load_error.is_none(),
            ProxyText("msg.73cf178176201931")
        );
        Self::start_inner(None)
    }
    pub fn start_route(route: Route, password: Zeroizing<String>) -> Result<Self> {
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
        let last_error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let listener_stop = stop.clone();
        let listener_sockets = sockets.clone();
        let listener_auth = expected_auth.clone();
        let listener_token = token.clone();
        let listener_last_error = last_error.clone();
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
                        let local_token=listener_token.clone();
                        let last_error=listener_last_error.clone();
                        count.fetch_add(1,Ordering::AcqRel);
                        if let Ok(copy)=incoming.try_clone(){sockets.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(id,vec![copy]);}
                        std::thread::spawn(move||{
                            let route_password = resolved
                                .as_ref()
                                .map(|(_, password)| password.clone())
                                .unwrap_or_default();
                            let outcome = resolved.and_then(|(route, password)| {
                                bridge_connection(&mut incoming,id,&sockets,&stop,&route,&password,auth.as_str())
                            });
                            match outcome {
                                Ok(()) => {
                                    *last_error
                                        .lock()
                                        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
                                }
                                Err(error) => {
                                    let detail = sanitize_bridge_error(
                                        &error,
                                        route_password.as_str(),
                                        local_token.as_str(),
                                        auth.as_str(),
                                    );
                                    *last_error
                                        .lock()
                                        .unwrap_or_else(std::sync::PoisonError::into_inner) =
                                        Some(detail.clone());
                                    let is_auth_error = matches!(
                                        error.downcast_ref::<ProxyResponse>(),
                                        Some(ProxyResponse::Http { status: 407, .. })
                                    ) || error.downcast_ref::<ProxyText>().is_some_and(|t| {
                                        matches!(
                                            t.0,
                                            "msg.650e5c4f0eadae75" | "msg.bbd20ef7f8775abc"
                                        )
                                    });
                                    let body = detail.as_bytes();
                                    let response = if is_auth_error {
                                        format!(
                                            "HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"QUASAR\"\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                            body.len(),
                                            detail
                                        )
                                    } else {
                                        format!(
                                            "HTTP/1.1 502 Proxy connection failed\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                            body.len(),
                                            detail
                                        )
                                    };
                                    let _=incoming.write_all(response.as_bytes());
                                }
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
            last_error,
        })
    }
    pub fn port(&self) -> u16 {
        self.port
    }
    pub fn token(&self) -> &str {
        self.token.as_str()
    }
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn auth_header(&self) -> String {
        self.expected_auth.as_str().to_owned()
    }
    pub fn url(&self) -> String {
        format!("http://quasar:{}@127.0.0.1:{}", self.token.as_str(), self.port)
    }
    pub fn last_error(&self) -> Option<String> {
        self.last_error
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
    pub fn take_last_error(&self) -> Option<String> {
        self.last_error
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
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
            return Err(anyhow::Error::new(ProxyResponse::Http {
                status: 407,
                reason: "Proxy Authentication Required".into(),
                auth_scheme: Some("Basic".into()),
            }));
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
#[cfg(any(test, feature = "test-support"))]
pub fn qa_vault_key(route: &Route, index: usize) -> String {
    vault_key(route, index)
}


