use super::*;
use crate::terminal_io::{self, Control, Event as TerminalEvent};
use std::{collections::VecDeque, io::ErrorKind, sync::mpsc::TrySendError};

pub(super) struct Port {
    input: terminal_io::Input,
    controls: terminal_io::Controls,
    output: terminal_io::Output,
    stop: Arc<AtomicBool>,
    pending: VecDeque<(Zeroizing<Vec<u8>>, usize)>,
    pending_output: Option<TerminalEvent>,
    in_flight_resize: Option<(u16, u16)>,
    pending_resize: Option<(u16, u16)>,
    resize_enabled: bool,
    interactive_shell: bool,
    had_user_input: bool,
    exec_fallback_deadline: Option<Instant>,
    exec_fallback_cfg: Option<(String, (u32, u32), bool, bool)>,
    resume: Option<ShellResume>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ShellResume {
    Resize,
    Write,
}

enum ResizeStep {
    Sent,
    WouldBlock,
    Failed(anyhow::Error),
}

fn write_closed_the_channel(written: usize, remote_eof: bool) -> bool {
    written == 0 && remote_eof
}

enum WriteStep {
    None,
    Partial,
    Finished,
    Window,
    Blocked,
    Closed,
    Idle,
}

pub(super) enum ShellPump {
    Idle,
    MoreData,
    Busy,
    Ended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PumpState {
    Ended,
    Idle,
    MoreData,
}

const PUMP_READ_CHUNKS: usize = 8;

fn next_pump_state(eof: bool, chunks_read: usize, max_chunks: usize) -> PumpState {
    if eof {
        PumpState::Ended
    } else if chunks_read >= max_chunks {
        PumpState::MoreData
    } else {
        PumpState::Idle
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShellStartMode {
    ExecHooks,
    PlainShell,
    FallbackShell,
}

fn start_interactive_shell<T, E, S>(
    state: &mut T,
    plain_shell: bool,
    banner: Option<&str>,
    exec_hooks: E,
    open_plain_shell: S,
) -> Result<ShellStartMode>
where
    E: FnOnce(&mut T) -> Result<()>,
    S: FnOnce(&mut T, bool) -> Result<()>,
{
    if plain_shell || crate::terminal_directory::banner_prefers_plain_shell(banner) {
        open_plain_shell(state, false)?;
        return Ok(ShellStartMode::PlainShell);
    }
    if exec_hooks(state).is_ok() {
        return Ok(ShellStartMode::ExecHooks);
    }
    open_plain_shell(state, true)?;
    Ok(ShellStartMode::FallbackShell)
}

fn build_pty_modes(utf8: bool, backspace_ctrl_h: bool) -> ssh2::PtyModes {
    let mut modes = ssh2::PtyModes::new();
    if utf8 {
        modes.set_boolean(ssh2::ExtensiblePtyModeOpcode::Extended(42), true);
    }
    modes.set_character(
        ssh2::PtyModeOpcode::VERASE,
        Some(if backspace_ctrl_h { '\x08' } else { '\x7f' }),
    );
    for op in [
        ssh2::PtyModeOpcode::ICRNL,
        ssh2::PtyModeOpcode::ISIG,
        ssh2::PtyModeOpcode::ICANON,
        ssh2::PtyModeOpcode::ECHO,
        ssh2::PtyModeOpcode::ECHOE,
        ssh2::PtyModeOpcode::ECHOK,
        ssh2::PtyModeOpcode::IEXTEN,
        ssh2::PtyModeOpcode::OPOST,
        ssh2::PtyModeOpcode::ONLCR,
    ] {
        modes.set_boolean(op, true);
    }
    modes
}

fn open_configured_channel(
    session: &ssh2::Session,
    term: &str,
    resize_enabled: bool,
    pty_size: (u32, u32),
    utf8: bool,
    backspace_ctrl_h: bool,
) -> Result<ssh2::Channel> {
    let mut channel = session.channel_session()?;
    channel.handle_extended_data(ssh2::ExtendedData::Merge)?;
    if resize_enabled {
        let size = Some((pty_size.0.max(1), pty_size.1.max(1), 0, 0));
        let modes = build_pty_modes(utf8, backspace_ctrl_h);
        if channel.request_pty(term, Some(modes), size).is_err() {
            let mut opened = false;
            if utf8 {
                let fallback_modes = build_pty_modes(false, backspace_ctrl_h);
                opened = channel.request_pty(term, Some(fallback_modes), size).is_ok();
                if !opened {
                    let _ = channel.close();
                    let _ = channel.wait_close();
                    drop(channel);
                    channel = session.channel_session()?;
                    channel.handle_extended_data(ssh2::ExtendedData::Merge)?;
                    let fallback_modes = build_pty_modes(false, backspace_ctrl_h);
                    opened = channel.request_pty(term, Some(fallback_modes), size).is_ok();
                }
            }
            if !opened && channel.request_pty(term, None, size).is_err() {
                let _ = channel.close();
                let _ = channel.wait_close();
                drop(channel);
                channel = session.channel_session()?;
                channel.handle_extended_data(ssh2::ExtendedData::Merge)?;
                channel.request_pty(term, None, size)?;
            }
        }
    }
    let _ = channel.setenv("COLORTERM", "truecolor");
    Ok(channel)
}

enum ProcRead {
    Ok(String),
    NotSupported,
    Transient,
}

fn meminfo_has_complete_fields(text: &str) -> bool {
    text.find("MemTotal:")
        .is_some_and(|index| text[index..].contains('\n'))
        && text
            .find("MemAvailable:")
            .is_some_and(|index| text[index..].contains('\n'))
}

fn read_proc_prefix(
    sftp: &ssh2::Sftp,
    path: &str,
    limit: usize,
    stop_at_newline: bool,
    stop_on_meminfo: bool,
) -> ProcRead {
    let mut file = match sftp.open(Path::new(path)) {
        Ok(file) => file,
        Err(error) => {
            return if matches!(error.code(), ssh2::ErrorCode::SFTP(2 | 3)) {
                ProcRead::NotSupported
            } else {
                ProcRead::Transient
            };
        }
    };
    let mut out = Vec::with_capacity(limit.min(512));
    let mut chunk = [0u8; 256];
    while out.len() < limit {
        let want = (limit - out.len()).min(chunk.len());
        match file.read(&mut chunk[..want]) {
            Ok(0) => break,
            Ok(n) => {
                out.extend_from_slice(&chunk[..n]);
                if stop_at_newline && chunk[..n].contains(&b'\n') {
                    break;
                }
                if stop_on_meminfo {
                    let text = String::from_utf8_lossy(&out);
                    if meminfo_has_complete_fields(&text) {
                        break;
                    }
                }
            }
            Err(_) => {
                if out.is_empty() {
                    return ProcRead::Transient;
                }
                break;
            }
        }
    }
    if out.is_empty() {
        return ProcRead::Transient;
    }
    ProcRead::Ok(String::from_utf8_lossy(&out).into_owned())
}

fn parse_proc_stat_cpu(content: &str) -> Option<(u64, u64)> {
    let line = content.lines().next()?;
    let mut fields = line.split_whitespace();
    if fields.next()? != "cpu" {
        return None;
    }
    let user = fields.next()?.parse::<u64>().ok()?;
    let nice = fields.next()?.parse::<u64>().ok()?;
    let system = fields.next()?.parse::<u64>().ok()?;
    let idle = fields.next()?.parse::<u64>().ok()?;
    let iowait = fields.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    let irq = fields.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    let softirq = fields.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    let steal = fields.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    let idle_total = idle.saturating_add(iowait);
    let total = user
        .saturating_add(nice)
        .saturating_add(system)
        .saturating_add(idle_total)
        .saturating_add(irq)
        .saturating_add(softirq)
        .saturating_add(steal);
    Some((total, idle_total))
}

fn parse_proc_loadavg(content: &str) -> Option<f32> {
    content
        .split_whitespace()
        .next()?
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)
}

fn parse_proc_uptime(content: &str) -> Option<u64> {
    let first = content.split_whitespace().next()?;
    first.split('.').next()?.parse::<u64>().ok()
}

fn parse_proc_meminfo(content: &str) -> Option<u8> {
    let mut total = None;
    let mut available = None;
    let mut free = None;
    for line in content.lines() {
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else {
            continue;
        };
        let Some(val) = parts.next().and_then(|v| v.parse::<u64>().ok()) else {
            continue;
        };
        match key {
            "MemTotal:" => total = Some(val),
            "MemAvailable:" => {
                available = Some(val);
                if total.is_some() {
                    break;
                }
            }
            "MemFree:" => free = Some(val),
            _ => {}
        }
    }
    let total = total.filter(|&v| v > 0)?;
    let avail = available.or(free)?;
    if avail > total {
        return None;
    }
    Some((((total - avail) as u128 * 100) / total as u128).min(100) as u8)
}

pub(super) struct ProcMetricsPoller {
    supported: bool,
    samples_taken: u32,
    parse_failures: u8,
    next_due: Instant,
}

impl ProcMetricsPoller {
    pub(super) fn new() -> Self {
        Self {
            supported: true,
            samples_taken: 0,
            parse_failures: 0,
            next_due: Instant::now() + Duration::from_secs(2),
        }
    }

    pub(super) fn reset(&mut self) {
        self.supported = true;
        self.parse_failures = 0;
        self.next_due = Instant::now() + Duration::from_secs(1);
    }

    pub(super) fn retry_soon(&mut self) {
        self.next_due = Instant::now() + Duration::from_secs(1);
    }

    pub(super) fn poll_if_due(
        &mut self,
        sftp: &ssh2::Sftp,
        stop: &AtomicBool,
        pump: bool,
    ) -> Option<crate::terminal_io::HostMetrics> {
        if !self.supported || stop.load(Ordering::Relaxed) {
            return None;
        }
        let now = Instant::now();
        if now < self.next_due {
            return None;
        }
        let yield_step = |this: &mut Self| -> bool {
            if stop.load(Ordering::Relaxed) {
                return false;
            }
            if pump {
                match pump_active() {
                    Ok(ShellPump::Idle) => {}
                    _ => {
                        this.next_due = Instant::now() + Duration::from_millis(500);
                        return false;
                    }
                }
            }
            true
        };
        let stat = match read_proc_prefix(sftp, "/proc/stat", 512, true, false) {
            ProcRead::Ok(text) => text,
            ProcRead::NotSupported => {
                self.supported = false;
                return None;
            }
            ProcRead::Transient => {
                self.next_due = Instant::now() + Duration::from_secs(5);
                return None;
            }
        };
        let Some(cpu_ticks) = parse_proc_stat_cpu(&stat) else {
            self.parse_failures = self.parse_failures.saturating_add(1);
            if self.parse_failures >= 3 {
                self.supported = false;
            } else {
                self.next_due = Instant::now() + Duration::from_secs(5);
            }
            return None;
        };
        self.parse_failures = 0;
        if !yield_step(self) {
            return None;
        }
        let load = match read_proc_prefix(sftp, "/proc/loadavg", 128, true, false) {
            ProcRead::Ok(text) => parse_proc_loadavg(&text),
            _ => None,
        };
        if !yield_step(self) {
            return None;
        }
        let uptime = match read_proc_prefix(sftp, "/proc/uptime", 128, true, false) {
            ProcRead::Ok(text) => parse_proc_uptime(&text),
            _ => None,
        };
        if !yield_step(self) {
            return None;
        }
        let memory = match read_proc_prefix(sftp, "/proc/meminfo", 512, false, true) {
            ProcRead::Ok(text) => parse_proc_meminfo(&text),
            _ => None,
        };
        let hostname = if self.samples_taken == 0 {
            if !yield_step(self) {
                return None;
            }
            match read_proc_prefix(sftp, "/proc/sys/kernel/hostname", 128, true, false) {
                ProcRead::Ok(s) => Some(
                    s.trim()
                        .split('.')
                        .next()
                        .unwrap_or("")
                        .to_owned(),
                ),
                _ => None,
            }
        } else {
            None
        };
        self.samples_taken = self.samples_taken.saturating_add(1);
        let delay = if self.samples_taken == 1 {
            Duration::from_secs(2)
        } else {
            Duration::from_secs(5)
        };
        self.next_due = Instant::now() + delay;
        Some(crate::terminal_io::HostMetrics {
            cpu_ticks: Some(cpu_ticks),
            load,
            memory,
            uptime,
            hostname,
        })
    }
}

impl Port {
    pub(super) fn new() -> (terminal_io::Connection, Self) {
        let (connection, input, controls, output) =
            terminal_io::Connection::channels(terminal_io::Kind::Pty);
        let stop = connection.stop_token();
        (
            connection,
            Self {
                input,
                controls,
                output,
                stop,
                pending: VecDeque::new(),
                pending_output: None,
                in_flight_resize: None,
                pending_resize: None,
                resize_enabled: true,
                interactive_shell: false,
                had_user_input: false,
                exec_fallback_deadline: None,
                exec_fallback_cfg: None,
                resume: None,
            },
        )
    }
    pub(super) fn log_sender(&self) -> terminal_io::Output {
        self.output.clone()
    }
    pub(super) fn connect_log(&self, line: impl Into<String>) {
        let _ = self.output.try_send(TerminalEvent::ConnectLog(line.into()));
    }
    pub(super) fn error(&self, message: String) {
        let _ = self.output.send(TerminalEvent::Error(message));
    }
    pub(super) fn request_openssh_fallback(&self, last_error: String) {
        let _ = self.output.send(TerminalEvent::OpenSshFallback(last_error));
    }
    fn drain_controls(&mut self) {
        for control in self.controls.try_iter() {
            if let Control::Resize(rows, cols) = control {
                self.pending_resize = Some((rows, cols));
            }
        }
        if !self.resize_enabled {
            self.pending_resize = None;
            if self.resume != Some(ShellResume::Resize) {
                self.in_flight_resize = None;
            }
        }
    }

    fn flush_resize(&mut self, mut request: impl FnMut(u32, u32) -> ResizeStep) -> Result<bool> {
        if self.resume == Some(ShellResume::Write) {
            return Ok(true);
        }
        if self.in_flight_resize.is_none() {
            self.in_flight_resize = self.pending_resize.take();
        }
        while let Some((rows, cols)) = self.in_flight_resize {
            match request(u32::from(cols), u32::from(rows)) {
                ResizeStep::Sent => {
                    if let Some(cfg) = &mut self.exec_fallback_cfg {
                        cfg.1 = (u32::from(cols.max(1)), u32::from(rows.max(1)));
                    }
                    self.in_flight_resize = self.pending_resize.take();
                    self.resume = None;
                }
                ResizeStep::WouldBlock => {
                    self.resume = Some(ShellResume::Resize);
                    return Ok(false);
                }
                ResizeStep::Failed(error) => return Err(error),
            }
        }
        Ok(true)
    }

    fn pump(&mut self, session: &ssh2::Session, channel: &mut ssh2::Channel) -> Result<PumpState> {
        if self.stop.load(Ordering::Relaxed) {
            return Ok(PumpState::Ended);
        }
        let _blocking = BlockingGuard::enter(session, false);
        self.pump_nonblocking(channel)
    }
    fn pump_nonblocking(&mut self, channel: &mut ssh2::Channel) -> Result<PumpState> {
        if let Some(event) = self.pending_output.take() {
            match self.output.try_send(event) {
                Ok(()) => {}
                Err(TrySendError::Full(event)) => {
                    self.pending_output = Some(event);
                    return Ok(PumpState::Idle);
                }
                Err(TrySendError::Disconnected(_)) => return Ok(PumpState::Ended),
            }
        }
        self.drain_controls();
        if self.pending.len() < 8 {
            if let Ok(bytes) = self.input.try_recv() {
                if !bytes.is_empty() {
                    self.had_user_input = true;
                    self.pending.push_back((bytes, 0));
                }
            }
        }
        if !self.flush_resize(|cols, rows| {
            match channel.request_pty_size(cols, rows, None, None) {
                Ok(()) => ResizeStep::Sent,
                Err(error) if error.code() == ssh2::ErrorCode::Session(-37) => {
                    ResizeStep::WouldBlock
                }
                Err(error) => ResizeStep::Failed(error.into()),
            }
        })? {
            return Ok(PumpState::Idle);
        }
        if self.resume != Some(ShellResume::Resize) {
            let step = if let Some((bytes, offset)) = self.pending.front_mut() {
                if *offset >= bytes.len() {
                    WriteStep::Finished
                } else {
                    match channel.write(&bytes[*offset..]) {
                        Ok(written) if write_closed_the_channel(written, channel.eof()) => {
                            WriteStep::Closed
                        }
                        Ok(0) => WriteStep::Window,
                        Ok(written) => {
                            *offset += written;
                            if *offset == bytes.len() {
                                WriteStep::Finished
                            } else {
                                WriteStep::Partial
                            }
                        }
                        Err(error) if error.kind() == ErrorKind::WouldBlock => WriteStep::Blocked,
                        Err(error) => return Err(error.into()),
                    }
                }
            } else if self.resume == Some(ShellResume::Write) {
                WriteStep::Idle
            } else {
                WriteStep::None
            };
            match step {
                WriteStep::Finished => {
                    self.pending.pop_front();
                    self.resume = None;
                }
                WriteStep::Window | WriteStep::Partial | WriteStep::Idle => self.resume = None,
                WriteStep::Blocked => {
                    self.resume = Some(ShellResume::Write);
                    return Ok(PumpState::Idle);
                }
                WriteStep::Closed => return Ok(PumpState::Ended),
                WriteStep::None => {}
            }
        }
        if self.resume.is_some() {
            return Ok(PumpState::Idle);
        }
        let mut buffer = [0; 16384];
        let mut chunks_read = 0usize;
        for _ in 0..PUMP_READ_CHUNKS {
            match channel.read(&mut buffer) {
                Ok(0) => return Ok(next_pump_state(channel.eof(), 0, PUMP_READ_CHUNKS)),
                Ok(count) => {
                    chunks_read += 1;
                    match self
                        .output
                        .try_send(TerminalEvent::Data(buffer[..count].to_vec()))
                    {
                        Ok(()) => {}
                        Err(TrySendError::Full(event)) => {
                            self.pending_output = Some(event);
                            return Ok(PumpState::Idle);
                        }
                        Err(TrySendError::Disconnected(_)) => return Ok(PumpState::Ended),
                    }
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                Err(error) => return Err(error.into()),
            }
        }
        Ok(next_pump_state(
            channel.eof(),
            chunks_read,
            PUMP_READ_CHUNKS,
        ))
    }
}
impl Drop for Port {
    fn drop(&mut self) {
        let _ = self.output.send(TerminalEvent::Closed);
    }
}

struct BlockingGuard<'a> {
    session: &'a ssh2::Session,
    was_blocking: bool,
}

impl<'a> BlockingGuard<'a> {
    fn enter(session: &'a ssh2::Session, blocking: bool) -> Self {
        let was_blocking = session.is_blocking();
        session.set_blocking(blocking);
        Self {
            session,
            was_blocking,
        }
    }
}

impl Drop for BlockingGuard<'_> {
    fn drop(&mut self) {
        self.session.set_blocking(self.was_blocking);
    }
}

thread_local! {
    static ACTIVE_PUMP: std::cell::RefCell<Option<(Port, Option<ssh2::Channel>, ssh2::Session)>> = const { std::cell::RefCell::new(None) };
}
fn arm_active_exec_fallback_deadline() {
    ACTIVE_PUMP.with(|slot| {
        if let Ok(mut guard) = slot.try_borrow_mut() {
            if let Some((port, _, _)) = guard.as_mut() {
                if port.exec_fallback_cfg.is_some() && port.exec_fallback_deadline.is_none() {
                    port.exec_fallback_deadline = Some(Instant::now() + Duration::from_millis(400));
                }
            }
        }
    });
}
pub(super) fn pump_active() -> Result<ShellPump> {
    ACTIVE_PUMP.with(|slot| {
        let mut slot = slot
            .try_borrow_mut()
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.92e17ddd662e9953")))?;
        let mut need_exec_fallback = false;
        if let Some((port, channel_slot, session)) = slot.as_mut() {
            let Some(channel) = channel_slot.as_mut() else {
                return Ok(ShellPump::Ended);
            };
            match port.pump(session, channel)? {
                PumpState::Ended => {
                    if channel.eof()
                        && !port.had_user_input
                        && port.exec_fallback_cfg.is_some()
                        && port
                            .exec_fallback_deadline
                            .map_or(true, |deadline| Instant::now() < deadline)
                    {
                        let status = {
                            let _blocking = BlockingGuard::enter(session, true);
                            let _ = channel.wait_eof();
                            let _ = channel.close();
                            let _ = channel.wait_close();
                            channel.exit_status().unwrap_or(0)
                        };
                        if status != 0 {
                            need_exec_fallback = true;
                        }
                    }
                    if !need_exec_fallback {
                        if channel.eof() && std::mem::take(&mut port.interactive_shell) {
                            let _ = port.output.send(TerminalEvent::SshShellEnded);
                        }
                        return Ok(ShellPump::Ended);
                    }
                }
                PumpState::MoreData => {
                    return Ok(if port.resume.is_some() {
                        ShellPump::Busy
                    } else {
                        ShellPump::MoreData
                    });
                }
                PumpState::Idle => {
                    return Ok(if port.resume.is_some() {
                        ShellPump::Busy
                    } else {
                        ShellPump::Idle
                    });
                }
            }
        }
        if need_exec_fallback {
            if let Some((port, channel_slot, session)) = slot.as_mut() {
                port.exec_fallback_deadline = None;
                port.resume = None;
                port.in_flight_resize = None;
                let cfg = port.exec_fallback_cfg.take();
                let _blocking = BlockingGuard::enter(session, true);
                let _ = channel_slot.take();
                if let Some((term, pty_size, utf8, backspace_ctrl_h)) = cfg {
                    let pty_size = port
                        .pending_resize
                        .take()
                        .map_or(pty_size, |(rows, cols)| {
                            (u32::from(cols.max(1)), u32::from(rows.max(1)))
                        });
                    let mut new_channel = open_configured_channel(
                        session,
                        &term,
                        port.resize_enabled,
                        pty_size,
                        utf8,
                        backspace_ctrl_h,
                    )?;
                    new_channel.shell()?;
                    *channel_slot = Some(new_channel);
                    return Ok(ShellPump::MoreData);
                }
            }
            return Ok(ShellPump::Ended);
        }
        Ok(ShellPump::Idle)
    })
}
struct PumpGuard<'a>(&'a mut Port);
impl Drop for PumpGuard<'_> {
    fn drop(&mut self) {
        ACTIVE_PUMP.with(|slot| {
            if let Some((owned, _, _)) = slot.borrow_mut().take() {
                *self.0 = owned;
            }
        });
    }
}
impl Worker<'_> {
    pub(super) fn serve_workspace(
        &mut self,
        receive: &Receiver<Request>,
        terminal: &mut Port,
    ) -> Result<()> {
        use crate::ssh_options::Browser;
        let mut transport = self.connect(false, false)?;
        let remote_command = self.profile.remote_exec_command()?;
        terminal.interactive_shell = remote_command.is_none() || self.profile.keep_remote_shell;
        terminal.resize_enabled = remote_command.is_none()
            || self.profile.remote_command_pty
            || self.profile.keep_remote_shell;
        terminal.connect_log("Opening shell channel...");
        terminal.drain_controls();
        let initial_pty_size = terminal
            .pending_resize
            .take()
            .map_or((100u32, 30u32), |(rows, cols)| {
                (u32::from(cols.max(1)), u32::from(rows.max(1)))
            });
        let utf8 = self.profile.encoding == crate::text_codec::TextEncoding::Utf8;
        let backspace_ctrl_h = self.profile.options.backspace_ctrl_h;
        let mut channel = Some(open_configured_channel(
            &transport.session,
            &self.profile.options.term,
            terminal.resize_enabled,
            initial_pty_size,
            utf8,
            backspace_ctrl_h,
        )?);
        let mut started_mode = ShellStartMode::PlainShell;
        if let Some(command) = remote_command {
            terminal.connect_log(format!("Executing remote command: {command}"));
            channel
                .as_mut()
                .expect("shell channel")
                .exec(&command)?;
        } else {
            let banner = transport.session.banner().map(str::to_owned);
            let term = self.profile.options.term.clone();
            let resize_enabled = terminal.resize_enabled;
            let nonce = crate::terminal_directory::generate_session_nonce();
            let _ = terminal
                .output
                .send(TerminalEvent::ShellNonce(nonce.clone()));
            started_mode = start_interactive_shell(
                &mut channel,
                self.profile.options.plain_shell,
                banner.as_deref(),
                |slot| {
                    slot.as_mut()
                        .expect("shell channel")
                        .exec(&crate::terminal_directory::shell_command_with_nonce(&nonce))
                        .map_err(Into::into)
                },
                |slot, reopen| {
                    if reopen {
                        if let Some(mut old) = slot.take() {
                            let _ = old.close();
                            let _ = old.wait_close();
                            drop(old);
                        }
                        *slot = Some(open_configured_channel(
                            &transport.session,
                            &term,
                            resize_enabled,
                            initial_pty_size,
                            utf8,
                            backspace_ctrl_h,
                        )?);
                    }
                    slot.as_mut()
                        .expect("shell channel")
                        .shell()
                        .map_err(Into::into)
                },
            )?;
        }
        let mut channel = channel.expect("shell channel");
        if started_mode == ShellStartMode::ExecHooks {
            terminal.exec_fallback_deadline = None;
            terminal.exec_fallback_cfg = Some((
                self.profile.options.term.clone(),
                initial_pty_size,
                utf8,
                backspace_ctrl_h,
            ));
        }
        terminal.drain_controls();
        if let Some((rows, cols)) = terminal.pending_resize.take() {
            let pty_size = (u32::from(cols.max(1)), u32::from(rows.max(1)));
            if let Some(cfg) = &mut terminal.exec_fallback_cfg {
                cfg.1 = pty_size;
            }
            let _ = channel.request_pty_size(pty_size.0, pty_size.1, None, None);
        }
        let compression = [ssh2::MethodType::CompCs, ssh2::MethodType::CompSc]
            .map(|method| transport.session.methods(method).unwrap_or("none"))
            .join(" / ");
        if let Some(method) = transport.resolved_method {
            let _ = terminal
                .output
                .send(TerminalEvent::ConnectMethodResolved(method));
            let _ = self.send.send(Event::ConnectMethodResolved(method));
        }
        terminal.output.send(TerminalEvent::SshInfo(Box::new(
            crate::ssh_session_info::Info::new(
                self.profile,
                transport.authentication,
                compression,
                Some(self.profile.options.browser == Browser::Sftp),
            ),
        )))?;
        let _ = terminal
            .output
            .try_send(TerminalEvent::StatusPhrase("msg.a6344c4aded04a89"));
        let (key, _) = transport
            .session
            .host_key()
            .context(crate::i18n::text("msg.850100fae990e2fc"))?;
        let identity = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(
                &self.profile.host,
                self.profile.port,
                &self.profile.user,
                key
            ))?)
        );
        if ACTIVE_PUMP.with(|slot| slot.borrow().is_some()) {
            bail!(crate::i18n::text("msg.cd40c019fad99c02"));
        }
        let metrics_output = terminal.log_sender();
        let (_, placeholder) = Port::new();
        let owned = std::mem::replace(terminal, placeholder);
        ACTIVE_PUMP.with(|slot| {
            *slot.borrow_mut() = Some((owned, Some(channel), transport.session.clone()))
        });
        let _pump_guard = PumpGuard(terminal);
        let _ = pump_active()?;
        if self.profile.options.browser == Browser::Sftp {
            match transport.session.sftp() {
                Ok(sftp) => transport.sftp = Some(sftp),
                Err(error) => {
                    let error = Arc::new(anyhow::Error::new(error));
                    let kind = NoticeKind::HomeOpen;
                    let original = kind.display(&error);
                    self.send.send(Event::NoticeDetail {
                        kind,
                        error,
                        original: original.clone(),
                    })?;
                    self.send.send(Event::Notice(original))?;
                }
            }
            let _ = pump_active()?;
        }
        let mut files_available = self.profile.options.browser == Browser::Scp;
        let initial_listing = match (&transport.sftp, self.profile.options.browser) {
            (Some(sftp), Browser::Sftp) => (|| {
                let home = remote_string(sftp.realpath(Path::new("."))?)?;
                let _ = pump_active()?;
                files_available = true;
                self.send.send(Event::Connected { home: home.clone() })?;
                list(sftp, 0, &home, self.send)
            })(),
            (None, Browser::Scp) => {
                self.send.send(Event::Connected { home: "/".into() })?;
                scp::list(&transport.session, ".", 0, self.send, self.stop, self.stop)
            }
            _ => Ok(()),
        };
        if let Err(error) = initial_listing {
            let error = Arc::new(error);
            let original = NoticeKind::HomeRead.display(&error);
            self.send.send(Event::NoticeDetail {
                kind: NoticeKind::HomeRead,
                error: error.clone(),
                original: original.clone(),
            })?;
            self.send.send(Event::Notice(original))?;
        }
        if !files_available {
            self.send.send(Event::TerminalOnly)?;
        }
        arm_active_exec_fallback_deadline();
        let mut proc_poller = ProcMetricsPoller::new();
        let result = (|| -> Result<()> {
            while !self.stop.load(Ordering::Relaxed) {
                let had_more_data = match pump_active()? {
                    ShellPump::Ended => break,
                    ShellPump::Busy => {
                        std::thread::sleep(Duration::from_millis(8));
                        continue;
                    }
                    ShellPump::MoreData => true,
                    ShellPump::Idle => false,
                };
                transport.keepalive_if_due()?;
                let request = if had_more_data {
                    match receive.try_recv() {
                        Ok(request) => request,
                        Err(mpsc::TryRecvError::Empty) => continue,
                        Err(mpsc::TryRecvError::Disconnected) => break,
                    }
                } else {
                    match receive.recv_timeout(Duration::from_millis(8)) {
                        Ok(request) => request,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            if let Some(sftp) = transport.sftp.as_ref() {
                                if let Some(metrics) = proc_poller.poll_if_due(sftp, self.stop, true)
                                {
                                    if metrics_output
                                        .try_send(TerminalEvent::HostMetrics(metrics))
                                        .is_err()
                                    {
                                        proc_poller.retry_soon();
                                    }
                                }
                            }
                            continue;
                        }
                        Err(_) => break,
                    }
                };
                self.send.send(Event::Started(request.id))?;
                let result = if files_available {
                    match execute(&mut transport, &identity, &request, self.send, self.stop) {
                        Ok(()) => Ok(()),
                        Err(error)
                            if transport.sftp.is_some()
                                && transient(&error)
                                && !self.stop.load(Ordering::Relaxed)
                                && !request.cancel.load(Ordering::Relaxed) =>
                        {
                            if let Ok(reopened) = transport.session.sftp() {
                                transport.sftp = Some(reopened);
                                proc_poller.reset();
                                if request.operation.can_retry() {
                                    execute(&mut transport, &identity, &request, self.send, self.stop)
                                } else {
                                    Err(error)
                                }
                            } else {
                                Err(error)
                            }
                        }
                        Err(error) => Err(error),
                    }
                } else {
                    Err(anyhow::Error::new(crate::file_ops::LocalizedFileError(
                        "msg.407c000658e77010",
                    )))
                };
                let event = match result {
                    Ok(()) => Event::Finished { id: request.id },
                    Err(error) => {
                        let error = std::sync::Arc::new(error);
                        self.send.send(Event::FailureDetail {
                            id: request.id,
                            error: error.clone(),
                        })?;
                        Event::Failed {
                            id: request.id,
                            message: format!("{error:#}"),
                        }
                    }
                };
                self.send.send(event)?;
            }
            Ok(())
        })();
        result
    }
}


