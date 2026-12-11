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

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Profile {
    pub(crate) name: String,
    pub(crate) group: String,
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

fn is_valid_windows_serial_device(device: &str) -> bool {
    is_valid_windows_com_device(device) || validated_named_pipe_name(device).is_some()
}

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
                if self.baud == 0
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
        self.validate()?;
        let mut profile = self.clone();
        if profile.protocol == Protocol::Serial {
            if profile.device.is_empty() {
                bail!(crate::i18n::text("msg.b7264da7709b7956"));
            }
            if has_named_pipe_prefix_ci(&profile.device) {
                profile.protocol = Protocol::NamedPipe;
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
        let io = Connection::worker(
            kind,
            move |input, controls, output, stop, socket| match profile.protocol {
                Protocol::Telnet | Protocol::Tcp => {
                    network(profile, input, controls, output, stop, socket)
                }
                Protocol::Serial => serial(profile, input, controls, output, stop),
                Protocol::NamedPipe => named_pipe(profile, input, controls, output, stop),
            },
        );
        let mut terminal = Terminal::from_io(self.name.clone(), io, lines);
        terminal.track_port_profile(self.clone());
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
}
const MAX_PENDING_BYTES: usize = 4 * 1024 * 1024;
const COALESCE_CHUNK_LIMIT: usize = 64 * 1024;
const SERIAL_ZERO_WRITE_TIMEOUT: Duration = Duration::from_secs(10);

impl Pending {
    fn new() -> Self {
        Self {
            chunks: VecDeque::new(),
            bytes: 0,
        }
    }
    fn add(&mut self, data: Zeroizing<Vec<u8>>) -> Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        if data.len() > MAX_PENDING_BYTES.saturating_sub(self.bytes) {
            bail!(crate::i18n::text("msg.a70ba93b53b15f38"));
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
    fn write(&mut self, writer: &mut impl Write) -> Result<bool> {
        let Some(chunk) = self.chunks.front_mut() else {
            return Ok(false);
        };
        match writer.write(&chunk.data[chunk.offset..]) {
            Ok(0) => bail!(crate::i18n::text("msg.abc61289f14b986d")),
            Ok(count) => {
                chunk.offset += count;
                self.bytes -= count;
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
                Ok(false)
            }
            Err(error) => Err(error.into()),
        }
    }
}

fn network(
    profile: Profile,
    input: Input,
    controls: Controls,
    output: Output,
    stop: Arc<AtomicBool>,
    socket: Socket,
) -> Result<()> {
    if stop.load(Ordering::Relaxed) {
        return Ok(());
    }
    let mut stream =
        crate::network_proxy::connect(&profile.host, profile.port, Duration::from_secs(10))?;
    *socket
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(stream.try_clone()?);
    if stop.load(Ordering::Relaxed) {
        return Ok(());
    }
    stream.set_nodelay(true)?;
    let keepalive_secs = if profile.keepalive > 0 {
        u16::try_from(profile.keepalive).unwrap_or(u16::MAX)
    } else {
        30
    };
    let _ = crate::sftp::enable_tcp_keepalive(&stream, keepalive_secs);
    stream.set_nonblocking(true)?;
    let mut decoder = if profile.protocol == Protocol::Telnet {
        Some(Decoder::new(profile.terminal_type.clone())?)
    } else {
        None
    };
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
            }
        }
        while pending.bytes < 256 * 1024 {
            match input.try_recv() {
                Ok(bytes) => {
                    let local_echo = profile.echo == Echo::On
                        || (profile.echo == Echo::Auto
                            && decoder.as_ref().is_some_and(|d| !d.remote_echo()));
                    if local_echo {
                        echo(&bytes, &output)?;
                    }
                    let data = newlines.convert(&bytes);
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
        }
        for _ in 0..8 {
            match stream.read(&mut buffer) {
                Ok(0) => {
                    if let Some(decoder) = &mut decoder {
                        let tail = decoder.finish();
                        if !tail.is_empty() {
                            output.send(Event::Data(tail))?;
                        }
                    }
                    return Ok(());
                }
                Ok(count) => {
                    activity = Instant::now();
                    progressed = true;
                    if let Some(decoder) = &mut decoder {
                        let decoded = decoder.receive(&buffer[..count])?;
                        if !decoded.display.is_empty() {
                            output.send(Event::Data(decoded.display))?;
                        }
                        pending.add(Zeroizing::new(decoded.response))?;
                    } else {
                        output.send(Event::Data(buffer[..count].to_vec()))?;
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
    Ok(())
}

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

fn serial(
    profile: Profile,
    input: Input,
    controls: Controls,
    output: Output,
    stop: Arc<AtomicBool>,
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
    let mut port = serialport::new(&profile.device, profile.baud)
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
        .with_context(|| crate::tr_format!("msg.73c0309a52342e1d", profile.device))?;
    if let Err(error) = port.write_data_terminal_ready(profile.dtr) {
        output.send(Event::Error(format!("DTR: {error}")))?;
    }
    if profile.flow != Flow::Hardware {
        if let Err(error) = port.write_request_to_send(profile.rts) {
            output.send(Event::Error(format!("RTS: {error}")))?;
        }
    }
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
    output.send(Event::Status(status.clone()))?;
    let mut pending: Option<Chunk> = None;
    let mut zero_write_since: Option<Instant> = None;
    let mut newlines = Newlines::new(profile.ending);
    let mut buffer = [0; 16384];
    let mut signal_read = Instant::now();
    let mut break_until = None;
    let operation = (|| -> Result<()> {
        while !stop.load(Ordering::Relaxed) {
            for command in controls.try_iter().take(32) {
                match command {
                    Control::Resize(_, _) => {}
                    Control::Break => {
                        port.set_break()?;
                        break_until = Some(Instant::now() + Duration::from_millis(250));
                    }
                    Control::Lines { dtr, rts } => {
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
                    if profile.echo == Echo::On {
                        echo(&bytes, &output)?;
                    }
                    let data = newlines.convert(&bytes);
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
                output.send(Event::Data(buffer[..count].to_vec()))?;
            }
            if signal_read.elapsed() >= Duration::from_millis(750) {
                let mut signals = String::new();
                match port.read_clear_to_send() {
                    Ok(value) => signals.push_str(if value { " · CTS: 1" } else { " · CTS: 0" }),
                    Err(error) if is_fatal_serial_signal_error(&error) => return Err(error.into()),
                    Err(_) => {}
                }
                match port.read_data_set_ready() {
                    Ok(value) => signals.push_str(if value { " · DSR: 1" } else { " · DSR: 0" }),
                    Err(error) if is_fatal_serial_signal_error(&error) => return Err(error.into()),
                    Err(_) => {}
                }
                output.send(Event::Status(format!("{status}{signals}")))?;
                signal_read = Instant::now();
            }
        }
        Ok(())
    })();
    if break_until.is_some() {
        let _ = port.clear_break();
    }
    operation
}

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
fn named_pipe(
    profile: Profile,
    input: Input,
    controls: Controls,
    output: Output,
    stop: Arc<AtomicBool>,
) -> Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let socket_path = validated_unix_socket_path(&profile.device)
        .ok_or_else(|| anyhow::anyhow!(crate::i18n::text("msg.9421f4beccb25cc0")))?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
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
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                    ) && started.elapsed() < Duration::from_secs(15) =>
                {
                    tokio::time::sleep(Duration::from_millis(50)).await
                }
                Err(error) => return Err(error.into()),
            }
        };
        output.send(Event::StatusNamedPipe(profile.device.clone()))?;
        let (mut reader, mut writer) = tokio::io::split(stream);
        let mut interval = tokio::time::interval(Duration::from_millis(20));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut buffer = [0; 16384];
        let mut pending: Option<Chunk> = None;
        let mut newlines = Newlines::new(profile.ending);
        while !stop.load(Ordering::Relaxed) {
            let (bytes, offset) = pending
                .as_ref()
                .map(|p| (p.data.as_slice(), p.offset))
                .unwrap_or((&[], 0));
            tokio::select! {
                result = reader.read(&mut buffer) => match result {
                    Ok(0) => break,
                    Ok(count) => output.send(Event::Data(buffer[..count].to_vec()))?,
                    Err(error) => return Err(error.into()),
                },
                result = writer.write(&bytes[offset..]), if pending.is_some() => {
                    let count = result?;
                    if count == 0 {
                        bail!(crate::i18n::text("msg.aa153bb8f1ee2798"));
                    }
                    if let Some(chunk) = &mut pending {
                        chunk.offset += count;
                        if chunk.offset == chunk.data.len() {
                            pending = None;
                        }
                    }
                }
                _ = interval.tick() => {
                    for command in controls.try_iter().take(32) {
                        if !matches!(command, Control::Resize(_, _)) {
                            output.send(Event::Error(crate::i18n::text("msg.469b6e241a2181ba").into()))?;
                        }
                    }
                    if pending.is_none() {
                        if let Ok(bytes) = input.try_recv() {
                            if profile.echo == Echo::On {
                                echo(&bytes, &output)?;
                            }
                            let data = newlines.convert(&bytes);
                            if !data.is_empty() {
                                pending = Some(Chunk { data, offset: 0 });
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    })
}

#[cfg(not(any(windows, unix)))]
fn named_pipe(_: Profile, _: Input, _: Controls, _: Output, _: Arc<AtomicBool>) -> Result<()> {
    bail!(crate::i18n::text("msg.677d71d56bf49301"));
}

#[cfg(windows)]
fn named_pipe(
    profile: Profile,
    input: Input,
    controls: Controls,
    output: Output,
    stop: Arc<AtomicBool>,
) -> Result<()> {
    use std::os::windows::io::AsRawHandle;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let pipe_name = validated_named_pipe_name(&profile.device)
        .ok_or_else(|| anyhow::anyhow!(crate::i18n::text("msg.6b3d5ad182d324cd")))?;
    let verbatim_path = format!(r"\\?\pipe\{pipe_name}");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
        let started = Instant::now();
        let pipe = loop {
            if stop.load(Ordering::Relaxed) { return Ok(()); }
            match tokio::net::windows::named_pipe::ClientOptions::new().open(&verbatim_path) {
                Ok(pipe) => {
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
                Err(error) if error.raw_os_error() == Some(231) && started.elapsed() < Duration::from_secs(15) => tokio::time::sleep(Duration::from_millis(50)).await,
                Err(error) => return Err(error.into()),
            }
        };
        output.send(Event::StatusNamedPipe(profile.device.clone()))?;
        let (mut reader, mut writer) = tokio::io::split(pipe);
        let mut interval = tokio::time::interval(Duration::from_millis(20)); interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut buffer = [0; 16384]; let mut pending: Option<Chunk> = None; let mut newlines = Newlines::new(profile.ending);
        while !stop.load(Ordering::Relaxed) {
            let (bytes, offset) = pending.as_ref().map(|p| (p.data.as_slice(), p.offset)).unwrap_or((&[], 0));
            tokio::select! {
                result = reader.read(&mut buffer) => match result { Ok(0) => break, Ok(count) => output.send(Event::Data(buffer[..count].to_vec()))?, Err(error) => return Err(error.into()) },
                result = writer.write(&bytes[offset..]), if pending.is_some() => {
                    let count = result?; if count == 0 { bail!(crate::i18n::text("msg.aa153bb8f1ee2798")); }
                    if let Some(chunk) = &mut pending { chunk.offset += count; if chunk.offset == chunk.data.len() { pending = None; } }
                }
                _ = interval.tick() => {
                    for command in controls.try_iter().take(32) { if !matches!(command, Control::Resize(_, _)) { output.send(Event::Error(crate::i18n::text("msg.469b6e241a2181ba").into()))?; } }
                    if pending.is_none() { if let Ok(bytes) = input.try_recv() { if profile.echo == Echo::On { echo(&bytes, &output)?; } let data = newlines.convert(&bytes); if !data.is_empty() { pending = Some(Chunk { data, offset: 0 }); } } }
                }
            }
        }
        Ok(())
    })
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
    pub(crate) fn reload_external_profiles(&mut self) {
        if self.visible {
            return;
        }
        if let Ok(profiles) = storage::load::<Vec<Profile>>("terminal-profiles.json") {
            self.profiles = profiles;
            self.selected = self.selected.min(self.profiles.len().saturating_sub(1));
        }
    }

    pub(crate) fn connect_saved(&mut self) {
        self.connect_saved_requested = true;
    }
    pub(crate) fn reconnect(&mut self, profile: Profile, target: u64) -> Result<Option<Opened>> {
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
        let mut open = true;
        let mut terminal = None;
        let window = crate::ui_dialogs::Window::new("msg.6f0720f9f58bc9f2").owner_modal(true);
        let owner = window.viewport_id();
        window
            .open(&mut open)
            .enabled(self.port_choice.is_none())
            .default_width(660.0)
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
                        ui.selectable_value(&mut self.draft.protocol, protocol, protocol.label());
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
                match self.draft.protocol {
                    Protocol::Telnet | Protocol::Tcp => {
                        ui.horizontal(|ui| {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.5a03382f1926059f"),
                            );
                            ui.text_edit_singleline(&mut self.draft.host);
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.90947197f86bfdea"),
                            );
                            ui.add(egui::DragValue::new(&mut self.draft.port).range(1..=65535));
                        });
                        if self.draft.protocol == Protocol::Telnet {
                            ui.horizontal(|ui| {
                                crate::ui_widgets::field_label(
                                    ui,
                                    crate::i18n::text("msg.7267af44ac0f697e"),
                                );
                                ui.text_edit_singleline(&mut self.draft.terminal_type);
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
                            ui.text_edit_singleline(&mut self.draft.device);
                            if ui
                                .add_enabled(
                                    !self.enumerating,
                                    egui::Button::new(crate::i18n::text("msg.4c053131e624e7cb")),
                                )
                                .clicked()
                            {
                                self.enumerate();
                            }
                            if self.enumerating {
                                ui.spinner();
                            }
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
                        ui.horizontal(|ui| {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.9b1977b940f8b343"),
                            );
                            ui.add(egui::DragValue::new(&mut self.draft.baud).range(1..=4_000_000));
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
                        crate::ui_widgets::field_label(
                            ui,
                            crate::i18n::text("msg.26335f3b9f9a63a4"),
                        );
                        ui.text_edit_singleline(&mut self.draft.device);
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
                            self.draft.validate().is_ok(),
                            egui::Button::new(crate::i18n::text("msg.a033249d2635ea74")),
                        )
                        .clicked()
                        || std::mem::take(&mut self.connect_saved_requested)
                    {
                        if let Err(error) = self.save_named_profile() {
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
            .id(egui::Id::new("serial-start-device"))
            .open(&mut open)
            .owner(owner)
            .owner_modal(true)
            .collapsible(false)
            .resizable(true)
            .default_width(520.0)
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
                let device = ui.add(
                    egui::TextEdit::singleline(&mut choice.device)
                        .desired_width(f32::INFINITY)
                        .hint_text(if cfg!(windows) {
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
                    .max_height(220.0)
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
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    let dismiss = ui.button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"));

                    let ready = !choice.device.trim().is_empty();
                    let connect = ui.add_enabled(
                        ready,
                        egui::Button::new(crate::i18n::text("msg.a033249d2635ea74")),
                    );

                    choice_focused |= connect.has_focus() || dismiss.has_focus();
                    if connect.clicked() || (ready && enter) {
                        submit = true;
                    }
                    if dismiss.clicked() {
                        cancel = true;
                    }
                });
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
    |m: &mut Manager, p: Profile, index: usize| {
        m.selected = index;
        m.draft = p;
    }
);
