use anyhow::Result;
use eframe::egui;
#[cfg(windows)]
use std::sync::{mpsc, Arc, Mutex};

#[cfg(windows)]
const HWND_WAIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
#[cfg(windows)]
const HWND_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);

#[derive(Default)]
pub(crate) struct View {
    #[cfg(windows)]
    inner: Option<Inner>,
    #[cfg(windows)]
    hwnd_wait_started: Option<std::time::Instant>,
}
#[cfg(windows)]
#[derive(Clone, Copy, PartialEq)]
struct Bounds(i32, i32, u32, u32);
#[cfg(windows)]
struct Placement {
    bounds: Bounds,
    visible: bool,
    close: bool,
}
#[cfg(windows)]
struct Inner {
    placement: Arc<Mutex<Placement>>,
    events: mpsc::Receiver<Result<()>>,
    closed: Option<mpsc::Receiver<()>>,
    parent: isize,
    url: String,
    ready: bool,
    error: Option<String>,
}
#[cfg(windows)]
impl Drop for Inner {
    fn drop(&mut self) {
        if let Ok(mut placement) = self.placement.lock() {
            placement.visible = false;
            placement.close = true;
        }
        if let Some(closed) = self.closed.take() {
            let _ = closed.recv_timeout(std::time::Duration::from_millis(500));
        }
    }
}
#[cfg(windows)]
fn webview_cache_directory() -> Result<std::path::PathBuf> {
    let dir = crate::storage::path("cache/network-webview")?;
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

#[cfg(windows)]
fn worker(
    parent: isize,
    url: String,
    placement: Arc<Mutex<Placement>>,
    events: mpsc::Sender<Result<()>>,
) -> Result<()> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetWindowThreadProcessId, IsWindow, PeekMessageW, TranslateMessage, MSG,
        PM_REMOVE, WM_QUIT,
    };
    use wry::raw_window_handle::{
        HandleError, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle,
    };
    struct Parent(isize);
    impl HasWindowHandle for Parent {
        fn window_handle(&self) -> std::result::Result<WindowHandle<'_>, HandleError> {
            let handle = Win32WindowHandle::new(
                std::num::NonZeroIsize::new(self.0).ok_or(HandleError::Unavailable)?,
            );
            Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(handle)) })
        }
    }
    let bounds = |b: Bounds| wry::Rect {
        position: wry::dpi::PhysicalPosition::new(b.0, b.1).into(),
        size: wry::dpi::PhysicalSize::new(b.2, b.3).into(),
    };
    let (initial, visible) = {
        let state = placement.lock().unwrap();
        (state.bounds, state.visible)
    };
    let cache_dir = webview_cache_directory()?;
    let mut context = wry::WebContext::new(Some(cache_dir));
    let allowed = url.clone();
    let view = wry::WebViewBuilder::new_with_web_context(&mut context)
        .with_url(&url)
        .with_bounds(bounds(initial))
        .with_devtools(false)
        .with_visible(visible)
        .with_focused(false)
        .with_navigation_handler(move |next| next == allowed)
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .with_download_started_handler(|_, _| false)
        .with_ipc_handler(move |request| {
            if request.body() == "network-map-ready" {
                let _ = events.send(Ok(()));
            }
        })
        .build_as_child(&Parent(parent))?;
    let (mut previous_bounds, mut previous_visibility) = (initial, visible);
    loop {
        let mut pid = 0;
        let valid = unsafe {
            IsWindow(parent as _) != 0 && {
                GetWindowThreadProcessId(parent as _, &mut pid);
                pid == std::process::id()
            }
        };
        let (current, visible, close) = {
            let state = placement.lock().unwrap();
            (state.bounds, state.visible, state.close)
        };
        if !valid || close {
            break;
        }
        if current != previous_bounds {
            view.set_bounds(bounds(current))?;
            previous_bounds = current;
        }
        if visible != previous_visibility {
            view.set_visible(visible)?;
            previous_visibility = visible;
        }
        for _ in 0..128 {
            let mut message: MSG = unsafe { std::mem::zeroed() };
            if unsafe { PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) } == 0 {
                break;
            }
            if message.message == WM_QUIT {
                let _ = view.set_visible(false);
                drop(view);
                drop(context);
                return Ok(());
            }
            unsafe {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(8));
    }
    let _ = view.set_visible(false);
    drop(view);
    drop(context);
    Ok(())
}
impl View {
    pub(crate) fn focus_editor(ctx: &egui::Context) {
        #[cfg(windows)]
        {
            use windows_sys::Win32::UI::Input::KeyboardAndMouse::{IsWindowEnabled, SetFocus};
            use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
            if let Some(window) = ctx.data(|data| {
                data.get_temp::<isize>(egui::Id::new((
                    "qzartec-native-viewport-hwnd",
                    ctx.viewport_id(),
                )))
            }) {
                unsafe {
                    if GetForegroundWindow() == window as _ && IsWindowEnabled(window as _) != 0 {
                        SetFocus(window as _);
                    }
                }
            }
        }
        #[cfg(not(windows))]
        let _ = ctx;
    }

    pub(crate) fn hide(&self) {
        #[cfg(windows)]
        if let Some(inner) = &self.inner {
            if let Ok(mut state) = inner.placement.lock() {
                state.visible = false;
            }
        }
    }
    pub(crate) fn show(&mut self, ui: &mut egui::Ui, url: &str, height: f32) -> Result<()> {
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), height),
            egui::Sense::hover(),
        );
        #[cfg(windows)]
        {
            let ctx = ui.ctx();
            let paint_loading = |rect: egui::Rect| {
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    crate::i18n::text("msg.0124687132d55a19"),
                    egui::TextStyle::Body.resolve(ui.style()),
                    ui.visuals().weak_text_color(),
                );
            };
            let viewport = ctx.viewport_id();
            let marker = egui::Id::new(("qa-network-embedded-ready", viewport));
            let Some(parent) = ctx.data(|d| {
                d.get_temp::<isize>(egui::Id::new(("qzartec-native-viewport-hwnd", viewport)))
            }) else {
                let started = *self
                    .hwnd_wait_started
                    .get_or_insert_with(std::time::Instant::now);
                if started.elapsed() >= HWND_WAIT_TIMEOUT {
                    anyhow::bail!(
                        "{}",
                        crate::i18n::text("msg.bc60df712f641c95")
                    );
                }
                paint_loading(rect);
                if !ctx.embed_viewports() {
                    ctx.request_repaint_after(HWND_POLL_INTERVAL);
                }
                return Ok(());
            };
            self.hwnd_wait_started = None;
            let rect = rect.intersect(ui.clip_rect());
            let scale = ctx.pixels_per_point() as f64;
            let bounds = Bounds(
                (rect.left() as f64 * scale) as i32,
                (rect.top() as f64 * scale) as i32,
                (rect.width().max(1.) as f64 * scale) as u32,
                (rect.height().max(1.) as f64 * scale) as u32,
            );
            if self
                .inner
                .as_ref()
                .is_none_or(|inner| inner.parent != parent || inner.url != url)
            {
                self.inner = None;
                let placement = Arc::new(Mutex::new(Placement {
                    bounds,
                    visible: true,
                    close: false,
                }));
                let state = placement.clone();
                let (send, events) = mpsc::channel();
                let (closed_tx, closed_rx) = mpsc::channel();
                let address = url.to_owned();
                std::thread::Builder::new()
                    .name("network-webview-sta".into())
                    .spawn(move || {
                        let _closed = closed_tx;
                        if let Err(error) = worker(parent, address, state, send.clone()) {
                            let _ = send.send(Err(error));
                        }
                    })?;
                self.inner = Some(Inner {
                    placement,
                    events,
                    closed: Some(closed_rx),
                    parent,
                    url: url.into(),
                    ready: false,
                    error: None,
                });
            }
            if let Some(inner) = &mut self.inner {
                let mut disconnected = false;
                loop {
                    match inner.events.try_recv() {
                        Ok(Ok(())) => inner.ready = true,
                        Ok(Err(error)) => inner.error = Some(error.to_string()),
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            disconnected = true;
                            break;
                        }
                    }
                }
                if disconnected {
                    inner.ready = false;
                    if inner.error.is_none() {
                        inner.error = Some(crate::i18n::text("msg.bc60df712f641c95").to_owned());
                    }
                }
                ctx.data_mut(|d| d.insert_temp(marker, inner.ready));
                if let Some(error) = &inner.error {
                    anyhow::bail!(crate::tr_format!("msg.de667654a2f02a33", error = error));
                }
                if let Ok(mut state) = inner.placement.lock() {
                    state.bounds = bounds;
                    state.visible = true;
                }
                if !inner.ready {
                    paint_loading(rect);
                    ctx.request_repaint_after(std::time::Duration::from_millis(30));
                }
            }
        }
        #[cfg(not(windows))]
        {
            let _ = (url, rect);
            ui.label(crate::i18n::text("msg.3462abfa757ddcbf"));
        }
        Ok(())
    }
}


