
#[cfg(windows)]
mod imp {
    use std::collections::BTreeSet;
    use std::sync::atomic::{AtomicU8, Ordering};
    use std::sync::Mutex;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        MapVirtualKeyW, SendInput, INPUT, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
        KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC,
        MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN,
        MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
        MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEINPUT,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
    };

    static KEYS: Mutex<BTreeSet<u16>> = Mutex::new(BTreeSet::new());
    static UNICODE: Mutex<BTreeSet<u16>> = Mutex::new(BTreeSet::new());
    static BUTTONS: AtomicU8 = AtomicU8::new(0);

    
    

    fn send(input: INPUT) -> bool {
        
        // SAFETY: INPUT is fully initialized by the caller and the size is
        unsafe { SendInput(1, &input, std::mem::size_of::<INPUT>() as i32) == 1 }
    }

    fn keyboard(vk: u16, scan: u16, flags: u32) -> bool {
        let mut input: INPUT = unsafe { std::mem::zeroed() };
        input.r#type = INPUT_KEYBOARD;
        input.Anonymous.ki = KEYBDINPUT {
            wVk: vk,
            wScan: scan,
            dwFlags: flags,
            time: 0,
            dwExtraInfo: 0,
        };
        send(input)
    }

    fn mouse(flags: u32, dx: i32, dy: i32, data: u32) -> bool {
        let mut input: INPUT = unsafe { std::mem::zeroed() };
        input.r#type = INPUT_MOUSE;
        input.Anonymous.mi = MOUSEINPUT {
            dx,
            dy,
            mouseData: data,
            dwFlags: flags,
            time: 0,
            dwExtraInfo: 0,
        };
        send(input)
    }

    fn is_extended_vk(vk: u16) -> bool {
        matches!(
            vk,
            0x21..=0x28
                | 0x2C..=0x2E
                | 0x5B..=0x5D
                | 0x5F
                | 0x6F
                | 0x90
                | 0xA3
                | 0xA5
                | 0xA6..=0xB7
        )
    }

    fn scan_code(vk: u16) -> u16 {
        (unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC) } & 0xFFFF) as u16
    }

    pub fn key(vk: u16, down: bool) -> bool {
        if !(1..=0xFE).contains(&vk) {
            return false;
        }
        let mut keys = KEYS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !down && !keys.contains(&vk) {
            return true;
        }
        
        #[cfg(not(test))]
        let spying = false;
        if !spying
            && down
            && !keys.contains(&vk)
            && unsafe {
                windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(vk as i32)
            } < 0
        {
            return false;
        }
        let mut flags = if down { 0 } else { KEYEVENTF_KEYUP };
        if is_extended_vk(vk) {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        let scan = scan_code(vk);
        if !keyboard(vk, scan, flags) {
            return false;
        }
        if down {
            keys.insert(vk);
        } else {
            keys.remove(&vk);
        }
        true
    }

    pub fn text(text: &str) -> bool {
        for unit in text.encode_utf16() {
            let mut held = UNICODE
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !keyboard(0, unit, KEYEVENTF_UNICODE) {
                return false;
            }
            held.insert(unit);
            if !keyboard(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP) {
                return false;
            }
            held.remove(&unit);
        }
        true
    }

    pub fn pointer(x: u16, y: u16, buttons: u8) -> bool {
        screen_pointer(i32::from(x), i32::from(y), buttons)
    }

    pub fn screen_pointer(x: i32, y: i32, buttons: u8) -> bool {
        let origin_x = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        let origin_y = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
        let width = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) }.max(1);
        let height = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) }.max(1);
        let dx = super::normalize_coordinate(x, origin_x, width);
        let dy = super::normalize_coordinate(y, origin_y, height);
        if !mouse(
            MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
            dx,
            dy,
            0,
        ) {
            return false;
        }
        if buttons & 0x40 != 0 {
            if !mouse(MOUSEEVENTF_WHEEL, 0, 0, 120) {
                return false;
            }
        }
        if buttons & 0x80 != 0 {
            if !mouse(MOUSEEVENTF_WHEEL, 0, 0, u32::MAX - 119) {
                return false;
            }
        }
        let clean = buttons & 0x07;
        let previous = BUTTONS.load(Ordering::Relaxed);
        for (bit, down, up) in [
            (1u8, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
            (2, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
            (4, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
        ] {
            if clean & bit != 0 && previous & bit == 0 {
                if !mouse(down, 0, 0, 0) {
                    return false;
                }
                BUTTONS.fetch_or(bit, Ordering::Relaxed);
            }
            if clean & bit == 0 && previous & bit != 0 {
                if !mouse(up, 0, 0, 0) {
                    return false;
                }
                BUTTONS.fetch_and(!bit, Ordering::Relaxed);
            }
        }

        true
    }

    pub fn release_all() {
        let mut unicode = UNICODE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        unicode.retain(|unit| !keyboard(0, *unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
        drop(unicode);
        let held: Vec<_> = KEYS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .copied()
            .collect();
        for vk in held {
            let _ = key(vk, false);
        }
        let previous = BUTTONS.load(Ordering::Relaxed);
        for (bit, up) in [
            (1u8, MOUSEEVENTF_LEFTUP),
            (2, MOUSEEVENTF_RIGHTUP),
            (4, MOUSEEVENTF_MIDDLEUP),
        ] {
            if previous & bit != 0 {
                if mouse(up, 0, 0, 0) {
                    BUTTONS.fetch_and(!bit, Ordering::Relaxed);
                }
            }
        }
    }
    

    
}

#[allow(dead_code)]
fn vk_to_x11_keysym(vk: u16) -> Option<u64> {
    match vk {
        0x08 => Some(0xff08), // BackSpace
        0x09 => Some(0xff09), // Tab
        0x0D => Some(0xff0d), // Return
        0x10 | 0xA0 => Some(0xffe1), // Shift_L
        0xA1 => Some(0xffe2), // Shift_R
        0x11 | 0xA2 => Some(0xffe3), // Control_L
        0xA3 => Some(0xffe4), // Control_R
        0x12 | 0xA4 => Some(0xffe9), // Alt_L
        0xA5 => Some(0xffea), // Alt_R
        0x13 => Some(0xff13), // Pause
        0x14 => Some(0xffe5), // Caps_Lock
        0x1B => Some(0xff1b), // Escape
        0x20 => Some(0x0020), // space
        0x21 => Some(0xff55), // Page_Up
        0x22 => Some(0xff56), // Page_Down
        0x23 => Some(0xff57), // End
        0x24 => Some(0xff50), // Home
        0x25 => Some(0xff51), // Left
        0x26 => Some(0xff52), // Up
        0x27 => Some(0xff53), // Right
        0x28 => Some(0xff54), // Down
        0x2C => Some(0xff61), // Print
        0x2D => Some(0xff63), // Insert
        0x2E => Some(0xffff), // Delete
        0x30..=0x39 => Some(vk as u64), // '0'..'9'
        0x41..=0x5A => Some((vk as u64) + 32), // 'a'..'z'
        0x5B => Some(0xffeb), // Super_L
        0x5C => Some(0xffec), // Super_R
        0x5D => Some(0xff67), // Menu
        0x60..=0x69 => Some(0xffb0 + (vk - 0x60) as u64), // KP_0..KP_9
        0x6A => Some(0xffaa), // KP_Multiply
        0x6B => Some(0xffab), // KP_Add
        0x6D => Some(0xffad), // KP_Subtract
        0x6E => Some(0xffae), // KP_Decimal
        0x6F => Some(0xffaf), // KP_Divide
        0x70..=0x87 => Some(0xffbe + (vk - 0x70) as u64), // F1..F24
        0x90 => Some(0xff7f), // Num_Lock
        0x91 => Some(0xff14), // Scroll_Lock
        0xBA => Some(0x003b), // semicolon
        0xBB => Some(0x003d), // equal
        0xBC => Some(0x002c), // comma
        0xBD => Some(0x002d), // minus
        0xBE => Some(0x002e), // period
        0xBF => Some(0x002f), // slash
        0xC0 => Some(0x0060), // grave
        0xDB => Some(0x005b), // bracketleft
        0xDC => Some(0x005c), // backslash
        0xDD => Some(0x005d), // bracketright
        0xDE => Some(0x0027), // apostrophe
        _ => None,
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::vk_to_x11_keysym;
    use std::collections::HashSet;
    use std::ffi::{c_char, c_int, c_uint, c_ulong, c_void};
    use std::sync::{Mutex, OnceLock};

    type Display = c_void;
    type XOpenDisplay = unsafe extern "C" fn(*const c_char) -> *mut Display;
    type XCloseDisplay = unsafe extern "C" fn(*mut Display) -> c_int;
    type XFlush = unsafe extern "C" fn(*mut Display) -> c_int;
    type XKeysymToKeycode = unsafe extern "C" fn(*mut Display, c_ulong) -> u8;
    type XTestFakeKeyEvent = unsafe extern "C" fn(*mut Display, c_uint, c_int, c_ulong) -> c_int;
    type XTestFakeButtonEvent =
        unsafe extern "C" fn(*mut Display, c_uint, c_int, c_ulong) -> c_int;
    type XTestFakeMotionEvent =
        unsafe extern "C" fn(*mut Display, c_int, c_int, c_int, c_ulong) -> c_int;

    struct DlHandle(*mut c_void);
    unsafe impl Send for DlHandle {}
    impl Drop for DlHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    libc::dlclose(self.0);
                }
            }
        }
    }

    unsafe fn load_sym<T: Copy>(handle: *mut c_void, name: &[u8]) -> Option<T> {
        debug_assert_eq!(std::mem::size_of::<T>(), std::mem::size_of::<*mut c_void>());
        let ptr = libc::dlsym(handle, name.as_ptr().cast());
        if ptr.is_null() {
            return None;
        }
        Some(std::mem::transmute_copy(&ptr))
    }

    struct X11Inject {
        display: *mut Display,
        close_display: XCloseDisplay,
        flush: XFlush,
        keysym_to_keycode: XKeysymToKeycode,
        fake_key: XTestFakeKeyEvent,
        fake_button: XTestFakeButtonEvent,
        fake_motion: XTestFakeMotionEvent,
        held_keys: HashSet<c_uint>,
        buttons: u8,
        _xtst: DlHandle,
        _x11: DlHandle,
    }

    unsafe impl Send for X11Inject {}

    impl Drop for X11Inject {
        fn drop(&mut self) {
            if !self.display.is_null() {
                unsafe {
                    (self.close_display)(self.display);
                }
                self.display = std::ptr::null_mut();
            }
        }
    }

    impl X11Inject {
        fn open() -> Option<Self> {
            unsafe {
                let x11_raw = libc::dlopen(b"libX11.so.6\0".as_ptr().cast(), libc::RTLD_LAZY);
                if x11_raw.is_null() {
                    return None;
                }
                let x11 = DlHandle(x11_raw);
                let xtst_raw = libc::dlopen(b"libXtst.so.6\0".as_ptr().cast(), libc::RTLD_LAZY);
                if xtst_raw.is_null() {
                    return None;
                }
                let xtst = DlHandle(xtst_raw);
                let open_display: XOpenDisplay = load_sym(x11.0, b"XOpenDisplay\0")?;
                let close_display: XCloseDisplay = load_sym(x11.0, b"XCloseDisplay\0")?;
                let flush: XFlush = load_sym(x11.0, b"XFlush\0")?;
                let keysym_to_keycode: XKeysymToKeycode =
                    load_sym(x11.0, b"XKeysymToKeycode\0")?;
                let fake_key: XTestFakeKeyEvent = load_sym(xtst.0, b"XTestFakeKeyEvent\0")?;
                let fake_button: XTestFakeButtonEvent =
                    load_sym(xtst.0, b"XTestFakeButtonEvent\0")?;
                let fake_motion: XTestFakeMotionEvent =
                    load_sym(xtst.0, b"XTestFakeMotionEvent\0")?;
                let display = open_display(std::ptr::null());
                if display.is_null() {
                    return None;
                }
                Some(Self {
                    display,
                    close_display,
                    flush,
                    keysym_to_keycode,
                    fake_key,
                    fake_button,
                    fake_motion,
                    held_keys: HashSet::new(),
                    buttons: 0,
                    _xtst: xtst,
                    _x11: x11,
                })
            }
        }
    }

    fn state() -> Option<&'static Mutex<X11Inject>> {
        static STATE: OnceLock<Option<Mutex<X11Inject>>> = OnceLock::new();
        STATE.get_or_init(|| X11Inject::open().map(Mutex::new)).as_ref()
    }

    pub fn key(vk: u16, pressed: bool) -> bool {
        let Some(sym) = vk_to_x11_keysym(vk) else {
            return false;
        };
        let Some(mutex) = state() else {
            return false;
        };
        let mut guard = mutex.lock().unwrap_or_else(|e| e.into_inner());
        let code = unsafe { (guard.keysym_to_keycode)(guard.display, sym as c_ulong) } as c_uint;
        if code == 0 {
            return false;
        }
        unsafe {
            (guard.fake_key)(guard.display, code, if pressed { 1 } else { 0 }, 0);
            (guard.flush)(guard.display);
        }
        if pressed {
            guard.held_keys.insert(code);
        } else {
            guard.held_keys.remove(&code);
        }
        true
    }

    pub fn text(value: &str) -> bool {
        if value.is_empty() {
            return true;
        }
        if let Some(mutex) = state() {
            let guard = mutex.lock().unwrap_or_else(|e| e.into_inner());
            let shift_code =
                unsafe { (guard.keysym_to_keycode)(guard.display, 0xffe1 as c_ulong) } as c_uint;
            for (sym, need_shift) in super::x11_text_keysyms(value) {
                let code =
                    unsafe { (guard.keysym_to_keycode)(guard.display, sym as c_ulong) } as c_uint;
                if code == 0 {
                    unsafe {
                        (guard.flush)(guard.display);
                    }
                    return false;
                }
                unsafe {
                    if need_shift && shift_code != 0 {
                        (guard.fake_key)(guard.display, shift_code, 1, 0);
                    }
                    (guard.fake_key)(guard.display, code, 1, 0);
                    (guard.fake_key)(guard.display, code, 0, 0);
                    if need_shift && shift_code != 0 {
                        (guard.fake_key)(guard.display, shift_code, 0, 0);
                    }
                }
            }
            unsafe {
                (guard.flush)(guard.display);
            }
            return true;
        }
        // Wayland fallback via wtype if installed.
        std::process::Command::new("wtype")
            .arg("--")
            .arg(value)
            .status()
            .is_ok_and(|s| s.success())
    }

    pub fn pointer(x: u16, y: u16, buttons: u8) -> bool {
        screen_pointer(x as i32, y as i32, buttons)
    }

    pub fn screen_pointer(x: i32, y: i32, buttons: u8) -> bool {
        let Some(mutex) = state() else {
            return false;
        };
        let mut guard = mutex.lock().unwrap_or_else(|e| e.into_inner());
        let prev = guard.buttons;
        unsafe {
            (guard.fake_motion)(guard.display, -1, x, y, 0);
            for (bit, btn) in super::X11_BUTTON_MAP {
                let was = (prev & bit) != 0;
                let now = (buttons & bit) != 0;
                if was != now {
                    (guard.fake_button)(guard.display, btn, if now { 1 } else { 0 }, 0);
                }
            }
            if (buttons & 0x40) != 0 {
                (guard.fake_button)(guard.display, 4, 1, 0);
                (guard.fake_button)(guard.display, 4, 0, 0);
            }
            if (buttons & 0x80) != 0 {
                (guard.fake_button)(guard.display, 5, 1, 0);
                (guard.fake_button)(guard.display, 5, 0, 0);
            }
            (guard.flush)(guard.display);
        }
        guard.buttons = buttons & 0x07;
        true
    }

    pub fn release_all() {
        let Some(mutex) = state() else {
            return;
        };
        let mut guard = mutex.lock().unwrap_or_else(|e| e.into_inner());
        let keys: Vec<c_uint> = guard.held_keys.drain().collect();
        let prev = guard.buttons;
        guard.buttons = 0;
        unsafe {
            for code in keys {
                (guard.fake_key)(guard.display, code, 0, 0);
            }
            for (bit, btn) in super::X11_BUTTON_MAP {
                if (prev & bit) != 0 {
                    (guard.fake_button)(guard.display, btn, 0, 0);
                }
            }
            (guard.flush)(guard.display);
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod imp {
    pub fn key(_: u16, _: bool) -> bool {
        false
    }
    pub fn text(_: &str) -> bool {
        false
    }
    pub fn pointer(_: u16, _: u16, _: u8) -> bool {
        false
    }
    pub fn screen_pointer(_: i32, _: i32, _: u8) -> bool {
        false
    }
    pub fn release_all() {}
}


pub use imp::{key, pointer, release_all, screen_pointer, text};

#[allow(dead_code)]
const X11_BUTTON_MAP: [(u8, u32); 3] = [(1, 1), (2, 3), (4, 2)];

#[allow(dead_code)]
fn x11_text_keysyms(value: &str) -> Vec<(u64, bool)> {
    let mut out = Vec::new();
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' && chars.peek() == Some(&'\n') {
            chars.next();
            out.push((0xff0du64, false));
            continue;
        }
        let pair = match ch {
            '\n' | '\r' => (0xff0du64, false),
            '\t' => (0xff09u64, false),
            'A'..='Z' => (ch as u64, true),
            ' '..='~' => {
                let shifted = "~!@#$%^&*()_+{}|:\"<>?".contains(ch);
                (ch as u64, shifted)
            }
            c => (0x0100_0000u64 | (c as u64), false),
        };
        out.push(pair);
    }
    out
}





pub fn any_modifier_physically_held() -> bool {
    
    #[cfg(windows)]
    {
        const VKS: &[i32] = &[
            0x10, 0x11, 0x12, // Shift, Ctrl, Alt
            0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5, // L/R Shift, Ctrl, Alt
            0x70, 0x71, 0x72, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A, 0x7B, // F1..F12
        ];
        VKS.iter().any(|&vk| unsafe {
            windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(vk) < 0
        })
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn normalize_coordinate(value: i32, origin: i32, size: i32) -> i32 {
    ((i64::from(value) - i64::from(origin)) * 65535 / i64::from((size - 1).max(1))).clamp(0, 65535)
        as i32
}


