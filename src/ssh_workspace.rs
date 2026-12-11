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

fn open_configured_channel(
    session: &ssh2::Session,
    term: &str,
    resize_enabled: bool,
) -> Result<ssh2::Channel> {
    let mut channel = session.channel_session()?;
    channel.handle_extended_data(ssh2::ExtendedData::Merge)?;
    if resize_enabled {
        channel.request_pty(term, None, Some((100, 30, 0, 0)))?;
    }
    let _ = channel.setenv("COLORTERM", "truecolor");
    Ok(channel)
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
        let blocking = session.is_blocking();
        session.set_blocking(false);
        let result = self.pump_nonblocking(channel);
        session.set_blocking(blocking);
        result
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

thread_local! {
    static ACTIVE_PUMP: std::cell::RefCell<Option<(Port, ssh2::Channel, ssh2::Session)>> = const { std::cell::RefCell::new(None) };
}
pub(super) fn pump_active() -> Result<ShellPump> {
    ACTIVE_PUMP.with(|slot| {
        let mut slot = slot
            .try_borrow_mut()
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.92e17ddd662e9953")))?;
        if let Some((port, channel, session)) = slot.as_mut() {
            match port.pump(session, channel)? {
                PumpState::Ended => {
                    if channel.eof() && std::mem::take(&mut port.interactive_shell) {
                        let _ = port.output.send(TerminalEvent::SshShellEnded);
                    }
                    return Ok(ShellPump::Ended);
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
        let mut channel = open_configured_channel(
            &transport.session,
            &self.profile.options.term,
            terminal.resize_enabled,
        )?;
        if let Some(command) = remote_command {
            terminal.connect_log(format!("Executing remote command: {command}"));
            channel.exec(&command)?;
        } else {
            let banner = transport.session.banner().map(str::to_owned);
            let term = self.profile.options.term.clone();
            let resize_enabled = terminal.resize_enabled;
            let nonce = crate::terminal_directory::generate_session_nonce();
            let _ = terminal
                .output
                .send(TerminalEvent::ShellNonce(nonce.clone()));
            let _mode = start_interactive_shell(
                &mut channel,
                self.profile.options.plain_shell,
                banner.as_deref(),
                |ch| {
                    ch.exec(&crate::terminal_directory::shell_command_with_nonce(&nonce))
                        .map_err(Into::into)
                },
                |ch, reopen| {
                    if reopen {
                        *ch = open_configured_channel(&transport.session, &term, resize_enabled)?;
                    }
                    ch.shell().map_err(Into::into)
                },
            )?;
        }
        if self.profile.options.browser == Browser::Sftp {
            terminal.connect_log("Starting SFTP subsystem...");
            match transport.session.sftp() {
                Ok(sftp) => transport.sftp = Some(sftp),
                Err(error) => {
                    terminal.connect_log(format!("SFTP subsystem unavailable: {error}"));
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
                Some(transport.sftp.is_some()),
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
        let mut files_available = self.profile.options.browser == Browser::Scp;
        let initial_listing = match (&transport.sftp, self.profile.options.browser) {
            (Some(sftp), _) => (|| {
                let home = remote_string(sftp.realpath(Path::new("."))?)?;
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
        if ACTIVE_PUMP.with(|slot| slot.borrow().is_some()) {
            bail!(crate::i18n::text("msg.cd40c019fad99c02"));
        }
        let (_, placeholder) = Port::new();
        let owned = std::mem::replace(terminal, placeholder);
        ACTIVE_PUMP
            .with(|slot| *slot.borrow_mut() = Some((owned, channel, transport.session.clone())));
        let _pump_guard = PumpGuard(terminal);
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
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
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


