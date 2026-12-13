use anyhow::{bail, Context, Result};
use portable_pty::{native_pty_system, Child, CommandBuilder, PtySize};
use std::{
    io::{Read, Write},
    net::{Shutdown, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
        Arc, Condvar, Mutex,
    },
    thread,
    time::Duration,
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
pub enum Control {
    Resize(u16, u16),
    Break,
    Lines { dtr: bool, rts: bool },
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
    SshShellEnded,
    Closed,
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
    socket: Socket,
    child: Option<Arc<Mutex<Box<dyn Child + Send + Sync>>>>,
    #[cfg(windows)]
    process_tree: Option<crate::process_tree::ProcessTree>,
}

impl Connection {
    pub(crate) fn channels(kind: Kind) -> (Self, Input, Controls, Output) {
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

    pub fn worker(
        kind: Kind,
        work: impl FnOnce(Input, Controls, Output, Arc<AtomicBool>, Socket) -> Result<()>
            + Send
            + 'static,
    ) -> Self {
        let (connection, input, controls, output) = Self::channels(kind);
        let stop = connection.stop.clone();
        let socket = connection.socket.clone();
        thread::spawn(move || {
            let result = work(
                input,
                controls,
                output.clone(),
                stop.clone(),
                socket.clone(),
            );
            if let Err(error) = result {
                if !stop.load(Ordering::Relaxed) {
                    let _ = output.send(Event::Error(format!("{error:#}")));
                }
            }
            stop.store(true, Ordering::Relaxed);
            if let Ok(socket) = socket.lock() {
                if let Some(socket) = socket.as_ref() {
                    let _ = socket.shutdown(Shutdown::Both);
                }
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
        Self::pty_inner(command, Some(diagnostic))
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
            if let Ok(mut done) = lock.lock() {
                *done = true;
                cvar.notify_all();
            }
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
        let read_stop = connection.stop.clone();
        let read_output = output.clone();
        let wait_thread = wait_handle.thread().clone();
        thread::spawn(move || {
            let mut buffer = [0; 16384];
            while !read_stop.load(Ordering::Relaxed) {
                match reader.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(n) => {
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
                        if read_output.send(Event::Data(buffer[..n].to_vec())).is_err() {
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
            if let Ok(guard) = lock.lock() {
                let _ = cvar.wait_timeout_while(guard, Duration::from_millis(250), |done| !*done);
            }
            let _ = read_output.send(Event::Closed);
        });
        let write_stop = connection.stop.clone();
        let write_output = output.clone();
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
                            let _ = write_output.send(Event::Closed);
                            break;
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(_) => break,
                }
            }
        });
        let control_stop = connection.stop.clone();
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
            Ok(()) => Ok(true),
            Err(mpsc::TrySendError::Full(_)) => Ok(false),
            Err(mpsc::TrySendError::Disconnected(_)) => {
                bail!(crate::i18n::text("msg.f2fde0e2e526d4a3"));
            }
        }
    }
    pub fn control(&self, command: Control) -> Result<()> {
        if self.stop.load(Ordering::Relaxed) {
            bail!(crate::i18n::text("msg.f2fde0e2e526d4a3"));
        }
        self.controls
            .try_send(command)
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.9b41e71315520ba6")))
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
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


