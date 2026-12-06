use crate::transfer_stage::{self as stage, Checkpoint, Slot, Stamp};
use anyhow::{bail, Context, Result};
use rustls::{pki_types::ServerName, ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use std::{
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

#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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
    WriteText,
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
}

pub enum Event {
    Ready,
    Listed(String, Vec<Entry>),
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
    Closed,
}

#[derive(Debug)]
enum FtpDetail {
    Reply(u16),
    Passive(u16),
    Active(u16),
    UnsupportedLocal(String),
    UnsupportedRemote(String),
    UnknownType(String),
    Redirected(String),
    Size(u16),
    Modified(u16),
    Upload(String),
}
impl std::fmt::Display for FtpDetail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let message = match self {
            Self::Reply(code) => crate::tr_format!("msg.c01b42ce3a6524f6", code),
            Self::Passive(code) => crate::tr_format!("msg.ecabf375256a4c8c", code),
            Self::Active(code) => crate::tr_format!("msg.2087236fd5ef5c6f", code = code),
            Self::UnsupportedLocal(path) => crate::tr_format!("msg.aae0f4fdb0db9178", path),
            Self::UnsupportedRemote(name) => crate::tr_format!("msg.11daf88f3015422d", name),
            Self::UnknownType(name) => crate::tr_format!("msg.d647356c4b792d87", name),
            Self::Redirected(expected) => {
                crate::tr_format!("msg.4ace8364817ed005", expected = expected)
            }
            Self::Size(code) => crate::tr_format!("msg.27fce6a40d328657", code = code),
            Self::Modified(code) => crate::tr_format!("msg.5c00957474422807", code = code),
            Self::Upload(name) => crate::tr_format!("msg.31dcc3dafbd1cd9d", name = name),
        };
        f.write_str(&message)
    }
}
impl std::error::Error for FtpDetail {}

pub struct Connection {
    pub requests: SyncSender<Action>,
    pub events: Receiver<Event>,
    stop: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
    sockets: Arc<Mutex<Sockets>>,
    worker: Option<thread::JoinHandle<()>>,
}

#[derive(Default)]
struct Sockets {
    control: Option<TcpStream>,
    data: Option<TcpStream>,
}

impl Connection {
    pub fn start(
        host: String,
        port: u16,
        user: String,
        password: Zeroizing<String>,
        security: Security,
        active: bool,
    ) -> Self {
        let (requests, receive) = mpsc::sync_channel(1);
        let (send, events) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = Arc::new(AtomicBool::new(false));
        let sockets = Arc::new(Mutex::new(Sockets::default()));
        let worker_stop = stop.clone();
        let worker_cancel = cancel.clone();
        let worker_sockets = sockets.clone();
        let worker = thread::spawn(move || {
            let run = || -> Result<()> {
                let mut ftp = Client::connect(
                    &host,
                    port,
                    &user,
                    &password,
                    security,
                    active,
                    &worker_stop,
                    &worker_cancel,
                    &worker_sockets,
                )?;
                drop(password);
                send.send(Event::Ready)?;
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
                while !worker_stop.load(Ordering::Relaxed) {
                    if ftp.unsynchronized {
                        break;
                    }
                    let action = match receive.recv_timeout(Duration::from_millis(200)) {
                        Ok(action) => action,
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    };
                    let result = ftp.execute(action, &send);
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
            let _ = send.send(Event::Closed);
        });
        Self {
            requests,
            events,
            stop,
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
        if let Ok(sockets) = self.sockets.lock() {
            if let Some(data) = &sockets.data {
                let _ = data.shutdown(Shutdown::Both);
            }
        }
    }

    pub(crate) fn abort_connection(&self) {
        self.cancel.store(true, Ordering::Release);
        self.stop.store(true, Ordering::Release);
        if let Ok(sockets) = self.sockets.lock() {
            for socket in [&sockets.control, &sockets.data].into_iter().flatten() {
                let _ = socket.shutdown(Shutdown::Both);
            }
        }
    }

    pub(crate) fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    pub(crate) fn shutdown_and_wait(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Ok(sockets) = self.sockets.lock() {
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
        if let Ok(sockets) = self.sockets.lock() {
            for socket in [&sockets.control, &sockets.data].into_iter().flatten() {
                let _ = socket.shutdown(Shutdown::Both);
            }
        }
    }
}

struct Reply {
    code: u16,
    line: String,
}

impl Reply {
    fn require(self, codes: &[u16]) -> Result<Self> {
        if codes.contains(&self.code) {
            Ok(self)
        } else {
            bail!(FtpDetail::Reply(self.code));
        }
    }
}

struct Tls {
    config: Arc<ClientConfig>,
    name: ServerName<'static>,
}

impl Tls {
    fn new(host: &str) -> Result<Self> {
        let name = ServerName::try_from(host.to_owned())
            .context(crate::file_ops::LocalizedFileError("msg.d5b92661074e35dd"))?;
        let mut roots = RootCertStore::empty();
        let (loaded, _) =
            roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        if loaded == 0 {
            bail!(crate::file_ops::LocalizedFileError("msg.a17e256195ed0b27"));
        }
        let config =
            ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()?
                .with_root_certificates(roots)
                .with_no_client_auth();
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

    fn finish_upload(&mut self) -> io::Result<()> {
        if let Self::Encrypted(tls) = self {
            tls.conn.send_close_notify();
            tls.flush()?;
        }
        self.socket().shutdown(Shutdown::Write)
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
}

enum DataConnection {
    Passive(TcpStream),
    Active { listener: TcpListener, peer: IpAddr },
}

impl<'a> Client<'a> {
    fn is_cancelled(&self) -> bool {
        self.stop.load(Ordering::Relaxed) || self.cancel.load(Ordering::Acquire)
    }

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
        validate_arg(user)?;
        validate_arg(password)?;
        let host = host.trim_start_matches('[').trim_end_matches(']');
        if stop.load(Ordering::Relaxed) {
            bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
        }
        let stream = configure_socket(crate::network_proxy::connect(
            host,
            port,
            Duration::from_secs(8),
        )?)?;
        sockets
            .lock()
            .map_err(|_| {
                anyhow::anyhow!(crate::file_ops::LocalizedFileError("msg.4ffecb487a645257"))
            })?
            .control = Some(stream.try_clone()?);
        let tls = if security == Security::Plain {
            None
        } else {
            Some(Tls::new(host)?)
        };
        let stream = if security == Security::Implicit {
            tls.as_ref()
                .context(crate::file_ops::LocalizedFileError("msg.7f09e455588b6228"))?
                .connect(stream)?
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
        };
        let mut greeting = ftp.reply()?;
        if greeting.code == 120 {
            greeting = ftp.reply()?;
        }
        greeting.require(&[220])?;
        if security == Security::Explicit {
            ftp.command("AUTH", Some("TLS"))?
                .require(&[234])
                .context(crate::file_ops::LocalizedFileError("msg.5fc18782e285b18f"))?;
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
        }
        let user = ftp.command("USER", Some(user))?.require(&[230, 331])?;
        if user.code == 331 {
            ftp.command("PASS", Some(password))?.require(&[230, 202])?;
        }
        if security != Security::Plain {
            ftp.command("PBSZ", Some("0"))?.require(&[200])?;
            ftp.command("PROT", Some("P"))?
                .require(&[200])
                .context(crate::file_ops::LocalizedFileError("msg.a722e68192d2cba4"))?;
        }
        ftp.command("TYPE", Some("I"))?.require(&[200])?;
        Ok(ftp)
    }

    fn reply(&mut self) -> Result<Reply> {
        let first = read_control_line(&mut self.control)?;
        let code: u16 = std::str::from_utf8(
            first
                .get(..3)
                .context(crate::file_ops::LocalizedFileError("msg.82b5d939178a1a50"))?,
        )?
        .parse()?;
        let separator = first
            .get(3)
            .copied()
            .context(crate::file_ops::LocalizedFileError("msg.53c699f0c8851166"))?;
        if separator == b' ' {
            return Ok(Reply {
                code,
                line: String::from_utf8_lossy(&first[4..]).into_owned(),
            });
        }
        if separator != b'-' {
            bail!(crate::file_ops::LocalizedFileError("msg.a109f9775b10d3db"));
        }
        for _ in 0..256 {
            let line = read_control_line(&mut self.control)?;
            if line.get(..3) == first.get(..3) && line.get(3) == Some(&b' ') {
                return Ok(Reply {
                    code,
                    line: String::from_utf8_lossy(&line[4..]).into_owned(),
                });
            }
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
        let peer = self.control.get_ref().socket().peer_addr()?;
        let uses_proxy = crate::network_proxy::connection_uses_proxy(&self.host);
        let reply = self.command("EPSV", None)?;
        let port = if reply.code == 229 {
            epsv_port(&reply.line)?
        } else if allow_pasv_fallback(&self.host, peer.ip(), uses_proxy)
            && matches!(reply.code, 500 | 501 | 502 | 504 | 522)
        {
            let reply = self.command("PASV", None)?.require(&[227])?;
            pasv_port(&reply.line)?
        } else {
            bail!(FtpDetail::Passive(reply.code));
        };
        if port == 0 {
            bail!(crate::file_ops::LocalizedFileError("msg.e3ef2c498b1cd4f0"));
        }
        let destination = if uses_proxy {
            self.host.clone()
        } else {
            peer.ip().to_string()
        };
        configure_socket(crate::network_proxy::connect(
            &destination,
            port,
            Duration::from_secs(8),
        )?)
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
            (code, _) => bail!(FtpDetail::Active(code)),
        }
        Ok(DataConnection::Active { listener, peer })
    }

    fn transfer<T>(
        &mut self,
        verb: &str,
        path: Option<&str>,
        work: impl FnOnce(&mut Stream) -> Result<T>,
    ) -> Result<Option<T>> {
        let connection = if self.active && !crate::network_proxy::connection_uses_proxy(&self.host)
        {
            self.active_listener()?
        } else {
            DataConnection::Passive(self.passive()?)
        };
        let result = self.transfer_on(connection, verb, path, work);
        if let Ok(mut sockets) = self.sockets.lock() {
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
        work: impl FnOnce(&mut Stream) -> Result<T>,
    ) -> Result<Option<T>> {
        let reply = self.command(verb, path)?;
        if matches!(reply.code, 500 | 501 | 502 | 504) {
            return Ok(None);
        }
        reply.require(&[125, 150])?;
        self.unsynchronized = true;
        let socket = match connection {
            DataConnection::Passive(socket) => socket,
            DataConnection::Active { listener, peer } => {
                accept_data(listener, peer, self.stop, self.cancel)?
            }
        };
        {
            let mut sockets = self.sockets.lock().map_err(|_| {
                anyhow::anyhow!(crate::file_ops::LocalizedFileError("msg.4ffecb487a645257"))
            })?;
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
                if matches!(verb, "STOR" | "APPE") {
                    data.finish_upload()?;
                }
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
            parse_mlsd_checked(&bytes)?
        } else if let Some(bytes) =
            self.transfer("LIST", None, |data| read_listing(data, stop, cancel))?
        {
            parse_list(&bytes)?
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
            Action::WriteText => {
                bail!(crate::file_ops::LocalizedFileError("msg.9ffe06a013ed3445"));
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
        let expected = format!("{}/{}", parent.trim_end_matches('/'), name);
        let mut entered = self.command("CWD", Some(name))?;
        if create && entered.code == 550 {
            self.command("MKD", Some(name))?.require(&[257])?;
            entered = self.command("CWD", Some(name))?;
        }
        entered.require(&[250])?;
        let result = self.current_directory().and_then(|actual| {
            if actual.trim_end_matches('/') != expected {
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
        pwd(&self.command("PWD", None)?.require(&[257])?.line)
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
            verify_prefix(data, &mut file, stamp.size, stop, cancel)?;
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
        let previous = slot.load()?;
        let (part, offset) = if let Some(previous) = previous.filter(|_| resume) {
            previous.verify_source(stamp)?;
            let part = upload_part(&previous);
            let offset = self.remote_size(&part)?.unwrap_or(0);
            if offset > stamp.size {
                bail!(crate::file_ops::LocalizedFileError("msg.94d3335c1eaf933b"));
            }
            (part, offset)
        } else {
            if let Some(previous) = slot.load()? {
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
        };
        let stop = self.stop;
        let cancel = self.cancel;
        let result = (|| -> Result<()> {
            if offset > 0 {
                self.transfer("RETR", Some(&part), |data| {
                    verify_prefix(data, &mut source, offset, stop, cancel)?;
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
            self.rename(&part, remote)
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
        let slot = self.download_slot(remote, local)?;
        let (part, mut output, offset) = stage::prepare_download(
            &slot,
            local,
            Stamp {
                size,
                modified_ns: None,
            },
            true,
        )?;
        if offset > size {
            bail!(crate::file_ops::LocalizedFileError("msg.74b5ab0d1c88158c"));
        }
        let stop = self.stop;
        let cancel = self.cancel;
        self.transfer("RETR", Some(remote), |data| {
            verify_prefix(data, &mut output, offset, stop, cancel)?;
            output.seek(SeekFrom::Start(offset))?;
            copy_from(data, &mut output, offset, Some(size), send, stop, cancel)
        })?
        .context(crate::file_ops::LocalizedFileError("msg.47b6c75e94bf30a8"))?;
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

    fn remote_size(&mut self, remote: &str) -> Result<Option<u64>> {
        let reply = self.command("SIZE", Some(remote))?;
        match reply.code {
            213 => Ok(Some(reply.line.trim().parse().context(
                crate::file_ops::LocalizedFileError("msg.e36530d9178a6388"),
            )?)),
            500 | 501 | 502 | 504 | 550 => Ok(None),
            code => bail!(FtpDetail::Size(code)),
        }
    }

    fn remote_modified(&mut self, remote: &str) -> Result<Option<String>> {
        let reply = self.command("MDTM", Some(remote))?;
        match reply.code {
            213 => Ok(Some(reply.line)),
            500 | 501 | 502 | 504 | 550 => Ok(None),
            code => bail!(FtpDetail::Modified(code)),
        }
    }
}

fn upload_part(checkpoint: &Checkpoint) -> String {
    let path = checkpoint.remote_path("file");
    path.rsplit('/')
        .next()
        .expect("checkpoint produces a file name")
        .into()
}

fn configure_socket(socket: TcpStream) -> io::Result<TcpStream> {
    socket.set_nonblocking(false)?;
    socket.set_read_timeout(Some(Duration::from_secs(15)))?;
    socket.set_write_timeout(Some(Duration::from_secs(15)))?;
    Ok(socket)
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

fn pasv_port(line: &str) -> Result<u16> {
    let bytes = parentheses(line)?
        .split(',')
        .map(|byte| byte.trim().parse::<u8>())
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let [_, _, _, _, high, low] = bytes.as_slice() else {
        bail!(crate::file_ops::LocalizedFileError("msg.06c3e29be2588350"));
    };
    Ok(u16::from_be_bytes([*high, *low]))
}

fn pwd(line: &str) -> Result<String> {
    let mut chars = line
        .strip_prefix('"')
        .context(crate::file_ops::LocalizedFileError("msg.199c22a715b46b97"))?
        .chars()
        .peekable();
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
    bail!(crate::file_ops::LocalizedFileError("msg.5c83977c844334a0"))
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

fn parse_mlsd_checked(data: &[u8]) -> Result<Vec<Entry>> {
    let mut names = std::collections::BTreeSet::new();
    for raw in data
        .split(|&byte| byte == b'\n')
        .filter(|raw| !raw.is_empty())
    {
        let line = std::str::from_utf8(raw.strip_suffix(b"\r").unwrap_or(raw))
            .context(crate::file_ops::LocalizedFileError("msg.c85df52b2241becd"))?;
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
        if kind.eq_ignore_ascii_case("cdir") || kind.eq_ignore_ascii_case("pdir") {
            continue;
        }
        validate_name(name)?;
        if !names.insert(name) {
            bail!(crate::file_ops::LocalizedFileError("msg.585e481c22772371"));
        }
    }
    Ok(parse_mlsd(data))
}

fn parse_mlsd(data: &[u8]) -> Vec<Entry> {
    data.split(|&byte| byte == b'\n')
        .filter_map(|line| {
            let line = std::str::from_utf8(line.strip_suffix(b"\r").unwrap_or(line)).ok()?;
            let (facts, name) = line.split_once(' ')?;
            validate_name(name).ok()?;
            let mut directory = None;
            let mut size = None;
            for (key, value) in facts.split(';').filter_map(|fact| fact.split_once('=')) {
                if key.eq_ignore_ascii_case("type") {
                    if value.eq_ignore_ascii_case("dir") {
                        directory = Some(true);
                    } else if value.eq_ignore_ascii_case("file") {
                        directory = Some(false);
                    } else if value.eq_ignore_ascii_case("cdir")
                        || value.eq_ignore_ascii_case("pdir")
                    {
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
        })
        .collect()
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
    let mut rest = line;
    let mut fields = [""; 8];
    for slot in &mut fields {
        rest = rest.trim_start_matches([' ', '\t']);
        let end = rest.find([' ', '\t'])?;
        *slot = &rest[..end];
        rest = &rest[end..];
    }
    let size = if matches!(kind, b'b' | b'c') && fields[4].ends_with(',') {
        let major = fields[4].strip_suffix(',')?;
        if major.parse::<u64>().is_err() || fields[5].parse::<u64>().is_err() {
            return None;
        }
        rest = rest.trim_start_matches([' ', '\t']);
        let end = rest.find([' ', '\t'])?;
        rest = &rest[end..];
        None
    } else if matches!(kind, b'b' | b'c') && fields[4].contains(',') {
        let (major, minor) = fields[4].split_once(',')?;
        if major.parse::<u64>().is_err() || minor.parse::<u64>().is_err() {
            return None;
        }
        None
    } else {
        Some(fields[4].parse::<u64>().ok()?)
    };
    let name_raw = rest
        .strip_prefix(' ')
        .unwrap_or(rest.trim_start_matches([' ', '\t']));
    if name_raw.is_empty() {
        return None;
    }
    let name = if kind == b'l' {
        name_raw.split_once(" -> ").map(|(left, _)| left).unwrap_or(name_raw)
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

fn parse_windows_list_line(line: &str) -> Option<Result<Option<Entry>>> {
    let mut rest = line.trim_start_matches([' ', '\t']);
    let date_end = rest.find([' ', '\t'])?;
    let date = &rest[..date_end];
    if date.split('-').count() != 3
        || !date.bytes().all(|b| b.is_ascii_digit() || b == b'-')
    {
        return None;
    }
    rest = rest[date_end..].trim_start_matches([' ', '\t']);
    let time_end = rest.find([' ', '\t'])?;
    let time = &rest[..time_end];
    if !time.contains(':') {
        return None;
    }
    rest = rest[time_end..].trim_start_matches([' ', '\t']);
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
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("total ").or_else(|| trimmed.strip_prefix("TOTAL ")) {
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

fn verify_prefix(
    input: &mut impl Read,
    saved: &mut impl Read,
    mut remaining: u64,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<()> {
    let mut remote = [0; 32 * 1024];
    let mut local = [0; 32 * 1024];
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
    }
    Ok(())
}











