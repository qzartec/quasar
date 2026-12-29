use super::{Event, Session};
use anyhow::{bail, Context, Result};
use std::{
    collections::HashSet,
    io::{self, Read, Write},
    net::{Ipv6Addr, Shutdown, TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
        Arc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub(crate) fn parse_for_target(value: &str, target: &Session) -> Result<Vec<Session>> {
    let mut seen = HashSet::new();
    let target_host = target.host.trim().trim_matches(['[', ']']).to_ascii_lowercase();
    let target_host_port = if !target_host.is_empty() && target.port != 0 {
        if !target.user.is_empty() {
            seen.insert((target.user.clone(), target_host, target.port));
            None
        } else {
            Some((target_host, target.port))
        }
    } else {
        None
    };
    parse_with_initial_seen(value, seen, target_host_port)
}

fn parse_with_initial_seen(
    value: &str,
    mut seen: HashSet<(String, String, u16)>,
    target_host_port: Option<(String, u16)>,
) -> Result<Vec<Session>> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        return Ok(Vec::new());
    }
    let mut hops = Vec::new();
    for spec in trimmed.split(',') {
        if hops.len() == 8 {
            bail!(crate::i18n::text("msg.a2d5d5ae7a3dacfa"));
        }
        let spec = spec.trim().strip_prefix("ssh://").unwrap_or(spec.trim());
        let (explicit_user, address) = match spec.rsplit_once('@') {
            Some((user, address)) => (Some(user.to_owned()), address),
            None => (None, spec),
        };
        let (host, explicit_port) = if let Some(bracketed) = address.strip_prefix('[') {
            let (host, suffix) = bracketed
                .split_once(']')
                .context(crate::i18n::text("msg.1b1308b1f0bbfe26"))?;
            host.parse::<Ipv6Addr>()
                .context(crate::i18n::text("msg.a222858f69183dae"))?;
            let port = if suffix.is_empty() {
                None
            } else {
                Some(
                    suffix
                        .strip_prefix(':')
                        .context(crate::i18n::text("msg.0bff72a78c5fa53f"))?,
                )
            };
            (host, port)
        } else if address.parse::<Ipv6Addr>().is_ok() {
            (address, None)
        } else if let Some((host, port)) = address.split_once(':') {
            (host, Some(port))
        } else {
            (address, None)
        };
        if host.is_empty()
            || host.starts_with('-')
            || host.chars().any(|c| {
                c.is_control() || c.is_whitespace() || matches!(c, '@' | '/' | '\\' | '[' | ']')
            })
        {
            bail!(crate::i18n::text("msg.5f90e1e306612e15"));
        }
        let mut port = explicit_port
            .map(str::parse::<u16>)
            .transpose()
            .context(crate::i18n::text("msg.3216afe1dbdb73e0"))?;
        let config = crate::ssh_config::lookup(host);
        let host = config.hostname.unwrap_or_else(|| host.to_owned());
        validate_resolved_jump_host(&host)?;
        let user = explicit_user
            .or(config.user)
            .or_else(|| {
                std::env::var("USER")
                    .or_else(|_| std::env::var("USERNAME"))
                    .ok()
            })
            .context(crate::i18n::text("msg.8d48215c49e3cc10"))?;
        if user.is_empty()
            || user.starts_with('-')
            || user.starts_with('/')
            || user.ends_with('/')
            || user.contains("..")
            || user.chars().any(|c| c.is_control() || c.is_whitespace())
            || user
                .bytes()
                .any(|b| !b.is_ascii_alphanumeric() && !b"._-@\\+=/".contains(&b))
        {
            bail!(crate::i18n::text("msg.8aab2b670387708a"));
        }
        if port.is_none() {
            port = config.port;
        }
        let port = port.unwrap_or(22);
        if port == 0 {
            bail!(crate::i18n::text("msg.eef4fa2c27a4924d"));
        }
        let normalized_hop_host = host.trim().trim_matches(['[', ']']).to_ascii_lowercase();
        let hits_target_host_port = target_host_port
            .as_ref()
            .is_some_and(|(th, tp)| *th == normalized_hop_host && *tp == port);
        if hits_target_host_port || !seen.insert((user.clone(), normalized_hop_host.clone(), port)) {
            let hop_display = format!("{user}@{normalized_hop_host}:{port}");
            bail!(crate::tr_format!(
                "msg.4e25c0aed6804158",
                hop = hop_display
            ));
        }
        let saved_key = crate::session::load().ok().and_then(|sessions| {
            sessions
                .into_iter()
                .find(|s| {
                    s.host.trim().trim_matches(['[', ']']).eq_ignore_ascii_case(&normalized_hop_host)
                        && s.port == port
                        && s.user == user
                        && !s.key.is_empty()
                })
                .map(|s| s.key)
        });
        let key = saved_key.unwrap_or_else(|| {
            config
                .identity_files
                .iter()
                .find(|p| p.is_file())
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
        hops.push(Session {
            host,
            user,
            port,
            key,
            ..Session::default()
        });
    }
    Ok(hops)
}

#[derive(Default)]
pub(super) struct Route(Vec<Bridge>);

impl Route {
    pub(super) fn forward(
        &mut self,
        session: ssh2::Session,
        next: &Session,
        keepalive_seconds: u16,
        send: &Sender<Event>,
    ) -> Result<TcpStream> {
        let host = next
            .host
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .unwrap_or(&next.host);
        let channel = session
            .channel_direct_tcpip(host, next.port, None)
            .with_context(|| crate::tr_format!("msg.f89a3c765ef95c82", next.host, next.port))?;
        self.bridge(
            session,
            channel,
            format!("{}:{}", next.host, next.port),
            false,
            keepalive_seconds,
            send,
        )
    }

    pub(super) fn command(
        &mut self,
        session: ssh2::Session,
        command: &str,
        keepalive_seconds: u16,
        send: &Sender<Event>,
    ) -> Result<TcpStream> {
        let mut channel = session
            .channel_session()
            .context(crate::i18n::text("msg.7df24d6f206741b4"))?;
        channel.handle_extended_data(ssh2::ExtendedData::Normal)?;
        channel
            .exec(command)
            .context(crate::i18n::text("msg.398f3005cd7f9b48"))?;
        self.bridge(
            session,
            channel,
            crate::i18n::text("msg.1596ea277ae2be50").into(),
            true,
            keepalive_seconds,
            send,
        )
    }

    fn bridge(
        &mut self,
        session: ssh2::Session,
        channel: ssh2::Channel,
        endpoint: String,
        diagnostics: bool,
        keepalive_seconds: u16,
        send: &Sender<Event>,
    ) -> Result<TcpStream> {
        let (client, relay) = socket_pair()?;
        session.set_blocking(false);
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let send = send.clone();
        let worker = thread::Builder::new()
            .name("sftp-jump".into())
            .spawn(move || {
                if let Err(error) = relay_channel(
                    relay,
                    channel,
                    &session,
                    &worker_stop,
                    diagnostics,
                    keepalive_seconds,
                ) {
                    if !worker_stop.load(Ordering::Relaxed) {
                        let _ = send.send(Event::Notice(crate::tr_format!(
                            "msg.c6defb7862dff90d",
                            endpoint = endpoint,
                            error = error
                        )));
                    }
                }
            })?;
        self.0.push(Bridge {
            stop,
            worker: Some(worker),
        });
        Ok(client)
    }
}

impl Drop for Route {
    fn drop(&mut self) {
        while let Some(bridge) = self.0.pop() {
            drop(bridge);
        }
    }
}

struct Bridge {
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub(crate) fn socket_pair() -> Result<(TcpStream, TcpStream)> {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
    listener.set_nonblocking(true)?;
    let client = TcpStream::connect_timeout(&listener.local_addr()?, Duration::from_secs(2))?;
    let expected = client.local_addr()?;
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        match listener.accept() {
            Ok((relay, peer)) if peer == expected => {
                client.set_nodelay(true)?;
                relay.set_nonblocking(true)?;
                relay.set_nodelay(true)?;
                return Ok((client, relay));
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(1))
            }
            Err(error) => return Err(error.into()),
        }
    }
    bail!(crate::i18n::text("msg.6aaf20787610df8e"));
}

struct Pending {
    bytes: [u8; 32 * 1024],
    start: usize,
    end: usize,
    eof: bool,
}

trait ChannelWriter: Write {
    fn is_eof(&self) -> bool;
}

impl ChannelWriter for ssh2::Channel {
    fn is_eof(&self) -> bool {
        self.eof()
    }
}

impl Pending {
    fn new() -> Self {
        Self {
            bytes: [0; 32 * 1024],
            start: 0,
            end: 0,
            eof: false,
        }
    }

    fn drained(&self) -> bool {
        self.start == self.end
    }

    fn read_from(&mut self, source: &mut impl Read) -> io::Result<bool> {
        if self.eof || !self.drained() {
            return Ok(false);
        }
        match source.read(&mut self.bytes) {
            Ok(n) => {
                self.start = 0;
                self.end = n;
                self.eof = n == 0;
                Ok(true)
            }
            Err(error) if pending(&error) => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn write_to(&mut self, destination: &mut impl Write) -> io::Result<bool> {
        if self.drained() {
            return Ok(false);
        }
        match destination.write(&self.bytes[self.start..self.end]) {
            Ok(0) => Err(io::Error::new(io::ErrorKind::WriteZero, "SSH relay")),
            Ok(n) => {
                self.start += n;
                Ok(true)
            }
            Err(error) if pending(&error) => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn write_to_channel(&mut self, destination: &mut impl ChannelWriter) -> io::Result<bool> {
        if self.drained() {
            return Ok(false);
        }
        match destination.write(&self.bytes[self.start..self.end]) {
            Ok(0) if !destination.is_eof() => Ok(false),
            Ok(0) => Err(io::Error::new(io::ErrorKind::WriteZero, "SSH relay")),
            Ok(n) => {
                self.start += n;
                Ok(true)
            }
            Err(error) if pending(&error) => Ok(false),
            Err(error) => Err(error),
        }
    }
}

#[cfg(windows)]
fn poll_relay_socket(socket: &TcpStream, want_read: bool, want_write: bool, timeout: Duration) {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{select, FD_SET, TIMEVAL};

    if !want_read && !want_write {
        thread::sleep(timeout.min(Duration::from_millis(5)));
        return;
    }
    let sock = socket.as_raw_socket() as usize;
    let mut read_set: FD_SET = unsafe { std::mem::zeroed() };
    let read_ptr = if want_read {
        read_set.fd_array[0] = sock;
        read_set.fd_count = 1;
        &mut read_set as *mut FD_SET
    } else {
        std::ptr::null_mut()
    };
    let mut write_set: FD_SET = unsafe { std::mem::zeroed() };
    let write_ptr = if want_write {
        write_set.fd_array[0] = sock;
        write_set.fd_count = 1;
        &mut write_set as *mut FD_SET
    } else {
        std::ptr::null_mut()
    };
    let tv = TIMEVAL {
        tv_sec: timeout.as_secs().min(i32::MAX as u64) as i32,
        tv_usec: timeout.subsec_micros() as i32,
    };
    // SAFETY: `read_set`, `write_set`, and `tv` are valid initialized WinSock structs and `sock` is live for this call.
    let _ = unsafe { select(0, read_ptr, write_ptr, std::ptr::null_mut(), &tv) };
}

#[cfg(unix)]
fn poll_relay_socket(socket: &TcpStream, want_read: bool, want_write: bool, timeout: Duration) {
    use std::os::unix::io::AsRawFd;

    let events = (if want_read { libc::POLLIN } else { 0 })
        | (if want_write { libc::POLLOUT } else { 0 });
    if events == 0 {
        thread::sleep(timeout.min(Duration::from_millis(5)));
        return;
    }
    let mut pfd = libc::pollfd {
        fd: socket.as_raw_fd(),
        events,
        revents: 0,
    };
    let timeout_ms = timeout.as_millis().clamp(1, i32::MAX as u128) as i32;
    // SAFETY: `pfd` points to a single valid initialized `pollfd` struct for an open socket.
    let _ = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
}

fn pending(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

fn relay_channel(
    mut socket: TcpStream,
    mut channel: ssh2::Channel,
    session: &ssh2::Session,
    stop: &AtomicBool,
    diagnostics: bool,
    keepalive_seconds: u16,
) -> Result<()> {
    let mut to_server = Pending::new();
    let mut to_client = Pending::new();
    let mut server_eof_sent = false;
    let mut client_eof_sent = false;
    let mut stderr = channel.stderr();
    let mut error_tail = std::collections::VecDeque::<u8>::new();
    let initial_interval = if keepalive_seconds == 0 {
        crate::session::DEFAULT_KEEPALIVE_SECONDS
    } else {
        keepalive_seconds
    }
    .max(2);
    let mut keepalive = Instant::now() + Duration::from_secs(u64::from(initial_interval));
    while !stop.load(Ordering::Relaxed) {
        if Instant::now() >= keepalive {
            let seconds = super::keepalive_retry_seconds(session.keepalive_send())?;
            keepalive = Instant::now() + Duration::from_secs(seconds);
        }
        let mut progress = to_server.read_from(&mut socket)?;
        progress |= to_server.write_to_channel(&mut channel)?;
        progress |= to_client.read_from(&mut channel)?;
        progress |= to_client.write_to(&mut socket)?;
        if diagnostics {
            let mut buffer = [0u8; 4096];
            match stderr.read(&mut buffer) {
                Ok(count) if count > 0 => {
                    progress = true;
                    error_tail.extend(&buffer[..count]);
                    let excess = error_tail.len().saturating_sub(4096);
                    error_tail.drain(..excess);
                }
                Ok(_) => {}
                Err(error) if pending(&error) => {}
                Err(error) => return Err(error.into()),
            }
        }

        if to_server.eof && !server_eof_sent {
            match channel.send_eof() {
                Ok(()) => {
                    server_eof_sent = true;
                    progress = true;
                }
                Err(error) if error.code() == ssh2::ErrorCode::Session(-37) => {}
                Err(error) => return Err(error.into()),
            }
        }
        if to_client.eof && !client_eof_sent {
            if diagnostics {
                let drain_deadline = Instant::now() + Duration::from_millis(1500);
                while Instant::now() < drain_deadline && !stop.load(Ordering::Relaxed) {
                    let mut buffer = [0u8; 4096];
                    match stderr.read(&mut buffer) {
                        Ok(count) if count > 0 => {
                            error_tail.extend(&buffer[..count]);
                            let excess = error_tail.len().saturating_sub(4096);
                            error_tail.drain(..excess);
                            continue;
                        }
                        Ok(_) => break,
                        Err(error) if pending(&error) => break,
                        Err(_) => break,
                    }
                }
                let status = wait_channel_exit_status(
                    stop,
                    Instant::now() + Duration::from_millis(1500),
                    &mut channel,
                    |channel| match channel.wait_close() {
                        Ok(()) => WaitCloseStep::Closed,
                        Err(error) if error.code() == ssh2::ErrorCode::Session(-37) => {
                            WaitCloseStep::WouldBlock
                        }
                        Err(error) => WaitCloseStep::Failed(error.into()),
                    },
                    |channel| Ok(channel.exit_status()?),
                )?;
                if let Some(status) = status.filter(|&code| code != 0) {
                    let bytes: Vec<u8> = error_tail.into_iter().collect();
                    let _ = socket.shutdown(Shutdown::Both);
                    bail!(crate::tr_format!(
                        "msg.5f7a3795700fa1c4",
                        String::from_utf8_lossy(&bytes).trim(),
                        status = status
                    ));
                }
            }
            socket.shutdown(Shutdown::Write)?;
            client_eof_sent = true;
        }
        if server_eof_sent && client_eof_sent {
            break;
        }
        if !progress {
            let want_read = !to_server.eof && to_server.drained();
            let want_write = !to_client.drained();
            poll_relay_socket(&socket, want_read, want_write, Duration::from_millis(10));
        }
    }
    if diagnostics && !stop.load(Ordering::Relaxed) {
        let status = wait_channel_exit_status(
            stop,
            Instant::now() + Duration::from_secs(5),
            &mut channel,
            |channel| match channel.wait_close() {
                Ok(()) => WaitCloseStep::Closed,
                Err(error) if error.code() == ssh2::ErrorCode::Session(-37) => {
                    WaitCloseStep::WouldBlock
                }
                Err(error) => WaitCloseStep::Failed(error.into()),
            },
            |channel| Ok(channel.exit_status()?),
        )?;
        if let Some(status) = status.filter(|&code| code != 0) {
            let bytes: Vec<u8> = error_tail.into_iter().collect();
            bail!(crate::tr_format!(
                "msg.5f7a3795700fa1c4",
                String::from_utf8_lossy(&bytes).trim(),
                status = status
            ));
        }
    }
    Ok(())
}

fn validate_resolved_jump_host(host: &str) -> Result<()> {
    if host.is_empty()
        || host.starts_with('-')
        || host.chars().any(|c| {
            c.is_control() || c.is_whitespace() || matches!(c, '@' | '/' | '\\' | '[' | ']')
        })
    {
        bail!(crate::i18n::text("msg.a592d99ec269816e"));
    }
    Ok(())
}

enum WaitCloseStep {
    Closed,
    WouldBlock,
    Failed(anyhow::Error),
}

fn wait_channel_exit_status<T>(
    stop: &AtomicBool,
    deadline: Instant,
    state: &mut T,
    mut wait_close: impl FnMut(&mut T) -> WaitCloseStep,
    exit_status: impl FnOnce(&mut T) -> Result<i32>,
) -> Result<Option<i32>> {
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(None);
        }
        if Instant::now() >= deadline {
            break;
        }
        match wait_close(state) {
            WaitCloseStep::Closed => break,
            WaitCloseStep::WouldBlock => thread::sleep(Duration::from_millis(2)),
            WaitCloseStep::Failed(error) => return Err(error),
        }
    }
    if stop.load(Ordering::Relaxed) {
        return Ok(None);
    }
    Ok(Some(exit_status(state)?))
}


