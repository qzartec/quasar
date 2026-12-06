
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

#[cfg(not(windows))]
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

fn normalize_coordinate(value: i32, origin: i32, size: i32) -> i32 {
    ((i64::from(value) - i64::from(origin)) * 65535 / i64::from((size - 1).max(1))).clamp(0, 65535)
        as i32
}


