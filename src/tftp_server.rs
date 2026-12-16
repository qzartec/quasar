#![cfg_attr(not(test), allow(dead_code))]

use anyhow::{bail, Context, Result};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use rand_core::{OsRng, RngCore};
use std::{
    collections::HashMap,
    io::{self, Read, Write},
    net::{SocketAddr, UdpSocket},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const BLOCK: usize = 512;
const MAX_FILE: u64 = u16::MAX as u64 * BLOCK as u64 - 1;
const RETRIES: usize = 5;
const FIRST_BLOCK_RETRIES: usize = 2;
const MAX_JOBS: usize = 12;
const MAX_JOBS_PER_IP: usize = 2;
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(300);

pub struct Server {
    pub address: SocketAddr,
    stop: Arc<AtomicBool>,
    worker: JoinHandle<()>,
}

impl Server {
    pub fn start(
        address: SocketAddr,
        root: &Path,
        lifetime: Duration,
        writable: bool,
    ) -> Result<Self> {
        Self::start_authorized(address, root, lifetime, writable, None)
    }

    pub(crate) fn start_authorized(
        address: SocketAddr,
        root: &Path,
        lifetime: Duration,
        writable: bool,
        permit: Option<crate::server_exposure::Permit>,
    ) -> Result<Self> {
        if !crate::enterprise_policy::current().allow_local_servers {
            bail!(crate::server_text::Text("msg.596ebff47c93b467"));
        }
        crate::server_exposure::require("TFTP", address.into(), permit)?;
        let root = Arc::new(
            Dir::open_ambient_dir(root, ambient_authority())
                .context(crate::server_text::Text("msg.1861f9bf71012a89"))?,
        );
        let socket =
            UdpSocket::bind(address).context(crate::server_text::Text("msg.1b1f1e7bc597265c"))?;
        disable_udp_connreset(&socket);
        socket.set_read_timeout(Some(Duration::from_millis(150)))?;
        let address = socket.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let signal = stop.clone();
        let worker = thread::Builder::new()
            .name("codebase-tftp".into())
            .spawn(move || {
                let deadline = Instant::now() + lifetime;
                let mut jobs: HashMap<SocketAddr, JoinHandle<()>> = HashMap::new();
                let mut buffer = [0; 2048];
                while !signal.load(Ordering::Relaxed) && Instant::now() < deadline {
                    jobs.retain(|_, worker| !worker.is_finished());
                    match socket.recv_from(&mut buffer) {
                        Ok((_, peer)) if jobs.contains_key(&peer) => {}
                        Ok((size, peer))
                            if jobs.len() < MAX_JOBS
                                && jobs.keys().filter(|addr| addr.ip() == peer.ip()).count()
                                    < MAX_JOBS_PER_IP =>
                        {
                            let Ok(request) = parse_request(&buffer[..size]) else {
                                continue;
                            };
                            let root = root.clone();
                            let signal = signal.clone();
                            if let Ok(worker) = thread::Builder::new()
                                .name("codebase-tftp-transfer".into())
                                .spawn(move || {
                                    let _ =
                                        transfer(address, peer, request, &root, writable, &signal);
                                })
                            {
                                jobs.insert(peer, worker);
                            }
                        }
                        Ok(_) => {}
                        Err(error) if is_recoverable_recv_error(&error) => {}
                        Err(_) => break,
                    }
                }
                signal.store(true, Ordering::Relaxed);
                drop(socket);
                for (_, worker) in jobs {
                    let _ = worker.join();
                }
            })?;
        Ok(Self {
            address,
            stop,
            worker,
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

struct Request {
    path: PathBuf,
    write: bool,
}

fn parse_request(bytes: &[u8]) -> Result<Request> {
    let (op, _) = packet_head(bytes).context(crate::i18n::text("msg.acc3a32f16cd0a87"))?;
    if !matches!(op, 1 | 2) || !bytes.ends_with(&[0]) {
        bail!(crate::i18n::text("msg.a22440b93637cfa7"));
    }
    let mut fields = bytes[2..bytes.len() - 1].split(|byte| *byte == 0);
    let name = std::str::from_utf8(
        fields
            .next()
            .context(crate::i18n::text("msg.5eb552d8ab94b7ee"))?,
    )?;
    let mode = fields
        .next()
        .context(crate::i18n::text("msg.3e1cc0dd5c50b33e"))?;
    if !mode.eq_ignore_ascii_case(b"octet") || name.is_empty() || name.starts_with('/') {
        bail!(crate::i18n::text("msg.9d8d284a5318f83c"));
    }
    let mut path = PathBuf::from(".");
    for part in name.split('/') {
        if crate::transfer_stage::staging_name(part) {
            bail!(crate::i18n::text("msg.ac61bfcf6bc62338"));
        }
        path = crate::files::local_child(&path, part)?;
    }
    let options = fields.collect::<Vec<_>>();
    if options.len() % 2 != 0 || options.iter().any(|field| field.is_empty()) {
        bail!(crate::i18n::text("msg.d6e8dac7b12e802e"));
    }
    Ok(Request {
        path,
        write: op == 2,
    })
}

fn transfer(
    mut address: SocketAddr,
    peer: SocketAddr,
    request: Request,
    root: &Dir,
    writable: bool,
    stop: &AtomicBool,
) -> Result<()> {
    address.set_port(0);
    let socket = UdpSocket::bind(address)?;
    socket.connect(peer)?;
    socket.set_read_timeout(Some(Duration::from_millis(250)))?;
    if request.write {
        if !writable {
            socket.send(&error_packet(2, "Read only"))?;
            return Ok(());
        }
        receive_file(&socket, root, &request.path, stop)
    } else {
        send_file(&socket, root, &request.path, stop)
    }
}

fn send_file(socket: &UdpSocket, root: &Dir, path: &Path, stop: &AtomicBool) -> Result<()> {
    let metadata = match root.symlink_metadata(path) {
        Ok(stat) if stat.is_file() => stat,
        _ => {
            socket.send(&error_packet(1, "File not found"))?;
            return Ok(());
        }
    };
    if metadata.len() > MAX_FILE {
        socket.send(&error_packet(0, "File too large"))?;
        return Ok(());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let mut file = match root.open_with(path, &options) {
        Ok(file) if file.metadata().is_ok_and(|stat| stat.is_file()) => file,
        _ => {
            socket.send(&error_packet(2, "Access denied"))?;
            return Ok(());
        }
    };
    let mut packet = [0; BLOCK + 4];
    packet[..2].copy_from_slice(&3u16.to_be_bytes());
    let transfer_deadline = Instant::now() + TRANSFER_TIMEOUT;
    for block in 1..=u16::MAX {
        let mut n = 0;
        while n < BLOCK {
            let read = file.read(&mut packet[4 + n..])?;
            if read == 0 {
                break;
            }
            n += read;
        }
        if block == u16::MAX && n == BLOCK {
            socket.send(&error_packet(0, "File too large"))?;
            bail!(crate::i18n::text("msg.17ed628d24521775"));
        }
        packet[2..4].copy_from_slice(&block.to_be_bytes());
        let retries = if block == 1 {
            FIRST_BLOCK_RETRIES
        } else {
            RETRIES
        };
        exchange(
            socket,
            &packet[..4 + n],
            4,
            block,
            retries,
            transfer_deadline,
            stop,
        )?;
        if n < BLOCK {
            return Ok(());
        }
    }
    Ok(())
}

fn receive_file(socket: &UdpSocket, root: &Dir, path: &Path, stop: &AtomicBool) -> Result<()> {
    match root.symlink_metadata(path) {
        Ok(_) => {
            socket.send(&error_packet(6, "File exists"))?;
            return Ok(());
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(_) => {
            socket.send(&error_packet(2, "Access denied"))?;
            return Ok(());
        }
    }
    let mut random = [0; 16];
    OsRng
        .try_fill_bytes(&mut random)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.a2df143029316b1b")))?;
    let part = path.with_file_name(format!(
        ".codebase-{:032x}.part",
        u128::from_be_bytes(random)
    ));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = match root.open_with(&part, &options) {
        Ok(file) => file,
        Err(_) => {
            socket.send(&error_packet(2, "Access denied"))?;
            return Ok(());
        }
    };
    let mut completed_block = None;
    let result = (|| -> Result<()> {
        let transfer_deadline = Instant::now() + TRANSFER_TIMEOUT;
        for block in 1..=u16::MAX {
            let previous_ack = ack(block - 1);
            let retries = if block == 1 {
                FIRST_BLOCK_RETRIES
            } else {
                RETRIES
            };
            let packet = exchange(
                socket,
                &previous_ack,
                3,
                block,
                retries,
                transfer_deadline,
                stop,
            )?;
            let payload = &packet[4..];
            if block == u16::MAX && payload.len() == BLOCK {
                socket.send(&error_packet(3, "File too large"))?;
                bail!(crate::i18n::text("msg.4ca21aa6b5e59632"));
            }
            if let Err(error) = file.write_all(payload) {
                let _ = socket.send(&error_packet(3, "Write failed"));
                return Err(error.into());
            }
            if payload.len() < BLOCK {
                file.sync_all()?;
                if stop.load(Ordering::Relaxed) {
                    bail!(crate::i18n::text("msg.9466871b024dd36a"));
                }
                if let Err(error) = root.hard_link(&part, root, path) {
                    let code = if error.kind() == io::ErrorKind::AlreadyExists {
                        6
                    } else {
                        2
                    };
                    let _ = socket.send(&error_packet(code, "Cannot publish file"));
                    return Err(error.into());
                }
                completed_block = Some(block);
                return Ok(());
            }
        }
        Ok(())
    })();
    drop(file);
    let _ = root.remove_file(&part);
    if let (Ok(()), Some(block)) = (&result, completed_block) {
        socket.send(&ack(block))?;
        linger(socket, block, stop);
    }
    result
}

fn exchange(
    socket: &UdpSocket,
    outgoing: &[u8],
    opcode: u16,
    block: u16,
    retries: usize,
    transfer_deadline: Instant,
    stop: &AtomicBool,
) -> Result<Vec<u8>> {
    let mut packet = [0; BLOCK + 5];
    for _ in 0..retries {
        if stop.load(Ordering::Relaxed) || Instant::now() >= transfer_deadline {
            bail!(crate::i18n::text("msg.9466871b024dd36a"));
        }
        socket.send(outgoing)?;
        let deadline = (Instant::now() + Duration::from_secs(1)).min(transfer_deadline);
        while !stop.load(Ordering::Relaxed) && Instant::now() < deadline {
            match socket.recv(&mut packet) {
                Ok(n) => {
                    if packet_head(&packet[..n]).is_some_and(|(op, _)| op == 5) {
                        bail!(crate::i18n::text("msg.fa47a8b630c52302"));
                    }
                    let valid_size = if opcode == 4 {
                        n == 4
                    } else {
                        (4..=BLOCK + 4).contains(&n)
                    };
                    if valid_size && packet_head(&packet[..n]) == Some((opcode, block)) {
                        return Ok(packet[..n].to_vec());
                    }
                }
                Err(error) if timed_out(&error) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
    bail!(crate::i18n::text("msg.8c2ede9b3deaa619"))
}

fn linger(socket: &UdpSocket, block: u16, stop: &AtomicBool) {
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut packet = [0; BLOCK + 5];
    while !stop.load(Ordering::Relaxed) && Instant::now() < deadline {
        match socket.recv(&mut packet) {
            Ok(n)
                if (4..=BLOCK + 4).contains(&n)
                    && packet_head(&packet[..n]) == Some((3, block)) =>
            {
                let _ = socket.send(&ack(block));
            }
            Ok(_) => {}
            Err(error) if timed_out(&error) => {}
            Err(_) => break,
        }
    }
}

fn packet_head(bytes: &[u8]) -> Option<(u16, u16)> {
    let &[a, b, c, d, ..] = bytes else {
        return None;
    };
    Some((u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d])))
}

fn ack(block: u16) -> [u8; 4] {
    let [high, low] = block.to_be_bytes();
    [0, 4, high, low]
}

fn error_packet(code: u16, message: &str) -> Vec<u8> {
    let [high, low] = code.to_be_bytes();
    let mut packet = vec![0, 5, high, low];
    packet.extend_from_slice(message.as_bytes());
    packet.push(0);
    packet
}

fn timed_out(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

fn is_recoverable_recv_error(error: &io::Error) -> bool {
    timed_out(error) || error.kind() == io::ErrorKind::ConnectionReset
}

#[cfg(windows)]
fn disable_udp_connreset(socket: &UdpSocket) {
    use std::os::windows::io::AsRawSocket;
    const SIO_UDP_CONNRESET: u32 = 0x9800_000C;
    #[link(name = "ws2_32")]
    extern "system" {
        fn WSAIoctl(
            s: usize,
            dw_io_control_code: u32,
            lpv_in_buffer: *mut core::ffi::c_void,
            cb_in_buffer: u32,
            lpv_out_buffer: *mut core::ffi::c_void,
            cb_out_buffer: u32,
            lpcb_bytes_returned: *mut u32,
            lp_overlapped: *mut core::ffi::c_void,
            lp_completion_routine: *mut core::ffi::c_void,
        ) -> i32;
    }
    let mut enable: u32 = 0;
    let mut returned: u32 = 0;
    unsafe {
        let _ = WSAIoctl(
            socket.as_raw_socket() as usize,
            SIO_UDP_CONNRESET,
            (&mut enable as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32,
            std::ptr::null_mut(),
            0,
            &mut returned,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
    }
}

#[cfg(not(windows))]
fn disable_udp_connreset(_socket: &UdpSocket) {}


