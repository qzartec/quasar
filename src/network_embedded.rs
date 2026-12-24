use anyhow::Result;
use eframe::egui;
#[cfg(windows)]
use std::sync::{mpsc, Arc, Mutex};

#[cfg(windows)]
const HWND_WAIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
#[cfg(windows)]
const HWND_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);

#[cfg(target_os = "linux")]
pub(crate) use quasar_base::LINUX_HELPER_ARG;

#[derive(Default)]
pub(crate) struct View {
    #[cfg(windows)]
    inner: Option<Inner>,
    #[cfg(windows)]
    hwnd_wait_started: Option<std::time::Instant>,
    #[cfg(windows)]
    retry_after: Option<(std::time::Instant, String)>,
    #[cfg(target_os = "linux")]
    linux_child: Option<LinuxChild>,
    #[cfg(target_os = "linux")]
    linux_closed_by_user: bool,
}

#[cfg(target_os = "linux")]
struct LinuxChild {
    child: std::process::Child,
    url: String,
}

#[cfg(target_os = "linux")]
impl Drop for LinuxChild {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[allow(dead_code)]
pub(crate) fn is_allowed_loopback_map_url(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    parsed.scheme() == "http"
        && parsed.host_str() == Some("127.0.0.1")
        && parsed.port().is_some()
        && parsed.username().is_empty()
        && parsed.password().is_none()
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
#[cfg(any(windows, target_os = "linux"))]
fn webview_cache_directory() -> Result<std::path::PathBuf> {
    let dir = crate::storage::path("cache/network-webview")?;
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

#[cfg(target_os = "linux")]
fn spawn_linux_helper(url: &str) -> Result<LinuxChild> {
    use anyhow::Context;
    use std::io::Write;
    use std::process::{Command, Stdio};
    anyhow::ensure!(
        is_allowed_loopback_map_url(url),
        "Refusing non-loopback network map URL"
    );
    let exe = std::env::current_exe().context("Could not locate executable")?;
    let mut child = Command::new(exe)
        .arg(LINUX_HELPER_ARG)
        .env("QZARTEC_UI_LANGUAGE", crate::i18n::language().code())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("Could not launch Linux network map window")?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(url.as_bytes())
            .context("Could not send URL to Linux network map window")?;
    }
    Ok(LinuxChild {
        child,
        url: url.to_owned(),
    })
}

#[cfg(target_os = "linux")]
pub(crate) fn run_linux_helper() -> Result<()> {
    use anyhow::Context;
    use gtk::prelude::*;
    use std::io::Read;
    use tao::{
        dpi::LogicalSize,
        event::{Event, WindowEvent},
        event_loop::{ControlFlow, EventLoopBuilder},
        platform::unix::WindowExtUnix,
        window::WindowBuilder,
    };
    use wry::{NewWindowResponse, WebContext, WebViewBuilder, WebViewBuilderExtUnix};

    unsafe {
        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
    }
    let mut url = String::new();
    std::io::stdin()
        .lock()
        .take(4096)
        .read_to_string(&mut url)
        .context("Could not read network map URL")?;
    let url = url.trim().to_owned();
    anyhow::ensure!(
        is_allowed_loopback_map_url(&url),
        "Invalid network map URL"
    );

    let title = if url.contains("mode=map") {
        crate::i18n::text("msg.c46aa4cf35cbe90f")
    } else {
        crate::i18n::text("msg.571bde60049e9756")
    };
    let event_loop = EventLoopBuilder::new().build();
    let window = WindowBuilder::new()
        .with_title(title)
        .with_inner_size(LogicalSize::new(1120.0, 760.0))
        .build(&event_loop)
        .context("Could not create Linux network map window")?;

    let container = window
        .default_vbox()
        .context("GTK container unavailable for network map window")?;
    let content_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    container.pack_start(&content_box, true, true, 0);
    content_box.show();

    let cache_dir = webview_cache_directory().ok();
    let mut context = WebContext::new(cache_dir);
    let allowed = url.clone();
    let _webview = WebViewBuilder::new_with_web_context(&mut context)
        .with_url(&url)
        .with_devtools(false)
        .with_navigation_handler(move |next| next == allowed)
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
        .with_download_started_handler(|_, _| false)
        .build_gtk(&content_box)
        .map_err(|error| anyhow::anyhow!("Could not create Linux WebKitGTK view: {error}"))?;

    event_loop.run(move |event, _, control| {
        *control = ControlFlow::Wait;
        if let Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } = event
        {
            *control = ControlFlow::Exit;
        }
    });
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
    let proxy_active = crate::network_proxy::connection_proxy_active()?;
    let cache_dir = webview_cache_directory()?;
    let mut context = wry::WebContext::new(Some(cache_dir));
    let allowed = url.clone();
    let mut builder = wry::WebViewBuilder::new_with_web_context(&mut context)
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
        });
    if proxy_active {
        let (route, _) = crate::network_proxy::connection_snapshot();
        if route.enabled && !route.host.trim().is_empty() && route.port > 0 {
            let endpoint = wry::ProxyEndpoint {
                host: route.host.clone(),
                port: route.port.to_string(),
            };
            match route.kind {
                crate::network_proxy::Kind::Http => {
                    builder = builder.with_proxy_config(wry::ProxyConfig::Http(endpoint));
                }
                crate::network_proxy::Kind::Socks5 => {
                    builder = builder.with_proxy_config(wry::ProxyConfig::Socks5(endpoint));
                }
                crate::network_proxy::Kind::Socks4 => {}
            }
        }
    }
    let view = builder.build_as_child(&Parent(parent))?;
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
            let viewport_id = ctx.viewport_id();
            if let Some(window) = ctx.data(|data| {
                data.get_temp::<isize>(egui::Id::unique((
                    "qzartec-native-viewport-hwnd",
                    viewport_id,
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

    pub(crate) fn hide(&mut self) {
        #[cfg(windows)]
        {
            self.retry_after = None;
            if let Some(inner) = &self.inner {
                if let Ok(mut state) = inner.placement.lock() {
                    state.visible = false;
                }
            }
        }
        #[cfg(target_os = "linux")]
        {
            self.linux_child = None;
            self.linux_closed_by_user = false;
        }
    }
    #[cfg_attr(target_os = "linux", allow(dead_code))]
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
            let marker = egui::Id::unique(("qa-network-embedded-ready", viewport));
            let Some(parent) = ctx.data(|d| {
                d.get_temp::<isize>(egui::Id::unique(("qzartec-native-viewport-hwnd", viewport)))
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
            if self.inner.is_none() {
                if let Some((until, err)) = &self.retry_after {
                    if std::time::Instant::now() < *until {
                        anyhow::bail!(crate::tr_format!("msg.de667654a2f02a33", error = err));
                    }
                    self.retry_after = None;
                }
            }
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
                if let Some(error) = inner.error.clone() {
                    self.inner = None;
                    self.retry_after = Some((
                        std::time::Instant::now() + std::time::Duration::from_secs(3),
                        error.clone(),
                    ));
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
        #[cfg(target_os = "linux")]
        {
            let mut exited = false;
            if let Some(child) = &mut self.linux_child {
                if child.url != url {
                    self.linux_child = None;
                    self.linux_closed_by_user = false;
                } else if child.child.try_wait()?.is_some() {
                    exited = true;
                }
            }
            if exited {
                self.linux_child = None;
                self.linux_closed_by_user = true;
            }
            if self.linux_child.is_none() && !self.linux_closed_by_user {
                self.linux_child = Some(spawn_linux_helper(url)?);
            }
            let mut pane = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(rect)
                    .layout(egui::Layout::centered_and_justified(
                        egui::Direction::TopDown,
                    )),
            );
            let mut reopen_err = None;
            pane.vertical_centered(|ui| {
                ui.add_space((rect.height() * 0.35).max(8.0));
                if self.linux_child.is_some() {
                    ui.label(crate::i18n::text("msg.eda57cdd3e8a71e4"));
                } else if crate::ui_widgets::primary_action(
                    ui,
                    crate::i18n::text("msg.17003285a0a11e81"),
                )
                .clicked()
                {
                    self.linux_closed_by_user = false;
                    match spawn_linux_helper(url) {
                        Ok(child) => self.linux_child = Some(child),
                        Err(err) => reopen_err = Some(err),
                    }
                }
            });
            if let Some(err) = reopen_err {
                return Err(err);
            }
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            let _ = (url, rect);
            ui.label(crate::i18n::text("msg.3462abfa757ddcbf"));
        }
        Ok(())
    }
}


