use std::{
    cell::RefCell,
    collections::VecDeque,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_TAB,
        },
        WindowsAndMessaging::{
            CallNextHookEx, GetForegroundWindow, SetWindowsHookExW, UnhookWindowsHookEx, HC_ACTION,
            HHOOK, KBDLLHOOKSTRUCT, LLKHF_ALTDOWN, LLKHF_EXTENDED, LLKHF_INJECTED, LLKHF_UP,
            WH_KEYBOARD_LL,
        },
    },
};

const MAX_EVENTS: usize = 48;
const LEFT_WIN: u16 = 0x15b;
const RIGHT_WIN: u16 = 0x15c;
const TAB: u16 = 0x0f;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShellKey {
    Scan { code: u16, pressed: bool },
    AltTab { shift: Option<u16> },
}

struct Input {
    owned: [u32; 16],
    alt_tab_owned: bool,
    events: VecDeque<ShellKey>,
    interrupted: bool,
}

impl Default for Input {
    fn default() -> Self {
        Self {
            owned: [0; 16],
            alt_tab_owned: false,
            events: VecDeque::with_capacity(MAX_EVENTS),
            interrupted: false,
        }
    }
}

impl Input {
    fn owns(&self, code: u16) -> bool {
        self.owned[usize::from(code / 32)] & (1 << (code % 32)) != 0
    }

    fn interrupt(&mut self) {
        self.owned.fill(0);
        self.alt_tab_owned = false;
        self.events.clear();
        self.interrupted = true;
    }

    fn push(
        &mut self,
        code: u16,
        virtual_key: u32,
        pressed: bool,
        alt_tab: bool,
        shift: Option<u16>,
    ) -> bool {
        let owned = self.owns(code);
        let win_key =
            matches!(virtual_key, vk if vk == u32::from(VK_LWIN) || vk == u32::from(VK_RWIN));
        let win_down = self.owns(LEFT_WIN) || self.owns(RIGHT_WIN);
        let is_alt_tab = code == TAB && alt_tab && !win_down;
        if !owned && !(pressed && (win_key || win_down || is_alt_tab)) {
            return false;
        }
        let slot = &mut self.owned[usize::from(code / 32)];
        let bit = 1 << (code % 32);
        if pressed {
            *slot |= bit;
        } else {
            *slot &= !bit;
        }
        let event = if code == TAB && (self.alt_tab_owned || (!owned && is_alt_tab)) {
            self.alt_tab_owned = pressed;
            if !pressed || !is_alt_tab {
                return true;
            }
            ShellKey::AltTab { shift }
        } else {
            ShellKey::Scan { code, pressed }
        };
        if self.events.len() == MAX_EVENTS {
            self.interrupt();
            return owned;
        }
        self.events.push_back(event);
        true
    }
}

struct Capture {
    hook: HHOOK,
    hwnd: HWND,
    session: u64,
    deadline: Instant,
    input: Input,
}

impl Drop for Capture {
    fn drop(&mut self) {
        unsafe { UnhookWindowsHookEx(self.hook) };
    }
}

thread_local! {
    static ACTIVE: RefCell<Option<Capture>> = const { RefCell::new(None) };
}

pub(crate) fn poll(hwnd: isize, session: u64) -> Option<(VecDeque<ShellKey>, bool)> {
    let hwnd = hwnd as HWND;
    ACTIVE.with(|active| {
        let mut active = active.borrow_mut();
        let now = Instant::now();
        if hwnd.is_null() || unsafe { GetForegroundWindow() } != hwnd {
            if active
                .as_ref()
                .is_some_and(|entry| entry.session == session)
            {
                *active = None;
            }
            return None;
        }
        let deadline = now + Duration::from_millis(250);
        if let Some(entry) = active
            .as_mut()
            .filter(|entry| entry.hwnd == hwnd && entry.session == session)
        {
            let interrupted = now >= entry.deadline || std::mem::take(&mut entry.input.interrupted);
            if interrupted {
                entry.input.interrupt();
                entry.input.interrupted = false;
            }
            entry.deadline = deadline;
            return Some((entry.input.events.drain(..).collect(), interrupted));
        }
        *active = None;
        let hook = unsafe {
            SetWindowsHookExW(
                WH_KEYBOARD_LL,
                Some(keyboard_callback),
                GetModuleHandleW(std::ptr::null()),
                0,
            )
        };
        if hook.is_null() {
            return None;
        }
        *active = Some(Capture {
            hook,
            hwnd,
            session,
            deadline,
            input: Input::default(),
        });
        Some((VecDeque::new(), false))
    })
}

pub(crate) fn disarm(session: u64) {
    ACTIVE.with(|active| {
        let mut entry = active.borrow_mut();
        if entry.as_ref().is_some_and(|entry| entry.session == session) {
            *entry = None;
        }
    });
}

pub(crate) fn disarm_window(hwnd: isize) {
    ACTIVE.with(|active| {
        let mut entry = active.borrow_mut();
        if entry
            .as_ref()
            .is_some_and(|entry| entry.hwnd as isize == hwnd)
        {
            *entry = None;
        }
    });
}



fn down(virtual_key: u16) -> bool {
    unsafe { GetAsyncKeyState(i32::from(virtual_key)) < 0 }
}

unsafe extern "system" fn keyboard_callback(action: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    let consumed = action == HC_ACTION as i32
        && data != 0
        && ACTIVE
            .try_with(|active| {
                let Ok(mut active) = active.try_borrow_mut() else {
                    return false;
                };
                let Some(entry) = active.as_mut() else {
                    return false;
                };
                if entry.input.interrupted
                    || Instant::now() >= entry.deadline
                    || unsafe { GetForegroundWindow() } != entry.hwnd
                {
                    entry.input.interrupt();
                    return false;
                }
                let key = unsafe { &*(data as *const KBDLLHOOKSTRUCT) };
                if key.flags & LLKHF_INJECTED != 0 || !(1..=0xff).contains(&key.scanCode) {
                    return false;
                }
                let code = match u16::try_from(key.vkCode).ok() {
                    Some(VK_LWIN) => LEFT_WIN,
                    Some(VK_RWIN) => RIGHT_WIN,
                    _ => {
                        key.scanCode as u16
                            | if key.flags & LLKHF_EXTENDED != 0 {
                                0x100
                            } else {
                                0
                            }
                    }
                };
                let alt_tab = key.vkCode == u32::from(VK_TAB)
                    && key.flags & LLKHF_ALTDOWN != 0
                    && down(VK_LMENU)
                    && !down(VK_RMENU);
                let shift = if alt_tab && down(VK_LSHIFT) {
                    Some(0x2a)
                } else if alt_tab && down(VK_RSHIFT) {
                    Some(0x36)
                } else {
                    None
                };
                entry
                    .input
                    .push(code, key.vkCode, key.flags & LLKHF_UP == 0, alt_tab, shift)
            })
            .unwrap_or(false);
    if consumed {
        1
    } else {
        unsafe { CallNextHookEx(std::ptr::null_mut(), action, message, data) }
    }
}


