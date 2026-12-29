use crate::text_codec::TextEncoding;
use crate::{
    storage,
    telnet::Decoder,
    terminal::Terminal,
    terminal_io::{Connection, Control, Controls, Event, Input, Kind, Output, Socket},
};
use anyhow::{bail, Context, Result};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    io::{Read, Write},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
enum Protocol {
    #[default]
    Telnet,
    Serial,
    Tcp,
    NamedPipe,
}
impl Protocol {
    fn label(self) -> &'static str {
        match self {
            Self::Telnet => "Telnet",
            Self::Serial => crate::i18n::text("msg.21e742b46818257a"),
            Self::Tcp => "TCP",
            Self::NamedPipe => crate::i18n::text("msg.c1a48920fe4aa66c"),
        }
    }
}
#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
enum Parity {
    #[default]
    None,
    Odd,
    Even,
}
#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
enum Flow {
    #[default]
    None,
    Hardware,
    Software,
}
#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
enum Echo {
    #[default]
    Auto,
    On,
    Off,
}
#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
enum Ending {
    Raw,
    Cr,
    #[default]
    CrLf,
    Lf,
    CrNul,
}

pub const MIN_SERIAL_BAUD: u32 = 50;
pub const MAX_SERIAL_BAUD: u32 = 4_000_000;

pub fn is_valid_serial_baud(baud: u32) -> bool {
    (MIN_SERIAL_BAUD..=MAX_SERIAL_BAUD).contains(&baud)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SerialPreset {
    NetworkConsole9600,
    LinuxEmbedded115200,
}

impl SerialPreset {
    pub const ALL: [Self; 2] = [Self::NetworkConsole9600, Self::LinuxEmbedded115200];

    pub fn label(self) -> &'static str {
        match self {
            Self::NetworkConsole9600 => {
                crate::i18n::text("msg.e4beae0fddaccf4c")
            }
            Self::LinuxEmbedded115200 => crate::i18n::text("msg.e23a8405637ba616"),
        }
    }

    pub fn baud(self) -> u32 {
        match self {
            Self::NetworkConsole9600 => 9600,
            Self::LinuxEmbedded115200 => 115_200,
        }
    }

    pub fn data_bits(self) -> u8 {
        8
    }

    pub fn stop_bits(self) -> u8 {
        1
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Profile {
    pub(crate) name: String,
    pub(crate) group: String,
    #[serde(default)]
    pub environment: String,
    #[serde(default)]
    pub logging_mode: String,
    #[serde(default)]
    pub logging: crate::terminal_log::SessionLogConfig,
    protocol: Protocol,
    host: String,
    port: u16,
    device: String,
    baud: u32,
    data_bits: u8,
    stop_bits: u8,
    parity: Parity,
    flow: Flow,
    dtr: bool,
    rts: bool,
    echo: Echo,
    ending: Ending,
    terminal_type: String,
    keepalive: u64,
    encoding: TextEncoding,
    choose_device_on_start: bool,
    offer_reconnect: bool,
}
impl Default for Profile {
    fn default() -> Self {
        Self {
            name: crate::i18n::text("msg.421324de7cee9afa").into(),
            group: String::new(),
            environment: String::new(),
            logging_mode: String::new(),
            logging: crate::terminal_log::SessionLogConfig::default(),
            protocol: Protocol::Telnet,
            host: String::new(),
            port: 23,
            device: String::new(),
            baud: 115200,
            data_bits: 8,
            stop_bits: 1,
            parity: Parity::None,
            flow: Flow::None,
            dtr: true,
            rts: false,
            echo: Echo::Auto,
            ending: Ending::CrLf,
            terminal_type: "xterm-256color".into(),
            keepalive: 30,
            encoding: TextEncoding::Utf8,
            choose_device_on_start: false,
            offer_reconnect: true,
        }
    }
}
fn has_named_pipe_prefix_ci(device: &str) -> bool {
    device
        .as_bytes()
        .get(..9)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(br"\\.\pipe\"))
}

fn validated_named_pipe_name(device: &str) -> Option<&str> {
    let name = device.strip_prefix(r"\\.\pipe\")?;
    if name.trim().is_empty()
        || name.starts_with('\\')
        || name.ends_with('\\')
        || name.contains("\\\\")
        || name.contains('/')
        || name.contains(':')
        || name.chars().any(char::is_control)
    {
        return None;
    }
    if name
        .split('\\')
        .any(|segment| segment.is_empty() || segment == "." || segment == "..")
    {
        return None;
    }
    Some(name)
}

#[cfg(any(windows, test))]
fn is_valid_windows_com_device(device: &str) -> bool {
    let rest = if device
        .as_bytes()
        .get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(br"\\.\"))
    {
        &device.as_bytes()[4..]
    } else {
        device.as_bytes()
    };
    if rest.len() < 4 || !rest[..3].eq_ignore_ascii_case(b"COM") {
        return false;
    }
    let digits = &rest[3..];
    !digits.is_empty()
        && digits.iter().all(u8::is_ascii_digit)
        && std::str::from_utf8(digits)
            .ok()
            .and_then(|s| s.parse::<u32>().ok())
            .is_some_and(|n| n > 0)
}

#[cfg(any(windows, test))]
fn is_valid_windows_serial_device(device: &str) -> bool {
    is_valid_windows_com_device(device) || validated_named_pipe_name(device).is_some()
}

#[cfg(any(not(windows), test))]
fn is_valid_unix_serial_device(device: &str) -> bool {
    let Some(rest) = device.strip_prefix("/dev/") else {
        return false;
    };
    if rest.is_empty()
        || rest.starts_with('/')
        || rest.ends_with('/')
        || rest.contains("//")
        || rest.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return false;
    }
    !rest
        .split('/')
        .any(|segment| segment.is_empty() || segment == "." || segment == "..")
}

fn is_valid_serial_device(device: &str) -> bool {
    #[cfg(windows)]
    {
        is_valid_windows_serial_device(device)
    }
    #[cfg(not(windows))]
    {
        is_valid_unix_serial_device(device)
    }
}

impl Profile {
    pub(crate) fn apply_serial_preset(&mut self, preset: SerialPreset) {
        self.protocol = Protocol::Serial;
        self.baud = preset.baud();
        self.data_bits = preset.data_bits();
        self.stop_bits = preset.stop_bits();
        self.parity = Parity::None;
        self.flow = Flow::None;
    }

    pub(crate) fn matches_serial_preset(&self, preset: SerialPreset) -> bool {
        self.baud == preset.baud()
            && self.data_bits == preset.data_bits()
            && self.stop_bits == preset.stop_bits()
            && self.parity == Parity::None
            && self.flow == Flow::None
    }

    pub(crate) fn diagnostic_log_target(
        &self,
    ) -> (crate::connection_error_log::Protocol, String, String) {
        match self.protocol {
            Protocol::Telnet | Protocol::Tcp => (
                crate::connection_error_log::Protocol::Telnet,
                format!("{}:{}", self.host.trim(), self.port),
                format!("{} {}:{}", self.protocol.label(), self.host.trim(), self.port),
            ),
            Protocol::Serial => (
                crate::connection_error_log::Protocol::Serial,
                format!("{} @ {}", self.device.trim(), self.baud),
                format!("Serial {} ({} baud)", self.device.trim(), self.baud),
            ),
            Protocol::NamedPipe => (
                crate::connection_error_log::Protocol::Serial,
                self.device.trim().to_owned(),
                format!("Named pipe {}", self.device.trim()),
            ),
        }
    }

    pub(crate) fn reconnect_copy(
        &self,
        encoding: TextEncoding,
        lines: Option<(bool, bool)>,
    ) -> Option<Self> {
        if !self.offer_reconnect {
            return None;
        }
        Some(self.workspace_copy(encoding, lines))
    }

    pub(crate) fn workspace_copy(
        &self,
        encoding: TextEncoding,
        lines: Option<(bool, bool)>,
    ) -> Self {
        let mut profile = self.clone();
        profile.encoding = encoding;
        if let Some((dtr, rts)) = lines {
            profile.dtr = dtr;
            profile.rts = rts;
        }
        profile
    }

    pub(crate) fn preview(&self) -> String {
        let endpoint = match self.protocol {
            Protocol::Telnet | Protocol::Tcp => format!("{}:{}", self.host, self.port),
            Protocol::Serial if self.choose_device_on_start => {
                crate::i18n::text("msg.fe8ca55458b727a0").into()
            }
            _ => self.device.clone(),
        };
        format!("{} · {} · {endpoint}", self.name, self.protocol.label())
    }

    pub(crate) fn ended_label(&self) -> &'static str {
        match self.protocol {
            Protocol::Telnet => crate::i18n::text("msg.964ecc0d532a5a9d"),
            Protocol::Tcp => crate::i18n::text("msg.4be0aed61e9d4ac8"),
            Protocol::Serial if has_named_pipe_prefix_ci(&self.device) => {
                crate::i18n::text("msg.855037ae3e2adfb3")
            }
            Protocol::Serial => crate::i18n::text("msg.14544c5075247fec"),
            Protocol::NamedPipe => crate::i18n::text("msg.855037ae3e2adfb3"),
        }
    }
    pub(crate) fn transfer_address(&self) -> &str {
        match self.protocol {
            Protocol::Tcp | Protocol::Telnet => &self.host,
            Protocol::Serial | Protocol::NamedPipe => &self.device,
        }
    }

    pub(crate) fn parsed_logging_mode(&self) -> crate::terminal_log::LogMode {
        if self.logging.mode != crate::terminal_log::LogMode::FollowGlobal {
            return self.logging.mode;
        }
        match self.logging_mode.trim().to_ascii_lowercase().as_str() {
            "always" => crate::terminal_log::LogMode::Always,
            "never" => crate::terminal_log::LogMode::Never,
            _ => crate::terminal_log::LogMode::FollowGlobal,
        }
    }

    pub(crate) fn effective_logging_config(&self) -> crate::terminal_log::SessionLogConfig {
        let mut cfg = self.logging.clone();
        cfg.mode = self.parsed_logging_mode();
        cfg
    }

    pub(crate) fn sync_legacy_logging_mode(&mut self) {
        if self.logging.mode == crate::terminal_log::LogMode::FollowGlobal
            && !self.logging_mode.trim().is_empty()
        {
            self.logging.mode = self.parsed_logging_mode();
        }
        self.logging_mode = match self.logging.mode {
            crate::terminal_log::LogMode::FollowGlobal => String::new(),
            crate::terminal_log::LogMode::Always => "Always".into(),
            crate::terminal_log::LogMode::Never => "Never".into(),
        };
    }

    pub(crate) fn log_template_context(&self) -> crate::terminal_log::LogTemplateContext {
        let host = if self.host.trim().is_empty() {
            self.device.clone()
        } else {
            self.host.clone()
        };
        crate::terminal_log::LogTemplateContext {
            group: self.group.clone(),
            host,
            user: String::new(),
            port: self.port,
            session: self.name.clone(),
        }
    }

    pub(crate) fn allowed_by_policy(&self, policy: &crate::enterprise_policy::Policy) -> bool {
        match self.protocol {
            Protocol::Telnet | Protocol::Tcp => policy.allow_telnet,
            Protocol::Serial | Protocol::NamedPipe => policy.allow_serial,
        }
    }

    pub(crate) fn validate(&self) -> Result<()> {
        match self.protocol {
            Protocol::Telnet | Protocol::Tcp => {
                if self.host.trim().is_empty()
                    || self
                        .host
                        .chars()
                        .any(|c| c.is_whitespace() || c.is_control())
                    || self.port == 0
                {
                    bail!(crate::i18n::text("msg.6547564fe0729c9c"));
                }
                if self.protocol == Protocol::Telnet {
                    Decoder::new(self.terminal_type.clone())?;
                }
            }
            Protocol::Serial => {
                if self.device.is_empty() {
                    if !self.choose_device_on_start {
                        bail!(crate::i18n::text("msg.b7264da7709b7956"));
                    }
                } else if !is_valid_serial_device(&self.device) {
                    bail!(crate::i18n::text("msg.b7264da7709b7956"));
                }
                if !is_valid_serial_baud(self.baud)
                    || ![5, 6, 7, 8].contains(&self.data_bits)
                    || ![1, 2].contains(&self.stop_bits)
                {
                    bail!(crate::i18n::text("msg.97946426c0dcfe96"));
                }
            }
            Protocol::NamedPipe => {
                #[cfg(windows)]
                if validated_named_pipe_name(&self.device).is_none() {
                    bail!(crate::i18n::text("msg.6b3d5ad182d324cd"));
                }
                #[cfg(unix)]
                if validated_unix_socket_path(&self.device).is_none() {
                    bail!(crate::i18n::text("msg.9421f4beccb25cc0"));
                }
                #[cfg(not(any(windows, unix)))]
                {
                    bail!(crate::i18n::text("msg.cd6025ddd0296188"));
                }
            }
        }
        Ok(())
    }
    fn open(&self) -> Result<Terminal> {
        let policy = crate::enterprise_policy::current();
        if !self.allowed_by_policy(&policy) {
            bail!(crate::i18n::text("msg.596ebff47c93b467"));
        }
        self.validate()?;
        let mut profile = self.clone();
        profile.sync_legacy_logging_mode();
        if profile.protocol == Protocol::Serial {
            if profile.device.is_empty() {
                bail!(crate::i18n::text("msg.b7264da7709b7956"));
            }
            if has_named_pipe_prefix_ci(&profile.device) {
                profile.protocol = Protocol::NamedPipe;
                if !profile.allowed_by_policy(&policy) {
                    bail!(crate::i18n::text("msg.596ebff47c93b467"));
                }
                profile.validate()?;
            }
        }
        let kind = match profile.protocol {
            Protocol::Telnet => Kind::Telnet,
            Protocol::Tcp => Kind::Tcp,
            Protocol::Serial => Kind::Serial,
            Protocol::NamedPipe => Kind::NamedPipe,
        };
        let lines = if kind == Kind::Serial {
            Some((profile.dtr, profile.rts))
        } else {
            None
        };
        let hardware = profile.flow == Flow::Hardware;
        let encoding = profile.encoding;
        let tracked = profile.clone();
        let pipe_notify = (profile.protocol == Protocol::NamedPipe)
            .then(|| Arc::new(tokio::sync::Notify::new()));
        let input_waker: Option<Arc<dyn Fn() + Send + Sync>> = pipe_notify.as_ref().map(|notify| {
            let wake = Arc::clone(notify);
            Arc::new(move || wake.notify_one()) as Arc<dyn Fn() + Send + Sync>
        });
        let io = Connection::worker_with_zmodem_and_waker(
            kind,
            input_waker,
            move |input, controls, output, stop, socket, zmodem_reset, zmodem_raw| match profile
                .protocol
            {
                Protocol::Telnet | Protocol::Tcp => network(
                    profile,
                    input,
                    controls,
                    output,
                    stop,
                    socket,
                    zmodem_reset,
                    zmodem_raw,
                ),
                Protocol::Serial => serial(
                    profile,
                    input,
                    controls,
                    output,
                    stop,
                    zmodem_reset,
                    zmodem_raw,
                ),
                Protocol::NamedPipe => named_pipe_with_notify(
                    profile,
                    input,
                    controls,
                    output,
                    stop,
                    zmodem_reset,
                    zmodem_raw,
                    pipe_notify,
                ),
            },
        );
        let mut terminal = Terminal::from_io(self.name.clone(), io, lines);
        terminal.track_port_profile(tracked);
        terminal.rts_managed = kind == Kind::Serial && hardware;
        terminal.set_encoding(encoding)?;
        Ok(terminal)
    }
}

struct Newlines {
    ending: Ending,
    previous_cr: bool,
}
impl Newlines {
    fn new(ending: Ending) -> Self {
        Self {
            ending,
            previous_cr: false,
        }
    }
    fn convert(&mut self, bytes: &[u8]) -> Zeroizing<Vec<u8>> {
        if self.ending == Ending::Raw {
            return Zeroizing::new(bytes.to_vec());
        }
        let mut result = Zeroizing::new(Vec::with_capacity(bytes.len()));
        for &byte in bytes {
            if byte == 10 && self.previous_cr {
                self.previous_cr = false;
                continue;
            }
            self.previous_cr = byte == 13;
            if byte == 13 || byte == 10 {
                match self.ending {
                    Ending::Cr => result.push(13),
                    Ending::CrLf => result.extend([13, 10]),
                    Ending::Lf => result.push(10),
                    Ending::CrNul => result.extend([13, 0]),
                    Ending::Raw => unreachable!(),
                }
            } else {
                result.push(byte);
            }
        }
        result
    }
}

fn echo(bytes: &[u8], output: &Output) -> Result<()> {
    let mut display = Vec::new();
    let mut previous_cr = false;
    for &byte in bytes {
        if byte == 10 && previous_cr {
            previous_cr = false;
            continue;
        }
        previous_cr = byte == 13;
        match byte {
            8 | 127 => display.extend(b"\x08 \x08"),
            10 | 13 => display.extend(b"\r\n"),
            0 => {}
            9 => display.push(9),
            1..=31 => display.extend([b'^', byte + 64]),
            _ => display.push(byte),
        }
    }
    if !display.is_empty() {
        output.send(Event::Data(display))?;
    }
    Ok(())
}

struct Chunk {
    data: Zeroizing<Vec<u8>>,
    offset: usize,
}
struct Pending {
    chunks: VecDeque<Chunk>,
    bytes: usize,
    stalled_since: Option<Instant>,
}
const MAX_PENDING_BYTES: usize = 4 * 1024 * 1024;
const COALESCE_CHUNK_LIMIT: usize = 64 * 1024;
const SERIAL_REOPEN_DELAYS_MS: [u64; 6] = [0, 150, 250, 500, 1_000, 2_000];
const SERIAL_REOPEN_WINDOW: Duration = Duration::from_secs(300);
const PIPE_REOPEN_DELAYS_MS: [u64; 5] = [0, 100, 250, 500, 1_000];
#[cfg_attr(windows, allow(dead_code))]
const SERIAL_ZERO_WRITE_TIMEOUT: Duration = Duration::from_secs(10);

impl Pending {
    fn new() -> Self {
        Self {
            chunks: VecDeque::new(),
            bytes: 0,
            stalled_since: None,
        }
    }
    fn add(&mut self, data: Zeroizing<Vec<u8>>) -> Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        if data.len() > MAX_PENDING_BYTES.saturating_sub(self.bytes) {
            bail!(crate::i18n::text("msg.a70ba93b53b15f38"));
        }
        if self.chunks.is_empty() {
            self.stalled_since = None;
        }
        self.bytes += data.len();
        if let Some(last) = self.chunks.back_mut() {
            let unread = last.data.len() - last.offset;
            if unread + data.len() <= COALESCE_CHUNK_LIMIT {
                if last.offset > 0 {
                    last.data.drain(..last.offset);
                    last.offset = 0;
                }
                last.data.extend_from_slice(&data);
                return Ok(());
            }
        }
        self.chunks.push_back(Chunk { data, offset: 0 });
        Ok(())
    }
    #[cfg_attr(not(windows), allow(dead_code))]
    fn pop_next(&mut self) -> Option<Chunk> {
        let chunk = self.chunks.pop_front()?;
        self.bytes = self
            .bytes
            .saturating_sub(chunk.data.len().saturating_sub(chunk.offset));
        if self.chunks.is_empty() {
            self.stalled_since = None;
        }
        Some(chunk)
    }

    fn is_stalled(&self, now: Instant, limit: Duration) -> bool {
        !self.chunks.is_empty()
            && self
                .stalled_since
                .is_some_and(|since| now.saturating_duration_since(since) >= limit)
    }

    fn write(&mut self, writer: &mut impl Write) -> Result<bool> {
        let Some(chunk) = self.chunks.front_mut() else {
            self.stalled_since = None;
            return Ok(false);
        };
        match writer.write(&chunk.data[chunk.offset..]) {
            Ok(0) => bail!(crate::i18n::text("msg.abc61289f14b986d")),
            Ok(count) => {
                chunk.offset += count;
                self.bytes -= count;
                self.stalled_since = None;
                if chunk.offset == chunk.data.len() {
                    self.chunks.pop_front();
                }
                Ok(true)
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) =>
            {
                self.stalled_since.get_or_insert_with(Instant::now);
                Ok(false)
            }
            Err(error) => Err(error.into()),
        }
    }
}

fn sleep_cancellable(delay: Duration, stop: &AtomicBool) -> bool {
    let deadline = Instant::now() + delay;
    while Instant::now() < deadline {
        if stop.load(Ordering::Relaxed) {
            return false;
        }
        let rem = deadline.saturating_duration_since(Instant::now());
        thread::sleep(rem.min(Duration::from_millis(25)));
    }
    !stop.load(Ordering::Relaxed)
}

fn emit_zmodem_chunk(
    filter: &mut crate::terminal_io::ZmodemStreamFilter,
    zmodem_reset: &AtomicBool,
    chunk: &[u8],
    output: &Output,
) -> Result<()> {
    if zmodem_reset.swap(false, Ordering::AcqRel) {
        filter.finish();
    }
    let mut send_err = None;
    filter.emit_chunk(chunk, |event| {
        if send_err.is_none() {
            if let Err(error) = output.send(event) {
                send_err = Some(error);
            }
        }
    });
    if let Some(error) = send_err {
        return Err(error.into());
    }
    Ok(())
}

fn flush_zmodem_pending(filter: &mut crate::terminal_io::ZmodemStreamFilter, output: &Output) {
    let tail = filter.flush_pending();
    if !tail.is_empty() {
        let _ = output.send(Event::Data(tail.to_vec()));
    }
}

fn network(
    profile: Profile,
    input: Input,
    controls: Controls,
    output: Output,
    stop: Arc<AtomicBool>,
    socket: Socket,
    zmodem_reset: Arc<AtomicBool>,
    zmodem_raw: Arc<AtomicBool>,
) -> Result<()> {
    use quasar_base::connection_errors::FailureCategory;
    use quasar_base::resilient_session::{
        ReconnectDecision, ResilientSessionConfig, ResilientSessionEngine,
    };

    let mut engine = ResilientSessionEngine::new(
        u64::from(profile.port) ^ 0x51A7_9E37,
        ResilientSessionConfig {
            max_offline_attempts: 6,
            ..Default::default()
        },
    );
    let write_stall_limit = Duration::from_secs(profile.keepalive.saturating_mul(2).max(30));

    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let session_result: Result<bool> = (|| {
            let mut stream = crate::network_proxy::connect(
                &profile.host,
                profile.port,
                Duration::from_secs(10),
            )?;
            *socket
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(stream.try_clone()?);
            if stop.load(Ordering::Relaxed) {
                return Ok(true);
            }
            let keepalive_secs = if profile.keepalive > 0 {
                u16::try_from(profile.keepalive).unwrap_or(u16::MAX)
            } else {
                0
            };
            quasar_base::net_keepalive::configure_persistent_socket(&stream, keepalive_secs)?;
            stream.set_nonblocking(true)?;
            engine.record_authenticated(Instant::now());
            let mut decoder = if profile.protocol == Protocol::Telnet {
                Some(Decoder::new(profile.terminal_type.clone())?)
            } else {
                None
            };
            let mut zmodem_filter = crate::terminal_io::ZmodemStreamFilter::new();
            let mut pending = Pending::new();
            let mut newlines = Newlines::new(profile.ending);
            if let Some(decoder) = &mut decoder {
                pending.add(Zeroizing::new(decoder.initial()))?;
            }
            output.send(Event::Status(format!(
                "{} · {}:{}",
                profile.protocol.label(),
                profile.host,
                profile.port
            )))?;
            let mut buffer = [0; 16384];
            let mut activity = Instant::now();
            while !stop.load(Ordering::Relaxed) {
                let mut progressed = false;
                for command in controls.try_iter().take(32) {
                    match command {
                        Control::Resize(rows, cols) => {
                            if let Some(decoder) = &mut decoder {
                                pending.add(Zeroizing::new(decoder.resize(rows, cols)))?;
                            }
                        }
                        Control::Break => {
                            if decoder.is_some() {
                                pending.add(Zeroizing::new(Decoder::break_signal().to_vec()))?;
                            }
                        }
                        Control::Lines { .. } => {
                            output.send(Event::Error(
                                crate::i18n::text("msg.cd8e0338c97d511d").into(),
                            ))?;
                        }
                        Control::DropFloodUntilQuiescent => {}
                    }
                }
                while pending.bytes < 256 * 1024 {
                    match input.try_recv() {
                        Ok(bytes) => {
                            let raw = zmodem_raw.load(Ordering::Acquire);
                            let data = if raw {
                                newlines.previous_cr = false;
                                bytes
                            } else {
                                let local_echo = profile.echo == Echo::On
                                    || (profile.echo == Echo::Auto
                                        && decoder.as_ref().is_some_and(|d| !d.remote_echo()));
                                if local_echo {
                                    echo(&bytes, &output)?;
                                }
                                newlines.convert(&bytes)
                            };
                            pending.add(if decoder.is_some() {
                                Zeroizing::new(Decoder::escape(&data))
                            } else {
                                data
                            })?;
                            progressed = true;
                        }
                        Err(_) => break,
                    }
                }
                if pending.write(&mut stream)? {
                    progressed = true;
                } else if pending.is_stalled(Instant::now(), write_stall_limit) {
                    bail!("TCP write stalled (dead peer)");
                }
                for _ in 0..8 {
                    match stream.read(&mut buffer) {
                        Ok(0) => {
                            if let Some(decoder) = &mut decoder {
                                let tail = decoder.finish();
                                if !tail.is_empty() {
                                    emit_zmodem_chunk(
                                        &mut zmodem_filter,
                                        &zmodem_reset,
                                        &tail,
                                        &output,
                                    )?;
                                }
                            }
                            flush_zmodem_pending(&mut zmodem_filter, &output);
                            return Ok(true);
                        }
                        Ok(count) => {
                            activity = Instant::now();
                            progressed = true;
                            if let Some(decoder) = &mut decoder {
                                let decoded = decoder.receive(&buffer[..count])?;
                                if !decoded.display.is_empty() {
                                    emit_zmodem_chunk(
                                        &mut zmodem_filter,
                                        &zmodem_reset,
                                        &decoded.display,
                                        &output,
                                    )?;
                                }
                                pending.add(Zeroizing::new(decoded.response))?;
                            } else {
                                emit_zmodem_chunk(
                                    &mut zmodem_filter,
                                    &zmodem_reset,
                                    &buffer[..count],
                                    &output,
                                )?;
                            }
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                        Err(error) => return Err(error.into()),
                    }
                }
                if decoder.is_some()
                    && profile.keepalive > 0
                    && activity.elapsed() >= Duration::from_secs(profile.keepalive)
                    && pending.chunks.is_empty()
                {
                    pending.add(Zeroizing::new(Decoder::keepalive().to_vec()))?;
                    activity = Instant::now();
                }
                if !progressed {
                    thread::park_timeout(Duration::from_millis(15));
                }
            }
            flush_zmodem_pending(&mut zmodem_filter, &output);
            Ok(true)
        })();

        *socket
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;

        match session_result {
            Ok(_) => return Ok(()),
            Err(err) => {
                if !profile.offer_reconnect || stop.load(Ordering::Relaxed) {
                    return Err(err);
                }
                match engine.on_failure(
                    Instant::now(),
                    FailureCategory::TransientNetwork,
                    "network_drop",
                    "reconnect",
                ) {
                    ReconnectDecision::RetryAfter {
                        attempt,
                        max_attempts,
                        delay,
                        ..
                    } => {
                        let _ = output.send(Event::Status(format!(
                            "{} · {}:{} ({attempt}/{max_attempts})",
                            profile.protocol.label(),
                            profile.host,
                            profile.port
                        )));
                        if !sleep_cancellable(delay, &stop) {
                            return Ok(());
                        }
                    }
                    _ => return Err(err),
                }
            }
        }
    }
}

#[cfg_attr(windows, allow(dead_code))]
fn write_serial_chunk(
    writer: &mut (impl Write + ?Sized),
    chunk: &mut Chunk,
    zero_since: &mut Option<Instant>,
    stop: &AtomicBool,
    idle_limit: Duration,
) -> Result<bool> {
    match writer.write(&chunk.data[chunk.offset..]) {
        Ok(0) => {
            if stop.load(Ordering::Relaxed) {
                return Ok(false);
            }
            let since = *zero_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= idle_limit {
                bail!(crate::i18n::text("msg.634bf323189e2a71"));
            }
            thread::park_timeout(Duration::from_millis(5));
            Ok(false)
        }
        Ok(count) => {
            *zero_since = None;
            chunk.offset += count;
            Ok(chunk.offset == chunk.data.len())
        }
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::TimedOut
                    | std::io::ErrorKind::WouldBlock
                    | std::io::ErrorKind::Interrupted
            ) =>
        {
            Ok(false)
        }
        Err(error) => Err(error.into()),
    }
}

#[cfg(windows)]
trait OverlappedSerialSink {
    fn write_all_cancellable(
        &mut self,
        data: &[u8],
        timeout_ms: u32,
        stop: &AtomicBool,
    ) -> std::io::Result<()>;
    fn set_break(&self) -> Result<()>;
    fn clear_break(&self) -> Result<()>;
    fn set_dtr(&self, high: bool) -> Result<()>;
    fn set_rts(&self, high: bool) -> Result<()>;
    fn modem_lines(&self) -> std::io::Result<crate::comport_win::ModemLines>;
}

#[cfg(windows)]
impl OverlappedSerialSink for crate::comport_win::OverlappedWriter {
    fn write_all_cancellable(
        &mut self,
        data: &[u8],
        timeout_ms: u32,
        stop: &AtomicBool,
    ) -> std::io::Result<()> {
        crate::comport_win::OverlappedWriter::write_all_cancellable(self, data, timeout_ms, stop)
    }

    fn set_break(&self) -> Result<()> {
        crate::comport_win::OverlappedWriter::set_break(self)
    }

    fn clear_break(&self) -> Result<()> {
        crate::comport_win::OverlappedWriter::clear_break(self)
    }

    fn set_dtr(&self, high: bool) -> Result<()> {
        crate::comport_win::OverlappedWriter::set_dtr(self, high)
    }

    fn set_rts(&self, high: bool) -> Result<()> {
        crate::comport_win::OverlappedWriter::set_rts(self, high)
    }

    fn modem_lines(&self) -> std::io::Result<crate::comport_win::ModemLines> {
        crate::comport_win::OverlappedWriter::modem_lines(self)
    }
}

#[cfg(windows)]
fn flush_overlapped_pending<W: OverlappedSerialSink>(
    writer: &mut W,
    pending: &mut Pending,
    stop: &AtomicBool,
    is_closed: &impl Fn() -> bool,
) -> Result<()> {
    while let Some(chunk) = pending.pop_next() {
        if stop.load(Ordering::Relaxed) || is_closed() {
            return Ok(());
        }
        match writer.write_all_cancellable(&chunk.data[chunk.offset..], 10_000, stop) {
            Ok(()) => {}
            Err(_) if stop.load(Ordering::Relaxed) || is_closed() => return Ok(()),
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments, dead_code)]
fn run_overlapped_serial_loop<W: OverlappedSerialSink>(
    profile: &Profile,
    status: &str,
    writer: &mut W,
    input: &Input,
    controls: &Controls,
    output: &Output,
    stop: &AtomicBool,
    zmodem_raw: &AtomicBool,
    read_err_rx: &mpsc::Receiver<std::io::Error>,
    is_closed: impl Fn() -> bool,
) -> Result<()> {
    let mut tracked_lines = (profile.dtr, profile.rts);
    run_overlapped_serial_loop_tracking_lines(
        profile,
        status,
        writer,
        input,
        controls,
        output,
        stop,
        zmodem_raw,
        read_err_rx,
        &mut tracked_lines,
        is_closed,
    )
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn run_overlapped_serial_loop_tracking_lines<W: OverlappedSerialSink>(
    profile: &Profile,
    status: &str,
    writer: &mut W,
    input: &Input,
    controls: &Controls,
    output: &Output,
    stop: &AtomicBool,
    zmodem_raw: &AtomicBool,
    read_err_rx: &mpsc::Receiver<std::io::Error>,
    tracked_lines: &mut (bool, bool),
    is_closed: impl Fn() -> bool,
) -> Result<()> {
    let mut newlines = Newlines::new(profile.ending);
    let mut pending = Pending::new();
    let mut signal_read = Instant::now();
    let mut break_until: Option<Instant> = None;
    let mut input_open = true;
    let operation = (|| -> Result<()> {
        while !stop.load(Ordering::Relaxed) && !is_closed() {
            if let Ok(error) = read_err_rx.try_recv() {
                return Err(error.into());
            }
            for command in controls.try_iter().take(32) {
                match command {
                    Control::Resize(_, _) => {}
                    Control::DropFloodUntilQuiescent => {}
                    Control::Break => {
                        writer.set_break()?;
                        break_until = Some(Instant::now() + Duration::from_millis(250));
                    }
                    Control::Lines { dtr, rts } => {
                        tracked_lines.0 = dtr;
                        tracked_lines.1 = rts;
                        if let Err(error) = writer.set_dtr(dtr) {
                            output.send(Event::Error(format!("DTR: {error}")))?;
                        }
                        if profile.flow != Flow::Hardware {
                            if let Err(error) = writer.set_rts(rts) {
                                output.send(Event::Error(format!("RTS: {error}")))?;
                            }
                        }
                    }
                }
            }
            if break_until.is_some_and(|until| Instant::now() >= until) {
                writer.clear_break()?;
                break_until = None;
            }
            if break_until.is_none() && !pending.chunks.is_empty() {
                flush_overlapped_pending(writer, &mut pending, stop, &is_closed)?;
            }
            if !input_open && break_until.is_none() && pending.chunks.is_empty() {
                break;
            }
            let wait_slice = if let Some(until) = break_until {
                until
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(20))
                    .max(Duration::from_millis(1))
            } else {
                Duration::from_millis(50)
            };
            if input_open {
                match input.recv_timeout(wait_slice) {
                    Ok(bytes) => {
                        if zmodem_raw.load(Ordering::Acquire) {
                            newlines.previous_cr = false;
                            pending.add(bytes)?;
                        } else {
                            if profile.echo == Echo::On {
                                echo(&bytes, output)?;
                            }
                            let data = newlines.convert(&bytes);
                            pending.add(data)?;
                        }
                        while pending.bytes < 256 * 1024 {
                            match input.try_recv() {
                                Ok(more) => {
                                    if zmodem_raw.load(Ordering::Acquire) {
                                        newlines.previous_cr = false;
                                        pending.add(more)?;
                                    } else {
                                        if profile.echo == Echo::On {
                                            echo(&more, output)?;
                                        }
                                        let converted = newlines.convert(&more);
                                        pending.add(converted)?;
                                    }
                                }
                                Err(mpsc::TryRecvError::Empty) => break,
                                Err(mpsc::TryRecvError::Disconnected) => {
                                    input_open = false;
                                    break;
                                }
                            }
                        }
                        if break_until.is_none() {
                            flush_overlapped_pending(writer, &mut pending, stop, &is_closed)?;
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        input_open = false;
                        if break_until.is_none() && pending.chunks.is_empty() {
                            break;
                        }
                    }
                }
            } else {
                thread::sleep(wait_slice);
            }
            if signal_read.elapsed() >= Duration::from_millis(750) {
                match writer.modem_lines() {
                    Ok(lines) => {
                        let signals = format!(
                            " · CTS: {} · DSR: {}",
                            u8::from(lines.cts),
                            u8::from(lines.dsr)
                        );
                        output.send(Event::Status(format!("{status}{signals}")))?;
                    }
                    Err(error) if crate::comport_win::is_fatal_os_error(&error) => {
                        return Err(error.into());
                    }
                    Err(_) => {}
                }
                signal_read = Instant::now();
            }
        }
        Ok(())
    })();
    if break_until.is_some() {
        let _ = writer.clear_break();
    }
    operation
}

#[cfg(windows)]
fn is_serial_disconnect_anyhow(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(crate::comport_win::is_fatal_os_error)
    })
}

#[cfg(windows)]
fn serial(
    profile: Profile,
    input: Input,
    controls: Controls,
    output: Output,
    stop: Arc<AtomicBool>,
    zmodem_reset: Arc<AtomicBool>,
    zmodem_raw: Arc<AtomicBool>,
) -> Result<()> {
    let mut tracked_lines = (profile.dtr, profile.rts);
    let status = crate::tr_format!(
        "msg.ae48462e2ddc2038",
        profile.device,
        profile.baud,
        profile.data_bits,
        match profile.parity {
            Parity::None => "N",
            Parity::Odd => "O",
            Parity::Even => "E",
        },
        profile.stop_bits
    );
    let make_config = |lines: (bool, bool)| crate::comport_win::ComConfig {
        device: profile.device.clone(),
        baud: profile.baud,
        data_bits: profile.data_bits,
        stop_bits: profile.stop_bits,
        parity: match profile.parity {
            Parity::None => crate::comport_win::ComParity::None,
            Parity::Odd => crate::comport_win::ComParity::Odd,
            Parity::Even => crate::comport_win::ComParity::Even,
        },
        flow: match profile.flow {
            Flow::None => crate::comport_win::ComFlowControl::None,
            Flow::Hardware => crate::comport_win::ComFlowControl::Hardware,
            Flow::Software => crate::comport_win::ComFlowControl::Software,
        },
        dtr: lines.0,
        rts: lines.1,
    };

    let mut port = crate::comport_win::OverlappedComPort::open(&make_config(tracked_lines))
        .with_context(|| crate::tr_format!("msg.73c0309a52342e1d", profile.device))?;

    loop {
        let (mut reader, mut writer, closer) = port.split()?;
        output.send(Event::Status(status.clone()))?;

        let (read_err_tx, read_err_rx) = mpsc::channel::<std::io::Error>();
        let reader_output = output.clone();
        let reader_stop = Arc::clone(&stop);
        let reader_closer = closer.clone();
        let reader_zmodem_reset = Arc::clone(&zmodem_reset);
        let reader_status = status.clone();
        let reader_handle = thread::Builder::new()
            .name("serial-overlapped-read".into())
            .spawn(move || {
                let mut buffer = [0u8; 16_384];
                let mut zmodem_filter = crate::terminal_io::ZmodemStreamFilter::new();
                loop {
                    match reader.read_chunk(&mut buffer, crate::comport_win::INFINITE_TIMEOUT) {
                        Ok(crate::comport_win::ReadOutcome::Bytes(count)) => {
                            if emit_zmodem_chunk(
                                &mut zmodem_filter,
                                &reader_zmodem_reset,
                                &buffer[..count],
                                &reader_output,
                            )
                            .is_err()
                            {
                                break;
                            }
                        }
                        Ok(crate::comport_win::ReadOutcome::IdleTimeout) => {
                            if reader_stop.load(Ordering::Relaxed) {
                                break;
                            }
                        }
                        Ok(crate::comport_win::ReadOutcome::Closed) => {
                            if !reader_stop.load(Ordering::Relaxed) && !reader_closer.is_closed() {
                                let _ = read_err_tx.send(std::io::Error::new(
                                    std::io::ErrorKind::UnexpectedEof,
                                    "serial port closed unexpectedly",
                                ));
                            }
                            break;
                        }
                        Err(error) => {
                            if let Ok(Some(summary)) = reader.clear_comm_error() {
                                let _ = reader_output
                                    .send(Event::Status(format!("{reader_status} · {summary}")));
                            }
                            if !reader_stop.load(Ordering::Relaxed) {
                                let _ = read_err_tx.send(error);
                            }
                            break;
                        }
                    }
                }
                flush_zmodem_pending(&mut zmodem_filter, &reader_output);
            })?;

        let closer_check = closer.clone();
        let operation = run_overlapped_serial_loop_tracking_lines(
            &profile,
            &status,
            &mut writer,
            &input,
            &controls,
            &output,
            &stop,
            &zmodem_raw,
            &read_err_rx,
            &mut tracked_lines,
            move || closer_check.is_closed(),
        );
        closer.close();
        drop(writer);
        let _ = reader_handle.join();

        match operation {
            Ok(()) => return Ok(()),
            Err(err) => {
                if !profile.offer_reconnect
                    || stop.load(Ordering::Relaxed)
                    || !is_serial_disconnect_anyhow(&err)
                {
                    return Err(err);
                }
                let reopen_started = Instant::now();
                let mut attempt = 0usize;
                loop {
                    if stop.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    if reopen_started.elapsed() >= SERIAL_REOPEN_WINDOW {
                        return Err(err);
                    }
                    let delay_ms = SERIAL_REOPEN_DELAYS_MS
                        [attempt.min(SERIAL_REOPEN_DELAYS_MS.len() - 1)];
                    attempt = attempt.saturating_add(1);
                    let _ = output.send(Event::Status(format!(
                        "{status} (reopening #{attempt}...)"
                    )));
                    if delay_ms > 0 && !sleep_cancellable(Duration::from_millis(delay_ms), &stop) {
                        return Ok(());
                    }
                    match crate::comport_win::OverlappedComPort::open(&make_config(tracked_lines)) {
                        Ok(reopened) => {
                            port = reopened;
                            break;
                        }
                        Err(_) => continue,
                    }
                }
            }
        }
    }
}

#[cfg(not(windows))]
fn serial(
    profile: Profile,
    input: Input,
    controls: Controls,
    output: Output,
    stop: Arc<AtomicBool>,
    zmodem_reset: Arc<AtomicBool>,
    zmodem_raw: Arc<AtomicBool>,
) -> Result<()> {
    let bits = match profile.data_bits {
        5 => serialport::DataBits::Five,
        6 => serialport::DataBits::Six,
        7 => serialport::DataBits::Seven,
        _ => serialport::DataBits::Eight,
    };
    let parity = match profile.parity {
        Parity::None => serialport::Parity::None,
        Parity::Odd => serialport::Parity::Odd,
        Parity::Even => serialport::Parity::Even,
    };
    let flow = match profile.flow {
        Flow::None => serialport::FlowControl::None,
        Flow::Hardware => serialport::FlowControl::Hardware,
        Flow::Software => serialport::FlowControl::Software,
    };
    let open_unix_port = || {
        serialport::new(&profile.device, profile.baud)
            .data_bits(bits)
            .parity(parity)
            .flow_control(flow)
            .stop_bits(if profile.stop_bits == 2 {
                serialport::StopBits::Two
            } else {
                serialport::StopBits::One
            })
            .timeout(Duration::from_millis(20))
            .open()
            .with_context(|| crate::tr_format!("msg.73c0309a52342e1d", profile.device))
    };
    let mut tracked_lines = (profile.dtr, profile.rts);
    let status = crate::tr_format!(
        "msg.ae48462e2ddc2038",
        profile.device,
        profile.baud,
        profile.data_bits,
        match profile.parity {
            Parity::None => "N",
            Parity::Odd => "O",
            Parity::Even => "E",
        },
        profile.stop_bits
    );
    let mut port = open_unix_port()?;
    let mut newlines = Newlines::new(profile.ending);
    let mut zmodem_filter = crate::terminal_io::ZmodemStreamFilter::new();

    loop {
        if let Err(error) = port.write_data_terminal_ready(tracked_lines.0) {
            output.send(Event::Error(format!("DTR: {error}")))?;
        }
        if profile.flow != Flow::Hardware {
            if let Err(error) = port.write_request_to_send(tracked_lines.1) {
                output.send(Event::Error(format!("RTS: {error}")))?;
            }
        }
        output.send(Event::Status(status.clone()))?;
        let mut pending: Option<Chunk> = None;
        let mut zero_write_since: Option<Instant> = None;
        let mut buffer = [0; 16384];
        let mut signal_read = Instant::now();
        let mut break_until = None;
        let operation = (|| -> Result<()> {
            while !stop.load(Ordering::Relaxed) {
                for command in controls.try_iter().take(32) {
                    match command {
                        Control::Resize(_, _) => {}
                        Control::DropFloodUntilQuiescent => {}
                        Control::Break => {
                            port.set_break()?;
                            break_until = Some(Instant::now() + Duration::from_millis(250));
                        }
                        Control::Lines { dtr, rts } => {
                            tracked_lines = (dtr, rts);
                            if let Err(error) = port.write_data_terminal_ready(dtr) {
                                output.send(Event::Error(format!("DTR: {error}")))?;
                            }
                            if profile.flow != Flow::Hardware {
                                if let Err(error) = port.write_request_to_send(rts) {
                                    output.send(Event::Error(format!("RTS: {error}")))?;
                                }
                            }
                        }
                    }
                }
                if break_until.is_some_and(|until| Instant::now() >= until) {
                    port.clear_break()?;
                    break_until = None;
                }
                if pending.is_none() {
                    if let Ok(bytes) = input.try_recv() {
                        let data = if zmodem_raw.load(Ordering::Acquire) {
                            newlines.previous_cr = false;
                            bytes
                        } else {
                            if profile.echo == Echo::On {
                                echo(&bytes, &output)?;
                            }
                            newlines.convert(&bytes)
                        };
                        if !data.is_empty() {
                            pending = Some(Chunk { data, offset: 0 });
                        }
                    }
                }
                if break_until.is_none() {
                    if let Some(chunk) = &mut pending {
                        if write_serial_chunk(
                            &mut *port,
                            chunk,
                            &mut zero_write_since,
                            &stop,
                            SERIAL_ZERO_WRITE_TIMEOUT,
                        )? {
                            pending = None;
                        }
                    }
                }
                if let Some(count) = read_serial_once(&mut *port, &mut buffer)? {
                    emit_zmodem_chunk(
                        &mut zmodem_filter,
                        &zmodem_reset,
                        &buffer[..count],
                        &output,
                    )?;
                }
                if signal_read.elapsed() >= Duration::from_millis(750) {
                    let mut signals = String::new();
                    match port.read_clear_to_send() {
                        Ok(value) => signals.push_str(if value { " · CTS: 1" } else { " · CTS: 0" }),
                        Err(error) if is_fatal_serial_signal_error(&error) => {
                            return Err(error.into())
                        }
                        Err(_) => {}
                    }
                    match port.read_data_set_ready() {
                        Ok(value) => signals.push_str(if value { " · DSR: 1" } else { " · DSR: 0" }),
                        Err(error) if is_fatal_serial_signal_error(&error) => {
                            return Err(error.into())
                        }
                        Err(_) => {}
                    }
                    output.send(Event::Status(format!("{status}{signals}")))?;
                    signal_read = Instant::now();
                }
            }
            Ok(())
        })();
        flush_zmodem_pending(&mut zmodem_filter, &output);
        if break_until.is_some() {
            let _ = port.clear_break();
        }
        drop(port);
        match operation {
            Ok(()) => return Ok(()),
            Err(err) => {
                if !profile.offer_reconnect || stop.load(Ordering::Relaxed) {
                    return Err(err);
                }
                let reopen_started = Instant::now();
                let mut attempt = 0usize;
                loop {
                    if stop.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    if reopen_started.elapsed() >= SERIAL_REOPEN_WINDOW {
                        return Err(err);
                    }
                    let delay_ms = SERIAL_REOPEN_DELAYS_MS
                        [attempt.min(SERIAL_REOPEN_DELAYS_MS.len() - 1)];
                    attempt = attempt.saturating_add(1);
                    let _ = output.send(Event::Status(format!(
                        "{status} (reopening #{attempt}...)"
                    )));
                    if delay_ms > 0 && !sleep_cancellable(Duration::from_millis(delay_ms), &stop) {
                        return Ok(());
                    }
                    match open_unix_port() {
                        Ok(reopened) => {
                            port = reopened;
                            break;
                        }
                        Err(_) => continue,
                    }
                }
            }
        }
    }
}

#[cfg_attr(windows, allow(dead_code))]
fn read_serial_once(
    reader: &mut (impl Read + ?Sized),
    buffer: &mut [u8],
) -> Result<Option<usize>> {
    match reader.read(buffer) {
        Ok(0) => Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "serial device disconnected",
        )
        .into()),
        Ok(count) => Ok(Some(count)),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::TimedOut
                    | std::io::ErrorKind::WouldBlock
                    | std::io::ErrorKind::Interrupted
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}

#[cfg_attr(windows, allow(dead_code))]
fn is_fatal_serial_signal_error(error: &serialport::Error) -> bool {
    match error.kind() {
        serialport::ErrorKind::NoDevice => true,
        serialport::ErrorKind::Io(kind) => matches!(
            kind,
            std::io::ErrorKind::NotFound
                | std::io::ErrorKind::BrokenPipe
                | std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::ConnectionAborted
                | std::io::ErrorKind::UnexpectedEof
        ),
        serialport::ErrorKind::Unknown => {
            let desc = error.description.to_ascii_lowercase();
            desc.contains("device not connected")
                || desc.contains("no such device")
                || desc.contains("access is denied")
                || desc.contains("i/o error")
                || desc.contains("error 5")
                || desc.contains("error 22")
                || desc.contains("error 31")
                || desc.contains("error 995")
                || desc.contains("error 1167")
        }
        _ => false,
    }
}

#[allow(dead_code)]
fn validated_unix_socket_path(device: &str) -> Option<String> {
    let trimmed = device.trim();
    if trimmed.is_empty()
        || !trimmed.starts_with('/')
        || trimmed.len() > 107
        || trimmed.chars().any(|c| c.is_control() || c == '\0')
    {
        return None;
    }
    let path = std::path::Path::new(trimmed);
    if path
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return None;
    }
    Some(trimmed.to_owned())
}

#[cfg(unix)]
fn named_pipe_with_notify(
    profile: Profile,
    input: Input,
    controls: Controls,
    output: Output,
    stop: Arc<AtomicBool>,
    zmodem_reset: Arc<AtomicBool>,
    zmodem_raw: Arc<AtomicBool>,
    notify: Option<Arc<tokio::sync::Notify>>,
) -> Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let socket_path = validated_unix_socket_path(&profile.device)
        .ok_or_else(|| anyhow::anyhow!(crate::i18n::text("msg.9421f4beccb25cc0")))?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let input_notify = notify.unwrap_or_else(|| Arc::new(tokio::sync::Notify::new()));
    runtime.block_on(async move {
        let mut newlines = Newlines::new(profile.ending);
        let mut zmodem_filter = crate::terminal_io::ZmodemStreamFilter::new();
        let mut ever_connected = false;
        let mut reopen_attempt = 0usize;
        loop {
            if stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            let started = Instant::now();
            let stream = loop {
                if stop.load(Ordering::Relaxed) {
                    return Ok(());
                }
                match tokio::net::UnixStream::connect(&socket_path).await {
                    Ok(stream) => break stream,
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::WouldBlock
                                | std::io::ErrorKind::Interrupted
                                | std::io::ErrorKind::NotFound
                                | std::io::ErrorKind::ConnectionRefused
                        ) && started.elapsed() < Duration::from_secs(15) =>
                    {
                        tokio::time::sleep(Duration::from_millis(50)).await
                    }
                    Err(error) => return Err(error.into()),
                }
            };
            ever_connected = true;
            let connected_at = Instant::now();
            output.send(Event::StatusNamedPipe(profile.device.clone()))?;
            let (mut reader, mut writer) = tokio::io::split(stream);
            let mut interval = tokio::time::interval(Duration::from_millis(20));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut buffer = [0; 16384];
            let mut pending = Pending::new();
            let mut disconnected = false;
            while !stop.load(Ordering::Relaxed) {
                let (bytes, offset) = pending
                    .chunks
                    .front()
                    .map(|p| (p.data.as_slice(), p.offset))
                    .unwrap_or((&[], 0));
                let has_pending = !pending.chunks.is_empty();
                tokio::select! {
                    result = reader.read(&mut buffer) => match result {
                        Ok(0) => {
                            disconnected = true;
                            break;
                        }
                        Ok(count) => emit_zmodem_chunk(
                            &mut zmodem_filter,
                            &zmodem_reset,
                            &buffer[..count],
                            &output,
                        )?,
                        Err(error) if matches!(
                            error.kind(),
                            std::io::ErrorKind::BrokenPipe
                                | std::io::ErrorKind::ConnectionReset
                                | std::io::ErrorKind::UnexpectedEof
                        ) => {
                            disconnected = true;
                            break;
                        }
                        Err(error) => return Err(error.into()),
                    },
                    result = writer.write(&bytes[offset..]), if has_pending => {
                        let count = result?;
                        if count == 0 {
                            bail!(crate::i18n::text("msg.aa153bb8f1ee2798"));
                        }
                        if let Some(chunk) = pending.chunks.front_mut() {
                            chunk.offset += count;
                            pending.bytes = pending.bytes.saturating_sub(count);
                            if chunk.offset == chunk.data.len() {
                                pending.chunks.pop_front();
                            }
                        }
                    }
                    _ = input_notify.notified() => {
                        while pending.bytes < 256 * 1024 {
                            match input.try_recv() {
                                Ok(bytes) => {
                                    let data = if zmodem_raw.load(Ordering::Acquire) {
                                        newlines.previous_cr = false;
                                        bytes
                                    } else {
                                        if profile.echo == Echo::On {
                                            echo(&bytes, &output)?;
                                        }
                                        newlines.convert(&bytes)
                                    };
                                    pending.add(data)?;
                                }
                                Err(_) => break,
                            }
                        }
                    }
                    _ = interval.tick() => {
                        for command in controls.try_iter().take(32) {
                            if !matches!(command, Control::Resize(_, _) | Control::DropFloodUntilQuiescent) {
                                output.send(Event::Error(crate::i18n::text("msg.469b6e241a2181ba").into()))?;
                            }
                        }
                        while pending.bytes < 256 * 1024 {
                            match input.try_recv() {
                                Ok(bytes) => {
                                    let data = if zmodem_raw.load(Ordering::Acquire) {
                                        newlines.previous_cr = false;
                                        bytes
                                    } else {
                                        if profile.echo == Echo::On {
                                            echo(&bytes, &output)?;
                                        }
                                        newlines.convert(&bytes)
                                    };
                                    pending.add(data)?;
                                }
                                Err(_) => break,
                            }
                        }
                    }
                }
            }
            flush_zmodem_pending(&mut zmodem_filter, &output);
            if connected_at.elapsed() >= Duration::from_secs(5) {
                reopen_attempt = 0;
            }
            if !disconnected
                || !ever_connected
                || !profile.offer_reconnect
                || stop.load(Ordering::Relaxed)
                || reopen_attempt >= PIPE_REOPEN_DELAYS_MS.len()
            {
                return Ok(());
            }
            let delay_ms = PIPE_REOPEN_DELAYS_MS[reopen_attempt];
            reopen_attempt += 1;
            if delay_ms > 0 {
                let deadline = Instant::now() + Duration::from_millis(delay_ms);
                while Instant::now() < deadline {
                    if stop.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
            }
        }
    })
}

#[cfg(unix)]
#[allow(dead_code)]
fn named_pipe(
    profile: Profile,
    input: Input,
    controls: Controls,
    output: Output,
    stop: Arc<AtomicBool>,
    zmodem_reset: Arc<AtomicBool>,
    zmodem_raw: Arc<AtomicBool>,
) -> Result<()> {
    named_pipe_with_notify(profile, input, controls, output, stop, zmodem_reset, zmodem_raw, None)
}

#[cfg(not(any(windows, unix)))]
fn named_pipe_with_notify(
    _: Profile,
    _: Input,
    _: Controls,
    _: Output,
    _: Arc<AtomicBool>,
    _: Arc<AtomicBool>,
    _: Arc<AtomicBool>,
    _: Option<Arc<tokio::sync::Notify>>,
) -> Result<()> {
    bail!(crate::i18n::text("msg.677d71d56bf49301"));
}

#[cfg(windows)]
fn named_pipe_with_notify(
    profile: Profile,
    input: Input,
    controls: Controls,
    output: Output,
    stop: Arc<AtomicBool>,
    zmodem_reset: Arc<AtomicBool>,
    zmodem_raw: Arc<AtomicBool>,
    notify: Option<Arc<tokio::sync::Notify>>,
) -> Result<()> {
    use std::os::windows::io::AsRawHandle;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let pipe_name = validated_named_pipe_name(&profile.device)
        .ok_or_else(|| anyhow::anyhow!(crate::i18n::text("msg.6b3d5ad182d324cd")))?;
    let verbatim_path = format!(r"\\?\pipe\{pipe_name}");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let input_notify = notify.unwrap_or_else(|| Arc::new(tokio::sync::Notify::new()));
    runtime.block_on(async move {
        let mut newlines = Newlines::new(profile.ending);
        let mut zmodem_filter = crate::terminal_io::ZmodemStreamFilter::new();
        let mut ever_connected = false;
        let mut reopen_attempt = 0usize;
        loop {
            if stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            let started = Instant::now();
            let pipe = loop {
                if stop.load(Ordering::Relaxed) {
                    return Ok(());
                }
                match tokio::net::windows::named_pipe::ClientOptions::new().open(&verbatim_path) {
                    Ok(pipe) => {
                        // SAFETY: `pipe` is an open Win32 handle owned for the duration of this call.
                        let file_type = unsafe {
                            windows_sys::Win32::Storage::FileSystem::GetFileType(
                                pipe.as_raw_handle(),
                            )
                        };
                        if file_type != windows_sys::Win32::Storage::FileSystem::FILE_TYPE_PIPE {
                            bail!(crate::i18n::text("msg.6b3d5ad182d324cd"));
                        }
                        break pipe;
                    }
                    Err(error)
                        if (error.raw_os_error() == Some(231)
                            || (ever_connected && error.raw_os_error() == Some(2)))
                            && started.elapsed() < Duration::from_secs(15) =>
                    {
                        tokio::time::sleep(Duration::from_millis(50)).await
                    }
                    Err(error) => return Err(error.into()),
                }
            };
            ever_connected = true;
            let connected_at = Instant::now();
            output.send(Event::StatusNamedPipe(profile.device.clone()))?;
            let (mut reader, mut writer) = tokio::io::split(pipe);
            let mut interval = tokio::time::interval(Duration::from_millis(20));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut buffer = [0; 16384];
            let mut pending = Pending::new();
            let mut disconnected = false;
            while !stop.load(Ordering::Relaxed) {
                let (bytes, offset) = pending
                    .chunks
                    .front()
                    .map(|p| (p.data.as_slice(), p.offset))
                    .unwrap_or((&[], 0));
                let has_pending = !pending.chunks.is_empty();
                tokio::select! {
                    result = reader.read(&mut buffer) => match result {
                        Ok(0) => {
                            disconnected = true;
                            break;
                        }
                        Ok(count) => emit_zmodem_chunk(
                            &mut zmodem_filter,
                            &zmodem_reset,
                            &buffer[..count],
                            &output,
                        )?,
                        Err(error) if matches!(error.raw_os_error(), Some(109 | 233))
                            || matches!(
                                error.kind(),
                                std::io::ErrorKind::BrokenPipe
                                    | std::io::ErrorKind::ConnectionReset
                                    | std::io::ErrorKind::UnexpectedEof
                            ) =>
                        {
                            disconnected = true;
                            break;
                        }
                        Err(error) => return Err(error.into()),
                    },
                    result = writer.write(&bytes[offset..]), if has_pending => {
                        let count = result?;
                        if count == 0 {
                            bail!(crate::i18n::text("msg.aa153bb8f1ee2798"));
                        }
                        if let Some(chunk) = pending.chunks.front_mut() {
                            chunk.offset += count;
                            pending.bytes = pending.bytes.saturating_sub(count);
                            if chunk.offset == chunk.data.len() {
                                pending.chunks.pop_front();
                            }
                        }
                    }
                    _ = input_notify.notified() => {
                        while pending.bytes < 256 * 1024 {
                            match input.try_recv() {
                                Ok(bytes) => {
                                    let data = if zmodem_raw.load(Ordering::Acquire) {
                                        newlines.previous_cr = false;
                                        bytes
                                    } else {
                                        if profile.echo == Echo::On {
                                            echo(&bytes, &output)?;
                                        }
                                        newlines.convert(&bytes)
                                    };
                                    pending.add(data)?;
                                }
                                Err(_) => break,
                            }
                        }
                    }
                    _ = interval.tick() => {
                        for command in controls.try_iter().take(32) {
                            if !matches!(command, Control::Resize(_, _) | Control::DropFloodUntilQuiescent) {
                                output.send(Event::Error(crate::i18n::text("msg.469b6e241a2181ba").into()))?;
                            }
                        }
                        while pending.bytes < 256 * 1024 {
                            match input.try_recv() {
                                Ok(bytes) => {
                                    let data = if zmodem_raw.load(Ordering::Acquire) {
                                        newlines.previous_cr = false;
                                        bytes
                                    } else {
                                        if profile.echo == Echo::On {
                                            echo(&bytes, &output)?;
                                        }
                                        newlines.convert(&bytes)
                                    };
                                    pending.add(data)?;
                                }
                                Err(_) => break,
                            }
                        }
                    }
                }
            }
            flush_zmodem_pending(&mut zmodem_filter, &output);
            if connected_at.elapsed() >= Duration::from_secs(5) {
                reopen_attempt = 0;
            }
            if !disconnected
                || !ever_connected
                || !profile.offer_reconnect
                || stop.load(Ordering::Relaxed)
                || reopen_attempt >= PIPE_REOPEN_DELAYS_MS.len()
            {
                return Ok(());
            }
            let delay_ms = PIPE_REOPEN_DELAYS_MS[reopen_attempt];
            reopen_attempt += 1;
            if delay_ms > 0 {
                let deadline = Instant::now() + Duration::from_millis(delay_ms);
                while Instant::now() < deadline {
                    if stop.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
            }
        }
    })
}

#[cfg(windows)]
#[allow(dead_code)]
fn named_pipe(
    profile: Profile,
    input: Input,
    controls: Controls,
    output: Output,
    stop: Arc<AtomicBool>,
    zmodem_reset: Arc<AtomicBool>,
    zmodem_raw: Arc<AtomicBool>,
) -> Result<()> {
    named_pipe_with_notify(profile, input, controls, output, stop, zmodem_reset, zmodem_raw, None)
}

pub struct Manager {
    connect_saved_requested: bool,
    pub visible: bool,
    pub(crate) profiles: Vec<Profile>,
    draft: Profile,
    selected: usize,
    ports: Vec<(String, String)>,
    enumerating: bool,
    port_rx: Option<mpsc::Receiver<Result<Vec<(String, String)>>>>,
    error: String,
    port_choice: Option<PortChoice>,
    env_registry: crate::env_labels::Registry,
}

struct PortChoice {
    profile: Profile,
    device: String,
    error: String,
    focus_device: bool,
    replace: Option<u64>,
    restore: Option<usize>,
}

pub(crate) struct Opened {
    pub terminal: Terminal,
    pub replace: Option<u64>,
    pub restore: Option<usize>,
}

impl Manager {
    fn profile_reachability_endpoint(profile: &Profile) -> Option<(String, u16)> {
        let host = profile.host.trim();
        if host.is_empty() {
            return None;
        }
        match profile.protocol {
            Protocol::Telnet => Some((
                host.to_owned(),
                if profile.port == 0 { 23 } else { profile.port },
            )),
            Protocol::Tcp => (profile.port != 0).then(|| (host.to_owned(), profile.port)),
            Protocol::Serial | Protocol::NamedPipe => None,
        }
    }

    pub(crate) fn saved_endpoint(&self, index: usize) -> Option<(String, u16)> {
        self.profiles
            .get(index)
            .and_then(Self::profile_reachability_endpoint)
    }

    pub(crate) fn reachability_endpoints(&self) -> Vec<(String, u16)> {
        self.profiles
            .iter()
            .filter_map(Self::profile_reachability_endpoint)
            .collect()
    }

    pub(crate) fn set_draft_group(&mut self, group: &str) {
        self.draft.group = group.to_owned();
    }

    pub(crate) fn set_env_registry(&mut self, registry: &crate::env_labels::Registry) {
        if &self.env_registry != registry {
            self.env_registry = registry.clone();
        }
    }

    pub(crate) fn append_transferred_profiles(&mut self, imported: Vec<Profile>) {
        if imported.is_empty() {
            return;
        }
        let was_new_draft = self.selected >= self.profiles.len();
        self.profiles.extend(imported);
        if was_new_draft {
            self.selected = self.profiles.len();
        }
    }

    pub(crate) fn reload_external_profiles(&mut self) {
        if self.visible {
            return;
        }
        if let Ok(profiles) = storage::load::<Vec<Profile>>("terminal-profiles.json") {
            let was_new_draft = self.selected >= self.profiles.len();
            self.profiles = profiles;
            self.selected = if was_new_draft {
                self.profiles.len()
            } else {
                self.selected.min(self.profiles.len())
            };
        }
    }

    pub(crate) fn connect_saved(&mut self) {
        self.connect_saved_requested = true;
    }
    pub(crate) fn reconnect(&mut self, profile: Profile, target: u64) -> Result<Option<Opened>> {
        let policy = crate::enterprise_policy::current();
        if !profile.allowed_by_policy(&policy) {
            bail!(crate::i18n::text("msg.596ebff47c93b467"));
        }
        if self.port_choice.is_some() {
            bail!(crate::i18n::text("msg.30469b21a9c168e3"));
        }
        profile.validate()?;
        if profile.protocol == Protocol::Serial && profile.choose_device_on_start {
            self.port_choice = Some(PortChoice {
                profile,
                device: String::new(),
                error: String::new(),
                focus_device: true,
                replace: Some(target),
                restore: None,
            });
            self.error.clear();
            self.enumerate();
            Ok(None)
        } else {
            Ok(Some(Opened {
                terminal: profile.open()?,
                replace: Some(target),
                restore: None,
            }))
        }
    }

    #[allow(dead_code)]
    pub(crate) fn reconnect_choose_device(&mut self, profile: Profile, target: u64) -> Result<()> {
        if self.port_choice.is_some() {
            bail!(crate::i18n::text("msg.30469b21a9c168e3"));
        }
        let device = profile.device.clone();
        self.port_choice = Some(PortChoice {
            profile,
            device,
            error: String::new(),
            focus_device: true,
            replace: Some(target),
            restore: None,
        });
        self.error.clear();
        self.enumerate();
        Ok(())
    }

    pub(crate) fn pending_reconnect(&self) -> Option<u64> {
        self.port_choice.as_ref().and_then(|choice| choice.replace)
    }
    pub(crate) fn cancel_reconnect(&mut self) {
        if self.pending_reconnect().is_some() {
            self.port_choice = None;
        }
    }
    pub(crate) fn choosing_device(&self) -> bool {
        self.port_choice.is_some()
    }
    pub(crate) fn pending_restore(&self) -> Option<usize> {
        self.port_choice.as_ref().and_then(|choice| choice.restore)
    }
    pub(crate) fn cancel_restore(&mut self) {
        if self.pending_restore().is_some() {
            self.port_choice = None;
        }
    }

    pub(crate) fn restore(&mut self, profile: Profile, index: usize) -> Result<Option<Opened>> {
        let policy = crate::enterprise_policy::current();
        if !profile.allowed_by_policy(&policy) {
            bail!(crate::i18n::text("msg.596ebff47c93b467"));
        }
        if self.port_choice.is_some() {
            bail!(crate::i18n::text("msg.30469b21a9c168e3"));
        }
        profile.validate()?;
        if profile.protocol == Protocol::Serial && profile.choose_device_on_start {
            self.port_choice = Some(PortChoice {
                profile,
                device: String::new(),
                error: String::new(),
                focus_device: true,
                replace: None,
                restore: Some(index),
            });
            self.error.clear();
            self.enumerate();
            Ok(None)
        } else {
            Ok(Some(Opened {
                terminal: profile.open()?,
                replace: None,
                restore: Some(index),
            }))
        }
    }

    pub fn new() -> Self {
        let (profiles, error) = match storage::load::<Vec<Profile>>("terminal-profiles.json") {
            Ok(profiles) => (profiles, String::new()),
            Err(error) => (Vec::new(), format!("{error:#}")),
        };
        Self {
            connect_saved_requested: false,
            visible: false,
            profiles,
            draft: Profile::default(),
            selected: 0,
            ports: Vec::new(),
            enumerating: false,
            port_rx: None,
            error,
            port_choice: None,
            env_registry: crate::env_labels::Registry::load(),
        }
    }
    fn enumerate(&mut self) {
        if self.enumerating {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        self.port_rx = Some(receiver);
        self.enumerating = true;
        thread::spawn(move || {
            let result = serialport::available_ports()
                .map(|ports| {
                    ports
                        .into_iter()
                        .map(|p| {
                            let description = match p.port_type {
                                serialport::SerialPortType::UsbPort(info) => format!(
                                    "USB {:04x}:{:04x} {}",
                                    info.vid,
                                    info.pid,
                                    info.product.unwrap_or_default()
                                ),
                                serialport::SerialPortType::BluetoothPort => "Bluetooth".into(),
                                serialport::SerialPortType::PciPort => "PCI".into(),
                                _ => String::new(),
                            };
                            (p.port_name, description)
                        })
                        .collect()
                })
                .map_err(anyhow::Error::from);
            let _ = sender.send(result);
        });
    }
    pub fn poll(&mut self) {
        let result = self.port_rx.as_ref().map(|r| r.try_recv());
        match result {
            Some(Ok(Ok(ports))) => {
                self.ports = ports;
                self.enumerating = false;
                self.port_rx = None;
            }
            Some(Ok(Err(error))) => {
                self.error = format!("{error:#}");
                self.enumerating = false;
                self.port_rx = None;
            }
            Some(Err(mpsc::TryRecvError::Disconnected)) => {
                self.error = crate::i18n::text("msg.6b55b46fb9cb3b4d").into();
                self.enumerating = false;
                self.port_rx = None;
            }
            _ => {}
        }
    }
    pub fn show(&mut self, ctx: &egui::Context) -> Option<Opened> {
        if self.pending_reconnect().is_some() || self.pending_restore().is_some() {
            return self.choose_port(ctx, ctx.viewport_id());
        }
        if !self.visible {
            self.port_choice = None;
            return None;
        }
        let policy = crate::enterprise_policy::current();
        if policy.hide_disabled_ui && !policy.allow_telnet && !policy.allow_serial {
            self.visible = false;
            self.port_choice = None;
            return None;
        }
        self.draft.sync_legacy_logging_mode();
        let mut open = true;
        let mut terminal = None;
        let window = crate::ui_dialogs::Window::new("msg.6f0720f9f58bc9f2").owner_modal(true);
        let owner = window.viewport_id();
        window
            .open(&mut open)
            .enabled(self.port_choice.is_none())
            .default_width(660.0_f32)
            .show(ctx, |ui| {
                egui::ComboBox::from_id_salt("port-profiles")
                    .selected_text(
                        self.profiles
                            .get(self.selected)
                            .map(|p| p.name.as_str())
                            .unwrap_or(crate::i18n::text("msg.95d68aebc932df2b")),
                    )
                    .show_ui(ui, |ui| {
                        for (index, profile) in self.profiles.iter().enumerate() {
                            if ui
                                .selectable_label(index == self.selected, &profile.name)
                                .clicked()
                            {
                                self.selected = index;
                                self.draft = profile.clone();
                                self.draft.sync_legacy_logging_mode();
                            }
                        }
                    });
                let previous = self.draft.protocol;
                ui.horizontal_wrapped(|ui| {
                    for protocol in [
                        Protocol::Telnet,
                        Protocol::Serial,
                        Protocol::Tcp,
                        Protocol::NamedPipe,
                    ] {
                        let proto_allowed = match protocol {
                            Protocol::Telnet | Protocol::Tcp => policy.allow_telnet,
                            Protocol::Serial | Protocol::NamedPipe => policy.allow_serial,
                        };
                        if !proto_allowed && policy.hide_disabled_ui {
                            continue;
                        }
                        if proto_allowed {
                            ui.selectable_value(
                                &mut self.draft.protocol,
                                protocol,
                                protocol.label(),
                            );
                        } else {
                            ui.add_enabled(
                                false,
                                egui::Button::selectable(
                                    self.draft.protocol == protocol,
                                    protocol.label(),
                                ),
                            );
                        }
                    }
                });
                if previous != self.draft.protocol {
                    self.draft.ending = if self.draft.protocol == Protocol::Telnet {
                        Ending::CrLf
                    } else {
                        Ending::Raw
                    };
                }
                crate::saved_connections::metadata(ui, &mut self.draft.group, &mut self.draft.name);
                crate::env_labels::selector_field(
                    ui,
                    "ports-draft-environment",
                    &mut self.draft.environment,
                    &self.env_registry,
                );
                match self.draft.protocol {
                    Protocol::Telnet | Protocol::Tcp => {
                        ui.horizontal(|ui| {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.5a03382f1926059f"),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.add(
                                        egui::DragValue::new(&mut self.draft.port)
                                            .range(1..=65535),
                                    );
                                    crate::ui_widgets::field_label(
                                        ui,
                                        crate::i18n::text("msg.90947197f86bfdea"),
                                    );
                                    crate::ui_widgets::pasteable_singleline_with_id(
                                        ui,
                                        ui.next_auto_id(),
                                        egui::TextEdit::singleline(&mut self.draft.host)
                                            .desired_width(f32::INFINITY),
                                    );
                                },
                            );
                        });
                        if self.draft.protocol == Protocol::Telnet {
                            ui.horizontal(|ui| {
                                crate::ui_widgets::field_label(
                                    ui,
                                    crate::i18n::text("msg.7267af44ac0f697e"),
                                );
                                crate::ui_widgets::pasteable_singleline(
                                    ui,
                                    egui::TextEdit::singleline(&mut self.draft.terminal_type),
                                );
                            });
                            ui.horizontal(|ui| {
                                crate::ui_widgets::field_label(
                                    ui,
                                    crate::i18n::text("msg.89fa455d3b309abd"),
                                );
                                ui.add(
                                    egui::DragValue::new(&mut self.draft.keepalive)
                                        .range(0..=86400),
                                );
                            });
                        }
                        ui.small(crate::i18n::text("msg.7a205318dcf33487"));
                    }
                    Protocol::Serial => {
                        ui.checkbox(
                            &mut self.draft.choose_device_on_start,
                            crate::i18n::text("msg.7a90b9273a7330b9"),
                        );
                        ui.horizontal(|ui| {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.dba20ab538018a6b"),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if self.enumerating {
                                        ui.spinner();
                                    }
                                    if ui
                                        .add_enabled(
                                            !self.enumerating,
                                            egui::Button::new(crate::i18n::text(
                                                "msg.4c053131e624e7cb",
                                            )),
                                        )
                                        .clicked()
                                    {
                                        self.enumerate();
                                    }
                                    crate::ui_widgets::pasteable_singleline_with_id(
                                        ui,
                                        ui.next_auto_id(),
                                        egui::TextEdit::singleline(&mut self.draft.device)
                                            .desired_width(f32::INFINITY),
                                    );
                                },
                            );
                        });
                        for (name, description) in &self.ports {
                            if ui
                                .selectable_label(
                                    self.draft.device == *name,
                                    format!("{name} {description}"),
                                )
                                .clicked()
                            {
                                self.draft.device = name.clone();
                            }
                        }
                        ui.horizontal_wrapped(|ui| {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.d9c756b17e54b1cb"),
                            );
                            for preset in SerialPreset::ALL {
                                if ui
                                    .selectable_label(
                                        self.draft.matches_serial_preset(preset),
                                        preset.label(),
                                    )
                                    .clicked()
                                {
                                    self.draft.apply_serial_preset(preset);
                                }
                            }
                        });
                        ui.horizontal(|ui| {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.9b1977b940f8b343"),
                            );
                            ui.add(
                                egui::DragValue::new(&mut self.draft.baud)
                                    .range(MIN_SERIAL_BAUD..=MAX_SERIAL_BAUD),
                            );
                            egui::ComboBox::from_id_salt("baud-preset")
                                .selected_text(crate::i18n::text("msg.7f65bb4965639057"))
                                .show_ui(ui, |ui| {
                                    for baud in [
                                        1200, 2400, 4800, 9600, 19200, 38400, 57600, 115200,
                                        230400, 460800, 921600,
                                    ] {
                                        ui.selectable_value(
                                            &mut self.draft.baud,
                                            baud,
                                            baud.to_string(),
                                        );
                                    }
                                });
                        });
                        ui.horizontal(|ui| {
                            ui.label(crate::i18n::text("msg.7ee87565c6d4ffa6"));
                            for bits in [5, 6, 7, 8] {
                                ui.selectable_value(
                                    &mut self.draft.data_bits,
                                    bits,
                                    bits.to_string(),
                                );
                            }
                            ui.label(crate::i18n::text("msg.db18e21a502cc070"));
                            ui.selectable_value(&mut self.draft.stop_bits, 1, "1");
                            ui.selectable_value(&mut self.draft.stop_bits, 2, "2");
                        });
                        ui.horizontal(|ui| {
                            ui.label(crate::i18n::text("msg.ecb72a7f4f70b15d"));
                            for (value, label) in [
                                (Parity::None, crate::i18n::text("msg.43e5ab70f691a6a6")),
                                (Parity::Odd, crate::i18n::text("msg.2ed306626f66e23d")),
                                (Parity::Even, crate::i18n::text("msg.d3ff80a537de2b74")),
                            ] {
                                ui.selectable_value(&mut self.draft.parity, value, label);
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label(crate::i18n::text("msg.3fc571c35b863bb0"));
                            for (value, label) in [
                                (Flow::None, crate::i18n::text("msg.43e5ab70f691a6a6")),
                                (Flow::Hardware, "RTS/CTS"),
                                (Flow::Software, "XON/XOFF"),
                            ] {
                                ui.selectable_value(&mut self.draft.flow, value, label);
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.checkbox(
                                &mut self.draft.dtr,
                                crate::i18n::text("msg.2b073d480d8c2652"),
                            );
                            ui.add_enabled(
                                self.draft.flow != Flow::Hardware,
                                egui::Checkbox::new(
                                    &mut self.draft.rts,
                                    crate::i18n::text("msg.4adac9c20d5becfb"),
                                ),
                            );
                        });
                    }
                    Protocol::NamedPipe => {
                        ui.horizontal(|ui| {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.26335f3b9f9a63a4"),
                            );
                            crate::ui_widgets::pasteable_singleline(
                                ui,
                                egui::TextEdit::singleline(&mut self.draft.device),
                            );
                        });
                    }
                }
                ui.separator();
                egui::ComboBox::from_id_salt("port-encoding")
                    .selected_text(self.draft.encoding.label())
                    .show_ui(ui, |ui| {
                        for encoding in TextEncoding::ALL {
                            ui.selectable_value(
                                &mut self.draft.encoding,
                                encoding,
                                encoding.label(),
                            );
                        }
                    });
                {
                    let logging = &mut self.draft.logging;
                    let log_mode_label = match logging.mode {
                        crate::terminal_log::LogMode::FollowGlobal => {
                            crate::i18n::text(crate::terminal_log::phrases::MODE_FOLLOW_GLOBAL)
                        }
                        crate::terminal_log::LogMode::Always => {
                            crate::i18n::text(crate::terminal_log::phrases::MODE_ALWAYS)
                        }
                        crate::terminal_log::LogMode::Never => {
                            crate::i18n::text(crate::terminal_log::phrases::MODE_NEVER)
                        }
                    };
                    crate::ui_widgets::connection_field(
                        ui,
                        crate::i18n::text("msg.97c459a6bb7c9174"),
                        false,
                        |ui| {
                            egui::ComboBox::from_id_salt("port-logging-mode")
                                .selected_text(log_mode_label)
                                .width(ui.available_width().max(140.0_f32))
                                .show_ui(ui, |ui| {
                                    for (mode, key) in [
                                        (
                                            crate::terminal_log::LogMode::FollowGlobal,
                                            crate::terminal_log::phrases::MODE_FOLLOW_GLOBAL,
                                        ),
                                        (
                                            crate::terminal_log::LogMode::Always,
                                            crate::terminal_log::phrases::MODE_ALWAYS,
                                        ),
                                        (
                                            crate::terminal_log::LogMode::Never,
                                            crate::terminal_log::phrases::MODE_NEVER,
                                        ),
                                    ] {
                                        ui.selectable_value(
                                            &mut logging.mode,
                                            mode,
                                            crate::i18n::text(key),
                                        );
                                    }
                                });
                        },
                    );
                    if logging.mode == crate::terminal_log::LogMode::Always {
                        crate::ui_widgets::connection_field(
                            ui,
                            crate::i18n::text("msg.ddecf86b2073d4af"),
                            false,
                            |ui| {
                                let fmt_text = match logging.format {
                                    crate::terminal_log::LogFormat::Plain => {
                                        crate::i18n::text(crate::terminal_log::phrases::FORMAT_PLAIN)
                                    }
                                    crate::terminal_log::LogFormat::Raw => {
                                        crate::i18n::text(crate::terminal_log::phrases::FORMAT_RAW)
                                    }
                                };
                                egui::ComboBox::from_id_salt("port-logging-format")
                                    .selected_text(fmt_text)
                                    .width(ui.available_width().max(140.0_f32))
                                    .show_ui(ui, |ui| {
                                        for (fmt, key) in [
                                            (
                                                crate::terminal_log::LogFormat::Plain,
                                                crate::terminal_log::phrases::FORMAT_PLAIN,
                                            ),
                                            (
                                                crate::terminal_log::LogFormat::Raw,
                                                crate::terminal_log::phrases::FORMAT_RAW,
                                            ),
                                        ] {
                                            ui.selectable_value(
                                                &mut logging.format,
                                                fmt,
                                                crate::i18n::text(key),
                                            );
                                        }
                                    });
                            },
                        );
                        crate::ui_widgets::connection_field(
                            ui,
                            crate::i18n::text("msg.8e40fd8371800b61"),
                            false,
                            |ui| {
                                let ts_text = match logging.timestamps {
                                    crate::terminal_log::TimestampMode::Off => crate::i18n::text(
                                        crate::terminal_log::phrases::TIMESTAMPS_OFF,
                                    ),
                                    crate::terminal_log::TimestampMode::Local => crate::i18n::text(
                                        crate::terminal_log::phrases::TIMESTAMPS_LOCAL,
                                    ),
                                    crate::terminal_log::TimestampMode::Utc => crate::i18n::text(
                                        crate::terminal_log::phrases::TIMESTAMPS_UTC,
                                    ),
                                };
                                egui::ComboBox::from_id_salt("port-logging-timestamps")
                                    .selected_text(ts_text)
                                    .width(ui.available_width().max(140.0_f32))
                                    .show_ui(ui, |ui| {
                                        for (ts, key) in [
                                            (
                                                crate::terminal_log::TimestampMode::Off,
                                                crate::terminal_log::phrases::TIMESTAMPS_OFF,
                                            ),
                                            (
                                                crate::terminal_log::TimestampMode::Local,
                                                crate::terminal_log::phrases::TIMESTAMPS_LOCAL,
                                            ),
                                            (
                                                crate::terminal_log::TimestampMode::Utc,
                                                crate::terminal_log::phrases::TIMESTAMPS_UTC,
                                            ),
                                        ] {
                                            ui.selectable_value(
                                                &mut logging.timestamps,
                                                ts,
                                                crate::i18n::text(key),
                                            );
                                        }
                                    });
                            },
                        );
                        crate::ui_widgets::connection_field(
                            ui,
                            crate::i18n::text("msg.27c27bb87afa83ba"),
                            false,
                            |ui| {
                                let pol_text = match logging.existing_policy {
                                    crate::terminal_log::ExistingLogPolicy::NewNumbered => {
                                        crate::i18n::text(
                                            crate::terminal_log::phrases::POLICY_NEW_NUMBERED,
                                        )
                                    }
                                    crate::terminal_log::ExistingLogPolicy::SafeAppend => {
                                        crate::i18n::text(
                                            crate::terminal_log::phrases::POLICY_SAFE_APPEND,
                                        )
                                    }
                                };
                                egui::ComboBox::from_id_salt("port-logging-policy")
                                    .selected_text(pol_text)
                                    .width(ui.available_width().max(140.0_f32))
                                    .show_ui(ui, |ui| {
                                        for (pol, key) in [
                                            (
                                                crate::terminal_log::ExistingLogPolicy::NewNumbered,
                                                crate::terminal_log::phrases::POLICY_NEW_NUMBERED,
                                            ),
                                            (
                                                crate::terminal_log::ExistingLogPolicy::SafeAppend,
                                                crate::terminal_log::phrases::POLICY_SAFE_APPEND,
                                            ),
                                        ] {
                                            ui.selectable_value(
                                                &mut logging.existing_policy,
                                                pol,
                                                crate::i18n::text(key),
                                            );
                                        }
                                    });
                            },
                        );
                        crate::ui_widgets::connection_field(
                            ui,
                            crate::i18n::text("msg.2f95b86f3d8411af"),
                            false,
                            |ui| {
                                ui.add(
                                    egui::DragValue::new(&mut logging.rotate_mb).range(0..=10_000),
                                );
                            },
                        );
                        crate::ui_widgets::connection_field(
                            ui,
                            crate::i18n::text("msg.9c6418517a413342"),
                            false,
                            |ui| {
                                crate::ui_widgets::pasteable_singleline(
                                    ui,
                                    egui::TextEdit::singleline(&mut logging.template),
                                );
                            },
                        );
                    }
                    if logging.mode != crate::terminal_log::LogMode::Never {
                        ui.checkbox(
                            &mut logging.lock_input_on_log_failure,
                            crate::i18n::text("msg.7c379934b56d07d7"),
                        );
                    }
                }
                self.draft.logging_mode = match self.draft.logging.mode {
                    crate::terminal_log::LogMode::FollowGlobal => String::new(),
                    crate::terminal_log::LogMode::Always => "Always".into(),
                    crate::terminal_log::LogMode::Never => "Never".into(),
                };
                ui.horizontal_wrapped(|ui| {
                    ui.label(crate::i18n::text("msg.e2b655e6578325ac"));
                    for (value, label) in [
                        (Echo::Auto, crate::i18n::text("msg.8dca2f78313073c6")),
                        (Echo::On, crate::i18n::text("msg.4d1d43042e73c2dc")),
                        (Echo::Off, crate::i18n::text("msg.20494f41aba31c1b")),
                    ] {
                        ui.selectable_value(&mut self.draft.echo, value, label);
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(crate::i18n::text("msg.50d54b71b85e88f4"));
                    for (value, label) in [
                        (Ending::Raw, crate::i18n::text("msg.52a108972211bd49")),
                        (Ending::Cr, "CR"),
                        (Ending::CrLf, "CR LF"),
                        (Ending::Lf, "LF"),
                        (Ending::CrNul, "CR NUL"),
                    ] {
                        ui.selectable_value(&mut self.draft.ending, value, label);
                    }
                });
                ui.checkbox(
                    &mut self.draft.offer_reconnect,
                    crate::i18n::text("msg.361f8adc8769ad22"),
                );
                let draft_policy_allowed = self.draft.allowed_by_policy(&policy);
                if !draft_policy_allowed {
                    ui.colored_label(
                        egui::Color32::from_rgb(240, 110, 110),
                        crate::i18n::text("msg.7f4038cdff214ba3"),
                    );
                }
                let connect_saved = std::mem::take(&mut self.connect_saved_requested);
                crate::ui_widgets::right_actions(ui, |ui| {
                    if crate::ui_widgets::profile_save_button(
                        ui,
                        self.profiles.iter().any(|p| p.name == self.draft.name && p.group == self.draft.group),
                        crate::i18n::text("msg.1e62f28f434d7625"),
                        self.draft.validate().is_ok(),
                    ) {
                        if let Err(error) = self.save_named_profile() {
                            self.error = format!("{error:#}");
                        }
                    }

                    if ui
                        .add_enabled(
                            self.draft.validate().is_ok() && draft_policy_allowed,
                            egui::Button::new(crate::i18n::text("msg.a033249d2635ea74")),
                        )
                        .clicked()
                        || connect_saved
                    {
                        if !draft_policy_allowed {
                            self.error = crate::i18n::text("msg.596ebff47c93b467").into();
                        } else if let Err(error) = self.save_named_profile() {
                            self.error = format!("{error:#}");
                        } else if self.draft.protocol == Protocol::Serial
                            && self.draft.choose_device_on_start
                        {
                            match self.draft.validate() {
                                Ok(()) => {
                                    self.port_choice = Some(PortChoice {
                                        profile: self.draft.clone(),
                                        device: String::new(),
                                        error: String::new(),
                                        focus_device: true,
                                        replace: None,
                                        restore: None,
                                    });
                                    self.enumerate();
                                    self.error.clear();
                                }
                                Err(error) => self.error = format!("{error:#}"),
                            }
                        } else {
                            match self.draft.open() {
                                Ok(tab) => {
                                    terminal = Some(Opened {
                                        terminal: tab,
                                        replace: None,
                                        restore: None,
                                    });
                                    self.error.clear();
                                }
                                Err(error) => self.error = format!("{error:#}"),
                            }
                        }
                    }
                });
                crate::ui_widgets::error_notification(
                    ui,
                    &crate::connection_errors::describe("Serial / Telnet / TCP", &self.error),
                );
            });
        if open {
            terminal = terminal.or_else(|| self.choose_port(ctx, owner));
        } else {
            self.port_choice = None;
        }
        if terminal.is_some() {
            open = false;
        }
        self.visible = open;
        terminal
    }

    fn choose_port(&mut self, ctx: &egui::Context, owner: egui::ViewportId) -> Option<Opened> {
        let mut choice = self.port_choice.take()?;
        let mut open = true;
        let mut cancel = false;
        let mut submit = false;
        let mut choice_focused = false;
        let mut terminal = None;
        crate::ui_dialogs::Window::new("msg.e6a39b5577a14201")
            .id(egui::Id::unique("serial-start-device"))
            .open(&mut open)
            .owner(owner)
            .owner_modal(true)
            .collapsible(false)
            .resizable(true)
            .default_width(520.0_f32)
            .show(ctx, |ui| {
                ui.label(egui::RichText::new(&choice.profile.name).strong());
                ui.small(crate::tr_format!(
                    "msg.16bced2f60579d48",
                    choice.profile.baud,
                    choice.profile.data_bits,
                    choice.profile.stop_bits
                ));
                ui.label(if cfg!(windows) {
                    crate::i18n::text("msg.27a576933bfa1293")
                } else {
                    crate::i18n::text("msg.26da4f2285cf1e1d")
                });
                let device = crate::ui_widgets::pasteable_singleline(
                    ui,
                    egui::TextEdit::singleline(&mut choice.device).hint_text(if cfg!(windows) {
                        crate::i18n::text("msg.7ac4682b48654596")
                    } else {
                        "/dev/ttyUSB0"
                    }),
                );
                choice_focused |= device.has_focus() || device.lost_focus();
                if choice.focus_device {
                    device.request_focus();
                    choice.focus_device = false;
                }
                let enter =
                    device.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                if !choice.profile.device.is_empty() {
                    let previous = ui.button(crate::tr_format!(
                        "msg.e85f35b69efff722",
                        choice.profile.device
                    ));
                    choice_focused |= previous.has_focus();
                    if previous.clicked() {
                        choice.device.clone_from(&choice.profile.device);
                    }
                }
                ui.horizontal(|ui| {
                    let refresh = ui.add_enabled(
                        !self.enumerating,
                        egui::Button::new(crate::i18n::text("msg.5dc0046917be9c88")),
                    );
                    choice_focused |= refresh.has_focus();
                    if refresh.clicked() {
                        self.enumerate();
                    }
                    if self.enumerating {
                        ui.label(crate::i18n::text("msg.0e6462b1268b0b4b"));
                    }
                });
                egui::ScrollArea::vertical()
                    .id_salt("serial-start-ports")
                    .max_height(220.0_f32)
                    .show(ui, |ui| {
                        for (name, description) in &self.ports {
                            let device = ui.selectable_label(
                                choice.device == *name,
                                format!("{name} {description}"),
                            );
                            choice_focused |= device.has_focus();
                            if device.clicked() {
                                choice.device.clone_from(name);
                            }
                        }
                        if self.ports.is_empty() && !self.enumerating {
                            ui.small(crate::i18n::text("msg.d275be1e79afb8d8"));
                        }
                    });
                crate::ui_widgets::error_notification(
                    ui,
                    &crate::connection_errors::describe("Serial / Telnet / TCP", &self.error),
                );
                crate::ui_widgets::error_notification(ui, &choice.error);
                let ready = !choice.device.trim().is_empty();
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    let dismiss = ui.button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"));
                    let connect = crate::ui_widgets::primary_enabled(
                        ui,
                        crate::i18n::text("msg.a033249d2635ea74"),
                        ready,
                    );
                    choice_focused |= connect.has_focus() || dismiss.has_focus();
                    if connect.clicked() || (ready && enter) {
                        submit = true;
                    }
                    if dismiss.clicked() {
                        cancel = true;
                    }
                });
                if !cancel && ready && crate::ui_widgets::modal_enter_pressed(ui) {
                    submit = true;
                }
            });
        cancel |= choice_focused
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if open && !cancel && submit {
            let mut profile = choice.profile.clone();
            profile.device = choice.device.trim().to_owned();
            match profile.open() {
                Ok(tab) => {
                    terminal = Some(Opened {
                        terminal: tab,
                        replace: choice.replace,
                        restore: choice.restore,
                    })
                }
                Err(error) => choice.error = format!("{error:#}"),
            }
        }
        if open && !cancel && terminal.is_none() {
            self.port_choice = Some(choice);
        }
        terminal
    }
}



crate::saved_profile_manager!(
    Manager,
    Profile,
    crate::saved_connections::Kind::Ports,
    "terminal-profiles.json",
    |p: &Profile| match p.protocol {
        Protocol::Telnet | Protocol::Tcp =>
            format!("{} · {}:{}", p.protocol.label(), p.host, p.port),
        Protocol::Serial => crate::tr_format!("msg.552febdac584b77c", p.device, p.baud),
        Protocol::NamedPipe => crate::tr_format!("msg.fa805b829fa7d328", p.device),
    },
    |m: &mut Manager, mut p: Profile, index: usize| {
        p.sync_legacy_logging_mode();
        m.selected = index;
        m.draft = p;
    }
);
