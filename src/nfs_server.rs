#![cfg_attr(not(test), allow(dead_code))]

use anyhow::{ensure, Context, Result};
use eframe::egui;
use nfsserve::tcp::{NFSTcp, NFSTcpListener};
use std::{
    io,
    net::{Ipv4Addr, SocketAddr},
    path::Path,
    sync::{mpsc, Arc},
    thread::{self, JoinHandle},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{OwnedSemaphorePermit, Semaphore},
};

const MAX_CLIENTS: usize = 12;
const MAX_RPC_MESSAGE_BYTES: usize = 4 * 1024 * 1024;
const MAX_FRAGMENTS_PER_RECORD: usize = 256;
const CLIENT_IDLE_TIMEOUT: Duration = Duration::from_secs(120);
const RECORD_READ_TIMEOUT: Duration = Duration::from_secs(30);
const BACKEND_IO_TIMEOUT: Duration = Duration::from_secs(30);
const READ_CHUNK_BYTES: usize = 16 * 1024;

enum RecordRead {
    Message(Vec<u8>),
    Eof,
    Rejected,
}

fn is_transient_accept_error(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::Interrupted
            | io::ErrorKind::WouldBlock
    )
}

async fn read_bounded_rpc_record<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut R,
    idle_timeout: Duration,
    record_timeout: Duration,
) -> io::Result<RecordRead> {
    let mut message = Vec::new();
    let mut fragments = 0usize;
    let mut first = true;
    let mut chunk = [0u8; READ_CHUNK_BYTES];
    loop {
        let timeout = if first { idle_timeout } else { record_timeout };
        let mut header = [0u8; 4];
        match tokio::time::timeout(timeout, reader.read_exact(&mut header)).await {
            Ok(Ok(_)) => {}
            Ok(Err(error)) if first && error.kind() == io::ErrorKind::UnexpectedEof => {
                return Ok(RecordRead::Eof);
            }
            Ok(Err(error)) => return Err(error),
            Err(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "RPC record read timed out",
                ));
            }
        }
        first = false;
        fragments += 1;
        if fragments > MAX_FRAGMENTS_PER_RECORD {
            return Ok(RecordRead::Rejected);
        }
        let marker = u32::from_be_bytes(header);
        let is_last = (marker & 0x8000_0000) != 0;
        let length = (marker & 0x7fff_ffff) as usize;
        if length > MAX_RPC_MESSAGE_BYTES {
            return Ok(RecordRead::Rejected);
        }
        let Some(next_total) = message.len().checked_add(length) else {
            return Ok(RecordRead::Rejected);
        };
        if next_total > MAX_RPC_MESSAGE_BYTES {
            return Ok(RecordRead::Rejected);
        }
        let mut remaining = length;
        let deadline = tokio::time::Instant::now() + record_timeout;
        while remaining > 0 {
            let want = remaining.min(chunk.len());
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "RPC fragment body timed out",
                ));
            }
            let read_len = match tokio::time::timeout(
                deadline - now,
                reader.read(&mut chunk[..want]),
            )
            .await
            {
                Ok(Ok(0)) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "truncated RPC fragment",
                    ));
                }
                Ok(Ok(n)) => n,
                Ok(Err(error)) => return Err(error),
                Err(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "RPC fragment body timed out",
                    ));
                }
            };
            message.extend_from_slice(&chunk[..read_len]);
            remaining -= read_len;
        }
        if is_last {
            return Ok(RecordRead::Message(message));
        }
    }
}

async fn proxy_client(
    client: TcpStream,
    backend_addr: SocketAddr,
    _permit: OwnedSemaphorePermit,
) -> io::Result<()> {
    let _ = client.set_nodelay(true);
    let backend = match tokio::time::timeout(
        Duration::from_secs(5),
        TcpStream::connect(backend_addr),
    )
    .await
    {
        Ok(Ok(stream)) => stream,
        Ok(Err(error)) => return Err(error),
        Err(_) => {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "backend connect timed out",
            ));
        }
    };
    let _ = backend.set_nodelay(true);

    let (mut client_read, mut client_write) = client.into_split();
    let (mut backend_read, mut backend_write) = backend.into_split();

    let client_to_backend = async {
        loop {
            match read_bounded_rpc_record(
                &mut client_read,
                CLIENT_IDLE_TIMEOUT,
                RECORD_READ_TIMEOUT,
            )
            .await?
            {
                RecordRead::Message(message) => {
                    let header = (0x8000_0000u32 | (message.len() as u32)).to_be_bytes();
                    match tokio::time::timeout(BACKEND_IO_TIMEOUT, async {
                        backend_write.write_all(&header).await?;
                        backend_write.write_all(&message).await
                    })
                    .await
                    {
                        Ok(Ok(())) => {}
                        Ok(Err(error)) => return Err(error),
                        Err(_) => {
                            return Err(io::Error::new(
                                io::ErrorKind::TimedOut,
                                "backend write timed out",
                            ));
                        }
                    }
                }
                RecordRead::Eof | RecordRead::Rejected => return Ok(()),
            }
        }
    };

    let backend_to_client = async {
        let mut buf = [0u8; READ_CHUNK_BYTES];
        loop {
            let n = backend_read.read(&mut buf).await?;
            if n == 0 {
                return Ok(());
            }
            match tokio::time::timeout(BACKEND_IO_TIMEOUT, client_write.write_all(&buf[..n])).await
            {
                Ok(Ok(())) => {}
                Ok(Err(error)) => return Err(error),
                Err(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "client write timed out",
                    ));
                }
            }
        }
    };

    tokio::select! {
        res = client_to_backend => res,
        res = backend_to_client => res,
    }
}

async fn serve_filtered(public_listener: TcpListener, backend_addr: SocketAddr) -> io::Result<()> {
    let permits = Arc::new(Semaphore::new(MAX_CLIENTS));
    loop {
        let (client, _) = match public_listener.accept().await {
            Ok(pair) => pair,
            Err(error) if is_transient_accept_error(&error) => continue,
            Err(error) => return Err(error),
        };
        let Ok(permit) = permits.clone().try_acquire_owned() else {
            drop(client);
            continue;
        };
        tokio::spawn(async move {
            let _ = proxy_client(client, backend_addr, permit).await;
        });
    }
}

#[derive(Debug)]
struct NfsPhrase(&'static str);
impl std::fmt::Display for NfsPhrase {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(crate::i18n::text(self.0))
    }
}
impl std::error::Error for NfsPhrase {}

pub struct Server {
    pub address: SocketAddr,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    worker: Option<JoinHandle<Result<()>>>,
    ready: mpsc::Receiver<SocketAddr>,
    listening: bool,
}

impl Server {
    fn start(
        address: SocketAddr,
        root: &Path,
        writable: bool,
        lifetime: Duration,
    ) -> Result<Self> {
        Self::start_authorized(address, root, writable, lifetime, None)
    }

    pub(crate) fn start_authorized(
        address: SocketAddr,
        root: &Path,
        writable: bool,
        lifetime: Duration,
        permit: Option<crate::server_exposure::Permit>,
    ) -> Result<Self> {
        ensure!(
            crate::enterprise_policy::current().allow_local_servers,
            NfsPhrase("msg.596ebff47c93b467")
        );
        crate::server_exposure::require("NFSv3", address, permit)?;
        ensure!(root.is_absolute(), NfsPhrase("msg.128db5be50f6c63a"));
        let root = root.to_path_buf();
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let (ready, started) = mpsc::sync_channel(1);
        let worker =
            thread::Builder::new()
                .name("codebase-nfs".into())
                .spawn(move || {
                    let result =
                        (|| -> Result<()> {
                            let filesystem = crate::nfs_fs::FileSystem::new(&root, writable)
                                .context(NfsPhrase("msg.2c7c7876b0819936"))?;
                            let runtime = tokio::runtime::Builder::new_multi_thread()
                                .worker_threads(2)
                                .enable_all()
                                .build()?;
                            runtime.block_on(async {
                                let public_listener = TcpListener::bind(address).await?;
                                let bound_address = public_listener.local_addr()?;
                                let backend_listener =
                                    NFSTcpListener::bind("127.0.0.1:0", filesystem).await?;
                                let backend_addr = SocketAddr::from((
                                    Ipv4Addr::LOCALHOST,
                                    backend_listener.get_listen_port(),
                                ));
                                if ready.send(bound_address).is_err() {
                                    return Ok(());
                                }
                                tokio::select! {
                                    result = backend_listener.handle_forever() => {
                                        result.context(NfsPhrase("msg.3b438aa47bd2f096"))
                                    }
                                    result = serve_filtered(public_listener, backend_addr) => {
                                        result.context(NfsPhrase("msg.3b438aa47bd2f096"))
                                    }
                                    _ = stopped => Ok(()),
                                    _ = tokio::time::sleep(lifetime) => Ok(()),
                                }
                            })
                        })();
                    result
                })?;
        Ok(Self {
            address,
            stop: Some(stop),
            worker: Some(worker),
            ready: started,
            listening: false,
        })
    }

    fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
    fn finished(&self) -> bool {
        self.worker.as_ref().is_none_or(JoinHandle::is_finished)
    }
    fn result(&mut self) -> Result<()> {
        match self.worker.take() {
            Some(worker) => worker
                .join()
                .map_err(|_| anyhow::anyhow!(NfsPhrase("msg.1b80c9423451e431")))?,
            None => Ok(()),
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

pub struct Settings {
    exposure: crate::server_exposure::Consent,
    address: String,
    root: String,
    writable: bool,
    minutes: u16,
    server: Option<Server>,
    status: &'static str,
    error: Option<(anyhow::Error, bool)>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            exposure: Default::default(),
            address: "127.0.0.1:12049".into(),
            root: String::new(),
            writable: false,
            minutes: 60,
            server: None,
            status: "msg.39e74d43c11a72f1",
            error: None,
        }
    }
}

impl Settings {
    pub fn poll(&mut self) {
        if let Some(server) = &mut self.server {
            if !server.listening {
                match server.ready.try_recv() {
                    Ok(address) => {
                        server.address = address;
                        server.listening = true;
                        self.status = "msg.f7ff8ef4e8c5d980";
                    }
                    Err(_) => {}
                }
            }
        }
        if self.server.as_ref().is_some_and(Server::finished) {
            if let Some(mut server) = self.server.take() {
                self.status = "msg.d5f89e548d0fccf9";
                if let Err(error) = server.result() {
                    self.error = Some((error, false));
                }
            }
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui) {
        ui.heading("NFSv3");
        ui.small(crate::i18n::text("msg.aeef02e53ab2be66"));
        ui.add_enabled_ui(self.server.is_none(), |ui| {
            ui.label(crate::i18n::text("msg.561a5566c1abaa6a"));
            crate::ui_widgets::pasteable_singleline_with_id(
                ui,
                ui.next_auto_id(),
                egui::TextEdit::singleline(&mut self.root).desired_width(f32::INFINITY),
            );
            ui.horizontal_wrapped(|ui| {
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.cb45fcdc8127571d"));
                crate::ui_widgets::pasteable_singleline_with_id(
                    ui,
                    ui.next_auto_id(),
                    egui::TextEdit::singleline(&mut self.address),
                );
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.9b73536613e9aea0"));
                ui.add(egui::DragValue::new(&mut self.minutes).range(1..=1440));
            });
            ui.checkbox(
                &mut self.writable,
                crate::i18n::text("msg.8c59fac63364e4ea"),
            );
            self.exposure.show(ui, "NFSv3", &self.address, true);
            crate::ui_widgets::right_actions(ui, |ui| {
                if ui
                    .add_enabled(
                        crate::enterprise_policy::current().allow_local_servers
                            && Path::new(&self.root).is_absolute()
                            && self.address.trim().parse::<SocketAddr>().is_ok(),
                        egui::Button::new(crate::i18n::text("msg.d802f65b46035ec4")),
                    )
                    .clicked()
                {
                    self.error = None;
                    let result = (|| -> Result<Server> {
                        let address: SocketAddr = self
                            .address
                            .trim()
                            .parse()
                            .context(NfsPhrase("msg.60842262e5b9a6e3"))?;
                        Server::start_authorized(
                            address,
                            Path::new(&self.root),
                            self.writable,
                            Duration::from_secs(u64::from(self.minutes) * 60),
                            self.exposure.permit(address),
                        )
                    })();
                    match result {
                        Ok(server) => {
                            self.server = Some(server);
                            self.status = "msg.9758181eb436e0ac";
                        }
                        Err(error) => self.error = Some((error, true)),
                    }
                }
            });
        });
        if let Some(server) = &mut self.server {
            if server.listening {
                ui.monospace(format!("{}:/", server.address));
                let host = if server.address.ip().is_unspecified() {
                    crate::i18n::text("msg.d0d42164822ec09e").to_owned()
                } else if server.address.is_ipv6() {
                    format!("[{}]", server.address.ip())
                } else {
                    server.address.ip().to_string()
                };
                let port = server.address.port();
                let mode = if self.writable { "rw" } else { "ro" };
                let command = format!("sudo mount -t nfs -o vers=3,proto=tcp,mountproto=tcp,port={port},mountport={port},nolock,{mode} {host}:/ /mnt/codebase");
                if ui
                    .button(crate::i18n::text("msg.abf2772b61df8656"))
                    .clicked()
                {
                    ui.ctx().copy_text(command);
                }
                ui.small(crate::i18n::text("msg.ed333b7720c546d4"));
                #[cfg(windows)]
                ui.small(crate::i18n::text("msg.f9a3941a6ec34b40"));
            }
            crate::ui_widgets::right_actions(ui, |ui| {
                if ui
                    .button(crate::i18n::text("msg.9f444bf943a72e52"))
                    .clicked()
                {
                    server.stop();
                    self.status = "msg.5278f65bf45ffe64";
                }
            });
        }
        ui.label(crate::i18n::text(self.status));
        let error = self
            .error
            .as_ref()
            .map_or_else(String::new, |(error, startup)| {
                if *startup {
                    crate::tr_format!("msg.038b671219ef4e0f", error = error)
                } else {
                    format!("{error:#}")
                }
            });
        crate::ui_widgets::error_notification(ui, error);
    }
}


