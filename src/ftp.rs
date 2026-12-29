use crate::transfer_stage::{self as stage, Checkpoint, Slot, Stamp};
use anyhow::{bail, Context, Result};
use rustls::{
    client::{
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
        ClientSessionStore, Resumption, Tls12ClientSessionValue, Tls13ClientSessionValue,
        WebPkiServerVerifier,
    },
    crypto::WebPkiSupportedAlgorithms,
    pki_types::{CertificateDer, ServerName, UnixTime},
    ClientConfig, ClientConnection, DigitallySignedStruct, NamedGroup, RootCertStore,
    SignatureScheme, StreamOwned,
};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    fs::{self, File},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write},
    net::{IpAddr, Shutdown, TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender, SyncSender},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Security {
    Plain,
    #[default]
    Explicit,
    Implicit,
}

impl Security {
    pub fn port(self) -> u16 {
        if self == Self::Implicit {
            990
        } else {
            21
        }
    }
}

#[derive(Clone)]
pub struct Entry {
    pub name: String,
    pub directory: Option<bool>,
    pub size: Option<u64>,
}

pub enum Action {
    List(Option<String>),
    Cwd(String),
    Download {
        remote: String,
        local: PathBuf,
        directory: bool,
        overwrite: bool,
        resume: bool,
    },
    DownloadText {
        remote: String,
        local: PathBuf,
    },
    WriteText {
        local: PathBuf,
        remote: String,
    },
    Upload {
        local: PathBuf,
        remote: String,
        directory: bool,
        overwrite: bool,
        resume: bool,
    },
    Mkdir(String),
    Remove {
        name: String,
        directory: bool,
    },
    Rename {
        from: String,
        to: String,
    },
    RenamePath {
        from: String,
        to: String,
    },
    Size(String),
    Stat(String),
}

pub enum Event {
    Trust {
        host: String,
        fingerprint: String,
        previous_fingerprint: Option<String>,
        answer: Sender<crate::sftp::Trust>,
    },
    Ready,
    Home(String),
    Listed(String, Vec<Entry>),
    Size(Option<u64>),
    Stat {
        size: Option<u64>,
        mtime: Option<String>,
    },
    Progress(u64),
    Item(String),
    Finished,
    Failed(String),
    FailureDetail(Arc<anyhow::Error>),
    NoticeDetail {
        kind: crate::sftp::NoticeKind,
        error: Arc<anyhow::Error>,
        original: String,
    },
    Notice(String),
    Diagnostic(String),
    Closed,
}

fn sanitize_reply_text(line: &str) -> String {
    let cleaned: String = line
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.len() <= 256 {
        trimmed.to_owned()
    } else {
        let mut end = 256;
        while !trimmed.is_char_boundary(end) {
            end -= 1;
        }
        trimmed[..end].to_owned()
    }
}

fn append_reply_text(mut base: String, text: &str) -> String {
    if !text.is_empty() {
        base.push_str(": ");
        base.push_str(text);
    }
    base
}

#[derive(Debug)]
enum FtpDetail {
    Reply(u16, String),
    AuthTlsRejected(u16, String),
    UserRejected(u16, String),
    ProtocolReply(u16, String),
    Passive(u16, String),
    Active(u16, String),
    UnsupportedLocal(String),
    UnsupportedRemote(String),
    UnknownType(String),
    Redirected(String),
    Size(u16, String),
    Modified(u16, String),
    Upload(String),
}
impl std::fmt::Display for FtpDetail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let message = match self {
            Self::Reply(code, text)
            | Self::AuthTlsRejected(code, text)
            | Self::UserRejected(code, text)
            | Self::ProtocolReply(code, text) => {
                append_reply_text(crate::tr_format!("msg.c01b42ce3a6524f6", code), text)
            }
            Self::Passive(code, text) => {
                append_reply_text(crate::tr_format!("msg.ecabf375256a4c8c", code), text)
            }
            Self::Active(code, text) => {
                append_reply_text(crate::tr_format!("msg.2087236fd5ef5c6f", code = code), text)
            }
            Self::UnsupportedLocal(path) => crate::tr_format!("msg.aae0f4fdb0db9178", path),
            Self::UnsupportedRemote(name) => crate::tr_format!("msg.11daf88f3015422d", name),
            Self::UnknownType(name) => crate::tr_format!("msg.d647356c4b792d87", name),
            Self::Redirected(expected) => {
                crate::tr_format!("msg.4ace8364817ed005", expected = expected)
            }
            Self::Size(code, text) => {
                append_reply_text(crate::tr_format!("msg.27fce6a40d328657", code = code), text)
            }
            Self::Modified(code, text) => {
                append_reply_text(crate::tr_format!("msg.5c00957474422807", code = code), text)
            }
            Self::Upload(name) => crate::tr_format!("msg.31dcc3dafbd1cd9d", name = name),
        };
        f.write_str(&message)
    }
}
impl std::error::Error for FtpDetail {}

pub(crate) fn is_auth_failure(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        matches!(
            cause.downcast_ref::<FtpDetail>(),
            Some(FtpDetail::Reply(530 | 430, _))
        )
    })
}

pub(crate) fn is_auth_tls_rejected(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        matches!(
            cause.downcast_ref::<FtpDetail>(),
            Some(FtpDetail::AuthTlsRejected(_, _))
        )
    })
}

pub(crate) fn reply_detail(error: &anyhow::Error) -> Option<(u16, &str)> {
    error.chain().find_map(|cause| match cause.downcast_ref::<FtpDetail>() {
        Some(
            FtpDetail::Reply(code, text)
            | FtpDetail::AuthTlsRejected(code, text)
            | FtpDetail::UserRejected(code, text)
            | FtpDetail::ProtocolReply(code, text),
        ) => Some((*code, text.as_str())),
        _ => None,
    })
}

pub(crate) fn is_rename_unsupported(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        matches!(
            cause.downcast_ref::<FtpDetail>(),
            Some(FtpDetail::Reply(550 | 553, _))
        )
    })
}

pub(crate) fn is_reconnectable_error(error: &anyhow::Error) -> bool {
    if is_auth_failure(error) || is_auth_tls_rejected(error) {
        return false;
    }
    error.chain().any(|cause| {
        if let Some(detail) = cause.downcast_ref::<FtpDetail>() {
            return matches!(
                detail,
                FtpDetail::Reply(421, _)
                    | FtpDetail::ProtocolReply(421, _)
                    | FtpDetail::Passive(421, _)
                    | FtpDetail::Active(421, _)
                    | FtpDetail::Size(421, _)
                    | FtpDetail::Modified(421, _)
            );
        }
        if let Some(io_err) = cause.downcast_ref::<io::Error>() {
            return matches!(
                io_err.kind(),
                io::ErrorKind::UnexpectedEof
                    | io::ErrorKind::ConnectionReset
                    | io::ErrorKind::BrokenPipe
                    | io::ErrorKind::ConnectionAborted
                    | io::ErrorKind::NotConnected
                    | io::ErrorKind::TimedOut
            );
        }
        if let Some(loc) = cause.downcast_ref::<crate::file_ops::LocalizedFileError>() {
            return matches!(
                loc.0,
                "msg.8d389fb153a3682e" | "msg.646f87b15b1efb05" | "msg.ef9384b14aef0509"
            );
        }
        false
    })
}

pub(crate) fn is_anonymous_user(user: &str) -> bool {
    let trimmed = user.trim();
    trimmed.eq_ignore_ascii_case("anonymous") || trimmed.eq_ignore_ascii_case("ftp")
}

pub struct Connection {
    pub requests: SyncSender<Action>,
    pub events: Receiver<Event>,
    stop: Arc<AtomicBool>,
    closed: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
    sockets: Arc<Mutex<Sockets>>,
    worker: Option<thread::JoinHandle<()>>,
}

#[derive(Default)]
struct Sockets {
    control: Option<TcpStream>,
    data: Option<TcpStream>,
}

#[cfg_attr(not(test), allow(dead_code))]
impl Connection {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn start(
        host: String,
        port: u16,
        user: String,
        password: Zeroizing<String>,
        security: Security,
        active: bool,
    ) -> Self {
        Self::start_with_keepalive(host, port, user, password, security, active, 60)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn start_with_keepalive(
        host: String,
        port: u16,
        user: String,
        password: Zeroizing<String>,
        security: Security,
        active: bool,
        keepalive_secs: u16,
    ) -> Self {
        Self::start_internal(host, port, user, password, security, active, keepalive_secs, true)
    }

    pub(crate) fn start_for_adapter(
        host: String,
        port: u16,
        user: String,
        password: Zeroizing<String>,
        security: Security,
        active: bool,
        keepalive_secs: u16,
    ) -> Self {
        Self::start_internal(host, port, user, password, security, active, keepalive_secs, false)
    }

    #[allow(clippy::too_many_arguments)]
    fn start_internal(
        host: String,
        port: u16,
        user: String,
        password: Zeroizing<String>,
        security: Security,
        active: bool,
        keepalive_secs: u16,
        initial_list: bool,
    ) -> Self {
        let (requests, receive) = mpsc::sync_channel(1);
        let (send, events) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let closed = Arc::new(AtomicBool::new(false));
        let cancel = Arc::new(AtomicBool::new(false));
        let sockets = Arc::new(Mutex::new(Sockets::default()));
        let worker_stop = stop.clone();
        let worker_closed = closed.clone();
        let worker_cancel = cancel.clone();
        let worker_sockets = sockets.clone();
        let keepalive = if keepalive_secs > 0 {
            Some(Duration::from_secs(keepalive_secs as u64))
        } else {
            None
        };
        let allow_ftp = crate::enterprise_policy::current().allow_ftp;
        let worker = thread::spawn(move || {
            let run = || -> Result<()> {
                if !allow_ftp || !crate::enterprise_policy::current().allow_ftp {
                    bail!(crate::file_ops::LocalizedFileError("msg.596ebff47c93b467"));
                }
                let mut ftp = Client::connect_with_trust(
                    &host,
                    port,
                    &user,
                    &password,
                    security,
                    active,
                    &worker_stop,
                    &worker_cancel,
                    &worker_sockets,
                    Some((send.clone(), worker_stop.clone())),
                )?;
                drop(password);
                send.send(Event::Ready)?;
                if initial_list {
                    match ftp.list() {
                        Ok((cwd, entries)) => send.send(Event::Listed(cwd, entries))?,
                        Err(error) => {
                            let error = Arc::new(error);
                            send.send(Event::FailureDetail(error.clone()))?;
                            send.send(Event::Failed(crate::connection_errors::describe(
                                "FTP",
                                &format!("{error:#}"),
                            )))?;
                        }
                    }
                } else {
                    let home = ftp.current_directory()?;
                    send.send(Event::Home(home))?;
                }
                let mut last_activity = Instant::now();
                while !worker_stop.load(Ordering::Relaxed) {
                    if ftp.unsynchronized {
                        break;
                    }
                    let action = match receive.recv_timeout(Duration::from_millis(200)) {
                        Ok(action) => action,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            if let Some(interval) = keepalive {
                                if last_activity.elapsed() >= interval {
                                    match ftp.noop() {
                                        Ok(()) if !ftp.unsynchronized => {
                                            last_activity = Instant::now();
                                        }
                                        Ok(()) => {
                                            if !worker_stop.load(Ordering::Relaxed) {
                                                bail!(crate::file_ops::LocalizedFileError(
                                                    "msg.8d389fb153a3682e"
                                                ));
                                            }
                                            break;
                                        }
                                        Err(error) => {
                                            if !worker_stop.load(Ordering::Relaxed) {
                                                return Err(error);
                                            }
                                            break;
                                        }
                                    }
                                }
                            }
                            continue;
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    };
                    let result = ftp.execute(action, &send);
                    last_activity = Instant::now();
                    worker_cancel.store(false, Ordering::Release);
                    let event = match result {
                        Ok(()) => Event::Finished,
                        Err(error) => {
                            let error = Arc::new(error);
                            send.send(Event::FailureDetail(error.clone()))?;
                            Event::Failed(crate::connection_errors::describe(
                                "FTP",
                                &format!("{error:#}"),
                            ))
                        }
                    };
                    send.send(event)?;
                    if ftp.unsynchronized {
                        break;
                    }
                }
                Ok(())
            };
            if let Err(error) = run() {
                if !worker_stop.load(Ordering::Relaxed) {
                    let error = Arc::new(error);
                    let _ = send.send(Event::FailureDetail(error.clone()));
                    let _ = send.send(Event::Failed(crate::connection_errors::describe(
                        "FTP",
                        &format!("{error:#}"),
                    )));
                }
            }
            worker_closed.store(true, Ordering::Release);
            let _ = send.send(Event::Closed);
        });
        Self {
            requests,
            events,
            stop,
            closed,
            cancel,
            sockets,
            worker: Some(worker),
        }
    }

    pub(crate) fn clear_cancel(&self) {
        self.cancel.store(false, Ordering::Release);
    }

    pub(crate) fn cancel_current(&self) {
        self.cancel.store(true, Ordering::Release);
        let sockets = self
            .sockets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(data) = &sockets.data {
            let _ = data.shutdown(Shutdown::Both);
        }
    }

    pub(crate) fn abort_connection(&self) {
        self.cancel.store(true, Ordering::Release);
        self.stop.store(true, Ordering::Release);
        let sockets = self
            .sockets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for socket in [&sockets.control, &sockets.data].into_iter().flatten() {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }

    pub(crate) fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire) || self.closed.load(Ordering::Acquire)
    }

    pub(crate) fn shutdown_and_wait(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        {
            let sockets = self
                .sockets
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for socket in [&sockets.control, &sockets.data].into_iter().flatten() {
                let _ = socket.shutdown(Shutdown::Both);
            }
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let sockets = self
            .sockets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for socket in [&sockets.control, &sockets.data].into_iter().flatten() {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }
}

struct Reply {
    code: u16,
    line: String,
    lines: Vec<String>,
}

impl Reply {
    fn require(self, codes: &[u16]) -> Result<Self> {
        if codes.contains(&self.code) {
            Ok(self)
        } else {
            bail!(FtpDetail::Reply(self.code, sanitize_reply_text(&self.line)));
        }
    }
}

const FTPS_CERTIFICATES: &str = "ftps-certificates.json";
const FTPS_CERTIFICATES_LOCK: &str = "ftps-certificates.lock";
const FTPS_TRUST_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_FTPS_TLS13_TICKETS: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustedCertificate {
    pub key: String,
    pub endpoint: String,
    pub route: Option<String>,
    pub fingerprint: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct FtpsPin {
    endpoint: String,
    fingerprint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    route: Option<String>,
}

fn normalize_ftps_key(key: &str) -> String {
    key.trim().to_ascii_lowercase()
}

fn split_ftps_pin_key(key: &str) -> (String, Option<String>) {
    let normalized = normalize_ftps_key(key);
    match normalized.split_once('#') {
        Some((base, route)) if !route.trim().is_empty() => {
            (base.to_owned(), Some(route.trim().to_owned()))
        }
        Some((base, _)) => (base.to_owned(), None),
        None => (normalized, None),
    }
}

fn ftps_proxy_route_tag(proxy: Option<&crate::network_proxy::Route>) -> Option<String> {
    let route = proxy?;
    if !route.enabled || route.host.trim().is_empty() || route.port == 0 {
        return None;
    }
    let kind = match route.kind {
        crate::network_proxy::Kind::Http => "http",
        crate::network_proxy::Kind::Socks4 => "socks4",
        crate::network_proxy::Kind::Socks5 => "socks5",
    };
    Some(format!("proxy:{kind}:{}", ftps_pin_key(&route.host, route.port)))
}

pub(crate) fn ftps_pin_key(host: &str, port: u16) -> String {
    let server_name = host
        .trim()
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(host.trim())
        .to_ascii_lowercase();
    if server_name.contains(':') {
        format!("[{server_name}]:{port}")
    } else {
        format!("{server_name}:{port}")
    }
}

pub(crate) fn ftps_pin_key_for_route(
    host: &str,
    port: u16,
    proxy: Option<&crate::network_proxy::Route>,
) -> String {
    let base = ftps_pin_key(host, port);
    match ftps_proxy_route_tag(proxy) {
        Some(tag) => format!("{base}#{tag}"),
        None => base,
    }
}

pub fn list_trusted_certs() -> Result<Vec<TrustedCertificate>> {
    let pins: Vec<FtpsPin> = crate::storage::load(FTPS_CERTIFICATES)?;
    Ok(pins
        .into_iter()
        .map(|pin| {
            let key = normalize_ftps_key(&pin.endpoint);
            let (endpoint, parsed_route) = split_ftps_pin_key(&key);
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
    let target = normalize_ftps_key(exact_key);
    if target.is_empty() {
        return Ok(false);
    }
    let lock_path = crate::storage::path(FTPS_CERTIFICATES_LOCK)?;
    fs::create_dir_all(
        lock_path
            .parent()
            .context(crate::file_ops::LocalizedFileError("msg.099324a086f31214"))?,
    )?;
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)?;
    crate::storage::lock_exclusive_with_timeout(&lock, Duration::from_secs(2))?;
    let mut pins: Vec<FtpsPin> = crate::storage::load(FTPS_CERTIFICATES)?;
    let before = pins.len();
    pins.retain(|pin| normalize_ftps_key(&pin.endpoint) != target);
    if pins.len() == before {
        return Ok(false);
    }
    crate::storage::save(FTPS_CERTIFICATES, &pins)?;
    Ok(true)
}

fn ftps_fingerprint(certificate: &CertificateDer<'_>) -> String {
    format!("SHA256:{:x}", Sha256::digest(certificate.as_ref()))
}

fn pinned_ftps_certificate(endpoint: &str) -> Result<Option<String>> {
    let target = normalize_ftps_key(endpoint);
    let pins: Vec<FtpsPin> = crate::storage::load(FTPS_CERTIFICATES)?;
    Ok(pins
        .into_iter()
        .find(|pin| normalize_ftps_key(&pin.endpoint) == target)
        .map(|pin| pin.fingerprint))
}

fn remember_ftps_certificate(endpoint: &str, fingerprint: &str) -> Result<()> {
    let lock_path = crate::storage::path(FTPS_CERTIFICATES_LOCK)?;
    fs::create_dir_all(
        lock_path
            .parent()
            .context(crate::file_ops::LocalizedFileError("msg.099324a086f31214"))?,
    )?;
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)?;
    crate::storage::lock_exclusive_with_timeout(&lock, Duration::from_secs(2))?;
    let normalized = normalize_ftps_key(endpoint);
    let (_, route) = split_ftps_pin_key(&normalized);
    let mut pins: Vec<FtpsPin> = crate::storage::load(FTPS_CERTIFICATES)?;
    pins.retain(|pin| normalize_ftps_key(&pin.endpoint) != normalized);
    pins.push(FtpsPin {
        endpoint: normalized,
        fingerprint: fingerprint.into(),
        route,
    });
    crate::storage::save(FTPS_CERTIFICATES, &pins)
}

struct FtpsCertInfo {
    subject: String,
    issuer: String,
    san: String,
    valid_from: String,
    valid_to: String,
    within_validity: bool,
}

fn inspect_ftps_certificate(der: &[u8], now: UnixTime) -> Option<FtpsCertInfo> {
    use x509_cert::{
        der::Decode as _,
        ext::pkix::{name::GeneralName, SubjectAltName},
        Certificate,
    };
    let cert = Certificate::from_der(der).ok()?;
    let tbs = cert.tbs_certificate();
    let validity = tbs.validity();
    let san = tbs
        .get_extension::<SubjectAltName>()
        .ok()
        .flatten()
        .map(|(_, san)| {
            san.0
                .into_iter()
                .filter_map(|name| match name {
                    GeneralName::DnsName(name) => Some(name.to_string()),
                    GeneralName::IpAddress(address) => match address.as_bytes() {
                        bytes if bytes.len() == 4 => <[u8; 4]>::try_from(bytes)
                            .ok()
                            .map(|ip| std::net::Ipv4Addr::from(ip).to_string()),
                        bytes if bytes.len() == 16 => <[u8; 16]>::try_from(bytes)
                            .ok()
                            .map(|ip| std::net::Ipv6Addr::from(ip).to_string()),
                        _ => None,
                    },
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    let now_dur = Duration::from_secs(now.as_secs());
    let within_validity = now_dur >= validity.not_before.to_unix_duration()
        && now_dur <= validity.not_after.to_unix_duration();
    Some(FtpsCertInfo {
        subject: tbs.subject().to_string(),
        issuer: tbs.issuer().to_string(),
        san,
        valid_from: validity.not_before.to_string(),
        valid_to: validity.not_after.to_string(),
        within_validity,
    })
}

fn format_ftps_trust_details(
    fingerprint: &str,
    info: Option<&FtpsCertInfo>,
    reason: &str,
) -> String {
    let mut lines = vec![fingerprint.to_owned()];
    if let Some(info) = info {
        if !info.subject.is_empty() {
            lines.push(crate::tr_format!(
                "msg.98156fe8ca63e4d7",
                subject = info.subject
            ));
        }
        if !info.issuer.is_empty() {
            lines.push(crate::tr_format!(
                "msg.a08822a3c9886a07",
                issuer = info.issuer
            ));
        }
        if !info.san.is_empty() {
            lines.push(format!("SAN · {}", info.san));
        }
        lines.push(crate::tr_format!(
            "msg.76cca24cfb8f9268",
            from = info.valid_from,
            to = info.valid_to
        ));
    }
    if !reason.is_empty() {
        lines.push(reason.to_owned());
    }
    lines.join("\n")
}

fn wait_for_ftps_trust(
    receive: &mpsc::Receiver<crate::sftp::Trust>,
    stop: &AtomicBool,
    timeout: Duration,
) -> Option<crate::sftp::Trust> {
    let deadline = Instant::now() + timeout;
    loop {
        if stop.load(Ordering::Acquire) {
            return None;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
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

fn ftps_save_error(error: anyhow::Error) -> rustls::Error {
    rustls::Error::General(crate::tr_format!(
        "msg.dc1052b1985619e6",
        error = format!("{error:#}")
    ))
}

struct FtpsVerifier {
    inner: Arc<WebPkiServerVerifier>,
    algorithms: WebPkiSupportedAlgorithms,
    display_host: String,
    pin_key: String,
    previous: Option<String>,
    trust_events: Option<(Sender<Event>, Arc<AtomicBool>)>,
    control_leaf: Mutex<Option<(Vec<u8>, String)>>,
}

impl std::fmt::Debug for FtpsVerifier {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("FtpsVerifier")
    }
}

impl ServerCertVerifier for FtpsVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        let fingerprint = ftps_fingerprint(end_entity);
        if let Ok(guard) = self.control_leaf.lock() {
            if let Some((expected_der, expected_fp)) = guard.as_ref() {
                if end_entity.as_ref() == expected_der.as_slice() && fingerprint == *expected_fp {
                    return Ok(ServerCertVerified::assertion());
                }
                return Err(rustls::Error::General(
                    crate::i18n::text("msg.082ae0729da706f8").into(),
                ));
            }
        }
        let info = inspect_ftps_certificate(end_entity.as_ref(), now);
        if self.previous.as_deref() == Some(fingerprint.as_str())
            && info.as_ref().is_some_and(|detail| detail.within_validity)
        {
            if let Ok(mut guard) = self.control_leaf.lock() {
                *guard = Some((end_entity.as_ref().to_vec(), fingerprint));
            }
            return Ok(ServerCertVerified::assertion());
        }
        match self.inner.verify_server_cert(
            end_entity,
            intermediates,
            server_name,
            ocsp_response,
            now,
        ) {
            Ok(verified) => {
                if let Ok(mut guard) = self.control_leaf.lock() {
                    *guard = Some((end_entity.as_ref().to_vec(), fingerprint));
                }
                Ok(verified)
            }
            Err(error) => {
                let Some((events, stop)) = &self.trust_events else {
                    return Err(error);
                };
                let (answer, receive) = mpsc::channel();
                let changed = self
                    .previous
                    .as_deref()
                    .is_some_and(|previous| previous != fingerprint.as_str());
                let expired_pin = self.previous.as_deref() == Some(fingerprint.as_str())
                    && !info.as_ref().is_some_and(|detail| detail.within_validity);
                let reason = if changed {
                    format!("{} ({error})", crate::i18n::text("msg.2c63660a6a136f48"))
                } else if expired_pin {
                    format!("{} ({error})", crate::i18n::text("msg.9b58e9f297e4f227"))
                } else {
                    format!("{error}")
                };
                let display_fingerprint =
                    format_ftps_trust_details(&fingerprint, info.as_ref(), &reason);
                if events
                    .send(Event::Trust {
                        host: self.display_host.clone(),
                        fingerprint: display_fingerprint.clone(),
                        previous_fingerprint: changed.then(|| self.previous.clone()).flatten(),
                        answer,
                    })
                    .is_err()
                {
                    return Err(error);
                }
                match wait_for_ftps_trust(&receive, stop, FTPS_TRUST_TIMEOUT) {
                    Some(crate::sftp::Trust::Once) => {
                        if let Ok(mut guard) = self.control_leaf.lock() {
                            *guard = Some((end_entity.as_ref().to_vec(), fingerprint));
                        }
                        Ok(ServerCertVerified::assertion())
                    }
                    Some(crate::sftp::Trust::Remember) => {
                        remember_ftps_certificate(&self.pin_key, &fingerprint)
                            .map_err(ftps_save_error)?;
                        if let Ok(mut guard) = self.control_leaf.lock() {
                            *guard = Some((end_entity.as_ref().to_vec(), fingerprint));
                        }
                        Ok(ServerCertVerified::assertion())
                    }
                    Some(crate::sftp::Trust::Replace(confirmed))
                        if confirmed == display_fingerprint || confirmed == fingerprint =>
                    {
                        remember_ftps_certificate(&self.pin_key, &fingerprint)
                            .map_err(ftps_save_error)?;
                        if let Ok(mut guard) = self.control_leaf.lock() {
                            *guard = Some((end_entity.as_ref().to_vec(), fingerprint));
                        }
                        Ok(ServerCertVerified::assertion())
                    }
                    _ => Err(rustls::Error::General(
                        crate::i18n::text("msg.07fd2a11912bf5ae").into(),
                    )),
                }
            }
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, certificate, signature, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, certificate, signature, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

#[derive(Debug, Default)]
struct FtpsSessionStoreState {
    kx_hint: Option<(ServerName<'static>, NamedGroup)>,
    tls12: Option<(ServerName<'static>, Tls12ClientSessionValue)>,
    tls13: VecDeque<(ServerName<'static>, Tls13ClientSessionValue)>,
}

#[derive(Debug, Default)]
struct FtpsSessionStore {
    state: Mutex<FtpsSessionStoreState>,
}

impl ClientSessionStore for FtpsSessionStore {
    fn set_kx_hint(&self, server_name: ServerName<'static>, group: NamedGroup) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.kx_hint = Some((server_name, group));
    }

    fn kx_hint(&self, server_name: &ServerName<'_>) -> Option<NamedGroup> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state
            .kx_hint
            .as_ref()
            .filter(|(name, _)| name == server_name)
            .map(|(_, group)| *group)
    }

    fn set_tls12_session(
        &self,
        server_name: ServerName<'static>,
        value: Tls12ClientSessionValue,
    ) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.tls12 = Some((server_name, value));
    }

    fn tls12_session(
        &self,
        server_name: &ServerName<'_>,
    ) -> Option<Tls12ClientSessionValue> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state
            .tls12
            .as_ref()
            .filter(|(name, _)| name == server_name)
            .map(|(_, value)| value.clone())
    }

    fn remove_tls12_session(&self, server_name: &ServerName<'static>) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state
            .tls12
            .as_ref()
            .is_some_and(|(name, _)| name == server_name)
        {
            state.tls12 = None;
        }
    }

    fn insert_tls13_ticket(
        &self,
        server_name: ServerName<'static>,
        value: Tls13ClientSessionValue,
    ) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while state.tls13.len() >= MAX_FTPS_TLS13_TICKETS {
            state.tls13.pop_front();
        }
        state.tls13.push_back((server_name, value));
    }

    fn take_tls13_ticket(
        &self,
        server_name: &ServerName<'_>,
    ) -> Option<Tls13ClientSessionValue> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let index = state
            .tls13
            .iter()
            .rposition(|(name, _)| name == server_name)?;
        state.tls13.remove(index).map(|(_, value)| value)
    }
}

fn is_tls_version_incompatible(error: &anyhow::Error) -> bool {
    let check_rustls = |err: &rustls::Error| {
        matches!(
            err,
            rustls::Error::AlertReceived(
                rustls::AlertDescription::ProtocolVersion
                    | rustls::AlertDescription::HandshakeFailure
            ) | rustls::Error::PeerIncompatible(_)
        )
    };
    error.chain().any(|cause| {
        if let Some(rustls_err) = cause.downcast_ref::<rustls::Error>() {
            return check_rustls(rustls_err);
        }
        if let Some(io_err) = cause.downcast_ref::<io::Error>() {
            if let Some(inner) = io_err
                .get_ref()
                .and_then(|e| e.downcast_ref::<rustls::Error>())
            {
                return check_rustls(inner);
            }
        }
        false
    })
}

struct Tls {
    config: Arc<ClientConfig>,
    name: ServerName<'static>,
}

impl Tls {
    fn new_with_versions(
        host: &str,
        port: u16,
        proxy: Option<&crate::network_proxy::Route>,
        trust_events: Option<(Sender<Event>, Arc<AtomicBool>)>,
        versions: Option<&'static [&'static rustls::SupportedProtocolVersion]>,
    ) -> Result<Self> {
        let name = ServerName::try_from(host.to_owned())
            .context(crate::file_ops::LocalizedFileError("msg.d5b92661074e35dd"))?;
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut roots = RootCertStore::empty();
        let (loaded, _) =
            roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        if loaded == 0 {
            bail!(crate::file_ops::LocalizedFileError("msg.a17e256195ed0b27"));
        }
        let inner = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone())
            .build()
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        let display_base = ftps_pin_key(host, port);
        let pin_key = ftps_pin_key_for_route(host, port, proxy);
        let previous = pinned_ftps_certificate(&pin_key)?;
        let verifier = Arc::new(FtpsVerifier {
            inner,
            algorithms: provider.signature_verification_algorithms,
            display_host: format!("{display_base} (FTPS)"),
            pin_key,
            previous,
            trust_events,
            control_leaf: Mutex::new(None),
        });
        let session_store = Arc::new(FtpsSessionStore::default());
        let builder = ClientConfig::builder_with_provider(provider);
        let builder = match versions {
            Some(list) => builder.with_protocol_versions(list)?,
            None => builder.with_safe_default_protocol_versions()?,
        };
        let mut config = builder
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_no_client_auth();
        config.resumption = Resumption::store(session_store);
        Ok(Self {
            config: Arc::new(config),
            name,
        })
    }

    fn connect(&self, mut socket: TcpStream) -> Result<Stream> {
        let mut tls = ClientConnection::new(self.config.clone(), self.name.clone())?;
        while tls.is_handshaking() {
            tls.complete_io(&mut socket)
                .context(crate::file_ops::LocalizedFileError("msg.77898d6cbad9229e"))?;
        }
        Ok(Stream::Encrypted(Box::new(StreamOwned::new(tls, socket))))
    }
}

enum Stream {
    Plain(TcpStream),
    Encrypted(Box<StreamOwned<ClientConnection, TcpStream>>),
}

impl Stream {
    fn socket(&self) -> &TcpStream {
        match self {
            Self::Plain(socket) => socket,
            Self::Encrypted(tls) => &tls.sock,
        }
    }

    fn finish_transfer(&mut self, upload: bool) -> io::Result<()> {
        if let Self::Encrypted(tls) = self {
            tls.conn.send_close_notify();
            if upload {
                tls.flush()?;
            } else {
                let _ = tls.flush();
            }
            let _ = tls.sock.shutdown(Shutdown::Write);
            let deadline = Instant::now() + Duration::from_millis(500);
            let mut drain = [0u8; 256];
            let mut total = 0usize;
            const MAX_DRAIN_BYTES: usize = 64 * 1024;
            while total < MAX_DRAIN_BYTES {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining < Duration::from_millis(1) {
                    break;
                }
                let _ = tls.sock.set_read_timeout(Some(remaining));
                match tls.read(&mut drain) {
                    Ok(0) => break,
                    Ok(n) => total = total.saturating_add(n),
                    Err(_) => break,
                }
            }
            Ok(())
        } else if upload {
            self.socket().shutdown(Shutdown::Write)
        } else {
            Ok(())
        }
    }
}

impl Read for Stream {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(socket) => socket.read(bytes),
            Self::Encrypted(tls) => tls.read(bytes),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(socket) => socket.write(bytes),
            Self::Encrypted(tls) => tls.write(bytes),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(socket) => socket.flush(),
            Self::Encrypted(tls) => tls.flush(),
        }
    }
}

struct Client<'a> {
    control: BufReader<Stream>,
    tls: Option<Tls>,
    stop: &'a AtomicBool,
    cancel: &'a AtomicBool,
    sockets: &'a Mutex<Sockets>,
    unsynchronized: bool,
    endpoint: String,
    active: bool,
    host: String,
    uses_proxy: bool,
    proxy_route: Option<(crate::network_proxy::Route, Zeroizing<String>)>,
    supports_rest: bool,
    supports_rang_stream: bool,
    supports_hash_sha256: bool,
    supports_xsha256: bool,
}

enum DataConnection {
    Passive(TcpStream),
    Active { listener: TcpListener, peer: IpAddr },
}

impl<'a> Client<'a> {
    fn is_cancelled(&self) -> bool {
        self.stop.load(Ordering::Relaxed) || self.cancel.load(Ordering::Acquire)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    #[allow(clippy::too_many_arguments)]
    fn connect(
        host: &str,
        port: u16,
        user: &str,
        password: &str,
        security: Security,
        active: bool,
        stop: &'a AtomicBool,
        cancel: &'a AtomicBool,
        sockets: &'a Mutex<Sockets>,
    ) -> Result<Self> {
        Self::connect_with_trust(
            host, port, user, password, security, active, stop, cancel, sockets, None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn connect_with_trust(
        host: &str,
        port: u16,
        user: &str,
        password: &str,
        security: Security,
        active: bool,
        stop: &'a AtomicBool,
        cancel: &'a AtomicBool,
        sockets: &'a Mutex<Sockets>,
        trust_events: Option<(Sender<Event>, Arc<AtomicBool>)>,
    ) -> Result<Self> {
        if security == Security::Plain {
            return Self::connect_with_trust_versions(
                host,
                port,
                user,
                password,
                security,
                active,
                stop,
                cancel,
                sockets,
                trust_events,
                None,
            );
        }
        const TLS12_ONLY: &[&rustls::SupportedProtocolVersion] = &[&rustls::version::TLS12];
        match Self::connect_with_trust_versions(
            host,
            port,
            user,
            password,
            security,
            active,
            stop,
            cancel,
            sockets,
            trust_events.clone(),
            Some(TLS12_ONLY),
        ) {
            Ok(client) => Ok(client),
            Err(error) if !stop.load(Ordering::Relaxed) && is_tls_version_incompatible(&error) => {
                Self::connect_with_trust_versions(
                    host,
                    port,
                    user,
                    password,
                    security,
                    active,
                    stop,
                    cancel,
                    sockets,
                    trust_events,
                    None,
                )
            }
            Err(error) => Err(error),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn connect_with_trust_versions(
        host: &str,
        port: u16,
        user: &str,
        password: &str,
        security: Security,
        active: bool,
        stop: &'a AtomicBool,
        cancel: &'a AtomicBool,
        sockets: &'a Mutex<Sockets>,
        trust_events: Option<(Sender<Event>, Arc<AtomicBool>)>,
        tls_versions: Option<&'static [&'static rustls::SupportedProtocolVersion]>,
    ) -> Result<Self> {
        if !crate::enterprise_policy::current().allow_ftp {
            bail!(crate::file_ops::LocalizedFileError("msg.596ebff47c93b467"));
        }
        validate_arg(user)?;
        validate_arg(password)?;
        let host = host.trim_start_matches('[').trim_end_matches(']');
        if stop.load(Ordering::Relaxed) {
            bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
        }
        let security_label = match security {
            Security::Plain => "Plain FTP",
            Security::Explicit => "Explicit FTPS",
            Security::Implicit => "Implicit FTPS",
        };
        let mode_label = if active { "ACTIVE" } else { "PASSIVE" };
        let emit_diag = |msg: String| {
            if let Some((events, _)) = &trust_events {
                let _ = events.send(Event::Diagnostic(msg));
            }
        };
        let user = {
            let trimmed = user.trim();
            if trimmed.is_empty() {
                "anonymous"
            } else {
                trimmed
            }
        };
        emit_diag(format!(
            "Connecting to {host}:{port} ({security_label}, {mode_label}, user={user})"
        ));
        let (uses_proxy, proxy_route, stream) =
            crate::network_proxy::connect_snapshot_route(host, port, Duration::from_secs(8));
        let stream = configure_socket(stream?)?;
        sockets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .control = Some(stream.try_clone()?);
        let tls = if security == Security::Plain {
            None
        } else {
            let active_proxy = uses_proxy
                .then(|| proxy_route.as_ref().map(|(route, _)| route))
                .flatten();
            Some(Tls::new_with_versions(
                host,
                port,
                active_proxy,
                trust_events.clone(),
                tls_versions,
            )?)
        };
        let stream = if security == Security::Implicit {
            emit_diag(format!("Starting Implicit TLS handshake with {host}:{port}"));
            let encrypted = tls
                .as_ref()
                .context(crate::file_ops::LocalizedFileError("msg.7f09e455588b6228"))?
                .connect(stream)?;
            emit_diag("Implicit TLS handshake established".into());
            encrypted
        } else {
            Stream::Plain(stream)
        };
        let endpoint = serde_json::to_string(&(host.to_ascii_lowercase(), port, user, security))?;
        let mut ftp = Self {
            control: BufReader::new(stream),
            tls,
            stop,
            cancel,
            sockets,
            unsynchronized: false,
            endpoint,
            active,
            host: host.to_owned(),
            uses_proxy,
            proxy_route,
            supports_rest: false,
            supports_rang_stream: false,
            supports_hash_sha256: false,
            supports_xsha256: false,
        };
        let mut greeting = ftp.reply()?;
        if greeting.code == 120 {
            greeting = ftp.reply()?;
        }
        emit_diag(format!(
            "Server greeting: {} {}",
            greeting.code,
            sanitize_reply_text(&greeting.line)
        ));
        if greeting.code != 220 {
            bail!(FtpDetail::ProtocolReply(
                greeting.code,
                sanitize_reply_text(&greeting.line),
            ));
        }
        if security == Security::Explicit {
            let mut auth_reply = ftp.command("AUTH", Some("TLS"))?;
            emit_diag(format!(
                "AUTH TLS -> {} {}",
                auth_reply.code,
                sanitize_reply_text(&auth_reply.line)
            ));
            if matches!(auth_reply.code, 500 | 501 | 502 | 504) {
                let ssl_reply = ftp.command("AUTH", Some("SSL"))?;
                emit_diag(format!(
                    "AUTH SSL -> {} {}",
                    ssl_reply.code,
                    sanitize_reply_text(&ssl_reply.line)
                ));
                if ssl_reply.code == 234 {
                    auth_reply = ssl_reply;
                }
            }
            if auth_reply.code != 234 {
                return Err(anyhow::Error::new(FtpDetail::AuthTlsRejected(
                    auth_reply.code,
                    sanitize_reply_text(&auth_reply.line),
                )))
                .context(crate::file_ops::LocalizedFileError("msg.5fc18782e285b18f"));
            }
            if !ftp.control.buffer().is_empty() {
                bail!(crate::file_ops::LocalizedFileError("msg.a6f0c5c350116d2a"));
            }
            let Stream::Plain(socket) = ftp.control.into_inner() else {
                unreachable!("explicit FTPS begins unencrypted");
            };
            ftp.control = BufReader::new(
                ftp.tls
                    .as_ref()
                    .context(crate::file_ops::LocalizedFileError("msg.7f09e455588b6228"))?
                    .connect(socket)?,
            );
            emit_diag("Explicit TLS handshake established".into());
        }
        let user_reply = ftp.command("USER", Some(user))?;
        emit_diag(format!(
            "USER {user} -> {} {}",
            user_reply.code,
            sanitize_reply_text(&user_reply.line)
        ));
        match user_reply.code {
            230 => {}
            331 => {
                let pass_to_send = if password.is_empty() && is_anonymous_user(user) {
                    "anonymous@"
                } else {
                    password
                };
                let pass_reply = ftp.command("PASS", Some(pass_to_send))?;
                emit_diag(format!(
                    "PASS -> {} {}",
                    pass_reply.code,
                    sanitize_reply_text(&pass_reply.line)
                ));
                match pass_reply.code {
                    230 | 202 => {}
                    332 => {
                        let acct_reply = ftp.command("ACCT", Some(""))?;
                        if !matches!(acct_reply.code, 230 | 202) {
                            bail!(FtpDetail::Reply(
                                acct_reply.code,
                                sanitize_reply_text(&acct_reply.line),
                            ));
                        }
                    }
                    code => {
                        bail!(FtpDetail::Reply(code, sanitize_reply_text(&pass_reply.line)));
                    }
                }
            }
            332 => {
                let acct_reply = ftp.command("ACCT", Some(""))?;
                if !matches!(acct_reply.code, 230 | 202) {
                    bail!(FtpDetail::UserRejected(
                        acct_reply.code,
                        sanitize_reply_text(&acct_reply.line),
                    ));
                }
            }
            code => {
                bail!(FtpDetail::UserRejected(
                    code,
                    sanitize_reply_text(&user_reply.line),
                ));
            }
        }
        if security != Security::Plain {
            let pbsz = ftp.command("PBSZ", Some("0"))?;
            if !matches!(pbsz.code, 200 | 202) {
                bail!(FtpDetail::ProtocolReply(
                    pbsz.code,
                    sanitize_reply_text(&pbsz.line),
                ));
            }
            let prot = ftp.command("PROT", Some("P"))?;
            if prot.code != 200 {
                return Err(anyhow::Error::new(FtpDetail::ProtocolReply(
                    prot.code,
                    sanitize_reply_text(&prot.line),
                )))
                .context(crate::file_ops::LocalizedFileError("msg.a722e68192d2cba4"));
            }
            emit_diag("FTPS data channel protection enabled (PBSZ 0 / PROT P)".into());
        }
        let utf8 = ftp.command("OPTS", Some("UTF8 ON"))?;
        if utf8.code == 421 {
            bail!(FtpDetail::ProtocolReply(
                utf8.code,
                sanitize_reply_text(&utf8.line),
            ));
        }
        ftp.probe_features()?;
        let type_reply = ftp.command("TYPE", Some("I"))?;
        if !matches!(type_reply.code, 200 | 202) {
            bail!(FtpDetail::ProtocolReply(
                type_reply.code,
                sanitize_reply_text(&type_reply.line),
            ));
        }
        emit_diag(format!("Connected to {host}:{port} ({security_label})"));
        Ok(ftp)
    }

    fn probe_features(&mut self) -> Result<()> {
        let reply = self.command("FEAT", None)?;
        if reply.code == 421 {
            bail!(FtpDetail::Reply(reply.code, sanitize_reply_text(&reply.line)));
        }
        if reply.code == 211 {
            for raw in &reply.lines {
                let feat = raw.trim().to_ascii_uppercase();
                if feat == "REST STREAM" {
                    self.supports_rest = true;
                } else if feat == "RANG STREAM" {
                    self.supports_rang_stream = true;
                } else if feat == "XSHA256" || feat.starts_with("XSHA256 ") {
                    self.supports_xsha256 = true;
                } else if feat.starts_with("HASH ") && feat.contains("SHA-256") {
                    self.supports_hash_sha256 = true;
                }
            }
        }
        Ok(())
    }

    fn noop(&mut self) -> Result<()> {
        let reply = self.command("NOOP", None)?;
        if reply.code == 421 {
            bail!(FtpDetail::Reply(reply.code, sanitize_reply_text(&reply.line)));
        }
        Ok(())
    }

    fn reply(&mut self) -> Result<Reply> {
        let first = read_control_line(&mut self.control)?;
        let code: u16 = std::str::from_utf8(
            first
                .get(..3)
                .context(crate::file_ops::LocalizedFileError("msg.82b5d939178a1a50"))?,
        )?
        .parse()?;
        if first.len() == 3 {
            return Ok(Reply {
                code,
                line: String::new(),
                lines: Vec::new(),
            });
        }
        let separator = first
            .get(3)
            .copied()
            .context(crate::file_ops::LocalizedFileError("msg.53c699f0c8851166"))?;
        if separator == b' ' {
            return Ok(Reply {
                code,
                line: String::from_utf8_lossy(&first[4..]).into_owned(),
                lines: Vec::new(),
            });
        }
        if separator != b'-' {
            bail!(crate::file_ops::LocalizedFileError("msg.a109f9775b10d3db"));
        }
        let mut lines = Vec::new();
        for _ in 0..256 {
            let line = read_control_line(&mut self.control)?;
            if line.get(..3) == first.get(..3)
                && (line.len() == 3 || line.get(3) == Some(&b' '))
            {
                return Ok(Reply {
                    code,
                    line: if line.len() > 4 {
                        String::from_utf8_lossy(&line[4..]).into_owned()
                    } else {
                        String::new()
                    },
                    lines,
                });
            }
            lines.push(String::from_utf8_lossy(&line).into_owned());
        }
        bail!(crate::file_ops::LocalizedFileError("msg.f04ccf46cddf2a07"))
    }

    fn command(&mut self, command: &str, argument: Option<&str>) -> Result<Reply> {
        let request = if let Some(argument) = argument {
            validate_arg(argument)?;
            Zeroizing::new(format!("{command} {argument}\r\n"))
        } else {
            Zeroizing::new(format!("{command}\r\n"))
        };
        self.unsynchronized = true;
        self.control.get_mut().write_all(request.as_bytes())?;
        self.control.get_mut().flush()?;
        let reply = self.reply()?;
        self.unsynchronized = reply.code == 421;
        Ok(reply)
    }

    fn passive(&mut self) -> Result<TcpStream> {
        if self.is_cancelled() {
            bail!(crate::file_ops::LocalizedFileError("msg.6d19a4cf38193c71"));
        }
        let peer = self.control.get_ref().socket().peer_addr()?;
        let uses_proxy = self.uses_proxy;
        let reply = self.command("EPSV", None)?;
        let port = if reply.code == 229 {
            epsv_port(&reply.line)?
        } else if allow_pasv_fallback(&self.host, peer.ip(), uses_proxy)
            && matches!(reply.code, 500 | 501 | 502 | 503 | 504 | 522 | 550)
        {
            let reply = self.command("PASV", None)?.require(&[227])?;
            pasv_port(&reply.line)?
        } else {
            bail!(FtpDetail::Passive(
                reply.code,
                sanitize_reply_text(&reply.line)
            ));
        };
        if port == 0 {
            bail!(crate::file_ops::LocalizedFileError("msg.e3ef2c498b1cd4f0"));
        }
        if self.is_cancelled() {
            bail!(crate::file_ops::LocalizedFileError("msg.6d19a4cf38193c71"));
        }
        let stream = if uses_proxy {
            if let Some((route, password)) = &self.proxy_route {
                crate::network_proxy::connect_route_cancellable(
                    route,
                    password,
                    &self.host,
                    port,
                    Duration::from_secs(8),
                    Some(self.cancel),
                )?
            } else {
                crate::network_proxy::connect_with_route_cancellable(
                    &self.host,
                    port,
                    Duration::from_secs(8),
                    self.cancel,
                )
                .1?
            }
        } else {
            connect_tcp_cancellable(
                std::net::SocketAddr::new(peer.ip(), port),
                Duration::from_secs(8),
                self.stop,
                self.cancel,
            )?
        };
        configure_socket(stream)
            .context(crate::file_ops::LocalizedFileError("msg.6d695a8e340e6e13"))
    }

    fn active_listener(&mut self) -> Result<DataConnection> {
        let control = self.control.get_ref().socket();
        let mut local = control.local_addr()?;
        let peer = control.peer_addr()?.ip();
        local.set_port(0);
        let listener = TcpListener::bind(local)
            .context(crate::file_ops::LocalizedFileError("msg.e59e1992ec0af8da"))?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;
        let family = if address.is_ipv4() { 1 } else { 2 };
        let eprt = format!("|{family}|{}|{}|", address.ip(), address.port());
        let reply = self.command("EPRT", Some(&eprt))?;
        match (reply.code, address.ip()) {
            (200, _) => {}
            (500 | 501 | 502 | 504 | 522, IpAddr::V4(ip)) => {
                let [a, b, c, d] = ip.octets();
                let [high, low] = address.port().to_be_bytes();
                self.command("PORT", Some(&format!("{a},{b},{c},{d},{high},{low}")))?
                    .require(&[200])?;
            }
            (code, _) => bail!(FtpDetail::Active(code, sanitize_reply_text(&reply.line))),
        }
        Ok(DataConnection::Active { listener, peer })
    }

    fn transfer<T>(
        &mut self,
        verb: &str,
        path: Option<&str>,
        work: impl FnOnce(&mut Stream) -> Result<T>,
    ) -> Result<Option<T>> {
        self.transfer_with_rest(verb, path, None, work)
    }

    fn transfer_with_rest<T>(
        &mut self,
        verb: &str,
        path: Option<&str>,
        rest_offset: Option<u64>,
        work: impl FnOnce(&mut Stream) -> Result<T>,
    ) -> Result<Option<T>> {
        let connection = if self.active && !self.uses_proxy {
            self.active_listener()?
        } else {
            DataConnection::Passive(self.passive()?)
        };
        let result = self.transfer_on(connection, verb, path, rest_offset, work);
        {
            let mut sockets = self
                .sockets
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            sockets.data = None;
        }
        result
    }

    fn abort_transfer(&mut self) {
        let _ = self
            .control
            .get_ref()
            .socket()
            .set_read_timeout(Some(Duration::from_millis(500)));
        let _ = self
            .control
            .get_ref()
            .socket()
            .set_write_timeout(Some(Duration::from_secs(2)));
        let recovered = match self.reply() {
            Ok(reply) if matches!(reply.code, 225 | 226 | 250 | 426 | 450 | 451 | 550) => true,
            Ok(_) => false,
            Err(_) => {
                let _ = self
                    .control
                    .get_ref()
                    .socket()
                    .set_read_timeout(Some(Duration::from_secs(2)));
                if self.control.get_mut().write_all(b"ABOR\r\n").is_ok()
                    && self.control.get_mut().flush().is_ok()
                {
                    match self.reply() {
                        Ok(reply) if matches!(reply.code, 225 | 226 | 250) => true,
                        Ok(reply) if reply.code == 426 => {
                            let _ = self
                                .control
                                .get_ref()
                                .socket()
                                .set_read_timeout(Some(Duration::from_millis(500)));
                            matches!(
                                self.reply(),
                                Ok(second) if matches!(second.code, 225 | 226 | 250)
                            )
                        }
                        _ => false,
                    }
                } else {
                    false
                }
            }
        };
        let _ = self
            .control
            .get_ref()
            .socket()
            .set_read_timeout(Some(Duration::from_secs(15)));
        let _ = self
            .control
            .get_ref()
            .socket()
            .set_write_timeout(Some(Duration::from_secs(15)));
        if recovered {
            self.unsynchronized = false;
        }
    }

    fn transfer_on<T>(
        &mut self,
        connection: DataConnection,
        verb: &str,
        path: Option<&str>,
        rest_offset: Option<u64>,
        work: impl FnOnce(&mut Stream) -> Result<T>,
    ) -> Result<Option<T>> {
        if let Some(offset) = rest_offset {
            let offset_arg = offset.to_string();
            self.command("REST", Some(&offset_arg))?.require(&[350])?;
        }
        let reply = self.command(verb, path)?;
        if matches!(verb, "MLSD" | "LIST" | "NLST") && matches!(reply.code, 500 | 501 | 502 | 504) {
            return Ok(None);
        }
        reply.require(&[125, 150])?;
        self.unsynchronized = true;
        let socket = match connection {
            DataConnection::Passive(socket) => socket,
            DataConnection::Active { listener, peer } => {
                match accept_data(listener, peer, self.stop, self.cancel) {
                    Ok(socket) => socket,
                    Err(error) => {
                        if !self.stop.load(Ordering::Relaxed) {
                            self.abort_transfer();
                        }
                        return Err(error);
                    }
                }
            }
        };
        {
            let mut sockets = self
                .sockets
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if self.is_cancelled() {
                drop(sockets);
                let _ = socket.shutdown(Shutdown::Both);
                drop(socket);
                if !self.stop.load(Ordering::Relaxed) {
                    self.abort_transfer();
                }
                bail!(crate::file_ops::LocalizedFileError("msg.6d19a4cf38193c71"));
            }
            sockets.data = Some(socket.try_clone()?);
        }
        let mut data = match &self.tls {
            Some(tls) => match tls.connect(socket) {
                Ok(stream) => stream,
                Err(error) => {
                    if !self.stop.load(Ordering::Relaxed) {
                        self.abort_transfer();
                    }
                    return Err(error);
                }
            },
            None => Stream::Plain(socket),
        };
        match work(&mut data) {
            Ok(value) => {
                data.finish_transfer(matches!(verb, "STOR" | "APPE"))?;
                let _ = data.socket().shutdown(Shutdown::Both);
                drop(data);
                self.reply()?.require(&[226, 250])?;
                self.unsynchronized = false;
                Ok(Some(value))
            }
            Err(error) => {
                let _ = data.socket().shutdown(Shutdown::Both);
                drop(data);
                if !self.stop.load(Ordering::Relaxed) {
                    self.abort_transfer();
                }
                Err(error)
            }
        }
    }

    fn list(&mut self) -> Result<(String, Vec<Entry>)> {
        let cwd = pwd(&self.command("PWD", None)?.require(&[257])?.line)?;
        let stop = self.stop;
        let cancel = self.cancel;
        let mut entries = if let Some(bytes) =
            self.transfer("MLSD", None, |data| read_listing(data, stop, cancel))?
        {
            parse_mlsd_browse(&bytes)?
        } else if let Some(bytes) =
            self.transfer("LIST", None, |data| read_listing(data, stop, cancel))?
        {
            parse_list_browse(&bytes)?
        } else {
            let bytes = self
                .transfer("NLST", None, |data| read_listing(data, stop, cancel))?
                .context(crate::file_ops::LocalizedFileError("msg.2af8199f4caa6334"))?;
            parse_nlst(&bytes)
        };
        entries.sort_by(|a, b| {
            (b.directory == Some(true))
                .cmp(&(a.directory == Some(true)))
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok((cwd, entries))
    }

    fn execute(&mut self, action: Action, send: &Sender<Event>) -> Result<()> {
        match action {
            Action::Cwd(path) => {
                self.command("CWD", Some(&path))?.require(&[250])?;
                let _ = self.current_directory()?;
                return Ok(());
            }
            Action::DownloadText { remote, local } => {
                validate_name(&remote)?;
                let mut output = tempfile::NamedTempFile::new_in(
                    local
                        .parent()
                        .context(crate::file_ops::LocalizedFileError("msg.19d11a1a74494250"))?,
                )?;
                let stop = self.stop;
                let cancel = self.cancel;
                self.transfer("RETR", Some(&remote), |data| {
                    let mut buffer = [0u8; 65536];
                    let mut total = 0usize;
                    loop {
                        if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Acquire) {
                            bail!(crate::file_ops::LocalizedFileError("msg.23a2a9bfcf74c4a1"));
                        }
                        let n = data.read(&mut buffer)?;
                        if n == 0 {
                            break;
                        }
                        total += n;
                        if total > 4 * 1024 * 1024 {
                            bail!(crate::file_ops::LocalizedFileError("msg.30deccce21ce231a"));
                        }
                        output.write_all(&buffer[..n])?;
                    }
                    Ok(())
                })?
                .context(crate::file_ops::LocalizedFileError("msg.47b6c75e94bf30a8"))?;
                output
                    .persist_noclobber(local)
                    .map_err(|error| error.error)?;
                return Ok(());
            }
            Action::List(path) => {
                if let Some(path) = path {
                    self.command("CWD", Some(&path))?.require(&[250])?;
                }
            }
            Action::Download {
                remote,
                local,
                directory,
                overwrite,
                resume,
            } => {
                if directory {
                    return self.download_tree(&remote, &local, overwrite, resume, send, 0);
                }
                return self.download(&remote, &local, overwrite, resume, send);
            }
            Action::WriteText { local, remote } => {
                self.write_text_safe(&local, &remote, send)?;
                return Ok(());
            }
            Action::Upload {
                local,
                remote,
                directory,
                overwrite,
                resume,
            } => {
                anyhow::ensure!(overwrite, crate::file_ops::LocalizedFileError("msg.d815ab723d838080"));
                if directory {
                    self.upload_tree(&local, &remote, overwrite, resume, send, 0)?;
                } else {
                    self.upload(&local, &remote, overwrite, resume, send)?;
                }
                return Ok(());
            }
            Action::Mkdir(name) => {
                validate_name(&name)?;
                self.command("MKD", Some(&name))?.require(&[257])?;
                return Ok(());
            }
            Action::Remove { name, directory } => {
                validate_name(&name)?;
                self.command(if directory { "RMD" } else { "DELE" }, Some(&name))?
                    .require(&[250])?;
                return Ok(());
            }
            Action::Rename { from, to } => {
                self.rename(&from, &to)?;
                return Ok(());
            }
            Action::RenamePath { from, to } => {
                self.rename_path(&from, &to)?;
                return Ok(());
            }
            Action::Size(remote) => {
                validate_arg(&remote)?;
                let size = self.remote_size(&remote)?;
                send.send(Event::Size(size))?;
                return Ok(());
            }
            Action::Stat(remote) => {
                validate_arg(&remote)?;
                let size = self.remote_size(&remote)?;
                let mtime = self.remote_modified(&remote)?;
                send.send(Event::Stat { size, mtime })?;
                return Ok(());
            }
        }
        let (cwd, entries) = self.list()?;
        send.send(Event::Listed(cwd, entries))?;
        Ok(())
    }

    fn download(
        &mut self,
        remote: &str,
        local: &std::path::Path,
        overwrite: bool,
        resume: bool,
        send: &Sender<Event>,
    ) -> Result<()> {
        validate_name(remote)?;
        let local = stage::local_destination(local)?;
        stage::require_new_local_destination(&local, overwrite)?;
        if resume && self.download_resumable(remote, &local, overwrite, send)? {
            return Ok(());
        }
        if !resume {
            let slot = self.download_slot(remote, &local)?;
            stage::discard_download(&slot, &local)?;
        }
        let mut output = tempfile::NamedTempFile::new_in(
            local
                .parent()
                .context(crate::file_ops::LocalizedFileError("msg.19d11a1a74494250"))?,
        )?;
        let stop = self.stop;
        let cancel = self.cancel;
        self.transfer("RETR", Some(remote), |data| {
            copy(data, &mut output, send, stop, cancel)
        })?
        .context(crate::file_ops::LocalizedFileError("msg.47b6c75e94bf30a8"))?;
        output.as_file().sync_all()?;
        if self.is_cancelled() {
            bail!(crate::file_ops::LocalizedFileError("msg.6d19a4cf38193c71"));
        }
        stage::require_new_local_destination(&local, overwrite)?;
        let saved = if overwrite {
            output.persist(&local)
        } else {
            output.persist_noclobber(&local)
        };
        saved.map_err(|error| error.error)?;
        Ok(())
    }

    fn upload_tree(
        &mut self,
        local: &std::path::Path,
        remote: &str,
        overwrite: bool,
        resume: bool,
        send: &Sender<Event>,
        depth: usize,
    ) -> Result<()> {
        let metadata = fs::symlink_metadata(local)?;
        if !metadata.is_dir() || crate::sftp::local_link(&metadata) {
            bail!(crate::file_ops::LocalizedFileError("msg.b8c5ca28be146f8c"));
        }
        self.in_directory(remote, true, depth, |ftp| {
            for entry in fs::read_dir(local)? {
                if ftp.is_cancelled() {
                    bail!(crate::file_ops::LocalizedFileError("msg.6d19a4cf38193c71"));
                }
                let entry = entry?;
                let path = entry.path();
                let stat = fs::symlink_metadata(&path)?;
                if crate::sftp::local_link(&stat) || (!stat.is_file() && !stat.is_dir()) {
                    bail!(FtpDetail::UnsupportedLocal(
                        path.to_string_lossy().into_owned()
                    ));
                }
                let name = entry.file_name().into_string().map_err(|_| {
                    anyhow::anyhow!(crate::file_ops::LocalizedFileError("msg.f12880c419a794c7"))
                })?;
                validate_name(&name)?;
                if stat.is_dir() {
                    ftp.upload_tree(&path, &name, overwrite, resume, send, depth + 1)?;
                } else if stat.is_file() {
                    send.send(Event::Item(path.display().to_string()))?;
                    ftp.upload(&path, &name, overwrite, resume, send)
                        .with_context(|| FtpDetail::Upload(name.clone()))?;
                }
            }
            Ok(())
        })
    }

    fn download_tree(
        &mut self,
        remote: &str,
        local: &std::path::Path,
        overwrite: bool,
        resume: bool,
        send: &Sender<Event>,
        depth: usize,
    ) -> Result<()> {
        self.in_directory(remote, false, depth, |ftp| {
            let stop = ftp.stop;
            let cancel = ftp.cancel;
            let entries = if let Some(data) =
                ftp.transfer("MLSD", None, |stream| read_listing(stream, stop, cancel))?
            {
                parse_mlsd_checked(&data)?
            } else {
                let data = ftp
                    .transfer("LIST", None, |stream| read_listing(stream, stop, cancel))?
                    .context(crate::file_ops::LocalizedFileError("msg.57a9230b00acd8e1"))?;
                parse_list(&data)?
            };
            if let Some(entry) = entries.iter().find(|entry| entry.directory.is_none()) {
                bail!(FtpDetail::UnsupportedRemote(entry.name.clone()));
            }
            match fs::symlink_metadata(local) {
                Ok(stat) if stat.is_dir() && !crate::sftp::local_link(&stat) => {}
                Ok(_) => bail!(crate::file_ops::LocalizedFileError("msg.bc44bd2aa28f4e46")),
                Err(error) if error.kind() == io::ErrorKind::NotFound => fs::create_dir(local)?,
                Err(error) => return Err(error.into()),
            }
            for entry in entries {
                if ftp.is_cancelled() {
                    bail!(crate::file_ops::LocalizedFileError("msg.6d19a4cf38193c71"));
                }
                let child = crate::files::local_child(local, &entry.name)?;
                match entry.directory {
                    Some(true) => {
                        ftp.download_tree(&entry.name, &child, overwrite, resume, send, depth + 1)?
                    }
                    Some(false) => {
                        send.send(Event::Item(child.display().to_string()))?;
                        match fs::symlink_metadata(&child) {
                            Ok(_) if resume && !overwrite => {
                                ftp.verify_complete(&entry.name, &child)?
                            }
                            _ => ftp.download(&entry.name, &child, overwrite, resume, send)?,
                        }
                    }
                    None => bail!(FtpDetail::UnknownType(entry.name)),
                }
            }
            Ok(())
        })
    }

    fn in_directory<T>(
        &mut self,
        name: &str,
        create: bool,
        depth: usize,
        work: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        validate_name(name)?;
        if depth >= 128 {
            bail!(crate::file_ops::LocalizedFileError("msg.a204d2a5f81fe06c"));
        }
        if self.is_cancelled() {
            bail!(crate::file_ops::LocalizedFileError("msg.6d19a4cf38193c71"));
        }
        let parent = self.current_directory()?;
        let parent_norm = parent.replace('\\', "/");
        let expected = format!("{}/{}", parent_norm.trim_end_matches('/'), name);
        let mut entered = self.command("CWD", Some(name))?;
        if create && entered.code == 550 {
            self.command("MKD", Some(name))?.require(&[257])?;
            entered = self.command("CWD", Some(name))?;
        }
        entered.require(&[250])?;
        let result = self.current_directory().and_then(|actual| {
            let actual_norm = actual.replace('\\', "/");
            if actual_norm.trim_end_matches('/') != expected {
                bail!(FtpDetail::Redirected(expected));
            }
            work(self)
        });
        if !self.unsynchronized && !self.stop.load(Ordering::Relaxed) {
            if let Err(error) = self
                .command("CWD", Some(&parent))
                .and_then(|reply| reply.require(&[250]))
            {
                self.unsynchronized = true;
                if result.is_ok() {
                    return Err(
                        error.context(crate::file_ops::LocalizedFileError("msg.c86eef9a4f04556c"))
                    );
                }
            }
        }
        result
    }

    fn current_directory(&mut self) -> Result<String> {
        let reply = self.command("PWD", None)?;
        if reply.code != 257 {
            bail!(FtpDetail::ProtocolReply(
                reply.code,
                sanitize_reply_text(&reply.line),
            ));
        }
        pwd(&reply.line)
    }

    fn verify_complete(&mut self, remote: &str, local: &std::path::Path) -> Result<()> {
        let metadata = fs::symlink_metadata(local)?;
        if !metadata.is_file() || crate::sftp::local_link(&metadata) {
            bail!(crate::file_ops::LocalizedFileError("msg.439456a514bdf91b"));
        }
        let mut file = File::open(local)?;
        let stamp = stage::local_stamp(&file.metadata()?);
        let stop = self.stop;
        let cancel = self.cancel;
        self.transfer("RETR", Some(remote), |data| {
            verify_prefix(data, &mut file, stamp.size, None, stop, cancel)?;
            if data.read(&mut [0])? != 0 {
                bail!(crate::file_ops::LocalizedFileError("msg.49928268c284483a"));
            }
            Ok(())
        })?
        .context(crate::file_ops::LocalizedFileError("msg.a63b6d056346e2c9"))?;
        if stage::local_stamp(&file.metadata()?) != stamp {
            bail!(crate::file_ops::LocalizedFileError("msg.953fd8d73f60a5cc"));
        }
        Ok(())
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<()> {
        validate_name(from)?;
        validate_name(to)?;
        self.command("RNFR", Some(from))?.require(&[350])?;
        self.command("RNTO", Some(to))?.require(&[250])?;
        Ok(())
    }

    fn rename_path(&mut self, from: &str, to: &str) -> Result<()> {
        validate_absolute_path(from)?;
        validate_absolute_path(to)?;
        self.command("RNFR", Some(from))?.require(&[350])?;
        self.command("RNTO", Some(to))?.require(&[250])?;
        Ok(())
    }

    fn upload(
        &mut self,
        local: &std::path::Path,
        remote: &str,
        overwrite: bool,
        resume: bool,
        send: &Sender<Event>,
    ) -> Result<()> {
        anyhow::ensure!(overwrite, crate::file_ops::LocalizedFileError("msg.d815ab723d838080"));
        validate_name(remote)?;
        let mut source = open_local_readonly_nofollow(local)?;
        let stamp = stage::local_stamp(&source.metadata()?);
        let local = fs::canonicalize(local)?;
        let slot = self.transfer_slot("ftp-upload", remote, &local)?;
        let previous = if resume {
            slot.load()?
        } else {
            slot.load_or_clear_corrupt()?
        };
        let (part, offset) = match (resume, previous) {
            (true, Some(previous)) => {
                previous.verify_source(stamp)?;
                let part = upload_part(&previous);
                let offset = self.remote_size(&part)?.unwrap_or(0);
                if offset > stamp.size {
                    bail!(crate::file_ops::LocalizedFileError("msg.94d3335c1eaf933b"));
                }
                (part, offset)
            }
            (_, existing) => {
                if let Some(previous) = existing {
                    let part = upload_part(&previous);
                    self.command("DELE", Some(&part))?.require(&[250, 550])?;
                    slot.clear()?;
                }
                let checkpoint = Checkpoint::new(stamp)?;
                let part = upload_part(&checkpoint);
                if resume {
                    slot.save(&checkpoint)?;
                }
                (part, 0)
            }
        };
        let stop = self.stop;
        let cancel = self.cancel;
        let result = (|| -> Result<()> {
            if offset > 0 {
                self.transfer("RETR", Some(&part), |data| {
                    verify_prefix(data, &mut source, offset, Some(send), stop, cancel)?;
                    if data.read(&mut [0])? != 0 {
                        bail!(crate::file_ops::LocalizedFileError("msg.ca82f0521cc8db97"));
                    }
                    Ok(())
                })?
                .context(crate::file_ops::LocalizedFileError("msg.0ce75ab1ccf627c7"))?;
                if self.remote_size(&part)? != Some(offset) {
                    bail!(crate::file_ops::LocalizedFileError("msg.ceb444bef099ed9a"));
                }
            }
            if offset == 0 || offset < stamp.size {
                source.seek(SeekFrom::Start(offset))?;
                let verb = if offset == 0 { "STOR" } else { "APPE" };
                self.transfer(verb, Some(&part), |data| {
                    copy_from(
                        &mut source,
                        data,
                        offset,
                        Some(stamp.size),
                        send,
                        stop,
                        cancel,
                    )
                })?
                .context(crate::file_ops::LocalizedFileError("msg.845057ae8f2cab3f"))?;
            }
            if stage::local_stamp(&source.metadata()?) != stamp {
                bail!(crate::file_ops::LocalizedFileError("msg.763fd6231598b8cd"));
            }
            let final_size = self.remote_size(&part)?;
            if final_size.is_some_and(|size| size != stamp.size)
                || (offset > 0 && final_size.is_none())
            {
                bail!(crate::file_ops::LocalizedFileError("msg.5e35dc3afc1203b1"));
            }
            if self.is_cancelled() {
                bail!(crate::file_ops::LocalizedFileError("msg.6d19a4cf38193c71"));
            }
            match self.rename(&part, remote) {
                Ok(()) => Ok(()),
                Err(rename_err)
                    if overwrite
                        && matches!(
                            rename_err.downcast_ref::<FtpDetail>(),
                            Some(FtpDetail::Reply(550 | 553, _))
                        ) =>
                {
                    let backup_cp = Checkpoint::new(stamp)?;
                    let backup = format!("{}.bak", upload_part(&backup_cp));
                    if self.rename(remote, &backup).is_err() {
                        return Err(rename_err);
                    }
                    if let Err(publish_err) = self.rename(&part, remote) {
                        let _ = self.rename(&backup, remote);
                        return Err(publish_err);
                    }
                    let _ = self.command("DELE", Some(&backup));
                    Ok(())
                }
                Err(err) => Err(err),
            }
        })();
        if result.is_err() && !resume && !self.unsynchronized {
            let _ = self.command("DELE", Some(&part));
        }
        result?;
        if resume {
            if let Err(error) = slot.clear() {
                let error = Arc::new(error);
                let kind = crate::sftp::NoticeKind::FtpUploadCleanup;
                let original = kind.display(&error);
                let _ = send.send(Event::NoticeDetail {
                    kind,
                    error,
                    original: original.clone(),
                });
                let _ = send.send(Event::Notice(original));
            }
        }
        Ok(())
    }

    fn write_text_safe(
        &mut self,
        local: &std::path::Path,
        remote: &str,
        send: &Sender<Event>,
    ) -> Result<()> {
        validate_name(remote)?;
        let mut source = open_local_readonly_nofollow(local)?;
        let stamp = stage::local_stamp(&source.metadata()?);
        if stamp.size > 4 * 1024 * 1024 {
            bail!(crate::file_ops::LocalizedFileError("msg.4b0676849d7bfcb2"));
        }
        let expected_size = self.remote_size(remote)?;
        let expected_mdtm = self.remote_modified(remote)?;
        let mut random = [0u8; 8];
        rand_core::RngCore::try_fill_bytes(&mut rand_core::OsRng, &mut random)
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.611a671412c4195d")))?;
        let nonce: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let part = format!("{remote}.qz-{nonce}.part");
        validate_name(&part)?;
        let stop = self.stop;
        let cancel = self.cancel;
        let upload_res = (|| -> Result<()> {
            source.seek(SeekFrom::Start(0))?;
            self.transfer("STOR", Some(&part), |data| {
                copy_from(&mut source, data, 0, Some(stamp.size), send, stop, cancel)
            })?
            .context(crate::file_ops::LocalizedFileError("msg.845057ae8f2cab3f"))?;
            if stage::local_stamp(&source.metadata()?) != stamp {
                bail!(crate::file_ops::LocalizedFileError("msg.763fd6231598b8cd"));
            }
            let uploaded_size = self.remote_size(&part)?;
            if uploaded_size.is_some_and(|size| size != stamp.size) {
                bail!(crate::file_ops::LocalizedFileError("msg.5e35dc3afc1203b1"));
            }
            Ok(())
        })();
        if let Err(err) = upload_res {
            if !self.unsynchronized {
                let _ = self.command("DELE", Some(&part));
            }
            return Err(err);
        }
        let current_size = self.remote_size(remote)?;
        let current_mdtm = self.remote_modified(remote)?;
        if current_size != expected_size || current_mdtm != expected_mdtm {
            if !self.unsynchronized {
                let _ = self.command("DELE", Some(&part));
            }
            bail!(crate::file_ops::LocalizedFileError("msg.402a437ce6a1ef86"));
        }
        if self.is_cancelled() {
            if !self.unsynchronized {
                let _ = self.command("DELE", Some(&part));
            }
            bail!(crate::file_ops::LocalizedFileError("msg.6d19a4cf38193c71"));
        }
        if let Err(rename_err) = self.rename(&part, remote) {
            let notice = crate::tr_format!("msg.2ef7f650297ab577", remote = remote, part = part);
            let _ = send.send(Event::Notice(notice));
            return Err(rename_err);
        }
        Ok(())
    }

    fn download_resumable(
        &mut self,
        remote: &str,
        local: &std::path::Path,
        overwrite: bool,
        send: &Sender<Event>,
    ) -> Result<bool> {
        let Some(size) = self.remote_size(remote)? else {
            return Ok(false);
        };
        let before = self.remote_modified(remote)?;
        let stamp = Stamp {
            size,
            modified_ns: before.as_deref().and_then(parse_mdtm_to_unix_ns),
        };
        let slot = self.download_slot(remote, local)?;
        let (part, mut output, offset) = match stage::prepare_download(&slot, local, stamp, true) {
            Ok(prepared) if prepared.2 <= size => prepared,
            Ok(_) | Err(_) => {
                stage::discard_download(&slot, local)?;
                stage::prepare_download(&slot, local, stamp, true)?
            }
        };
        let stop = self.stop;
        let cancel = self.cancel;
        let mut fast_resumed = false;
        if offset > 0
            && self.supports_rest
            && (self.supports_xsha256 || (self.supports_hash_sha256 && self.supports_rang_stream))
        {
            if let Some(remote_hex) = self.remote_prefix_sha256(remote, offset)? {
                let local_hex = sha256_prefix(&mut output, offset, send, stop, cancel)?;
                if !remote_hex.eq_ignore_ascii_case(&local_hex) {
                    bail!(crate::file_ops::LocalizedFileError("msg.b36b176f75f7ef4d"));
                }
                output.seek(SeekFrom::Start(offset))?;
                self.transfer_with_rest("RETR", Some(remote), Some(offset), |data| {
                    copy_from(data, &mut output, offset, Some(size), send, stop, cancel)
                })?
                .context(crate::file_ops::LocalizedFileError("msg.47b6c75e94bf30a8"))?;
                fast_resumed = true;
            }
        }
        if !fast_resumed && offset > 64 * 1024 && self.supports_rest {
            let tail_len = 64 * 1024;
            let tail_start = offset - tail_len;
            output.seek(SeekFrom::Start(tail_start))?;
            self.transfer_with_rest("RETR", Some(remote), Some(tail_start), |data| {
                verify_prefix(data, &mut output, tail_len, None, stop, cancel)?;
                let _ = send.send(Event::Progress(offset));
                output.seek(SeekFrom::Start(offset))?;
                copy_from(data, &mut output, offset, Some(size), send, stop, cancel)
            })?
            .context(crate::file_ops::LocalizedFileError("msg.47b6c75e94bf30a8"))?;
            fast_resumed = true;
        }
        if !fast_resumed {
            output.seek(SeekFrom::Start(0))?;
            self.transfer("RETR", Some(remote), |data| {
                verify_prefix(data, &mut output, offset, Some(send), stop, cancel)?;
                output.seek(SeekFrom::Start(offset))?;
                copy_from(data, &mut output, offset, Some(size), send, stop, cancel)
            })?
            .context(crate::file_ops::LocalizedFileError("msg.47b6c75e94bf30a8"))?;
        }
        if self.remote_size(remote)? != Some(size) || self.remote_modified(remote)? != before {
            bail!(crate::file_ops::LocalizedFileError("msg.966464da2bb4c253"));
        }
        output.sync_all()?;
        drop(output);
        if self.is_cancelled() {
            bail!(crate::file_ops::LocalizedFileError("msg.6d19a4cf38193c71"));
        }
        stage::require_new_local_destination(local, overwrite)?;
        stage::publish_local(&part, local, overwrite)?;
        if let Err(error) = slot.clear() {
            let error = Arc::new(error);
            let kind = crate::sftp::NoticeKind::FtpDownloadCleanup;
            let original = kind.display(&error);
            send.send(Event::NoticeDetail {
                kind,
                error,
                original: original.clone(),
            })?;
            send.send(Event::Notice(original))?;
        }
        Ok(true)
    }

    fn download_slot(&mut self, remote: &str, local: &std::path::Path) -> Result<Slot> {
        self.transfer_slot("ftp-download", remote, local)
    }

    fn transfer_slot(
        &mut self,
        direction: &str,
        remote: &str,
        local: &std::path::Path,
    ) -> Result<Slot> {
        let cwd = pwd(&self.command("PWD", None)?.require(&[257])?.line)?;
        let key = serde_json::to_string(&(cwd, remote))?;
        Slot::open(direction, &self.endpoint, &key, local)
    }

    fn remote_prefix_sha256(&mut self, remote: &str, length: u64) -> Result<Option<String>> {
        if length == 0 {
            return Ok(None);
        }
        let _ = self
            .control
            .get_ref()
            .socket()
            .set_read_timeout(Some(Duration::from_secs(120)));
        let result = (|| -> Result<Option<String>> {
            if self.supports_xsha256 && !remote.contains('"') {
                let arg = if remote.chars().any(char::is_whitespace) {
                    format!("\"{remote}\" 0 {length}")
                } else {
                    format!("{remote} 0 {length}")
                };
                let reply = self.command("XSHA256", Some(&arg))?;
                if reply.code == 421 {
                    bail!(FtpDetail::Reply(
                        reply.code,
                        sanitize_reply_text(&reply.line)
                    ));
                }
                if reply.code == 250 || reply.code == 213 {
                    if let Some(hex) = extract_sha256_hex(&reply.line) {
                        return Ok(Some(hex));
                    }
                }
            }
            if self.supports_hash_sha256 && self.supports_rang_stream {
                let opts = self.command("OPTS", Some("HASH SHA-256"))?;
                if opts.code == 421 {
                    bail!(FtpDetail::Reply(opts.code, sanitize_reply_text(&opts.line)));
                }
                if opts.code != 200 {
                    return Ok(None);
                }
                let end = length - 1;
                let rang = self.command("RANG", Some(&format!("0 {end}")))?;
                if rang.code == 421 {
                    bail!(FtpDetail::Reply(rang.code, sanitize_reply_text(&rang.line)));
                }
                if rang.code != 350 {
                    return Ok(None);
                }
                let reply = self.command("HASH", Some(remote))?;
                if reply.code == 421 {
                    bail!(FtpDetail::Reply(
                        reply.code,
                        sanitize_reply_text(&reply.line)
                    ));
                }
                if !self.unsynchronized {
                    let reset = self.command("RANG", Some("1 0"))?;
                    if reset.code == 421 {
                        bail!(FtpDetail::Reply(
                            reset.code,
                            sanitize_reply_text(&reset.line)
                        ));
                    }
                }
                if reply.code == 213 {
                    if let Some(hex) = extract_hash_213_sha256(&reply.line, 0, end) {
                        return Ok(Some(hex));
                    }
                }
            }
            Ok(None)
        })();
        let _ = self
            .control
            .get_ref()
            .socket()
            .set_read_timeout(Some(Duration::from_secs(15)));
        result
    }

    fn remote_size(&mut self, remote: &str) -> Result<Option<u64>> {
        let reply = self.command("SIZE", Some(remote))?;
        match reply.code {
            213 => Ok(Some(reply.line.trim().parse().context(
                crate::file_ops::LocalizedFileError("msg.e36530d9178a6388"),
            )?)),
            500 | 501 | 502 | 504 | 550 => Ok(None),
            code => bail!(FtpDetail::Size(code, sanitize_reply_text(&reply.line))),
        }
    }

    fn remote_modified(&mut self, remote: &str) -> Result<Option<String>> {
        let reply = self.command("MDTM", Some(remote))?;
        match reply.code {
            213 => Ok(Some(reply.line)),
            500 | 501 | 502 | 504 | 550 => Ok(None),
            code => bail!(FtpDetail::Modified(code, sanitize_reply_text(&reply.line))),
        }
    }
}

fn upload_part(checkpoint: &Checkpoint) -> String {
    let path = checkpoint.remote_path("file");
    path.rsplit('/').next().unwrap_or(&path).into()
}

fn configure_socket(socket: TcpStream) -> io::Result<TcpStream> {
    socket.set_nonblocking(false)?;
    socket.set_read_timeout(Some(Duration::from_secs(15)))?;
    socket.set_write_timeout(Some(Duration::from_secs(15)))?;
    let _ = quasar_base::net_keepalive::configure_persistent_socket(
        &socket,
        quasar_base::net_keepalive::DEFAULT_KEEPALIVE_SECS,
    );
    Ok(socket)
}

fn connect_tcp_cancellable(
    addr: std::net::SocketAddr,
    timeout: Duration,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<TcpStream> {
    let deadline = Instant::now() + timeout;
    loop {
        if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Acquire) {
            bail!(crate::file_ops::LocalizedFileError("msg.6d19a4cf38193c71"));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::from(io::ErrorKind::TimedOut).into());
        }
        let slice = remaining.min(Duration::from_millis(200));
        match TcpStream::connect_timeout(&addr, slice) {
            Ok(stream) => return Ok(stream),
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                ) && Instant::now() < deadline =>
            {
                continue;
            }
            Err(err) => return Err(err.into()),
        }
    }
}

fn parse_mdtm_to_unix_ns(raw: &str) -> Option<u128> {
    let token = raw.trim().split_whitespace().next()?;
    let (whole, frac) = match token.split_once('.') {
        Some((w, f)) => (w, f),
        None => (token, ""),
    };
    if whole.len() != 14 || !whole.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let year: i64 = whole[0..4].parse().ok()?;
    let month: u32 = whole[4..6].parse().ok()?;
    let day: u32 = whole[6..8].parse().ok()?;
    let hour: u64 = whole[8..10].parse().ok()?;
    let minute: u64 = whole[10..12].parse().ok()?;
    let second: u64 = whole[12..14].parse().ok()?;
    if !(1970..=9999).contains(&year)
        || !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let y = year - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = u64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + u64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe as i64 - 719_468;
    if days < 0 {
        return None;
    }
    let secs = (days as u128) * 86_400
        + u128::from(hour) * 3_600
        + u128::from(minute) * 60
        + u128::from(second);
    let mut nanos: u128 = 0;
    let mut scale: u128 = 100_000_000;
    for byte in frac.bytes().take(9) {
        if !byte.is_ascii_digit() {
            return None;
        }
        nanos += u128::from(byte - b'0') * scale;
        scale /= 10;
    }
    Some(secs * 1_000_000_000 + nanos)
}

fn accept_data(
    listener: TcpListener,
    expected_peer: IpAddr,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<TcpStream> {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !stop.load(Ordering::Relaxed) && !cancel.load(Ordering::Acquire) && Instant::now() < deadline
    {
        match listener.accept() {
            Ok((socket, address)) if address.ip() == expected_peer => {
                return Ok(configure_socket(socket)?)
            }
            Ok(_) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                thread::sleep(Duration::from_millis(25));
            }
            Err(error) => return Err(error.into()),
        }
    }
    if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Acquire) {
        bail!(crate::file_ops::LocalizedFileError("msg.6d19a4cf38193c71"));
    }
    bail!(crate::file_ops::LocalizedFileError("msg.3b1f07dcd439d9b7"))
}

fn read_control_line(reader: &mut impl BufRead) -> Result<Vec<u8>> {
    let mut line = Vec::new();
    Read::take(reader, 8193).read_until(b'\n', &mut line)?;
    if line.len() > 8192 || !line.ends_with(b"\n") {
        bail!(crate::file_ops::LocalizedFileError("msg.64b81dc124523a7c"));
    }
    line.pop();
    if line.ends_with(b"\r") {
        line.pop();
    }
    Ok(line)
}

fn parentheses(line: &str) -> Result<&str> {
    let (_, rest) = line
        .split_once('(')
        .context(crate::file_ops::LocalizedFileError("msg.2e9ff5e3129c25f3"))?;
    Ok(rest
        .split_once(')')
        .context(crate::file_ops::LocalizedFileError("msg.63c74b891edaf3d3"))?
        .0)
}

fn epsv_port(line: &str) -> Result<u16> {
    let value = parentheses(line)?.as_bytes();
    if value.len() < 5
        || value[0] != value[1]
        || value[0] != value[2]
        || value[0] != value[value.len() - 1]
    {
        bail!(crate::file_ops::LocalizedFileError("msg.9a189b394990a3ef"));
    }
    Ok(std::str::from_utf8(&value[3..value.len() - 1])?.parse()?)
}

fn parse_pasv_tuple(candidate: &str) -> Option<u16> {
    let bytes = candidate
        .split(',')
        .map(|byte| byte.trim().parse::<u8>())
        .collect::<std::result::Result<Vec<_>, _>>()
        .ok()?;
    let [_, _, _, _, high, low] = bytes.as_slice() else {
        return None;
    };
    Some(u16::from_be_bytes([*high, *low]))
}

fn pasv_port(line: &str) -> Result<u16> {
    let mut paren_groups = Vec::new();
    let mut rest = line;
    while let Some((_, after_open)) = rest.split_once('(') {
        if let Some((inner, after_close)) = after_open.split_once(')') {
            paren_groups.push(inner);
            rest = after_close;
        } else {
            break;
        }
    }
    for group in paren_groups.into_iter().rev() {
        if let Some(port) = parse_pasv_tuple(group) {
            return Ok(port);
        }
    }
    let bytes = line.as_bytes();
    let mut idx = 0usize;
    let mut last_valid = None;
    while idx < bytes.len() {
        if bytes[idx].is_ascii_digit() {
            let start = idx;
            let mut end = idx;
            while end < bytes.len() {
                if bytes[end].is_ascii_digit() || bytes[end] == b',' {
                    end += 1;
                } else if bytes[end] == b' ' {
                    let prev_comma = end > start && bytes[end - 1] == b',';
                    let mut next = end + 1;
                    while next < bytes.len() && bytes[next] == b' ' {
                        next += 1;
                    }
                    if prev_comma || (next < bytes.len() && bytes[next] == b',') {
                        end = next;
                    } else {
                        break;
                    }
                } else {
                    break;
                }
            }
            let candidate = line[start..end].trim_end_matches([' ', ',']);
            if candidate.contains(',') {
                if let Some(port) = parse_pasv_tuple(candidate) {
                    last_valid = Some(port);
                }
            }
            idx = end.max(start + 1);
        } else {
            idx += 1;
        }
    }
    last_valid.context(crate::file_ops::LocalizedFileError("msg.06c3e29be2588350"))
}

fn is_windows_drive_path(token: &str) -> bool {
    let bytes = token.as_bytes();
    bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes.len() == 2 || matches!(bytes[2], b'/' | b'\\'))
}

fn pwd(line: &str) -> Result<String> {
    let trimmed = line.trim_start();
    if let Some(quoted) = trimmed.strip_prefix('"') {
        let mut chars = quoted.chars().peekable();
        let mut path = String::new();
        while let Some(ch) = chars.next() {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                } else {
                    return Ok(path);
                }
            }
            path.push(ch);
        }
        bail!(crate::file_ops::LocalizedFileError("msg.5c83977c844334a0"));
    }
    if let Some(token) = trimmed.split_whitespace().next() {
        if token.starts_with('/') || is_windows_drive_path(token) {
            return Ok(token.to_owned());
        }
    }
    bail!(crate::file_ops::LocalizedFileError("msg.199c22a715b46b97"))
}

pub fn validate_arg(value: &str) -> Result<()> {
    if value.bytes().any(|byte| matches!(byte, 0 | b'\r' | b'\n')) {
        bail!(crate::file_ops::LocalizedFileError("msg.f3b777c565fb5d9e"));
    }
    Ok(())
}

pub fn allow_pasv_fallback(host: &str, peer_ip: IpAddr, uses_proxy: bool) -> bool {
    if uses_proxy {
        host.trim()
            .trim_matches(['[', ']'])
            .parse::<std::net::Ipv6Addr>()
            .is_err()
    } else {
        matches!(peer_ip, IpAddr::V4(_))
    }
}

fn open_local_readonly_nofollow(path: &std::path::Path) -> Result<File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || crate::sftp::local_link(&metadata) {
        bail!(crate::file_ops::LocalizedFileError("msg.2fdbce7f4fe0b3c2"));
    }
    Ok(file)
}

pub(crate) fn validate_name(name: &str) -> Result<()> {
    validate_arg(name)?;
    if name.is_empty() || matches!(name, "." | "..") || name.contains(['/', '\\']) {
        bail!(crate::file_ops::LocalizedFileError("msg.ee65b0be8b83e028"));
    }
    Ok(())
}

fn validate_absolute_path(path: &str) -> Result<()> {
    validate_arg(path)?;
    let valid_root = (path.starts_with('/') && path.len() > 1)
        || (is_windows_drive_path(path)
            && path.as_bytes().get(2) == Some(&b'/')
            && path.len() > 3);
    if !valid_root
        || path.contains('\\')
        || path.split('/').any(|segment| matches!(segment, "." | ".."))
    {
        bail!(crate::file_ops::LocalizedFileError("msg.1d758251cfa13c78"));
    }
    Ok(())
}

fn decode_browse_line(raw: &[u8]) -> String {
    let stripped = raw.strip_suffix(b"\r").unwrap_or(raw);
    if let Ok(utf8) = std::str::from_utf8(stripped) {
        return utf8.to_owned();
    }
    if let Some(decoded) =
        encoding_rs::WINDOWS_1251.decode_without_bom_handling_and_without_replacement(stripped)
    {
        return decoded.into_owned();
    }
    if let Some(decoded) =
        encoding_rs::WINDOWS_1252.decode_without_bom_handling_and_without_replacement(stripped)
    {
        return decoded.into_owned();
    }
    String::from_utf8_lossy(stripped).into_owned()
}

fn read_listing(data: &mut Stream, stop: &AtomicBool, cancel: &AtomicBool) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut buffer = [0; 8192];
    loop {
        if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Acquire) {
            bail!(crate::file_ops::LocalizedFileError("msg.6d19a4cf38193c71"));
        }
        let n = data.read(&mut buffer)?;
        if n == 0 {
            return Ok(bytes);
        }
        if bytes.len() + n > 8 * 1024 * 1024 {
            bail!(crate::file_ops::LocalizedFileError("msg.cb5afeba0dd33346"));
        }
        bytes.extend_from_slice(&buffer[..n]);
    }
}

fn parse_mlsd_line_entry(line: &str) -> Option<Entry> {
    let (facts, name) = line.split_once(' ')?;
    if matches!(name, "." | "..") {
        return None;
    }
    validate_name(name).ok()?;
    let mut directory = None;
    let mut size = None;
    for (key, value) in facts.split(';').filter_map(|fact| fact.split_once('=')) {
        if key.eq_ignore_ascii_case("type") {
            if value.eq_ignore_ascii_case("dir") {
                directory = Some(true);
            } else if value.eq_ignore_ascii_case("file") {
                directory = Some(false);
            } else if value.eq_ignore_ascii_case("cdir") || value.eq_ignore_ascii_case("pdir") {
                return None;
            }
        } else if key.eq_ignore_ascii_case("size") {
            size = value.parse().ok();
        }
    }
    Some(Entry {
        name: name.into(),
        directory,
        size,
    })
}

fn parse_mlsd_checked(data: &[u8]) -> Result<Vec<Entry>> {
    let mut names = std::collections::BTreeSet::new();
    for raw in data
        .split(|&byte| byte == b'\n')
        .filter(|raw| !raw.is_empty())
    {
        let line = std::str::from_utf8(raw.strip_suffix(b"\r").unwrap_or(raw))
            .context(crate::file_ops::LocalizedFileError("msg.c85df52b2241becd"))?;
        if line.is_empty() {
            continue;
        }
        let (facts, name) = line
            .split_once(' ')
            .context(crate::file_ops::LocalizedFileError("msg.c28604c028296d63"))?;
        let mut kind = None;
        let mut size = false;
        for fact in facts.split(';').filter(|fact| !fact.is_empty()) {
            let (key, value) = fact
                .split_once('=')
                .context(crate::file_ops::LocalizedFileError("msg.bd03a37096bec877"))?;
            if key.eq_ignore_ascii_case("type") {
                if kind.replace(value).is_some() {
                    bail!(crate::file_ops::LocalizedFileError("msg.0347838800822071"));
                }
            } else if key.eq_ignore_ascii_case("size") {
                if size || value.parse::<u64>().is_err() {
                    bail!(crate::file_ops::LocalizedFileError("msg.d4ff4faaa84339e0"));
                }
                size = true;
            }
        }
        let kind = kind.context(crate::file_ops::LocalizedFileError("msg.f5a6a0348d9e69a8"))?;
        if kind.eq_ignore_ascii_case("cdir")
            || kind.eq_ignore_ascii_case("pdir")
            || matches!(name, "." | "..")
        {
            continue;
        }
        validate_name(name)?;
        if !names.insert(name) {
            bail!(crate::file_ops::LocalizedFileError("msg.585e481c22772371"));
        }
    }
    Ok(parse_mlsd(data))
}

fn parse_mlsd_browse(data: &[u8]) -> Result<Vec<Entry>> {
    if let Ok(entries) = parse_mlsd_checked(data) {
        return Ok(entries);
    }
    let mut entries = Vec::new();
    let mut names = std::collections::BTreeSet::new();
    for raw in data
        .split(|&byte| byte == b'\n')
        .filter(|raw| !raw.is_empty())
    {
        let line = decode_browse_line(raw);
        if line.is_empty() {
            continue;
        }
        if let Some(entry) = parse_mlsd_line_entry(&line) {
            if names.insert(entry.name.clone()) {
                entries.push(entry);
            }
        }
    }
    Ok(entries)
}

fn parse_mlsd(data: &[u8]) -> Vec<Entry> {
    data.split(|&byte| byte == b'\n')
        .filter_map(|line| {
            let line = std::str::from_utf8(line.strip_suffix(b"\r").unwrap_or(line)).ok()?;
            parse_mlsd_line_entry(line)
        })
        .collect()
}

fn is_month_token(token: &str) -> bool {
    matches!(
        token.to_ascii_lowercase().as_str(),
        "jan" | "feb" | "mar" | "apr" | "may" | "jun" | "jul" | "aug" | "sep" | "oct" | "nov" | "dec"
    )
}

fn is_day_token(token: &str) -> bool {
    (1..=2).contains(&token.len())
        && token.bytes().all(|b| b.is_ascii_digit())
        && token.parse::<u8>().is_ok_and(|d| (1..=31).contains(&d))
}

fn is_year_token(token: &str) -> bool {
    token.len() == 4
        && token.bytes().all(|b| b.is_ascii_digit())
        && token.parse::<u16>().is_ok_and(|y| (1900..=2999).contains(&y))
}

fn is_unix_time_token(token: &str) -> bool {
    let mut parts = token.split(':');
    let Some(h) = parts.next() else { return false };
    let Some(m) = parts.next() else { return false };
    let sec_ok = match parts.next() {
        None => true,
        Some(s) => {
            parts.next().is_none()
                && (1..=2).contains(&s.len())
                && s.bytes().all(|b| b.is_ascii_digit())
        }
    };
    (1..=2).contains(&h.len())
        && h.bytes().all(|b| b.is_ascii_digit())
        && m.len() == 2
        && m.bytes().all(|b| b.is_ascii_digit())
        && sec_ok
}

fn is_iso_date_token(token: &str) -> bool {
    let b = token.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[8..10].iter().all(u8::is_ascii_digit)
}

fn parse_unix_list_line(line: &str) -> Option<Result<Option<Entry>>> {
    let bytes = line.as_bytes();
    if bytes.len() < 10 {
        return None;
    }
    let kind = bytes[0];
    if !matches!(kind, b'-' | b'd' | b'l' | b'b' | b'c' | b'p' | b's') {
        return None;
    }
    if !bytes[1..10]
        .iter()
        .all(|b| matches!(b, b'r' | b'w' | b'x' | b'-' | b's' | b'S' | b't' | b'T'))
    {
        return None;
    }
    let perm_end = line.find([' ', '\t'])?;
    let mut tokens: Vec<(usize, usize, &str)> = Vec::new();
    let mut pos = perm_end;
    while pos < bytes.len() {
        while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        let start = pos;
        while pos < bytes.len() && !matches!(bytes[pos], b' ' | b'\t') {
            pos += 1;
        }
        tokens.push((start, pos, &line[start..pos]));
        if tokens.len() >= 16 {
            break;
        }
    }
    let mut anchor: Option<(Option<u64>, usize)> = None;
    for date_idx in 2..tokens.len() {
        let name_end_token = if is_iso_date_token(tokens[date_idx].2)
            && date_idx + 1 < tokens.len()
            && is_unix_time_token(tokens[date_idx + 1].2)
        {
            Some(date_idx + 1)
        } else if is_month_token(tokens[date_idx].2)
            && date_idx + 2 < tokens.len()
            && is_day_token(tokens[date_idx + 1].2)
            && (is_unix_time_token(tokens[date_idx + 2].2)
                || is_year_token(tokens[date_idx + 2].2))
        {
            Some(date_idx + 2)
        } else if is_day_token(tokens[date_idx].2)
            && date_idx + 2 < tokens.len()
            && is_month_token(tokens[date_idx + 1].2)
            && (is_unix_time_token(tokens[date_idx + 2].2)
                || is_year_token(tokens[date_idx + 2].2))
        {
            Some(date_idx + 2)
        } else {
            None
        };
        let Some(last_date_tok) = name_end_token else {
            continue;
        };
        let prev = tokens[date_idx - 1].2;
        let parsed_size = if matches!(kind, b'b' | b'c')
            && date_idx >= 3
            && tokens[date_idx - 2].2.ends_with(',')
        {
            let major = tokens[date_idx - 2].2.strip_suffix(',')?;
            if major.parse::<u64>().is_ok() && prev.parse::<u64>().is_ok() {
                Some(None)
            } else {
                None
            }
        } else if matches!(kind, b'b' | b'c') && prev.contains(',') {
            prev.split_once(',')
                .filter(|(maj, min)| maj.parse::<u64>().is_ok() && min.parse::<u64>().is_ok())
                .map(|_| None)
        } else {
            prev.parse::<u64>().ok().map(Some)
        };
        if let Some(size) = parsed_size {
            anchor = Some((size, tokens[last_date_tok].1));
            break;
        }
    }
    let (size, after_date) = anchor?;
    let rest = &line[after_date..];
    let name_raw = rest
        .strip_prefix(' ')
        .unwrap_or(rest.trim_start_matches([' ', '\t']));
    if name_raw.is_empty() {
        return None;
    }
    let name = if kind == b'l' {
        name_raw
            .split_once(" -> ")
            .map(|(left, _)| left)
            .unwrap_or(name_raw)
    } else {
        name_raw
    };
    if matches!(name, "." | "..") {
        return Some(Ok(None));
    }
    if let Err(error) = validate_name(name) {
        return Some(Err(error));
    }
    let (directory, entry_size) = match kind {
        b'd' => (Some(true), None),
        b'-' => (Some(false), size),
        _ => (None, None),
    };
    Some(Ok(Some(Entry {
        name: name.to_owned(),
        directory,
        size: entry_size,
    })))
}

fn is_windows_date_token(date: &str) -> bool {
    for sep in ['-', '/', '.'] {
        let parts: Vec<_> = date.split(sep).collect();
        if parts.len() == 3
            && parts
                .iter()
                .all(|p| !p.is_empty() && p.len() <= 4 && p.bytes().all(|b| b.is_ascii_digit()))
        {
            return true;
        }
    }
    false
}

fn parse_windows_list_line(line: &str) -> Option<Result<Option<Entry>>> {
    let mut rest = line.trim_start_matches([' ', '\t']);
    let date_end = rest.find([' ', '\t'])?;
    let date = &rest[..date_end];
    if !is_windows_date_token(date) {
        return None;
    }
    rest = rest[date_end..].trim_start_matches([' ', '\t']);
    let time_end = rest.find([' ', '\t'])?;
    let time = &rest[..time_end];
    if !time.contains(':')
        || !time
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b':' | b'A' | b'P' | b'M' | b'a' | b'p' | b'm'))
    {
        return None;
    }
    rest = rest[time_end..].trim_start_matches([' ', '\t']);
    if let Some(meridiem_end) = rest.find([' ', '\t']) {
        let maybe_meridiem = &rest[..meridiem_end];
        if maybe_meridiem.eq_ignore_ascii_case("AM") || maybe_meridiem.eq_ignore_ascii_case("PM") {
            rest = rest[meridiem_end..].trim_start_matches([' ', '\t']);
        }
    }
    let kind_end = rest.find([' ', '\t'])?;
    let kind_or_size = &rest[..kind_end];
    let name = rest[kind_end..].trim_start_matches([' ', '\t']);
    if name.is_empty() {
        return None;
    }
    if matches!(name, "." | "..") {
        return Some(Ok(None));
    }
    let (directory, size) = if kind_or_size.eq_ignore_ascii_case("<DIR>") {
        (Some(true), None)
    } else if kind_or_size.eq_ignore_ascii_case("<JUNCTION>")
        || kind_or_size.eq_ignore_ascii_case("<SYMLINK>")
        || kind_or_size.eq_ignore_ascii_case("<SYMLINKD>")
    {
        (None, None)
    } else {
        (Some(false), Some(kind_or_size.parse::<u64>().ok()?))
    };
    if let Err(error) = validate_name(name) {
        return Some(Err(error));
    }
    Some(Ok(Some(Entry {
        name: name.to_owned(),
        directory,
        size,
    })))
}

fn parse_list(data: &[u8]) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    let mut names = std::collections::BTreeSet::new();
    for raw in data
        .split(|&byte| byte == b'\n')
        .filter(|raw| !raw.is_empty())
    {
        let line = std::str::from_utf8(raw.strip_suffix(b"\r").unwrap_or(raw))
            .context(crate::file_ops::LocalizedFileError("msg.c85df52b2241becd"))?;
        if line.is_empty() {
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("total ")
            .or_else(|| trimmed.strip_prefix("TOTAL "))
        {
            if rest.trim().bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
        }
        let parsed = parse_unix_list_line(line)
            .or_else(|| parse_windows_list_line(line))
            .context(crate::file_ops::LocalizedFileError("msg.c28604c028296d63"))??;
        if let Some(entry) = parsed {
            if !names.insert(entry.name.clone()) {
                bail!(crate::file_ops::LocalizedFileError("msg.585e481c22772371"));
            }
            entries.push(entry);
        }
    }
    Ok(entries)
}

fn parse_list_browse(data: &[u8]) -> Result<Vec<Entry>> {
    if let Ok(entries) = parse_list(data) {
        return Ok(entries);
    }
    let mut entries = Vec::new();
    let mut names = std::collections::BTreeSet::new();
    for raw in data
        .split(|&byte| byte == b'\n')
        .filter(|raw| !raw.is_empty())
    {
        let line = decode_browse_line(raw);
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("total ")
            .or_else(|| trimmed.strip_prefix("TOTAL "))
        {
            if rest.trim().bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
        }
        if let Some(Ok(Some(entry))) =
            parse_unix_list_line(&line).or_else(|| parse_windows_list_line(&line))
        {
            if names.insert(entry.name.clone()) {
                entries.push(entry);
            }
        }
    }
    Ok(entries)
}

fn parse_nlst(data: &[u8]) -> Vec<Entry> {
    data.split(|&byte| byte == b'\n')
        .filter_map(|line| {
            let line = std::str::from_utf8(line.strip_suffix(b"\r").unwrap_or(line)).ok()?;
            let name = line.rsplit('/').next()?;
            validate_name(name).ok()?;
            Some(Entry {
                name: name.into(),
                directory: None,
                size: None,
            })
        })
        .collect()
}

fn copy(
    input: &mut impl Read,
    output: &mut impl Write,
    send: &Sender<Event>,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<()> {
    copy_from(input, output, 0, None, send, stop, cancel)
}

fn copy_from(
    input: &mut impl Read,
    output: &mut impl Write,
    offset: u64,
    total: Option<u64>,
    send: &Sender<Event>,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<()> {
    let mut buffer = [0; 64 * 1024];
    let mut done = offset;
    let mut report = Instant::now();
    loop {
        if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Acquire) {
            bail!(crate::file_ops::LocalizedFileError("msg.6d19a4cf38193c71"));
        }
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        if total.is_some_and(|size| n as u64 > size.saturating_sub(done)) {
            bail!(crate::file_ops::LocalizedFileError("msg.495c7804edfd9a47"));
        }
        output.write_all(&buffer[..n])?;
        done += n as u64;
        if report.elapsed() >= Duration::from_millis(100) {
            send.send(Event::Progress(done))?;
            report = Instant::now();
        }
    }
    if total.is_some_and(|size| size != done) {
        bail!(crate::file_ops::LocalizedFileError("msg.568ac832e787f7a9"));
    }
    output.flush()?;
    send.send(Event::Progress(done))?;
    Ok(())
}

fn extract_sha256_hex(line: &str) -> Option<String> {
    line.split_whitespace()
        .find(|tok| tok.len() == 64 && tok.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(|s| s.to_ascii_lowercase())
}

fn extract_hash_213_sha256(line: &str, start: u64, end: u64) -> Option<String> {
    let expected_range = format!("{start}-{end}");
    let mut tokens = line.split_whitespace();
    let algo = tokens.next()?;
    if !algo.eq_ignore_ascii_case("SHA-256") {
        return None;
    }
    let range = tokens.next()?;
    if range != expected_range {
        return None;
    }
    let hash = tokens.next()?;
    if hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(hash.to_ascii_lowercase())
    } else {
        None
    }
}

fn sha256_prefix(
    saved: &mut File,
    mut remaining: u64,
    send: &Sender<Event>,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<String> {
    saved.seek(SeekFrom::Start(0))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 32 * 1024];
    let mut done = 0u64;
    let mut report = Instant::now();
    while remaining > 0 {
        if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Acquire) {
            bail!(crate::file_ops::LocalizedFileError("msg.6d19a4cf38193c71"));
        }
        let len = remaining.min(buf.len() as u64) as usize;
        saved.read_exact(&mut buf[..len])?;
        hasher.update(&buf[..len]);
        remaining -= len as u64;
        done += len as u64;
        if report.elapsed() >= Duration::from_millis(100) {
            let _ = send.send(Event::Progress(done));
            report = Instant::now();
        }
    }
    let _ = send.send(Event::Progress(done));
    Ok(format!("{:x}", hasher.finalize()))
}

fn verify_prefix(
    input: &mut impl Read,
    saved: &mut impl Read,
    mut remaining: u64,
    send: Option<&Sender<Event>>,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<()> {
    let mut remote = [0; 32 * 1024];
    let mut local = [0; 32 * 1024];
    let mut done = 0u64;
    let mut report = Instant::now();
    while remaining > 0 {
        if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Acquire) {
            bail!(crate::file_ops::LocalizedFileError("msg.6d19a4cf38193c71"));
        }
        let len = remaining.min(remote.len() as u64) as usize;
        input.read_exact(&mut remote[..len])?;
        saved.read_exact(&mut local[..len])?;
        if remote[..len] != local[..len] {
            bail!(crate::file_ops::LocalizedFileError("msg.b36b176f75f7ef4d"));
        }
        remaining -= len as u64;
        done += len as u64;
        if let Some(send) = send {
            if report.elapsed() >= Duration::from_millis(100) {
                let _ = send.send(Event::Progress(done));
                report = Instant::now();
            }
        }
    }
    if done > 0 {
        if let Some(send) = send {
            let _ = send.send(Event::Progress(done));
        }
    }
    Ok(())
}













