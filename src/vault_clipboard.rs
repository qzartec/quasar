use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use egui_winit::clipboard::ClipboardOverlay;
use zeroize::Zeroizing;

const LIFETIME: Duration = Duration::from_secs(30);
const RETRY: Duration = Duration::from_millis(50);
const MAX_CLEAR_ATTEMPTS: u32 = 10;
const MAX_CLEAR_DURATION: Duration = Duration::from_secs(10);

#[cfg_attr(not(test), allow(dead_code))]
#[cfg(any(windows, test))]
fn still_ours(marked: bool, current: Option<&str>, expected: &str) -> bool {
    marked && current == Some(expected)
}

#[cfg(any(windows, test))]
fn still_ours_utf16(marked: bool, current: Option<&[u16]>, expected: &[u16]) -> bool {
    marked && current == Some(expected)
}

#[cfg(any(windows, test))]
const EXCLUSION_FORMATS: [&str; 3] = [
    "ExcludeClipboardContentFromMonitorProcessing",
    "CanIncludeInClipboardHistory",
    "CanUploadClipboardContent",
];

#[derive(Default)]
pub(super) struct Clipboard {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

struct State {
    item: Option<(Instant, Arc<platform::Item>)>,
    #[cfg(all(not(windows), not(test)))]
    pending_copy: Option<(Zeroizing<String>, Option<isize>, Duration)>,
    generation: u64,
    stopping: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            item: None,
            #[cfg(all(not(windows), not(test)))]
            pending_copy: None,
            generation: 0,
            stopping: false,
        }
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn wait(&self, state: MutexGuard<'_, State>, duration: Option<Duration>) {
        match duration {
            Some(duration) => drop(self.changed.wait_timeout(state, duration)),
            None => drop(self.changed.wait(state)),
        }
    }

    fn run(&self) {
        let mut last_item: Option<Arc<platform::Item>> = None;
        let mut clear_attempts: u32 = 0;
        let mut clear_started: Option<Instant> = None;
        loop {
            #[cfg(all(not(windows), not(test)))]
            let mut state = self.lock();
            #[cfg(not(all(not(windows), not(test))))]
            let state = self.lock();
            if state.stopping {
                return;
            }
            #[cfg(all(not(windows), not(test)))]
            if let Some((password, owner, lifetime)) = state.pending_copy.take() {
                let copy_gen = state.generation;
                drop(state);
                if let Ok(item) = platform::Item::copy(password, owner) {
                    let mut state = self.lock();
                    if !state.stopping && state.generation == copy_gen {
                        state.item = Some((Instant::now() + lifetime, Arc::new(item)));
                    } else {
                        drop(state);
                        item.force_zeroize();
                    }
                }
                continue;
            }
            let Some((deadline, item)) = &state.item else {
                last_item = None;
                clear_attempts = 0;
                clear_started = None;
                self.wait(state, None);
                continue;
            };
            let delay = deadline.saturating_duration_since(Instant::now());
            if !delay.is_zero() {
                self.wait(state, Some(delay));
                continue;
            }
            let item = item.clone();
            drop(state);
            if !last_item
                .as_ref()
                .is_some_and(|prev| Arc::ptr_eq(prev, &item))
            {
                last_item = Some(item.clone());
                clear_attempts = 0;
                clear_started = Some(Instant::now());
            }
            if self.clear(&item) {
                last_item = None;
                clear_attempts = 0;
                clear_started = None;
            } else {
                clear_attempts = clear_attempts.saturating_add(1);
                let timed_out = clear_started
                    .is_some_and(|started| started.elapsed() >= MAX_CLEAR_DURATION);
                if clear_attempts >= MAX_CLEAR_ATTEMPTS || timed_out {
                    item.force_zeroize();
                    let mut state = self.lock();
                    if state
                        .item
                        .as_ref()
                        .is_some_and(|(_, active)| Arc::ptr_eq(active, &item))
                    {
                        state.item = None;
                    }
                    last_item = None;
                    clear_attempts = 0;
                    clear_started = None;
                } else {
                    self.wait(self.lock(), Some(RETRY));
                }
            }
        }
    }

    fn clear(&self, item: &Arc<platform::Item>) -> bool {
        if item.clear() {
            let mut state = self.lock();
            if state
                .item
                .as_ref()
                .is_some_and(|(_, active)| Arc::ptr_eq(active, item))
            {
                state.item = None;
            }
            return true;
        }
        false
    }
    fn clear_and_revoke(&self) {
        let item = {
            let mut state = self.lock();
            state.generation = state.generation.wrapping_add(1);
            #[cfg(all(not(windows), not(test)))]
            {
                state.pending_copy = None;
            }
            state.item.take().map(|(_, item)| item)
        };
        if let Some(item) = item {
            let _ = item.clear();
            item.force_zeroize();
        }
        self.changed.notify_one();
    }
}

impl ClipboardOverlay for Shared {
    fn paste(&self) -> Option<String> {
        let (deadline, item) = {
            let state = self.lock();
            let (deadline, item) = state.item.as_ref()?;
            (*deadline, item.clone())
        };
        if Instant::now() >= deadline {
            return None;
        }
        let pasted = item.paste();
        if pasted.is_none() {
            let mut state = self.lock();
            if state
                .item
                .as_ref()
                .is_some_and(|(_, active)| Arc::ptr_eq(active, &item))
            {
                state.item = None;
            }
        }
        pasted
    }

    fn revoke(&self) {
        let item = {
            let mut state = self.lock();
            state.generation = state.generation.wrapping_add(1);
            #[cfg(all(not(windows), not(test)))]
            {
                state.pending_copy = None;
            }
            state.item.take().map(|(_, item)| item)
        };
        if let Some(item) = item {
            item.force_zeroize();
        }
        self.changed.notify_one();
    }
}

impl Clipboard {
    pub(super) fn copy(
        &mut self,
        ctx: &eframe::egui::Context,
        password: Zeroizing<String>,
    ) -> Result<(), ()> {
        let owner = crate::ui_dialogs::main_native_window();
        self.install(password, owner, LIFETIME)?;
        egui_winit::clipboard::set_overlay(ctx, self.shared.clone());
        Ok(())
    }

    fn install(
        &mut self,
        password: Zeroizing<String>,
        owner: Option<isize>,
        lifetime: Duration,
    ) -> Result<(), ()> {
        if password.is_empty() || password.contains('\0') {
            return Err(());
        }
        if self.worker.is_none() {
            let shared = self.shared.clone();
            self.worker = Some(
                thread::Builder::new()
                    .name("vault-clipboard".into())
                    .spawn(move || shared.run())
                    .map_err(|_| ())?,
            );
        }
        #[cfg(all(not(windows), not(test)))]
        {
            let mut state = self.shared.lock();
            state.generation = state.generation.wrapping_add(1);
            state.pending_copy = Some((password, owner, lifetime));
            drop(state);
            self.shared.changed.notify_one();
            return Ok(());
        }
        #[cfg(any(windows, test))]
        {
            let item = Arc::new(platform::Item::copy(password, owner)?);
            let mut state = self.shared.lock();
            state.generation = state.generation.wrapping_add(1);
            state.item = Some((Instant::now() + lifetime, item));
            drop(state);
            self.shared.changed.notify_one();
            Ok(())
        }
    }

    pub(super) fn clear(&self) {
        self.shared.clear_and_revoke();
    }

    
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        self.clear();
        self.shared.lock().stopping = true;
        self.shared.changed.notify_one();
        #[cfg(any(not(windows), test))]
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(any(not(windows), test))]
mod unix_backend {
    use super::Zeroizing;
    use std::sync::Mutex;

    pub(super) trait SystemClipboard: Send + Sync {
        fn write(&self, text: &str) -> Result<(), ()>;
        fn read(&self) -> Result<Option<Zeroizing<String>>, ()>;
        fn clear(&self) -> Result<(), ()>;
    }

    pub(super) struct GuardedItem<B: SystemClipboard> {
        backend: B,
        secret: Mutex<Option<Zeroizing<String>>>,
    }

    impl<B: SystemClipboard> GuardedItem<B> {
        pub(super) fn copy(backend: B, password: Zeroizing<String>) -> Result<Self, ()> {
            backend.write(&password)?;
            Ok(Self {
                backend,
                secret: Mutex::new(Some(password)),
            })
        }

        pub(super) fn paste(&self) -> Option<String> {
            let mut guard = self
                .secret
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let expected = guard.as_ref()?;
            let current = self.backend.read().ok().flatten();
            if current.as_deref().map(String::as_str) == Some(expected.as_str()) {
                Some(expected.as_str().to_owned())
            } else {
                *guard = None;
                None
            }
        }

        pub(super) fn clear(&self) -> bool {
            let mut guard = self
                .secret
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let Some(expected) = guard.as_ref() else {
                return true;
            };
            let current = match self.backend.read() {
                Ok(current) => current,
                Err(()) => return false,
            };
            if current.as_deref().map(String::as_str) != Some(expected.as_str()) {
                *guard = None;
                return true;
            }
            if self.backend.clear().is_ok() {
                *guard = None;
                true
            } else {
                false
            }
        }

        pub(super) fn force_zeroize(&self) {
            let mut guard = self
                .secret
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            *guard = None;
        }

        
    }
}



#[cfg(all(not(windows), not(test)))]
mod platform {
    use super::unix_backend::{GuardedItem, SystemClipboard};
    use super::Zeroizing;
    use std::io::{Read, Write};
    use std::process::{Child, Command, ExitStatus, Stdio};
    use std::thread;
    use std::time::{Duration, Instant};

    const COMMAND_TIMEOUT: Duration = Duration::from_secs(2);
    const MAX_CLIPBOARD_BYTES: u64 = 4 * 1024 * 1024;

    #[derive(Clone, Copy)]
    enum Tool {
        Wayland,
        Xclip,
        Xsel,
    }

    fn wait_with_timeout(mut child: Child, timeout: Duration) -> Result<ExitStatus, ()> {
        let deadline = Instant::now() + timeout;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return Ok(status),
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(());
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => return Err(()),
            }
        }
    }

    fn run_write(program: &str, args: &[&str], payload: &[u8]) -> Result<(), ()> {
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| ())?;
        {
            let mut stdin = child.stdin.take().ok_or(())?;
            if stdin.write_all(payload).is_err() {
                let _ = child.kill();
                let _ = child.wait();
                return Err(());
            }
        }
        let status = wait_with_timeout(child, COMMAND_TIMEOUT)?;
        status.success().then_some(()).ok_or(())
    }

    fn run_read(program: &str, args: &[&str]) -> Result<Option<Zeroizing<String>>, ()> {
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| ())?;
        let stdout = child.stdout.take().ok_or(())?;
        let reader = thread::spawn(move || -> std::io::Result<Zeroizing<Vec<u8>>> {
            let mut buffer = Zeroizing::new(Vec::new());
            stdout
                .take(MAX_CLIPBOARD_BYTES + 1)
                .read_to_end(&mut *buffer)?;
            Ok(buffer)
        });
        let status = wait_with_timeout(child, COMMAND_TIMEOUT)?;
        let mut bytes = reader.join().map_err(|_| ())?.map_err(|_| ())?;
        if !status.success() || bytes.len() as u64 > MAX_CLIPBOARD_BYTES {
            return Ok(None);
        }
        match String::from_utf8(std::mem::take(&mut *bytes)) {
            Ok(text) => Ok(Some(Zeroizing::new(text))),
            Err(error) => {
                let _zeroize = Zeroizing::new(error.into_bytes());
                Ok(None)
            }
        }
    }

    fn command_present(program: &str, arg: &str) -> bool {
        let Ok(child) = Command::new(program)
            .arg(arg)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return false;
        };
        wait_with_timeout(child, COMMAND_TIMEOUT)
            .map(|status| status.success())
            .unwrap_or(false)
    }

    impl SystemClipboard for Tool {
        fn write(&self, text: &str) -> Result<(), ()> {
            match self {
                Self::Wayland => run_write("wl-copy", &[], text.as_bytes()),
                Self::Xclip => {
                    run_write("xclip", &["-selection", "clipboard", "-in"], text.as_bytes())
                }
                Self::Xsel => run_write("xsel", &["--clipboard", "--input"], text.as_bytes()),
            }
        }

        fn read(&self) -> Result<Option<Zeroizing<String>>, ()> {
            match self {
                Self::Wayland => run_read("wl-paste", &["--no-newline"]),
                Self::Xclip => run_read("xclip", &["-selection", "clipboard", "-out"]),
                Self::Xsel => run_read("xsel", &["--clipboard", "--output"]),
            }
        }

        fn clear(&self) -> Result<(), ()> {
            match self {
                Self::Wayland => {
                    let child = Command::new("wl-copy")
                        .arg("--clear")
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn()
                        .map_err(|_| ())?;
                    wait_with_timeout(child, COMMAND_TIMEOUT)?
                        .success()
                        .then_some(())
                        .ok_or(())
                }
                Self::Xclip => run_write("xclip", &["-selection", "clipboard", "-in"], b""),
                Self::Xsel => {
                    let child = Command::new("xsel")
                        .args(["--clipboard", "--clear"])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn()
                        .map_err(|_| ())?;
                    wait_with_timeout(child, COMMAND_TIMEOUT)?
                        .success()
                        .then_some(())
                        .ok_or(())
                }
            }
        }
    }

    pub(super) struct Item(GuardedItem<Tool>);

    impl Item {
        pub(super) fn copy(password: Zeroizing<String>, _: Option<isize>) -> Result<Self, ()> {
            let has_wayland =
                std::env::var_os("WAYLAND_DISPLAY").is_some_and(|value| !value.is_empty());
            let has_x11 = std::env::var_os("DISPLAY").is_some_and(|value| !value.is_empty());
            let mut candidates = Vec::with_capacity(3);
            if has_wayland && command_present("wl-paste", "--version") {
                candidates.push(Tool::Wayland);
            }
            if has_x11 {
                candidates.push(Tool::Xclip);
                candidates.push(Tool::Xsel);
            }
            for tool in candidates {
                if let Ok(item) = GuardedItem::copy(tool, password.clone()) {
                    return Ok(Self(item));
                }
            }
            Err(())
        }

        pub(super) fn paste(&self) -> Option<String> {
            self.0.paste()
        }

        pub(super) fn clear(&self) -> bool {
            self.0.clear()
        }

        pub(super) fn force_zeroize(&self) {
            self.0.force_zeroize();
        }
    }
}

#[cfg(all(windows, not(test)))]
mod platform {
    use super::Zeroizing;
    use std::ptr;
    use windows_sys::Win32::{
        Foundation::{GlobalFree, HGLOBAL, HWND},
        System::{
            DataExchange::{
                CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable,
                OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
            },
            Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE},
        },
    };

    const UNICODE_TEXT: u32 = 13;

    struct Session;
    impl Session {
        fn open(owner: HWND) -> Option<Self> {
            (unsafe { OpenClipboard(owner) } != 0).then(|| Self)
        }

        fn open_with_retry(owner: HWND) -> Option<Self> {
            for attempt in 0..15 {
                if let Some(session) = Self::open(owner) {
                    return Some(session);
                }
                if attempt + 1 < 15 {
                    std::thread::sleep(std::time::Duration::from_millis(15));
                }
            }
            None
        }
    }

    impl Drop for Session {
        fn drop(&mut self) {
            unsafe { CloseClipboard() };
        }
    }

    struct Data(HGLOBAL);
    impl Data {
        fn from_slice<T: Copy>(data: &[T]) -> Result<Self, ()> {
            let bytes = std::mem::size_of_val(data);
            let handle = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes) };
            if handle.is_null() {
                return Err(());
            }
            let data_handle = Self(handle);
            let target = unsafe { GlobalLock(handle) }.cast::<T>();
            if target.is_null() {
                return Err(());
            }
            unsafe {
                ptr::copy_nonoverlapping(data.as_ptr(), target, data.len());
                GlobalUnlock(handle);
            }
            Ok(data_handle)
        }

        fn publish(mut self, format: u32) -> Result<(), ()> {
            if unsafe { SetClipboardData(format, self.0) }.is_null() {
                return Err(());
            }
            self.0 = ptr::null_mut();
            Ok(())
        }
    }

    impl Drop for Data {
        fn drop(&mut self) {
            if !self.0.is_null() {
                let bytes = unsafe { GlobalSize(self.0) };
                let buffer = unsafe { GlobalLock(self.0) }.cast::<u8>();
                if !buffer.is_null() {
                    use zeroize::Zeroize;
                    unsafe { std::slice::from_raw_parts_mut(buffer, bytes) }.zeroize();
                    unsafe { GlobalUnlock(self.0) };
                }
                unsafe { GlobalFree(self.0) };
            }
        }
    }

    fn read_open_utf16() -> Option<Zeroizing<Vec<u16>>> {
        let handle = unsafe { GetClipboardData(UNICODE_TEXT) };
        if handle.is_null() {
            return None;
        }
        let count = (unsafe { GlobalSize(handle) } / 2).min(2 * 1024 * 1024 + 1);
        let data = unsafe { GlobalLock(handle) }.cast::<u16>();
        if data.is_null() {
            return None;
        }
        let units = unsafe { std::slice::from_raw_parts(data, count) };
        let result = units
            .iter()
            .position(|&unit| unit == 0)
            .map(|end| Zeroizing::new(units[..end].to_vec()));
        unsafe { GlobalUnlock(handle) };
        result
    }

    fn read_open_text() -> Option<Zeroizing<String>> {
        let units = read_open_utf16()?;
        String::from_utf16(&units).ok().map(Zeroizing::new)
    }

    fn register_format(name: &str) -> Result<u32, ()> {
        let wide = name.encode_utf16().chain([0]).collect::<Vec<_>>();
        let format = unsafe { RegisterClipboardFormatW(wide.as_ptr()) };
        if format == 0 {
            Err(())
        } else {
            Ok(format)
        }
    }

    pub(super) struct Item {
        exclusion: u32,
        text: Zeroizing<Vec<u16>>,
    }

    impl Item {
        pub(super) fn copy(password: Zeroizing<String>, owner: Option<isize>) -> Result<Self, ()> {
            let owner = owner.ok_or(())?;
            let exclusion = register_format(super::EXCLUSION_FORMATS[0])?;
            let no_history = register_format(super::EXCLUSION_FORMATS[1])?;
            let no_cloud = register_format(super::EXCLUSION_FORMATS[2])?;
            let wide = Zeroizing::new(password.encode_utf16().chain([0]).collect::<Vec<_>>());
            let text = Data::from_slice(&wide[..])?;
            let ignore = Data::from_slice(&[1u8])?;
            let disallow_history = Data::from_slice(&0u32.to_ne_bytes())?;
            let disallow_cloud = Data::from_slice(&0u32.to_ne_bytes())?;
            let _session = Session::open_with_retry(owner as HWND).ok_or(())?;
            if unsafe { EmptyClipboard() } == 0 {
                return Err(());
            }
            if ignore
                .publish(exclusion)
                .and_then(|()| disallow_history.publish(no_history))
                .and_then(|()| disallow_cloud.publish(no_cloud))
                .and_then(|()| text.publish(UNICODE_TEXT))
                .is_err()
            {
                unsafe { EmptyClipboard() };
                return Err(());
            }
            Ok(Self {
                exclusion,
                text: Zeroizing::new(wide[..wide.len() - 1].to_vec()),
            })
        }

        fn still_owned_open(&self) -> bool {
            let marked = unsafe { IsClipboardFormatAvailable(self.exclusion) } != 0;
            let current = read_open_utf16();
            super::still_ours_utf16(marked, current.as_deref().map(Vec::as_slice), &self.text)
        }

        pub(super) fn paste(&self) -> Option<String> {
            let _session = Session::open_with_retry(ptr::null_mut())?;
            if !self.still_owned_open() {
                return None;
            }
            read_open_text().map(|mut value| std::mem::take(&mut *value))
        }

        pub(super) fn clear(&self) -> bool {
            let Some(_session) = Session::open_with_retry(ptr::null_mut()) else {
                return false;
            };
            if !self.still_owned_open() {
                return true;
            }
            unsafe { EmptyClipboard() != 0 }
        }

        pub(super) fn force_zeroize(&self) {}
    }
}

#[cfg(all(windows, not(test)))]
pub(super) fn probe(report: &std::path::Path) -> anyhow::Result<()> {
    use super::Zeroizing;
    use std::time::Instant;
    use windows_sys::Win32::{
        Foundation::HWND,
        System::{
            DataExchange::{
                CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable,
                OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
            },
            Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE},
        },
        UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow},
    };

    const UNICODE_TEXT: u32 = 13;
    const WS_POPUP: u32 = 0x8000_0000;
    fn utf16(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }
    fn open(owner: HWND) -> bool {
        for _ in 0..40 {
            if unsafe { OpenClipboard(owner) } != 0 {
                return true;
            }
            thread::sleep(Duration::from_millis(25));
        }
        false
    }
    fn read_text() -> Option<String> {
        unsafe {
            if !open(std::ptr::null_mut()) {
                return None;
            }
            let handle = GetClipboardData(UNICODE_TEXT);
            let mut text = None;
            if !handle.is_null() {
                let size = GlobalSize(handle) as usize / 2;
                let data = GlobalLock(handle).cast::<u16>();
                if !data.is_null() {
                    let units = std::slice::from_raw_parts(data, size);
                    if let Some(end) = units.iter().position(|unit| *unit == 0) {
                        text = String::from_utf16(&units[..end]).ok();
                    }
                    GlobalUnlock(handle);
                }
            }
            CloseClipboard();
            text
        }
    }
    fn write_text(text: &str) -> bool {
        let wide = Zeroizing::new(utf16(text));
        unsafe {
            if !open(std::ptr::null_mut()) {
                return false;
            }
            let bytes = std::mem::size_of_val(&wide[..]);
            let handle = GlobalAlloc(GMEM_MOVEABLE, bytes);
            let mut ok = false;
            if !handle.is_null() {
                let target = GlobalLock(handle).cast::<u16>();
                if !target.is_null() {
                    std::ptr::copy_nonoverlapping(wide.as_ptr(), target, wide.len());
                    GlobalUnlock(handle);
                    if EmptyClipboard() != 0 && !SetClipboardData(UNICODE_TEXT, handle).is_null() {
                        ok = true;
                    }
                }
                if !ok {
                    windows_sys::Win32::Foundation::GlobalFree(handle);
                }
            }
            CloseClipboard();
            ok
        }
    }
    fn exclusion_available() -> bool {
        if !open(std::ptr::null_mut()) {
            return false;
        }
        let ok = EXCLUSION_FORMATS.iter().all(|name| {
            let wide = name.encode_utf16().chain([0]).collect::<Vec<_>>();
            let format = unsafe { RegisterClipboardFormatW(wide.as_ptr()) };
            if format == 0 || unsafe { IsClipboardFormatAvailable(format) } == 0 {
                return false;
            }
            if *name == "CanIncludeInClipboardHistory" || *name == "CanUploadClipboardContent" {
                let handle = unsafe { GetClipboardData(format) };
                if handle.is_null() {
                    return false;
                }
                let size = unsafe { GlobalSize(handle) };
                if size < std::mem::size_of::<u32>() {
                    return false;
                }
                let ptr = unsafe { GlobalLock(handle) } as *const u8;
                if ptr.is_null() {
                    return false;
                }
                let mut bytes = [0u8; 4];
                unsafe {
                    std::ptr::copy_nonoverlapping(ptr, bytes.as_mut_ptr(), 4);
                    GlobalUnlock(handle);
                }
                return u32::from_ne_bytes(bytes) == 0;
            }
            true
        });
        unsafe { CloseClipboard() };
        ok
    }

    let previous = read_text();
    let class = utf16("STATIC");
    let title = utf16("QUASAR vault clipboard QA");
    let owner: HWND = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
        )
    };
    if owner.is_null() {
        anyhow::bail!("could not create the clipboard owner window");
    }
    let fixture = "QUASAR synthetic clipboard fixture";
    let mut clipboard = Clipboard::default();
    let mut document = serde_json::json!({"fixture": fixture, "previousPresent": previous.is_some()});
    let installed = clipboard.install(
        Zeroizing::new(fixture.to_owned()),
        Some(owner as isize),
        Duration::from_secs(2),
    );
    document["installed"] = serde_json::json!(installed.is_ok());
    if installed.is_ok() {
        document["textMatches"] = serde_json::json!(read_text().as_deref() == Some(fixture));
        document["exclusionPresent"] = serde_json::json!(exclusion_available());
        let started = Instant::now();
        thread::sleep(Duration::from_millis(9000));
        let text_now = read_text();
        let exclusion_now = exclusion_available();
        let cleared = text_now.is_none() && !exclusion_now;
        document["afterSleepText"] = serde_json::json!(text_now);
        document["afterSleepExclusion"] = serde_json::json!(exclusion_now);
        document["clearedAfterExpiry"] = serde_json::json!(cleared);
        document["clearedAfterMs"] = serde_json::json!(started.elapsed().as_millis() as u64);
        let second = clipboard.install(
            Zeroizing::new(fixture.to_owned()),
            Some(owner as isize),
            Duration::from_secs(300),
        );
        let visible = read_text().as_deref() == Some(fixture);
        clipboard.clear();
        document["clearedOnLock"] =
            serde_json::json!(second.is_ok() && visible && read_text().is_none());
    }
    drop(clipboard);
    let restored = write_text(previous.as_deref().unwrap_or(""));
    document["restoredText"] = serde_json::json!(restored && read_text().as_deref() == previous.as_deref().map_or(Some(""), Some));
    unsafe { DestroyWindow(owner) };
    let success = document["installed"] == true
        && document["textMatches"] == true
        && document["exclusionPresent"] == true
        && document["clearedAfterExpiry"] == true
        && document["clearedOnLock"] == true
        && document["restoredText"] == true;
    document["success"] = serde_json::json!(success);
    if let Some(parent) = report.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(report, serde_json::to_vec_pretty(&document)?)?;
    anyhow::ensure!(success, "real clipboard probe failed: {document}");
    Ok(())
}


