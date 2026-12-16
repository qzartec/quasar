#[cfg(target_os = "linux")]
pub const I18N_SUMMON_HOTKEY_WAYLAND_HINT: &str = "msg.b9c8c0073f8b982e";
#[cfg(target_os = "linux")]
pub const I18N_SUMMON_HOTKEY_X11_HINT: &str = "msg.08a043619e40801a";
#[cfg(not(any(windows, target_os = "linux")))]
pub const I18N_SUMMON_HOTKEY_UNSUPPORTED_HINT: &str = "msg.c99694ab61484827";



#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    Show,
    Hide,
    NewLocalTerminal,
    Exit,
    FocusTab(u64),
}





#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PrimaryTrayMenuItem {
    command_id: usize,
    label_key: &'static str,
    enabled: bool,
}

#[cfg(any(windows, test))]
fn resolve_primary_tray_menu_item(
    window_visible: bool,
    window_minimized: bool,
    modal: bool,
) -> PrimaryTrayMenuItem {
    if !window_visible {
        PrimaryTrayMenuItem {
            command_id: 1,
            label_key: "msg.c8fcbbc5490cf780",
            enabled: true,
        }
    } else if window_minimized {
        PrimaryTrayMenuItem {
            command_id: 1,
            label_key: "msg.76f55a988f8ada62",
            enabled: true,
        }
    } else {
        PrimaryTrayMenuItem {
            command_id: 2,
            label_key: "msg.9463fe32c14db81b",
            enabled: !modal,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SummonHotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub super_key: bool,
    pub key: String,
}

impl SummonHotkey {
    pub fn has_modifier(&self) -> bool {
        self.ctrl || self.alt || self.shift || self.super_key
    }

    pub fn is_valid(&self) -> bool {
        let Some(kind) = classify_summon_key(&self.key) else {
            return false;
        };
        match kind {
            SummonKeyKind::Standalone => true,
            SummonKeyKind::ModifierRequired => self.has_modifier(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SummonKeyKind {
    Standalone,
    ModifierRequired,
}

fn classify_summon_key(raw: &str) -> Option<SummonKeyKind> {
    let key = raw.trim();
    if key.is_empty() {
        return None;
    }
    let upper = key.to_ascii_uppercase();
    if let Some(rest) = upper.strip_prefix('F') {
        if let Ok(num) = rest.parse::<u8>() {
            if (1..=12).contains(&num) {
                return Some(SummonKeyKind::Standalone);
            }
        }
    }
    if upper == "PAUSE" {
        return Some(SummonKeyKind::Standalone);
    }
    if upper.len() == 1 {
        let ch = upper.as_bytes()[0];
        if ch.is_ascii_uppercase() || ch.is_ascii_digit() {
            return Some(SummonKeyKind::ModifierRequired);
        }
    }
    match upper.as_str() {
        "`" | "~" | "BACKQUOTE" | "GRAVE" | "TILDE" | "SPACE" | "TAB" | "ENTER" | "RETURN"
        | "ESCAPE" | "ESC" | "INSERT" | "DELETE" | "HOME" | "END" | "PAGEUP" | "PAGEDOWN"
        | "UP" | "DOWN" | "LEFT" | "RIGHT" | "-" | "MINUS" | "=" | "EQUAL" | "["
        | "BRACKETLEFT" | "]" | "BRACKETRIGHT" | "\\" | "BACKSLASH" | ";" | "SEMICOLON" | "'"
        | "QUOTE" | "," | "COMMA" | "." | "PERIOD" | "/" | "SLASH" => {
            Some(SummonKeyKind::ModifierRequired)
        }
        _ => None,
    }
}

#[cfg(any(windows, test))]
fn resolve_summon_tray_action(window_visible_and_focused: bool, modal: bool) -> TrayAction {
    if window_visible_and_focused && !modal {
        TrayAction::Hide
    } else {
        TrayAction::Show
    }
}



pub fn summon_hotkey_supported_on_platform() -> bool {
    #[cfg(windows)]
    {
        true
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(any(windows, test))]
fn apply_summon_hotkey_transition<Reg, Unreg>(
    current: &mut Option<SummonHotkey>,
    registered: &mut bool,
    requested: Option<&SummonHotkey>,
    mut unregister: Unreg,
    mut register: Reg,
) -> bool
where
    Unreg: FnMut(),
    Reg: FnMut(&SummonHotkey) -> bool,
{
    let Some(next) = requested else {
        if *registered {
            unregister();
            *registered = false;
        }
        *current = None;
        return true;
    };
    if !next.is_valid() {
        return false;
    }
    if *registered && current.as_ref() == Some(next) {
        return true;
    }
    let previous = if *registered { current.clone() } else { None };
    if *registered {
        unregister();
        *registered = false;
        *current = None;
    }
    if register(next) {
        *registered = true;
        *current = Some(next.clone());
        return true;
    }
    if let Some(prev) = previous {
        if register(&prev) {
            *registered = true;
            *current = Some(prev);
        }
    }
    false
}

#[cfg(any(target_os = "linux", test))]
fn sanitize_notification_field(raw: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if out.chars().count() >= max_chars {
            break;
        }
        if ch == '\0' {
            continue;
        }
        if ch.is_control() {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out.trim().to_owned()
}

#[cfg(any(target_os = "linux", test))]
fn linux_notification_urgency(severity: u8) -> (&'static str, u8) {
    match severity {
        2 => ("critical", 2),
        _ => ("normal", 1),
    }
}

#[cfg(any(target_os = "linux", test))]
fn format_gvariant_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('\'');
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

pub fn summon_hotkey_platform_hint() -> Option<&'static str> {
    #[cfg(windows)]
    {
        None
    }
    #[cfg(target_os = "linux")]
    {
        if supports_hide_to_tray() {
            Some(I18N_SUMMON_HOTKEY_X11_HINT)
        } else {
            Some(I18N_SUMMON_HOTKEY_WAYLAND_HINT)
        }
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        Some(I18N_SUMMON_HOTKEY_UNSUPPORTED_HINT)
    }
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
    
    use super::{
        resolve_primary_tray_menu_item, resolve_summon_tray_action, SummonHotkey, TrayAction,
    };
    use eframe::egui;
    use std::{collections::VecDeque, ptr};
    use windows_sys::Win32::{
        Foundation::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::{
                RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL,
                MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F1,
                VK_F10, VK_F11, VK_F12, VK_F2, VK_F3, VK_F4, VK_F5, VK_F6, VK_F7, VK_F8, VK_F9,
                VK_HOME, VK_INSERT, VK_LEFT, VK_NEXT, VK_OEM_1, VK_OEM_2, VK_OEM_3, VK_OEM_4,
                VK_OEM_5, VK_OEM_6, VK_OEM_7, VK_OEM_COMMA, VK_OEM_MINUS, VK_OEM_PERIOD,
                VK_OEM_PLUS, VK_PAUSE, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB, VK_UP,
            },
            Shell::*,
            WindowsAndMessaging::*,
        },
    };
    const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;
    const CALLBACK: u32 = WM_APP + 43;
    const SUMMON_HOTKEY_ID: i32 = 0x5153;
    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }
    fn copy_wide_into(dst: &mut [u16], text: &str) {
        dst.fill(0);
        if dst.is_empty() {
            return;
        }
        let max_units = dst.len() - 1;
        for (slot, unit) in dst.iter_mut().take(max_units).zip(text.encode_utf16()) {
            *slot = unit;
        }
    }
    fn key_to_vk(raw: &str) -> Option<u32> {
        let upper = raw.trim().to_ascii_uppercase();
        if upper.len() == 1 {
            let b = upper.as_bytes()[0];
            if b.is_ascii_uppercase() || b.is_ascii_digit() {
                return Some(u32::from(b));
            }
        }
        let vk = match upper.as_str() {
            "F1" => VK_F1,
            "F2" => VK_F2,
            "F3" => VK_F3,
            "F4" => VK_F4,
            "F5" => VK_F5,
            "F6" => VK_F6,
            "F7" => VK_F7,
            "F8" => VK_F8,
            "F9" => VK_F9,
            "F10" => VK_F10,
            "F11" => VK_F11,
            "F12" => VK_F12,
            "PAUSE" => VK_PAUSE,
            "`" | "~" | "BACKQUOTE" | "GRAVE" | "TILDE" => VK_OEM_3,
            "SPACE" => VK_SPACE,
            "TAB" => VK_TAB,
            "ENTER" | "RETURN" => VK_RETURN,
            "ESCAPE" | "ESC" => VK_ESCAPE,
            "INSERT" => VK_INSERT,
            "DELETE" => VK_DELETE,
            "HOME" => VK_HOME,
            "END" => VK_END,
            "PAGEUP" => VK_PRIOR,
            "PAGEDOWN" => VK_NEXT,
            "UP" => VK_UP,
            "DOWN" => VK_DOWN,
            "LEFT" => VK_LEFT,
            "RIGHT" => VK_RIGHT,
            "-" | "MINUS" => VK_OEM_MINUS,
            "=" | "EQUAL" => VK_OEM_PLUS,
            "[" | "BRACKETLEFT" => VK_OEM_4,
            "]" | "BRACKETRIGHT" => VK_OEM_6,
            "\\" | "BACKSLASH" => VK_OEM_5,
            ";" | "SEMICOLON" => VK_OEM_1,
            "'" | "QUOTE" => VK_OEM_7,
            "," | "COMMA" => VK_OEM_COMMA,
            "." | "PERIOD" => VK_OEM_PERIOD,
            "/" | "SLASH" => VK_OEM_2,
            _ => return None,
        };
        Some(u32::from(vk))
    }
    fn hotkey_modifiers(hotkey: &SummonHotkey) -> HOT_KEY_MODIFIERS {
        let mut mods: HOT_KEY_MODIFIERS = MOD_NOREPEAT;
        if hotkey.ctrl {
            mods |= MOD_CONTROL;
        }
        if hotkey.alt {
            mods |= MOD_ALT;
        }
        if hotkey.shift {
            mods |= MOD_SHIFT;
        }
        if hotkey.super_key {
            mods |= MOD_WIN;
        }
        mods
    }
    struct State {
        ctx: egui::Context,
        events: VecDeque<TrayAction>,
        icon: HICON,
        restart: u32,
        modal: bool,
        language: crate::i18n::Language,
        pending_notification_tab: Option<u64>,
        hotkey_registered: bool,
        active_hotkey: Option<SummonHotkey>,
        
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
            if message == WM_HOTKEY && w == SUMMON_HOTKEY_ID as usize {
                let is_visible_and_focused =
                    if let Some(root) = crate::ui_dialogs::main_native_window() {
                        let root = root as HWND;
                        IsWindowVisible(root) != 0
                            && IsIconic(root) == 0
                            && GetForegroundWindow() == root
                    } else {
                        false
                    };
                let action = resolve_summon_tray_action(is_visible_and_focused, (*state).modal);
                (*state).events.push_back(action);
                if action == TrayAction::Show {
                    if let Some(root) = crate::ui_dialogs::main_native_window() {
                        let root = root as HWND;
                        if IsWindowVisible(root) == 0 || IsIconic(root) != 0 {
                            let show = if IsIconic(root) != 0 { SW_RESTORE } else { SW_SHOW };
                            ShowWindow(root, show);
                        }
                        SetForegroundWindow(root);
                    }
                }
                (*state).ctx.request_repaint();
                return 0;
            }
            if message == CALLBACK {
                let event = l as u32 & 0xffff;
                let action = match event {
                    NIN_SELECT | NIN_KEYSELECT => Some(TrayAction::Show),
                    NIN_BALLOONUSERCLICK => Some(
                        (*state)
                            .pending_notification_tab
                            .take()
                            .map_or(TrayAction::Show, TrayAction::FocusTab),
                    ),
                    NIN_BALLOONTIMEOUT | NIN_BALLOONHIDE => {
                        (*state).pending_notification_tab = None;
                        None
                    }
                    WM_CONTEXTMENU => {
                        let menu = CreatePopupMenu();
                        if menu.is_null() {
                            return 0;
                        }
                        let (window_visible, window_minimized) =
                            if let Some(root) = crate::ui_dialogs::main_native_window() {
                                let root = root as HWND;
                                (IsWindowVisible(root) != 0, IsIconic(root) != 0)
                            } else {
                                (false, false)
                            };
                        let primary = resolve_primary_tray_menu_item(
                            window_visible,
                            window_minimized,
                            (*state).modal,
                        );
                        let primary_flags = MF_STRING
                            | if primary.enabled {
                                MF_ENABLED
                            } else {
                                MF_GRAYED
                            };
                        AppendMenuW(
                            menu,
                            primary_flags,
                            primary.command_id,
                            wide(crate::i18n::text(primary.label_key)).as_ptr(),
                        );
                        SetMenuDefaultItem(menu, primary.command_id as u32, 0);
                        let flags = MF_STRING
                            | if (*state).modal {
                                MF_GRAYED
                            } else {
                                MF_ENABLED
                            };
                        AppendMenuW(
                            menu,
                            flags,
                            4,
                            wide(crate::i18n::text("msg.8927965126ebb27d")).as_ptr(),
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
                            1 => Some(TrayAction::Show),
                            2 => Some(TrayAction::Hide),
                            3 => Some(TrayAction::Exit),
                            4 => Some(TrayAction::NewLocalTerminal),
                            _ => None,
                        }
                    }
                    _ => None,
                };
                if let Some(action) = action {
                    (*state).events.push_back(action);
                    if matches!(
                        action,
                        TrayAction::Show | TrayAction::FocusTab(_) | TrayAction::NewLocalTerminal
                    ) {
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
                    pending_notification_tab: None,
                    hotkey_registered: false,
                    active_hotkey: None,
                    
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
        
        pub fn poll_actions(&mut self, modal: bool) -> Vec<TrayAction> {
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
        pub fn set_summon_hotkey(&mut self, hotkey: Option<&SummonHotkey>) -> bool {
            let hwnd = self.hwnd;
            super::apply_summon_hotkey_transition(
                &mut self.state.active_hotkey,
                &mut self.state.hotkey_registered,
                hotkey,
                || {
                    // SAFETY: `hwnd` is a valid tray message window owned by `Tray`.
                    unsafe {
                        UnregisterHotKey(hwnd, SUMMON_HOTKEY_ID);
                    }
                },
                |hk| {
                    let Some(vk) = key_to_vk(&hk.key) else {
                        return false;
                    };
                    let mods = hotkey_modifiers(hk);
                    // SAFETY: `hwnd` is a valid message window owned by `Tray` and `SUMMON_HOTKEY_ID` is unique to it.
                    unsafe { RegisterHotKey(hwnd, SUMMON_HOTKEY_ID, mods, vk) != 0 }
                },
            )
        }
        
        pub fn notify_tab(&mut self, tab_id: u64, title: &str, body: &str, severity: u8) -> bool {
            let mut notification = data(self.hwnd, self.state.icon);
            notification.uFlags = NIF_INFO | NIF_SHOWTIP;
            copy_wide_into(&mut notification.szInfoTitle, title);
            copy_wide_into(&mut notification.szInfo, body);
            notification.dwInfoFlags = match severity {
                2 => NIIF_ERROR,
                1 => NIIF_WARNING,
                _ => NIIF_INFO,
            };
            // SAFETY: `notification` is fully initialized with `cbSize` set and `self.hwnd` is valid.
            let ok = unsafe { Shell_NotifyIconW(NIM_MODIFY, &notification) } != 0;
            if ok {
                self.state.pending_notification_tab = Some(tab_id);
            }
            ok
        }
    }
    impl Drop for Tray {
        fn drop(&mut self) {
            // SAFETY: `self.hwnd` and `self.state.icon` are owned by `Tray` and valid until destroyed here.
            unsafe {
                UnregisterHotKey(self.hwnd, SUMMON_HOTKEY_ID);
                Shell_NotifyIconW(NIM_DELETE, &data(self.hwnd, self.state.icon));
                DestroyWindow(self.hwnd);
                DestroyIcon(self.state.icon);
            }
        }
    }
    
}
#[allow(dead_code)]
fn parse_helper_tray_action(line: &str) -> Option<TrayAction> {
    let trimmed = line.trim();
    match trimmed {
        "show" => Some(TrayAction::Show),
        "hide" => Some(TrayAction::Hide),
        "new_local_terminal" => Some(TrayAction::NewLocalTerminal),
        "exit" => Some(TrayAction::Exit),
        _ => trimmed
            .strip_prefix("focus ")
            .and_then(|rest| rest.trim().parse::<u64>().ok())
            .map(TrayAction::FocusTab),
    }
}



#[cfg(target_os = "linux")]
pub const LINUX_HELPER_ARG: &str = "--tray-helper";

#[cfg(target_os = "linux")]
mod platform {
    
    use super::{
        format_gvariant_string, linux_notification_urgency, parse_helper_tray_action,
        sanitize_notification_field, SummonHotkey, TrayAction, LINUX_HELPER_ARG,
    };
    use eframe::egui;
    use std::{
        io::{BufRead, BufReader, Write},
        os::unix::process::CommandExt,
        path::Path,
        process::{Child, ChildStdin, Command, Stdio},
        sync::{
            atomic::{AtomicUsize, Ordering},
            mpsc, Arc,
        },
        time::Duration,
    };

    const MAX_CONCURRENT_NOTIFICATIONS: usize = 8;

    struct InflightGuard(Arc<AtomicUsize>);

    impl Drop for InflightGuard {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::AcqRel);
        }
    }

    fn resolve_linux_tool(abs_path: &str, fallback: &str) -> String {
        if Path::new(abs_path).is_file() {
            abs_path.to_owned()
        } else {
            fallback.to_owned()
        }
    }

    fn dispatch_linux_notification(
        tab_id: u64,
        title: &str,
        body: &str,
        severity: u8,
        events_tx: &mpsc::Sender<TrayAction>,
        ctx: &egui::Context,
    ) {
        let (urgency_str, urgency_byte) = linux_notification_urgency(severity);
        let urgency_arg = format!("--urgency={urgency_str}");
        let notify_send = resolve_linux_tool("/usr/bin/notify-send", "notify-send");
        let interactive = Command::new(&notify_send)
            .args([
                "--app-name=QUASAR",
                urgency_arg.as_str(),
                "--expire-time=10000",
                "--action=default=Focus",
                "--wait",
                "--",
                title,
                body,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output();
        match interactive {
            Ok(out) if out.status.success() => {
                if String::from_utf8_lossy(&out.stdout).trim() == "default" {
                    if events_tx.send(TrayAction::FocusTab(tab_id)).is_ok() {
                        ctx.request_repaint();
                    }
                }
                return;
            }
            Ok(_) => {
                let plain = Command::new(&notify_send)
                    .args([
                        "--app-name=QUASAR",
                        urgency_arg.as_str(),
                        "--expire-time=10000",
                        "--",
                        title,
                        body,
                    ])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
                if plain.is_ok_and(|s| s.success()) {
                    return;
                }
            }
            Err(_) => {}
        }

        let gdbus = resolve_linux_tool("/usr/bin/gdbus", "gdbus");
        let gv_title = format_gvariant_string(title);
        let gv_body = format_gvariant_string(body);
        let hints = format!("@a{{sv}} {{'urgency': <byte {urgency_byte}>}}");
        let _ = Command::new(&gdbus)
            .args([
                "call",
                "--session",
                "--dest",
                "org.freedesktop.Notifications",
                "--object-path",
                "/org/freedesktop/Notifications",
                "--method",
                "org.freedesktop.Notifications.Notify",
                "'QUASAR'",
                "uint32 0",
                "''",
                gv_title.as_str(),
                gv_body.as_str(),
                "@as []",
                hints.as_str(),
                "int32 10000",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    pub struct Tray {
        child: Child,
        stdin: Option<ChildStdin>,
        events: mpsc::Receiver<TrayAction>,
        events_tx: mpsc::Sender<TrayAction>,
        ctx: egui::Context,
        notify_inflight: Arc<AtomicUsize>,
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
            let (tx, rx) = mpsc::channel::<TrayAction>();
            let events_tx = tx.clone();
            let notify_ctx = ctx.clone();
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
                                if let Some(action) = parse_helper_tray_action(&line) {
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
                    events_tx,
                    ctx: notify_ctx,
                    notify_inflight: Arc::new(AtomicUsize::new(0)),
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

        

        pub fn poll_actions(&mut self, modal: bool) -> Vec<TrayAction> {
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

        pub fn set_summon_hotkey(&mut self, hotkey: Option<&SummonHotkey>) -> bool {
            if hotkey.is_none() {
                
                return true;
            }
            false
        }

        

        pub fn notify_tab(&mut self, tab_id: u64, title: &str, body: &str, severity: u8) -> bool {
            if !self.alive {
                return false;
            }
            let clean_title = sanitize_notification_field(title, 120);
            let clean_body = sanitize_notification_field(body, 400);
            if clean_title.is_empty() && clean_body.is_empty() {
                return false;
            }
            let mut current = self.notify_inflight.load(Ordering::Acquire);
            loop {
                if current >= MAX_CONCURRENT_NOTIFICATIONS {
                    return false;
                }
                match self.notify_inflight.compare_exchange_weak(
                    current,
                    current + 1,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                ) {
                    Ok(_) => break,
                    Err(observed) => current = observed,
                }
            }
            let inflight = Arc::clone(&self.notify_inflight);
            let events_tx = self.events_tx.clone();
            let ctx = self.ctx.clone();
            match std::thread::Builder::new()
                .name("quasar-linux-notify".into())
                .spawn(move || {
                    let _guard = InflightGuard(inflight);
                    dispatch_linux_notification(
                        tab_id,
                        &clean_title,
                        &clean_body,
                        severity,
                        &events_tx,
                        &ctx,
                    );
                }) {
                Ok(_) => true,
                Err(_) => {
                    self.notify_inflight.fetch_sub(1, Ordering::AcqRel);
                    false
                }
            }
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
        let local_term_item =
            gtk::MenuItem::with_label(crate::i18n::text("msg.8927965126ebb27d"));
        let sep_item = gtk::SeparatorMenuItem::new();
        let exit_item = gtk::MenuItem::with_label(crate::i18n::text("msg.5690c2e63b9da5a0"));

        let emit = |cmd: &'static str| {
            let mut out = std::io::stdout().lock();
            let _ = writeln!(out, "{cmd}");
            let _ = out.flush();
        };

        show_item.connect_activate(move |_| emit("show"));
        hide_item.connect_activate(move |_| emit("hide"));
        local_term_item.connect_activate(move |_| emit("new_local_terminal"));
        exit_item.connect_activate(move |_| emit("exit"));

        let allow_hide = super::supports_hide_to_tray();
        menu.append(&show_item);
        if allow_hide {
            menu.append(&hide_item);
        }
        menu.append(&local_term_item);
        menu.append(&sep_item);
        menu.append(&exit_item);
        menu.show_all();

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
        let local_term_for_timer = local_term_item.clone();
        let exit_for_timer = exit_item.clone();
        let indicator_for_timer = indicator_handle;
        let status_icon_for_timer = status_icon;
        gtk::glib::timeout_add_local(Duration::from_millis(100), move || {
            while let Ok(line) = cmd_rx.try_recv() {
                let trimmed = line.trim();
                match trimmed {
                    "modal 1" => {
                        hide_for_timer.set_sensitive(false);
                        local_term_for_timer.set_sensitive(false);
                        exit_for_timer.set_sensitive(false);
                    }
                    "modal 0" => {
                        hide_for_timer.set_sensitive(true);
                        local_term_for_timer.set_sensitive(true);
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
                            local_term_for_timer
                                .set_label(crate::i18n::text("msg.8927965126ebb27d"));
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
    
    use super::{SummonHotkey, TrayAction};
    pub struct Tray;
    impl Tray {
        pub fn new(_: &eframe::egui::Context) -> anyhow::Result<Self> {
            anyhow::bail!("system tray is not supported on this platform")
        }
        
        pub fn poll_actions(&mut self, _: bool) -> Vec<TrayAction> {
            Vec::new()
        }
        pub fn is_alive(&mut self) -> bool {
            false
        }
        pub fn set_summon_hotkey(&mut self, hotkey: Option<&SummonHotkey>) -> bool {
            hotkey.is_none()
        }
        
        pub fn notify_tab(&mut self, _tab_id: u64, _title: &str, _body: &str, _severity: u8) -> bool {
            false
        }
    }
}

#[cfg(target_os = "linux")]
pub use platform::run_linux_helper;
pub use platform::Tray;




