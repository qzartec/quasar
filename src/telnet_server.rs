use crate::{
    telnet::Decoder,
    terminal_io::{Connection, Control, Event},
};
use anyhow::{bail, Context, Result};
use rand_core::{OsRng, RngCore};
use std::{
    io::{self, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

const MAX_CLIENTS: usize = 4;
type ShellFactory = Arc<dyn Fn() -> portable_pty::CommandBuilder + Send + Sync>;

struct ClientSlot {
    active: Arc<AtomicUsize>,
}

impl Drop for ClientSlot {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::AcqRel);
    }
}

pub struct Server {
    pub address: SocketAddr,
    pub token: Zeroizing<String>,
    worker: JoinHandle<()>,
    stop: Arc<AtomicBool>,
    
}

impl Server {
    pub fn start(address: SocketAddr, lifetime: Duration) -> Result<Self> {
        Self::start_with_shell(address, lifetime, Arc::new(crate::terminal::local_command))
    }

    fn start_with_shell(
        address: SocketAddr,
        lifetime: Duration,
        shell: ShellFactory,
    ) -> Result<Self> {
        if !crate::enterprise_policy::current().allow_local_servers {
            bail!(crate::server_text::Text("msg.596ebff47c93b467"));
        }
        if !address.ip().is_loopback() {
            bail!(crate::server_text::Text("msg.88924128206d86aa"));
        }
        let listener =
            TcpListener::bind(address).context(crate::server_text::Text("msg.0d430533334098c8"))?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;
        let mut random = [0u8; 16];
        OsRng
            .try_fill_bytes(&mut random)
            .map_err(|_| anyhow::anyhow!(crate::server_text::Text("msg.a2df143029316b1b")))?;
        let token = Zeroizing::new(format!("{:032x}", u128::from_be_bytes(random)));
        let secret = token.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let signal = stop.clone();
        let active_clients = Arc::new(AtomicUsize::new(0));
        let worker_active_clients = active_clients.clone();
        let worker = thread::Builder::new()
            .name("codebase-telnet-server".into())
            .spawn(move || {
                let deadline = Instant::now() + lifetime;
                let mut clients: Vec<JoinHandle<()>> = Vec::new();
                while !signal.load(Ordering::Relaxed) && Instant::now() < deadline {
                    clients.retain(|client| !client.is_finished());
                    match listener.accept() {
                        Ok((mut socket, peer)) if peer.ip().is_loopback() => {
                            let reserved = {
                                let mut current = worker_active_clients.load(Ordering::Acquire);
                                loop {
                                    if current >= MAX_CLIENTS {
                                        break false;
                                    }
                                    match worker_active_clients.compare_exchange_weak(
                                        current,
                                        current + 1,
                                        Ordering::AcqRel,
                                        Ordering::Acquire,
                                    ) {
                                        Ok(_) => break true,
                                        Err(observed) => current = observed,
                                    }
                                }
                            };
                            if !reserved {
                                let _ = socket.set_write_timeout(Some(Duration::from_millis(200)));
                                let _ = socket.write_all(b"\r\nServer busy\r\n");
                                continue;
                            }
                            let slot = ClientSlot {
                                active: worker_active_clients.clone(),
                            };
                            let secret = secret.clone();
                            let signal = signal.clone();
                            let shell = shell.clone();
                            if let Ok(client) = thread::Builder::new()
                                .name("codebase-telnet-client".into())
                                .spawn(move || {
                                    let _slot = slot;
                                    let _ = serve(
                                        socket,
                                        secret.as_bytes(),
                                        &signal,
                                        deadline,
                                        shell.as_ref(),
                                    );
                                })
                            {
                                clients.push(client);
                            }
                        }
                        Ok(_) => {}
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(40))
                        }
                        Err(error)
                            if matches!(
                                error.kind(),
                                io::ErrorKind::Interrupted
                                    | io::ErrorKind::ConnectionAborted
                                    | io::ErrorKind::ConnectionReset
                            ) =>
                        {
                            continue;
                        }
                        Err(_) => break,
                    }
                }
                signal.store(true, Ordering::Relaxed);
                drop(listener);
                for client in clients {
                    let _ = client.join();
                }
            })?;
        Ok(Self {
            address,
            token,
            worker,
            stop,
            
        })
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
    }
}

fn serve(
    mut socket: TcpStream,
    token: &[u8],
    stop: &AtomicBool,
    deadline: Instant,
    shell: &dyn Fn() -> portable_pty::CommandBuilder,
) -> Result<()> {
    socket.set_nonblocking(false)?;
    socket.set_read_timeout(Some(Duration::from_millis(50)))?;
    socket.set_write_timeout(Some(Duration::from_secs(2)))?;
    socket.set_nodelay(true)?;
    let mut decoder = Decoder::for_server()?;
    socket.write_all(&decoder.initial())?;
    socket.write_all(b"QUASAR Telnet\r\nAccess code: ")?;
    let mut buffer = [0u8; 8192];
    let mut window = None;
    let auth_deadline = deadline.min(Instant::now() + Duration::from_secs(30));
    let mut supplied = Zeroizing::new(Vec::new());
    let mut authenticated = false;
    'authentication: while live(stop, auth_deadline) {
        let Some(size) = receive(&mut socket, &mut buffer)? else {
            continue;
        };
        if size == 0 {
            return Ok(());
        }
        let decoded = decoder.receive(&buffer[..size])?;
        socket.write_all(&decoded.response)?;
        if let Some(size) = decoder.take_peer_size() {
            window = Some(size);
        }
        for byte in decoded.display {
            if matches!(byte, b'\r' | b'\n') {
                authenticated = bool::from(supplied.as_slice().ct_eq(token));
                break 'authentication;
            }
            if matches!(byte, 0x08 | 0x7f) {
                supplied.pop();
            } else if byte.is_ascii_hexdigit() && supplied.len() < token.len() {
                supplied.push(byte.to_ascii_lowercase());
            } else {
                break 'authentication;
            }
        }
    }
    drop(supplied);
    if !authenticated || !live(stop, deadline) {
        let _ = socket.write_all(b"\r\nAccess denied\r\n");
        return Ok(());
    }
    let pty = Connection::pty(shell())
        .context(crate::server_text::Text("msg.e1629e46d090a946"))?;
    if let Some((rows, cols)) = window {
        pty.control(Control::Resize(rows, cols))?;
    }
    socket.write_all(b"\r\n")?;
    let mut previous_cr = false;
    while live(stop, deadline) {
        let mut queue_empty = false;
        for _ in 0..32 {
            match pty.events.try_recv() {
                Ok(Event::Data(bytes)) => socket.write_all(&Decoder::escape(&bytes))?,
                Ok(
                    Event::ConnectLog(_)
                    | Event::ConnectMethodResolved(_)
                    | Event::OpenSshFallback(_)
                    | Event::Status(_)
                    | Event::StatusPhrase(_)
                    | Event::StatusExit(_)
                    | Event::StatusNamedPipe(_)
                    | Event::SshInfo(_)
                    | Event::HostMetrics(_)
                    | Event::ShellNonce(_)
                    | Event::SshShellEnded
                    | Event::ZmodemOffer(_),
                ) => {}
                Ok(Event::Closed) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    return Ok(())
                }
                Ok(Event::Error(error)) => bail!("{error}"),
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    queue_empty = true;
                    break;
                }
            }
        }
        let received = if queue_empty {
            receive(&mut socket, &mut buffer)?
        } else {
            socket.set_nonblocking(true)?;
            let result = receive(&mut socket, &mut buffer);
            socket.set_nonblocking(false)?;
            result?
        };
        let Some(size) = received else {
            continue;
        };
        if size == 0 {
            return Ok(());
        }
        let decoded = decoder.receive(&buffer[..size])?;
        socket.write_all(&decoded.response)?;
        if let Some((rows, cols)) = decoder.take_peer_size() {
            pty.control(Control::Resize(rows, cols))?;
        }
        let mut input = Vec::with_capacity(decoded.display.len());
        for byte in decoded.display {
            if !(previous_cr && matches!(byte, 0 | b'\n')) {
                input.push(byte);
            }
            previous_cr = byte == b'\r';
        }
        if !input.is_empty() {
            let mut wait_attempts = 0u32;
            while !pty.try_write(&input)? {
                if !live(stop, deadline) {
                    return Ok(());
                }
                wait_attempts += 1;
                if wait_attempts > 200 {
                    bail!(crate::i18n::text("msg.020c10f40a42a01a"));
                }
                thread::sleep(Duration::from_millis(5));
            }
        }
    }
    Ok(())
}

fn live(stop: &AtomicBool, deadline: Instant) -> bool {
    !stop.load(Ordering::Relaxed) && Instant::now() < deadline
}

fn receive(socket: &mut TcpStream, buffer: &mut [u8]) -> io::Result<Option<usize>> {
    match socket.read(buffer) {
        Ok(size) => Ok(Some(size)),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}




