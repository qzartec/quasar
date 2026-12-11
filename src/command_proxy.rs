use anyhow::{bail, Context, Result};
use std::{
    collections::VecDeque,
    net::{Shutdown, TcpStream},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};



pub struct Bridge {
    cancel: Arc<AtomicBool>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    socket: TcpStream,
    worker: Option<JoinHandle<()>>,
}

impl Bridge {
    pub fn start(
        command: Command,
        stop: &AtomicBool,
        events: mpsc::Sender<crate::sftp::Event>,
    ) -> Result<(TcpStream, Self)> {
        if stop.load(Ordering::Relaxed) {
            bail!(crate::i18n::text("msg.efdfb28539c04e04"));
        }
        let (client, relay) = crate::sftp::jump::socket_pair()?;
        let socket = relay.try_clone()?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (cancel, cancelled) = tokio::sync::oneshot::channel();
        let (ready, started) = mpsc::sync_channel(1);
        let flag = Arc::new(AtomicBool::new(false));
        let worker_flag = flag.clone();
        let worker = thread::Builder::new().name("codebase-command-proxy".into()).spawn(move || {
            let diagnostics = Arc::new(Mutex::new(VecDeque::<u8>::new()));
            let result: Result<()> = runtime.block_on(async {
                let mut command = tokio::process::Command::from(command);
                command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
                #[cfg(windows)]
                command.creation_flags(0x0800_0000);
                let mut child = command.spawn().context(crate::i18n::text("msg.b3a267650b82c173"))?;
                let mut input = child.stdin.take().context(crate::i18n::text("msg.71fa6c1b3d0a0707"))?;
                let mut output = child.stdout.take().context(crate::i18n::text("msg.67d515342f639d95"))?;
                let mut errors = child.stderr.take().context(crate::i18n::text("msg.13c932763ce39bf6"))?;
                let mut peer = tokio::net::TcpStream::from_std(relay)?;
                let log = diagnostics.clone();
                let mut logger = tokio::spawn(async move {
                    let mut buffer = [0u8; 1024];
                    while let Ok(count) = errors.read(&mut buffer).await {
                        if count == 0 { break; }
                        if let Ok(mut log) = log.lock() {
                            log.extend(&buffer[..count]);
                            let excess = log.len().saturating_sub(4096);
                            log.drain(..excess);
                        }
                    }
                });
                let _ = ready.send(Ok(()));
                let outcome = {
                    let (mut reader, mut writer) = peer.split();
                    let upstream = async {
                        let result = tokio::io::copy(&mut reader, &mut input).await;
                        drop(input);
                        result
                    };
                    let downstream = async {
                        let result = tokio::io::copy(&mut output, &mut writer).await;
                        let _ = writer.shutdown().await;
                        result
                    };
                    tokio::select! {
                        result = async { tokio::try_join!(upstream, downstream) } => result.map(|_| ()).context(crate::i18n::text("msg.36f51f81813f7b6c")),
                        _ = cancelled => Ok(()),
                    }
                };
                let mut status = child.try_wait()?;
                if status.is_none() && !worker_flag.load(Ordering::Relaxed) {
                    if let Ok(Ok(exited)) =
                        tokio::time::timeout(Duration::from_millis(400), child.wait()).await
                    {
                        status = Some(exited);
                    }
                }
                if status.is_none() {
                    let _ = tokio::time::timeout(Duration::from_secs(2), child.kill()).await;
                    if let Ok(Ok(exited)) =
                        tokio::time::timeout(Duration::from_millis(200), child.wait()).await
                    {
                        status = Some(exited);
                    }
                }
                let _ = tokio::time::timeout(Duration::from_millis(200), &mut logger).await;
                logger.abort();
                outcome?;
                if let Some(status) = status {
                    if !status.success() {
                        bail!(crate::tr_format!("msg.f592cad7a66e8ae6", status = status));
                    }
                } else if !worker_flag.load(Ordering::Relaxed) {
                    let has_stderr = diagnostics.lock().map(|log| !log.is_empty()).unwrap_or(false);
                    if has_stderr {
                        bail!(crate::i18n::text("msg.36f51f81813f7b6c"));
                    }
                }
                Ok(())
            });
            if let Err(error) = result {
                let _ = ready.try_send(Err(format!("{error:#}")));
                if !worker_flag.load(Ordering::Relaxed) {
                    let bytes: Vec<u8> = diagnostics.lock().map(|log| log.iter().copied().collect()).unwrap_or_default();
                    let tail = String::from_utf8_lossy(&bytes);
                    let _ = events.send(crate::sftp::Event::Notice(crate::tr_format!("msg.d98bc7eeab9f496e", tail.trim(), error = error)));
                }
            }
        })?;
        let bridge = Self {
            cancel: flag,
            stop: Some(cancel),
            socket,
            worker: Some(worker),
        };
        loop {
            if stop.load(Ordering::Relaxed) {
                bail!(crate::i18n::text("msg.efdfb28539c04e04"));
            }
            match started.recv_timeout(Duration::from_millis(50)) {
                Ok(Ok(())) => return Ok((client, bridge)),
                Ok(Err(error)) => bail!(error),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    bail!(crate::i18n::text("msg.3c044ffd29ce50a4"))
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        let _ = self.socket.shutdown(Shutdown::Both);
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
