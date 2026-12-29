use anyhow::{ensure, Context, Result};
use std::{
    io::{Read, Seek, SeekFrom, Write},
    process::{Child, Command, Stdio},
};

const MAX_URL: usize = 8192;

pub fn web_url(value: &str) -> Result<url::Url> {
    ensure!(
        value.len() <= MAX_URL && !value.chars().any(char::is_control),
        crate::i18n::text("msg.e0231ccf3f1abcd3")
    );
    let url = url::Url::parse(value.trim()).context(crate::i18n::text("msg.1546f839b2b77137"))?;
    ensure!(
        matches!(url.scheme(), "http" | "https") && url.host().is_some(),
        crate::i18n::text("msg.7dceb36b48ff4f5b")
    );
    ensure!(
        url.username().is_empty() && url.password().is_none(),
        crate::i18n::text("msg.97e189c146bffcac")
    );
    Ok(url)
}

#[path = "browser_runtime.rs"]
pub(crate) mod runtime;

fn toolbar_html() -> String {
    fn escape(value: &str) -> String {
        value
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&#39;")
    }
    let mut html =
        include_str!("browser_toolbar.html").replace("__QZ_LANG__", crate::i18n::language().code());
    for (marker, source) in [
        (
            "__QZ_msg.1a9fb1f3cf8e189a__",
            crate::i18n::text("msg.1a9fb1f3cf8e189a"),
        ),
        (
            "__QZ_msg.fe23379de9dc0d92__",
            crate::i18n::text("msg.fe23379de9dc0d92"),
        ),
        (
            "__QZ_msg.603e460bf59cac0f__",
            crate::i18n::text("msg.603e460bf59cac0f"),
        ),
        (
            "__QZ_msg.4255586649442cc2__",
            crate::i18n::text("msg.4255586649442cc2"),
        ),
        (
            "__QZ_msg.ae07e347148b0fbc__",
            crate::i18n::text("msg.ae07e347148b0fbc"),
        ),
    ] {
        html = html.replace(marker, &escape(source));
    }
    html
}
fn zero_and_remove_file(path: &std::path::Path) {
    if let Ok(mut file) = std::fs::OpenOptions::new().write(true).open(path) {
        if let Ok(meta) = file.metadata() {
            let len = (meta.len() as usize).min(64 * 1024);
            if len > 0 {
                let zeroes = vec![0u8; len];
                let _ = file.seek(SeekFrom::Start(0));
                let _ = file.write_all(&zeroes);
                let _ = file.flush();
            }
        }
    }
    let _ = std::fs::remove_file(path);
}

struct ProxyTokenFile {
    path: Option<std::path::PathBuf>,
}

impl ProxyTokenFile {
    fn new(path: std::path::PathBuf) -> Self {
        Self { path: Some(path) }
    }

    fn path(&self) -> Option<&std::path::Path> {
        self.path.as_deref()
    }

    fn zero_and_remove(&mut self) {
        if let Some(path) = self.path.take() {
            zero_and_remove_file(&path);
        }
    }
}

impl Drop for ProxyTokenFile {
    fn drop(&mut self) {
        self.zero_and_remove();
    }
}

pub struct Process {
    child: Option<Child>,
    log: Option<tempfile::NamedTempFile>,
    runtime: Option<std::sync::Arc<runtime::BrowserRuntime>>,
    cleanup_permit: Option<runtime::CleanupPermit>,
    proxy_token: Option<ProxyTokenFile>,
    language_file: tempfile::NamedTempFile,
    language: crate::i18n::Language,
}

impl Process {
    pub fn start(value: &str) -> Result<Self> {
        Self::start_with_args(value, &["--webview"])
    }

    

    

    fn start_with_args(value: &str, args: &[&str]) -> Result<Self> {
        let url = web_url(value)?;
        let cleanup_permit = runtime::CleanupPermit::reserve()?;
        let runtime = runtime::shared_runtime()?;
        let log = tempfile::NamedTempFile::new()?;
        let mut language_file = tempfile::NamedTempFile::new()?;
        let language = crate::i18n::language();
        language_file.write_all(language.code().as_bytes())?;
        language_file.flush()?;
        let mut command = Command::new(std::env::current_exe()?);
        command.env("QZARTEC_UI_LANGUAGE", crate::i18n::language().code());
        command.env("QZARTEC_BROWSER_LANGUAGE_FILE", language_file.path());
        command.env_remove("QZARTEC_BROWSER_PROXY_PORT");
        command.env_remove("QZARTEC_BROWSER_PROXY_TOKEN_FILE");
        let mut proxy_token: Option<ProxyTokenFile> = None;
        if let Some(port) = runtime.port() {
            command.env("QZARTEC_BROWSER_PROXY_PORT", port.to_string());
            if let Some(token) = runtime.token() {
                let mut token_file = tempfile::Builder::new()
                    .prefix("qzartec-browser-proxy-")
                    .tempfile()?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = token_file
                        .as_file()
                        .set_permissions(std::fs::Permissions::from_mode(0o600));
                }
                token_file.write_all(token.as_bytes())?;
                token_file.flush()?;
                let (_file, path) = token_file.keep().map_err(|e| e.error)?;
                let guard = ProxyTokenFile::new(path);
                if let Some(token_path) = guard.path() {
                    command.env("QZARTEC_BROWSER_PROXY_TOKEN_FILE", token_path);
                }
                proxy_token = Some(guard);
            }
        }
        command.env("WEBVIEW2_USER_DATA_FOLDER", &runtime.path);
        
        
        
        command.args(args).env(
            "QUARTZ_BROWSER_PLACEMENT_FILE",
            crate::storage::path("window-placement-browser.json")?,
        );
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect;
            let owner = crate::ui_dialogs::main_native_window()
                .context(crate::i18n::text("msg.62a62e8b9aa5991b"))?;
            command.env("QZARTEC_BROWSER_OWNER_HWND", owner.to_string());
            command.env("QZARTEC_BROWSER_OWNER_PID", std::process::id().to_string());
            let mut bounds: windows_sys::Win32::Foundation::RECT = std::mem::zeroed();
            if GetWindowRect(owner as _, &mut bounds) != 0 {
                command.env(
                    "QUARTZ_BROWSER_PARENT",
                    format!(
                        "{},{},{},{}",
                        bounds.left, bounds.top, bounds.right, bounds.bottom
                    ),
                );
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(log.reopen()?)
            .spawn()
            .context(crate::i18n::text("msg.c4834020c4a7919c"))?;
        let mut process = Self {
            child: Some(child),
            log: Some(log),
            runtime: Some(runtime),
            cleanup_permit: Some(cleanup_permit),
            proxy_token,
            language_file,
            language,
        };
        let pid = process
            .child
            .as_ref()
            .context(crate::i18n::text("msg.c4834020c4a7919c"))?
            .id();
        process
            .runtime
            .as_ref()
            .context(crate::i18n::text("msg.c4834020c4a7919c"))?
            .attach(pid)?;
        let mut input = process
            .child
            .as_mut()
            .context(crate::i18n::text("msg.c4834020c4a7919c"))?
            .stdin
            .take()
            .context(crate::i18n::text("msg.9e69619eaa89a61a"))?;
        let url_bytes = url.as_str().as_bytes().to_vec();
        std::thread::Builder::new()
            .name("browser-stdin-url".into())
            .spawn(move || {
                let _ = input.write_all(&url_bytes);
                drop(input);
            })
            .context(crate::i18n::text("msg.9e69619eaa89a61a"))?;
        Ok(process)
    }

    pub fn finished(&mut self) -> Result<bool> {
        let language = crate::i18n::language();
        if language != self.language {
            let file = self.language_file.as_file_mut();
            let synced = file
                .seek(SeekFrom::Start(0))
                .and_then(|_| file.write_all(language.code().as_bytes()))
                .and_then(|_| file.set_len(language.code().len() as u64))
                .and_then(|_| file.flush())
                .is_ok();
            if synced {
                self.language = language;
            }
        }
        let Some(child) = self.child.as_mut() else {
            return Ok(true);
        };
        let Some(status) = child.try_wait()? else {
            return Ok(false);
        };
        if let Some(token) = self.proxy_token.as_mut() {
            token.zero_and_remove();
        }
        if status.success() {
            return Ok(true);
        }
        let mut bytes = Vec::new();
        if let Some(log) = self.log.as_mut() {
            let file = log.as_file_mut();
            file.seek(SeekFrom::Start(0))?;
            file.take(4096).read_to_end(&mut bytes)?;
        }
        let details = String::from_utf8_lossy(&bytes);
        anyhow::bail!(crate::tr_format!(
            "msg.012d8778c19a24ee",
            details.trim(),
            status = status
        ));
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if let Some(token) = self.proxy_token.as_mut() {
            token.zero_and_remove();
        }
        if let (Some(child), Some(log), Some(runtime), Some(permit)) = (
            self.child.take(),
            self.log.take(),
            self.runtime.take(),
            self.cleanup_permit.take(),
        ) {
            runtime::retire_child(child, log, runtime, permit);
        }
    }
}

pub fn read_url() -> Result<String> {
    let mut input = String::new();
    std::io::stdin()
        .lock()
        .take((MAX_URL + 1) as u64)
        .read_to_string(&mut input)?;
    Ok(web_url(&input)?.to_string())
}

#[cfg(any(target_os = "linux", windows))]
pub fn run(url: &str) -> Result<()> {
    use tao::{
        dpi::LogicalSize,
        event::{Event, WindowEvent},
        event_loop::{ControlFlow, EventLoopBuilder},
        window::WindowBuilder,
    };
    use wry::{NewWindowResponse, PageLoadEvent, WebViewBuilder};

    #[derive(serde::Deserialize)]
    #[serde(tag = "kind", rename_all = "lowercase")]
    enum Navigation {
        Back,
        Forward,
        Reload,
        Go { url: String },
    }
    enum BrowserEvent {
        Title(String),
        Open(String),
        Command(Navigation),
        FocusAddress,
        Loaded(String, bool),
        Ready,
        Language(String),
    }

    enum BrowserStatus {
        Empty,
        Loading,
        External(String),
    }
    impl BrowserStatus {
        fn display(&self) -> &str {
            match self {
                Self::Empty => "",
                Self::Loading => crate::i18n::text("msg.db491ef5033fe069"),
                Self::External(message) => message,
            }
        }
    }

    fn update_toolbar(toolbar: &wry::WebView, url: &str, message: &str) {
        if let (Ok(url), Ok(message)) = (serde_json::to_string(url), serde_json::to_string(message))
        {
            let _ = toolbar.evaluate_script(&format!("window.codebaseState({url},{message});"));
        }
    }

    fn update_toolbar_language(toolbar: &wry::WebView) {
        let values = serde_json::json!({
            "lang": crate::i18n::language().code(),
            "back": crate::ui_widgets::tooltip_with_shortcut(crate::i18n::text("msg.1a9fb1f3cf8e189a"), "Alt+←"),
            "forward": crate::ui_widgets::tooltip_with_shortcut(crate::i18n::text("msg.fe23379de9dc0d92"), "Alt+→"),
            "reload": crate::ui_widgets::tooltip_with_shortcut(crate::i18n::text("msg.603e460bf59cac0f"), "F5 / Ctrl+R"),
            "address": crate::ui_widgets::tooltip_with_shortcut(crate::i18n::text("msg.4255586649442cc2"), "Ctrl+L"),
            "go": crate::i18n::text("msg.ae07e347148b0fbc"),
        });
        let _ = toolbar.evaluate_script(&format!("window.codebaseLanguage({values});"));
    }

    #[cfg(windows)]
    fn bounds(window: &tao::window::Window, toolbar: bool) -> wry::Rect {
        let size = window.inner_size().to_logical::<f64>(window.scale_factor());
        wry::Rect {
            position: wry::dpi::LogicalPosition::new(0.0, if toolbar { 0.0 } else { 64.0 }).into(),
            size: wry::dpi::LogicalSize::new(
                size.width.max(1.0),
                if toolbar {
                    64.0
                } else {
                    (size.height - 64.0).max(1.0)
                },
            )
            .into(),
        }
    }

    let mut event_loop_builder = EventLoopBuilder::<BrowserEvent>::with_user_event();
    
    let event_loop = event_loop_builder.build();
    let window_builder = WindowBuilder::new()
        .with_title(crate::i18n::text("msg.d4324c42fba3a313"))
        .with_visible(false)
        .with_minimizable(false)
        .with_inner_size(LogicalSize::new(1120.0, 760.0));
    #[cfg(windows)]
    let window_builder = {
        use tao::platform::windows::WindowBuilderExtWindows;
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsWindow};
        let owner: isize = std::env::var("QZARTEC_BROWSER_OWNER_HWND")
            .context(crate::i18n::text("msg.5d3cad97bef14e29"))?
            .parse()?;
        let expected: u32 = std::env::var("QZARTEC_BROWSER_OWNER_PID")
            .context(crate::i18n::text("msg.424a1da8af7befff"))?
            .parse()?;
        let mut actual = 0;
        unsafe {
            ensure!(
                IsWindow(owner as _) != 0,
                crate::i18n::text("msg.600829d7db445514")
            );
            GetWindowThreadProcessId(owner as _, &mut actual);
        }
        ensure!(
            actual == expected,
            crate::i18n::text("msg.a157885855e86a63")
        );
        window_builder
            .with_owner_window(owner)
            .with_skip_taskbar(true)
    };
    let window = window_builder.build(&event_loop).map_err(|error| {
        anyhow::anyhow!(crate::tr_format!("msg.f23f6394b2521fd2", error = error))
    })?;
    let placement_file =
        std::env::var_os("QUARTZ_BROWSER_PLACEMENT_FILE").map(std::path::PathBuf::from);
    let saved: Option<crate::ui_dialogs::SavedPlacement> = placement_file
        .as_deref()
        .and_then(load_saved_placement);
    let parent = std::env::var("QUARTZ_BROWSER_PARENT")
        .ok()
        .and_then(|text| {
            let values = text
                .split(',')
                .map(str::parse::<f32>)
                .collect::<std::result::Result<Vec<_>, _>>()
                .ok()?;
            (values.len() == 4).then(|| {
                eframe::egui::Rect::from_min_max(
                    eframe::egui::pos2(values[0], values[1]),
                    eframe::egui::pos2(values[2], values[3]),
                )
            })
        });
    let scale = window.scale_factor();
    let outer = window.outer_size();
    let inner = window.inner_size();
    let decoration = eframe::egui::vec2(
        outer.width.saturating_sub(inner.width) as f32,
        outer.height.saturating_sub(inner.height) as f32,
    );
    let desired = saved
        .and_then(crate::ui_dialogs::SavedPlacement::inner_size)
        .map(|size| size * scale as f32)
        .unwrap_or_else(|| eframe::egui::vec2(inner.width as f32, inner.height as f32));
    let work = parent
        .and_then(|parent| crate::ui_dialogs::native_work_area(parent.center()))
        .or_else(|| window.current_monitor().or_else(|| window.primary_monitor()).map(|monitor| {
            let origin = monitor.position();
            let size = monitor.size();
            eframe::egui::Rect::from_min_size(
                eframe::egui::pos2(origin.x as f32, origin.y as f32),
                eframe::egui::vec2(size.width as f32, size.height as f32),
            )
        }));
    let size = if let Some(work) = work {
        let saved_work = saved
            .and_then(crate::ui_dialogs::SavedPlacement::position)
            .and_then(crate::ui_dialogs::native_work_area);
        let planned = crate::ui_dialogs::place_window(desired + decoration, saved, work, saved_work);
        #[cfg(windows)]
        window.set_outer_position(tao::dpi::PhysicalPosition::new(planned.left() as i32, planned.top() as i32));
        #[cfg(target_os = "linux")]
        if std::env::var_os("WAYLAND_DISPLAY").is_none() {
            window.set_outer_position(tao::dpi::PhysicalPosition::new(
                planned.left() as i32,
                planned.top() as i32,
            ));
        }
        planned.size() - decoration
    } else {
        desired
    }.max(eframe::egui::Vec2::splat(1.));
    window.set_inner_size(tao::dpi::PhysicalSize::new(size.x as u32, size.y as u32));
    window.set_visible(true);
    let title_events = event_loop.create_proxy();
    let open_events = event_loop.create_proxy();
    let load_events = event_loop.create_proxy();
    let command_events = event_loop.create_proxy();
    let page_shortcut_events = event_loop.create_proxy();
    let ready_events = event_loop.create_proxy();
    if let Some(path) = std::env::var_os("QZARTEC_BROWSER_LANGUAGE_FILE") {
        let events = event_loop.create_proxy();
        std::thread::Builder::new()
            .name("browser-language-watch".into())
            .spawn(move || {
                let mut last = String::new();
                loop {
                    if let Ok(bytes) = std::fs::read(&path) {
                        if bytes.len() == 2 {
                            if let Ok(code) = std::str::from_utf8(&bytes) {
                                if matches!(code, "en" | "ru" | "de" | "es" | "fr" | "zh")
                                    && code != last
                                {
                                    last = code.to_owned();
                                    if events
                                        .send_event(BrowserEvent::Language(last.clone()))
                                        .is_err()
                                    {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                    std::thread::sleep(std::time::Duration::from_millis(500));
                }
            })?;
    }
    let toolbar_builder = WebViewBuilder::new()
        .with_html(toolbar_html())
        .with_navigation_handler(|_| false)
        .with_download_started_handler(allow_download)
        .with_ipc_handler(move |request| {
            if request.body().len() <= MAX_URL + 128 {
                if let Ok(command) = serde_json::from_str::<Navigation>(request.body()) {
                    let _ = command_events.send_event(BrowserEvent::Command(command));
                }
            }
        })
        .with_on_page_load_handler(move |event, _| {
            if matches!(event, PageLoadEvent::Finished) {
                let _ = ready_events.send_event(BrowserEvent::Ready);
            }
        });
    let page_shortcut_script = r#"
(function() {
  window.addEventListener("keydown", function(event) {
    var key = (event.key || "").toLowerCase();
    if ((event.ctrlKey && !event.altKey && !event.shiftKey && key === "l")
      || (!event.ctrlKey && event.altKey && !event.shiftKey && key === "d")) {
      event.preventDefault();
      window.ipc.postMessage("focus-address");
    } else if ((!event.ctrlKey && !event.altKey && event.key === "F5")
      || (event.ctrlKey && !event.altKey && !event.shiftKey && key === "r")) {
      event.preventDefault();
      window.ipc.postMessage("reload");
    } else if (!event.ctrlKey && event.altKey && !event.shiftKey && event.key === "ArrowLeft") {
      event.preventDefault();
      window.ipc.postMessage("back");
    } else if (!event.ctrlKey && event.altKey && !event.shiftKey && event.key === "ArrowRight") {
      event.preventDefault();
      window.ipc.postMessage("forward");
    }
  }, true);
})();
"#;
    let builder = WebViewBuilder::new()
        .with_incognito(true)
        .with_initialization_script(page_shortcut_script)
        .with_ipc_handler(move |request| match request.body().as_str() {
            "focus-address" => {
                let _ = page_shortcut_events.send_event(BrowserEvent::FocusAddress);
            }
            "reload" => {
                let _ = page_shortcut_events.send_event(BrowserEvent::Command(Navigation::Reload));
            }
            "back" => {
                let _ = page_shortcut_events.send_event(BrowserEvent::Command(Navigation::Back));
            }
            "forward" => {
                let _ = page_shortcut_events.send_event(BrowserEvent::Command(Navigation::Forward));
            }
            _ => {}
        })
        .with_navigation_handler(|target| web_url(&target).is_ok())
        .with_download_started_handler(allow_download)
        .with_on_page_load_handler(move |event, target| {
            let _ = load_events.send_event(BrowserEvent::Loaded(
                target,
                matches!(event, PageLoadEvent::Finished),
            ));
        })
        .with_document_title_changed_handler(move |title| {
            let _ = title_events.send_event(BrowserEvent::Title(title));
        })
        .with_new_window_req_handler(move |target, _| {
            if web_url(&target).is_ok() {
                let _ = open_events.send_event(BrowserEvent::Open(target));
            }
            NewWindowResponse::Deny
        })
        .with_url(url);
    let _local_auth_proxy: Option<LocalAuthProxy>;
    let proxy_config = match std::env::var("QZARTEC_BROWSER_PROXY_PORT").ok() {
        Some(port) => {
            let bridge_port = port
                .parse::<u16>()
                .context(crate::i18n::text("msg.172866808348760e"))?;
            ensure!(bridge_port != 0, crate::i18n::text("msg.172866808348760e"));
            let token = std::env::var_os("QZARTEC_BROWSER_PROXY_TOKEN_FILE").and_then(|path| {
                let path = std::path::PathBuf::from(path);
                let data = std::fs::read_to_string(&path).ok();
                zero_and_remove_file(&path);
                data
            });
            let effective_port = if let Some(token) = token.filter(|t| !t.is_empty()) {
                let proxy = LocalAuthProxy::start(bridge_port, &token)?;
                let port = proxy.port;
                _local_auth_proxy = Some(proxy);
                port
            } else {
                _local_auth_proxy = None;
                bridge_port
            };
            Some(wry::ProxyConfig::Http(wry::ProxyEndpoint {
                host: "127.0.0.1".into(),
                port: effective_port.to_string(),
            }))
        }
        None => {
            _local_auth_proxy = None;
            None
        }
    };
    let (toolbar_builder, builder) = if let Some(proxy) = proxy_config {
        (
            toolbar_builder.with_proxy_config(proxy.clone()),
            builder.with_proxy_config(proxy),
        )
    } else {
        (toolbar_builder, builder)
    };
    #[cfg(windows)]
    let (toolbar, webview) = (
        toolbar_builder
            .with_bounds(bounds(&window, true))
            .build_as_child(&window),
        builder
            .with_bounds(bounds(&window, false))
            .build_as_child(&window),
    );
    #[cfg(target_os = "linux")]
    let (toolbar, webview) = {
        use gtk::prelude::*;
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        let container = window
            .default_vbox()
            .context(crate::i18n::text("msg.bb1224f30666f7e4"))?;
        let toolbar_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        toolbar_box.set_size_request(-1, 64);
        let content_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        container.pack_start(&toolbar_box, false, false, 0);
        container.pack_start(&content_box, true, true, 0);
        toolbar_box.show();
        content_box.show();
        (
            toolbar_builder.build_gtk(&toolbar_box),
            builder.build_gtk(&content_box),
        )
    };
    let toolbar = toolbar.map_err(|error| {
        anyhow::anyhow!(crate::tr_format!("msg.d4f52c25b22decad", error = error))
    })?;
    let webview = webview.map_err(|error| {
        anyhow::anyhow!(crate::tr_format!("msg.ee9a9b47bcb15cbe", error = error))
    })?;
    let mut current_url = url.to_owned();
    let mut status = BrowserStatus::Loading;
    let mut current_title = String::new();
    event_loop.run(move |event, _, control| {
        *control = ControlFlow::Wait;
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                if let Some(path) = placement_file.as_ref().filter(|_| !window.is_maximized() && !window.is_minimized()) {
                    #[cfg(windows)]
                    let position = window.outer_position().ok().map(|position| {
                        eframe::egui::pos2(position.x as f32, position.y as f32)
                    });
                    #[cfg(target_os = "linux")]
                    let position = if std::env::var_os("WAYLAND_DISPLAY").is_none() {
                        window.outer_position().ok().map(|position| {
                            eframe::egui::pos2(position.x as f32, position.y as f32)
                        })
                    } else {
                        None
                    };
                    #[cfg(not(any(windows, target_os = "linux")))]
                    let position = None;
                    let size: tao::dpi::LogicalSize<f32> = window.inner_size().to_logical(window.scale_factor());
                    let placement = crate::ui_dialogs::SavedPlacement::geometry(
                        position,
                        Some(eframe::egui::vec2(size.width, size.height)),
                    );
                    if let Some(directory) = path.parent() {
                        if let Ok(mut file) = tempfile::NamedTempFile::new_in(directory) {
                            if serde_json::to_writer(
                                file.as_file_mut(),
                                &placement,
                            )
                            .is_ok()
                            {
                                let _ = file.persist(path);
                            }
                        }
                    }
                }
                *control = ControlFlow::Exit;
            }
            #[cfg(windows)]
            Event::WindowEvent {
                event: WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. },
                ..
            } => {
                let _ = toolbar.set_bounds(bounds(&window, true));
                let _ = webview.set_bounds(bounds(&window, false));
            }
            Event::UserEvent(BrowserEvent::Title(title)) => {
                let title: String = title
                    .chars()
                    .filter(|ch| !ch.is_control())
                    .take(100)
                    .collect();
                current_title = title.clone();
                window.set_title(&crate::tr_format!("msg.03ebf7eaa6857d37", title = title));
            }
            Event::UserEvent(BrowserEvent::Open(target)) => {
                if let Err(error) = webview.load_url(&target) {
                    status = BrowserStatus::External(error.to_string());
                }
                update_toolbar(&toolbar, &current_url, status.display());
            }
            Event::UserEvent(BrowserEvent::Loaded(target, finished)) => {
                if web_url(&target).is_ok() {
                    current_url = target;
                }
                status = if finished {
                    BrowserStatus::Empty
                } else {
                    BrowserStatus::Loading
                };
                update_toolbar(&toolbar, &current_url, status.display());
            }
            Event::UserEvent(BrowserEvent::Ready) => {
                update_toolbar_language(&toolbar);
                update_toolbar(&toolbar, &current_url, status.display())
            }
            Event::UserEvent(BrowserEvent::Language(code)) => {
                crate::i18n::initialize_child(Some(&code));
                update_toolbar_language(&toolbar);
                if !current_title.is_empty() {
                    window.set_title(&crate::tr_format!(
                        "msg.03ebf7eaa6857d37",
                        title = current_title
                    ));
                }
                update_toolbar(&toolbar, &current_url, status.display());
            }
            Event::UserEvent(BrowserEvent::FocusAddress) => {
                let _ = toolbar.focus();
                let _ = toolbar.evaluate_script(
                    "window.codebaseFocusAddress && window.codebaseFocusAddress();",
                );
            }
            Event::UserEvent(BrowserEvent::Command(command)) => {
                let result = match command {
                    Navigation::Back => webview.evaluate_script("history.back()"),
                    Navigation::Forward => webview.evaluate_script("history.forward()"),
                    Navigation::Reload => webview.evaluate_script("location.reload()"),
                    Navigation::Go { url } => match web_url(&url) {
                        Ok(url) => webview.load_url(url.as_str()),
                        Err(error) => {
                            status = BrowserStatus::External(error.to_string());
                            update_toolbar(&toolbar, &current_url, status.display());
                            return;
                        }
                    },
                };
                if let Err(error) = result {
                    status = BrowserStatus::External(error.to_string());
                    update_toolbar(&toolbar, &current_url, status.display());
                }
            }
            _ => {}
        }
    })
}

#[cfg(not(any(target_os = "linux", windows)))]
pub fn run(_: &str) -> Result<()> {
    anyhow::bail!(crate::i18n::text("msg.eb1bbccabadf5969"))
}

fn load_saved_placement(path: &std::path::Path) -> Option<crate::ui_dialogs::SavedPlacement> {
    crate::storage::read_profile_bytes(path)
        .ok()
        .flatten()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
}










fn allow_download(_url: String, _destination: &mut std::path::PathBuf) -> bool {
    false
}

pub fn wait_for_cleanup(timeout: std::time::Duration) -> Result<()> {
    runtime::wait_for_cleanup(timeout)
}

const MAX_LOCAL_AUTH_PROXY_CONNS: usize = 32;
const LOCAL_AUTH_PROXY_IDLE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

struct ConnPermit {
    active: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl ConnPermit {
    fn try_acquire(
        active: &std::sync::Arc<std::sync::atomic::AtomicUsize>,
        limit: usize,
    ) -> Option<Self> {
        use std::sync::atomic::Ordering;
        active
            .try_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                (current < limit).then_some(current + 1)
            })
            .ok()?;
        Some(Self {
            active: std::sync::Arc::clone(active),
        })
    }
}

impl Drop for ConnPermit {
    fn drop(&mut self) {
        self.active
            .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

struct LocalAuthProxy {
    port: u16,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for LocalAuthProxy {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
    }
}

impl LocalAuthProxy {
    fn start(bridge_port: u16, token: &str) -> Result<Self> {
        use base64::Engine;
        use std::sync::{
            atomic::{AtomicBool, AtomicUsize, Ordering},
            Arc,
        };
        let auth_header = format!(
            "Proxy-Authorization: Basic {}\r\n",
            base64::engine::general_purpose::STANDARD.encode(format!("quasar:{token}").as_bytes())
        );
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        let active_conns = Arc::new(AtomicUsize::new(0));
        std::thread::Builder::new()
            .name("browser-local-auth-proxy".into())
            .spawn(move || {
                while !stop_flag.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((mut client, peer)) => {
                            if !peer.ip().is_loopback() {
                                continue;
                            }
                            let Some(permit) =
                                ConnPermit::try_acquire(&active_conns, MAX_LOCAL_AUTH_PROXY_CONNS)
                            else {
                                let _ = client.set_write_timeout(Some(
                                    std::time::Duration::from_millis(200),
                                ));
                                let _ = client.write_all(
                                    b"HTTP/1.1 503 Service Unavailable\r\nConnection: close\r\n\r\n",
                                );
                                continue;
                            };
                            let auth = auth_header.clone();
                            if std::thread::Builder::new()
                                .name("browser-proxy-conn".into())
                                .spawn(move || {
                                    let _permit = permit;
                                    let _ = forward_with_proxy_auth(client, bridge_port, &auth);
                                })
                                .is_err()
                            {
                                continue;
                            }
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(std::time::Duration::from_millis(10));
                        }
                        Err(_) => break,
                    }
                }
            })?;
        Ok(Self { port, stop })
    }
}

fn inject_proxy_auth_header(head: &[u8], auth_header: &str) -> Option<Vec<u8>> {
    let first_crlf = head.windows(2).position(|w| w == b"\r\n")?;
    let mut out = Vec::with_capacity(head.len() + auth_header.len());
    out.extend_from_slice(&head[..first_crlf + 2]);
    out.extend_from_slice(auth_header.as_bytes());
    let rest = &head[first_crlf + 2..];
    for line in rest.split_inclusive(|&b| b == b'\n') {
        if line
            .get(..20)
            .is_some_and(|p| p.eq_ignore_ascii_case(b"proxy-authorization:"))
        {
            continue;
        }
        out.extend_from_slice(line);
    }
    Some(out)
}

fn forward_with_proxy_auth(
    mut client: std::net::TcpStream,
    bridge_port: u16,
    auth_header: &str,
) -> Result<()> {
    let _ = client.set_nodelay(true);
    let _ = client.set_read_timeout(Some(std::time::Duration::from_secs(10)));
    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];
    let head_end = loop {
        let n = client.read(&mut tmp)?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        ensure!(buf.len() <= 65536, "proxy header too large");
    };
    let _ = client.set_read_timeout(Some(LOCAL_AUTH_PROXY_IDLE_TIMEOUT));
    let _ = client.set_write_timeout(Some(LOCAL_AUTH_PROXY_IDLE_TIMEOUT));
    let rewritten = inject_proxy_auth_header(&buf[..head_end], auth_header)
        .context("malformed proxy request")?;
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], bridge_port));
    let mut upstream =
        std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_secs(10))?;
    let _ = upstream.set_nodelay(true);
    let _ = upstream.set_read_timeout(Some(LOCAL_AUTH_PROXY_IDLE_TIMEOUT));
    let _ = upstream.set_write_timeout(Some(LOCAL_AUTH_PROXY_IDLE_TIMEOUT));
    upstream.write_all(&rewritten)?;
    if head_end < buf.len() {
        upstream.write_all(&buf[head_end..])?;
    }
    let mut client_r = client.try_clone()?;
    let mut upstream_w = upstream.try_clone()?;
    let c2u = std::thread::spawn(move || {
        let _ = std::io::copy(&mut client_r, &mut upstream_w);
        let _ = upstream_w.shutdown(std::net::Shutdown::Write);
    });
    let _ = std::io::copy(&mut upstream, &mut client);
    let _ = client.shutdown(std::net::Shutdown::Write);
    let _ = c2u.join();
    Ok(())
}


