use eframe::egui::{self, Context, Id, InnerResponse, Ui, Vec2, ViewportId};

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct SavedPlacement {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    position: Option<[f32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    inner_size: Option<[f32; 2]>,
}
impl SavedPlacement {
    pub(crate) fn new(point: egui::Pos2) -> Self {
        Self::geometry(Some(point), None)
    }

    pub(crate) fn geometry(position: Option<egui::Pos2>, inner_size: Option<Vec2>) -> Self {
        Self {
            position: position.map(|point| [point.x, point.y]),
            inner_size: inner_size.map(Into::into),
        }
    }

    pub(crate) fn inner_size(self) -> Option<Vec2> {
        self.inner_size.map(Vec2::from).filter(|size| {
            size.is_finite() && size.x > 0. && size.y > 0.
        })
    }

    pub(crate) fn position(self) -> Option<egui::Pos2> {
        let point = egui::Pos2::from(self.position?);
        (point.is_finite() && point.x.abs() < 1_000_000. && point.y.abs() < 1_000_000.)
            .then_some(point)
    }
}
#[derive(Clone, Default)]
struct PlacementEntry {
    loaded: bool,
    saved: Option<SavedPlacement>,
}

enum PlacementCommand {
    Load(String, Option<Context>),
    Reload(String),
    Save(String, SavedPlacement),
    Flush(std::sync::mpsc::Sender<()>),
}

struct PlacementStore {
    cache: std::sync::Arc<std::sync::Mutex<std::collections::BTreeMap<String, PlacementEntry>>>,
    sender: std::sync::Mutex<Option<std::sync::mpsc::Sender<PlacementCommand>>>,
}

fn spawn_placement_worker(
    shared: std::sync::Arc<std::sync::Mutex<std::collections::BTreeMap<String, PlacementEntry>>>,
) -> Option<std::sync::mpsc::Sender<PlacementCommand>> {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("window-placement-io".into())
        .spawn(move || {
            let mut pending = std::collections::BTreeMap::new();
            loop {
                let mut flush = false;
                let mut completed = None;
                match receiver.recv_timeout(std::time::Duration::from_millis(150)) {
                    Ok(PlacementCommand::Load(key, ctx)) => {
                        let saved = crate::storage::load::<Option<SavedPlacement>>(&format!(
                            "window-placement-{key}.json"
                        ))
                        .ok()
                        .flatten();
                        let mut map = shared.lock().unwrap_or_else(|e| e.into_inner());
                        let entry = map.entry(key).or_default();
                        if !entry.loaded {
                            entry.loaded = true;
                            entry.saved = saved;
                        }
                        drop(map);
                        if let Some(ctx) = ctx {
                            ctx.request_repaint();
                        }
                    }
                    Ok(PlacementCommand::Reload(key)) => {
                        if pending.contains_key(&key) {
                            continue;
                        }
                        if let Ok(saved) = crate::storage::load::<Option<SavedPlacement>>(
                            &format!("window-placement-{key}.json"),
                        ) {
                            let mut map = shared.lock().unwrap_or_else(|e| e.into_inner());
                            let entry = map.entry(key).or_default();
                            entry.loaded = true;
                            entry.saved = saved;
                        }
                    }
                    Ok(PlacementCommand::Save(key, placement)) => {
                        pending.insert(key, placement);
                    }
                    Ok(PlacementCommand::Flush(answer)) => {
                        flush = true;
                        completed = Some(answer);
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => flush = true,
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                }
                if flush {
                    for (key, placement) in std::mem::take(&mut pending) {
                        let _ = crate::storage::save(
                            &format!("window-placement-{key}.json"),
                            &placement,
                        );
                    }
                }
                if let Some(answer) = completed {
                    let _ = answer.send(());
                }
            }
        })
        .ok()
        .map(|_| sender)
}

impl PlacementStore {
    fn send_command(&self, cmd: PlacementCommand) -> bool {
        let mut slot = self.sender.lock().unwrap_or_else(|e| e.into_inner());
        let retry_cmd = match slot.as_ref() {
            Some(sender) => match sender.send(cmd) {
                Ok(()) => return true,
                Err(std::sync::mpsc::SendError(unsent)) => {
                    *slot = None;
                    unsent
                }
            },
            None => cmd,
        };
        if let Some(sender) = spawn_placement_worker(self.cache.clone()) {
            let ok = sender.send(retry_cmd).is_ok();
            if ok {
                *slot = Some(sender);
            }
            ok
        } else {
            false
        }
    }

    fn load_async_with_sender(
        &self,
        ctx: &Context,
        key: &str,
        send: impl FnOnce(&Self, PlacementCommand) -> bool,
    ) -> Option<SavedPlacement> {
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = cache.get(key) {
            return entry.saved;
        }
        cache.insert(key.into(), PlacementEntry::default());
        drop(cache);
        if !send(self, PlacementCommand::Load(key.into(), Some(ctx.clone()))) {
            let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            let entry = cache.entry(key.into()).or_default();
            entry.loaded = true;
        }
        None
    }
}

static PLACEMENT_STORE: std::sync::OnceLock<PlacementStore> = std::sync::OnceLock::new();

fn placement_store() -> &'static PlacementStore {
    PLACEMENT_STORE.get_or_init(|| {
        let cache: std::sync::Arc<
            std::sync::Mutex<std::collections::BTreeMap<String, PlacementEntry>>,
        > = Default::default();
        let sender = spawn_placement_worker(cache.clone());
        PlacementStore {
            cache,
            sender: std::sync::Mutex::new(sender),
        }
    })
}

pub(crate) fn reload_window_placement(key: &str) {
    if let Some(store) = PLACEMENT_STORE.get() {
        let _ = store.send_command(PlacementCommand::Reload(key.into()));
    }
}

pub(crate) fn flush_window_placements() {
    if let Some(store) = PLACEMENT_STORE.get() {
        let (send, receive) = std::sync::mpsc::channel();
        if store.send_command(PlacementCommand::Flush(send)) {
            let _ = receive.recv_timeout(std::time::Duration::from_secs(3));
        }
    }
}

pub(crate) fn load_placement_async(ctx: &Context, key: &str) -> Option<SavedPlacement> {
    let store = placement_store();
    store.load_async_with_sender(ctx, key, PlacementStore::send_command)
}

#[allow(dead_code)]
pub(crate) fn load_placement(key: &str) -> Option<SavedPlacement> {
    let store = placement_store();
    let cache = store.cache.lock().unwrap_or_else(|e| e.into_inner());
    cache.get(key).and_then(|entry| entry.saved)
}

fn save_placement(key: &str, placement: SavedPlacement) {
    let store = placement_store();
    let mut cache = store.cache.lock().unwrap_or_else(|e| e.into_inner());
    if cache.get(key).and_then(|entry| entry.saved) == Some(placement) {
        return;
    }
    cache.insert(
        key.into(),
        PlacementEntry {
            loaded: true,
            saved: Some(placement),
        },
    );
    drop(cache);
    let _ = store.send_command(PlacementCommand::Save(key.into(), placement));
}

fn placement_loaded(key: &str) -> bool {
    placement_store()
        .cache
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(key)
        .is_some_and(|entry| entry.loaded)
}
#[allow(dead_code)]
fn parse_x11_workarea(output: &str) -> Option<egui::Rect> {
    let (_, rhs) = output.split_once('=')?;
    let nums: Vec<f32> = rhs
        .split(',')
        .take(4)
        .filter_map(|s| s.trim().parse::<f32>().ok())
        .collect();
    if nums.len() == 4 && nums[2] > 0.0 && nums[3] > 0.0 {
        Some(egui::Rect::from_min_size(
            egui::pos2(nums[0], nums[1]),
            egui::vec2(nums[2], nums[3]),
        ))
    } else {
        None
    }
}

#[cfg(target_os = "linux")]
#[derive(Default)]
struct X11WorkAreaCache {
    value: Option<egui::Rect>,
    updated_at: Option<std::time::Instant>,
    refreshing: bool,
}

#[cfg(target_os = "linux")]
fn query_x11_workarea_with_timeout(timeout: std::time::Duration) -> Option<egui::Rect> {
    use std::io::Read;
    let mut child = std::process::Command::new("xprop")
        .env("LC_ALL", "C")
        .args(["-root", "_NET_WORKAREA"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let mut stdout = String::new();
                if let Some(mut out) = child.stdout.take() {
                    let _ = out.read_to_string(&mut stdout);
                }
                return parse_x11_workarea(&stdout);
            }
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

pub(crate) fn native_work_area(point: egui::Pos2) -> Option<egui::Rect> {
    #[cfg(windows)]
    return native_work_area_with_scale(point).map(|(area, _)| area);
    #[cfg(target_os = "linux")]
    {
        const X11_WORKAREA_TTL: std::time::Duration = std::time::Duration::from_secs(2);
        static CACHE: std::sync::OnceLock<std::sync::Mutex<X11WorkAreaCache>> =
            std::sync::OnceLock::new();
        let _ = point;
        if std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_none() {
            return None;
        }
        let cache = CACHE.get_or_init(|| std::sync::Mutex::new(X11WorkAreaCache::default()));
        let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        let fresh = guard
            .updated_at
            .is_some_and(|at| at.elapsed() < X11_WORKAREA_TTL);
        let current = guard.value;
        if !fresh && !guard.refreshing {
            guard.refreshing = true;
            drop(guard);
            let spawn_res = std::thread::Builder::new()
                .name("quasar-x11-workarea".into())
                .spawn(move || {
                    let next = query_x11_workarea_with_timeout(std::time::Duration::from_millis(500));
                    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
                    guard.value = next;
                    guard.updated_at = Some(std::time::Instant::now());
                    guard.refreshing = false;
                });
            if spawn_res.is_err() {
                let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
                guard.updated_at = Some(std::time::Instant::now());
                guard.refreshing = false;
            }
        }
        current
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = point;
        None
    }
}

#[cfg(windows)]
pub(crate) fn native_work_area_with_scale(point: egui::Pos2) -> Option<(egui::Rect, f32)> {
    use windows_sys::Win32::{
        Foundation::POINT,
        Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST},
        UI::HiDpi::{GetDpiForMonitor, GetDpiForSystem, MDT_EFFECTIVE_DPI},
    };
    unsafe {
        let monitor = MonitorFromPoint(
            POINT { x: point.x as i32, y: point.y as i32 },
            MONITOR_DEFAULTTONEAREST,
        );
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return None;
        }
        let (mut x, mut y) = (0, 0);
        if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) != 0 {
            x = GetDpiForSystem();
        }
        let rect = egui::Rect::from_min_max(
            egui::pos2(info.rcWork.left as f32, info.rcWork.top as f32),
            egui::pos2(info.rcWork.right as f32, info.rcWork.bottom as f32),
        );
        Some((rect, x.max(96) as f32 / 96.))
    }
}
fn native_window_dragging() -> bool {
    #[cfg(windows)]
    unsafe {
        return windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(0x01) < 0;
    }
    #[cfg(not(windows))]
    {
        false
    }
}
pub(crate) fn place_window(
    desired: Vec2,
    saved: Option<SavedPlacement>,
    parent_work: egui::Rect,
    saved_work: Option<egui::Rect>,
) -> egui::Rect {
    if let Some(candidate) = restored_window_rect(desired, saved, saved_work) {
        return candidate;
    }
    let size = desired.min(parent_work.size()).max(Vec2::splat(1.));
    let position = parent_work.center() - size * 0.5;
    egui::Rect::from_min_size(position, size)
}

fn restored_window_rect(
    outer_size: Vec2,
    saved: Option<SavedPlacement>,
    work: Option<egui::Rect>,
) -> Option<egui::Rect> {
    let origin = saved?.position()?;
    let candidate = egui::Rect::from_min_size(origin, outer_size);
    work?.contains_rect(candidate).then_some(candidate)
}
const AUTO_RESIZE_HYSTERESIS: f32 = 4.0;
const AUTO_RESIZE_MAX_RETRIES: u8 = 3;

fn should_disable_auto_height(
    resizable: bool,
    outer_known: bool,
    initial_settle_frames: u8,
    last: Vec2,
    current: Vec2,
    expected: Option<Vec2>,
) -> bool {
    if !resizable {
        return false;
    }
    if !outer_known && initial_settle_frames < 2 {
        return false;
    }
    (current - last).abs().max_elem() > 2.
        && !expected.is_some_and(|expected| (current - expected).abs().max_elem() <= 2.)
}

fn auto_size_needs_resize(current: Vec2, target: Vec2) -> bool {
    target.x > current.x + 1.0
        || target.y > current.y + 1.0
        || current.x - target.x > AUTO_RESIZE_HYSTERESIS
        || current.y - target.y > AUTO_RESIZE_HYSTERESIS
}

#[derive(Clone)]
struct PlacementState {
    initial: Vec2,
    planned_position: egui::Pos2,
    first_geometry: bool,
    initial_settle_frames: u8,
    auto_height: bool,
    positioned: bool,
    expected_position: Option<egui::Pos2>,
    last_position: Option<egui::Pos2>,
    expected_size: Option<Vec2>,
    last_size: Option<Vec2>,
    auto_resize_count: u8,
    last_measured: Vec2,
}

static MAIN_NATIVE_WINDOW: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
static CURRENT_NATIVE_PARENT: std::sync::atomic::AtomicIsize =
    std::sync::atomic::AtomicIsize::new(0);
static EXTERNAL_MODAL_COUNT: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
static WRAPPER_MODAL_ACTIVE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub(crate) fn register_main_window(cc: &eframe::CreationContext<'_>) {
    #[cfg(windows)]
    {
        use egui_winit::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if let Ok(handle) = cc.window_handle() {
            if let RawWindowHandle::Win32(handle) = handle.as_raw() {
                MAIN_NATIVE_WINDOW.store(handle.hwnd.get(), std::sync::atomic::Ordering::Relaxed);
                NATIVE_REQUESTED_BLOCKED.store(2, std::sync::atomic::Ordering::Relaxed);
            }
        }
    }
    #[cfg(not(windows))]
    let _ = cc;
}
#[cfg(windows)]
thread_local! {
    static MAIN_CAPTION_INSTALLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static MAIN_CAPTION: std::cell::Cell<Option<egui::Rect>> = const { std::cell::Cell::new(None) };
    static MAIN_FULLSCREEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(crate) fn set_main_window_fullscreen(fullscreen: bool) {
    #[cfg(windows)]
    MAIN_FULLSCREEN.with(|state| state.set(fullscreen));
    #[cfg(not(windows))]
    let _ = fullscreen;
}

pub(crate) fn set_main_window_caption(ctx: &Context, caption: Option<egui::Rect>) -> bool {
    #[cfg(windows)]
    if ctx.viewport_id() == ViewportId::ROOT && MAIN_CAPTION_INSTALLED.with(std::cell::Cell::get) {
        let scale = ctx.pixels_per_point();
        MAIN_CAPTION.with(|state| {
            state.set(
                caption.map(|rect| egui::Rect::from_min_max(rect.min * scale, rect.max * scale)),
            );
        });
        return true;
    }
    let _ = (ctx, caption);
    false
}

#[cfg(windows)]
pub(crate) fn dismiss_windows_startup_feedback(window: windows_sys::Win32::Foundation::HWND) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetMessageW, PostMessageW, MSG, WM_APP};
    const DISMISS_STARTUP_FEEDBACK: u32 = WM_APP + 0x51A;
    unsafe {
        if PostMessageW(window, DISMISS_STARTUP_FEEDBACK, 0, 0) != 0 {
            let mut msg: MSG = std::mem::zeroed();
            let _ = GetMessageW(
                &mut msg,
                window,
                DISMISS_STARTUP_FEEDBACK,
                DISMISS_STARTUP_FEEDBACK,
            );
        }
    }
}

#[cfg(windows)]
pub(crate) fn refresh_own_window_cursor() {
    use windows_sys::Win32::{
        Foundation::POINT,
        System::Threading::GetCurrentThreadId,
        UI::{
            Input::KeyboardAndMouse::IsWindowEnabled,
            WindowsAndMessaging::{
                GetCursorPos, GetWindowThreadProcessId, SendMessageW, WindowFromPoint,
                WM_MOUSEMOVE, WM_NCHITTEST, WM_SETCURSOR,
            },
        },
    };
    unsafe {
        let mut pt = POINT { x: 0, y: 0 };
        if GetCursorPos(&mut pt) == 0 {
            return;
        }
        let target = WindowFromPoint(pt);
        if target.is_null()
            || !own_window(target as isize)
            || IsWindowEnabled(target) == 0
            || GetWindowThreadProcessId(target, std::ptr::null_mut()) != GetCurrentThreadId()
        {
            return;
        }
        let coords = (((pt.y as i16 as u16 as u32) << 16) | (pt.x as i16 as u16 as u32)) as isize;
        let hit = SendMessageW(target, WM_NCHITTEST, 0, coords);
        let lparam = ((WM_MOUSEMOVE << 16) | (hit as u32 & 0xffff)) as isize;
        let _ = SendMessageW(target, WM_SETCURSOR, target as usize, lparam);
    }
}

#[cfg(windows)]
pub(crate) fn install_main_window_hit_test() {
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowRect, IsZoomed, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT,
        HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, WM_NCDESTROY, WM_NCHITTEST, WM_SETCURSOR,
    };

    #[link(name = "user32")]
    extern "system" {
        fn GetDpiForWindow(window: HWND) -> u32;
    }

    const SUBCLASS_ID: usize = 1;
    unsafe extern "system" fn hit_test(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        id: usize,
        _data: usize,
    ) -> LRESULT {
        if message == WM_NCDESTROY {
            RemoveWindowSubclass(window, Some(hit_test), id);
            MAIN_CAPTION_INSTALLED.with(|state| state.set(false));
            MAIN_CAPTION.with(|state| state.set(None));
            set_main_window_fullscreen(false);
        }
        if message == WM_SETCURSOR && (lparam as u32 & 0xffff) == HTCLIENT {
            let _ = DefSubclassProc(window, message, wparam, lparam);
            return 1;
        }
        if message == WM_NCHITTEST
            && !MAIN_FULLSCREEN.with(std::cell::Cell::get)
            && IsWindowEnabled(window) != 0
        {
            let x = lparam as i16 as i32;
            let y = (lparam >> 16) as i16 as i32;
            let mut rect = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            if IsZoomed(window) == 0 && GetWindowRect(window, &mut rect) != 0 {
                let border = (GetDpiForWindow(window).max(96) as i32 * 5 + 48) / 96;
                if (rect.left..rect.right).contains(&x) && (rect.top..rect.bottom).contains(&y) {
                    let horizontal =
                        (x >= rect.right - border) as i32 - (x < rect.left + border) as i32;
                    let vertical =
                        (y >= rect.bottom - border) as i32 - (y < rect.top + border) as i32;
                    let hit = match (horizontal, vertical) {
                        (-1, -1) => HTTOPLEFT,
                        (0, -1) => HTTOP,
                        (1, -1) => HTTOPRIGHT,
                        (-1, 0) => HTLEFT,
                        (1, 0) => HTRIGHT,
                        (-1, 1) => HTBOTTOMLEFT,
                        (0, 1) => HTBOTTOM,
                        (1, 1) => HTBOTTOMRIGHT,
                        _ => 0,
                    };
                    if hit != 0 {
                        return hit as LRESULT;
                    }
                }
            }
            if let Some(caption) = MAIN_CAPTION.with(std::cell::Cell::get) {
                let mut client = POINT { x, y };
                if ScreenToClient(window, &mut client) != 0
                    && caption.contains(egui::pos2(client.x as f32, client.y as f32))
                {
                    return HTCAPTION as LRESULT;
                }
            }
        }
        DefSubclassProc(window, message, wparam, lparam)
    }

    if let Some(window) = main_native_window() {
        let installed =
            unsafe { SetWindowSubclass(window as HWND, Some(hit_test), SUBCLASS_ID, 0) };
        MAIN_CAPTION_INSTALLED.with(|state| state.set(installed != 0));
        dismiss_windows_startup_feedback(window as HWND);
        refresh_own_window_cursor();
    }
}

#[cfg(windows)]
fn own_window(handle: isize) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsWindow};
    let mut pid = 0;
    unsafe {
        IsWindow(handle as _) != 0 && {
            GetWindowThreadProcessId(handle as _, &mut pid);
            pid == std::process::id()
        }
    }
}
pub(crate) fn main_native_window() -> Option<isize> {
    let handle = MAIN_NATIVE_WINDOW.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(windows)]
    {
        return own_window(handle).then_some(handle);
    }
    #[cfg(not(windows))]
    {
        let _ = handle;
        None
    }
}
#[cfg(windows)]
enum NativeMutation {
    RefreshRoot,
    DisableOwner { owner: isize, generation: u64 },
    EnableOwner { owner: isize },
    StyleChild { child: isize, owner: isize },
    #[allow(dead_code)]
    Flush(std::sync::mpsc::Sender<()>),
}
#[cfg(windows)]
static NATIVE_REQUESTED_BLOCKED: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(2);
#[cfg(windows)]
static NATIVE_REFRESH_PENDING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
#[cfg(windows)]
static MODAL_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(windows)]
fn disabled_non_root_owners(
) -> &'static std::sync::Mutex<std::collections::HashSet<(isize, u64)>> {
    static SET: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<(isize, u64)>>> =
        std::sync::OnceLock::new();
    SET.get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()))
}
#[cfg(windows)]
static NATIVE_CHILD_PENDING: std::sync::Mutex<Vec<isize>> = std::sync::Mutex::new(Vec::new());
#[cfg(windows)]
fn native_mutations() -> &'static std::sync::mpsc::Sender<NativeMutation> {
    static SEND: std::sync::OnceLock<std::sync::mpsc::Sender<NativeMutation>> =
        std::sync::OnceLock::new();
    SEND.get_or_init(|| {
        let (send, receive) = std::sync::mpsc::channel();
        let _ = std::thread::Builder::new()
            .name("native-modal-state".into())
            .spawn(move || {
                use windows_sys::Win32::UI::{
                    Input::KeyboardAndMouse::EnableWindow,
                    WindowsAndMessaging::{
                        GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, GWLP_HWNDPARENT,
                        GWL_EXSTYLE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
                        SWP_NOZORDER, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
                    },
                };
                let mut disabled_owners = std::collections::HashSet::<isize>::new();
                while let Ok(command) = receive.recv() {
                    match command {
                        NativeMutation::DisableOwner { owner, generation } => {
                            if own_window(owner)
                                && MODAL_GENERATION.load(std::sync::atomic::Ordering::Acquire)
                                    == generation
                                && WRAPPER_MODAL_ACTIVE.load(std::sync::atomic::Ordering::Acquire)
                            {
                                unsafe {
                                    EnableWindow(owner as _, 0);
                                }
                                disabled_owners.insert(owner);
                            }
                        }
                        NativeMutation::EnableOwner { owner } => {
                            disabled_owners.remove(&owner);
                            if own_window(owner) {
                                unsafe {
                                    EnableWindow(owner as _, 1);
                                }
                            }
                        }
                        NativeMutation::RefreshRoot => {
                            NATIVE_REFRESH_PENDING
                                .store(false, std::sync::atomic::Ordering::Relaxed);
                            let blocked = external_modal_active()
                                || WRAPPER_MODAL_ACTIVE
                                    .load(std::sync::atomic::Ordering::Acquire);
                            if !blocked {
                                for owner in disabled_owners.drain() {
                                    if own_window(owner) {
                                        unsafe {
                                            EnableWindow(owner as _, 1);
                                        }
                                    }
                                }
                            }
                            if let Some(handle) = main_native_window() {
                                
                                unsafe {
                                    EnableWindow(handle as _, i32::from(!blocked));
                                }
                                
                            }
                        }
                        NativeMutation::Flush(done) => {
                            let _ = done.send(());
                        }
                        NativeMutation::StyleChild { child, owner } => {
                            if let Some(root) = Some(owner).filter(|root| {
                                *root != child && own_window(*root) && own_window(child)
                            }) {
                                
                                unsafe {
                                    let handle = child as _;
                                    if GetWindowLongPtrW(handle, GWLP_HWNDPARENT) != root {
                                        SetWindowLongPtrW(handle, GWLP_HWNDPARENT, root);
                                    }
                                    let style = GetWindowLongPtrW(handle, GWL_EXSTYLE);
                                    let desired =
                                        style & !((WS_EX_APPWINDOW | WS_EX_TOOLWINDOW) as isize);
                                    if style != desired {
                                        SetWindowLongPtrW(handle, GWL_EXSTYLE, desired);
                                        SetWindowPos(
                                            handle,
                                            std::ptr::null_mut(),
                                            0,
                                            0,
                                            0,
                                            0,
                                            SWP_FRAMECHANGED
                                                | SWP_NOMOVE
                                                | SWP_NOSIZE
                                                | SWP_NOZORDER
                                                | SWP_NOACTIVATE,
                                        );
                                    }
                                }
                                
                            }
                            NATIVE_CHILD_PENDING
                                .lock()
                                .unwrap_or_else(|error| error.into_inner())
                                .retain(|value| *value != child);
                        }
                    }
                }
            });
        send
    })
}
fn apply_native_enabled() {
    #[cfg(windows)]
    {
        let blocked = u8::from(
            external_modal_active()
                || WRAPPER_MODAL_ACTIVE.load(std::sync::atomic::Ordering::Acquire),
        );
        if NATIVE_REQUESTED_BLOCKED.swap(blocked, std::sync::atomic::Ordering::Relaxed) == blocked {
            return;
        }
        if !NATIVE_REFRESH_PENDING.swap(true, std::sync::atomic::Ordering::Relaxed) {
            if native_mutations()
                .send(NativeMutation::RefreshRoot)
                .is_err()
            {
                NATIVE_REFRESH_PENDING.store(false, std::sync::atomic::Ordering::Relaxed);
                NATIVE_REQUESTED_BLOCKED.store(2, std::sync::atomic::Ordering::Relaxed);
            }
        }
    }
}

pub(crate) fn external_modal_active() -> bool {
    EXTERNAL_MODAL_COUNT.load(std::sync::atomic::Ordering::Relaxed) != 0
}
pub(crate) struct ExternalModal;
impl ExternalModal {
    pub(crate) fn acquire() -> Self {
        EXTERNAL_MODAL_COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        apply_native_enabled();
        Self
    }
}
impl Drop for ExternalModal {
    fn drop(&mut self) {
        EXTERNAL_MODAL_COUNT.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        apply_native_enabled();
    }
}
#[cfg(windows)]
fn remember_native_parent(ctx: &Context, viewport: ViewportId, owner: ViewportId) {
    let owner = ctx
        .data_mut(|data| data.get_temp::<isize>(Id::new(("qzartec-native-viewport-hwnd", owner))))
        .or_else(main_native_window);
    let handle = ctx.data_mut(|data| {
        data.get_temp::<isize>(Id::new(("qzartec-native-viewport-hwnd", viewport)))
    });
    if let Some(handle) = handle.filter(|handle| own_window(*handle)) {
        let handle = handle as windows_sys::Win32::Foundation::HWND;
        CURRENT_NATIVE_PARENT.store(handle as isize, std::sync::atomic::Ordering::Relaxed);
        if owner.is_some_and(|root| root != handle as isize && own_window(root)) {
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                GetWindowLongPtrW, GWLP_HWNDPARENT, GWL_EXSTYLE, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
            };
            let needs_update = unsafe {
                let style = GetWindowLongPtrW(handle, GWL_EXSTYLE);
                GetWindowLongPtrW(handle, GWLP_HWNDPARENT) != owner.unwrap_or(0)
                    || style & WS_EX_APPWINDOW as isize != 0
                    || style & WS_EX_TOOLWINDOW as isize != 0
            };
            if needs_update {
                let mut pending = NATIVE_CHILD_PENDING
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                if !pending.contains(&(handle as isize)) {
                    pending.push(handle as isize);
                    if native_mutations()
                        .send(NativeMutation::StyleChild {
                            child: handle as isize,
                            owner: owner.unwrap_or(0),
                        })
                        .is_err()
                    {
                        pending.retain(|value| *value != handle as isize);
                    }
                }
            }
        }
    }
}
pub(crate) fn file_dialog() -> rfd::FileDialog {
    #[cfg(windows)]
    let owner = {
        let foreground =
            unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() } as isize;
        own_window(foreground)
            .then_some(foreground)
            .or_else(main_native_window)
    };
    #[cfg(not(windows))]
    let owner = main_native_window();
    file_dialog_with_parent(owner)
}
pub(crate) fn file_dialog_for(ctx: &Context, viewport: ViewportId) -> rfd::FileDialog {
    let handle = viewport_native_window(ctx, viewport);
    file_dialog_with_parent(handle)
}

pub(crate) fn viewport_native_window(ctx: &Context, viewport: ViewportId) -> Option<isize> {
    ctx.data_mut(|data| {
        data.get_temp::<isize>(Id::new(("qzartec-native-viewport-hwnd", viewport)))
    })
}
fn file_dialog_with_parent(current: Option<isize>) -> rfd::FileDialog {
    let dialog = rfd::FileDialog::new();
    #[cfg(windows)]
    {
        use egui_winit::winit::raw_window_handle::{
            DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawDisplayHandle,
            RawWindowHandle, Win32WindowHandle, WindowHandle, WindowsDisplayHandle,
        };
        struct Parent(std::num::NonZeroIsize);
        impl HasWindowHandle for Parent {
            fn window_handle(&self) -> std::result::Result<WindowHandle<'_>, HandleError> {
                Ok(unsafe {
                    WindowHandle::borrow_raw(RawWindowHandle::Win32(Win32WindowHandle::new(self.0)))
                })
            }
        }
        impl HasDisplayHandle for Parent {
            fn display_handle(&self) -> std::result::Result<DisplayHandle<'_>, HandleError> {
                Ok(unsafe {
                    DisplayHandle::borrow_raw(
                        RawDisplayHandle::Windows(WindowsDisplayHandle::new()),
                    )
                })
            }
        }
        let handle = current
            .filter(|handle| own_window(*handle))
            .or_else(main_native_window);
        if let Some(handle) = handle.and_then(std::num::NonZeroIsize::new) {
            return dialog.set_parent(&Parent(handle));
        }
    }
    let _ = current;
    dialog
}

const MODAL_NEXT: &str = "codebase-modal-next";
const MODAL_HELD: &str = "codebase-modal-held";
#[derive(Clone)]
struct WindowInstance {
    id: ViewportId,
    title: String,
    modal: bool,
    closable: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct OwnerIdentity {
    pub viewport: ViewportId,
    pub generation: u64,
}
#[derive(Clone, Default)]
struct OwnerRegistry {
    next_generation: u64,
    windows: std::collections::HashMap<ViewportId, (u64, bool)>,
}
const OWNER_REGISTRY: &str = "logical-owner-generation-registry";

fn register_owner(ctx: &Context, viewport: ViewportId) {
    if viewport == ViewportId::ROOT {
        return;
    }
    ctx.data_mut(|data| {
        let mut registry = data
            .get_temp::<OwnerRegistry>(Id::new(OWNER_REGISTRY))
            .unwrap_or_default();
        if !registry
            .windows
            .get(&viewport)
            .is_some_and(|(_, live)| *live)
        {
            registry.next_generation = registry
                .next_generation
                .checked_add(1)
                .expect("owner generation exhausted");
            registry
                .windows
                .insert(viewport, (registry.next_generation, true));
        }
        data.insert_temp(Id::new(OWNER_REGISTRY), registry);
    });
}
fn close_owner(ctx: &Context, viewport: ViewportId) {
    if viewport == ViewportId::ROOT {
        return;
    }
    ctx.data_mut(|data| {
        if let Some(mut registry) = data.get_temp::<OwnerRegistry>(Id::new(OWNER_REGISTRY)) {
            if let Some((_, live)) = registry.windows.get_mut(&viewport) {
                *live = false;
            }
            data.insert_temp(Id::new(OWNER_REGISTRY), registry);
        }
    });
}
pub(crate) fn owner_identity(ctx: &Context, viewport: ViewportId) -> Option<OwnerIdentity> {
    if viewport == ViewportId::ROOT {
        return Some(OwnerIdentity {
            viewport,
            generation: 0,
        });
    }
    ctx.data(|data| {
        data.get_temp::<OwnerRegistry>(Id::new(OWNER_REGISTRY))
            .and_then(|registry| registry.windows.get(&viewport).copied())
            .and_then(|(generation, live)| {
                live.then_some(OwnerIdentity {
                    viewport,
                    generation,
                })
            })
    })
}
pub(crate) fn owner_identity_live(ctx: &Context, identity: OwnerIdentity) -> bool {
    owner_identity(ctx, identity.viewport) == Some(identity)
}

pub(crate) fn logical_viewport_alive(ctx: &Context, viewport: ViewportId) -> Option<bool> {
    if viewport == ViewportId::ROOT {
        return Some(true);
    }
    ctx.data(|data| {
        let previous = data.get_temp::<Vec<WindowInstance>>(Id::new("logical-windows-previous"));
        let current = data.get_temp::<Vec<WindowInstance>>(Id::new("logical-windows-next"));
        if current
            .as_ref()
            .is_some_and(|items| items.iter().any(|item| item.id == viewport))
            || previous
                .as_ref()
                .is_some_and(|items| items.iter().any(|item| item.id == viewport))
        {
            Some(true)
        } else {
            previous.map(|_| false)
        }
    })
}

pub(crate) fn windows_menu(ui: &mut Ui) {
    let windows = ui
        .ctx()
        .data_mut(|data| data.get_temp::<Vec<WindowInstance>>(Id::new("logical-windows-previous")))
        .unwrap_or_default();
    if windows.is_empty() {
        return;
    }
    let menu = ui.menu_button(
        crate::tr_format!("msg.fec04c07f534460a", windows.len()),
        |ui| {
            for window in windows {
                ui.horizontal(|ui| {
                    let caption = if window.modal {
                        crate::i18n::phrase(
                            "msg.02523fed127d6d5c",
                            &[("title", window.title.clone())],
                        )
                    } else {
                        window.title.clone()
                    };
                    let focus = ui.button(caption);
                    
                    if focus.clicked() {
                        focus_tool_viewport(ui.ctx(), window.id);
                        ui.close_menu();
                    }
                    let close = crate::ui_widgets::icon_button(
                        ui,
                        crate::ui_widgets::Icon::Close,
                        crate::i18n::text("msg.db9cc7b22ffdf323"),
                        false,
                        window.closable,
                    )
                    .on_hover_text(crate::i18n::text("msg.46e373e52b5bb66f"));
                    
                    if close.clicked() {
                        ui.ctx()
                            .send_viewport_cmd_to(window.id, egui::ViewportCommand::Close);
                        ui.close_menu();
                    }
                });
            }
        },
    );
    
}

pub(crate) struct FrameCompletion(Context);
pub(crate) fn frame_completion(ctx: &Context) -> FrameCompletion {
    FrameCompletion(ctx.clone())
}
impl Drop for FrameCompletion {
    fn drop(&mut self) {
        finish_frame(&self.0);
    }
}
fn surviving_owner(ctx: &Context, mut viewport: ViewportId) -> ViewportId {
    ctx.data(|data| {
        let live = data
            .get_temp::<Vec<WindowInstance>>(Id::new("logical-windows-next"))
            .unwrap_or_default();
        for _ in 0..32 {
            if viewport == ViewportId::ROOT || live.iter().any(|window| window.id == viewport) {
                return viewport;
            }
            viewport = data
                .get_temp::<ViewportId>(Id::new(("logical-window-owner", viewport)))
                .filter(|parent| *parent != viewport)
                .unwrap_or(ViewportId::ROOT);
        }
        ViewportId::ROOT
    })
}

fn focus_tool_viewport(ctx: &Context, viewport: ViewportId) {
    if ctx.input(|input| input.raw.viewports.contains_key(&viewport))
        && !modal_blocks_viewport(ctx, viewport)
    {
        ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Focus);
    }
}

pub(crate) fn focus_existing_dialog(ctx: &Context, id: Id) {
    focus_tool_viewport(ctx, ViewportId::from_hash_of(("codebase-dialog", id)));
}

fn restore_modeless_owner_before_close(ctx: &Context, viewport: ViewportId) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::{
            Input::KeyboardAndMouse::{IsWindowEnabled, SetFocus},
            WindowsAndMessaging::{GetForegroundWindow, IsWindowVisible, SetForegroundWindow},
        };
        if external_modal_active() {
            return;
        }
        let owner_viewport = ctx
            .data(|data| data.get_temp::<ViewportId>(Id::new(("logical-window-owner", viewport))))
            .unwrap_or(ViewportId::ROOT);
        let owner_viewport = surviving_owner(ctx, owner_viewport);
        let (closing, owner) = ctx.data_mut(|data| {
            let closing =
                data.get_temp::<isize>(Id::new(("qzartec-native-viewport-hwnd", viewport)));
            let owner =
                data.get_temp::<isize>(Id::new(("qzartec-native-viewport-hwnd", owner_viewport)));
            (closing, owner)
        });
        let Some(closing) = closing.filter(|handle| own_window(*handle)) else {
            return;
        };
        let Some(owner) = owner
            .filter(|handle| own_window(*handle))
            .or_else(main_native_window)
        else {
            return;
        };
        if owner == closing {
            return;
        }
        unsafe {
            if GetForegroundWindow() != closing as _
                || IsWindowVisible(owner as _) == 0
                || IsWindowEnabled(owner as _) == 0
            {
                return;
            }
            if SetForegroundWindow(owner as _) != 0 && GetForegroundWindow() == owner as _ {
                SetFocus(owner as _);
            }
        }
    }
    #[cfg(not(windows))]
    let _ = (ctx, viewport);
}

pub(crate) fn finish_frame(ctx: &Context) {
    ctx.data_mut(|data| {
        let current = data
            .get_temp::<Vec<WindowInstance>>(Id::new("logical-windows-next"))
            .unwrap_or_default();
        if let Some(mut registry) = data.get_temp::<OwnerRegistry>(Id::new(OWNER_REGISTRY)) {
            for (viewport, (_, live)) in &mut registry.windows {
                if !current.iter().any(|window| window.id == *viewport) {
                    *live = false;
                    data.remove::<bool>(Id::new(("restore-fullscreen-before-close", *viewport)));
                }
            }
            data.insert_temp(Id::new(OWNER_REGISTRY), registry);
        }
    });
    let closed_tools = ctx.data_mut(|data| {
        let previous = data
            .get_temp::<Vec<WindowInstance>>(Id::new("logical-windows-previous"))
            .unwrap_or_default();
        let current = data
            .get_temp::<Vec<WindowInstance>>(Id::new("logical-windows-next"))
            .unwrap_or_default();
        previous
            .into_iter()
            .filter(|window| !window.modal && !current.iter().any(|live| live.id == window.id))
            .map(|window| window.id)
            .collect::<Vec<_>>()
    });
    for viewport in closed_tools {
        restore_modeless_owner_before_close(ctx, viewport);
    }

    let (closed, active) = ctx.data_mut(|data| {
        let previous = data.get_temp::<ViewportId>(Id::new("modal-held-viewport"));
        let seen = data
            .get_temp::<Vec<ViewportId>>(Id::new("modal-next-seen"))
            .unwrap_or_default();
        let active = data
            .get_temp::<ViewportId>(Id::new("modal-next-viewport"))
            .filter(|id| seen.contains(id))
            .or_else(|| seen.last().copied());
        (previous.filter(|id| !seen.contains(id)), active)
    });
    if active.is_none()
        && !external_modal_active()
        && ctx.data_mut(|data| {
            data.get_temp::<bool>(Id::new("deferred-application-close"))
                .unwrap_or(false)
        })
    {
        ctx.data_mut(|data| data.insert_temp(Id::new("deferred-application-close"), false));
        close_application(ctx);
    }
    let Some(closed) = closed else {
        return;
    };
    let blocked = active.is_some() || external_modal_active();
    WRAPPER_MODAL_ACTIVE.store(blocked, std::sync::atomic::Ordering::Release);
    #[cfg(windows)]
    {
        let closed_owner_viewport = ctx.data_mut(|data| {
            data.get_temp::<ViewportId>(Id::new(("logical-window-owner", closed)))
        });
        if let Some(closed_owner_vp) = closed_owner_viewport {
            let root = main_native_window().unwrap_or(0);
            if let Some(closed_owner_hwnd) = ctx
                .data_mut(|data| {
                    data.get_temp::<isize>(Id::new((
                        "qzartec-native-viewport-hwnd",
                        closed_owner_vp,
                    )))
                })
                .filter(|handle| *handle != root && own_window(*handle))
            {
                if let Ok(mut guard) = disabled_non_root_owners().lock() {
                    guard.retain(|(hwnd, _)| *hwnd != closed_owner_hwnd);
                }
                let _ = native_mutations().send(NativeMutation::EnableOwner {
                    owner: closed_owner_hwnd,
                });
            }
        }
    }
    #[cfg(windows)]
    if !blocked {
        MODAL_GENERATION.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        if let Ok(mut guard) = disabled_non_root_owners().lock() {
            guard.clear();
        }
    }
    #[cfg(windows)]
    if !external_modal_active() {
        use windows_sys::Win32::UI::{
            Input::KeyboardAndMouse::{EnableWindow, SetFocus},
            WindowsAndMessaging::{GetForegroundWindow, SetForegroundWindow},
        };
        let closing = ctx.data_mut(|data| {
            data.get_temp::<isize>(Id::new(("qzartec-native-viewport-hwnd", closed)))
        });
        let owner_viewport = active
            .or_else(|| {
                ctx.data_mut(|data| {
                    data.get_temp::<ViewportId>(Id::new(("logical-window-owner", closed)))
                })
            })
            .unwrap_or(ViewportId::ROOT);
        let owner_viewport = surviving_owner(ctx, owner_viewport);
        let owner = ctx
            .data_mut(|data| {
                data.get_temp::<isize>(Id::new(("qzartec-native-viewport-hwnd", owner_viewport)))
            })
            .or_else(main_native_window);
        if let Some(owner) = owner.filter(|handle| own_window(*handle)) {
            unsafe {
                if !blocked {
                    if let Some(root) = main_native_window() {
                        EnableWindow(root as _, 1);
                    }
                }
                EnableWindow(owner as _, 1);
                if closing.is_some_and(|handle| GetForegroundWindow() == handle as _) {
                    if let Some(active) = active {
                        ctx.send_viewport_cmd_to(active, egui::ViewportCommand::Visible(true));
                        ctx.send_viewport_cmd_to(active, egui::ViewportCommand::Focus);
                    }
                    if SetForegroundWindow(owner as _) != 0 && GetForegroundWindow() == owner as _ {
                        SetFocus(owner as _);
                    }
                }
            }
        }
        NATIVE_REQUESTED_BLOCKED.store(u8::from(blocked), std::sync::atomic::Ordering::Relaxed);
        if !blocked {
            let _ = native_mutations().send(NativeMutation::RefreshRoot);
            refresh_own_window_cursor();
        }
    }
    let _ = closed;
}
pub fn begin_frame(ctx: &Context) {
    if ctx.input(|input| input.viewport().close_requested())
        && !modal_blocks_viewport(ctx, ctx.viewport_id())
        && !ctx.data_mut(|data| {
            data.get_temp::<bool>(Id::new("approved-application-close"))
                .unwrap_or(false)
        })
    {
        ctx.data_mut(|data| {
            let next = data
                .get_temp::<u64>(Id::new("application-exit-generation"))
                .unwrap_or(0)
                .wrapping_add(1);
            data.insert_temp(Id::new("application-exit-generation"), next);
        });
    }
    ctx.data_mut(|data| {
        let current = data
            .get_temp::<Vec<WindowInstance>>(Id::new("logical-windows-next"))
            .unwrap_or_default();
        data.insert_temp(Id::new("logical-windows-previous"), current);
        data.insert_temp(
            Id::new("logical-windows-next"),
            Vec::<WindowInstance>::new(),
        );
    });
    let held = ctx.data_mut(|data| {
        let held = data.get_temp::<bool>(Id::new(MODAL_NEXT)).unwrap_or(false);
        data.insert_temp(Id::new(MODAL_NEXT), false);
        data.insert_temp(Id::new(MODAL_HELD), held);
        let seen = data
            .get_temp::<Vec<ViewportId>>(Id::new("modal-next-seen"))
            .unwrap_or_default();
        data.insert_temp(Id::new("modal-previous-seen"), seen.clone());
        data.insert_temp(Id::new("modal-next-seen"), Vec::<ViewportId>::new());
        let active = data
            .get_temp::<ViewportId>(Id::new("modal-next-viewport"))
            .filter(|id| seen.contains(id))
            .or_else(|| {
                data.get_temp::<Vec<ViewportId>>(Id::new("modal-suspended"))
                    .unwrap_or_default()
                    .into_iter()
                    .rev()
                    .find(|id| seen.contains(id))
            })
            .or_else(|| seen.first().copied());
        data.remove::<ViewportId>(Id::new("modal-next-viewport"));
        data.remove::<ViewportId>(Id::new("modal-held-viewport"));
        if let Some(active) = active {
            data.insert_temp(Id::new("modal-held-viewport"), active);
        }
        held
    });
    let was_held = WRAPPER_MODAL_ACTIVE.swap(held, std::sync::atomic::Ordering::Release);
    if !held {
        CURRENT_NATIVE_PARENT.store(0, std::sync::atomic::Ordering::Relaxed);
        #[cfg(windows)]
        if was_held {
            MODAL_GENERATION.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            if let Ok(mut guard) = disabled_non_root_owners().lock() {
                guard.clear();
            }
            if !external_modal_active() {
                NATIVE_REQUESTED_BLOCKED.store(2, std::sync::atomic::Ordering::Relaxed);
                let _ = native_mutations().send(NativeMutation::RefreshRoot);
            }
        }
    }
    #[cfg(not(windows))]
    let _ = was_held;
    apply_native_enabled();
    let held = held || external_modal_active();
    ctx.data_mut(|data| data.insert_temp(Id::new(MODAL_HELD), held));
    if held {
        #[cfg(not(windows))]
        {
            let active_modal =
                ctx.data(|data| data.get_temp::<ViewportId>(Id::new("modal-held-viewport")));
            let root_clicked = ctx.input(|input| input.pointer.any_pressed());
            if root_clicked {
                if let Some(active) = active_modal {
                    ctx.send_viewport_cmd_to(active, egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd_to(active, egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd_to(active, egui::ViewportCommand::Focus);
                    ctx.send_viewport_cmd_to(
                        active,
                        egui::ViewportCommand::RequestUserAttention(
                            egui::UserAttentionType::Informational,
                        ),
                    );
                }
            }
            if ctx.viewport_id() == ViewportId::ROOT {
                let screen = ctx.screen_rect();
                egui::Area::new(Id::new("quasar-linux-modal-scrim"))
                    .order(egui::Order::Foreground)
                    .fixed_pos(screen.min)
                    .interactable(false)
                    .show(ctx, |ui| {
                        ui.painter().rect_filled(
                            screen,
                            0.0,
                            egui::Color32::from_black_alpha(80),
                        );
                    });
            }
        }
        if ctx.input(|input| input.viewport().close_requested()) {
            let approved = ctx.data_mut(|data| {
                let approved = data
                    .get_temp::<bool>(Id::new("approved-application-close"))
                    .unwrap_or(false);
                data.remove::<bool>(Id::new("approved-application-close"));
                approved
            });
            if !approved {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
        }
        ctx.input_mut(|input| {
            input.events.clear();
            input.pointer = Default::default();
            input.modifiers = Default::default();
        });
    }
}
fn claim_modal(ctx: &Context, viewport: ViewportId, confirmation: bool) -> bool {
    let was_active = WRAPPER_MODAL_ACTIVE.swap(true, std::sync::atomic::Ordering::Release);
    #[cfg(windows)]
    if !was_active {
        MODAL_GENERATION.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        if let Ok(mut guard) = disabled_non_root_owners().lock() {
            guard.clear();
        }
    }
    #[cfg(not(windows))]
    let _ = was_active;
    apply_native_enabled();
    ctx.data_mut(|data| {
        let mut seen = data
            .get_temp::<Vec<ViewportId>>(Id::new("modal-next-seen"))
            .unwrap_or_default();
        if !seen.contains(&viewport) {
            seen.push(viewport);
        }
        let previous = data
            .get_temp::<Vec<ViewportId>>(Id::new("modal-previous-seen"))
            .unwrap_or_default();
        let active = data
            .get_temp::<ViewportId>(Id::new("modal-next-viewport"))
            .or_else(|| data.get_temp::<ViewportId>(Id::new("modal-held-viewport")));
        let replacing = confirmation
            && !previous.contains(&viewport)
            && active.is_some_and(|id| id != viewport);
        if replacing {
            let mut suspended = data
                .get_temp::<Vec<ViewportId>>(Id::new("modal-suspended"))
                .unwrap_or_default();
            if let Some(parent) = active {
                if !suspended.contains(&parent) {
                    suspended.push(parent);
                }
            }
            data.insert_temp(Id::new("modal-suspended"), suspended);
        }
        let active = if active.is_none() || replacing {
            viewport
        } else {
            active.unwrap()
        };
        data.insert_temp(Id::new("modal-next-seen"), seen);
        data.insert_temp(Id::new("modal-next-viewport"), active);
        data.insert_temp(Id::new(MODAL_NEXT), true);
        active == viewport
    })
}

pub fn close_application(ctx: &Context) {
    ctx.data_mut(|data| data.insert_temp(Id::new("approved-application-close"), true));
    ctx.send_viewport_cmd_to(ViewportId::ROOT, egui::ViewportCommand::Close);
}
pub(crate) fn application_exit_generation(ctx: &Context) -> u64 {
    ctx.data_mut(|data| {
        data.get_temp::<u64>(Id::new("application-exit-generation"))
            .unwrap_or(0)
    })
}
pub(crate) fn request_application_close(ctx: &Context) {
    ctx.data_mut(|data| data.insert_temp(Id::new("deferred-application-close"), true));
    ctx.request_repaint();
}
pub(crate) fn cancel_application_close(ctx: &Context) {
    ctx.data_mut(|data| {
        data.insert_temp(Id::new("deferred-application-close"), false);
        let next = data
            .get_temp::<u64>(Id::new("application-exit-generation"))
            .unwrap_or(0)
            .wrapping_add(1);
        data.insert_temp(Id::new("application-exit-generation"), next);
    });
}

pub(crate) fn can_finalize_application_close(ctx: &Context) -> bool {
    if ctx.viewport_id() != ViewportId::ROOT
        || !ctx.input(|input| input.viewport().close_requested())
        || external_modal_active()
    {
        return false;
    }
    ctx.data(|data| {
        !data.get_temp::<bool>(Id::new(MODAL_NEXT)).unwrap_or(false)
            && data
                .get_temp::<Vec<ViewportId>>(Id::new("modal-next-seen"))
                .is_none_or(|seen| seen.is_empty())
    })
}

pub fn modal_is_open(ctx: &Context) -> bool {
    if external_modal_active() {
        return true;
    }
    let current_viewport = ctx.viewport_id();
    ctx.data_mut(|data| {
        let held = data.get_temp::<bool>(Id::new(MODAL_HELD)).unwrap_or(false);
        let owner = data
            .get_temp::<ViewportId>(Id::new("modal-next-viewport"))
            .or_else(|| data.get_temp::<ViewportId>(Id::new("modal-held-viewport")));
        held && owner.is_none_or(|owner| owner != current_viewport)
    })
}
pub(crate) fn modal_blocks_viewport(ctx: &Context, viewport: ViewportId) -> bool {
    if external_modal_active() {
        return true;
    }
    ctx.data(|data| {
        let active = data.get_temp::<bool>(Id::new(MODAL_NEXT)).unwrap_or(false)
            || data.get_temp::<bool>(Id::new(MODAL_HELD)).unwrap_or(false);
        let owner = data
            .get_temp::<ViewportId>(Id::new("modal-next-viewport"))
            .or_else(|| data.get_temp::<ViewportId>(Id::new("modal-held-viewport")));
        active && owner.is_none_or(|owner| owner != viewport)
    })
}

pub fn native_modal(ctx: &Context) -> bool {
    let id = Id::new(("native-dialog-modal", ctx.viewport_id()));
    ctx.data_mut(|data| data.get_temp::<bool>(id).unwrap_or(false))
}

pub(crate) fn fit_position(position: egui::Pos2, size: Vec2, work: egui::Rect) -> egui::Pos2 {
    egui::pos2(
        position
            .x
            .clamp(work.left(), (work.right() - size.x).max(work.left())),
        position
            .y
            .clamp(work.top(), (work.bottom() - size.y).max(work.top())),
    )
}


const MODAL_MIN_WIDTH: f32 = 680.;

pub struct Window<'a> {
    title: String,
    id: Id,
    open: Option<&'a mut bool>,
    restore_fullscreen_before_close: bool,
    close_on_escape: bool,
    size: Vec2,
    fixed_height: bool,
    body_scroll: bool,
    always_on_top: bool,
    owner_only: bool,
    resizable: bool,
    enabled: bool,
    modal: bool,
    confirmation: bool,
    owner: Option<ViewportId>,
    modal_min_width: f32,
}
fn native_scroll_body<R>(
    ui: &mut Ui,
    id: Id,
    max_height: f32,
    contents: impl FnOnce(&mut Ui) -> R,
) -> egui::scroll_area::ScrollAreaOutput<R> {
    ui.scope(|ui| {
        ui.spacing_mut().scroll.floating = false;
        egui::ScrollArea::both()
            .id_salt(("native-dialog-body", id))
            .auto_shrink([false, true])
            .max_height(max_height)
            .show(ui, |ui| {
                ui.set_max_width((ui.available_width() - 1.).max(1.));
                contents(ui)
            })
    })
    .inner
}



impl<'a> Window<'a> {
    pub fn new(title: impl Into<String>) -> Self {
        let title = title.into();
        let id = Id::new(crate::i18n::legacy_window_title(&title));
        let title = crate::i18n::text(&title).to_owned();
        Self::with_title(title, id)
    }
    pub fn new_display(title: impl Into<String>) -> Self {
        let title = title.into();
        let id = Id::new(&title);
        Self::with_title(title, id)
    }
    fn with_title(title: String, id: Id) -> Self {
        Self {
            title,
            id,
            open: None,
            restore_fullscreen_before_close: false,
            close_on_escape: true,
            size: egui::vec2(400.0, 100.0),
            fixed_height: false,
            body_scroll: true,
            always_on_top: false,
            owner_only: false,
            resizable: true,
            enabled: true,
            modal: false,
            confirmation: false,
            owner: None,
            modal_min_width: MODAL_MIN_WIDTH,
        }
    }
    pub fn always_on_top(mut self, enabled: bool) -> Self {
        self.always_on_top = enabled;
        self
    }
    pub(crate) fn cancel_deferred_fullscreen_close(&self, ctx: &Context) {
        let viewport = self.viewport_id();
        let id = Id::new(("restore-fullscreen-before-close", viewport));
        let was_pending = ctx.data_mut(|data| {
            let pending = data.get_temp::<bool>(id).unwrap_or(false);
            data.remove::<bool>(id);
            pending
        });
        if was_pending {
            ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::CancelClose);
        }
    }

    pub fn close_on_escape(mut self, enabled: bool) -> Self {
        self.close_on_escape = enabled;
        self
    }
    pub fn body_scroll(mut self, enabled: bool) -> Self {
        self.body_scroll = enabled;
        self
    }
    pub fn id(mut self, id: Id) -> Self {
        self.id = id;
        self
    }
    pub fn display_name(mut self, name: &str) -> Self {
        if !name.trim().is_empty() {
            self.title = format!("{} · {name}", self.title);
        }
        self
    }
    pub fn owner(mut self, owner: ViewportId) -> Self {
        self.owner = Some(owner);
        self
    }
    pub fn open(mut self, open: &'a mut bool) -> Self {
        self.open = Some(open);
        self
    }
    pub(crate) fn restore_fullscreen_before_close(mut self) -> Self {
        self.restore_fullscreen_before_close = true;
        self
    }
    pub(crate) fn viewport_id(&self) -> ViewportId {
        ViewportId::from_hash_of(("codebase-dialog", self.id))
    }
    pub fn default_width(mut self, width: f32) -> Self {
        self.size.x = width;
        self
    }
    pub fn modal_min_width(mut self, width: f32) -> Self {
        self.modal_min_width = width.max(220.);
        self
    }
    pub fn default_size(mut self, size: impl Into<Vec2>) -> Self {
        self.size = size.into();
        self.fixed_height = true;
        self
    }
    pub fn resizable(mut self, enabled: bool) -> Self {
        self.resizable = enabled;
        self
    }
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
    pub fn collapsible(self, _enabled: bool) -> Self {
        self
    }
    pub fn modal(mut self, enabled: bool) -> Self {
        self.modal = enabled;
        self.confirmation = enabled;
        self
    }
    pub fn owner_modal(mut self, enabled: bool) -> Self {
        self.owner_only = true;
        self.modal(enabled)
    }

    fn is_topmost(&self) -> bool {
        self.always_on_top || (self.modal && !self.owner_only)
    }

    pub fn anchor(self, _: egui::Align2, _: Vec2) -> Self {
        self
    }
    fn initial_size(&self, maximum: Vec2, action_width: f32) -> Vec2 {
        let floor = if self.modal { self.modal_min_width } else { 0. };
        egui::vec2(self.size.x.max(action_width).max(floor), self.size.y)
            .min(maximum)
            .max(egui::vec2(220., 80.).min(maximum))
    }
    pub(crate) fn focus_existing(&self, ctx: &Context) {
        focus_existing_dialog(ctx, self.id);
    }

    pub(crate) fn request_modeless_close(&self, ctx: &Context) -> bool {
        let viewport = self.viewport_id();
        if ctx.embed_viewports() || !ctx.input(|input| input.raw.viewports.contains_key(&viewport)) {
            return false;
        }
        if !self.modal
            && !ctx.data(|data| data.get_temp::<bool>(Id::new(("native-dialog-modal", viewport))).unwrap_or(false))
            && !modal_blocks_viewport(ctx, ctx.viewport_id())
        {
            ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Close);
        }
        true
    }

    pub(crate) fn pending_native_error(&self, ctx: &Context) -> Option<String> {
        let viewport = self.viewport_id();
        ctx.data(|data| {
            data.get_temp::<String>(Id::new(("qzartec-native-viewport-error", viewport)))
        })
    }

    pub fn show<R>(
        mut self,
        ctx: &Context,
        contents: impl FnOnce(&mut Ui) -> R,
    ) -> Option<InnerResponse<Option<R>>> {
        let mut open = self.open.as_deref().copied().unwrap_or(true);
        if !open {
            self.cancel_deferred_fullscreen_close(ctx);
            return None;
        }
        let external_blocked = external_modal_active();
        let viewport = self.viewport_id();
        let failure = ctx.data_mut(|data| {
            let id = Id::new(("qzartec-native-viewport-error", viewport));
            let failure = data.get_temp::<String>(id);
            data.remove::<String>(id);
            failure
        });
        if let Some(error) = failure {
            self.cancel_deferred_fullscreen_close(ctx);
            if let Some(open) = self.open.as_deref_mut() {
                *open = false;
            }
            crate::ui_widgets::notify(
                ctx,
                self.id.with("native-window-error"),
                &crate::tr_format!("msg.7b83636d908d59ed", title = &self.title, error = error),
            );
            return None;
        }
        
        register_owner(ctx, viewport);
        let owner = self.owner.unwrap_or_else(|| ctx.viewport_id());
        ctx.data_mut(|data| data.insert_temp(Id::new(("logical-window-owner", viewport)), owner));
        ctx.data_mut(|data| {
            let mut windows = data
                .get_temp::<Vec<WindowInstance>>(Id::new("logical-windows-next"))
                .unwrap_or_default();
            if !windows.iter().any(|window| window.id == viewport) {
                windows.push(WindowInstance {
                    id: viewport,
                    title: self.title.clone(),
                    modal: self.modal,
                    closable: self.open.is_some(),
                });
            }
            data.insert_temp(Id::new("logical-windows-next"), windows);
        });
        let mut hidden = false;
        if self.modal && !ctx.embed_viewports() && !claim_modal(ctx, viewport, self.confirmation) {
            let suspended = ctx.data_mut(|data| {
                data.get_temp::<Vec<ViewportId>>(Id::new("modal-suspended"))
                    .unwrap_or_default()
                    .contains(&viewport)
            });
            if !suspended {
                return None;
            }
            hidden = true;
        }
        let placement_key = format!("{:016x}", self.id.value());
        let state_id = Id::new(("dialog-placement-state", self.id));
        let persist = !self.modal && !ctx.embed_viewports();
        let saved = if persist {
            load_placement_async(ctx, &placement_key);
            if !placement_loaded(&placement_key) {
                return None;
            }
            load_placement(&placement_key)
        } else {
            None
        };

        let zoom = ctx.zoom_factor();
        let (parent, parent_scale, monitor_size, exists) = ctx.input(|input| {
            let root = input.raw.viewports.get(&ViewportId::ROOT);
            let parent = input.raw.viewports.get(&owner).or(root);
            (
                parent.and_then(|info| info.outer_rect),
                parent.and_then(|info| info.native_pixels_per_point).unwrap_or(1.)
                    * zoom,
                parent.and_then(|info| info.monitor_size),
                input.raw.viewports.contains_key(&viewport),
            )
        });
        let root_work = if ctx.embed_viewports() {
            ctx.screen_rect() * parent_scale
        } else {
            parent
                .and_then(|rect| native_work_area(rect.center() * parent_scale))
                .unwrap_or_else(|| egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    monitor_size.unwrap_or(egui::vec2(1920., 1080.)) * parent_scale,
                ))
        };
        let saved_monitor = saved
            .and_then(SavedPlacement::position)
            .and_then(|point| {
                #[cfg(windows)]
                return native_work_area_with_scale(point)
                    .map(|(work, dpi)| (work, dpi * ctx.zoom_factor()));
                #[cfg(not(windows))]
                native_work_area(point).map(|work| (work, parent_scale))
            });
        let room = |work: egui::Rect, scale: f32| {
            (work.size() / scale - egui::vec2(32., 80.)).max(egui::vec2(80., 40.))
        };
        let maximum = room(root_work, parent_scale);
        let minimum = if self.fixed_height {
            egui::vec2(self.size.x.min(360.), self.size.y.min(320.))
        } else {
            egui::vec2(220., 80.)
        };
        let mut state = ctx
            .data_mut(|data| data.get_temp::<PlacementState>(state_id))
            .filter(|_| exists)
            .unwrap_or_else(|| {
                let restored_size = persist && self.resizable;
                let restored_size = restored_size
                    .then(|| saved.and_then(SavedPlacement::inner_size))
                    .flatten()
                    .map(|size| size / ctx.zoom_factor());
                let (work, scale) = saved_monitor.unwrap_or((root_work, parent_scale));
                let desired = restored_size
                    .unwrap_or_else(|| self.initial_size(room(work, scale), 0.))
                    .max(minimum);
                let frame = egui::vec2(16., 39.);
                let restored = restored_window_rect(
                    (desired + frame) * scale,
                    saved,
                    saved_monitor.map(|pair| pair.0),
                );
                let (initial, planned_position) = restored.map_or_else(
                    || {
                        let initial = desired.min(maximum);
                        (initial, root_work.center() - (initial + frame) * parent_scale * 0.5)
                    },
                    |rect| (desired, rect.min),
                );
                PlacementState {
                    initial,
                    planned_position,
                    first_geometry: true,
                    initial_settle_frames: 0,
                    auto_height: !self.fixed_height && restored_size.is_none(),
                    positioned: restored.is_some(),
                    expected_position: None,
                    last_position: None,
                    expected_size: None,
                    last_size: None,
                    auto_resize_count: 0,
                    last_measured: Vec2::ZERO,
                }
            });
        let initial = state.initial;
        let builder_maximum = maximum.max(initial);
        let mut builder = egui::ViewportBuilder::default()
            .with_app_id(crate::LINUX_APP_ID)
            .with_icon(crate::window_icon())
            .with_title(&self.title)
            .with_decorations(true)
            .with_taskbar(false)
            .with_visible(!hidden)
            .with_inner_size(initial)
            .with_min_inner_size(minimum.min(builder_maximum))
            .with_resizable(self.resizable)
            .with_close_button(self.open.is_some())
            .with_max_inner_size(builder_maximum);
        if self.is_topmost() {
            builder = builder.with_window_level(egui::WindowLevel::AlwaysOnTop);
        }
        if self.modal {
            builder = builder.with_minimize_button(false);
        }
        if !exists && parent.is_some() {
            ctx.data_mut(|data| {
                data.remove::<bool>(Id::new(("restore-fullscreen-before-close", viewport)));
            });
            #[cfg(windows)]
            let placement_scale = unsafe {
                windows_sys::Win32::UI::HiDpi::GetDpiForSystem().max(96) as f32 / 96.
            } * ctx.zoom_factor();
            #[cfg(not(windows))]
            let placement_scale = parent_scale;
            builder = builder.with_position(state.planned_position / placement_scale);
        }
        if !exists && self.modal && !hidden {
            ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Focus);
        }
        #[cfg(target_os = "linux")]
        ctx.data_mut(|data| {
            let id = Id::new(("quasar-wayland-modal-owner", viewport));
            if self.modal {
                data.insert_temp(id, owner);
            } else {
                data.remove::<ViewportId>(id);
            }
        });
        let mut contents = Some(contents);
        let mut result = None;
        
        ctx.show_viewport_immediate(viewport, builder, |ctx, class| {
            
            let Some(contents) = contents.take() else {
                
                return;
            };
            
            let modal_key = Id::new(("native-dialog-modal", ctx.viewport_id()));
            if class == egui::ViewportClass::Embedded {
                ctx.data_mut(|data| data.insert_temp(modal_key, false));
                let embedded_enabled = self.enabled && !external_blocked;
                let escape_suppressed = ctx.data(|data| {
                    data.get_temp::<bool>(Id::new(("suppress-escape-close", ctx.viewport_id())))
                        .unwrap_or(false)
                });
                if self.confirmation
                    && !escape_suppressed
                    && self.open.is_some()
                    && embedded_enabled
                    && ctx.input_mut(|input| {
                        input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                    })
                {
                    open = false;
                    return;
                }
                let window = egui::Window::new(&self.title)
                    .id(self.id)
                    .default_size(initial)
                    .max_size(maximum)
                    .vscroll(self.body_scroll)
                    .resizable(self.resizable)
                    .enabled(embedded_enabled);
                result = if self.open.is_some() {
                    window.open(&mut open).show(ctx, contents)
                } else {
                    window.show(ctx, contents)
                };
                return;
            }
            #[cfg(windows)]
            if !hidden {
                remember_native_parent(ctx, viewport, owner);
                if self.modal {
                    let native_owner = ctx
                        .data_mut(|data| {
                            data.get_temp::<isize>(Id::new(("qzartec-native-viewport-hwnd", owner)))
                        })
                        .or_else(main_native_window);
                    let root = main_native_window().unwrap_or(0);
                    if let Some(native_owner) = native_owner.filter(|handle| *handle != root && own_window(*handle)) {
                        let generation = MODAL_GENERATION.load(std::sync::atomic::Ordering::Acquire);
                        let should_send = disabled_non_root_owners()
                            .lock()
                            .map(|mut guard| guard.insert((native_owner, generation)))
                            .unwrap_or(false);
                        if should_send {
                            let _ = native_mutations().send(NativeMutation::DisableOwner {
                                owner: native_owner,
                                generation,
                            });
                        }
                    }
                }
            }
            
            let scale = ctx.pixels_per_point();
            let geometry = ctx.input(|input| {
                let window = input.viewport();
                (
                    window.outer_rect,
                    window.inner_rect,
                    window.minimized,
                    window.maximized,
                    window.fullscreen,
                )
            });
            let (outer, inner, minimized, maximized, fullscreen) = geometry;
            let normal =
                minimized != Some(true) && maximized != Some(true) && fullscreen != Some(true);
            let outer = outer.map(|rect| rect * scale);
            let work = outer
                .and_then(|rect| native_work_area(rect.center()))
                .unwrap_or(root_work);
            let decoration = outer
                .zip(inner)
                .map_or(egui::vec2(16., 39.) * scale, |(outer, inner)| {
                    (outer.size() - inner.size() * scale).max(Vec2::ZERO)
                });
            let reserved = if outer.is_none() {
                let native_scale = ctx.input(|input| input.viewport().native_pixels_per_point);
                egui::vec2(32., 80.) * native_scale.unwrap_or(1.)
            } else {
                decoration
            };
            let maximum = ((work.size() - reserved) / scale).max(Vec2::splat(1.));
            let adjust_geometry = normal && !native_window_dragging();
            let current = inner.map_or_else(|| ctx.screen_rect().size(), |rect| rect.size());
            let zoom = ctx.zoom_factor();
            if adjust_geometry && current.is_finite() && current.x > 1. && current.y > 1. {
                let size = current * zoom;
                if let Some(last) = state.last_size {
                    if should_disable_auto_height(
                        self.resizable,
                        outer.is_some(),
                        state.initial_settle_frames,
                        last,
                        size,
                        state.expected_size,
                    ) {
                        state.auto_height = false;
                    }
                }
                state.initial_settle_frames = state.initial_settle_frames.saturating_add(1);
                state.last_size = Some(size);
                if let Some(outer) = outer {
                    if state.last_position.is_some_and(|last| last.distance(outer.min) > 2.)
                        && !state.expected_position.is_some_and(|point| point.distance(outer.min) <= 2.)
                    {
                        state.positioned = true;
                    }
                    state.last_position = Some(outer.min);
                }
            }
            
            if self.modal && !hidden {
                ctx.data_mut(|data| {
                    data.insert_temp(Id::new(MODAL_NEXT), true);
                    data.insert_temp(Id::new("modal-next-viewport"), viewport);
                });
            }
            let blocked = modal_blocks_viewport(ctx, viewport);
            let enabled = self.enabled && !blocked;
            if !enabled {
                ctx.input_mut(|input| {
                    input.events.clear();
                    input.pointer = Default::default();
                    input.modifiers = Default::default();
                });
            }
            ctx.data_mut(|data| data.insert_temp(modal_key, self.modal));
            
            let escape_suppressed = ctx.data(|data| {
                data.get_temp::<bool>(Id::new(("suppress-escape-close", viewport)))
                    .unwrap_or(false)
            });
            let escape_close = self.close_on_escape
                && !escape_suppressed
                && self.open.is_some()
                && enabled
                && ctx
                    .input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
            let close_requested = ctx.input(|input| input.viewport().close_requested()) || escape_close;
            let restore_id = Id::new(("restore-fullscreen-before-close", viewport));
            let restoring = self.restore_fullscreen_before_close
                && ctx.data(|data| data.get_temp::<bool>(restore_id).unwrap_or(false));
            if close_requested && blocked {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            } else if close_requested || restoring {
                if self.open.is_some() {
                    if self.restore_fullscreen_before_close
                        && ctx.input(|input| input.viewport().fullscreen == Some(true))
                    {
                        if !restoring {
                            ctx.data_mut(|data| data.insert_temp(restore_id, true));
                            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
                        }
                        ctx.request_repaint_of(owner);
                        return;
                    }
                    if restoring {
                        ctx.data_mut(|data| data.remove::<bool>(restore_id));
                    }
                    if !self.modal {
                        restore_modeless_owner_before_close(ctx, viewport);
                    }
                    open = false;
                    return;
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
            
            let mut measured = Vec2::ZERO;
            let footer_reserved = ctx.data(|data| {
                data.get_temp::<f32>(Id::new(("dialog-footer-reserved", viewport)))
            });
            ctx.data_mut(|data| {
                data.insert_temp(Id::new(("dialog-max-inner-width", viewport)), maximum.x);
                data.remove::<f32>(Id::new(("dialog-action-width", viewport)));
                data.insert_temp(Id::new(("dialog-footer-seen", viewport)), false);
                data.remove::<egui::Rect>(Id::new(("dialog-footer-rect", viewport)));
            });
            if let Some(footer_height) = footer_reserved {
                let clamped = footer_height
                    .max(crate::ui_widgets::CONTROL)
                    .min((ctx.screen_rect().height() - 40.0).max(crate::ui_widgets::CONTROL));
                egui::TopBottomPanel::bottom(Id::new(("native-dialog-footer-slot", self.id)))
                    .frame(
                        egui::Frame::none()
                            .fill(ctx.style().visuals.window_fill)
                            .inner_margin(egui::Margin {
                                left: 12.0,
                                right: 12.0,
                                top: 0.0,
                                bottom: 12.0,
                            }),
                    )
                    .show_separator_line(false)
                    .exact_height(clamped + 12.0)
                    .show(ctx, |ui| {
                        let slot = ui.max_rect();
                        ctx.data_mut(|data| {
                            data.insert_temp(Id::new(("dialog-footer-rect", viewport)), slot);
                        });
                    });
            }
            let response = egui::CentralPanel::default()
                .frame(
                    egui::Frame::none()
                        .fill(ctx.style().visuals.window_fill)
                        .inner_margin(12.0),
                )
                .show(ctx, |ui| {
                    if !self.fixed_height {
                        let footer_h = footer_reserved.map_or(0.0, |h| h + 12.0);
                        ui.set_max_height((maximum.y - 24.0 - footer_h).max(40.0));
                    }
                    ui.add_enabled_ui(enabled, |ui| {
                        let body_height = if self.fixed_height {
                            ui.available_height()
                        } else {
                            let footer_h = footer_reserved.map_or(0.0, |h| h + 12.0);
                            ui.available_height()
                                .min((maximum.y - 24.0 - footer_h).max(40.0))
                                .max(40.0)
                        };
                        let render = |ui: &mut Ui| {
                            
                            let response = ui.vertical(contents);
                            
                            measured = response.response.rect.size();
                            response.inner
                        };
                        if self.body_scroll {
                            native_scroll_body(ui, self.id, body_height, render).inner
                        } else {
                            render(ui)
                        }
                    })
                    .inner
                });
            let footer_seen = ctx.data(|data| {
                data.get_temp::<bool>(Id::new(("dialog-footer-seen", viewport)))
                    .unwrap_or(false)
            });
            if !footer_seen && footer_reserved.is_some() {
                ctx.data_mut(|data| {
                    data.remove::<f32>(Id::new(("dialog-footer-reserved", viewport)));
                });
            }
            crate::ui_widgets::show_notifications(ctx);
            
            
            
            if adjust_geometry {
                let action_width = ctx
                    .data(|data| data.get_temp::<f32>(Id::new(("dialog-action-width", viewport))))
                    .unwrap_or(0.);
                let footer_extra = if footer_seen && footer_reserved.is_some() {
                    ctx.data(|data| {
                        data.get_temp::<f32>(Id::new(("dialog-footer-reserved", viewport)))
                    })
                    .unwrap_or(crate::ui_widgets::CONTROL)
                        + 12.0
                } else {
                    0.0
                };
                let height = if state.auto_height {
                    (measured.y + 24. + footer_extra).max(80.)
                } else {
                    current.y
                };
                let size = egui::vec2(current.x.max(action_width), height).min(maximum);
                let wants_resize = auto_size_needs_resize(current, size);
                if !wants_resize {
                    if (measured - state.last_measured).length() > AUTO_RESIZE_HYSTERESIS {
                        state.last_measured = measured;
                        state.auto_resize_count = 0;
                    }
                } else if state.last_measured == Vec2::ZERO {
                    state.last_measured = measured;
                }
                let resize = wants_resize && state.auto_resize_count < AUTO_RESIZE_MAX_RETRIES;
                if let Some(outer) = outer {
                    let outside = !work.expand(2.).contains_rect(outer);
                    if (state.first_geometry && outside) || !state.positioned {
                        let outer_size = if resize { size * scale + decoration } else { outer.size() };
                        let center_work = if state.first_geometry && outside { root_work } else { work };
                        let position = center_work.center() - outer_size.min(center_work.size()) * 0.5;
                        if position.distance(outer.min) > 2. {
                            state.expected_position = Some(position);
                            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(position / scale));
                        }
                    }
                }
                state.first_geometry = false;
                if resize {
                    state.auto_resize_count = state.auto_resize_count.saturating_add(1);
                    state.expected_size = Some(size * zoom);
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
                }
            }
            result = Some(InnerResponse {
                inner: Some(response.inner),
                response: response.response,
            });
            
        });
        
        if !open {
            close_owner(ctx, viewport);
        }
        if !open && !self.modal {
            restore_modeless_owner_before_close(ctx, viewport);
        }
        if persist && state.last_size.is_some() {
            save_placement(
                &placement_key,
                SavedPlacement::geometry(state.last_position, state.last_size),
            );
        }
        ctx.data_mut(|data| {
            if open {
                data.insert_temp(state_id, state);
            } else {
                data.remove::<PlacementState>(state_id);
            }
        });
        if let Some(target) = self.open.take() {
            *target = open;
        }
        result
    }
}


