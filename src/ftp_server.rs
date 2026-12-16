#![cfg_attr(not(test), allow(dead_code))]

use anyhow::{bail, Context, Result};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use rand_core::{OsRng, RngCore};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io::{self, Read, Write},
    net::{IpAddr, SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;

const MAX_UPLOAD_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_UPLOAD_DURATION: Duration = Duration::from_secs(900);
const MAX_AUTH_FAILURES: u32 = 5;
const AUTH_LOCKOUT_WINDOW: Duration = Duration::from_secs(60);
const AUTH_FAILURE_DELAY: Duration = Duration::from_millis(200);
const MAX_TRACKED_AUTH_IPS: usize = 1024;


pub struct Server {
    pub address: SocketAddr,
    stop: Arc<AtomicBool>,
    worker: JoinHandle<()>,
    failure: Arc<Mutex<Option<io::Error>>>,
    listener_released: Arc<AtomicBool>,
    
}

struct Settings {
    root: Dir,
    user: String,
    password: [u8; 32],
    writable: bool,
    uploads: Mutex<std::collections::HashSet<PathBuf>>,
    upload_budget: (u64, Duration),
    auth_failures: Mutex<HashMap<IpAddr, (u32, Instant)>>,
}

impl Settings {
    fn is_rate_limited(&self, ip: IpAddr) -> bool {
        let mut failures = self
            .auth_failures
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(&(count, last)) = failures.get(&ip) {
            if last.elapsed() < AUTH_LOCKOUT_WINDOW {
                return count >= MAX_AUTH_FAILURES;
            }
            failures.remove(&ip);
        }
        false
    }

    fn record_auth_failure(&self, ip: IpAddr) -> bool {
        let mut failures = self
            .auth_failures
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = Instant::now();
        if failures.len() >= MAX_TRACKED_AUTH_IPS {
            failures.retain(|_, (_, last)| last.elapsed() < AUTH_LOCKOUT_WINDOW);
            if failures.len() >= MAX_TRACKED_AUTH_IPS {
                failures.clear();
            }
        }
        let entry = failures.entry(ip).or_insert((0, now));
        if entry.1.elapsed() >= AUTH_LOCKOUT_WINDOW {
            *entry = (1, now);
        } else {
            entry.0 = entry.0.saturating_add(1);
            entry.1 = now;
        }
        entry.0 >= MAX_AUTH_FAILURES
    }

    fn clear_auth_failures(&self, ip: IpAddr) {
        let mut failures = self
            .auth_failures
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        failures.remove(&ip);
    }
}

struct ZeroizingControlReader {
    stream: TcpStream,
    buf: zeroize::Zeroizing<Vec<u8>>,
    pos: usize,
    cap: usize,
}

impl ZeroizingControlReader {
    fn new(stream: TcpStream) -> Self {
        Self {
            stream,
            buf: zeroize::Zeroizing::new(vec![0u8; 4096]),
            pos: 0,
            cap: 0,
        }
    }

    fn get_ref(&self) -> &TcpStream {
        &self.stream
    }

    fn get_mut(&mut self) -> &mut TcpStream {
        &mut self.stream
    }

    fn read_byte(&mut self) -> io::Result<Option<u8>> {
        if self.pos >= self.cap {
            self.pos = 0;
            self.cap = self.stream.read(&mut self.buf)?;
            if self.cap == 0 {
                return Ok(None);
            }
        }
        let byte = self.buf[self.pos];
        self.buf[self.pos] = 0;
        self.pos += 1;
        Ok(Some(byte))
    }
}

impl Server {
    pub fn start(
        address: SocketAddr,
        root: &Path,
        lifetime: Duration,
        user: String,
        password: &str,
        writable: bool,
    ) -> Result<Self> {
        Self::start_authorized(address, root, lifetime, user, password, writable, None)
    }

    pub(crate) fn start_authorized(
        address: SocketAddr,
        root: &Path,
        lifetime: Duration,
        user: String,
        password: &str,
        writable: bool,
        permit: Option<crate::server_exposure::Permit>,
    ) -> Result<Self> {
        if !crate::enterprise_policy::current().allow_local_servers {
            bail!(crate::server_text::Text("msg.596ebff47c93b467"));
        }
        crate::server_exposure::require("FTP", address.into(), permit)?;
        if user.is_empty() || password.is_empty() {
            bail!(crate::server_text::Text("msg.2aad167511643d07"));
        }
        crate::ftp::validate_arg(&user)?;
        crate::ftp::validate_arg(password)?;
        let upload_budget = (MAX_UPLOAD_BYTES, MAX_UPLOAD_DURATION);
        
        let settings = Arc::new(Settings {
            root: Dir::open_ambient_dir(root, ambient_authority())
                .context(crate::server_text::Text("msg.38ba319dd028f02b"))?,
            user,
            password: Sha256::digest(password.as_bytes()).into(),
            writable,
            uploads: Mutex::new(Default::default()),
            upload_budget,
            auth_failures: Mutex::new(HashMap::new()),
        });
        let listener =
            TcpListener::bind(address).context(crate::server_text::Text("msg.9a6b9ac79fe6dc74"))?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let signal = stop.clone();
        let listener_released = Arc::new(AtomicBool::new(false));
        let worker_released = listener_released.clone();
        let failure = Arc::new(Mutex::new(None));
        let worker_failure = failure.clone();
        
        
        let worker = thread::Builder::new()
            .name("codebase-ftp".into())
            .spawn(move || {
                let deadline = Instant::now() + lifetime;
                let mut clients: Vec<JoinHandle<()>> = Vec::new();
                let mut accept_errors = 0usize;
                while !signal.load(Ordering::Relaxed) && Instant::now() < deadline {
                    clients.retain(|client| !client.is_finished());
                    let accepted = listener.accept();
                    
                    if accepted.is_ok() {
                        accept_errors = 0;
                    }
                    match accepted {
                        Ok((mut socket, peer)) if settings.is_rate_limited(peer.ip()) => {
                            let _ = socket.set_write_timeout(Some(Duration::from_millis(50)));
                            let _ = socket.write_all(b"421 Too many failed login attempts\r\n");
                        }
                        Ok((socket, peer)) if clients.len() < 12 => {
                            let settings = settings.clone();
                            let signal = signal.clone();
                            if let Ok(client) = thread::Builder::new()
                                .name("codebase-ftp-client".into())
                                .spawn(move || {
                                    let _ = Session::serve(socket, peer, &settings, &signal);
                                })
                            {
                                clients.push(client);
                            }
                        }
                        Ok((mut socket, _)) => {
                            let _ = socket.set_write_timeout(Some(Duration::from_millis(100)));
                            let _ = socket.write_all(b"421 Server busy\r\n");
                        }
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(25))
                        }
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                        Err(error)
                            if matches!(
                                error.kind(),
                                io::ErrorKind::ConnectionAborted
                                    | io::ErrorKind::ConnectionReset
                                    | io::ErrorKind::TimedOut
                            ) && accept_errors < 7 =>
                        {
                            accept_errors += 1;
                            thread::sleep(Duration::from_millis(25));
                        }
                        Err(error) => {
                            *worker_failure
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(error);
                            break;
                        }
                    }
                }
                signal.store(true, Ordering::Relaxed);
                drop(listener);
                worker_released.store(true, Ordering::Release);
                for client in clients {
                    let _ = client.join();
                }
            })?;
        Ok(Self {
            address,
            stop,
            worker,
            failure,
            listener_released,
            
        })
    }

    
    pub fn take_error(&self) -> Option<io::Error> {
        self.failure
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }

    pub fn finished(&self) -> bool {
        self.worker.is_finished()
    }
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
        let deadline = Instant::now() + Duration::from_millis(250);
        while !self.listener_released.load(Ordering::Acquire) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
    }
}

struct Session<'a> {
    control: ZeroizingControlReader,
    settings: &'a Settings,
    stop: &'a AtomicBool,
    peer: SocketAddr,
    cwd: Vec<String>,
    passive: Option<TcpListener>,
    rename: Option<PathBuf>,
    binary: bool,
}

impl<'a> Session<'a> {
    fn serve(
        socket: TcpStream,
        peer: SocketAddr,
        settings: &'a Settings,
        stop: &'a AtomicBool,
    ) -> Result<()> {
        configure(&socket)?;
        let mut session = Self {
            control: ZeroizingControlReader::new(socket),
            settings,
            stop,
            peer,
            cwd: Vec::new(),
            passive: None,
            rename: None,
            binary: false,
        };
        session.reply("220 QUASAR FTP ready")?;
        let mut user_matches = false;
        let mut authenticated = false;
        let mut attempts = 0;
        let auth_deadline = Instant::now() + Duration::from_secs(30);
        while !stop.load(Ordering::Relaxed) {
            let bytes = read_command_with_deadlines(
                &mut session.control,
                stop,
                Instant::now() + Duration::from_secs(if authenticated { 300 } else { 30 }),
                Duration::from_secs(10),
                if authenticated {
                    None
                } else {
                    Some(auth_deadline)
                },
            )?;
            if bytes.is_empty() {
                break;
            }
            if bytes.len() > 8192 || !bytes.ends_with(b"\r\n") {
                session.reply("500 Invalid command line")?;
                break;
            }
            let line = std::str::from_utf8(&bytes[..bytes.len() - 2])?;
            let (verb, argument) = line.split_once(' ').unwrap_or((line, ""));
            if argument.chars().any(char::is_control) {
                session.reply("501 Invalid argument")?;
                continue;
            }
            let verb = verb.to_ascii_uppercase();
            match verb.as_str() {
                "QUIT" => {
                    session.reply("221 Goodbye")?;
                    break;
                }
                "USER" => {
                    authenticated = false;
                    session.cwd.clear();
                    session.passive = None;
                    session.rename = None;
                    user_matches = argument == settings.user;
                    session.reply("331 Password required")?;
                }
                "PASS" => {
                    if settings.is_rate_limited(session.peer.ip()) {
                        session.reply("421 Too many failed login attempts")?;
                        break;
                    }
                    let supplied: [u8; 32] = Sha256::digest(argument.as_bytes()).into();
                    authenticated = user_matches & bool::from(supplied.ct_eq(&settings.password));
                    if authenticated {
                        attempts = 0;
                        settings.clear_auth_failures(session.peer.ip());
                        session.reply("230 Logged in")?;
                    } else {
                        let locked = settings.record_auth_failure(session.peer.ip());
                        thread::sleep(AUTH_FAILURE_DELAY);
                        attempts += 1;
                        if locked {
                            session.reply("421 Too many failed login attempts")?;
                            break;
                        }
                        session.reply("530 Login incorrect")?;
                        if attempts >= 3 {
                            break;
                        }
                    }
                }
                "AUTH" => session.reply("502 TLS unavailable")?,
                "FEAT" => session.reply(
                    "211-Features\r\n EPSV\r\n MLST type*;size*;\r\n SIZE\r\n UTF8\r\n211 End",
                )?,
                _ if !authenticated => session.reply("530 Log in first")?,
                _ => session.command(&verb, argument)?,
            }
        }
        Ok(())
    }

    fn reply(&mut self, reply: &str) -> io::Result<()> {
        writeln!(self.control.get_mut(), "{reply}\r")
    }

    fn command(&mut self, verb: &str, argument: &str) -> Result<()> {
        if verb != "RNTO" && verb != "RNFR" {
            self.rename = None;
        }
        match verb {
            "NOOP" => self.reply("200 OK")?,
            "SYST" => self.reply("215 UNIX Type: L8")?,
            "TYPE" if matches!(argument, "I" | "A") => {
                self.binary = argument == "I";
                self.reply("200 Type accepted")?;
            }
            "OPTS" if argument.eq_ignore_ascii_case("UTF8 ON") => self.reply("200 UTF8 enabled")?,
            "PWD" => self.reply(&format!(
                "257 \"{}\" is current directory",
                format!("/{}", self.cwd.join("/")).replace('"', "\"\"")
            ))?,
            "CWD" | "CDUP" => {
                let path = self.resolve(if verb == "CDUP" { ".." } else { argument });
                match path {
                    Ok((components, path))
                        if self
                            .settings
                            .root
                            .symlink_metadata(&path)
                            .is_ok_and(|m| m.is_dir()) =>
                    {
                        self.cwd = components;
                        self.reply("250 Directory changed")?;
                    }
                    _ => self.reply("550 Directory unavailable")?,
                }
            }
            "EPSV" | "PASV" => self.open_passive(verb)?,
            "MLSD" | "NLST" | "LIST" => self.list(verb, argument)?,
            "SIZE" => match self
                .resolve(argument)
                .ok()
                .and_then(|(_, path)| self.settings.root.symlink_metadata(path).ok())
            {
                Some(info) if info.is_file() => self.reply(&format!("213 {}", info.len()))?,
                _ => self.reply("550 File unavailable")?,
            },
            "RETR" | "STOR" if !self.binary => self.reply("504 Use TYPE I for file transfers")?,
            "RETR" => self.download(argument)?,
            "STOR" if self.settings.writable => self.upload(argument)?,
            "MKD" | "RMD" | "DELE" | "RNFR" | "RNTO" if self.settings.writable => {
                self.modify(verb, argument)?
            }
            "STOR" | "MKD" | "RMD" | "DELE" | "RNFR" | "RNTO" => {
                self.reply("550 Server is read only")?
            }
            _ => self.reply("502 Command unavailable")?,
        }
        Ok(())
    }

    fn resolve(&self, input: &str) -> Result<(Vec<String>, PathBuf)> {
        let mut components = if input.starts_with('/') {
            Vec::new()
        } else {
            self.cwd.clone()
        };
        for part in input.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    components.pop();
                }
                name => {
                    crate::files::local_child(Path::new("."), name)?;
                    components.push(name.into());
                }
            }
        }
        let mut path = PathBuf::from(".");
        for part in &components {
            path.push(part);
        }
        if self
            .settings
            .uploads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&path)
        {
            bail!(crate::i18n::text("msg.84755471d736ff54"));
        }
        Ok((components, path))
    }

    fn open_passive(&mut self, verb: &str) -> Result<()> {
        self.passive = None;
        let mut address = self.control.get_ref().local_addr()?;
        if verb == "PASV" && address.is_ipv6() {
            return Ok(self.reply("522 Use EPSV with IPv6")?);
        }
        address.set_port(0);
        let listener = TcpListener::bind(address)?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;
        if verb == "EPSV" {
            self.reply(&format!(
                "229 Entering Extended Passive Mode (|||{}|)",
                address.port()
            ))?;
        } else if let IpAddr::V4(ip) = address.ip() {
            let [a, b, c, d] = ip.octets();
            let [high, low] = address.port().to_be_bytes();
            self.reply(&format!(
                "227 Entering Passive Mode ({a},{b},{c},{d},{high},{low})"
            ))?;
        }
        self.passive = Some(listener);
        Ok(())
    }

    fn data(&mut self) -> Result<Option<TcpStream>> {
        let Some(listener) = self.passive.take() else {
            self.reply("425 Enter passive mode first")?;
            return Ok(None);
        };
        self.reply("150 Opening data connection")?;
        let deadline = Instant::now() + Duration::from_secs(5);
        while !self.stop.load(Ordering::Relaxed) && Instant::now() < deadline {
            match listener.accept() {
                Ok((socket, address)) if address.ip() == self.peer.ip() => {
                    configure(&socket)?;
                    return Ok(Some(socket));
                }
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(25))
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error.into()),
            }
        }
        self.reply("425 Data connection unavailable")?;
        Ok(None)
    }

    fn list(&mut self, verb: &str, argument: &str) -> Result<()> {
        let Ok((_, path)) = self.resolve(argument) else {
            return Ok(self.reply("550 Directory unavailable")?);
        };
        let Ok(entries) = self.settings.root.read_dir(&path) else {
            return Ok(self.reply("550 Directory unavailable")?);
        };
        let Some(mut socket) = self.data()? else {
            return Ok(());
        };
        let result = (|| -> Result<()> {
            for entry in entries {
                if self.stop.load(Ordering::Relaxed) {
                    bail!(crate::i18n::text("msg.de693670a1779470"));
                }
                let entry = entry?;
                let Ok(name) = entry.file_name().into_string() else {
                    continue;
                };
                if self
                    .settings
                    .uploads
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .contains(&path.join(&name))
                {
                    continue;
                }
                if crate::files::local_child(Path::new("."), &name).is_err() {
                    continue;
                }
                let kind = entry.file_type()?;
                if !kind.is_dir() && !kind.is_file() {
                    continue;
                }
                let size = if kind.is_file() {
                    entry.metadata()?.len()
                } else {
                    0
                };
                match verb {
                    "MLSD" => write!(
                        socket,
                        "type={};size={size}; {name}\r\n",
                        if kind.is_dir() { "dir" } else { "file" }
                    )?,
                    "LIST" => write!(
                        socket,
                        "{}rw-r--r-- 1 ftp ftp {size} {} {name}\r\n",
                        if kind.is_dir() { 'd' } else { '-' },
                        chrono::DateTime::<chrono::Utc>::from(
                            entry.metadata()?.modified()?.into_std()
                        )
                        .format("%b %d %Y")
                    )?,
                    _ => write!(socket, "{name}\r\n")?,
                }
            }
            Ok(())
        })();
        drop(socket);
        self.reply(if result.is_ok() {
            "226 Transfer complete"
        } else {
            "426 Transfer aborted"
        })?;
        Ok(())
    }

    fn download(&mut self, argument: &str) -> Result<()> {
        let Ok((_, path)) = self.resolve(argument) else {
            return Ok(self.reply("550 File unavailable")?);
        };
        let settings = self.settings;
        let root = &settings.root;
        if !root
            .symlink_metadata(&path)
            .is_ok_and(|info| info.is_file())
        {
            return Ok(self.reply("550 File unavailable")?);
        }
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use cap_std::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NONBLOCK);
        }
        let Ok(mut file) = root.open_with(path, &options) else {
            return Ok(self.reply("550 File unavailable")?);
        };
        if !file.metadata()?.is_file() {
            return Ok(self.reply("550 File unavailable")?);
        }
        let Some(mut socket) = self.data()? else {
            return Ok(());
        };
        let result = transfer_bytes(&mut file, &mut socket, self.stop);
        drop(socket);
        self.reply(if result.is_ok() {
            "226 Transfer complete"
        } else {
            "426 Transfer aborted"
        })?;
        Ok(())
    }

    fn upload(&mut self, argument: &str) -> Result<()> {
        let Ok((_, path)) = self.resolve(argument) else {
            return Ok(self.reply("550 Invalid target")?);
        };
        let settings = self.settings;
        let root = &settings.root;
        if path.file_name().is_none() || root.symlink_metadata(&path).is_ok() {
            return Ok(self.reply("550 Target already exists")?);
        }
        let mut random = [0; 16];
        OsRng
            .try_fill_bytes(&mut random)
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.a2df143029316b1b")))?;
        let part = path.with_file_name(format!(".ftp-{:032x}.part", u128::from_be_bytes(random)));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use cap_std::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let Ok(mut file) = root.open_with(&part, &options) else {
            return Ok(self.reply("550 Cannot create temporary file")?);
        };
        self.settings
            .uploads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(part.clone());
        let result = (|| -> Result<bool> {
            let Some(mut socket) = self.data()? else {
                return Ok(false);
            };
            transfer_bytes_limited(
                &mut socket,
                &mut file,
                self.stop,
                settings.upload_budget.0,
                settings.upload_budget.1,
            )?;
            file.sync_all()?;
            drop(file);
            anyhow::ensure!(
                !self.stop.load(Ordering::Relaxed),
                crate::server_text::Text("msg.de693670a1779470")
            );
            root.hard_link(&part, root, &path)?;
            Ok(true)
        })();
        let _ = root.remove_file(&part);
        self.settings
            .uploads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&part);
        match result {
            Ok(true) => self.reply("226 Transfer complete")?,
            Ok(false) => {}
            Err(_) => self.reply("451 Cannot save file")?,
        }
        Ok(())
    }

    fn modify(&mut self, verb: &str, argument: &str) -> Result<()> {
        if verb == "RNFR" {
            self.rename = None;
        }
        let Ok((parts, path)) = self.resolve(argument) else {
            return Ok(self.reply("550 Invalid path")?);
        };
        if parts.is_empty() {
            return Ok(self.reply("550 Root cannot be modified")?);
        }
        let root = &self.settings.root;
        let outcome = match verb {
            "MKD" => root.create_dir(&path),
            "RMD" => root.remove_dir(&path),
            "DELE" => root.remove_file(&path),
            "RNFR" => {
                if root
                    .symlink_metadata(&path)
                    .is_ok_and(|stat| stat.is_file() || stat.is_dir())
                {
                    self.rename = Some(path);
                    self.reply("350 Send RNTO")?;
                } else {
                    self.reply("550 File unavailable")?;
                }
                return Ok(());
            }
            "RNTO" => {
                let Some(source) = self.rename.take() else {
                    return Ok(self.reply("503 Send RNFR first")?);
                };
                if root
                    .symlink_metadata(&source)
                    .is_ok_and(|stat| stat.is_dir())
                {
                    if root.symlink_metadata(&path).is_ok() {
                        Err(io::Error::from(io::ErrorKind::AlreadyExists))
                    } else {
                        root.rename(&source, root, &path)
                    }
                } else {
                    root.hard_link(&source, root, &path)
                        .and_then(|()| root.remove_file(source))
                }
            }
            _ => unreachable!(),
        };
        let reply = match (verb, outcome) {
            ("MKD", Ok(())) => format!("257 \"/{}\" created", parts.join("/").replace('"', "\"\"")),
            (_, Ok(())) => "250 Operation complete".into(),
            _ => "550 Operation failed".into(),
        };
        self.reply(&reply)?;
        Ok(())
    }
}

fn configure(socket: &TcpStream) -> io::Result<()> {
    socket.set_nonblocking(false)?;
    socket.set_read_timeout(Some(Duration::from_secs(10)))?;
    socket.set_write_timeout(Some(Duration::from_secs(2)))
}


fn read_command_with_deadlines(
    control: &mut ZeroizingControlReader,
    stop: &AtomicBool,
    idle_deadline: Instant,
    command_budget: Duration,
    absolute_deadline: Option<Instant>,
) -> io::Result<zeroize::Zeroizing<Vec<u8>>> {
    let mut deadline =
        absolute_deadline.map_or(idle_deadline, |absolute| idle_deadline.min(absolute));
    let mut line = zeroize::Zeroizing::new(Vec::new());
    while line.len() <= 8192 {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if stop.load(Ordering::Relaxed) || remaining.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "FTP command deadline",
            ));
        }
        control
            .get_ref()
            .set_read_timeout(Some(remaining.min(Duration::from_millis(100))))?;
        match control.read_byte() {
            Ok(None) => break,
            Ok(Some(byte)) => {
                if line.is_empty() {
                    let command_deadline = Instant::now() + command_budget;
                    deadline = absolute_deadline
                        .map_or(command_deadline, |absolute| command_deadline.min(absolute));
                }
                line.push(byte);
                if byte == b'\n' {
                    break;
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) =>
            {
                continue
            }
            Err(error) => return Err(error),
        }
    }
    Ok(line)
}

fn transfer_bytes(
    source: &mut impl Read,
    target: &mut impl Write,
    stop: &AtomicBool,
) -> Result<()> {
    transfer_bytes_limited(source, target, stop, u64::MAX, Duration::from_secs(900))
}

fn transfer_bytes_limited(
    source: &mut impl Read,
    target: &mut impl Write,
    stop: &AtomicBool,
    limit: u64,
    duration: Duration,
) -> Result<()> {
    let mut buffer = [0; 64 * 1024];
    let deadline = Instant::now() + duration;
    let mut total = 0u64;
    loop {
        if stop.load(Ordering::Relaxed) || Instant::now() >= deadline {
            bail!(crate::i18n::text("msg.de693670a1779470"));
        }
        let count = source.read(&mut buffer)?;
        anyhow::ensure!(
            !stop.load(Ordering::Relaxed),
            crate::server_text::Text("msg.de693670a1779470")
        );
        total = total.saturating_add(count as u64);
        anyhow::ensure!(
            total <= limit && Instant::now() < deadline,
            "FTP transfer limit exceeded"
        );
        if count == 0 {
            return Ok(());
        }
        target.write_all(&buffer[..count])?;
    }
}


