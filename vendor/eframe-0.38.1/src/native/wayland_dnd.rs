//! Wayland `wl_data_device` drag-and-drop bridge for `eframe` (`glow` on Linux).
//! Supports both incoming drops (e.g. from GNOME Files / Nautilus or Chrome)
//! and outgoing file drags (`text/uri-list` and `x-special/gnome-copied-files`).

use std::{
    collections::{HashMap, VecDeque},
    io::{Read as _, Write as _},
    os::fd::{AsFd as _, AsRawFd as _},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Condvar, Mutex,
    },
    time::{Duration, Instant},
};
#[cfg(test)]
use std::os::unix::net::UnixStream;

use wayland_backend::client::{Backend, ObjectId};
use wayland_client::{
    delegate_noop, event_created_child,
    globals::{registry_queue_init, GlobalListContents},
    protocol::{
        wl_data_device::{self, WlDataDevice},
        wl_data_device_manager::{DndAction, WlDataDeviceManager},
        wl_data_offer::{self, WlDataOffer},
        wl_data_source::{self, WlDataSource},
        wl_keyboard::{self, WlKeyboard},
        wl_pointer::{self, WlPointer},
        wl_registry::WlRegistry,
        wl_seat::{self, WlSeat},
        wl_surface::WlSurface,
    },
    Connection, Dispatch, EventQueue, Proxy as _, QueueHandle, WEnum,
};
use winit::{
    raw_window_handle::{HasDisplayHandle as _, RawDisplayHandle},
    window::Window,
};

/// Outcome of an outgoing Wayland drag session started from `eframe`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragOutcome {
    /// The drag was dropped back onto a surface belonging to this application.
    InternalDrop,
    /// An external application accepted the drop (`wl_data_source.dnd_drop_performed`).
    ExternalDropStarted,
    /// An external application finished receiving the drop (`dnd_finished` / `cancelled`).
    ExternalDropped,
    /// The drag was cancelled without a drop.
    Cancelled,
}

/// Request from the application to start an outgoing Wayland file drag.
pub struct OutgoingDrag {
    /// Set to `true` once the pointer leaves our app or an external target queries/requests data.
    pub prepare_requested: Arc<AtomicBool>,
    /// Receives the prepared local file paths (sent lazily on background worker).
    pub paths_rx: mpsc::Receiver<Vec<PathBuf>>,
    /// Reports the final outcome of the drag session.
    pub outcome_tx: mpsc::Sender<DragOutcome>,
    /// Context used to wake up the UI when drag state changes.
    pub ctx: egui::Context,
}

static WAYLAND_DND_AVAILABLE: AtomicBool = AtomicBool::new(false);
static PENDING_DRAG: Mutex<Option<OutgoingDrag>> = Mutex::new(None);

/// Returns `true` when the active `eframe` backend has a live Wayland `wl_data_device`.
pub fn is_available() -> bool {
    WAYLAND_DND_AVAILABLE.load(Ordering::Acquire)
}

/// Queues an outgoing Wayland drag to be started on the next event-loop poll.
pub fn request_drag(drag: OutgoingDrag) -> bool {
    if !is_available() {
        return false;
    }
    if let Ok(mut slot) = PENDING_DRAG.lock() {
        if let Some(previous) = slot.take() {
            let _ = previous.outcome_tx.send(DragOutcome::Cancelled);
        }
        *slot = Some(drag);
        return true;
    }
    false
}

/// Events forwarded from the Wayland DnD queue into `GlowWinitRunning`.
pub(super) enum UiEvent {
    HoverMove {
        surface_id: u32,
        x: f64,
        y: f64,
        external: bool,
    },
    HoverLeave {
        surface_id: u32,
    },
    ExternalDrop {
        surface_id: u32,
        x: f64,
        y: f64,
        paths: Vec<PathBuf>,
        rejected_hint: Option<String>,
    },
    SelfDrop {
        surface_id: u32,
        x: f64,
        y: f64,
    },
    ExternalDragEnded,
}

#[allow(unsafe_code)]
pub(super) fn surface_protocol_id(window: &Window) -> Option<u32> {
    use winit::raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
    let RawWindowHandle::Wayland(wayland) = window.window_handle().ok()?.as_raw() else {
        return None;
    };
    // SAFETY: `window` holds a live Winit Wayland surface proxy for the duration of this call.
    let id = unsafe {
        ObjectId::from_ptr(WlSurface::interface(), wayland.surface.as_ptr().cast())
    }
    .ok()?;
    Some(id.protocol_id())
}

struct ActiveOffer {
    offer: WlDataOffer,
    enter_serial: u32,
    surface_id: u32,
    x: f64,
    y: f64,
    mime: String,
    is_self: bool,
    dropped: bool,
}

const OWN_CLIPBOARD_MIME: &str = "application/x-qzartec-own-clipboard";

struct ActiveOutgoing {
    source: WlDataSource,
    prepare_requested: Arc<AtomicBool>,
    shared_paths: Arc<(Mutex<Option<Vec<PathBuf>>>, Condvar)>,
    outcome_tx: Option<mpsc::Sender<DragOutcome>>,
    ctx: egui::Context,
    dropped_externally: bool,
}

impl ActiveOutgoing {
    fn wake_waiters(&self) {
        let (lock, cvar) = &*self.shared_paths;
        if let Ok(mut guard) = lock.lock() {
            if guard.is_none() {
                *guard = Some(Vec::new());
                cvar.notify_all();
            }
        }
    }

    fn finish(&mut self, outcome: DragOutcome) {
        self.wake_waiters();
        if let Some(tx) = self.outcome_tx.take() {
            let _ = tx.send(outcome);
        }
        self.ctx.request_repaint();
    }
}

impl Drop for ActiveOutgoing {
    fn drop(&mut self) {
        self.wake_waiters();
    }
}

struct CompletedDrop {
    drop_id: u64,
    surface_id: u32,
    x: f64,
    y: f64,
    paths: Vec<PathBuf>,
    rejected_hint: Option<String>,
}

const MAX_UNDETERMINED_OFFERS: usize = 32;

struct UndeterminedOffers<K> {
    entries: VecDeque<(K, Vec<String>)>,
}

impl<K: PartialEq> UndeterminedOffers<K> {
    fn new() -> Self {
        Self {
            entries: VecDeque::new(),
        }
    }

    fn insert(&mut self, key: K, mimes: Vec<String>) {
        if let Some(pos) = self.entries.iter().position(|(existing, _)| existing == &key) {
            self.entries.remove(pos);
        }
        while self.entries.len() >= MAX_UNDETERMINED_OFFERS {
            self.entries.pop_front();
        }
        self.entries.push_back((key, mimes));
    }

    fn get_mut(&mut self, key: &K) -> Option<&mut Vec<String>> {
        self.entries
            .iter_mut()
            .find(|(existing, _)| existing == key)
            .map(|(_, mimes)| mimes)
    }

    fn remove(&mut self, key: &K) -> Option<Vec<String>> {
        let pos = self.entries.iter().position(|(existing, _)| existing == key)?;
        self.entries.remove(pos).map(|(_, mimes)| mimes)
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }
}

#[allow(unsafe_code)]
fn poll_fd_readable(fd: std::os::fd::RawFd, timeout_ms: i32) -> i32 {
    #[repr(C)]
    struct PollFd {
        fd: i32,
        events: i16,
        revents: i16,
    }
    const POLLIN: i16 = 0x0001;
    const POLLHUP: i16 = 0x0010;
    const POLLERR: i16 = 0x0008;
    unsafe extern "C" {
        fn poll(fds: *mut PollFd, nfds: u64, timeout: i32) -> i32;
    }
    let mut pfd = PollFd {
        fd,
        events: POLLIN,
        revents: 0,
    };
    let rc = unsafe { poll(&mut pfd, 1, timeout_ms) };
    if rc > 0 && (pfd.revents & (POLLIN | POLLHUP | POLLERR)) != 0 {
        1
    } else {
        rc
    }
}

#[allow(unsafe_code)]
fn fd_is_readable(fd: std::os::fd::RawFd) -> bool {
    poll_fd_readable(fd, 0) > 0
}

#[allow(unsafe_code)]
fn make_cloexec_pipe() -> Option<(std::fs::File, std::fs::File)> {
    use std::os::fd::FromRawFd as _;
    const O_CLOEXEC: i32 = 0o2000000;
    unsafe extern "C" {
        fn pipe2(fds: *mut i32, flags: i32) -> i32;
    }
    let mut fds = [-1i32; 2];
    if unsafe { pipe2(fds.as_mut_ptr(), O_CLOEXEC) } != 0 {
        return None;
    }
    unsafe {
        Some((
            std::fs::File::from_raw_fd(fds[0]),
            std::fs::File::from_raw_fd(fds[1]),
        ))
    }
}

fn read_fd_with_deadline(
    file: &mut std::fs::File,
    max_bytes: usize,
    total_timeout: Duration,
) -> Vec<u8> {
    let deadline = Instant::now() + total_timeout;
    let mut raw = Vec::new();
    let mut buf = [0u8; 8192];
    let fd = file.as_raw_fd();
    while raw.len() < max_bytes {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        if remaining.is_zero() {
            break;
        }
        let wait_ms = remaining.as_millis().min(i32::MAX as u128).max(1) as i32;
        let ready = poll_fd_readable(fd, wait_ms);
        if ready <= 0 {
            if ready < 0
                && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
            {
                continue;
            }
            break;
        }
        let limit = buf.len().min(max_bytes - raw.len());
        match file.read(&mut buf[..limit]) {
            Ok(0) => break,
            Ok(n) => raw.extend_from_slice(&buf[..n]),
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    raw
}

#[cfg(test)]
fn read_stream_with_deadline(
    stream: &mut UnixStream,
    max_bytes: usize,
    total_timeout: Duration,
) -> Vec<u8> {
    let deadline = Instant::now() + total_timeout;
    let mut raw = Vec::new();
    let mut buf = [0u8; 8192];
    while raw.len() < max_bytes {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        if remaining.is_zero() {
            break;
        }
        let _ = stream.set_read_timeout(Some(remaining));
        let limit = buf.len().min(max_bytes - raw.len());
        match stream.read(&mut buf[..limit]) {
            Ok(0) => break,
            Ok(n) => raw.extend_from_slice(&buf[..n]),
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    raw
}

struct DndState {
    qh: Option<QueueHandle<Self>>,
    manager: Option<WlDataDeviceManager>,
    seat: Option<WlSeat>,
    pointer: Option<WlPointer>,
    keyboard: Option<WlKeyboard>,
    data_device: Option<WlDataDevice>,
    pointer_surface: Option<WlSurface>,
    last_left_press: Option<(u32, WlSurface)>,
    latest_serial: u32,
    undetermined_offers: UndeterminedOffers<ObjectId>,
    active_offer: Option<ActiveOffer>,
    selection_offer: Option<(WlDataOffer, Vec<String>)>,
    finishing_offers: HashMap<u64, WlDataOffer>,
    next_drop_id: u64,
    outgoing: Option<ActiveOutgoing>,
    clipboard_source: Option<WlDataSource>,
    clipboard_text: String,
    ui_events: Vec<UiEvent>,
    completed_drops_tx: mpsc::Sender<CompletedDrop>,
    completed_drops_rx: mpsc::Receiver<CompletedDrop>,
    repaint_ctx: egui::Context,
}

impl DndState {
    fn new(repaint_ctx: egui::Context) -> Self {
        let (completed_drops_tx, completed_drops_rx) = mpsc::channel();
        Self {
            qh: None,
            manager: None,
            seat: None,
            pointer: None,
            keyboard: None,
            data_device: None,
            pointer_surface: None,
            last_left_press: None,
            latest_serial: 0,
            undetermined_offers: UndeterminedOffers::new(),
            active_offer: None,
            selection_offer: None,
            finishing_offers: HashMap::new(),
            next_drop_id: 1,
            outgoing: None,
            clipboard_source: None,
            clipboard_text: String::new(),
            ui_events: Vec::new(),
            completed_drops_tx,
            completed_drops_rx,
            repaint_ctx,
        }
    }

    fn ensure_data_device(&mut self) {
        if self.data_device.is_some() {
            return;
        }
        if let (Some(manager), Some(seat), Some(qh)) = (&self.manager, &self.seat, &self.qh) {
            let device = manager.get_data_device(seat, qh, ());
            self.data_device = Some(device);
            WAYLAND_DND_AVAILABLE.store(true, Ordering::Release);
        }
    }

    fn start_outgoing(&mut self, conn: &Connection, drag: OutgoingDrag) {
        let (Some(manager), Some(data_device), Some(qh), Some((serial, origin))) = (
            &self.manager,
            &self.data_device,
            &self.qh,
            &self.last_left_press,
        ) else {
            let _ = drag.outcome_tx.send(DragOutcome::Cancelled);
            return;
        };

        if !origin.is_alive() {
            self.last_left_press = None;
            let _ = drag.outcome_tx.send(DragOutcome::Cancelled);
            return;
        }

        if let Some(mut previous) = self.outgoing.take() {
            previous.finish(DragOutcome::Cancelled);
            previous.source.destroy();
        }

        let source = manager.create_data_source(qh, ());
        source.offer("text/uri-list".into());
        source.offer("x-special/gnome-copied-files".into());
        if source.version() >= 3 {
            source.set_actions(DndAction::Copy);
        }
        data_device.start_drag(Some(&source), origin, None, *serial);
        let _ = conn.flush();

        let shared_paths = Arc::new((Mutex::new(None), Condvar::new()));
        let relay_paths = Arc::clone(&shared_paths);
        let paths_rx = drag.paths_rx;
        std::thread::spawn(move || {
            let paths = paths_rx.recv().unwrap_or_default();
            let (lock, cvar) = &*relay_paths;
            if let Ok(mut guard) = lock.lock() {
                *guard = Some(paths);
                cvar.notify_all();
            }
        });

        self.outgoing = Some(ActiveOutgoing {
            source,
            prepare_requested: drag.prepare_requested,
            shared_paths,
            outcome_tx: Some(drag.outcome_tx),
            ctx: drag.ctx,
            dropped_externally: false,
        });
    }
}

pub(super) struct Dnd {
    connection: Connection,
    queue: EventQueue<DndState>,
    state: DndState,
    _root: Arc<Window>,
}

impl Dnd {
    pub(super) fn new(root: Arc<Window>, ctx: egui::Context) -> Option<Self> {
        let RawDisplayHandle::Wayland(display) = root.display_handle().ok()?.as_raw() else {
            return None;
        };
        // SAFETY: `root` is kept alive for the lifetime of `Dnd`, and `display.display`
        // is a valid `wl_display` pointer owned by Winit on the main thread.
        #[allow(unsafe_code)]
        let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
        let connection = Connection::from_backend(backend);
        let (globals, queue) = registry_queue_init::<DndState>(&connection).ok()?;
        let qh = queue.handle();
        let mut state = DndState::new(ctx);
        state.qh = Some(qh.clone());
        state.manager = globals.bind::<WlDataDeviceManager, _, _>(&qh, 1..=3, ()).ok();
        state.seat = globals.bind::<WlSeat, _, _>(&qh, 1..=9, ()).ok();
        state.ensure_data_device();

        let mut dnd = Self {
            connection,
            queue,
            state,
            _root: root,
        };
        let _ = dnd.queue.roundtrip(&mut dnd.state);
        dnd.state.ensure_data_device();
        Some(dnd)
    }

    pub(super) fn poll(&mut self) -> Vec<UiEvent> {
        let _ = self.connection.flush();
        for _ in 0..8 {
            let _ = self.queue.dispatch_pending(&mut self.state);
            let Some(guard) = self.queue.prepare_read() else {
                continue;
            };
            if fd_is_readable(guard.connection_fd().as_raw_fd()) {
                let _ = guard.read();
            } else {
                drop(guard);
                break;
            }
        }
        let _ = self.queue.dispatch_pending(&mut self.state);

        if let Ok(mut slot) = PENDING_DRAG.lock() {
            if let Some(drag) = slot.take() {
                self.state.start_outgoing(&self.connection, drag);
            }
        }

        let _ = self.connection.flush();
        let _ = self.queue.dispatch_pending(&mut self.state);
        let _ = self.connection.flush();

        while let Ok(done) = self.state.completed_drops_rx.try_recv() {
            if let Some(offer) = self.state.finishing_offers.remove(&done.drop_id) {
                if offer.version() >= 3 && !done.paths.is_empty() {
                    offer.finish();
                }
                offer.destroy();
                let _ = self.connection.flush();
            }
            if !done.paths.is_empty() || done.rejected_hint.is_some() {
                self.state.ui_events.push(UiEvent::ExternalDrop {
                    surface_id: done.surface_id,
                    x: done.x,
                    y: done.y,
                    paths: done.paths,
                    rejected_hint: done.rejected_hint,
                });
            }
        }

        std::mem::take(&mut self.state.ui_events)
    }

    pub(super) fn get_clipboard_text(&mut self) -> Option<String> {
        let _ = self.connection.flush();
        if let Some(guard) = self.queue.prepare_read() {
            if fd_is_readable(guard.connection_fd().as_raw_fd()) {
                let _ = guard.read();
            }
        }
        let _ = self.queue.dispatch_pending(&mut self.state);
        if self.state.clipboard_source.is_some() {
            return Some(self.state.clipboard_text.clone());
        }
        let (offer, mimes) = self.state.selection_offer.as_ref()?;
        let mime = choose_text_mime(mimes)?.to_owned();
        let (mut read_pipe, write_pipe) = make_cloexec_pipe()?;
        offer.receive(mime, write_pipe.as_fd());
        drop(write_pipe);
        let _ = self.connection.flush();
        let raw =
            read_fd_with_deadline(&mut read_pipe, 16 * 1024 * 1024, Duration::from_millis(500));
        Some(String::from_utf8_lossy(&raw).into_owned())
    }

    pub(super) fn set_clipboard_text(&mut self, text: String) {
        let _ = self.queue.dispatch_pending(&mut self.state);
        self.state.clipboard_text = text;
        let previous = self.state.clipboard_source.take();
        if self.state.latest_serial == 0 {
            if let Some(prev) = previous {
                prev.destroy();
                let _ = self.connection.flush();
            }
            return;
        }
        if let (Some(manager), Some(data_device), Some(qh)) = (
            &self.state.manager,
            &self.state.data_device,
            &self.state.qh,
        ) {
            let source = manager.create_data_source(qh, ());
            source.offer("text/plain;charset=utf-8".into());
            source.offer("UTF8_STRING".into());
            source.offer("text/plain".into());
            source.offer(OWN_CLIPBOARD_MIME.into());
            data_device.set_selection(Some(&source), self.state.latest_serial);
            self.state.clipboard_source = Some(source);
            if let Some(prev) = previous {
                prev.destroy();
            }
            let _ = self.connection.flush();
        } else if let Some(prev) = previous {
            prev.destroy();
            let _ = self.connection.flush();
        }
    }
}

impl egui_winit::clipboard::PlatformClipboard for Dnd {
    fn get(&mut self) -> Option<String> {
        self.get_clipboard_text()
    }

    fn set(&mut self, text: String) {
        self.set_clipboard_text(text);
    }
}

impl Drop for Dnd {
    fn drop(&mut self) {
        egui_winit::clipboard::set_platform_clipboard(None);
        WAYLAND_DND_AVAILABLE.store(false, Ordering::Release);
        if let Ok(mut slot) = PENDING_DRAG.lock() {
            if let Some(drag) = slot.take() {
                let _ = drag.outcome_tx.send(DragOutcome::Cancelled);
            }
        }
        if let Some(mut outgoing) = self.state.outgoing.take() {
            outgoing.finish(DragOutcome::Cancelled);
            outgoing.source.destroy();
        }
        if let Some(source) = self.state.clipboard_source.take() {
            source.destroy();
        }
        if let Some((offer, _)) = self.state.selection_offer.take() {
            offer.destroy();
        }
        if let Some(active) = self.state.active_offer.take() {
            active.offer.destroy();
        }
        for (_, offer) in self.state.finishing_offers.drain() {
            offer.destroy();
        }
        if let Some(keyboard) = self.state.keyboard.take() {
            if keyboard.version() >= 3 {
                keyboard.release();
            }
        }
        if let Some(pointer) = self.state.pointer.take() {
            if pointer.version() >= 3 {
                pointer.release();
            }
        }
        if let Some(device) = self.state.data_device.take() {
            if device.version() >= 2 {
                device.release();
            }
        }
        let _ = self.connection.flush();
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for DndState {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wayland_client::protocol::wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(DndState: ignore WlDataDeviceManager);

impl Dispatch<WlSeat, ()> for DndState {
    fn event(
        state: &mut Self,
        seat: &WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = event
        {
            if caps.contains(wl_seat::Capability::Pointer) && state.pointer.is_none() {
                state.pointer = Some(seat.get_pointer(qh, ()));
            }
            if caps.contains(wl_seat::Capability::Keyboard) && state.keyboard.is_none() {
                state.keyboard = Some(seat.get_keyboard(qh, ()));
            }
        }
    }
}

impl Dispatch<WlKeyboard, ()> for DndState {
    fn event(
        state: &mut Self,
        _: &WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Enter { serial, .. }
            | wl_keyboard::Event::Key { serial, .. }
            | wl_keyboard::Event::Modifiers { serial, .. } => {
                state.latest_serial = serial;
            }
            _ => {}
        }
    }
}

impl Dispatch<WlPointer, ()> for DndState {
    fn event(
        state: &mut Self,
        _: &WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Enter {
                serial, surface, ..
            } => {
                state.latest_serial = serial;
                state.pointer_surface = Some(surface);
            }
            wl_pointer::Event::Leave { surface, .. } => {
                if state.pointer_surface.as_ref() == Some(&surface) {
                    state.pointer_surface = None;
                }
            }
            wl_pointer::Event::Button {
                serial,
                button,
                state: button_state,
                ..
            } => {
                state.latest_serial = serial;
                if button == 0x110 && matches!(button_state, WEnum::Value(wl_pointer::ButtonState::Pressed)) {
                    if let Some(surface) = state.pointer_surface.clone() {
                        state.last_left_press = Some((serial, surface));
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WlDataDevice, ()> for DndState {
    event_created_child!(DndState, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, ())
    ]);

    fn event(
        state: &mut Self,
        _: &WlDataDevice,
        event: wl_data_device::Event,
        _: &(),
        conn: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_device::Event::DataOffer { id } => {
                state.undetermined_offers.insert(id.id(), Vec::new());
            }
            wl_data_device::Event::Selection { id } => {
                if let Some((previous, _)) = state.selection_offer.take() {
                    previous.destroy();
                }
                if let Some(offer) = id {
                    let mimes = state
                        .undetermined_offers
                        .remove(&offer.id())
                        .unwrap_or_default();
                    state.selection_offer = Some((offer, mimes));
                }
            }
            wl_data_device::Event::Enter {
                serial,
                surface,
                x,
                y,
                id,
            } => {
                if let Some(stale) = state.active_offer.take() {
                    if !stale.dropped {
                        stale.offer.destroy();
                    }
                }
                let Some(offer) = id else {
                    return;
                };
                let mimes = state
                    .undetermined_offers
                    .remove(&offer.id())
                    .unwrap_or_default();
                let is_self = state
                    .outgoing
                    .as_ref()
                    .is_some_and(|o| !o.dropped_externally);
                let chosen_mime = if is_self {
                    Some("text/uri-list".to_owned())
                } else {
                    choose_file_mime(&mimes)
                };

                if let Some(mime) = chosen_mime {
                    offer.accept(serial, Some(mime.clone()));
                    if offer.version() >= 3 {
                        offer.set_actions(DndAction::Copy | DndAction::Move, DndAction::Copy);
                    }
                    let surface_id = surface.id().protocol_id();
                    state.active_offer = Some(ActiveOffer {
                        offer,
                        enter_serial: serial,
                        surface_id,
                        x,
                        y,
                        mime,
                        is_self,
                        dropped: false,
                    });
                    state.ui_events.push(UiEvent::HoverMove {
                        surface_id,
                        x,
                        y,
                        external: !is_self,
                    });
                } else {
                    offer.accept(serial, None);
                    if offer.version() >= 3 {
                        offer.set_actions(DndAction::empty(), DndAction::empty());
                    }
                    offer.destroy();
                }
                let _ = conn.flush();
            }
            wl_data_device::Event::Motion { x, y, .. } => {
                if let Some(active) = &mut state.active_offer {
                    active.x = x;
                    active.y = y;
                    active.offer.accept(active.enter_serial, Some(active.mime.clone()));
                    let _ = conn.flush();
                    state.ui_events.push(UiEvent::HoverMove {
                        surface_id: active.surface_id,
                        x,
                        y,
                        external: !active.is_self,
                    });
                }
            }
            wl_data_device::Event::Leave => {
                if let Some(active) = state.active_offer.take() {
                    if !active.dropped {
                        active.offer.destroy();
                    }
                    if let Some(outgoing) = &state.outgoing {
                        outgoing.prepare_requested.store(true, Ordering::Release);
                        outgoing.ctx.request_repaint();
                    }
                    state.ui_events.push(UiEvent::HoverLeave {
                        surface_id: active.surface_id,
                    });
                }
            }
            wl_data_device::Event::Drop => {
                let Some(mut active) = state.active_offer.take() else {
                    return;
                };
                active.dropped = true;
                if active.is_self {
                    if active.offer.version() >= 3 {
                        active.offer.finish();
                    }
                    active.offer.destroy();
                    let _ = conn.flush();
                    if let Some(mut outgoing) = state.outgoing.take() {
                        outgoing.finish(DragOutcome::InternalDrop);
                        outgoing.source.destroy();
                    }
                    state.ui_events.push(UiEvent::SelfDrop {
                        surface_id: active.surface_id,
                        x: active.x,
                        y: active.y,
                    });
                    return;
                }

                let Some((mut read_pipe, write_pipe)) = make_cloexec_pipe() else {
                    active.offer.destroy();
                    return;
                };
                active.offer.receive(active.mime.clone(), write_pipe.as_fd());
                drop(write_pipe);
                let _ = conn.flush();

                let drop_id = state.next_drop_id;
                state.next_drop_id = state.next_drop_id.wrapping_add(1);
                state.finishing_offers.insert(drop_id, active.offer);

                let surface_id = active.surface_id;
                let x = active.x;
                let y = active.y;
                let tx = state.completed_drops_tx.clone();
                let ctx = state.repaint_ctx.clone();
                std::thread::spawn(move || {
                    let raw = read_fd_with_deadline(
                        &mut read_pipe,
                        4 * 1024 * 1024,
                        Duration::from_secs(5),
                    );
                    let paths = parse_uri_list(&raw);
                    let rejected_hint = if paths.is_empty() {
                        let preview = String::from_utf8_lossy(&raw)
                            .lines()
                            .map(str::trim)
                            .find(|line| {
                                !line.is_empty()
                                    && !line.starts_with('#')
                                    && *line != "copy"
                                    && *line != "cut"
                            })
                            .unwrap_or("unsupported-drop")
                            .chars()
                            .take(120)
                            .collect::<String>();
                        Some(preview)
                    } else {
                        None
                    };
                    let _ = tx.send(CompletedDrop {
                        drop_id,
                        surface_id,
                        x,
                        y,
                        paths,
                        rejected_hint,
                    });
                    ctx.request_repaint();
                });
            }
            _ => {}
        }
    }
}

impl Dispatch<WlDataOffer, ()> for DndState {
    fn event(
        state: &mut Self,
        offer: &WlDataOffer,
        event: wl_data_offer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_data_offer::Event::Offer { mime_type } = event {
            if let Some(mimes) = state.undetermined_offers.get_mut(&offer.id()) {
                mimes.push(mime_type);
            } else if let Some((selection, mimes)) = &mut state.selection_offer {
                if selection.id() == offer.id() {
                    mimes.push(mime_type);
                }
            }
        }
    }
}

impl Dispatch<WlDataSource, ()> for DndState {
    fn event(
        state: &mut Self,
        source: &WlDataSource,
        event: wl_data_source::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if state.clipboard_source.as_ref().is_some_and(|s| s == source) {
            match event {
                wl_data_source::Event::Send { mime_type, fd } => {
                    if is_text_mime(&mime_type) {
                        let payload = state.clipboard_text.clone();
                        std::thread::spawn(move || {
                            let mut file = std::fs::File::from(fd);
                            let _ = file.write_all(payload.as_bytes());
                        });
                    }
                }
                wl_data_source::Event::Cancelled => {
                    if let Some(old) = state.clipboard_source.take() {
                        old.destroy();
                    }
                }
                _ => {}
            }
            return;
        }
        let Some(outgoing) = &mut state.outgoing else {
            return;
        };
        if &outgoing.source != source {
            return;
        }
        match event {
            wl_data_source::Event::Target { mime_type } => {
                if mime_type.is_some() && state.active_offer.is_none() {
                    outgoing.prepare_requested.store(true, Ordering::Release);
                    outgoing.ctx.request_repaint();
                }
            }
            wl_data_source::Event::Send { mime_type, fd } => {
                outgoing.prepare_requested.store(true, Ordering::Release);
                outgoing.ctx.request_repaint();
                let shared = Arc::clone(&outgoing.shared_paths);
                std::thread::spawn(move || {
                    let (lock, cvar) = &*shared;
                    let paths = if let Ok(guard) = lock.lock() {
                        cvar.wait_timeout_while(guard, Duration::from_secs(1800), |value| {
                            value.is_none()
                        })
                        .ok()
                        .and_then(|(g, _)| g.clone())
                        .unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    if !paths.is_empty() {
                        let payload = if mime_type == "x-special/gnome-copied-files" {
                            format_gnome_copied_files(&paths)
                        } else {
                            format_uri_list(&paths)
                        };
                        let mut file = std::fs::File::from(fd);
                        let _ = file.write_all(payload.as_bytes());
                    }
                });
            }
            wl_data_source::Event::DndDropPerformed => {
                if state
                    .active_offer
                    .as_ref()
                    .is_some_and(|offer| offer.is_self)
                {
                    return;
                }
                outgoing.dropped_externally = true;
                outgoing.prepare_requested.store(true, Ordering::Release);
                if let Some(tx) = &outgoing.outcome_tx {
                    let _ = tx.send(DragOutcome::ExternalDropStarted);
                }
                outgoing.ctx.request_repaint();
                state.ui_events.push(UiEvent::ExternalDragEnded);
            }
            wl_data_source::Event::DndFinished => {
                let mut outgoing = state.outgoing.take().unwrap();
                outgoing.finish(DragOutcome::ExternalDropped);
                outgoing.source.destroy();
            }
            wl_data_source::Event::Cancelled => {
                let mut outgoing = state.outgoing.take().unwrap();
                let outcome = if outgoing.dropped_externally {
                    DragOutcome::ExternalDropped
                } else {
                    DragOutcome::Cancelled
                };
                outgoing.finish(outcome);
                outgoing.source.destroy();
                state.ui_events.push(UiEvent::ExternalDragEnded);
            }
            _ => {}
        }
    }
}

fn choose_file_mime(mimes: &[String]) -> Option<String> {
    if let Some(found) = mimes.iter().find(|mime| {
        mime.eq_ignore_ascii_case("text/uri-list")
            || mime
                .to_ascii_lowercase()
                .starts_with("text/uri-list;")
    }) {
        return Some(found.clone());
    }
    for preferred in ["x-special/gnome-copied-files", "application/x-kde4-urilist"] {
        if let Some(found) = mimes
            .iter()
            .find(|mime| mime.eq_ignore_ascii_case(preferred))
        {
            return Some(found.clone());
        }
    }
    None
}

#[allow(unsafe_code)]
fn local_hostname() -> Option<String> {
    unsafe extern "C" {
        fn gethostname(name: *mut i8, len: usize) -> i32;
    }
    let mut buf = [0u8; 256];
    let rc = unsafe { gethostname(buf.as_mut_ptr().cast(), buf.len()) };
    if rc != 0 {
        return None;
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    let name = std::str::from_utf8(&buf[..end]).ok()?.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

fn choose_text_mime(mimes: &[String]) -> Option<&str> {
    const PREFERRED: &[&str] = &[
        "text/plain;charset=utf-8",
        "UTF8_STRING",
        "text/plain",
        "TEXT",
        "STRING",
    ];
    for candidate in PREFERRED {
        if let Some(found) = mimes.iter().find(|mime| mime.eq_ignore_ascii_case(candidate)) {
            return Some(found.as_str());
        }
    }
    mimes
        .iter()
        .find(|mime| mime.starts_with("text/plain;"))
        .map(String::as_str)
}

fn is_text_mime(mime: &str) -> bool {
    mime.eq_ignore_ascii_case("text/plain;charset=utf-8")
        || mime.eq_ignore_ascii_case("UTF8_STRING")
        || mime.eq_ignore_ascii_case("text/plain")
        || mime.eq_ignore_ascii_case("TEXT")
        || mime.eq_ignore_ascii_case("STRING")
        || mime.starts_with("text/plain;")
}

fn format_uri_list(paths: &[PathBuf]) -> String {
    let mut out = String::new();
    for path in paths {
        if let Some(uri) = file_uri_from_path(path) {
            out.push_str(&uri);
            out.push_str("\r\n");
        }
    }
    out
}

fn format_gnome_copied_files(paths: &[PathBuf]) -> String {
    let mut out = String::from("copy");
    for path in paths {
        if let Some(uri) = file_uri_from_path(path) {
            out.push('\n');
            out.push_str(&uri);
        }
    }
    out
}

fn file_uri_from_path(path: &std::path::Path) -> Option<String> {
    if !path.is_absolute() {
        return None;
    }
    let text = path.to_str()?;
    let mut uri = String::from("file://");
    for byte in text.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(*byte, b'/' | b'-' | b'_' | b'.' | b'~') {
            uri.push(char::from(*byte));
        } else {
            use std::fmt::Write as _;
            let _ = write!(uri, "%{byte:02X}");
        }
    }
    Some(uri)
}

fn parse_uri_list(raw: &[u8]) -> Vec<PathBuf> {
    let Ok(text) = std::str::from_utf8(raw) else {
        return Vec::new();
    };
    let host_name = local_hostname();
    let mut paths = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with('#')
            || trimmed == "copy"
            || trimmed == "cut"
        {
            continue;
        }
        let path_part = if let Some(rest) = trimmed.strip_prefix("file://") {
            if let Some(after_local) = rest.strip_prefix("localhost/") {
                format!("/{after_local}")
            } else if rest.starts_with('/') {
                rest.to_owned()
            } else if let Some((authority, tail)) = rest.split_once('/') {
                if host_name
                    .as_deref()
                    .is_some_and(|local| authority.eq_ignore_ascii_case(local))
                {
                    format!("/{tail}")
                } else {
                    continue;
                }
            } else {
                continue;
            }
        } else if let Some(rest) = trimmed.strip_prefix("file:/") {
            format!("/{rest}")
        } else {
            continue;
        };
        if let Some(decoded) = percent_decode(&path_part) {
            let path = PathBuf::from(decoded);
            if path.is_absolute() {
                paths.push(path);
            }
        }
    }
    paths
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hi = char::from(*bytes.get(i + 1)?).to_digit(16)?;
            let lo = char::from(*bytes.get(i + 2)?).to_digit(16)?;
            let decoded = ((hi << 4) | lo) as u8;
            if decoded == 0 {
                return None;
            }
            out.push(decoded);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::{
        choose_file_mime, choose_text_mime, is_text_mime, make_cloexec_pipe, parse_uri_list,
        read_fd_with_deadline, read_stream_with_deadline, UndeterminedOffers,
        MAX_UNDETERMINED_OFFERS,
    };
    use std::{
        io::Write as _,
        os::unix::net::UnixStream,
        time::{Duration, Instant},
    };

    #[test]
    fn text_mime_preference_handles_utf8_and_plain_variants() {
        let mimes = vec![
            "image/png".to_owned(),
            "text/plain".to_owned(),
            "text/plain;charset=utf-8".to_owned(),
        ];
        assert_eq!(choose_text_mime(&mimes), Some("text/plain;charset=utf-8"));
        assert!(is_text_mime("UTF8_STRING"));
        assert!(is_text_mime("text/plain;charset=UTF-8"));
        assert!(!is_text_mime("text/uri-list"));
    }

    #[test]
    fn undetermined_offers_is_bounded_on_repeated_data_offers() {
        let mut offers = UndeterminedOffers::<u32>::new();
        for id in 0..1000 {
            offers.insert(id, vec![format!("mime-{id}")]);
        }
        assert_eq!(offers.len(), MAX_UNDETERMINED_OFFERS);
        assert!(offers.remove(&0).is_none());
        assert_eq!(offers.remove(&999), Some(vec!["mime-999".to_owned()]));
    }

    #[test]
    fn read_stream_with_deadline_bounds_slow_sender() {
        let (mut reader, mut writer) = UnixStream::pair().unwrap();
        let sender = std::thread::spawn(move || {
            for _ in 0..40 {
                if writer.write_all(b"a").is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(30));
            }
        });
        let started = Instant::now();
        let data = read_stream_with_deadline(&mut reader, 1024, Duration::from_millis(150));
        let elapsed = started.elapsed();
        drop(reader);
        let _ = sender.join();
        assert!(!data.is_empty());
        assert!(
            elapsed < Duration::from_millis(500),
            "slow sender must not block past total deadline (took {elapsed:?})"
        );
    }

    #[test]
    fn file_mime_choice_pipe_read_and_uri_list_handle_gnome_and_cyrillic() {
        let mimes = vec![
            "application/vnd.portal.filetransfer".to_owned(),
            "TEXT/URI-LIST;charset=utf-8".to_owned(),
            "x-special/gnome-copied-files".to_owned(),
        ];
        assert_eq!(
            choose_file_mime(&mimes).as_deref(),
            Some("TEXT/URI-LIST;charset=utf-8")
        );
        assert_eq!(
            choose_file_mime(&["x-special/gnome-copied-files".to_owned()]).as_deref(),
            Some("x-special/gnome-copied-files")
        );
        let (mut r, mut w) = make_cloexec_pipe().unwrap();
        let writer = std::thread::spawn(move || {
            w.write_all(b"copy\nfile:///tmp/%D1%82%D0%B5%D1%81%D1%82%201.txt\nfile:/var/tmp/a\n")
                .unwrap();
        });
        let raw = read_fd_with_deadline(&mut r, 4096, Duration::from_secs(2));
        writer.join().unwrap();
        assert_eq!(
            parse_uri_list(&raw),
            vec![
                std::path::PathBuf::from("/tmp/тест 1.txt"),
                std::path::PathBuf::from("/var/tmp/a"),
            ]
        );
    }

    #[test]
    fn cloexec_pipe_sets_fd_cloexec_flag_atomically() {
        const F_GETFD: i32 = 1;
        const FD_CLOEXEC: i32 = 1;
        unsafe extern "C" {
            fn fcntl(fd: i32, cmd: i32, ...) -> i32;
        }
        let (r, w) = make_cloexec_pipe().expect("pipe2");
        let rf = unsafe { fcntl(r.as_raw_fd(), F_GETFD) };
        let wf = unsafe { fcntl(w.as_raw_fd(), F_GETFD) };
        assert_ne!(rf & FD_CLOEXEC, 0, "read end must have FD_CLOEXEC");
        assert_ne!(wf & FD_CLOEXEC, 0, "write end must have FD_CLOEXEC");
    }

    #[test]
    fn waking_shared_paths_unblocks_send_waiter_immediately() {
        let shared = Arc::new((Mutex::new(None::<Vec<PathBuf>>), Condvar::new()));
        let waiter = Arc::clone(&shared);
        let started = Instant::now();
        let handle = std::thread::spawn(move || {
            let (lock, cvar) = &*waiter;
            let guard = lock.lock().unwrap();
            let (g, _) = cvar
                .wait_timeout_while(guard, Duration::from_secs(10), |v| v.is_none())
                .unwrap();
            g.clone().unwrap_or_default()
        });
        std::thread::sleep(Duration::from_millis(20));
        {
            let (lock, cvar) = &*shared;
            let mut guard = lock.lock().unwrap();
            if guard.is_none() {
                *guard = Some(Vec::new());
                cvar.notify_all();
            }
        }
        let paths = handle.join().unwrap();
        assert!(paths.is_empty());
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "cancelled outgoing drag must wake Send waiter immediately"
        );
    }
}
