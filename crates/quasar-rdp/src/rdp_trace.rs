use ironrdp_client::rdp::RdpOutputEvent;
use std::{
    fs::{File, OpenOptions},
    io::{self, LineWriter, Write},
    path::PathBuf,
    sync::{Arc, Mutex, atomic::{AtomicU64, Ordering}},
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use tracing::{span, Dispatch, Event, Metadata, Subscriber};

pub(crate) struct Session {
    path: PathBuf,
    dispatch: Dispatch,
    output: Arc<Mutex<LineWriter<File>>>,
}

impl Session {
    pub(crate) fn start(directory: PathBuf) -> io::Result<Self> {
        std::fs::create_dir_all(&directory)?;
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        static NEXT_TRACE: AtomicU64 = AtomicU64::new(0);
        let ordinal = NEXT_TRACE.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!(
            "rdp-{}-{}-{ordinal}.txt",
            std::process::id(),
            stamp.as_nanos()
        ));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        writeln!(
            file,
            "QUASAR RDP trace. Start (Unix UTC): {}.\nTimes below are elapsed seconds.",
            stamp.as_secs()
        )?;
        let output = Arc::new(Mutex::new(LineWriter::new(file)));
        let dispatch = Dispatch::new(Trace {
            output: output.clone(),
            start: Instant::now(),
        });
        Ok(Self { path, dispatch, output })
    }

    pub(crate) fn dispatch(&self) -> &Dispatch {
        &self.dispatch
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let flushed = self.output
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .flush()
            .is_ok();
        if !flushed {
            return;
        }
        #[cfg(all(windows, not(any(test, feature = "test-support"))))]
        {
            let mut directory = [0u16; 260];
            let length = unsafe {
                windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW(
                    directory.as_mut_ptr(), directory.len() as u32,
                )
            } as usize;
            if (1..directory.len()).contains(&length) {
                use std::os::windows::ffi::OsStringExt;
                let system = std::ffi::OsString::from_wide(&directory[..length]);
                let notepad = PathBuf::from(system).join("notepad.exe");
                if notepad.is_file() {
                    let _ = std::process::Command::new(notepad).arg(&self.path).spawn();
                }
            }
        }
        #[cfg(all(target_os = "linux", not(any(test, feature = "test-support"))))]
        {
            let _ = open::that_detached(&self.path);
        }
        #[cfg(any(not(any(windows, target_os = "linux")), test, feature = "test-support"))]
        let _ = &self.path;
    }
}

struct Trace {
    output: Arc<Mutex<LineWriter<File>>>,
    start: Instant,
}

impl Subscriber for Trace {
    fn enabled(&self, meta: &Metadata<'_>) -> bool {
        let target = meta.target();
        meta.is_event()
            && (target.starts_with("ironrdp_") || target == "quasar_rdp_trace")
            && ![
                "graphics",
                "egfx",
                "rdpgfx",
                "::rfx",
                "rdpsnd",
                "rdpecam",
                "audio",
                "video",
                "fast_path",
                "image",
                "bitmap",
                "::wire_frame",
            ]
            .iter()
            .any(|component| target.contains(component))
    }

    fn event(&self, event: &Event<'_>) {
        let meta = event.metadata();
        if !self.enabled(meta) {
            return;
        }
        let mut output = self
            .output
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = write!(
            output,
            "{:>11.6} {} {}:{}",
            self.start.elapsed().as_secs_f64(),
            meta.level(),
            meta.target(),
            meta.line().unwrap_or_default(),
        );
        if matches!(
            meta.target(),
            "quasar_rdp_trace" | "ironrdp_client::rdp::trace_metadata"
        ) {
            event.record(&mut Fields(&mut output));
        }
        let _ = writeln!(output);
    }

    fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
        span::Id::from_u64(1)
    }
    fn record(&self, _: &span::Id, _: &span::Record<'_>) {}
    fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}
    fn enter(&self, _: &span::Id) {}
    fn exit(&self, _: &span::Id) {}
}

struct Fields<'a>(&'a mut LineWriter<File>);

impl tracing::field::Visit for Fields<'_> {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        let _ = write!(self.0, " {}={value:?}", field.name());
    }
}

fn io_cause(error: &(dyn std::error::Error + 'static)) -> (Option<io::ErrorKind>, Option<i32>) {
    let mut cause = Some(error);
    while let Some(error) = cause {
        if let Some(io) = error.downcast_ref::<io::Error>() {
            return (Some(io.kind()), io.raw_os_error());
        }
        cause = error.source();
    }
    (None, None)
}

pub(crate) fn desktop_size(last: &mut Option<(u16, u16)>, width: u16, height: u16) {
    if *last != Some((width, height)) {
        *last = Some((width, height));
        tracing::info!(target: "quasar_rdp_trace", width, height, "Remote desktop size");
    }
}

pub(crate) fn protocol_event(event: &RdpOutputEvent, local_close_pending: bool) {
    match event {
        RdpOutputEvent::ConnectionStage(stage) => {
            tracing::debug!(target: "quasar_rdp_trace", ?stage, "Connection stage");
        }
        RdpOutputEvent::NegotiatedSecurity(security) => {
            tracing::debug!(target: "quasar_rdp_trace", ?security, "Negotiated security");
        }
        RdpOutputEvent::ConnectionFailure(error) => {
            let (kind, os_code) = io_cause(error);
            tracing::warn!(target: "quasar_rdp_trace", ?kind, ?os_code, reason = crate::rdp_transport::connection_failure_label(error), "Connection failure");
        }
        RdpOutputEvent::Terminated(reason) => {
            use ironrdp_client::rdp::GracefulDisconnectReason as Reason;
            match reason {
                Ok(Reason::ServerErrorInfo(info)) => {
                    tracing::warn!(target: "quasar_rdp_trace", ?info, "Server Error Info")
                }
                Ok(Reason::UserInitiated) => {
                    tracing::info!(target: "quasar_rdp_trace", "User disconnected")
                }
                Ok(Reason::ServerInitiated) => {
                    tracing::info!(target: "quasar_rdp_trace", "Server disconnected")
                }
                Ok(Reason::IdleTimeout) => {
                    tracing::warn!(target: "quasar_rdp_trace", "Idle timeout")
                }
                Ok(Reason::ReconnectRejected) => {
                    tracing::warn!(target: "quasar_rdp_trace", "Reconnect rejected")
                }
                Ok(_) => tracing::warn!(target: "quasar_rdp_trace", "Other disconnect reason"),
                Err(error) => {
                    let (kind, os_code) = io_cause(error);
                    if local_close_pending {
                        tracing::warn!(target: "quasar_rdp_trace", ?kind, ?os_code, "Transport error with local close pending");
                    } else {
                        tracing::warn!(target: "quasar_rdp_trace", ?kind, ?os_code, "Active session failed");
                    }
                }
            }
        }
        RdpOutputEvent::InputTransport(transport) => {
            tracing::info!(target: "quasar_rdp_trace", ?transport, "Input transport");
        }
        RdpOutputEvent::DisplayResizeSkipped {
            width,
            height,
            reason,
        } => {
            tracing::warn!(target: "quasar_rdp_trace", width, height, ?reason, "Desktop resize skipped");
        }
        RdpOutputEvent::DisplayResizeFallback(reason) => {
            tracing::warn!(target: "quasar_rdp_trace", ?reason, "Desktop resize requires reconnect");
        }
        RdpOutputEvent::Connected => tracing::info!(target: "quasar_rdp_trace", "Activated"),
        RdpOutputEvent::LoginComplete => {
            tracing::info!(target: "quasar_rdp_trace", "Login complete")
        }
        RdpOutputEvent::AutoReconnecting { .. } => {
            tracing::info!(target: "quasar_rdp_trace", "Automatic reconnect started")
        }
        RdpOutputEvent::AutoReconnected => {
            tracing::info!(target: "quasar_rdp_trace", "Automatic reconnect succeeded")
        }
        _ => {}
    }
}


