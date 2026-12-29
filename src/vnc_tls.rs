
use anyhow::{bail, Context, Result};
#[derive(Debug)]
enum TlsFailure {
    Verifier(String),
    Versions(String),
    ServerName(String),
}
impl std::fmt::Display for TlsFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            Self::Verifier(error) => crate::tr_format!("msg.729dcde117a86739", error = error),
            Self::Versions(error) => crate::tr_format!("msg.15f1f2484309517c", error = error),
            Self::ServerName(name) => crate::tr_format!("msg.4f1e1c04652c2fa8", name),
        };
        f.write_str(&text)
    }
}
impl std::error::Error for TlsFailure {}
use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    client::WebPkiServerVerifier,
    crypto::WebPkiSupportedAlgorithms,
    pki_types::{CertificateDer, ServerName, UnixTime},
    DigitallySignedStruct, SignatureScheme,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::OpenOptions,
    io::{self, Read, Write},
    net::{Shutdown, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Sender, SyncSender},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};
use zeroize::Zeroizing;

const CERTIFICATES: &str = "vnc-certificates.json";
const TRUST_TIMEOUT: Duration = Duration::from_secs(300);

pub enum Trust {
    Once,
    Remember,
    Reject,
}

pub struct Request {
    pub endpoint: String,
    pub fingerprint: String,
    pub previous: Option<String>,
    pub reason: String,
    pub answer: Sender<Trust>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustedCertificate {
    pub key: String,
    pub endpoint: String,
    pub route: Option<String>,
    pub fingerprint: String,
}

#[derive(Serialize, Deserialize)]
struct Pin {
    endpoint: String,
    fingerprint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    route: Option<String>,
}

fn normalize_endpoint(endpoint: &str) -> String {
    endpoint.trim().to_ascii_lowercase()
}

fn split_pin_key(key: &str) -> (String, Option<String>) {
    let normalized = normalize_endpoint(key);
    match normalized.split_once('#') {
        Some((base, route)) if !route.trim().is_empty() => {
            (base.to_owned(), Some(route.trim().to_owned()))
        }
        Some((base, _)) => (base.to_owned(), None),
        None => (normalized, None),
    }
}

pub(crate) fn pin_key(
    host: &str,
    port: u16,
    ssh: Option<&crate::session::Session>,
) -> String {
    let server_name = host
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(host);
    let base = if server_name.contains(':') {
        format!("[{server_name}]:{port}")
    } else {
        format!("{server_name}:{port}")
    };
    if let Some(ssh) = ssh {
        let route = serde_json::to_vec(&(
            "vnc-ssh",
            crate::vault::profile_key(ssh),
            &ssh.jump,
            &ssh.file_proxy,
        ))
        .unwrap_or_default();
        format!("{base}#ssh:{:x}", Sha256::digest(route))
    } else {
        base
    }
}

pub fn list_trusted_certs() -> Result<Vec<TrustedCertificate>> {
    let pins: Vec<Pin> = crate::storage::load(CERTIFICATES)?;
    Ok(pins
        .into_iter()
        .map(|pin| {
            let key = normalize_endpoint(&pin.endpoint);
            let (endpoint, parsed_route) = split_pin_key(&key);
            TrustedCertificate {
                key,
                endpoint,
                route: pin.route.filter(|r| !r.trim().is_empty()).or(parsed_route),
                fingerprint: pin.fingerprint,
            }
        })
        .collect())
}

pub fn revoke_trusted_cert(exact_key: &str) -> Result<bool> {
    let target = normalize_endpoint(exact_key);
    if target.is_empty() {
        return Ok(false);
    }
    let lock_path = crate::storage::path("vnc-certificates.lock")?;
    std::fs::create_dir_all(
        lock_path
            .parent()
            .context(crate::rfb::RfbText("msg.63e2d4693277bbdb"))?,
    )?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)?;
    crate::storage::lock_exclusive_with_timeout(&lock, Duration::from_secs(2))?;
    let mut pins: Vec<Pin> = crate::storage::load(CERTIFICATES)?;
    let before = pins.len();
    pins.retain(|pin| normalize_endpoint(&pin.endpoint) != target);
    if pins.len() == before {
        return Ok(false);
    }
    crate::storage::save(CERTIFICATES, &pins)?;
    Ok(true)
}

pub fn pinned(endpoint: &str) -> Result<Option<String>> {
    let target = normalize_endpoint(endpoint);
    let pins: Vec<Pin> = crate::storage::load(CERTIFICATES)?;
    Ok(pins
        .into_iter()
        .find(|pin| normalize_endpoint(&pin.endpoint) == target)
        .map(|pin| pin.fingerprint))
}



fn remember_with_route(endpoint: &str, fingerprint: &str, route: Option<&str>) -> Result<()> {
    let lock_path = crate::storage::path("vnc-certificates.lock")?;
    std::fs::create_dir_all(
        lock_path
            .parent()
            .context(crate::rfb::RfbText("msg.63e2d4693277bbdb"))?,
    )?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)?;
    crate::storage::lock_exclusive_with_timeout(&lock, Duration::from_secs(2))?;
    let normalized = normalize_endpoint(endpoint);
    let mut pins: Vec<Pin> = crate::storage::load(CERTIFICATES)?;
    pins.retain(|pin| normalize_endpoint(&pin.endpoint) != normalized);
    pins.push(Pin {
        endpoint: normalized,
        fingerprint: fingerprint.into(),
        route: route
            .map(str::trim)
            .filter(|r| !r.is_empty())
            .map(str::to_owned),
    });
    crate::storage::save(CERTIFICATES, &pins)
}

#[derive(Clone)]
pub struct Setup {
    pub server_name: String,
    pub endpoint: String,
    pub pin_key: String,
    pub requests: SyncSender<Request>,
}

pub struct Tunnel {
    pub client: TcpStream,
}

struct Verifier {
    inner: Arc<WebPkiServerVerifier>,
    algorithms: WebPkiSupportedAlgorithms,
    endpoint: String,
    pin_key: String,
    previous: Option<String>,
    requests: SyncSender<Request>,
    stop: Arc<AtomicBool>,
    seen: Mutex<Option<String>>,
}

impl std::fmt::Debug for Verifier {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("VncTlsVerifier")
    }
}

fn fingerprint(certificate: &CertificateDer<'_>) -> String {
    format!("SHA256:{:x}", Sha256::digest(certificate.as_ref()))
}

fn certificate_within_validity(der: &[u8], now: UnixTime) -> bool {
    use x509_cert::{der::Decode as _, Certificate};
    let Ok(cert) = Certificate::from_der(der) else {
        return false;
    };
    let validity = cert.tbs_certificate().validity();
    let now = Duration::from_secs(now.as_secs());
    now >= validity.not_before.to_unix_duration() && now <= validity.not_after.to_unix_duration()
}

fn wait_for_trust(
    receive: &mpsc::Receiver<Trust>,
    stop: &AtomicBool,
    timeout: Duration,
) -> Option<Trust> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if stop.load(Ordering::Acquire) {
            return None;
        }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return None;
        }
        match receive.recv_timeout(remaining.min(Duration::from_millis(200))) {
            Ok(decision) => return Some(decision),
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
        }
    }
}

fn save_error(error: anyhow::Error) -> rustls::Error {
    rustls::Error::General(crate::tr_format!("msg.ab786c9b4c2ce2eb", error = error))
}

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let fingerprint = fingerprint(end_entity);
        *self
            .seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(fingerprint.clone());
        if self.previous.as_deref() == Some(fingerprint.as_str())
            && certificate_within_validity(end_entity.as_ref(), now)
        {
            return Ok(ServerCertVerified::assertion());
        }
        match self.inner.verify_server_cert(
            end_entity,
            intermediates,
            server_name,
            ocsp_response,
            now,
        ) {
            Ok(verified) => Ok(verified),
            Err(error) => {
                let (answer, receive) = mpsc::channel();
                let reason = format!("{error:?}");
                if self
                    .requests
                    .try_send(Request {
                        endpoint: self.endpoint.clone(),
                        fingerprint: fingerprint.clone(),
                        previous: self.previous.clone(),
                        reason,
                        answer,
                    })
                    .is_err()
                {
                    return Err(error);
                }
                match wait_for_trust(&receive, &self.stop, TRUST_TIMEOUT) {
                    Some(Trust::Once) => Ok(ServerCertVerified::assertion()),
                    Some(Trust::Remember) => {
                        let route = self
                            .pin_key
                            .contains("#ssh:")
                            .then(|| self.endpoint.as_str());
                        remember_with_route(&self.pin_key, &fingerprint, route)
                            .map_err(save_error)?;
                        Ok(ServerCertVerified::assertion())
                    }
                    _ => Err(error),
                }
            }
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, certificate, signature, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, certificate, signature, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

fn pending(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

pub fn connect<F>(
    mut socket: TcpStream,
    setup: Setup,
    stop: Arc<AtomicBool>,
    diagnostics: F,
) -> Result<Tunnel>
where
    F: Fn(String) + Send + 'static,
{
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut roots = rustls::RootCertStore::empty();
    let native = rustls_native_certs::load_native_certs();
    roots.add_parsable_certificates(native.certs);
    if roots.is_empty() {
        bail!(crate::rfb::RfbText("msg.06633cab6063238c"));
    }
    let inner = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone())
        .build()
        .map_err(|error| anyhow::anyhow!(TlsFailure::Verifier(error.to_string())))?;
    let previous = pinned(&setup.pin_key)?;
    let verifier = Arc::new(Verifier {
        inner,
        algorithms: provider.signature_verification_algorithms,
        endpoint: setup.endpoint.clone(),
        pin_key: setup.pin_key.clone(),
        previous,
        requests: setup.requests.clone(),
        stop: stop.clone(),
        seen: Mutex::new(None),
    });
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| anyhow::anyhow!(TlsFailure::Versions(error.to_string())))?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    let name = ServerName::try_from(setup.server_name.clone())
        .with_context(|| TlsFailure::ServerName(setup.server_name.clone()))?;
    let mut connection = rustls::ClientConnection::new(Arc::new(config), name)
        .context(crate::rfb::RfbText("msg.589ced318fd5a0ab"))?;
    let _ = quasar_base::net_keepalive::configure_persistent_socket(
        &socket,
        quasar_base::net_keepalive::DEFAULT_KEEPALIVE_SECS,
    );
    socket.set_read_timeout(Some(Duration::from_secs(20)))?;
    socket.set_write_timeout(Some(Duration::from_secs(20)))?;
    while connection.is_handshaking() {
        if stop.load(Ordering::Relaxed) {
            bail!(crate::rfb::RfbText("msg.efdfb28539c04e04"));
        }
        match connection.complete_io(&mut socket) {
            Ok((0, 0)) => bail!(crate::rfb::RfbText("msg.cd00c5426fa62886")),
            Ok(_) => {}
            Err(error) => return Err(error).context(crate::rfb::RfbText("msg.fb2dd06df553f25d")),
        }
    }
    socket.set_read_timeout(None)?;
    socket.set_write_timeout(None)?;
    socket.set_nonblocking(true)?;
    let (client, relay) = crate::sftp::jump::socket_pair()?;
    let _ = client.set_nodelay(true);
    let _ = relay.set_nodelay(true);
    thread::Builder::new()
        .name("vnc-tls".into())
        .spawn(move || {
            pump(connection, socket, relay, stop, diagnostics);
        })
        .context(crate::rfb::RfbText("msg.8f60081841beb100"))?;
    Ok(Tunnel { client })
}

fn drain_tls_reader(
    connection: &mut rustls::ClientConnection,
    outgoing: &mut Vec<u8>,
    progress: &mut bool,
    tls_closed: &mut bool,
) {
    let mut buffer = [0u8; 64 * 1024];
    loop {
        match connection.reader().read(&mut buffer) {
            Ok(0) => {
                *tls_closed = true;
                break;
            }
            Ok(count) => {
                outgoing.extend_from_slice(&buffer[..count]);
                *progress = true;
            }
            Err(error) if pending(&error) => break,
            Err(_) => {
                *tls_closed = true;
                break;
            }
        }
    }
}

#[cfg(windows)]
fn wait_for_io(
    socket: &TcpStream,
    socket_read: bool,
    socket_write: bool,
    relay: &TcpStream,
    relay_read: bool,
    relay_write: bool,
    timeout_ms: i32,
) {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{
        WSAPoll, POLLRDNORM, POLLWRNORM, SOCKET, WSAPOLLFD,
    };

    let mut fds = [
        WSAPOLLFD {
            fd: 0,
            events: 0,
            revents: 0,
        },
        WSAPOLLFD {
            fd: 0,
            events: 0,
            revents: 0,
        },
    ];
    let mut count = 0u32;
    let sock_events = (if socket_read { POLLRDNORM } else { 0 })
        | (if socket_write { POLLWRNORM } else { 0 });
    if sock_events != 0 {
        fds[count as usize] = WSAPOLLFD {
            fd: socket.as_raw_socket() as SOCKET,
            events: sock_events,
            revents: 0,
        };
        count += 1;
    }
    let relay_events = (if relay_read { POLLRDNORM } else { 0 })
        | (if relay_write { POLLWRNORM } else { 0 });
    if relay_events != 0 {
        fds[count as usize] = WSAPOLLFD {
            fd: relay.as_raw_socket() as SOCKET,
            events: relay_events,
            revents: 0,
        };
        count += 1;
    }
    if count == 0 {
        thread::sleep(Duration::from_millis(timeout_ms.max(1) as u64));
        return;
    }
    // SAFETY: `fds` contains `count` (1 or 2) initialized `WSAPOLLFD` entries referencing live sockets owned by `socket` and `relay`.
    let rc = unsafe { WSAPoll(fds.as_mut_ptr(), count, timeout_ms) };
    if rc < 0 {
        thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(unix)]
fn wait_for_io(
    socket: &TcpStream,
    socket_read: bool,
    socket_write: bool,
    relay: &TcpStream,
    relay_read: bool,
    relay_write: bool,
    timeout_ms: i32,
) {
    use std::os::unix::io::AsRawFd;

    let mut fds = [
        libc::pollfd {
            fd: -1,
            events: 0,
            revents: 0,
        },
        libc::pollfd {
            fd: -1,
            events: 0,
            revents: 0,
        },
    ];
    let mut count: libc::nfds_t = 0;
    let sock_events = (if socket_read { libc::POLLIN } else { 0 })
        | (if socket_write { libc::POLLOUT } else { 0 });
    if sock_events != 0 {
        fds[count as usize] = libc::pollfd {
            fd: socket.as_raw_fd(),
            events: sock_events,
            revents: 0,
        };
        count += 1;
    }
    let relay_events = (if relay_read { libc::POLLIN } else { 0 })
        | (if relay_write { libc::POLLOUT } else { 0 });
    if relay_events != 0 {
        fds[count as usize] = libc::pollfd {
            fd: relay.as_raw_fd(),
            events: relay_events,
            revents: 0,
        };
        count += 1;
    }
    if count == 0 {
        thread::sleep(Duration::from_millis(timeout_ms.max(1) as u64));
        return;
    }
    // SAFETY: `fds` contains `count` (1 or 2) initialized `libc::pollfd` entries referencing live file descriptors owned by `socket` and `relay`.
    let rc = unsafe { libc::poll(fds.as_mut_ptr(), count, timeout_ms) };
    if rc < 0 {
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::Interrupted {
            thread::sleep(Duration::from_millis(10));
        }
    }
}

#[cfg(not(any(windows, unix)))]
fn wait_for_io(
    _socket: &TcpStream,
    _socket_read: bool,
    _socket_write: bool,
    _relay: &TcpStream,
    _relay_read: bool,
    _relay_write: bool,
    timeout_ms: i32,
) {
    thread::sleep(Duration::from_millis(timeout_ms.clamp(1, 20) as u64));
}

fn pump<F: Fn(String)>(
    mut connection: rustls::ClientConnection,
    mut socket: TcpStream,
    mut relay: TcpStream,
    stop: Arc<AtomicBool>,
    diagnostics: F,
) {
    let mut outgoing = Zeroizing::new(Vec::<u8>::new());
    let mut outgoing_position = 0usize;
    let mut incoming = Zeroizing::new(Vec::<u8>::new());
    let mut tls_closed = false;
    let mut relay_closed = false;
    while !stop.load(Ordering::Relaxed) && !tls_closed && !relay_closed {
        let mut progress = false;
        if outgoing.is_empty() {
            drain_tls_reader(&mut connection, &mut outgoing, &mut progress, &mut tls_closed);
        }
        if outgoing_position < outgoing.len() {
            match relay.write(&outgoing[outgoing_position..]) {
                Ok(0) => relay_closed = true,
                Ok(count) => {
                    outgoing_position += count;
                    progress = true;
                }
                Err(error) if pending(&error) => {}
                Err(_) => relay_closed = true,
            }
            if outgoing_position == outgoing.len() {
                outgoing.clear();
                outgoing_position = 0;
            }
        }
        if outgoing.is_empty() && !tls_closed && !relay_closed {
            match connection.read_tls(&mut socket) {
                Ok(0) => tls_closed = true,
                Ok(_) => {
                    progress = true;
                    if let Err(error) = connection.process_new_packets() {
                        diagnostics(format!("TLS VNC: {error}"));
                        tls_closed = true;
                        break;
                    }
                    drain_tls_reader(&mut connection, &mut outgoing, &mut progress, &mut tls_closed);
                }
                Err(error) if pending(&error) => {}
                Err(error) => {
                    diagnostics(format!("TLS VNC: {error}"));
                    tls_closed = true;
                    break;
                }
            }
            if outgoing_position < outgoing.len() {
                match relay.write(&outgoing[outgoing_position..]) {
                    Ok(0) => relay_closed = true,
                    Ok(count) => {
                        outgoing_position += count;
                        progress = true;
                    }
                    Err(error) if pending(&error) => {}
                    Err(_) => relay_closed = true,
                }
                if outgoing_position == outgoing.len() {
                    outgoing.clear();
                    outgoing_position = 0;
                }
            }
        }
        if !tls_closed && !relay_closed {
            if incoming.is_empty() {
                let mut buffer = [0u8; 64 * 1024];
                match relay.read(&mut buffer) {
                    Ok(0) => relay_closed = true,
                    Ok(count) => {
                        incoming.extend_from_slice(&buffer[..count]);
                        progress = true;
                    }
                    Err(error) if pending(&error) => {}
                    Err(_) => relay_closed = true,
                }
            }
            if !incoming.is_empty() {
                match connection.writer().write(&incoming) {
                    Ok(0) => {}
                    Ok(count) => {
                        incoming.drain(..count);
                        progress = true;
                    }
                    Err(error) if pending(&error) => {}
                    Err(_) => tls_closed = true,
                }
            }
            while connection.wants_write() {
                match connection.write_tls(&mut socket) {
                    Ok(0) => {
                        tls_closed = true;
                        break;
                    }
                    Ok(_) => progress = true,
                    Err(error) if pending(&error) => break,
                    Err(_) => {
                        tls_closed = true;
                        break;
                    }
                }
            }
        }
        if !progress && !tls_closed && !relay_closed {
            wait_for_io(
                &socket,
                outgoing.is_empty(),
                connection.wants_write(),
                &relay,
                incoming.is_empty(),
                outgoing_position < outgoing.len(),
                100,
            );
        }
    }
    let drain_deadline = std::time::Instant::now() + Duration::from_secs(5);
    while outgoing_position < outgoing.len()
        && !relay_closed
        && !stop.load(Ordering::Relaxed)
        && std::time::Instant::now() < drain_deadline
    {
        match relay.write(&outgoing[outgoing_position..]) {
            Ok(0) => break,
            Ok(count) => outgoing_position += count,
            Err(error) if pending(&error) => {
                wait_for_io(&socket, false, false, &relay, false, true, 50);
            }
            Err(_) => break,
        }
    }
    if !tls_closed {
        connection.send_close_notify();
        while connection.wants_write() {
            if connection.write_tls(&mut socket).is_err() {
                break;
            }
        }
    }
    let _ = relay.shutdown(Shutdown::Both);
    let _ = socket.shutdown(Shutdown::Both);
}


