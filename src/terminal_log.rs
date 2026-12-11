use anyhow::{Context, Result};
use eframe::egui;
use std::{
    fs::OpenOptions,
    io::{BufWriter, Write},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

enum Event {
    Opened(PathBuf),
    Saved(PathBuf),
    Failed(anyhow::Error),
}

#[derive(Debug)]
struct LogContext(&'static str);
impl std::fmt::Display for LogContext {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(crate::i18n::text(self.0))
    }
}
impl std::error::Error for LogContext {}

struct Worker {
    sender: Option<SyncSender<String>>,
    events: Receiver<Event>,
    truncated: Arc<AtomicBool>,
    thread: thread::JoinHandle<()>,
}

#[derive(Default)]
enum LogError {
    #[default]
    Empty,
    Phrase(&'static str),
    Spawn(String),
    External(anyhow::Error),
}
impl LogError {
    fn clear(&mut self) {
        *self = Self::Empty;
    }
    fn display(&self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Phrase(key) => crate::i18n::text(key).to_owned(),
            Self::Spawn(error) => crate::tr_format!("msg.ad5bc780a5ac0ba5", error = error),
            Self::External(error) => format!("{error:#}"),
        }
    }
}

#[derive(Default)]
pub struct Log {
    picker: Option<(crate::file_picker_broker::Ticket, egui::Context)>,
    worker: Option<Worker>,
    sync_frequently: bool,
    path: Option<PathBuf>,
    error: LogError,
}

enum Destination {
    Picked(crate::file_picker::Selection),
    Append(PathBuf),
}

impl Log {
    pub fn is_active(&self) -> bool {
        self.worker.is_some()
    }

    fn start(
        &mut self,
        ui: &egui::Ui,
        broker: Option<&mut crate::file_picker_broker::Broker>,
        terminal_id: u64,
    ) {
        if self.worker.is_some() || self.picker.is_some() {
            return;
        }
        let viewport = ui.ctx().viewport_id();
        let (Some(owner), Some(broker)) = (
            crate::ui_dialogs::owner_identity(ui.ctx(), viewport),
            broker,
        ) else {
            self.error = LogError::Phrase("msg.cc993a7d4be5ccd4");
            return;
        };
        broker.activate_owner(owner);
        let request = crate::file_picker::Request {
            id: egui::Id::new(("terminal-log-picker", terminal_id)),
            owner: viewport,
            title: Some("msg.7796ad0ff1881c61"),
            mode: crate::file_picker::Mode::SaveFile,
            directory: directories::BaseDirs::new()
                .map(|dirs| dirs.home_dir().to_path_buf())
                .unwrap_or_default(),
            suggested_name: "codebase-terminal.log".into(),
            filters: vec![crate::file_picker::Filter {
                label: "msg.97c459a6bb7c9174",
                extensions: vec!["log".into(), "txt".into()],
            }],
        };
        let ticket = match broker.client().submit(request, owner) {
            Ok(ticket) => ticket,
            Err(_) => {
                self.error = LogError::Phrase("msg.cc993a7d4be5ccd4");
                return;
            }
        };
        self.error.clear();
        self.picker = Some((ticket, ui.ctx().clone()));
    }

    fn open(&mut self, selection: crate::file_picker::Selection, ctx: egui::Context) {
        self.open_destination(Destination::Picked(selection), Some(ctx));
    }

    pub fn start_profile_log(&mut self, path: PathBuf) {
        if self.worker.is_none() {
            self.open_destination(Destination::Append(path), None);
        }
    }

    fn open_destination(&mut self, destination: Destination, ctx: Option<egui::Context>) {
        self.path = None;
        let (sender, input) = mpsc::sync_channel(128);
        let (output, events) = mpsc::channel();
        let sync_frequently = self.sync_frequently;
        let truncated = Arc::new(AtomicBool::new(false));
        let worker_truncated = truncated.clone();
        match thread::Builder::new()
            .name("codebase-terminal-log".into())
            .spawn(move || {
                let repaint = || {
                    if let Some(ctx) = &ctx {
                        ctx.request_repaint();
                    }
                };
                let outcome = write_destination(
                    input,
                    &output,
                    sync_frequently,
                    destination,
                    worker_truncated,
                    repaint,
                )
                .unwrap_or_else(Event::Failed);
                let _ = output.send(outcome);
                repaint();
            }) {
            Ok(thread) => {
                self.worker = Some(Worker {
                    sender: Some(sender),
                    events,
                    truncated,
                    thread,
                })
            }
            Err(error) => self.error = LogError::Spawn(error.to_string()),
        }
    }

    pub fn poll(&mut self) {
        if let Some(reply) = self.picker.as_ref().and_then(|(ticket, _)| ticket.try_take()) {
            if let Some((_, ctx)) = self.picker.take() {
                match reply {
                    crate::file_picker_broker::Reply::Selected(selection) => {
                        self.open(selection, ctx)
                    }
                    crate::file_picker_broker::Reply::Cancelled => {}
                    crate::file_picker_broker::Reply::Failed(error) => {
                        self.error = LogError::External(error.into());
                    }
                }
            }
        }
        while let Some(worker) = &self.worker {
            match worker.events.try_recv() {
                Ok(Event::Opened(path)) => {
                    self.path = Some(path);
                }
                Ok(Event::Saved(path)) => {
                    self.worker = None;
                    self.path = Some(path);
                }
                Ok(Event::Failed(error)) => {
                    self.worker = None;
                    self.error = LogError::External(error);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.worker = None;
                    self.error = LogError::Phrase("msg.ef64077e2e8be1da");
                }
            }
        }
    }

    pub fn feed(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let Some(sender) = self
            .worker
            .as_ref()
            .and_then(|worker| worker.sender.as_ref())
        else {
            return;
        };
        match sender.try_send(text.to_owned()) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                if let Some(worker) = &self.worker {
                    worker.truncated.store(true, Ordering::Release);
                }
                self.error = LogError::Phrase("msg.d161e6203e5ed8d3");
                self.stop();
            }
            Err(TrySendError::Disconnected(_)) => {
                self.error = LogError::Phrase("msg.ef64077e2e8be1da");
                self.stop();
            }
        }
    }

    pub fn stop(&mut self) {
        if let Some(worker) = &mut self.worker {
            worker.sender = None;
        }
    }

    pub fn take_for_tab_close(&mut self) -> Option<Self> {
        self.picker = None;
        self.worker.as_ref()?;
        self.stop();
        Some(std::mem::take(self))
    }

    pub fn poll_closed(&mut self) -> Option<String> {
        self.poll();
        self.worker.is_none().then(|| self.error.display())
    }

    pub fn notify(&self, ui: &mut egui::Ui) {
        crate::ui_widgets::error_notification(ui, self.error.display());
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        ended: bool,
        broker: Option<&mut crate::file_picker_broker::Broker>,
        terminal_id: u64,
    ) {
        if self.worker.as_ref().is_some_and(|worker| worker.sender.is_some()) {
            if ui
                .small_button(crate::i18n::text("msg.22b0484564a37bd9"))
                .clicked()
            {
                self.stop();
            }
        } else if self.worker.is_some() || self.picker.is_some() {
            ui.spinner();
        } else {
            if ui
                .add_enabled(
                    !ended,
                    egui::Button::new(crate::i18n::text("msg.7caa89e2f7e06dfd")),
                )
                .clicked()
            {
                self.start(ui, broker, terminal_id);
                ui.close_menu();
                return;
            }
            ui.add_enabled_ui(!ended, |ui| {
                ui.menu_button(crate::i18n::text("msg.97c459a6bb7c9174"), |ui| {
                    ui.checkbox(
                        &mut self.sync_frequently,
                        crate::i18n::text("msg.2f3b97163afe337d"),
                    )
                    .on_hover_text(crate::i18n::text("msg.6b6ff73f4bef9fb9"));
                });
            });
        }
        if let Some(path) = &self.path {
            let name = path
                .file_name()
                .unwrap_or_else(|| path.as_os_str())
                .to_string_lossy();
            ui.small(name.as_ref())
                .on_hover_text(path.display().to_string());
        }
    }
}

impl Drop for Log {
    fn drop(&mut self) {
        self.stop();
        let _ = self.worker.take();
    }
}



fn write_destination(
    input: Receiver<String>,
    output: &mpsc::Sender<Event>,
    sync_frequently: bool,
    destination: Destination,
    truncated: Arc<AtomicBool>,
    repaint: impl FnOnce(),
) -> Result<Event> {
    let (path, overwrite, append) = match destination {
        Destination::Picked(selection) => (
            selection.paths.into_iter().next().context(LogContext("msg.a943a14641c3f82b"))?,
            selection.overwrite_confirmed,
            false,
        ),
        Destination::Append(path) => (path, false, true),
    };
    let path = crate::transfer_stage::local_destination(&path)?;
    #[cfg(windows)]
    let _directory_guards = crate::file_ops::guard_destination(
        path.parent().context(LogContext("msg.19d11a1a74494250"))?,
    )?;
    let mut options = OpenOptions::new();
    crate::export_file::validate(&path)?;
    options.write(true);
    if append {
        options.append(true).create(true);
    } else if overwrite {
        options.create(true);
    } else {
        options.create_new(true);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0).custom_flags(0x00200000);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = options
        .open(&path)
        .context(LogContext("msg.5cd6937e350cf867"))?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || crate::sftp::local_link(&metadata) {
        anyhow::bail!(crate::i18n::text("msg.e4d6890c68281c3b"));
    }
    if overwrite {
        file.set_len(0)?;
    }
    let mut file = BufWriter::new(file);
    output.send(Event::Opened(path.clone()))?;
    repaint();
    let mut parser = vte::Parser::new();
    let mut text = Plain::default();
    let mut redactor = crate::ai_security::OutputRedactor::default();
    let mut discard_line = false;
    let interval = Duration::from_millis(250);
    let mut flushed = Instant::now();
    let mut dirty = false;
    loop {
        match input.recv_timeout(interval.saturating_sub(flushed.elapsed())) {
            Ok(chunk) => {
                parser.advance(&mut text, chunk.as_bytes());
                if !text.buffer.is_empty() {
                    if append {
                        write_profile_lines(&mut file, &mut text.buffer, &mut redactor, &mut discard_line, false)?;
                    } else {
                        file.write_all(text.buffer.as_bytes())?;
                        text.buffer.clear();
                    }
                    dirty = true;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        if flushed.elapsed() >= interval {
            if dirty {
                file.flush().context(LogContext("msg.f53a37d0e9dd52ba"))?;
                if sync_frequently {
                    file.get_ref()
                        .sync_data()
                        .context(LogContext("msg.b3179426c31b84f1"))?;
                }
                dirty = false;
            }
            flushed = Instant::now();
        }
    }
    text.finish_cr();
    if append {
        write_profile_lines(&mut file, &mut text.buffer, &mut redactor, &mut discard_line, true)?;
    } else {
        file.write_all(text.buffer.as_bytes())?;
    }
    file.flush()?;
    file.get_ref().sync_all()?;
    if !append && !truncated.load(Ordering::Acquire) {
        crate::export_file::success();
    }
    Ok(Event::Saved(path))
}

fn write_profile_lines(
    file: &mut impl Write,
    buffer: &mut String,
    redactor: &mut crate::ai_security::OutputRedactor,
    discard_line: &mut bool,
    finished: bool,
) -> Result<()> {
    let complete = if finished {
        buffer.len()
    } else {
        buffer.rfind('\n').map_or(0, |end| end + 1)
    };
    for line in buffer[..complete].split_inclusive('\n') {
        let rendered = zeroize::Zeroizing::new(redactor.redact_output_line(line));
        if !*discard_line {
            file.write_all(rendered.as_bytes())?;
        }
        *discard_line = false;
    }
    let remainder = buffer.split_off(complete);
    zeroize::Zeroize::zeroize(buffer);
    *buffer = remainder;
    if buffer.len() > 64 * 1024 {
        drop(zeroize::Zeroizing::new(redactor.redact_output_line(buffer)));
        zeroize::Zeroize::zeroize(buffer);
        *discard_line = true;
    }
    Ok(())
}

#[derive(Default)]
struct Plain {
    buffer: String,
    pending_cr: bool,
}

impl Plain {
    fn finish_cr(&mut self) {
        if self.pending_cr {
            self.buffer.push('\n');
            self.pending_cr = false;
        }
    }
}

impl vte::Perform for Plain {
    fn print(&mut self, character: char) {
        self.finish_cr();
        if !character.is_control() {
            self.buffer.push(character);
        }
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\r' => {
                self.finish_cr();
                self.pending_cr = true;
            }
            b'\n' => {
                self.pending_cr = false;
                self.buffer.push('\n');
            }
            b'\t' => {
                self.finish_cr();
                self.buffer.push('\t');
            }
            _ => {}
        }
    }
}


