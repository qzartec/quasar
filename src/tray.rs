#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Show,
    Hide,
    Exit,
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
#[cfg(not(windows))]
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
    }
    
}
pub use platform::Tray;
