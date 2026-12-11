#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Show,
    Hide,
    Exit,
}

pub fn supports_hide_to_tray() -> bool {
    #[cfg(target_os = "linux")]
    {
        let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
        let forced_x11 = std::env::var("WINIT_UNIX_BACKEND")
            .ok()
            .is_some_and(|v| v.eq_ignore_ascii_case("x11"));
        !(wayland && !forced_x11)
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}
#[cfg(windows)]
mod platform {
    use super::Action;
    use eframe::egui;
    use std::{collections::VecDeque, ptr};
    use windows_sys::Win32::{
        Foundation::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{Shell::*, WindowsAndMessaging::*},
    };
    const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;
    const CALLBACK: u32 = WM_APP + 43;
    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }
    struct State {
        ctx: egui::Context,
        events: VecDeque<Action>,
        icon: HICON,
        restart: u32,
        modal: bool,
        language: crate::i18n::Language,
        
    }
    fn is_taskbar_restart_message(restart: u32, message: u32) -> bool {
        restart != 0 && message == restart
    }
    fn data(hwnd: HWND, icon: HICON) -> NOTIFYICONDATAW {
        let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = hwnd;
        data.uID = 1;
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = CALLBACK;
        data.hIcon = icon;
        let tip = wide(crate::i18n::text("msg.1cfb8bc6b84616fd"));
        for (slot, unit) in data.szTip.iter_mut().take(127).zip(tip.iter()) {
            *slot = *unit;
        }
        data
    }
    unsafe fn add(hwnd: HWND, icon: HICON) -> bool {
        let mut notification = data(hwnd, icon);
        if Shell_NotifyIconW(NIM_ADD, &notification) == 0 {
            return false;
        }
        notification.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        Shell_NotifyIconW(NIM_SETVERSION, &notification);
        true
    }
    unsafe extern "system" fn procedure(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        if message == WM_NCCREATE {
            let create = &*(l as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
        }
        let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
        if !state.is_null() {
            let icon = (*state).icon;
            if is_taskbar_restart_message((*state).restart, message) {
                
                add(hwnd, icon);
                return 0;
            }
            if message == CALLBACK {
                let event = l as u32 & 0xffff;
                let action = match event {
                    NIN_SELECT | NIN_KEYSELECT => Some(Action::Show),
                    WM_CONTEXTMENU => {
                        let menu = CreatePopupMenu();
                        if menu.is_null() {
                            return 0;
                        }
                        AppendMenuW(
                            menu,
                            MF_STRING,
                            1,
                            wide(crate::i18n::text("msg.c8fcbbc5490cf780")).as_ptr(),
                        );
                        let flags = MF_STRING
                            | if (*state).modal {
                                MF_GRAYED
                            } else {
                                MF_ENABLED
                            };
                        AppendMenuW(
                            menu,
                            flags,
                            2,
                            wide(crate::i18n::text("msg.9463fe32c14db81b")).as_ptr(),
                        );
                        AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
                        AppendMenuW(
                            menu,
                            flags,
                            3,
                            wide(crate::i18n::text("msg.5690c2e63b9da5a0")).as_ptr(),
                        );
                        let mut point: POINT = std::mem::zeroed();
                        GetCursorPos(&mut point);
                        SetForegroundWindow(hwnd);
                        let command = TrackPopupMenu(
                            menu,
                            TPM_RETURNCMD | TPM_RIGHTBUTTON,
                            point.x,
                            point.y,
                            0,
                            hwnd,
                            ptr::null(),
                        );
                        DestroyMenu(menu);
                        PostMessageW(hwnd, WM_NULL, 0, 0);
                        let notification = data(hwnd, icon);
                        Shell_NotifyIconW(NIM_SETFOCUS, &notification);
                        match command {
                            1 => Some(Action::Show),
                            2 => Some(Action::Hide),
                            3 => Some(Action::Exit),
                            _ => None,
                        }
                    }
                    _ => None,
                };
                if let Some(action) = action {
                    (*state).events.push_back(action);
                    if action == Action::Show {
                        if let Some(root) = crate::ui_dialogs::main_native_window() {
                            let root = root as HWND;
                            if IsWindowVisible(root) == 0 || IsIconic(root) != 0 {
                                let show = if IsIconic(root) != 0 { SW_RESTORE } else { SW_SHOW };
                                ShowWindow(root, show);
                                SetForegroundWindow(root);
                            }
                        }
                    }
                    (*state).ctx.request_repaint();
                }
                return 0;
            }
        }
        DefWindowProcW(hwnd, message, w, l)
    }
    pub struct Tray {
        hwnd: HWND,
        state: Box<State>,
    }
    impl Tray {
        pub fn new(ctx: &egui::Context) -> anyhow::Result<Self> {
            unsafe {
                let bytes = include_bytes!("../assets/codebase.ico");
                let count = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
                let offset = (0..count)
                    .map(|i| 6 + i * 16)
                    .find(|&i| bytes[i] == 32)
                    .unwrap_or(6);
                let size = u32::from_le_bytes(bytes[offset + 8..offset + 12].try_into().unwrap());
                let start = u32::from_le_bytes(bytes[offset + 12..offset + 16].try_into().unwrap())
                    as usize;
                let icon = CreateIconFromResourceEx(
                    bytes[start..].as_ptr() as *mut u8,
                    size,
                    1,
                    0x30000,
                    32,
                    32,
                    LR_DEFAULTCOLOR,
                );
                anyhow::ensure!(!icon.is_null(), crate::i18n::text("msg.8160c0e0177196f1"));
                let module = GetModuleHandleW(ptr::null());
                let name = wide("Qzartec Terminal.NotificationArea");
                let mut class: WNDCLASSW = std::mem::zeroed();
                class.lpfnWndProc = Some(procedure);
                class.hInstance = module;
                class.lpszClassName = name.as_ptr();
                RegisterClassW(&class);
                let mut state = Box::new(State {
                    ctx: ctx.clone(),
                    events: VecDeque::new(),
                    icon,
                    restart: RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()),
                    modal: false,
                    language: crate::i18n::language(),
                    
                });
                let hwnd = CreateWindowExW(
                    WS_EX_TOOLWINDOW,
                    name.as_ptr(),
                    wide("QUASAR tray").as_ptr(),
                    WS_POPUP,
                    0,
                    0,
                    0,
                    0,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    module,
                    &mut *state as *mut State as *const _,
                );
                if hwnd.is_null() {
                    DestroyIcon(icon);
                    anyhow::bail!(crate::i18n::text("msg.0456b5a40e28925b"));
                }
                if !add(hwnd, icon) {
                    DestroyWindow(hwnd);
                    DestroyIcon(icon);
                    anyhow::bail!(crate::i18n::text("msg.02fbcb9bfa4d34de"));
                }
                Ok(Self { hwnd, state })
            }
        }
        pub fn poll(&mut self, modal: bool) -> Vec<Action> {
            self.state.modal = modal;
            if self.state.language != crate::i18n::language() {
                let mut notification = data(self.hwnd, self.state.icon);
                notification.uFlags = NIF_TIP | NIF_SHOWTIP;
                if unsafe { Shell_NotifyIconW(NIM_MODIFY, &notification) } != 0 {
                    self.state.language = crate::i18n::language();
                }
            }
            self.state.events.drain(..).collect()
        }
        pub fn is_alive(&mut self) -> bool {
            true
        }
    }
    impl Drop for Tray {
        fn drop(&mut self) {
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &data(self.hwnd, self.state.icon));
                DestroyWindow(self.hwnd);
                DestroyIcon(self.state.icon);
            }
        }
    }
    
}
#[allow(dead_code)]
fn parse_helper_action(line: &str) -> Option<Action> {
    match line.trim() {
        "show" => Some(Action::Show),
        "hide" => Some(Action::Hide),
        "exit" => Some(Action::Exit),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
pub const LINUX_HELPER_ARG: &str = "--tray-helper";

#[cfg(target_os = "linux")]
mod platform {
    use super::{parse_helper_action, Action, LINUX_HELPER_ARG};
    use eframe::egui;
    use std::{
        io::{BufRead, BufReader, Write},
        os::unix::process::CommandExt,
        process::{Child, ChildStdin, Command, Stdio},
        sync::mpsc,
        time::Duration,
    };

    pub struct Tray {
        child: Child,
        stdin: Option<ChildStdin>,
        events: mpsc::Receiver<Action>,
        modal: bool,
        language: crate::i18n::Language,
        alive: bool,
    }

    impl Tray {
        pub fn new(ctx: &egui::Context) -> anyhow::Result<Self> {
            let has_display = std::env::var_os("DISPLAY").is_some()
                || std::env::var_os("WAYLAND_DISPLAY").is_some();
            if !has_display {
                anyhow::bail!("no graphical display available for system tray");
            }
            let exe = std::env::current_exe()?;
            let mut cmd = Command::new(exe);
            cmd.arg(LINUX_HELPER_ARG)
                .env("QZARTEC_UI_LANGUAGE", crate::i18n::language().code())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            unsafe {
                cmd.pre_exec(|| {
                    libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                    Ok(())
                });
            }
            let mut child = cmd.spawn()?;
            let stdin = child.stdin.take();
            let stdout = child
                .stdout
                .take()
                .ok_or_else(|| anyhow::anyhow!("tray helper stdout unavailable"))?;
            let (ready_tx, ready_rx) = mpsc::channel::<bool>();
            let (tx, rx) = mpsc::channel::<Action>();
            let repaint_ctx = ctx.clone();
            std::thread::Builder::new()
                .name("quasar-linux-tray".into())
                .spawn(move || {
                    let mut reader = BufReader::new(stdout);
                    let mut line = String::new();
                    let ready = reader
                        .read_line(&mut line)
                        .ok()
                        .is_some_and(|n| n > 0 && line.trim() == "ready");
                    let _ = ready_tx.send(ready);
                    if !ready {
                        return;
                    }
                    loop {
                        line.clear();
                        match reader.read_line(&mut line) {
                            Ok(0) | Err(_) => break,
                            Ok(_) => {
                                if let Some(action) = parse_helper_action(&line) {
                                    if tx.send(action).is_err() {
                                        break;
                                    }
                                    repaint_ctx.request_repaint();
                                }
                            }
                        }
                    }
                })?;
            match ready_rx.recv_timeout(Duration::from_secs(2)) {
                Ok(true) => Ok(Self {
                    child,
                    stdin,
                    events: rx,
                    modal: false,
                    language: crate::i18n::language(),
                    alive: true,
                }),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    anyhow::bail!("linux tray helper failed to initialize");
                }
            }
        }

        pub fn poll(&mut self, modal: bool) -> Vec<Action> {
            if self.modal != modal {
                self.modal = modal;
                if let Some(stdin) = self.stdin.as_mut() {
                    if writeln!(stdin, "modal {}", if modal { 1 } else { 0 }).is_err()
                        || stdin.flush().is_err()
                    {
                        self.alive = false;
                    }
                }
            }
            let current_language = crate::i18n::language();
            if self.language != current_language {
                self.language = current_language;
                if let Some(stdin) = self.stdin.as_mut() {
                    if writeln!(stdin, "lang {}", current_language.code()).is_err()
                        || stdin.flush().is_err()
                    {
                        self.alive = false;
                    }
                }
            }
            let mut out = Vec::new();
            loop {
                match self.events.try_recv() {
                    Ok(action) => out.push(action),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        self.alive = false;
                        break;
                    }
                }
            }
            if self.alive {
                if let Ok(Some(_)) = self.child.try_wait() {
                    self.alive = false;
                }
            }
            out
        }

        pub fn is_alive(&mut self) -> bool {
            if self.alive {
                if let Ok(Some(_)) = self.child.try_wait() {
                    self.alive = false;
                }
            }
            self.alive
        }
    }

    impl Drop for Tray {
        fn drop(&mut self) {
            if let Some(mut stdin) = self.stdin.take() {
                let _ = writeln!(stdin, "quit");
                let _ = stdin.flush();
            }
            let deadline = std::time::Instant::now() + Duration::from_millis(400);
            while std::time::Instant::now() < deadline {
                match self.child.try_wait() {
                    Ok(Some(_)) | Err(_) => return,
                    Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                }
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    /// Runs the isolated GTK/AppIndicator tray helper subprocess on Linux.
    pub fn run_linux_helper() -> anyhow::Result<()> {
        use gtk::prelude::*;
        use std::ffi::{c_char, c_int, c_void, CString};

        gtk::init().map_err(|_| anyhow::anyhow!("gtk::init failed"))?;

        let icon_dir = tempfile::tempdir()?;
        let icon_path = icon_dir.path().join("quasar-tray.png");
        std::fs::write(&icon_path, include_bytes!("../assets/codebase-256.png"))?;

        let menu = gtk::Menu::new();
        let show_item = gtk::MenuItem::with_label(crate::i18n::text("msg.c8fcbbc5490cf780"));
        let hide_item = gtk::MenuItem::with_label(crate::i18n::text("msg.9463fe32c14db81b"));
        let sep_item = gtk::SeparatorMenuItem::new();
        let exit_item = gtk::MenuItem::with_label(crate::i18n::text("msg.5690c2e63b9da5a0"));

        let emit = |cmd: &'static str| {
            let mut out = std::io::stdout().lock();
            let _ = writeln!(out, "{cmd}");
            let _ = out.flush();
        };

        show_item.connect_activate(move |_| emit("show"));
        hide_item.connect_activate(move |_| emit("hide"));
        exit_item.connect_activate(move |_| emit("exit"));

        let allow_hide = super::supports_hide_to_tray();
        menu.append(&show_item);
        if allow_hide {
            menu.append(&hide_item);
        }
        menu.append(&sep_item);
        menu.append(&exit_item);
        menu.show_all();

        // Try Ayatana AppIndicator / AppIndicator3 dynamically (works on Wayland GNOME/KDE/Sway).
        type AppIndicatorNewWithPath = unsafe extern "C" fn(
            id: *const c_char,
            icon_name: *const c_char,
            category: c_int,
            icon_theme_path: *const c_char,
        ) -> *mut c_void;
        type AppIndicatorSetStatus = unsafe extern "C" fn(indicator: *mut c_void, status: c_int);
        type AppIndicatorSetMenu = unsafe extern "C" fn(indicator: *mut c_void, menu: *mut c_void);
        type AppIndicatorSetTitle = unsafe extern "C" fn(indicator: *mut c_void, title: *const c_char);

        let mut indicator_handle: Option<(*mut c_void, Option<AppIndicatorSetTitle>)> = None;
        for lib_name in [
            b"libayatana-appindicator3.so.1\0".as_slice(),
            b"libappindicator3.so.1\0".as_slice(),
        ] {
            let lib = unsafe { libc::dlopen(lib_name.as_ptr().cast(), libc::RTLD_LAZY) };
            if lib.is_null() {
                continue;
            }
            unsafe {
                let new_fn = libc::dlsym(lib, b"app_indicator_new_with_path\0".as_ptr().cast());
                let set_status = libc::dlsym(lib, b"app_indicator_set_status\0".as_ptr().cast());
                let set_menu = libc::dlsym(lib, b"app_indicator_set_menu\0".as_ptr().cast());
                let set_title = libc::dlsym(lib, b"app_indicator_set_title\0".as_ptr().cast());
                if !new_fn.is_null() && !set_status.is_null() && !set_menu.is_null() {
                    let new_fn: AppIndicatorNewWithPath = std::mem::transmute(new_fn);
                    let set_status: AppIndicatorSetStatus = std::mem::transmute(set_status);
                    let set_menu: AppIndicatorSetMenu = std::mem::transmute(set_menu);
                    let id = CString::new("quasar-terminal")?;
                    let icon = CString::new("quasar-tray")?;
                    let theme_path = CString::new(icon_dir.path().to_string_lossy().as_ref())?;
                    // Category 0 = APPLICATION_STATUS, Status 1 = ACTIVE
                    let ind = new_fn(id.as_ptr(), icon.as_ptr(), 0, theme_path.as_ptr());
                    if !ind.is_null() {
                        let menu_ptr: *mut gtk::ffi::GtkMenu =
                            gtk::glib::translate::ToGlibPtr::to_glib_none(&menu).0;
                        set_menu(ind, menu_ptr.cast());
                        set_status(ind, 1);
                        let set_title_fn = if !set_title.is_null() {
                            let set_title: AppIndicatorSetTitle = std::mem::transmute(set_title);
                            if let Ok(title) = CString::new(crate::i18n::text("msg.1cfb8bc6b84616fd")) {
                                set_title(ind, title.as_ptr());
                            }
                            Some(set_title)
                        } else {
                            None
                        };
                        indicator_handle = Some((ind, set_title_fn));
                        break;
                    }
                }
            }
        }

        // Fallback to GTK3 GtkStatusIcon via dlopen when AppIndicator library is absent (X11 / XFCE / MATE).
        type GtkStatusIconSetTooltip = unsafe extern "C" fn(*mut c_void, *const c_char);
        type GtkMenuPopupAtPointer = unsafe extern "C" fn(*mut c_void, *const c_void);
        struct PopupData {
            menu: *mut c_void,
            popup_at_pointer: GtkMenuPopupAtPointer,
        }
        unsafe extern "C" fn on_status_icon_activate(_icon: *mut c_void, _data: *mut c_void) {
            let mut out = std::io::stdout().lock();
            let _ = writeln!(out, "show");
            let _ = out.flush();
        }
        unsafe extern "C" fn on_status_icon_popup(
            _icon: *mut c_void,
            _button: u32,
            _activate_time: u32,
            data: *mut c_void,
        ) {
            if !data.is_null() {
                let popup = &*(data as *const PopupData);
                (popup.popup_at_pointer)(popup.menu, std::ptr::null());
            }
        }
        let mut _popup_data: Option<Box<PopupData>> = None;
        let status_icon: Option<(*mut c_void, Option<GtkStatusIconSetTooltip>)> =
            if indicator_handle.is_none() {
                type GtkStatusIconNewFromFile = unsafe extern "C" fn(*const c_char) -> *mut c_void;
                type GtkStatusIconSetVisible = unsafe extern "C" fn(*mut c_void, c_int);
                type GSignalConnectData = unsafe extern "C" fn(
                    instance: *mut c_void,
                    detailed_signal: *const c_char,
                    c_handler: *const c_void,
                    data: *mut c_void,
                    destroy_data: *const c_void,
                    connect_flags: c_int,
                ) -> libc::c_ulong;
                let lib = unsafe { libc::dlopen(b"libgtk-3.so.0\0".as_ptr().cast(), libc::RTLD_LAZY) };
                if !lib.is_null() {
                    unsafe {
                        let new_fn =
                            libc::dlsym(lib, b"gtk_status_icon_new_from_file\0".as_ptr().cast());
                        let tip_fn =
                            libc::dlsym(lib, b"gtk_status_icon_set_tooltip_text\0".as_ptr().cast());
                        let vis_fn =
                            libc::dlsym(lib, b"gtk_status_icon_set_visible\0".as_ptr().cast());
                        let popup_fn =
                            libc::dlsym(lib, b"gtk_menu_popup_at_pointer\0".as_ptr().cast());
                        let connect_fn =
                            libc::dlsym(lib, b"g_signal_connect_data\0".as_ptr().cast());
                        if !new_fn.is_null()
                            && !vis_fn.is_null()
                            && !popup_fn.is_null()
                            && !connect_fn.is_null()
                        {
                            let new_fn: GtkStatusIconNewFromFile = std::mem::transmute(new_fn);
                            let vis_fn: GtkStatusIconSetVisible = std::mem::transmute(vis_fn);
                            let popup_fn: GtkMenuPopupAtPointer = std::mem::transmute(popup_fn);
                            let connect_fn: GSignalConnectData = std::mem::transmute(connect_fn);
                            let path_c = CString::new(icon_path.to_string_lossy().as_ref())?;
                            let icon = new_fn(path_c.as_ptr());
                            if !icon.is_null() {
                                let menu_ptr: *mut gtk::ffi::GtkMenu =
                                    gtk::glib::translate::ToGlibPtr::to_glib_none(&menu).0;
                                let mut boxed = Box::new(PopupData {
                                    menu: menu_ptr.cast(),
                                    popup_at_pointer: popup_fn,
                                });
                                let activate_id = connect_fn(
                                    icon,
                                    b"activate\0".as_ptr().cast(),
                                    on_status_icon_activate as *const c_void,
                                    std::ptr::null_mut(),
                                    std::ptr::null(),
                                    0,
                                );
                                let popup_id = connect_fn(
                                    icon,
                                    b"popup-menu\0".as_ptr().cast(),
                                    on_status_icon_popup as *const c_void,
                                    (&mut *boxed as *mut PopupData).cast(),
                                    std::ptr::null(),
                                    0,
                                );
                                if activate_id != 0 && popup_id != 0 {
                                    let tip_fn_opt = if !tip_fn.is_null() {
                                        let tip_fn: GtkStatusIconSetTooltip =
                                            std::mem::transmute(tip_fn);
                                        if let Ok(tip) =
                                            CString::new(crate::i18n::text("msg.1cfb8bc6b84616fd"))
                                        {
                                            tip_fn(icon, tip.as_ptr());
                                        }
                                        Some(tip_fn)
                                    } else {
                                        None
                                    };
                                    vis_fn(icon, 1);
                                    _popup_data = Some(boxed);
                                    Some((icon, tip_fn_opt))
                                } else {
                                    vis_fn(icon, 0);
                                    None
                                }
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    }
                } else {
                    None
                }
            } else {
                None
            };
        if indicator_handle.is_none() && status_icon.is_none() {
            anyhow::bail!("no Linux tray backend available");
        }

        // Listen for modal/lang/quit commands from parent process on stdin.
        let (cmd_tx, cmd_rx) = mpsc::channel::<String>();
        std::thread::spawn(move || {
            let stdin = std::io::stdin();
            for line in stdin.lock().lines().map_while(Result::ok) {
                let is_quit = line.trim() == "quit";
                let _ = cmd_tx.send(line);
                if is_quit {
                    break;
                }
            }
            let _ = cmd_tx.send("quit".to_string());
        });

        let show_for_timer = show_item.clone();
        let hide_for_timer = hide_item.clone();
        let exit_for_timer = exit_item.clone();
        let indicator_for_timer = indicator_handle;
        let status_icon_for_timer = status_icon;
        gtk::glib::timeout_add_local(Duration::from_millis(100), move || {
            while let Ok(line) = cmd_rx.try_recv() {
                let trimmed = line.trim();
                match trimmed {
                    "modal 1" => {
                        hide_for_timer.set_sensitive(false);
                        exit_for_timer.set_sensitive(false);
                    }
                    "modal 0" => {
                        hide_for_timer.set_sensitive(true);
                        exit_for_timer.set_sensitive(true);
                    }
                    "quit" => {
                        gtk::main_quit();
                        return gtk::glib::ControlFlow::Break;
                    }
                    _ => {
                        if let Some(code) = trimmed.strip_prefix("lang ") {
                            crate::i18n::initialize_child(Some(code));
                            show_for_timer.set_label(crate::i18n::text("msg.c8fcbbc5490cf780"));
                            hide_for_timer.set_label(crate::i18n::text("msg.9463fe32c14db81b"));
                            exit_for_timer.set_label(crate::i18n::text("msg.5690c2e63b9da5a0"));
                            if let Ok(title) =
                                CString::new(crate::i18n::text("msg.1cfb8bc6b84616fd"))
                            {
                                if let Some((ind, Some(set_title))) = indicator_for_timer {
                                    unsafe { set_title(ind, title.as_ptr()) };
                                }
                                if let Some((icon, Some(set_tip))) = status_icon_for_timer {
                                    unsafe { set_tip(icon, title.as_ptr()) };
                                }
                            }
                        }
                    }
                }
            }
            gtk::glib::ControlFlow::Continue
        });

        {
            let mut out = std::io::stdout().lock();
            writeln!(out, "ready")?;
            out.flush()?;
        }

        gtk::main();
        let _ = _popup_data;
        let _ = icon_dir;
        Ok(())
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod platform {
    use super::Action;
    pub struct Tray;
    impl Tray {
        pub fn new(_: &eframe::egui::Context) -> anyhow::Result<Self> {
            anyhow::bail!("system tray is not supported on this platform")
        }
        pub fn poll(&mut self, _: bool) -> Vec<Action> {
            Vec::new()
        }
        pub fn is_alive(&mut self) -> bool {
            false
        }
    }
}

#[cfg(target_os = "linux")]
pub use platform::run_linux_helper;
pub use platform::Tray;


