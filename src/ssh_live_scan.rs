use super::{BlockingGuard, TimeoutGuard};
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub(crate) struct Client(mpsc::SyncSender<Request>);

pub(crate) struct Pump {
    requests: mpsc::Receiver<Request>,
    current: Option<Active>,
}

pub(crate) fn pair() -> (Client, Pump) {
    let (tx, requests) = mpsc::sync_channel(2);
    (
        Client(tx),
        Pump {
            requests,
            current: None,
        },
    )
}

pub(crate) struct Pipes {
    pub stdin: mpsc::SyncSender<Vec<u8>>,
    pub stdout: mpsc::Receiver<io::Result<Vec<u8>>>,
    pub stderr: mpsc::Receiver<io::Result<Vec<u8>>>,
    pub exit: mpsc::Receiver<io::Result<i32>>,
    pub stop: Arc<AtomicBool>,
}

struct Request {
    command: Option<String>,
    ready: mpsc::Sender<io::Result<()>>,
    input: mpsc::Receiver<Vec<u8>>,
    output: mpsc::SyncSender<io::Result<Vec<u8>>>,
    errors: mpsc::Sender<io::Result<Vec<u8>>>,
    exit: mpsc::Sender<io::Result<i32>>,
    stop: Arc<AtomicBool>,
}

impl Client {
    pub(crate) fn open(&self, command: Option<&str>, cancel: &AtomicBool) -> io::Result<Pipes> {
        if cancel.load(Ordering::Acquire) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let (ready, ack) = mpsc::channel();
        let (stdin, input) = mpsc::sync_channel(128);
        let (output, stdout) = mpsc::sync_channel(16);
        let (errors, stderr) = mpsc::channel();
        let (done, exit) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        self.0
            .try_send(Request {
                command: command.map(str::to_owned),
                ready,
                input,
                output,
                errors,
                exit: done,
                stop: stop.clone(),
            })
            .map_err(|e| match e {
                mpsc::TrySendError::Full(_) => io::ErrorKind::WouldBlock,
                mpsc::TrySendError::Disconnected(_) => io::ErrorKind::NotConnected,
            })?;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if cancel.load(Ordering::Acquire) || Instant::now() >= deadline {
                stop.store(true, Ordering::Release);
                return Err(if cancel.load(Ordering::Acquire) {
                    io::ErrorKind::Interrupted
                } else {
                    io::ErrorKind::TimedOut
                }
                .into());
            }
            match ack.recv_timeout(Duration::from_millis(25)) {
                Ok(res) => {
                    res?;
                    return Ok(Pipes {
                        stdin,
                        stdout,
                        stderr,
                        exit,
                        stop,
                    });
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(_) => return Err(io::ErrorKind::NotConnected.into()),
            }
        }
    }
}

struct Active {
    req: Request,
    channel: ssh2::Channel,
    pending: Option<io::Result<Vec<u8>>>,
    write: Vec<u8>,
    offset: usize,
    stderr: Vec<u8>,
    buf: Vec<u8>,
    last_io: Instant,
}

impl Pump {
    

    pub(crate) fn active(&self) -> bool {
        self.current.is_some()
    }

    pub(crate) fn disconnected(&mut self) {
        self.current = None;
        while let Ok(req) = self.requests.try_recv() {
            let _ = req.ready.send(Err(io::ErrorKind::NotConnected.into()));
        }
    }

    pub(crate) fn tick(&mut self, session: Option<&ssh2::Session>) -> bool {
        let Some(session) = session else {
            self.disconnected();
            return false;
        };
        if self.current.is_none() {
            let Ok(req) = self.requests.try_recv() else {
                return false;
            };
            if req.stop.load(Ordering::Acquire) {
                return false;
            }
            let _blocking = BlockingGuard::enter(session, true);
            let _timeout = TimeoutGuard::enter(session, 5000);
            let result = (|| -> anyhow::Result<ssh2::Channel> {
                if req.command.is_none() {
                    crate::openssh_sftp::enforce_sftp_enterprise_policy()?;
                } else if !crate::enterprise_policy::current().allow_ssh {
                    anyhow::bail!(crate::i18n::text("msg.c1412715ab2ece66"));
                }
                let mut ch = session.channel_session()?;
                if let Some(command) = &req.command {
                    ch.exec(command)?;
                } else {
                    ch.subsystem("sftp")?;
                }
                Ok(ch)
            })();
            let channel = match result {
                Ok(ch) => ch,
                Err(e) => {
                    let _ = req.ready.send(Err(io::Error::other(e)));
                    return false;
                }
            };
            if req.ready.send(Ok(())).is_err() {
                return false;
            }
            self.current = Some(Active {
                req,
                channel,
                pending: None,
                write: Vec::new(),
                offset: 0,
                stderr: Vec::new(),
                buf: vec![0; 64 * 1024],
                last_io: Instant::now(),
            });
        }
        let active = self.current.as_mut().unwrap();
        let result = {
            let _blocking = BlockingGuard::enter(session, false);
            active.step()
        };
        let mut status = match result {
            Ok(Some(progress)) => return progress,
            Ok(None) => Ok(()),
            Err(err) => Err(err),
        };
        let _blocking = BlockingGuard::enter(session, true);
        let _timeout = TimeoutGuard::enter(session, 1000);
        let mut finished = self.current.take().unwrap();
        if status.is_ok() {
            status = finished.channel.wait_close().map_err(io::Error::other);
        } else {
            let _ = finished.channel.close();
        }
        let exit = status.and_then(|_| finished.channel.exit_status().map_err(io::Error::other));
        let _ = finished.req.errors.send(Ok(finished.stderr));
        let _ = finished.req.exit.send(exit);
        false
    }
}

impl Active {
    fn step(&mut self) -> io::Result<Option<bool>> {
        if self.req.stop.load(Ordering::Acquire) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if self.last_io.elapsed() > Duration::from_secs(30) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let mut progress = false;
        if self.req.command.is_none() {
            for _ in 0..32 {
                if self.offset == self.write.len() {
                    match self.req.input.try_recv() {
                        Ok(data) => {
                            self.write = data;
                            self.offset = 0;
                        }
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(_) => return Err(io::ErrorKind::BrokenPipe.into()),
                    }
                }
                match self.channel.write(&self.write[self.offset..]) {
                    Ok(0) => break,
                    Ok(n) => {
                        self.offset += n;
                        progress = true;
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) => return Err(e),
                }
            }
        }
        match self.channel.stderr().read(&mut self.buf) {
            Ok(n) if n > 0 => {
                let take = n.min((64 * 1024usize).saturating_sub(self.stderr.len()));
                self.stderr.extend_from_slice(&self.buf[..take]);
                progress = true;
            }
            Err(e) if e.kind() != io::ErrorKind::WouldBlock => return Err(e),
            _ => {}
        }
        for _ in 0..8 {
            let chunk = match self.pending.take() {
                Some(data) => data,
                None => match self.channel.read(&mut self.buf) {
                    Ok(0) => break,
                    Ok(n) => Ok(self.buf[..n].to_vec()),
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) => return Err(e),
                },
            };
            match self.req.output.try_send(chunk) {
                Ok(()) => progress = true,
                Err(mpsc::TrySendError::Full(data)) => {
                    self.pending = Some(data);
                    break;
                }
                Err(_) => return Err(io::ErrorKind::BrokenPipe.into()),
            }
        }
        if progress {
            self.last_io = Instant::now();
        } else if self.pending.is_none() && self.channel.eof() {
            return Ok(None);
        }
        Ok(Some(progress))
    }
}


