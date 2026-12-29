
#![cfg_attr(not(test), allow(dead_code))]

use crate::storage;
use anyhow::{bail, Context, Result};
use des::{
    cipher::{generic_array::GenericArray, BlockEncrypt, KeyInit},
    Des,
};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    io::{Read, Write},
    net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use zeroize::{Zeroize, Zeroizing};

const VERSION_3_8: &[u8; 12] = b"RFB 003.008\n";
const TILE: usize = 32;
const MAX_CLIENTS: usize = 4;
const MAX_RECTS_PER_UPDATE: usize = 192;
const MIN_CAPTURE_INTERVAL: Duration = Duration::from_millis(25);
const MAX_TEXT: usize = 1024 * 1024;
const PRE_AUTH_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_AUTH_FAILURES: u32 = 5;
const AUTH_LOCKOUT: Duration = Duration::from_secs(60);

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub address: String,
    pub view_only: bool,
    pub minutes: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            address: "127.0.0.1:5900".into(),
            view_only: false,
            minutes: 0,
        }
    }
}

#[derive(Clone, Copy)]
struct PixelFormat {
    bits: u8,
    big_endian: bool,
    red_max: u16,
    green_max: u16,
    blue_max: u16,
    red_shift: u8,
    green_shift: u8,
    blue_shift: u8,
}

impl PixelFormat {
    fn server_default() -> Self {
        Self {
            bits: 32,
            big_endian: false,
            red_max: 255,
            green_max: 255,
            blue_max: 255,
            red_shift: 16,
            green_shift: 8,
            blue_shift: 0,
        }
    }

    fn bytes(self) -> usize {
        usize::from(self.bits) / 8
    }

    fn to_bytes(self) -> [u8; 16] {
        let mut bytes = [0u8; 16];
        bytes[0] = self.bits;
        bytes[1] = if self.bits >= 24 { 24 } else { self.bits };
        bytes[2] = u8::from(self.big_endian);
        bytes[3] = 1;
        bytes[4..6].copy_from_slice(&self.red_max.to_be_bytes());
        bytes[6..8].copy_from_slice(&self.green_max.to_be_bytes());
        bytes[8..10].copy_from_slice(&self.blue_max.to_be_bytes());
        bytes[10] = self.red_shift;
        bytes[11] = self.green_shift;
        bytes[12] = self.blue_shift;
        bytes
    }

    fn from_bytes(bytes: &[u8; 16]) -> Result<Self> {
        let bits = bytes[0];
        if ![8, 16, 32].contains(&bits) {
            bail!(crate::tr_format!("msg.968d015601db02a1", bits = bits));
        }
        if bytes[3] == 0 {
            bail!(crate::i18n::text("msg.e4f1b1cdc0c70283"));
        }
        let format = Self {
            bits,
            big_endian: bytes[2] != 0,
            red_max: u16::from_be_bytes([bytes[4], bytes[5]]),
            green_max: u16::from_be_bytes([bytes[6], bytes[7]]),
            blue_max: u16::from_be_bytes([bytes[8], bytes[9]]),
            red_shift: bytes[10],
            green_shift: bytes[11],
            blue_shift: bytes[12],
        };
        if format
            .red_shift
            .max(format.green_shift)
            .max(format.blue_shift)
            >= format.bits
        {
            bail!(crate::i18n::text("msg.b3b2bc096501ecb5"));
        }
        Ok(format)
    }

    fn write_pixel(self, out: &mut Vec<u8>, red: u8, green: u8, blue: u8) {
        let scale = |value: u8, max: u16| -> u32 {
            if max == 0 {
                0
            } else {
                (u32::from(value) * u32::from(max) + 127) / 255
            }
        };
        let value = (scale(red, self.red_max) << self.red_shift)
            | (scale(green, self.green_max) << self.green_shift)
            | (scale(blue, self.blue_max) << self.blue_shift);
        let bytes = self.bytes();
        for index in 0..bytes {
            let shift = if self.big_endian {
                (bytes - 1 - index) * 8
            } else {
                index * 8
            };
            out.push((value >> shift) as u8);
        }
    }
}

#[derive(Clone, Copy)]
struct Rect {
    x: u16,
    y: u16,
    width: u16,
    height: u16,
}

pub struct ClientInfo {
    pub peer: SocketAddr,
    pub connected: Instant,
    pub view_only: bool,
}

struct Shared {
    stop: Arc<AtomicBool>,
    listener_released: Arc<AtomicBool>,
    streams: Mutex<Vec<TcpStream>>,
    clients: Mutex<Vec<ClientInfo>>,
    auth_failures: Mutex<HashMap<IpAddr, (u32, Instant)>>,
}

impl Shared {
    fn is_rate_limited(&self, ip: IpAddr) -> bool {
        let mut map = self
            .auth_failures
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        if let Some((count, since)) = map.get(&ip).copied() {
            if now.saturating_duration_since(since) >= AUTH_LOCKOUT {
                map.remove(&ip);
                false
            } else {
                count >= MAX_AUTH_FAILURES
            }
        } else {
            false
        }
    }

    fn record_auth_failure(&self, ip: IpAddr) {
        let mut map = self
            .auth_failures
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        map.retain(|_, (_, since)| now.saturating_duration_since(*since) < AUTH_LOCKOUT);
        let entry = map.entry(ip).or_insert((0, now));
        entry.0 = entry.0.saturating_add(1);
        entry.1 = now;
    }

    fn clear_auth_failures(&self, ip: IpAddr) {
        self.auth_failures
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&ip);
    }
}

pub struct Server {
    pub address: SocketAddr,
    shared: Arc<Shared>,
    deadline: Option<Instant>,
    worker: Mutex<Option<thread::JoinHandle<()>>>,
}

#[derive(Debug)]
struct BindError(SocketAddr);
impl std::fmt::Display for BindError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let address = self.0;
        f.write_str(&crate::tr_format!(
            "msg.0a52e4b981d39561",
            address = address
        ))
    }
}
impl std::error::Error for BindError {}

impl Server {
    pub fn start(
        address: SocketAddr,
        password: Zeroizing<String>,
        view_only: bool,
        limit: Option<Duration>,
    ) -> Result<Self> {
        Self::start_authorized(address, password, view_only, limit, None)
    }

    pub(crate) fn start_authorized(
        address: SocketAddr,
        password: Zeroizing<String>,
        view_only: bool,
        limit: Option<Duration>,
        permit: Option<crate::server_exposure::Permit>,
    ) -> Result<Self> {
        if !crate::enterprise_policy::current().allow_local_servers {
            bail!(crate::server_text::Text("msg.596ebff47c93b467"));
        }
        crate::server_exposure::require("VNC", address.into(), permit)?;
        anyhow::ensure!(
            password.len() <= 8 && (address.ip().is_loopback() || !password.is_empty()),
            crate::server_text::Text("msg.c39c4084e659e441")
        );
        let listener = TcpListener::bind(address).with_context(|| BindError(address))?;
        listener.set_nonblocking(true)?;
        let password = Arc::new(password);
        let shared = Arc::new(Shared {
            stop: Arc::new(AtomicBool::new(false)),
            listener_released: Arc::new(AtomicBool::new(false)),
            streams: Mutex::new(Vec::new()),
            clients: Mutex::new(Vec::new()),
            auth_failures: Mutex::new(HashMap::new()),
        });
        let thread_shared = shared.clone();
        let local = listener
            .local_addr()
            .context(crate::server_text::Text("msg.f3c7761319845e76"))?;
        let deadline = limit.map(|limit| Instant::now() + limit);
        let worker = thread::Builder::new()
            .name("vnc-server".into())
            .spawn(move || {
                while !thread_shared.stop.load(Ordering::Relaxed)
                    && !deadline.is_some_and(|d| Instant::now() >= d)
                {
                    match listener.accept() {
                        Ok((stream, peer)) => {
                            if thread_shared.is_rate_limited(peer.ip()) {
                                let _ = stream.shutdown(Shutdown::Both);
                                continue;
                            }
                            let reserved = {
                                let mut clients = thread_shared
                                    .clients
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner());
                                if clients.len() >= MAX_CLIENTS {
                                    false
                                } else {
                                    clients.push(ClientInfo {
                                        peer,
                                        connected: Instant::now(),
                                        view_only,
                                    });
                                    true
                                }
                            };
                            if !reserved {
                                refuse_inline(stream, crate::i18n::text("msg.af9cdc56de0e2141"));
                                continue;
                            }
                            let _ = stream.set_nodelay(true);
                            let _ = stream.set_nonblocking(false);
                            let _ = stream.set_read_timeout(Some(PRE_AUTH_TIMEOUT));
                            let _ = stream.set_write_timeout(Some(PRE_AUTH_TIMEOUT));
                            match stream.try_clone() {
                                Ok(clone) => {
                                    thread_shared
                                        .streams
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .push(clone);
                                }
                                Err(_) => {
                                    thread_shared
                                        .clients
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .retain(|client| client.peer != peer);
                                    continue;
                                }
                            }
                            let password = password.clone();
                            let shared = thread_shared.clone();
                            let client_deadline = deadline;
                            if thread::Builder::new()
                                .name("vnc-client".into())
                                .spawn(move || {
                                    serve(stream, peer, password, view_only, client_deadline, shared);
                                })
                                .is_err()
                            {
                                thread_shared
                                    .streams
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .retain(|candidate| {
                                        candidate
                                            .peer_addr()
                                            .map(|address| address != peer)
                                            .unwrap_or(false)
                                    });
                                thread_shared
                                    .clients
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .retain(|client| client.peer != peer);
                            }
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(80));
                        }
                        Err(_) => thread::sleep(Duration::from_millis(250)),
                    }
                }
                drop(listener);
                thread_shared
                    .listener_released
                    .store(true, Ordering::Release);
                thread_shared.stop.store(true, Ordering::Relaxed);
                if let Ok(streams) = thread_shared.streams.lock() {
                    for stream in streams.iter() {
                        let _ = stream.shutdown(Shutdown::Both);
                    }
                }
            })
            .context(crate::server_text::Text("msg.22afe1d442ecac5f"))?;
        Ok(Self {
            address: local,
            shared,
            deadline,
            worker: Mutex::new(Some(worker)),
        })
    }

    pub fn stop(&self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Ok(streams) = self.shared.streams.lock() {
            for stream in streams.iter() {
                let _ = stream.shutdown(Shutdown::Both);
            }
        }
        let handle = self
            .worker
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(handle) = handle {
            if handle.thread().id() != thread::current().id() {
                let _ = handle.join();
            }
        }
    }

    pub fn finished(&self) -> bool {
        self.shared.listener_released.load(Ordering::Acquire)
            || self.shared.stop.load(Ordering::Relaxed)
            || self
                .deadline
                .is_some_and(|deadline| Instant::now() >= deadline)
    }

    pub fn clients(&self) -> Vec<(SocketAddr, Duration, bool)> {
        let now = Instant::now();
        self.shared
            .clients
            .lock()
            .map(|clients| {
                clients
                    .iter()
                    .map(|client| {
                        (
                            client.peer,
                            now.saturating_duration_since(client.connected),
                            client.view_only,
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn view_only(&self) -> bool {
        self.shared
            .clients
            .lock()
            .map(|clients| clients.iter().all(|client| client.view_only))
            .unwrap_or(false)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

const MAX_FRAMEBUFFER_PIXELS: usize = 16 * 1024 * 1024;
const SESSION_POLL_TIMEOUT: Duration = Duration::from_millis(500);

fn refuse_inline(mut stream: TcpStream, reason: &str) {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_write_timeout(Some(Duration::from_millis(50)));
    let mut packet = Vec::with_capacity(VERSION_3_8.len() + 1 + 4 + reason.len());
    packet.extend_from_slice(VERSION_3_8);
    packet.push(0u8);
    packet.extend_from_slice(&(reason.len() as u32).to_be_bytes());
    packet.extend_from_slice(reason.as_bytes());
    let _ = stream.write_all(&packet);
    let _ = stream.shutdown(Shutdown::Both);
}

struct ClientSlotGuard {
    peer: SocketAddr,
    shared: Arc<Shared>,
}

impl Drop for ClientSlotGuard {
    fn drop(&mut self) {
        self.shared
            .streams
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|candidate| {
                candidate
                    .peer_addr()
                    .map(|address| address != self.peer)
                    .unwrap_or(false)
            });
        self.shared
            .clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|client| client.peer != self.peer);
    }
}

fn serve(
    mut stream: TcpStream,
    peer: SocketAddr,
    password: Arc<Zeroizing<String>>,
    view_only: bool,
    deadline: Option<Instant>,
    shared: Arc<Shared>,
) {
    let _guard = ClientSlotGuard {
        peer,
        shared: shared.clone(),
    };
    let result = session(&mut stream, peer, &password, view_only, deadline, &shared);
    if let Err(error) = result {
        let _ = error;
    }
    let _ = stream.shutdown(Shutdown::Both);
}

fn session(
    stream: &mut TcpStream,
    peer: SocketAddr,
    password: &str,
    view_only: bool,
    deadline: Option<Instant>,
    shared: &Shared,
) -> Result<()> {
    let expired = || {
        shared.stop.load(Ordering::Relaxed)
            || deadline.is_some_and(|limit| Instant::now() >= limit)
    };
    if expired() {
        return Ok(());
    }
    stream.write_all(VERSION_3_8)?;
    let mut version = [0u8; 12];
    stream
        .read_exact(&mut version)
        .context(crate::i18n::text("msg.65b47c0845af1d25"))?;
    let minor = client_version(&version)?;
    if negotiate_security(stream, peer, password, minor, shared)?.is_none() {
        return Ok(());
    }
    if expired() {
        return Ok(());
    }
    let mut client_init = [0u8; 1];
    stream.read_exact(&mut client_init)?;
    if expired() {
        return Ok(());
    }
    let mut desktop = platform::Desktop::open()?;
    let _ = stream.set_read_timeout(Some(SESSION_POLL_TIMEOUT));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
    let (width, height) = desktop.size();
    if width == 0 || height == 0 {
        bail!(crate::i18n::text("msg.9e30b74ad35eda28"));
    }
    if usize::from(width) * usize::from(height) > MAX_FRAMEBUFFER_PIXELS {
        bail!(crate::i18n::text("msg.5017e72483b472a1"));
    }
    let format = PixelFormat::server_default();
    let mut init = Vec::with_capacity(24 + 32);
    init.extend(width.to_be_bytes());
    init.extend(height.to_be_bytes());
    init.extend(format.to_bytes());
    let name = format!("QUASAR · {}", local_name());
    let name = name.chars().take(64).collect::<String>();
    init.extend((name.len() as u32).to_be_bytes());
    init.extend(name.as_bytes());
    stream.write_all(&init)?;

    let mut state = SessionState {
        format,
        last: vec![0u8; width as usize * height as usize * 4],
        size: (width, height),
        desktop_size_supported: false,
        last_capture: None,
        needs_full: false,
    };
    loop {
        if expired() {
            return Ok(());
        }
        let kind = match read_byte(stream) {
            Ok(kind) => kind,
            Err(error)
                if error.downcast_ref::<std::io::Error>().is_some_and(|io_err| {
                    matches!(
                        io_err.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    )
                }) =>
            {
                continue;
            }
            Err(_) => return Ok(()),
        };
        if expired() {
            return Ok(());
        }
        match kind {
            0 => {
                let mut header = [0u8; 3];
                stream.read_exact(&mut header)?;
                let mut body = [0u8; 16];
                stream.read_exact(&mut body)?;
                state.format = PixelFormat::from_bytes(&body)?;
            }
            2 => {
                let mut header = [0u8; 3];
                stream.read_exact(&mut header)?;
                let count = u16::from_be_bytes([header[1], header[2]]) as usize;
                let mut encodings = vec![0u8; count.saturating_mul(4)];
                stream.read_exact(&mut encodings)?;
                state.desktop_size_supported = encodings.chunks_exact(4).any(|encoding| {
                    i32::from_be_bytes([encoding[0], encoding[1], encoding[2], encoding[3]]) == -223
                });
            }
            3 => {
                let mut request = [0u8; 9];
                stream.read_exact(&mut request)?;
                if expired() {
                    return Ok(());
                }
                let incremental = request[0] != 0;
                let rect = Rect {
                    x: u16::from_be_bytes([request[1], request[2]]),
                    y: u16::from_be_bytes([request[3], request[4]]),
                    width: u16::from_be_bytes([request[5], request[6]]),
                    height: u16::from_be_bytes([request[7], request[8]]),
                };
                update(stream, &mut desktop, &mut state, rect, incremental)?;
            }
            4 => {
                let mut event = [0u8; 7];
                stream.read_exact(&mut event)?;
                if expired() {
                    return Ok(());
                }
                if !view_only {
                    desktop.key(
                        u32::from_be_bytes([event[3], event[4], event[5], event[6]]),
                        event[0] != 0,
                    );
                }
            }
            5 => {
                let mut event = [0u8; 5];
                stream.read_exact(&mut event)?;
                if expired() {
                    return Ok(());
                }
                if !view_only {
                    desktop.pointer(
                        u16::from_be_bytes([event[1], event[2]]),
                        u16::from_be_bytes([event[3], event[4]]),
                        event[0],
                    );
                }
            }
            6 => {
                let mut header = [0u8; 7];
                stream.read_exact(&mut header)?;
                let length =
                    u32::from_be_bytes([header[3], header[4], header[5], header[6]]) as usize;
                if length > MAX_TEXT {
                    bail!(crate::i18n::text("msg.84c80bc94cc9fda2"));
                }
                let mut text = vec![0u8; length];
                stream.read_exact(&mut text)?;
            }
            _ => return Ok(()),
        }
    }
}

struct SessionState {
    format: PixelFormat,
    last: Vec<u8>,
    size: (u16, u16),
    desktop_size_supported: bool,
    last_capture: Option<Instant>,
    needs_full: bool,
}

fn update(
    stream: &mut TcpStream,
    desktop: &mut platform::Desktop,
    state: &mut SessionState,
    requested: Rect,
    incremental: bool,
) -> Result<()> {
    let capture_due = state
        .last_capture
        .is_none_or(|last| last.elapsed() >= MIN_CAPTURE_INTERVAL);
    if capture_due {
        desktop.capture()?;
        state.last_capture = Some(Instant::now());
    }
    let (screen_width, screen_height) = desktop.size();
    let resized = (screen_width, screen_height) != state.size;
    if resized || state.last.len() != screen_width as usize * screen_height as usize * 4 {
        state.size = (screen_width, screen_height);
        state.last = vec![0u8; screen_width as usize * screen_height as usize * 4];
    }
    if resized && state.desktop_size_supported {
        send_rects(
            stream,
            state.format,
            desktop.pixels(),
            screen_width,
            &[],
            Some((screen_width, screen_height)),
        )?;
        state.needs_full = true;
        return Ok(());
    }
    if resized {
        bail!(crate::i18n::text("msg.219e16376df75738"));
    }
    let rect = Rect {
        x: requested.x.min(screen_width.saturating_sub(1)),
        y: requested.y.min(screen_height.saturating_sub(1)),
        width: requested
            .width
            .min(screen_width.saturating_sub(requested.x)),
        height: requested
            .height
            .min(screen_height.saturating_sub(requested.y)),
    };
    if rect.width == 0 || rect.height == 0 {
        write_update_header(stream, 0)?;
        return Ok(());
    }
    let frame = desktop.pixels();
    if !incremental || resized || state.needs_full {
        let rects = [rect];
        send_rects(stream, state.format, frame, screen_width, &rects, None)?;
        copy_rect(&mut state.last, frame, screen_width, rect);
        state.needs_full = false;
        return Ok(());
    }
    let tiles = changed_tiles(
        &state.last,
        frame,
        screen_width as usize,
        screen_height as usize,
        Rect {
            x: rect.x,
            y: rect.y,
            width: rect.width,
            height: rect.height,
        },
        MAX_RECTS_PER_UPDATE,
    );
    send_rects(stream, state.format, frame, screen_width, &tiles, None)?;
    for tile in &tiles {
        copy_rect(&mut state.last, frame, screen_width, *tile);
    }
    Ok(())
}

fn copy_rect(destination: &mut [u8], source: &[u8], width: u16, rect: Rect) {
    let row_bytes = rect.width as usize * 4;
    for line in 0..rect.height as usize {
        let offset = ((rect.y as usize + line) * width as usize + rect.x as usize) * 4;
        destination[offset..offset + row_bytes]
            .copy_from_slice(&source[offset..offset + row_bytes]);
    }
}

fn changed_tiles(
    previous: &[u8],
    current: &[u8],
    width: usize,
    height: usize,
    area: Rect,
    limit: usize,
) -> Vec<Rect> {
    let mut tiles = Vec::new();
    let x_end = (area.x as usize + area.width as usize).min(width);
    let y_end = (area.y as usize + area.height as usize).min(height);
    let mut y = area.y as usize;
    while y < y_end {
        let mut x = area.x as usize;
        while x < x_end {
            let tile_width = (width - x).min(TILE).min(x_end - x);
            let tile_height = (height - y).min(TILE).min(y_end - y);
            let mut changed = false;
            'rows: for line in y..y + tile_height {
                let start = (line * width + x) * 4;
                let end = start + tile_width * 4;
                if previous[start..end] != current[start..end] {
                    changed = true;
                    break 'rows;
                }
            }
            if changed {
                tiles.push(Rect {
                    x: x as u16,
                    y: y as u16,
                    width: tile_width as u16,
                    height: tile_height as u16,
                });
                if tiles.len() >= limit {
                    return tiles;
                }
            }
            x += TILE;
        }
        y += TILE;
    }
    tiles
}

fn write_update_header(stream: &mut TcpStream, count: u16) -> Result<()> {
    stream.write_all(&[0u8, 0])?;
    stream.write_all(&count.to_be_bytes())?;
    Ok(())
}

fn send_rects(
    stream: &mut TcpStream,
    format: PixelFormat,
    frame: &[u8],
    screen_width: u16,
    rects: &[Rect],
    desktop_size: Option<(u16, u16)>,
) -> Result<()> {
    let count = rects.len() + usize::from(desktop_size.is_some());
    if count > u16::MAX as usize {
        bail!(crate::i18n::text("msg.d0afdcb28e07646f"));
    }
    write_update_header(stream, count as u16)?;
    for rect in rects {
        stream.write_all(&rect.x.to_be_bytes())?;
        stream.write_all(&rect.y.to_be_bytes())?;
        stream.write_all(&rect.width.to_be_bytes())?;
        stream.write_all(&rect.height.to_be_bytes())?;
        stream.write_all(&0i32.to_be_bytes())?;
        let mut pixels =
            Vec::with_capacity(rect.width as usize * rect.height as usize * format.bytes());
        for line in 0..rect.height as usize {
            let row = ((rect.y as usize + line) * screen_width as usize + rect.x as usize) * 4;
            for column in 0..rect.width as usize {
                let pixel = row + column * 4;
                format.write_pixel(
                    &mut pixels,
                    frame[pixel + 2],
                    frame[pixel + 1],
                    frame[pixel],
                );
            }
        }
        stream.write_all(&pixels)?;
    }
    if let Some((width, height)) = desktop_size {
        stream.write_all(&0u16.to_be_bytes())?;
        stream.write_all(&0u16.to_be_bytes())?;
        stream.write_all(&width.to_be_bytes())?;
        stream.write_all(&height.to_be_bytes())?;
        stream.write_all(&(-223i32).to_be_bytes())?;
    }
    Ok(())
}

fn read_byte(stream: &mut TcpStream) -> Result<u8> {
    let mut byte = [0u8; 1];
    stream.read_exact(&mut byte)?;
    Ok(byte[0])
}

fn client_version(version: &[u8; 12]) -> Result<u8> {
    if &version[..4] != b"RFB " || version[7] != b'.' || version[11] != b'\n' {
        bail!(crate::i18n::text("msg.d8907170f97f391b"));
    }
    let major = std::str::from_utf8(&version[4..7])
        .ok()
        .and_then(|text| text.parse::<u32>().ok());
    let minor = std::str::from_utf8(&version[8..11])
        .ok()
        .and_then(|text| text.parse::<u32>().ok());
    Ok(match (major, minor) {
        (Some(3), Some(minor)) if minor >= 8 => 8,
        (Some(3), Some(7)) => 7,
        _ => 3,
    })
}

fn negotiate_security(
    stream: &mut TcpStream,
    peer: SocketAddr,
    password: &str,
    minor: u8,
    shared: &Shared,
) -> Result<Option<u8>> {
    let wanted = if password.is_empty() { 1u8 } else { 2u8 };
    let chosen = if minor >= 7 {
        stream.write_all(&[1u8, wanted])?;
        let choice = read_byte(stream)?;
        if choice != wanted {
            let reason = if password.is_empty() {
                crate::i18n::text("msg.06ac46ab3be73547")
            } else {
                crate::i18n::text("msg.5aa1b5c253ae7718")
            };
            security_result(stream, minor, wanted, false, reason)?;
            return Ok(None);
        }
        wanted
    } else {
        stream.write_all(&u32::from(wanted).to_be_bytes())?;
        wanted
    };
    if chosen == 2 {
        if shared.is_rate_limited(peer.ip()) {
            security_result(
                stream,
                minor,
                chosen,
                false,
                crate::i18n::text("msg.75b6798891709b03"),
            )?;
            return Ok(None);
        }
        let mut challenge = Zeroizing::new([0u8; 16]);
        fill_random(&mut challenge[..])?;
        stream.write_all(&challenge[..])?;
        let mut response = [0u8; 16];
        stream.read_exact(&mut response)?;
        let expected = response_for(password, &challenge)?;
        if !bool::from(response.ct_eq(&expected)) {
            shared.record_auth_failure(peer.ip());
            thread::sleep(Duration::from_millis(200));
            security_result(
                stream,
                minor,
                chosen,
                false,
                crate::i18n::text("msg.65667238249e95d1"),
            )?;
            return Ok(None);
        }
        shared.clear_auth_failures(peer.ip());
        security_result(stream, minor, chosen, true, "")?;
    } else if minor >= 8 {
        security_result(stream, minor, chosen, true, "")?;
    }
    Ok(Some(chosen))
}

fn security_result(
    stream: &mut TcpStream,
    minor: u8,
    security: u8,
    ok: bool,
    reason: &str,
) -> Result<()> {
    if ok {
        if minor >= 8 || security == 2 {
            stream.write_all(&0u32.to_be_bytes())?;
        }
        return Ok(());
    }
    stream.write_all(&1u32.to_be_bytes())?;
    if minor >= 8 {
        stream.write_all(&(reason.len() as u32).to_be_bytes())?;
        stream.write_all(reason.as_bytes())?;
    }
    Ok(())
}

fn response_for(password: &str, challenge: &[u8; 16]) -> Result<[u8; 16]> {
    let mut key = Zeroizing::new([0u8; 8]);
    for (out, input) in key.iter_mut().zip(password.as_bytes().iter().take(8)) {
        *out = input.reverse_bits();
    }
    let cipher = Des::new_from_slice(&key[..])
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.be4bc74b3df2fa51")))?;
    let mut response = *challenge;
    for block in response.chunks_exact_mut(8) {
        cipher.encrypt_block(GenericArray::from_mut_slice(block));
    }
    Ok(response)
}

fn fill_random(bytes: &mut [u8]) -> Result<()> {
    use rand_core::RngCore;
    rand_core::OsRng
        .try_fill_bytes(bytes)
        .context(crate::i18n::text("msg.be4bc74b3df2fa51"))
}

fn local_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| crate::i18n::text("msg.726e207c5a8d5507").to_owned())
}

#[derive(Clone, Copy)]
enum ServerStatus {
    Stopped,
    Finished,
    Stopping,
    Running(SocketAddr),
}

pub struct Manager {
    exposure: crate::server_exposure::Consent,
    settings: Settings,
    settings_snapshot: storage::JsonSnapshot,
    password: Zeroizing<String>,
    server: Option<Server>,
    error: Option<anyhow::Error>,
    status: ServerStatus,
}

impl Manager {
    pub fn new() -> Self {
        let (settings_snapshot, loaded) =
            storage::JsonSnapshot::load::<Settings>("vnc-server.json");
        let (settings, error) = match loaded {
            Ok(settings) => (settings, None),
            Err(error) => (
                Settings {
                    view_only: true,
                    ..Default::default()
                },
                Some(error),
            ),
        };
        Self {
            exposure: Default::default(),
            settings,
            settings_snapshot,
            password: Zeroizing::new(String::new()),
            server: None,
            error,
            status: ServerStatus::Stopped,
        }
    }

    pub fn poll(&mut self) {
        if self.server.as_ref().is_some_and(Server::finished) {
            self.server = None;
            self.status = ServerStatus::Finished;
        }
    }

    fn start(&mut self) {
        self.error = None;
        let result = (|| -> Result<Server> {
            if !crate::enterprise_policy::current().allow_local_servers {
                bail!(crate::server_text::Text("msg.596ebff47c93b467"));
            }
            let address = self
                .settings
                .address
                .trim()
                .parse::<SocketAddr>()
                .context(crate::server_text::Text("msg.2a0faa705a8b1647"))?;
            let limit = (self.settings.minutes > 0)
                .then(|| Duration::from_secs(u64::from(self.settings.minutes) * 60));
            self.settings_snapshot
                .save("vnc-server.json", &self.settings)?;
            Server::start_authorized(
                address,
                Zeroizing::new(self.password.to_string()),
                self.settings.view_only,
                limit,
                self.exposure.permit(address.into()),
            )
        })();
        match result {
            Ok(server) => {
                self.password.zeroize();
                self.status = ServerStatus::Running(server.address);
                self.server = Some(server);
            }
            Err(error) => self.error = Some(error),
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui) {
        ui.heading(crate::i18n::text("msg.83a11c433ac8a783"));
        if self.settings_snapshot.is_blocked()
            && self.server.is_none()
            && ui
                .button(crate::i18n::text("msg.ad9a55c3de21fc4d"))
                .clicked()
        {
            match self
                .settings_snapshot
                .replace_with_backup("vnc-server.json", &self.settings)
            {
                Ok(_) => self.error = None,
                Err(error) => self.error = Some(error),
            }
        }
        ui.small(crate::i18n::text("msg.7119915bd71b6309"));
        ui.add_enabled_ui(self.server.is_none(), |ui| {
            ui.horizontal(|ui| {
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.734f1208bcdc3757"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add(egui::DragValue::new(&mut self.settings.minutes).range(0..=1440))
                        .on_hover_text(crate::i18n::text("msg.90898b939bda32af"));
                    crate::ui_widgets::field_label(ui, crate::i18n::text("msg.9b73536613e9aea0"));
                    crate::ui_widgets::pasteable_singleline_with_id(
                        ui,
                        ui.next_auto_id(),
                        egui::TextEdit::singleline(&mut self.settings.address)
                            .desired_width(f32::INFINITY),
                    );
                });
            });
            ui.horizontal(|ui| {
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.2fe04a29706f6d9b"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.checkbox(
                        &mut self.settings.view_only,
                        crate::i18n::text("msg.65329f77aad11ffc"),
                    );
                    crate::ui_widgets::secret_text_edit_enabled(
                        ui,
                        true,
                        ui.make_persistent_id("vnc-server-password"),
                        None,
                        &mut *self.password,
                    );
                });
            });
            self.exposure
                .show(ui, "VNC", &self.settings.address, self.password.is_empty());
            crate::ui_widgets::right_actions(ui, |ui| {
                if ui
                    .add_enabled(
                        crate::enterprise_policy::current().allow_local_servers
                            && self.settings.address.trim().parse::<SocketAddr>().is_ok(),
                        egui::Button::new(crate::i18n::text("msg.ef4b288a45b2209c")),
                    )
                    .clicked()
                {
                    self.start();
                }
            });
        });
        if let Some(server) = &self.server {
            let clients = server.clients();
            let connected = clients.len();
            ui.monospace(crate::i18n::phrase(
                "msg.61fea6d66b26cc8b",
                &[
                    ("address", server.address.to_string()),
                    ("count", clients.len().to_string()),
                ],
            ));
            for (peer, duration, view_only) in clients {
                let template = if view_only {
                    "msg.9779b87575c7be5f"
                } else {
                    "msg.d1b58c0b29fccbf6"
                };
                ui.small(crate::i18n::phrase(
                    template,
                    &[("peer", peer.to_string()), ("duration", human(duration))],
                ));
            }
            ui.horizontal_wrapped(|ui| {
                if ui
                    .button(crate::i18n::text("msg.72a7549bb18f19ed"))
                    .clicked()
                {
                    ui.ctx().copy_text(server.address.to_string());
                }
                if ui
                    .button(crate::i18n::text("msg.b55c9b8431a3ad07"))
                    .clicked()
                {
                    server.stop();
                    self.status = ServerStatus::Stopping;
                }
            });
            if connected > 0 && server.view_only() {
                ui.small(crate::i18n::text("msg.fec4e1babcc094cd"));
            }
        }
        ui.label(match self.status {
            ServerStatus::Stopped => crate::i18n::text("msg.39e74d43c11a72f1").to_owned(),
            ServerStatus::Finished => crate::i18n::text("msg.d5f89e548d0fccf9").to_owned(),
            ServerStatus::Stopping => crate::i18n::text("msg.5278f65bf45ffe64").to_owned(),
            ServerStatus::Running(address) => crate::tr_format!("msg.32f526119c356b83", address),
        });
        if let Some(error) = &self.error {
            crate::ui_widgets::error_notification(
                ui,
                &crate::tr_format!("msg.f95e8defbbcf7b7e", error = error),
            );
        }
    }
}

impl Drop for Manager {
    fn drop(&mut self) {
        self.password.zeroize();
        if let Some(server) = &self.server {
            server.stop();
        }
    }
}

fn human(duration: Duration) -> String {
    let seconds = duration.as_secs();
    if seconds < 60 {
        crate::tr_format!("msg.3eef9270fc50ef0e", seconds = seconds)
    } else if seconds < 3600 {
        crate::tr_format!("msg.fb0e3447fdab8486", seconds / 60)
    } else {
        crate::tr_format!("msg.2cbbfff5f6fd8bec", seconds / 3600, seconds % 3600 / 60)
    }
}

#[cfg(windows)]
mod platform {

    use anyhow::{bail, Result};
    use std::{ffi::c_void, mem::size_of, ptr};

    type Handle = *mut c_void;

    const SM_XVIRTUALSCREEN: i32 = 76;
    const SM_YVIRTUALSCREEN: i32 = 77;
    const SM_CXVIRTUALSCREEN: i32 = 78;
    const SM_CYVIRTUALSCREEN: i32 = 79;
    const SRCCOPY: u32 = 0x00CC0020;
    const DIB_RGB_COLORS: u32 = 0;
    const INPUT_KEYBOARD: u32 = 1;
    const INPUT_MOUSE: u32 = 0;
    const KEYEVENTF_KEYUP: u32 = 0x0002;
    const KEYEVENTF_UNICODE: u32 = 0x0004;
    const MOUSEEVENTF_MOVE: u32 = 0x0001;
    const MOUSEEVENTF_LEFTDOWN: u32 = 0x0002;
    const MOUSEEVENTF_LEFTUP: u32 = 0x0004;
    const MOUSEEVENTF_RIGHTDOWN: u32 = 0x0008;
    const MOUSEEVENTF_RIGHTUP: u32 = 0x0010;
    const MOUSEEVENTF_MIDDLEDOWN: u32 = 0x0020;
    const MOUSEEVENTF_MIDDLEUP: u32 = 0x0040;
    const MOUSEEVENTF_WHEEL: u32 = 0x0800;
    const MOUSEEVENTF_HWHEEL: u32 = 0x1000;
    const MOUSEEVENTF_ABSOLUTE: u32 = 0x8000;
    const MOUSEEVENTF_VIRTUALDESK: u32 = 0x4000;
    const WHEEL_DELTA: i32 = 120;

    #[repr(C)]
    struct BitmapInfoHeader {
        size: u32,
        width: i32,
        height: i32,
        planes: u16,
        bit_count: u16,
        compression: u32,
        size_image: u32,
        x_pels: i32,
        y_pels: i32,
        clr_used: u32,
        clr_important: u32,
    }

    #[repr(C)]
    struct RgbQuad {
        blue: u8,
        green: u8,
        red: u8,
        reserved: u8,
    }

    #[repr(C)]
    struct BitmapInfo {
        header: BitmapInfoHeader,
        colors: [RgbQuad; 1],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct MouseInput {
        dx: i32,
        dy: i32,
        mouse_data: u32,
        flags: u32,
        time: u32,
        extra: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct KeyboardInput {
        virtual_key: u16,
        scan_code: u16,
        flags: u32,
        time: u32,
        extra: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct HardwareInput {
        message: u32,
        param_l: u16,
        param_h: u16,
    }

    #[repr(C)]
    union InputUnion {
        mouse: MouseInput,
        keyboard: KeyboardInput,
        hardware: HardwareInput,
    }

    #[repr(C)]
    struct Input {
        kind: u32,
        data: InputUnion,
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetDC(window: Handle) -> Handle;
        fn ReleaseDC(window: Handle, dc: Handle) -> i32;
        fn GetSystemMetrics(index: i32) -> i32;
        fn SendInput(count: u32, inputs: *const Input, size: i32) -> u32;
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn CreateCompatibleDC(dc: Handle) -> Handle;
        fn CreateCompatibleBitmap(dc: Handle, width: i32, height: i32) -> Handle;
        fn SelectObject(dc: Handle, object: Handle) -> Handle;
        fn BitBlt(
            destination: Handle,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
            source: Handle,
            source_x: i32,
            source_y: i32,
            operation: u32,
        ) -> i32;
        fn GetDIBits(
            dc: Handle,
            bitmap: Handle,
            start: u32,
            lines: u32,
            bits: *mut c_void,
            info: *mut BitmapInfo,
            usage: u32,
        ) -> i32;
        fn DeleteObject(object: Handle) -> i32;
        fn DeleteDC(dc: Handle) -> i32;
    }

    pub struct Desktop {
        width: u16,
        height: u16,
        pixels: Vec<u8>,
        pressed: Vec<u16>,
        buttons: u8,
    }

    fn metrics() -> (i32, i32, i32, i32) {
        unsafe {
            let mut width = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let mut height = GetSystemMetrics(SM_CYVIRTUALSCREEN);
            if width <= 0 {
                width = GetSystemMetrics(0);
            }
            if height <= 0 {
                height = GetSystemMetrics(1);
            }
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                width,
                height,
            )
        }
    }

    impl Desktop {
        pub fn open() -> Result<Self> {
            let (_, _, width, height) = metrics();
            if width <= 0 || height <= 0 {
                bail!(crate::i18n::text("msg.f185f952a72a103a"));
            }
            let (width, height) = (width as u16, height as u16);
            if usize::from(width) * usize::from(height) > super::MAX_FRAMEBUFFER_PIXELS {
                bail!(crate::i18n::text("msg.5017e72483b472a1"));
            }
            Ok(Self {
                width,
                height,
                pixels: vec![0u8; width as usize * height as usize * 4],
                pressed: Vec::new(),
                buttons: 0,
            })
        }

        pub fn size(&self) -> (u16, u16) {
            (self.width, self.height)
        }
        pub fn pixels(&self) -> &[u8] {
            &self.pixels
        }

        pub fn capture(&mut self) -> Result<()> {
            let (origin_x, origin_y, width, height) = metrics();
            if width <= 0 || height <= 0 {
                bail!(crate::i18n::text("msg.9e30b74ad35eda28"));
            }
            let (width, height) = (width as u16, height as u16);
            if usize::from(width) * usize::from(height) > super::MAX_FRAMEBUFFER_PIXELS {
                bail!(crate::i18n::text("msg.5017e72483b472a1"));
            }
            if (width, height) != (self.width, self.height) {
                self.width = width;
                self.height = height;
                self.pixels.resize(width as usize * height as usize * 4, 0);
            }
            unsafe {
                let screen = GetDC(ptr::null_mut());
                if screen.is_null() {
                    bail!(crate::i18n::text("msg.a011ed43cdb407a3"));
                }
                let memory = CreateCompatibleDC(screen);
                let bitmap = CreateCompatibleBitmap(screen, i32::from(width), i32::from(height));
                if memory.is_null() || bitmap.is_null() {
                    if !bitmap.is_null() {
                        DeleteObject(bitmap);
                    }
                    if !memory.is_null() {
                        DeleteDC(memory);
                    }
                    ReleaseDC(ptr::null_mut(), screen);
                    bail!(crate::i18n::text("msg.5b992937f8c2762e"));
                }
                let previous = SelectObject(memory, bitmap);
                let copied = BitBlt(
                    memory,
                    0,
                    0,
                    i32::from(width),
                    i32::from(height),
                    screen,
                    origin_x,
                    origin_y,
                    SRCCOPY,
                );
                let mut info = BitmapInfo {
                    header: BitmapInfoHeader {
                        size: size_of::<BitmapInfoHeader>() as u32,
                        width: i32::from(width),
                        height: -i32::from(height),
                        planes: 1,
                        bit_count: 32,
                        compression: 0,
                        size_image: u32::from(width) * u32::from(height) * 4,
                        x_pels: 0,
                        y_pels: 0,
                        clr_used: 0,
                        clr_important: 0,
                    },
                    colors: [RgbQuad {
                        blue: 0,
                        green: 0,
                        red: 0,
                        reserved: 0,
                    }],
                };
                let lines = if copied != 0 {
                    GetDIBits(
                        memory,
                        bitmap,
                        0,
                        u32::from(height),
                        self.pixels.as_mut_ptr().cast(),
                        &mut info,
                        DIB_RGB_COLORS,
                    )
                } else {
                    0
                };
                SelectObject(memory, previous);
                DeleteObject(bitmap);
                DeleteDC(memory);
                ReleaseDC(ptr::null_mut(), screen);
                if copied == 0 || lines != i32::from(height) {
                    bail!(crate::i18n::text("msg.2982511ef8545363"));
                }
            }
            Ok(())
        }

        pub fn key(&mut self, keysym: u32, down: bool) {
            if let Some(virtual_key) = virtual_key(keysym) {
                if down {
                    if !self.pressed.contains(&virtual_key) {
                        self.pressed.push(virtual_key);
                    }
                } else {
                    self.pressed.retain(|key| *key != virtual_key);
                }
                send_keyboard(virtual_key, 0, down, false);
            } else if let Some(character) = character(keysym) {
                if down {
                    send_keyboard(0, character, true, true);
                }
            }
        }

        pub fn pointer(&mut self, x: u16, y: u16, buttons: u8) {
            let (_, _, width, height) = metrics();
            let target_x = if width > 1 {
                (i64::from(x) * 65535 / (i64::from(width) - 1)) as i32
            } else {
                0
            };
            let target_y = if height > 1 {
                (i64::from(y) * 65535 / (i64::from(height) - 1)) as i32
            } else {
                0
            };
            send_mouse(
                target_x,
                target_y,
                0,
                MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
            );
            let changed = self.buttons ^ buttons;
            for (bit, down_flag, up_flag) in [
                (1u8, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
                (2, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
                (4, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
            ] {
                if changed & bit != 0 {
                    send_mouse(
                        0,
                        0,
                        0,
                        if buttons & bit != 0 {
                            down_flag
                        } else {
                            up_flag
                        },
                    );
                }
            }
            if buttons & 8 != 0 && self.buttons & 8 == 0 {
                send_mouse(0, 0, WHEEL_DELTA as u32, MOUSEEVENTF_WHEEL);
            }
            if buttons & 16 != 0 && self.buttons & 16 == 0 {
                send_mouse(0, 0, (-WHEEL_DELTA) as u32, MOUSEEVENTF_WHEEL);
            }
            if buttons & 32 != 0 && self.buttons & 32 == 0 {
                send_mouse(0, 0, WHEEL_DELTA as u32, MOUSEEVENTF_HWHEEL);
            }
            if buttons & 64 != 0 && self.buttons & 64 == 0 {
                send_mouse(0, 0, (-WHEEL_DELTA) as u32, MOUSEEVENTF_HWHEEL);
            }
            self.buttons = buttons;
        }

        pub fn release_all(&mut self) {
            let pressed: Vec<u16> = self.pressed.drain(..).collect();
            for key in pressed {
                send_keyboard(key, 0, false, false);
            }
            for (bit, flag) in [
                (1u8, MOUSEEVENTF_LEFTUP),
                (2, MOUSEEVENTF_MIDDLEUP),
                (4, MOUSEEVENTF_RIGHTUP),
            ] {
                if self.buttons & bit != 0 {
                    send_mouse(0, 0, 0, flag);
                }
            }
            self.buttons = 0;
        }
    }

    impl Drop for Desktop {
        fn drop(&mut self) {
            self.release_all();
        }
    }

    fn send_keyboard(virtual_key: u16, scan: u16, down: bool, unicode: bool) {
        let mut flags = if down { 0 } else { KEYEVENTF_KEYUP };
        if unicode {
            flags |= KEYEVENTF_UNICODE;
        }
        let input = Input {
            kind: INPUT_KEYBOARD,
            data: InputUnion {
                keyboard: KeyboardInput {
                    virtual_key,
                    scan_code: scan,
                    flags,
                    time: 0,
                    extra: 0,
                },
            },
        };
        unsafe {
            SendInput(1, &input, size_of::<Input>() as i32);
        }
    }

    fn send_mouse(dx: i32, dy: i32, data: u32, flags: u32) {
        let input = Input {
            kind: INPUT_MOUSE,
            data: InputUnion {
                mouse: MouseInput {
                    dx,
                    dy,
                    mouse_data: data,
                    flags,
                    time: 0,
                    extra: 0,
                },
            },
        };
        unsafe {
            SendInput(1, &input, size_of::<Input>() as i32);
        }
    }

    pub(super) fn virtual_key(keysym: u32) -> Option<u16> {
        Some(match keysym {
            0xff08 => 0x08,
            0xff09 => 0x09,
            0xff0d => 0x0D,
            0xff1b => 0x1B,
            0xff63 => 0x2D,
            0xffff => 0x2E,
            0xff50 => 0x24,
            0xff57 => 0x23,
            0xff55 => 0x21,
            0xff56 => 0x22,
            0xff51 => 0x25,
            0xff52 => 0x26,
            0xff53 => 0x27,
            0xff54 => 0x28,
            0xffe1 | 0xffe2 => 0xA0,
            0xffe3 | 0xffe4 => 0xA2,
            0xffe9 | 0xffea => 0xA4,
            0xffeb | 0xffec => 0x5B,
            0xffbe..=0xffc9 => 0x70 + (keysym - 0xffbe) as u16,
            _ => return None,
        })
    }

    pub(super) fn character(keysym: u32) -> Option<u16> {
        if keysym & 0xff00 == 0xff00 {
            return None;
        }
        let code = if keysym & 0xff00_0000 != 0 {
            keysym & 0x00ff_ffff
        } else {
            keysym
        };
        if code == 0 || code > 0xFFFF {
            return None;
        }
        char::from_u32(code)
            .filter(|character| !character.is_control())
            .map(|character| character as u16)
    }
}

#[cfg(target_os = "linux")]
mod platform {

    use anyhow::{bail, Context, Result};
    use std::{
        ffi::{c_char, c_int, c_uint, c_ulong, c_void, CString},
        sync::OnceLock,
    };

    type Display = *mut c_void;
    type Window = c_ulong;
    type XImage = *mut c_void;

    const ZPIXMAP: c_int = 2;
    const ALL_PLANES: c_ulong = !0;

    #[repr(C)]
    struct XImagePrefix {
        width: c_int,
        height: c_int,
        xoffset: c_int,
        format: c_int,
        data: *mut u8,
        byte_order: c_int,
        bitmap_unit: c_int,
        bitmap_bit_order: c_int,
        bitmap_pad: c_int,
        depth: c_int,
        bytes_per_line: c_int,
        bits_per_pixel: c_int,
        red_mask: c_ulong,
        green_mask: c_ulong,
        blue_mask: c_ulong,
    }

    struct Xlib {
        open_display: unsafe extern "C" fn(*const c_char) -> Display,
        close_display: unsafe extern "C" fn(Display) -> c_int,
        default_screen: unsafe extern "C" fn(Display) -> c_int,
        root_window: unsafe extern "C" fn(Display, c_int) -> Window,
        display_width: unsafe extern "C" fn(Display, c_int) -> c_int,
        display_height: unsafe extern "C" fn(Display, c_int) -> c_int,
        get_image: unsafe extern "C" fn(
            Display,
            Window,
            c_int,
            c_int,
            c_uint,
            c_uint,
            c_ulong,
            c_int,
        ) -> XImage,
        destroy_image: Option<unsafe extern "C" fn(XImage) -> c_int>,
        free: unsafe extern "C" fn(*mut c_void) -> c_int,
        keysym_to_keycode: unsafe extern "C" fn(Display, c_ulong) -> u8,
        flush: unsafe extern "C" fn(Display) -> c_int,
        fake_key: unsafe extern "C" fn(Display, c_uint, c_int, c_ulong) -> c_int,
        fake_button: unsafe extern "C" fn(Display, c_uint, c_int, c_ulong) -> c_int,
        fake_motion: unsafe extern "C" fn(Display, c_int, c_int, c_int, c_ulong) -> c_int,
    }

    static XLIB: OnceLock<Option<Xlib>> = OnceLock::new();

    impl Xlib {
        fn load() -> Option<Self> {
            unsafe {
                let x11 = dlopen(b"libX11.so.6\0")?;
                let xtst = dlopen(b"libXtst.so.6\0")?;
                if let Some(init_threads) =
                    symbol::<unsafe extern "C" fn() -> c_int>(x11, b"XInitThreads\0")
                {
                    init_threads();
                }
                Some(Self {
                    open_display: symbol(x11, b"XOpenDisplay\0")?,
                    close_display: symbol(x11, b"XCloseDisplay\0")?,
                    default_screen: symbol(x11, b"XDefaultScreen\0")?,
                    root_window: symbol(x11, b"XRootWindow\0")?,
                    display_width: symbol(x11, b"XDisplayWidth\0")?,
                    display_height: symbol(x11, b"XDisplayHeight\0")?,
                    get_image: symbol(x11, b"XGetImage\0")?,
                    destroy_image: symbol(x11, b"XDestroyImage\0"),
                    free: symbol(x11, b"XFree\0")?,
                    keysym_to_keycode: symbol(x11, b"XKeysymToKeycode\0")?,
                    flush: symbol(x11, b"XFlush\0")?,
                    fake_key: symbol(xtst, b"XTestFakeKeyEvent\0")?,
                    fake_button: symbol(xtst, b"XTestFakeButtonEvent\0")?,
                    fake_motion: symbol(xtst, b"XTestFakeMotionEvent\0")?,
                })
            }
        }

        unsafe fn release_image(&self, image: XImage) {
            if let Some(destroy) = self.destroy_image {
                destroy(image);
            } else {
                let prefix = &*(image as *const XImagePrefix);
                if !prefix.data.is_null() {
                    (self.free)(prefix.data.cast::<c_void>());
                }
                (self.free)(image);
            }
        }
    }

    unsafe fn dlopen(name: &[u8]) -> Option<*mut c_void> {
        let handle = libc::dlopen(
            name.as_ptr().cast::<c_char>(),
            libc::RTLD_NOW | libc::RTLD_LOCAL,
        );
        (!handle.is_null()).then_some(handle)
    }

    unsafe fn symbol<T: Copy>(handle: *mut c_void, name: &[u8]) -> Option<T> {
        assert_eq!(std::mem::size_of::<T>(), std::mem::size_of::<*mut c_void>());
        let pointer = libc::dlsym(handle, name.as_ptr().cast::<c_char>());
        if pointer.is_null() {
            None
        } else {
            Some(std::mem::transmute_copy(&pointer))
        }
    }

    fn library() -> Result<&'static Xlib> {
        XLIB.get_or_init(|| Xlib::load())
            .as_ref()
            .context(crate::i18n::text("msg.083a1e109d257615"))
    }

    #[derive(Clone, Copy)]
    enum WaylandCaptureTool {
        Grim,
        Spectacle,
        GnomeScreenshot,
    }

    const WAYLAND_TOOL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

    fn run_command_status_bounded(
        cmd: &mut std::process::Command,
        timeout: std::time::Duration,
    ) -> std::io::Result<std::process::ExitStatus> {
        let mut child = cmd
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()?;
        let deadline = std::time::Instant::now() + timeout;
        loop {
            match child.try_wait()? {
                Some(status) => return Ok(status),
                None => {
                    if std::time::Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::TimedOut,
                            "Wayland helper timed out",
                        ));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(15));
                }
            }
        }
    }

    fn run_command_stdout_bounded(
        cmd: &mut std::process::Command,
        timeout: std::time::Duration,
    ) -> std::io::Result<(std::process::ExitStatus, Vec<u8>)> {
        use std::io::Read;
        let mut child = cmd
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()?;
        let stdout_pipe = child.stdout.take();
        let reader = stdout_pipe.map(|mut pipe| {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = pipe.take(32 * 1024 * 1024).read_to_end(&mut buf);
                buf
            })
        });
        let deadline = std::time::Instant::now() + timeout;
        let status = loop {
            match child.try_wait()? {
                Some(status) => break status,
                None => {
                    if std::time::Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::TimedOut,
                            "Wayland capture timed out",
                        ));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(15));
                }
            }
        };
        let bytes = reader
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default();
        Ok((status, bytes))
    }

    impl WaylandCaptureTool {
        fn detect() -> Option<Self> {
            let exists = |bin: &str| {
                std::env::var_os("PATH").is_some_and(|p| {
                    std::env::split_paths(&p).any(|dir| dir.join(bin).is_file())
                })
            };
            if exists("grim") {
                Some(Self::Grim)
            } else if exists("spectacle") {
                Some(Self::Spectacle)
            } else if exists("gnome-screenshot") {
                Some(Self::GnomeScreenshot)
            } else {
                None
            }
        }

        fn capture_rgba(&self, temp_dir: &std::path::Path) -> Result<(u16, u16, Vec<u8>)> {
            use std::process::Command;
            let bytes = match self {
                Self::Grim => {
                    let mut cmd = Command::new("grim");
                    cmd.args(["-t", "png", "-"]);
                    let (status, stdout) =
                        run_command_stdout_bounded(&mut cmd, WAYLAND_TOOL_TIMEOUT)?;
                    if !status.success() {
                        bail!("grim capture failed");
                    }
                    stdout
                }
                Self::Spectacle => {
                    let path = temp_dir.join("frame.png");
                    let mut cmd = Command::new("spectacle");
                    cmd.args(["-b", "-n", "-f", "-o"]).arg(&path);
                    let status = run_command_status_bounded(&mut cmd, WAYLAND_TOOL_TIMEOUT)?;
                    if !status.success() {
                        bail!("spectacle capture failed");
                    }
                    std::fs::read(&path)?
                }
                Self::GnomeScreenshot => {
                    let path = temp_dir.join("frame.png");
                    let mut cmd = Command::new("gnome-screenshot");
                    cmd.arg("-f").arg(&path);
                    let status = run_command_status_bounded(&mut cmd, WAYLAND_TOOL_TIMEOUT)?;
                    if !status.success() {
                        bail!("gnome-screenshot capture failed");
                    }
                    std::fs::read(&path)?
                }
            };
            let img = image::load_from_memory(&bytes)?.to_rgba8();
            let (w, h) = img.dimensions();
            if w == 0 || h == 0 || w > u32::from(u16::MAX) || h > u32::from(u16::MAX) {
                bail!(crate::i18n::text("msg.3b837913689b2ca7"));
            }
            if (w as usize).saturating_mul(h as usize) > super::MAX_FRAMEBUFFER_PIXELS {
                bail!(crate::i18n::text("msg.5017e72483b472a1"));
            }
            let raw = img.into_raw();
            let mut bgra = Vec::with_capacity(raw.len());
            for px in raw.chunks_exact(4) {
                bgra.push(px[2]);
                bgra.push(px[1]);
                bgra.push(px[0]);
                bgra.push(255);
            }
            Ok((w as u16, h as u16, bgra))
        }
    }

    enum Backend {
        X11 {
            display: Display,
            screen: c_int,
            xlib: &'static Xlib,
            pressed_keys: Vec<u8>,
        },
        Wayland {
            tool: WaylandCaptureTool,
            temp_dir: tempfile::TempDir,
            has_ydotool: bool,
        },
    }

    pub struct Desktop {
        backend: Backend,
        width: u16,
        height: u16,
        pixels: Vec<u8>,
        buttons: u8,
    }

    impl Desktop {
        fn open_wayland() -> Result<Self> {
            let tool = WaylandCaptureTool::detect()
                .context("Wayland screen capture requires grim, spectacle, or gnome-screenshot")?;
            let temp_dir = tempfile::tempdir()?;
            let (width, height, pixels) = tool.capture_rgba(temp_dir.path())?;
            let has_ydotool = std::env::var_os("PATH").is_some_and(|p| {
                std::env::split_paths(&p).any(|dir| dir.join("ydotool").is_file())
            });
            Ok(Self {
                backend: Backend::Wayland {
                    tool,
                    temp_dir,
                    has_ydotool,
                },
                width,
                height,
                pixels,
                buttons: 0,
            })
        }

        pub fn open() -> Result<Self> {
            let prefer_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
            if prefer_wayland && std::env::var_os("DISPLAY").is_none() {
                return Self::open_wayland();
            }
            if std::env::var_os("DISPLAY").is_none() {
                bail!(crate::i18n::text("msg.9567590bf9a6bfa0"));
            }
            let xlib = match library() {
                Ok(lib) => lib,
                Err(_) if prefer_wayland => return Self::open_wayland(),
                Err(err) => return Err(err),
            };
            let name = std::env::var("DISPLAY").unwrap_or_default();
            let name = CString::new(name).context(crate::i18n::text("msg.8c9a85f3afb591a5"))?;
            unsafe {
                let display = (xlib.open_display)(name.as_ptr());
                if display.is_null() {
                    if prefer_wayland {
                        return Self::open_wayland();
                    }
                    bail!(crate::i18n::text("msg.042d29e46d369baa"));
                }
                let screen = (xlib.default_screen)(display);
                let width = (xlib.display_width)(display, screen);
                let height = (xlib.display_height)(display, screen);
                if width <= 0
                    || height <= 0
                    || width > i32::from(u16::MAX)
                    || height > i32::from(u16::MAX)
                {
                    (xlib.close_display)(display);
                    bail!(crate::i18n::text("msg.3b837913689b2ca7"));
                }
                if (width as usize).saturating_mul(height as usize)
                    > super::MAX_FRAMEBUFFER_PIXELS
                {
                    (xlib.close_display)(display);
                    bail!(crate::i18n::text("msg.5017e72483b472a1"));
                }
                Ok(Self {
                    backend: Backend::X11 {
                        display,
                        screen,
                        xlib,
                        pressed_keys: Vec::new(),
                    },
                    width: width as u16,
                    height: height as u16,
                    pixels: vec![0u8; width as usize * height as usize * 4],
                    buttons: 0,
                })
            }
        }

        pub fn size(&self) -> (u16, u16) {
            (self.width, self.height)
        }
        pub fn pixels(&self) -> &[u8] {
            &self.pixels
        }

        pub fn capture(&mut self) -> Result<()> {
            match &self.backend {
                Backend::Wayland { tool, temp_dir, .. } => {
                    let (w, h, bgra) = tool.capture_rgba(temp_dir.path())?;
                    self.width = w;
                    self.height = h;
                    self.pixels = bgra;
                    Ok(())
                }
                Backend::X11 {
                    display,
                    screen,
                    xlib,
                    ..
                } => {
                    let display = *display;
                    let screen = *screen;
                    let xlib = *xlib;
                    unsafe {
                        let width = (xlib.display_width)(display, screen);
                        let height = (xlib.display_height)(display, screen);
                        if width <= 0
                            || height <= 0
                            || width > i32::from(u16::MAX)
                            || height > i32::from(u16::MAX)
                        {
                            bail!(crate::i18n::text("msg.3b837913689b2ca7"));
                        }
                        if (width as usize).saturating_mul(height as usize)
                            > super::MAX_FRAMEBUFFER_PIXELS
                        {
                            bail!(crate::i18n::text("msg.5017e72483b472a1"));
                        }
                        if (width as u16, height as u16) != (self.width, self.height) {
                            self.width = width as u16;
                            self.height = height as u16;
                            self.pixels.resize(width as usize * height as usize * 4, 0);
                        }
                        let root = (xlib.root_window)(display, screen);
                        let image = (xlib.get_image)(
                            display,
                            root,
                            0,
                            0,
                            width as c_uint,
                            height as c_uint,
                            ALL_PLANES,
                            ZPIXMAP,
                        );
                        if image.is_null() {
                            bail!(crate::i18n::text("msg.ffbd012f799090f0"));
                        }
                        let prefix = &*(image as *const XImagePrefix);
                        let (stride, total_bytes) = match super::validate_ximage_layout(
                            prefix.width,
                            prefix.height,
                            prefix.bits_per_pixel,
                            prefix.bytes_per_line,
                            !prefix.data.is_null(),
                            prefix.red_mask as u64,
                            prefix.green_mask as u64,
                            prefix.blue_mask as u64,
                            width,
                            height,
                        ) {
                            Ok(layout) => layout,
                            Err(error) => {
                                xlib.release_image(image);
                                return Err(error);
                            }
                        };
                        let (red_mask, green_mask, blue_mask) =
                            (prefix.red_mask, prefix.green_mask, prefix.blue_mask);
                        let data = std::slice::from_raw_parts(prefix.data, total_bytes);
                        for y in 0..height as usize {
                            for x in 0..width as usize {
                                let offset = y * stride + x * 4;
                                let value = match prefix.byte_order {
                                    0 => u32::from_le_bytes([
                                        data[offset],
                                        data[offset + 1],
                                        data[offset + 2],
                                        data[offset + 3],
                                    ]),
                                    _ => u32::from_be_bytes([
                                        data[offset],
                                        data[offset + 1],
                                        data[offset + 2],
                                        data[offset + 3],
                                    ]),
                                };
                                let target = (y * width as usize + x) * 4;
                                self.pixels[target] = channel(value, blue_mask);
                                self.pixels[target + 1] = channel(value, green_mask);
                                self.pixels[target + 2] = channel(value, red_mask);
                                self.pixels[target + 3] = 255;
                            }
                        }
                        xlib.release_image(image);
                    }
                    Ok(())
                }
            }
        }

        pub fn key(&mut self, keysym: u32, down: bool) {
            match &mut self.backend {
                Backend::X11 {
                    display,
                    xlib,
                    pressed_keys,
                    ..
                } => {
                    let keycode = unsafe { (xlib.keysym_to_keycode)(*display, keysym as c_ulong) };
                    if keycode == 0 {
                        return;
                    }
                    if down {
                        if !pressed_keys.contains(&keycode) {
                            pressed_keys.push(keycode);
                        }
                    } else {
                        pressed_keys.retain(|&code| code != keycode);
                    }
                    unsafe {
                        (xlib.fake_key)(*display, c_uint::from(keycode), c_int::from(down), 0);
                        (xlib.flush)(*display);
                    }
                }
                Backend::Wayland { has_ydotool, .. } => {
                    if *has_ydotool && down && (0x20..=0x7e).contains(&keysym) {
                        if let Some(ch) = char::from_u32(keysym) {
                            let mut cmd = std::process::Command::new("ydotool");
                            cmd.args(["type", "--", &ch.to_string()]);
                            let _ = run_command_status_bounded(&mut cmd, WAYLAND_TOOL_TIMEOUT);
                        }
                    }
                }
            }
        }

        pub fn pointer(&mut self, x: u16, y: u16, buttons: u8) {
            match &self.backend {
                Backend::X11 {
                    display,
                    screen,
                    xlib,
                    ..
                } => {
                    unsafe {
                        (xlib.fake_motion)(*display, *screen, i32::from(x), i32::from(y), 0);
                        for (bit, number) in [(1u8, 1u32), (2, 2), (4, 3)] {
                            if self.buttons & bit != buttons & bit {
                                (xlib.fake_button)(
                                    *display,
                                    number,
                                    c_int::from(buttons & bit != 0),
                                    0,
                                );
                            }
                        }
                        for (bit, number) in [(8u8, 4u32), (16, 5), (32, 6), (64, 7)] {
                            if buttons & bit != 0 && self.buttons & bit == 0 {
                                (xlib.fake_button)(*display, number, 1, 0);
                                (xlib.fake_button)(*display, number, 0, 0);
                            }
                        }
                        (xlib.flush)(*display);
                    }
                }
                Backend::Wayland { has_ydotool, .. } => {
                    if *has_ydotool {
                        let mut move_cmd = std::process::Command::new("ydotool");
                        move_cmd.args([
                            "mousemove",
                            "-a",
                            "-x",
                            &x.to_string(),
                            "-y",
                            &y.to_string(),
                        ]);
                        let _ = run_command_status_bounded(&mut move_cmd, WAYLAND_TOOL_TIMEOUT);
                        for (bit, down_code, up_code) in [
                            (1u8, "0x40", "0x80"),
                            (2u8, "0x42", "0x82"),
                            (4u8, "0x41", "0x81"),
                        ] {
                            if self.buttons & bit != buttons & bit {
                                let code = if buttons & bit != 0 { down_code } else { up_code };
                                let mut click_cmd = std::process::Command::new("ydotool");
                                click_cmd.args(["click", code]);
                                let _ = run_command_status_bounded(
                                    &mut click_cmd,
                                    WAYLAND_TOOL_TIMEOUT,
                                );
                            }
                        }
                    }
                }
            }
            self.buttons = buttons;
        }

        pub fn release_all(&mut self) {
            if let Backend::X11 {
                display,
                xlib,
                pressed_keys,
                ..
            } = &mut self.backend
            {
                unsafe {
                    for keycode in pressed_keys.drain(..) {
                        (xlib.fake_key)(*display, c_uint::from(keycode), 0, 0);
                    }
                    for (bit, number) in [(1u8, 1u32), (2, 2), (4, 3)] {
                        if self.buttons & bit != 0 {
                            (xlib.fake_button)(*display, number, 0, 0);
                        }
                    }
                    (xlib.flush)(*display);
                }
            }
            self.buttons = 0;
        }
    }

    impl Drop for Desktop {
        fn drop(&mut self) {
            self.release_all();
            if let Backend::X11 { display, xlib, .. } = &self.backend {
                unsafe {
                    (xlib.close_display)(*display);
                }
            }
        }
    }

    fn channel(value: u32, mask: c_ulong) -> u8 {
        let shift = mask.trailing_zeros();
        let maximum = mask >> shift;
        if maximum == 0 {
            return 0;
        }
        let component = (value & mask as u32) >> shift;
        (component * 255 / maximum as u32) as u8
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod platform {
    use anyhow::{bail, Result};

    pub struct Desktop;

    impl Desktop {
        pub fn open() -> Result<Self> {
            bail!(crate::i18n::text("msg.5207cae68ffac854"));
        }
        pub fn size(&self) -> (u16, u16) {
            (0, 0)
        }
        pub fn pixels(&self) -> &[u8] {
            &[]
        }
        pub fn capture(&mut self) -> Result<()> {
            Ok(())
        }
        pub fn key(&mut self, _: u32, _: bool) {}
        pub fn pointer(&mut self, _: u16, _: u16, _: u8) {}
        pub fn release_all(&mut self) {}
    }
}

#[cfg(any(target_os = "linux", test))]
fn validate_ximage_layout(
    img_width: i32,
    img_height: i32,
    bits_per_pixel: i32,
    bytes_per_line: i32,
    data_non_null: bool,
    red_mask: u64,
    green_mask: u64,
    blue_mask: u64,
    expected_width: i32,
    expected_height: i32,
) -> Result<(usize, usize)> {
    if bits_per_pixel != 32 || !data_non_null {
        bail!(crate::i18n::text("msg.b4dde668de570d1d"));
    }
    if red_mask == 0 || green_mask == 0 || blue_mask == 0 {
        bail!(crate::i18n::text("msg.a6c83653845db1a8"));
    }
    if expected_width <= 0
        || expected_height <= 0
        || img_width < expected_width
        || img_height < expected_height
        || bytes_per_line <= 0
    {
        bail!(crate::i18n::text("msg.b4dde668de570d1d"));
    }
    let min_stride = (expected_width as usize)
        .checked_mul(4)
        .ok_or_else(|| anyhow::anyhow!(crate::i18n::text("msg.b4dde668de570d1d")))?;
    let stride = bytes_per_line as usize;
    if stride < min_stride {
        bail!(crate::i18n::text("msg.b4dde668de570d1d"));
    }
    let total_bytes = stride
        .checked_mul(expected_height as usize)
        .ok_or_else(|| anyhow::anyhow!(crate::i18n::text("msg.b4dde668de570d1d")))?;
    Ok((stride, total_bytes))
}


