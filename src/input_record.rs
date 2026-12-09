
use anyhow::Result;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Key(u16, bool),
    Pointer(u16, u16, u8),
    ScreenPointer(i32, i32, u8),
    Overflow,
}

#[cfg(windows)]
mod imp {
    use super::Event;
    use anyhow::{bail, Context, Result};
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
    use std::sync::mpsc::{self, Receiver, SyncSender};
    use std::sync::Mutex;
    use std::thread::{self, JoinHandle};
    use std::time::Instant;
    use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, DispatchMessageW, GetForegroundWindow, GetMessageW,
        GetWindowThreadProcessId, PeekMessageW, PostThreadMessageW, SetWindowsHookExW,
        TranslateMessage, UnhookWindowsHookEx, HHOOK, KBDLLHOOKSTRUCT, MSG, MSLLHOOKSTRUCT,
        PM_NOREMOVE, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_USER,
    };

    static SENDER: Mutex<Option<SyncSender<Event>>> = Mutex::new(None);
    static OVERFLOW: AtomicBool = AtomicBool::new(false);
    static DESKTOP: AtomicBool = AtomicBool::new(false);
    static INCLUDE_INJECTED: AtomicBool = AtomicBool::new(false);
    static OWNER: AtomicU32 = AtomicU32::new(0);
    static BUTTONS: AtomicU8 = AtomicU8::new(0);
    static LAST_MOVE: Mutex<Option<Instant>> = Mutex::new(None);

    const WM_KEYDOWN: u32 = 0x0100;
    const WM_KEYUP: u32 = 0x0101;
    const WM_SYSKEYDOWN: u32 = 0x0104;
    const WM_SYSKEYUP: u32 = 0x0105;
    const WM_MOUSEMOVE: u32 = 0x0200;
    const WM_LBUTTONDOWN: u32 = 0x0201;
    const WM_LBUTTONUP: u32 = 0x0202;
    const WM_RBUTTONDOWN: u32 = 0x0204;
    const WM_RBUTTONUP: u32 = 0x0205;
    const WM_MBUTTONDOWN: u32 = 0x0207;
    const WM_MBUTTONUP: u32 = 0x0208;
    const WM_MOUSEWHEEL: u32 = 0x020A;
    const WM_QUIT: u32 = 0x0012;
    const LLKHF_INJECTED: u32 = 0x10;
    const LLMHF_INJECTED: u32 = 0x01;

    fn emit(event: Event) {
        if let Ok(guard) = SENDER.lock() {
            if let Some(sender) = guard.as_ref() {
                if sender.try_send(event).is_err() {
                    OVERFLOW.store(true, Ordering::Relaxed);
                }
            }
        }
    }

    fn allowed() -> bool {
        if DESKTOP.load(Ordering::Relaxed) {
            return true;
        }
        let window = unsafe { GetForegroundWindow() };
        if window.is_null() {
            return false;
        }
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(window, &mut pid);
        }
        pid != 0 && pid == OWNER.load(Ordering::Relaxed)
    }

    unsafe extern "system" fn keyboard_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code >= 0 {
            let info = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
            if (INCLUDE_INJECTED.load(Ordering::Relaxed) || info.flags & LLKHF_INJECTED == 0)
                && allowed()
            {
                let message = wparam as u32;
                let down = message == WM_KEYDOWN || message == WM_SYSKEYDOWN;
                let up = message == WM_KEYUP || message == WM_SYSKEYUP;
                if down || up {
                    emit(Event::Key(u16::try_from(info.vkCode).unwrap_or(0), down));
                }
            }
        }
        unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
    }

    unsafe extern "system" fn mouse_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code >= 0 {
            let info = unsafe { &*(lparam as *const MSLLHOOKSTRUCT) };
            if (INCLUDE_INJECTED.load(Ordering::Relaxed) || info.flags & LLMHF_INJECTED == 0)
                && allowed()
            {
                let x = info.pt.x;
                let y = info.pt.y;
                let message = wparam as u32;
                let mut mask = BUTTONS.load(Ordering::Relaxed) & 0x07;
                let mut send = false;
                match message {
                    WM_MOUSEMOVE => {
                        let mut last = LAST_MOVE
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        if last.is_none_or(|last| last.elapsed().as_millis() >= 25) {
                            *last = Some(Instant::now());
                            send = true;
                        }
                    }
                    WM_LBUTTONDOWN => {
                        mask |= 1;
                        send = true;
                    }
                    WM_LBUTTONUP => {
                        mask &= !1;
                        send = true;
                    }
                    WM_RBUTTONDOWN => {
                        mask |= 2;
                        send = true;
                    }
                    WM_RBUTTONUP => {
                        mask &= !2;
                        send = true;
                    }
                    WM_MBUTTONDOWN => {
                        mask |= 4;
                        send = true;
                    }
                    WM_MBUTTONUP => {
                        mask &= !4;
                        send = true;
                    }
                    WM_MOUSEWHEEL => {
                        let delta = ((info.mouseData >> 16) as u16) as i16;
                        mask |= if delta > 0 { 0x40 } else { 0x80 };
                        send = true;
                    }
                    _ => {}
                }
                if send {
                    BUTTONS.store(mask & 0x07, Ordering::Relaxed);
                    emit(Event::ScreenPointer(x, y, mask));
                }
            }
        }
        unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
    }

    struct HookGuard(HHOOK);
    impl Drop for HookGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    UnhookWindowsHookEx(self.0);
                }
            }
        }
    }

    struct SenderGuard;
    impl Drop for SenderGuard {
        fn drop(&mut self) {
            *SENDER
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        }
    }

    fn stop_worker(thread_id: u32, worker: JoinHandle<()>) {
        for _ in 0..50 {
            if worker.is_finished() {
                break;
            }
            if unsafe { PostThreadMessageW(thread_id, WM_QUIT, 0, 0) } != 0 {
                break;
            }
            thread::sleep(std::time::Duration::from_millis(1));
        }
        let _ = worker.join();
    }

    pub struct Recorder {
        thread_id: u32,
        worker: Option<JoinHandle<()>>,
        events: Receiver<Event>,
        _sender_guard: SenderGuard,
    }

    impl Recorder {
        pub fn start(desktop: bool) -> Result<Self> {
            Self::start_with(desktop, false)
        }

        

        fn start_with(desktop: bool, include_injected: bool) -> Result<Self> {
            let (sender, events) = mpsc::sync_channel(4096);
            {
                let mut guard = SENDER
                    .lock()
                    .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.c7c0240d68ec7ca0")))?;
                if guard.is_some() {
                    bail!(crate::i18n::text("msg.acafcdacd4cbec16"));
                }
                DESKTOP.store(desktop, Ordering::Relaxed);
                INCLUDE_INJECTED.store(include_injected, Ordering::Relaxed);
                OWNER.store(std::process::id(), Ordering::Relaxed);
                BUTTONS.store(0, Ordering::Relaxed);
                *LAST_MOVE
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
                OVERFLOW.store(false, Ordering::Relaxed);
                *guard = Some(sender);
            }
            let sender_guard = SenderGuard;
            let (ready_sender, ready) = mpsc::channel();
            let worker = thread::Builder::new()
                .name("codebase-input-hooks".into())
                .spawn(move || unsafe {
                    // Force creation of the Win32 thread message queue before
                    // signaling readiness so PostThreadMessageW(WM_QUIT) cannot
                    // race ahead of GetMessageW and fail with ERROR_INVALID_THREAD_ID.
                    let mut message: MSG = std::mem::zeroed();
                    PeekMessageW(&mut message, std::ptr::null_mut(), WM_USER, WM_USER, PM_NOREMOVE);
                    let module = GetModuleHandleW(std::ptr::null());
                    let keyboard = HookGuard(SetWindowsHookExW(
                        WH_KEYBOARD_LL,
                        Some(keyboard_hook),
                        module,
                        0,
                    ));
                    let mouse = HookGuard(SetWindowsHookExW(
                        WH_MOUSE_LL,
                        Some(mouse_hook),
                        module,
                        0,
                    ));
                    let thread_id = GetCurrentThreadId();
                    let ok = !keyboard.0.is_null() && !mouse.0.is_null();
                    let _ = ready_sender.send((!keyboard.0.is_null(), !mouse.0.is_null(), thread_id));
                    if ok {
                        while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
                            TranslateMessage(&message);
                            DispatchMessageW(&message);
                        }
                    }
                })
                .context(crate::i18n::text("msg.c388d229972a5dc8"))?;
            let (keyboard_ok, mouse_ok, thread_id) = ready
                .recv()
                .context(crate::i18n::text("msg.8e9300ac45155685"))?;
            if !keyboard_ok || !mouse_ok {
                stop_worker(thread_id, worker);
                bail!(crate::i18n::text("msg.cd038d2a0b975cd4"));
            }
            Ok(Self {
                thread_id,
                worker: Some(worker),
                events,
                _sender_guard: sender_guard,
            })
        }

        pub fn drain(&self) -> Vec<Event> {
            if OVERFLOW.swap(false, Ordering::Relaxed) {
                let _ = self.events.try_iter().count();
                return vec![Event::Overflow];
            }
            self.events.try_iter().collect()
        }
    }

    impl Drop for Recorder {
        fn drop(&mut self) {
            if let Some(worker) = self.worker.take() {
                stop_worker(self.thread_id, worker);
            }
        }
    }
    
}

#[allow(dead_code)]
fn x11_keysym_to_vk(sym: u64) -> Option<u16> {
    match sym {
        0xff08 => Some(0x08), // BackSpace
        0xff09 => Some(0x09), // Tab
        0xff0d => Some(0x0D), // Return
        0xffe1 => Some(0xA0), // Shift_L
        0xffe2 => Some(0xA1), // Shift_R
        0xffe3 => Some(0xA2), // Control_L
        0xffe4 => Some(0xA3), // Control_R
        0xffe9 => Some(0xA4), // Alt_L
        0xffea => Some(0xA5), // Alt_R
        0xff13 => Some(0x13), // Pause
        0xffe5 => Some(0x14), // Caps_Lock
        0xff1b => Some(0x1B), // Escape
        0x0020 => Some(0x20), // space
        0xff55 => Some(0x21), // Page_Up
        0xff56 => Some(0x22), // Page_Down
        0xff57 => Some(0x23), // End
        0xff50 => Some(0x24), // Home
        0xff51 => Some(0x25), // Left
        0xff52 => Some(0x26), // Up
        0xff53 => Some(0x27), // Right
        0xff54 => Some(0x28), // Down
        0xff61 => Some(0x2C), // Print
        0xff63 => Some(0x2D), // Insert
        0xffff => Some(0x2E), // Delete
        0x0030..=0x0039 => Some(sym as u16),
        0x0061..=0x007a => Some((sym - 32) as u16),
        0x0041..=0x005a => Some(sym as u16),
        0xffeb => Some(0x5B), // Super_L
        0xffec => Some(0x5C), // Super_R
        0xff67 => Some(0x5D), // Menu
        0xffb0..=0xffb9 => Some(0x60 + (sym - 0xffb0) as u16),
        0xffaa => Some(0x6A),
        0xffab => Some(0x6B),
        0xffad => Some(0x6D),
        0xffae => Some(0x6E),
        0xffaf => Some(0x6F),
        0xffbe..=0xffd5 => Some(0x70 + (sym - 0xffbe) as u16),
        0xff7f => Some(0x90),
        0xff14 => Some(0x91),
        0x003b => Some(0xBA),
        0x003d => Some(0xBB),
        0x002c => Some(0xBC),
        0x002d => Some(0xBD),
        0x002e => Some(0xBE),
        0x002f => Some(0xBF),
        0x0060 => Some(0xC0),
        0x005b => Some(0xDB),
        0x005c => Some(0xDC),
        0x005d => Some(0xDD),
        0x0027 => Some(0xDE),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::{x11_keysym_to_vk, Event};
    use anyhow::{bail, Result};
    use std::ffi::{c_char, c_int, c_uint, c_ulong, c_void};
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
        Arc,
    };
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};

    type Display = c_void;
    type Window = c_ulong;
    type XOpenDisplay = unsafe extern "C" fn(*const c_char) -> *mut Display;
    type XCloseDisplay = unsafe extern "C" fn(*mut Display) -> c_int;
    type XDefaultRootWindow = unsafe extern "C" fn(*mut Display) -> Window;
    type XQueryKeymap = unsafe extern "C" fn(*mut Display, *mut u8) -> c_int;
    type XKeycodeToKeysym = unsafe extern "C" fn(*mut Display, u8, c_int) -> c_ulong;
    type XQueryPointer = unsafe extern "C" fn(
        *mut Display,
        Window,
        *mut Window,
        *mut Window,
        *mut c_int,
        *mut c_int,
        *mut c_int,
        *mut c_int,
        *mut c_uint,
    ) -> c_int;

    pub struct Recorder {
        stop: Arc<AtomicBool>,
        rx: Receiver<Event>,
        handle: Option<JoinHandle<()>>,
    }

    impl Recorder {
        pub fn start(desktop: bool) -> Result<Self> {
            let x11 = unsafe { libc::dlopen(b"libX11.so.6\0".as_ptr().cast(), libc::RTLD_LAZY) };
            if x11.is_null() {
                bail!(crate::i18n::text("msg.cd038d2a0b975cd4"));
            }
            let open_display: XOpenDisplay =
                unsafe { std::mem::transmute(libc::dlsym(x11, b"XOpenDisplay\0".as_ptr().cast())) };
            let close_display: XCloseDisplay = unsafe {
                std::mem::transmute(libc::dlsym(x11, b"XCloseDisplay\0".as_ptr().cast()))
            };
            let default_root: XDefaultRootWindow = unsafe {
                std::mem::transmute(libc::dlsym(x11, b"XDefaultRootWindow\0".as_ptr().cast()))
            };
            let query_keymap: XQueryKeymap =
                unsafe { std::mem::transmute(libc::dlsym(x11, b"XQueryKeymap\0".as_ptr().cast())) };
            let keycode_to_keysym: XKeycodeToKeysym = unsafe {
                std::mem::transmute(libc::dlsym(x11, b"XKeycodeToKeysym\0".as_ptr().cast()))
            };
            let query_pointer: XQueryPointer = unsafe {
                std::mem::transmute(libc::dlsym(x11, b"XQueryPointer\0".as_ptr().cast()))
            };

            let display = unsafe { open_display(std::ptr::null()) };
            if display.is_null() {
                bail!(crate::i18n::text("msg.cd038d2a0b975cd4"));
            }
            let display_addr = display as usize;
            let stop = Arc::new(AtomicBool::new(false));
            let stop_flag = stop.clone();
            let (tx, rx) = mpsc::sync_channel::<Event>(4096);

            let handle = thread::Builder::new()
                .name("quasar-linux-input-record".into())
                .spawn(move || {
                    let display = display_addr as *mut Display;
                    let root = unsafe { default_root(display) };
                    let mut prev_keys = [0u8; 32];
                    unsafe {
                        query_keymap(display, prev_keys.as_mut_ptr());
                    }
                    let mut prev_x = 0i32;
                    let mut prev_y = 0i32;
                    let mut prev_buttons = 0u8;
                    let mut last_move = Instant::now();
                    let mut first_pointer = true;

                    while !stop_flag.load(Ordering::Relaxed) {
                        let mut keys = [0u8; 32];
                        unsafe {
                            query_keymap(display, keys.as_mut_ptr());
                        }
                        for byte_idx in 0..32 {
                            let diff = keys[byte_idx] ^ prev_keys[byte_idx];
                            if diff == 0 {
                                continue;
                            }
                            for bit in 0..8 {
                                if (diff & (1 << bit)) != 0 {
                                    let keycode = (byte_idx * 8 + bit) as u8;
                                    let pressed = (keys[byte_idx] & (1 << bit)) != 0;
                                    let sym =
                                        unsafe { keycode_to_keysym(display, keycode, 0) } as u64;
                                    if let Some(vk) = x11_keysym_to_vk(sym) {
                                        if tx.try_send(Event::Key(vk, pressed)).is_err() {
                                            let _ = tx.try_send(Event::Overflow);
                                        }
                                    }
                                }
                            }
                        }
                        prev_keys = keys;

                        let mut r_ret: Window = 0;
                        let mut c_ret: Window = 0;
                        let mut root_x: c_int = 0;
                        let mut root_y: c_int = 0;
                        let mut win_x: c_int = 0;
                        let mut win_y: c_int = 0;
                        let mut mask: c_uint = 0;
                        let ok = unsafe {
                            query_pointer(
                                display,
                                root,
                                &mut r_ret,
                                &mut c_ret,
                                &mut root_x,
                                &mut root_y,
                                &mut win_x,
                                &mut win_y,
                                &mut mask,
                            )
                        };
                        if ok != 0 {
                            let mut buttons = 0u8;
                            if (mask & (1 << 8)) != 0 {
                                buttons |= 1; // Button1Mask
                            }
                            if (mask & (1 << 9)) != 0 {
                                buttons |= 2; // Button2Mask
                            }
                            if (mask & (1 << 10)) != 0 {
                                buttons |= 4; // Button3Mask
                            }
                            let moved = !first_pointer && (root_x != prev_x || root_y != prev_y);
                            let btn_changed = !first_pointer && buttons != prev_buttons;
                            if btn_changed
                                || (moved && last_move.elapsed() >= Duration::from_millis(20))
                            {
                                let ev = if desktop {
                                    Event::ScreenPointer(root_x, root_y, buttons)
                                } else {
                                    Event::Pointer(
                                        root_x.clamp(0, u16::MAX as i32) as u16,
                                        root_y.clamp(0, u16::MAX as i32) as u16,
                                        buttons,
                                    )
                                };
                                let _ = tx.try_send(ev);
                                last_move = Instant::now();
                            }
                            prev_x = root_x;
                            prev_y = root_y;
                            prev_buttons = buttons;
                            first_pointer = false;
                        }
                        thread::sleep(Duration::from_millis(16));
                    }
                    unsafe {
                        close_display(display);
                    }
                })?;

            Ok(Self {
                stop,
                rx,
                handle: Some(handle),
            })
        }

        pub fn drain(&self) -> Vec<Event> {
            let mut out = Vec::new();
            while let Ok(ev) = self.rx.try_recv() {
                out.push(ev);
            }
            out
        }
    }

    impl Drop for Recorder {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod imp {
    use super::Event;
    use anyhow::{bail, Result};

    pub struct Recorder;

    impl Recorder {
        pub fn start(_: bool) -> Result<Self> {
            bail!(crate::i18n::text("msg.cd038d2a0b975cd4"));
        }
        pub fn drain(&self) -> Vec<Event> {
            Vec::new()
        }
    }
}

pub const SUPPORTED: bool = cfg!(any(windows, target_os = "linux"));

pub use imp::Recorder;

pub fn start(desktop: bool) -> Result<Recorder> {
    Recorder::start(desktop)
}






