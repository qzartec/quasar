use anyhow::{bail, Context, Result};
use portable_pty::{native_pty_system, Child, CommandBuilder, PtySize};
use std::{
    collections::VecDeque,
    io::{Read, Write},
    net::{Shutdown, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
        Arc, Condvar, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Pty,
    Telnet,
    Tcp,
    Serial,
    NamedPipe,
}
pub const MAX_QUEUED_DATA_BYTES: usize = 1024 * 1024;
const QUIESCENT_DROP_GAP: Duration = Duration::from_millis(50);

pub enum Control {
    Resize(u16, u16),
    Break,
    Lines { dtr: bool, rts: bool },
    #[allow(dead_code)]
    DropFloodUntilQuiescent,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HostMetrics {
    pub cpu_ticks: Option<(u64, u64)>,
    pub load: Option<f32>,
    pub memory: Option<u8>,
    pub uptime: Option<u64>,
    pub hostname: Option<String>,
}

pub enum Event {
    Data(Vec<u8>),
    ConnectLog(String),
    ConnectMethodResolved(crate::ssh_options::ConnectMethod),
    OpenSshFallback(String),
    SshInfo(Box<crate::ssh_session_info::Info>),
    HostMetrics(HostMetrics),
    ShellNonce(String),
    Status(String),
    StatusPhrase(&'static str),
    StatusExit(u32),
    StatusNamedPipe(String),
    Error(String),
    ZmodemOffer(crate::zmodem::ZmodemOffer),
    SshShellEnded,
    Closed,
}

#[derive(Debug, PartialEq, Eq)]
pub enum StreamChunk<'a> {
    Passthrough(&'a [u8]),
    PassthroughOwned(Vec<u8>),
    ZmodemOffer {
        passthrough_before: Vec<u8>,
        offer: crate::zmodem::ZmodemOffer,
        zmodem_bytes: Vec<u8>,
    },
    ZmodemData(Vec<u8>),
    ZmodemCancelled {
        passthrough_after: Vec<u8>,
    },
}

#[cfg_attr(not(test), allow(dead_code))]
#[derive(Default)]
pub struct BoundedEventQueue {
    queue: VecDeque<Event>,
    queued_data_bytes: usize,
    dropping_flood: bool,
    last_flood_at: Option<Instant>,
}

#[cfg_attr(not(test), allow(dead_code))]
impl BoundedEventQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn queued_data_bytes(&self) -> usize {
        self.queued_data_bytes
    }

    pub fn is_dropping_flood(&self) -> bool {
        self.dropping_flood
    }

    pub fn drop_flood_until_quiescent(&mut self, now: Instant) {
        self.dropping_flood = true;
        self.last_flood_at = Some(now);
        self.queue.retain(|event| !matches!(event, Event::Data(_)));
        self.queued_data_bytes = 0;
    }

    pub fn try_push(&mut self, event: Event, now: Instant) -> Result<(), Event> {
        if self.dropping_flood {
            let quiescent = self
                .last_flood_at
                .is_some_and(|last| now.saturating_duration_since(last) >= QUIESCENT_DROP_GAP);
            if quiescent {
                self.dropping_flood = false;
                self.last_flood_at = None;
            } else if matches!(event, Event::Data(_)) {
                self.last_flood_at = Some(now);
                return Ok(());
            }
        }
        if let Event::Data(ref bytes) = event {
            if self.queued_data_bytes > 0
                && self.queued_data_bytes.saturating_add(bytes.len()) > MAX_QUEUED_DATA_BYTES
            {
                return Err(event);
            }
            self.queued_data_bytes = self.queued_data_bytes.saturating_add(bytes.len());
        }
        self.queue.push_back(event);
        Ok(())
    }

    pub fn pop(&mut self) -> Option<Event> {
        let event = self.queue.pop_front()?;
        if let Event::Data(ref bytes) = event {
            self.queued_data_bytes = self.queued_data_bytes.saturating_sub(bytes.len());
        }
        Some(event)
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum EscapeString {
    #[default]
    None,
    EscSeen,
    InOsc,
    InOscEsc,
    InDcsOrApc,
    InDcsOrApcEsc,
}

#[derive(Default)]
pub struct ZmodemStreamFilter {
    matched: u8,
    active: bool,
    cancel_run: u8,
    skip_cancel_bs: u8,
    esc: EscapeString,
}

impl ZmodemStreamFilter {
    pub fn new() -> Self {
        Self::default()
    }

    

    

    pub fn finish(&mut self) {
        self.active = false;
        self.matched = 0;
        self.cancel_run = 0;
        self.skip_cancel_bs = 0;
        self.esc = EscapeString::None;
    }

    pub fn flush_pending(&mut self) -> &'static [u8] {
        let len = usize::from(self.matched);
        self.matched = 0;
        &b"**\x18B0"[..len.min(5)]
    }

    pub fn feed<'a>(&mut self, chunk: &'a [u8]) -> StreamChunk<'a> {
        if self.active {
            for (index, &byte) in chunk.iter().enumerate() {
                if byte == crate::zmodem::ZDLE {
                    self.cancel_run = self.cancel_run.saturating_add(1);
                    if self.cancel_run >= 5 {
                        self.active = false;
                        self.matched = 0;
                        self.cancel_run = 0;
                        self.skip_cancel_bs = 5;
                        let mut pos = index + 1;
                        while pos < chunk.len()
                            && self.skip_cancel_bs > 0
                            && chunk[pos] == crate::zmodem::BS
                        {
                            pos += 1;
                            self.skip_cancel_bs -= 1;
                        }
                        if pos < chunk.len() {
                            self.skip_cancel_bs = 0;
                        }
                        return StreamChunk::ZmodemCancelled {
                            passthrough_after: chunk[pos..].to_vec(),
                        };
                    }
                } else {
                    self.cancel_run = 0;
                }
            }
            return StreamChunk::ZmodemData(chunk.to_vec());
        }

        let mut slice = chunk;
        if self.skip_cancel_bs > 0 {
            let mut skipped = 0usize;
            while skipped < slice.len()
                && self.skip_cancel_bs > 0
                && slice[skipped] == crate::zmodem::BS
            {
                skipped += 1;
                self.skip_cancel_bs -= 1;
            }
            if skipped < slice.len() {
                self.skip_cancel_bs = 0;
            }
            slice = &slice[skipped..];
        }

        if self.matched == 0
            && self.esc == EscapeString::None
            && !slice.contains(&crate::zmodem::ZPAD)
            && !slice.contains(&0x1B)
        {
            return StreamChunk::Passthrough(slice);
        }

        let mut passthrough = Vec::with_capacity(slice.len() + usize::from(self.matched));
        for (index, &byte) in slice.iter().enumerate() {
            match self.esc {
                EscapeString::None => {
                    if byte == 0x1B {
                        if self.matched > 0 {
                            let pending = usize::from(self.matched).min(5);
                            passthrough.extend_from_slice(&b"**\x18B0"[..pending]);
                            self.matched = 0;
                        }
                        passthrough.push(byte);
                        self.esc = EscapeString::EscSeen;
                        continue;
                    }
                }
                EscapeString::EscSeen => {
                    if byte == b']' {
                        passthrough.push(byte);
                        self.esc = EscapeString::InOsc;
                        continue;
                    }
                    if byte == b'P' || byte == b'_' {
                        passthrough.push(byte);
                        self.esc = EscapeString::InDcsOrApc;
                        continue;
                    }
                    if byte == 0x1B {
                        passthrough.push(byte);
                        continue;
                    }
                    self.esc = EscapeString::None;
                }
                EscapeString::InOsc => {
                    passthrough.push(byte);
                    match byte {
                        0x07 | 0x18 | 0x1A => self.esc = EscapeString::None,
                        0x1B => self.esc = EscapeString::InOscEsc,
                        _ => {}
                    }
                    continue;
                }
                EscapeString::InOscEsc => {
                    passthrough.push(byte);
                    match byte {
                        b'\\' | 0x07 | 0x18 | 0x1A => self.esc = EscapeString::None,
                        0x1B => {}
                        b']' => self.esc = EscapeString::InOsc,
                        b'P' | b'_' => self.esc = EscapeString::InDcsOrApc,
                        _ => self.esc = EscapeString::None,
                    }
                    continue;
                }
                EscapeString::InDcsOrApc => {
                    passthrough.push(byte);
                    match byte {
                        0x18 | 0x1A => self.esc = EscapeString::None,
                        0x1B => self.esc = EscapeString::InDcsOrApcEsc,
                        _ => {}
                    }
                    continue;
                }
                EscapeString::InDcsOrApcEsc => {
                    passthrough.push(byte);
                    match byte {
                        b'\\' | 0x18 | 0x1A => self.esc = EscapeString::None,
                        0x1B => {}
                        b']' => self.esc = EscapeString::InOsc,
                        b'P' | b'_' => self.esc = EscapeString::InDcsOrApc,
                        _ => self.esc = EscapeString::None,
                    }
                    continue;
                }
            }
            match self.matched {
                0 => {
                    if byte == b'*' {
                        self.matched = 1;
                    } else {
                        passthrough.push(byte);
                    }
                }
                1 => {
                    if byte == b'*' {
                        self.matched = 2;
                    } else {
                        passthrough.push(b'*');
                        passthrough.push(byte);
                        self.matched = 0;
                    }
                }
                2 => {
                    if byte == 0x18 {
                        self.matched = 3;
                    } else if byte == b'*' {
                        passthrough.push(b'*');
                    } else {
                        passthrough.extend_from_slice(b"**");
                        passthrough.push(byte);
                        self.matched = 0;
                    }
                }
                3 => {
                    if byte == b'B' {
                        self.matched = 4;
                    } else if byte == b'*' {
                        passthrough.extend_from_slice(b"**\x18");
                        self.matched = 1;
                    } else {
                        passthrough.extend_from_slice(b"**\x18");
                        passthrough.push(byte);
                        self.matched = 0;
                    }
                }
                4 => {
                    if byte == b'0' {
                        self.matched = 5;
                    } else if byte == b'*' {
                        passthrough.extend_from_slice(b"**\x18B");
                        self.matched = 1;
                    } else {
                        passthrough.extend_from_slice(b"**\x18B");
                        passthrough.push(byte);
                        self.matched = 0;
                    }
                }
                _ => {
                    if byte == b'0' || byte == b'1' {
                        let direction = if byte == b'0' {
                            crate::zmodem::ZmodemDirection::Receive
                        } else {
                            crate::zmodem::ZmodemDirection::Send
                        };
                        self.matched = 0;
                        self.active = true;
                        self.cancel_run = 0;
                        let tail = &slice[index + 1..];
                        let mut zmodem_bytes = Vec::with_capacity(6 + tail.len());
                        zmodem_bytes.extend_from_slice(&[b'*', b'*', 0x18, b'B', b'0', byte]);
                        zmodem_bytes.extend_from_slice(tail);
                        let offer = crate::zmodem::ZmodemOffer {
                            direction,
                            initial_bytes: zmodem_bytes.clone(),
                        };
                        return StreamChunk::ZmodemOffer {
                            passthrough_before: passthrough,
                            offer,
                            zmodem_bytes,
                        };
                    } else if byte == b'*' {
                        passthrough.extend_from_slice(b"**\x18B0");
                        self.matched = 1;
                    } else {
                        passthrough.extend_from_slice(b"**\x18B0");
                        passthrough.push(byte);
                        self.matched = 0;
                    }
                }
            }
        }
        StreamChunk::PassthroughOwned(passthrough)
    }

    pub fn emit_chunk(&mut self, chunk: &[u8], mut emit: impl FnMut(Event)) {
        match self.feed(chunk) {
            StreamChunk::Passthrough(slice) => {
                if !slice.is_empty() {
                    emit(Event::Data(slice.to_vec()));
                }
            }
            StreamChunk::PassthroughOwned(bytes) => {
                if !bytes.is_empty() {
                    emit(Event::Data(bytes));
                }
            }
            StreamChunk::ZmodemOffer {
                passthrough_before,
                offer,
                ..
            } => {
                if !passthrough_before.is_empty() {
                    emit(Event::Data(passthrough_before));
                }
                emit(Event::ZmodemOffer(offer));
            }
            StreamChunk::ZmodemData(bytes) => {
                if !bytes.is_empty() {
                    emit(Event::Data(bytes));
                }
            }
            StreamChunk::ZmodemCancelled { passthrough_after } => {
                let mut combined = Vec::with_capacity(
                    crate::zmodem::CANCEL_SEQUENCE.len() + passthrough_after.len(),
                );
                combined.extend_from_slice(&crate::zmodem::CANCEL_SEQUENCE);
                combined.extend_from_slice(&passthrough_after);
                emit(Event::Data(combined));
            }
        }
    }

    
}
pub type Input = Receiver<Zeroizing<Vec<u8>>>;
pub type Controls = Receiver<Control>;
pub type Output = crate::ui_widgets::WakeSyncSender<Event>;
pub type Socket = Arc<Mutex<Option<TcpStream>>>;

pub struct Connection {
    pub kind: Kind,
    pub events: Receiver<Event>,
    input: SyncSender<Zeroizing<Vec<u8>>>,
    controls: SyncSender<Control>,
    stop: Arc<AtomicBool>,
    zmodem_reset: Arc<AtomicBool>,
    zmodem_raw: Arc<AtomicBool>,
    drop_flood: Arc<AtomicBool>,
    drop_flood_since: Arc<Mutex<Option<Instant>>>,
    binary_clean: bool,
    input_waker: Option<Arc<dyn Fn() + Send + Sync>>,
    socket: Socket,
    child: Option<Arc<Mutex<Box<dyn Child + Send + Sync>>>>,
    #[cfg(windows)]
    process_tree: Option<crate::process_tree::ProcessTree>,
}

#[cfg_attr(not(test), allow(dead_code))]
impl Connection {
    pub(crate) fn channels(kind: Kind) -> (Self, Input, Controls, Output) {
        Self::channels_with_waker(kind, None)
    }

    pub(crate) fn channels_with_waker(
        kind: Kind,
        input_waker: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> (Self, Input, Controls, Output) {
        let (input, input_rx) = mpsc::sync_channel(128);
        let (controls, control_rx) = mpsc::sync_channel(32);
        let (output, events) = mpsc::sync_channel(64);
        let output = crate::ui_widgets::WakeSyncSender::new(output);
        (
            Self {
                kind,
                events,
                input,
                controls,
                stop: Arc::new(AtomicBool::new(false)),
                zmodem_reset: Arc::new(AtomicBool::new(false)),
                zmodem_raw: Arc::new(AtomicBool::new(false)),
                drop_flood: Arc::new(AtomicBool::new(false)),
                drop_flood_since: Arc::new(Mutex::new(None)),
                binary_clean: true,
                input_waker,
                socket: Arc::new(Mutex::new(None)),
                child: None,
                #[cfg(windows)]
                process_tree: None,
            },
            input_rx,
            control_rx,
            output,
        )
    }

    pub(crate) fn stop_token(&self) -> Arc<AtomicBool> {
        self.stop.clone()
    }

    pub(crate) fn zmodem_reset_token(&self) -> Arc<AtomicBool> {
        self.zmodem_reset.clone()
    }

    pub(crate) fn drop_flood_token(&self) -> Arc<AtomicBool> {
        self.drop_flood.clone()
    }

    pub(crate) fn drop_flood_since_token(&self) -> Arc<Mutex<Option<Instant>>> {
        self.drop_flood_since.clone()
    }

    pub fn is_binary_clean(&self) -> bool {
        self.binary_clean
    }

    pub fn set_zmodem_raw(&self, raw: bool) {
        self.zmodem_raw.store(raw, Ordering::Release);
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_zmodem_raw(&self) -> bool {
        self.zmodem_raw.load(Ordering::Acquire)
    }

    pub fn reset_zmodem_filter(&self) {
        self.zmodem_raw.store(false, Ordering::Release);
        self.zmodem_reset.store(true, Ordering::Release);
    }

    pub fn worker_with_zmodem(
        kind: Kind,
        work: impl FnOnce(
                Input,
                Controls,
                Output,
                Arc<AtomicBool>,
                Socket,
                Arc<AtomicBool>,
                Arc<AtomicBool>,
            ) -> Result<()>
            + Send
            + 'static,
    ) -> Self {
        Self::worker_with_zmodem_and_waker(kind, None, work)
    }

    pub fn worker_with_zmodem_and_waker(
        kind: Kind,
        input_waker: Option<Arc<dyn Fn() + Send + Sync>>,
        work: impl FnOnce(
                Input,
                Controls,
                Output,
                Arc<AtomicBool>,
                Socket,
                Arc<AtomicBool>,
                Arc<AtomicBool>,
            ) -> Result<()>
            + Send
            + 'static,
    ) -> Self {
        let (connection, input, controls, output) = Self::channels_with_waker(kind, input_waker);
        let stop = connection.stop.clone();
        let socket = connection.socket.clone();
        let zmodem_reset = connection.zmodem_reset.clone();
        let zmodem_raw = connection.zmodem_raw.clone();
        thread::spawn(move || {
            let result = work(
                input,
                controls,
                output.clone(),
                stop.clone(),
                socket.clone(),
                zmodem_reset,
                zmodem_raw.clone(),
            );
            zmodem_raw.store(false, Ordering::Release);
            if let Err(error) = result {
                if !stop.load(Ordering::Relaxed) {
                    let _ = output.send(Event::Error(format!("{error:#}")));
                }
            }
            stop.store(true, Ordering::Relaxed);
            if let Some(socket) = socket
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_ref()
            {
                let _ = socket.shutdown(Shutdown::Both);
            }
            let _ = output.send(Event::Closed);
        });
        connection
    }

    pub fn pty(command: CommandBuilder) -> Result<Self> {
        Self::pty_inner(command, None)
    }
    pub fn pty_ssh(
        command: CommandBuilder,
        diagnostic: crate::ssh_session_info::OpenSsh,
    ) -> Result<Self> {
        let mut conn = Self::pty_inner(command, Some(diagnostic))?;
        conn.binary_clean = !cfg!(windows);
        Ok(conn)
    }
    fn pty_inner(
        command: CommandBuilder,
        diagnostic: Option<crate::ssh_session_info::OpenSsh>,
    ) -> Result<Self> {
        let pair = native_pty_system().openpty(PtySize {
            rows: 30,
            cols: 100,
            pixel_width: 0,
            pixel_height: 0,
        })?;
        let mut reader = pair.master.try_clone_reader()?;
        let mut writer = pair.master.take_writer()?;
        let child = pair
            .slave
            .spawn_command(command)
            .context(crate::i18n::text("msg.47e997ac36a1986b"))?;
        drop(pair.slave);
        let (mut connection, input, controls, output) = Self::channels(Kind::Pty);
        #[cfg(windows)]
        if let Some(pid) = child.process_id() {
            connection.process_tree = crate::process_tree::ProcessTree::attach_pid(pid).ok();
        }
        let child = Arc::new(Mutex::new(child));
        connection.child = Some(child.clone());
        let wait_output = output.clone();
        let wait_stop = connection.stop.clone();
        let wait_done = Arc::new((Mutex::new(false), Condvar::new()));
        let wait_done_bg = wait_done.clone();
        let wait_handle = thread::spawn(move || {
            loop {
                let result = child
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .try_wait();
                match result {
                    Ok(Some(status)) => {
                        let _ = wait_output.send(Event::StatusExit(status.exit_code()));
                        break;
                    }
                    Ok(None) => {
                        if wait_stop.load(Ordering::Relaxed) {
                            thread::park_timeout(Duration::from_millis(20));
                            if let Ok(Some(status)) = child
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .try_wait()
                            {
                                let _ = wait_output.send(Event::StatusExit(status.exit_code()));
                            }
                            break;
                        }
                        thread::park_timeout(Duration::from_millis(50));
                    }
                    Err(error) => {
                        let _ = wait_output.send(Event::Error(crate::tr_format!(
                            "msg.bc44174512dbcdaa",
                            error = error
                        )));
                        break;
                    }
                }
            }
            let (lock, cvar) = &*wait_done_bg;
            let mut done = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *done = true;
            cvar.notify_all();
        });
        let diagnostic = diagnostic.map(|value| Arc::new(Mutex::new(value)));
        if let Some(poll_diag) = diagnostic.as_ref().map(Arc::clone) {
            let poll_stop = connection.stop.clone();
            let poll_output = output.clone();
            thread::spawn(move || {
                while !poll_stop.load(Ordering::Relaxed) {
                    let polled = poll_diag
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .poll();
                    if let Some(info) = polled {
                        let _ = poll_output.send(Event::SshInfo(Box::new(info)));
                        break;
                    }
                    thread::sleep(Duration::from_millis(45));
                }
            });
        }
        let closed_sent = Arc::new(AtomicBool::new(false));
        let read_closed_sent = closed_sent.clone();
        let read_stop = connection.stop.clone();
        let read_zmodem_reset = connection.zmodem_reset_token();
        let read_drop_flood = connection.drop_flood_token();
        let read_drop_flood_since = connection.drop_flood_since_token();
        let read_output = output.clone();
        let wait_thread = wait_handle.thread().clone();
        thread::spawn(move || {
            let mut buffer = [0; 16384];
            let mut zmodem_filter = ZmodemStreamFilter::new();
            while !read_stop.load(Ordering::Relaxed) {
                match reader.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(n) => {
                        let now = Instant::now();
                        let dropping_flood = if read_drop_flood.load(Ordering::Acquire) {
                            let mut guard = read_drop_flood_since
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            match *guard {
                                Some(last)
                                    if now.saturating_duration_since(last)
                                        >= QUIESCENT_DROP_GAP =>
                                {
                                    *guard = None;
                                    read_drop_flood.store(false, Ordering::Release);
                                    false
                                }
                                Some(_) => {
                                    *guard = Some(now);
                                    true
                                }
                                None => {
                                    *guard = Some(now);
                                    true
                                }
                            }
                        } else {
                            false
                        };
                        if let Some(info) = diagnostic.as_ref().and_then(|value| {
                            value
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .poll()
                        }) {
                            if read_output.send(Event::SshInfo(Box::new(info))).is_err() {
                                break;
                            }
                        }
                        if read_zmodem_reset.swap(false, Ordering::AcqRel) {
                            zmodem_filter.finish();
                        }
                        let mut disconnected = false;
                        zmodem_filter.emit_chunk(&buffer[..n], |event| {
                            if dropping_flood && matches!(event, Event::Data(_)) {
                                return;
                            }
                            if !disconnected && read_output.send(event).is_err() {
                                disconnected = true;
                            }
                        });
                        if disconnected {
                            break;
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(error) => {
                        if !read_stop.load(Ordering::Relaxed)
                            && !matches!(
                                error.kind(),
                                std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::UnexpectedEof
                            )
                            && !is_unix_pty_eio(&error)
                        {
                            let _ = read_output.send(Event::Error(crate::tr_format!(
                                "msg.575ba0c97c796c3d",
                                error = error
                            )));
                        }
                        break;
                    }
                }
            }
            let tail = zmodem_filter.flush_pending();
            if !tail.is_empty() {
                let _ = read_output.send(Event::Data(tail.to_vec()));
            }
            if let Some(info) = diagnostic.as_ref().and_then(|value| {
                value
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .poll()
            }) {
                let _ = read_output.send(Event::SshInfo(Box::new(info)));
            }
            if let Some(error) = diagnostic.as_ref().and_then(|value| {
                value
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .failure()
            }) {
                let _ = read_output.send(Event::Error(error));
            }
            read_stop.store(true, Ordering::Relaxed);
            wait_thread.unpark();
            let (lock, cvar) = &*wait_done;
            let guard = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let _ = cvar.wait_timeout_while(guard, Duration::from_millis(250), |done| !*done);
            if !read_closed_sent.swap(true, Ordering::AcqRel) {
                let _ = read_output.send(Event::Closed);
            }
        });
        let write_stop = connection.stop.clone();
        let write_output = output.clone();
        let write_closed_sent = closed_sent.clone();
        thread::spawn(move || {
            while !write_stop.load(Ordering::Relaxed) {
                match input.recv_timeout(Duration::from_millis(50)) {
                    Ok(bytes) => {
                        if let Err(error) = writer.write_all(&bytes).and_then(|_| writer.flush()) {
                            if !write_stop.load(Ordering::Relaxed) {
                                let _ = write_output.send(Event::Error(crate::tr_format!(
                                    "msg.5029087f0de76422",
                                    error = error
                                )));
                            }
                            write_stop.store(true, Ordering::Relaxed);
                            if !write_closed_sent.swap(true, Ordering::AcqRel) {
                                let _ = write_output.send(Event::Closed);
                            }
                            break;
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(_) => break,
                }
            }
        });
        let control_stop = connection.stop.clone();
        let control_drop_flood = connection.drop_flood_token();
        let control_drop_flood_since = connection.drop_flood_since_token();
        thread::spawn(move || {
            let master = pair.master;
            while !control_stop.load(Ordering::Relaxed) {
                match controls.recv_timeout(Duration::from_millis(50)) {
                    Ok(Control::Resize(rows, cols)) => {
                        if let Err(error) = master.resize(PtySize {
                            rows,
                            cols,
                            pixel_width: 0,
                            pixel_height: 0,
                        }) {
                            let _ = output.send(Event::Error(crate::tr_format!(
                                "msg.dc1c5a6cfab8e365",
                                error = error
                            )));
                        }
                    }
                    Ok(Control::DropFloodUntilQuiescent) => {
                        let mut guard = control_drop_flood_since
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        *guard = Some(Instant::now());
                        control_drop_flood.store(true, Ordering::Release);
                    }
                    Ok(_) => {
                        let _ = output.send(Event::Error(
                            crate::i18n::text("msg.1fd7b95d39311483").into(),
                        ));
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(_) => break,
                }
            }
        });
        Ok(connection)
    }

    pub fn write(&self, bytes: &[u8]) -> Result<()> {
        if !self.try_write(bytes)? {
            bail!(crate::i18n::text("msg.020c10f40a42a01a"));
        }
        Ok(())
    }

    pub fn try_write(&self, bytes: &[u8]) -> Result<bool> {
        if self.stop.load(Ordering::Relaxed) {
            bail!(crate::i18n::text("msg.f2fde0e2e526d4a3"));
        }
        if bytes.len() > 1024 * 1024 {
            bail!(crate::i18n::text("msg.7f96a8ced59eb3f6"));
        }
        match self.input.try_send(Zeroizing::new(bytes.to_vec())) {
            Ok(()) => {
                if let Some(waker) = &self.input_waker {
                    waker();
                }
                Ok(true)
            }
            Err(mpsc::TrySendError::Full(_)) => Ok(false),
            Err(mpsc::TrySendError::Disconnected(_)) => {
                bail!(crate::i18n::text("msg.f2fde0e2e526d4a3"));
            }
        }
    }
    pub fn cancel_zmodem(&self) -> Result<()> {
        self.write(&crate::zmodem::CANCEL_SEQUENCE)
    }

    pub fn control(&self, command: Control) -> Result<()> {
        if self.stop.load(Ordering::Relaxed) {
            bail!(crate::i18n::text("msg.f2fde0e2e526d4a3"));
        }
        if matches!(command, Control::DropFloodUntilQuiescent) {
            self.drop_flood.store(true, Ordering::Release);
        }
        let sent = self
            .controls
            .try_send(command)
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.9b41e71315520ba6")));
        if sent.is_ok() {
            if let Some(waker) = &self.input_waker {
                waker();
            }
        }
        sent
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(waker) = &self.input_waker {
            waker();
        }
        if let Some(child) = &self.child {
            let mut child = child
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !matches!(child.try_wait(), Ok(Some(_))) {
                #[cfg(unix)]
                if let Some(pid) = child.process_id().and_then(|id| i32::try_from(id).ok()) {
                    if pid > 1 {
                        unsafe {
                            libc::kill(-pid, libc::SIGHUP);
                            libc::kill(-pid, libc::SIGKILL);
                        }
                    }
                }
                let _ = child.kill();
            }
        }
        #[cfg(windows)]
        let _ = self.process_tree.take();
        if let Ok(socket) = self.socket.lock() {
            if let Some(socket) = socket.as_ref() {
                let _ = socket.shutdown(Shutdown::Both);
            }
        }
    }
}

#[cfg(unix)]
fn is_unix_pty_eio(error: &std::io::Error) -> bool {
    error.raw_os_error() == Some(5)
}

#[cfg(not(unix))]
fn is_unix_pty_eio(_error: &std::io::Error) -> bool {
    false
}




