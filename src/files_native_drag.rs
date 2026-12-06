use super::*;

pub(super) struct PreparedFiles {
    pub paths: Vec<PathBuf>,
    pub temporary: Option<tempfile::TempDir>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WaylandOutcome {
    InternalDrop,
    ExternalDropStarted,
    ExternalDropped,
    Cancelled,
}

pub(super) struct WaylandHandle {
    pub prepare_requested: Arc<AtomicBool>,
    pub outcome: mpsc::Receiver<WaylandOutcome>,
}

pub(super) fn wayland_active() -> bool {
    #[cfg(target_os = "linux")]
    {
        eframe::wayland_dnd::is_available()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

pub(super) fn start_wayland(
    ready: mpsc::Receiver<PreparedFiles>,
    ctx: egui::Context,
) -> Option<WaylandHandle> {
    #[cfg(target_os = "linux")]
    {
        use std::collections::VecDeque;
        static RETAINED_DRAG_DIRS: std::sync::Mutex<Option<VecDeque<tempfile::TempDir>>> =
            std::sync::Mutex::new(None);
        fn retain_temp(temp: tempfile::TempDir) {
            if let Ok(mut guard) = RETAINED_DRAG_DIRS.lock() {
                let queue = guard.get_or_insert_with(VecDeque::new);
                queue.push_back(temp);
                while queue.len() > 32 {
                    queue.pop_front();
                }
            }
        }

        let prepare_requested = Arc::new(AtomicBool::new(false));
        let (paths_tx, paths_rx) = mpsc::channel();
        let (raw_outcome_tx, raw_outcome_rx) = mpsc::channel();
        let (outcome_tx, outcome_rx) = mpsc::channel();

        if !eframe::wayland_dnd::request_drag(eframe::wayland_dnd::OutgoingDrag {
            prepare_requested: Arc::clone(&prepare_requested),
            paths_rx,
            outcome_tx: raw_outcome_tx,
            ctx,
        }) {
            return None;
        }

        let shared_temp: Arc<std::sync::Mutex<Option<tempfile::TempDir>>> =
            Arc::new(std::sync::Mutex::new(None));
        let retain_flag = Arc::new(AtomicBool::new(false));

        let temp_writer = Arc::clone(&shared_temp);
        let flag_writer = Arc::clone(&retain_flag);
        thread::spawn(move || {
            if let Ok(prepared) = ready.recv() {
                if let Some(temp) = prepared.temporary {
                    if flag_writer.load(Ordering::Acquire) {
                        retain_temp(temp);
                    } else if let Ok(mut guard) = temp_writer.lock() {
                        *guard = Some(temp);
                    }
                }
                let _ = paths_tx.send(prepared.paths);
            } else {
                drop(paths_tx);
            }
        });

        thread::spawn(move || {
            while let Ok(raw) = raw_outcome_rx.recv() {
                match raw {
                    eframe::wayland_dnd::DragOutcome::ExternalDropStarted => {
                        let _ = outcome_tx.send(WaylandOutcome::ExternalDropStarted);
                    }
                    eframe::wayland_dnd::DragOutcome::ExternalDropped => {
                        retain_flag.store(true, Ordering::Release);
                        if let Ok(mut guard) = shared_temp.lock() {
                            if let Some(temp) = guard.take() {
                                retain_temp(temp);
                            }
                        }
                        let _ = outcome_tx.send(WaylandOutcome::ExternalDropped);
                        break;
                    }
                    eframe::wayland_dnd::DragOutcome::InternalDrop => {
                        if let Ok(mut guard) = shared_temp.lock() {
                            guard.take();
                        }
                        let _ = outcome_tx.send(WaylandOutcome::InternalDrop);
                        break;
                    }
                    eframe::wayland_dnd::DragOutcome::Cancelled => {
                        if let Ok(mut guard) = shared_temp.lock() {
                            guard.take();
                        }
                        let _ = outcome_tx.send(WaylandOutcome::Cancelled);
                        break;
                    }
                }
            }
        });

        Some(WaylandHandle {
            prepare_requested,
            outcome: outcome_rx,
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (ready, ctx);
        None
    }
}

pub(super) fn file_uri_from_path(path: &Path) -> Option<String> {
    if !path.is_absolute() {
        return None;
    }
    let text = path.to_str()?;
    let mut uri = String::from("file://");
    for byte in text.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(*byte, b'/' | b'-' | b'_' | b'.' | b'~') {
            uri.push(char::from(*byte));
        } else {
            use std::fmt::Write as _;
            let _ = write!(uri, "%{byte:02X}");
        }
    }
    Some(uri)
}

pub(super) fn format_uri_list(paths: &[PathBuf]) -> String {
    let mut out = String::new();
    for path in paths {
        if let Some(uri) = file_uri_from_path(path) {
            out.push_str(&uri);
            out.push_str("\r\n");
        }
    }
    out
}

pub(super) fn format_gnome_copied_files(paths: &[PathBuf]) -> String {
    let mut out = String::from("copy");
    for path in paths {
        if let Some(uri) = file_uri_from_path(path) {
            out.push('\n');
            out.push_str(&uri);
        }
    }
    out
}

pub(super) fn parse_uri_list(raw: &[u8]) -> Vec<PathBuf> {
    let Ok(text) = std::str::from_utf8(raw) else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with('#')
            || trimmed == "copy"
            || trimmed == "cut"
        {
            continue;
        }
        let Some(rest) = trimmed.strip_prefix("file://") else {
            continue;
        };
        let path_part = if let Some(after_local) = rest.strip_prefix("localhost/") {
            format!("/{after_local}")
        } else if rest.starts_with('/') {
            rest.to_owned()
        } else {
            continue;
        };
        if let Some(decoded) = percent_decode(&path_part) {
            let path = PathBuf::from(decoded);
            if path.is_absolute() {
                paths.push(path);
            }
        }
    }
    paths
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hi = char::from(*bytes.get(i + 1)?).to_digit(16)?;
            let lo = char::from(*bytes.get(i + 2)?).to_digit(16)?;
            let decoded = ((hi << 4) | lo) as u8;
            if decoded == 0 {
                return None;
            }
            out.push(decoded);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(all(windows, not(test)))]
pub(super) fn cursor_position() -> Option<egui::Pos2> {
    let mut point = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
    (unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut point) } != 0)
        .then(|| egui::pos2(point.x as f32, point.y as f32))
}
#[cfg(all(not(windows), not(test)))]
pub(super) fn cursor_position() -> Option<egui::Pos2> {
    None
}





#[cfg(all(windows, not(test)))]
pub(super) fn left_pressed() -> bool {
    unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(0x01) < 0 }
}
#[cfg(not(windows))]
pub(super) fn left_pressed() -> bool {
    false
}


pub(super) fn foreign_window_at(point: egui::Pos2) -> bool {
    
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetWindowThreadProcessId, WindowFromPoint,
        };
        let window = WindowFromPoint(windows_sys::Win32::Foundation::POINT {
            x: point.x as i32,
            y: point.y as i32,
        });
        let mut process = 0;
        GetWindowThreadProcessId(window, &mut process);
        return process != 0 && process != std::process::id();
    }
    #[cfg(not(windows))]
    {
        let _ = point;
        false
    }
}

pub(super) fn start(
    ready: mpsc::Receiver<PreparedFiles>,
    ctx: egui::Context,
) -> mpsc::Receiver<Result<()>> {
    let (send, result) = mpsc::channel();
    thread::spawn(move || {
        #[cfg(windows)]
        let outcome = unsafe { windows::run(ready) };
        #[cfg(not(windows))]
        let outcome = {
            let _ = ready;
            Err(anyhow::anyhow!(crate::i18n::text("msg.0cdf5355a1cdcac5")))
        };
        let _ = send.send(outcome);
        ctx.request_repaint();
    });
    result
}

fn hdrop_bytes(paths: &[PathBuf]) -> Result<Vec<u8>> {
    let mut output = vec![0u8; 20];
    output[0..4].copy_from_slice(&20u32.to_le_bytes());
    output[16..20].copy_from_slice(&1u32.to_le_bytes());
    for path in paths {
        #[cfg(windows)]
        let wide: Vec<u16> = {
            use std::os::windows::ffi::OsStrExt;
            path.as_os_str().encode_wide().collect()
        };
        #[cfg(not(windows))]
        let wide: Vec<u16> = path.to_string_lossy().encode_utf16().collect();
        if !path.is_absolute() || wide.contains(&0) {
            bail!(crate::i18n::text("msg.5ca634c40dfdce00"));
        }
        for value in wide {
            output.extend_from_slice(&value.to_le_bytes());
        }
        output.extend_from_slice(&[0, 0]);
    }
    output.extend_from_slice(&[0, 0]);
    Ok(output)
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::{ffi::c_void, ptr, sync::atomic::AtomicU32};
    use windows_sys::core::GUID;
    type Hr = i32;
    const OK: Hr = 0;
    const NOT_IMPL: Hr = 0x80004001u32 as i32;
    const NO_INTERFACE: Hr = 0x80004002u32 as i32;
    const INVALID: Hr = 0x80070057u32 as i32;
    const BAD_FORMAT: Hr = 0x80040064u32 as i32;
    const CF_HDROP: u16 = 15;
    const IID_DATA: GUID = GUID {
        data1: 0x10e,
        data2: 0,
        data3: 0,
        data4: [0xc0, 0, 0, 0, 0, 0, 0, 0x46],
    };
    const IID_UNKNOWN: GUID = GUID {
        data1: 0,
        data2: 0,
        data3: 0,
        data4: [0xc0, 0, 0, 0, 0, 0, 0, 0x46],
    };
    #[repr(C)]
    struct Format {
        format: u16,
        device: *mut c_void,
        aspect: u32,
        index: i32,
        medium: u32,
    }
    #[repr(C)]
    struct Medium {
        kind: u32,
        handle: *mut c_void,
        owner: *mut c_void,
    }
    #[repr(C)]
    struct Data {
        vtable: &'static Vtable,
        references: AtomicU32,
        receiver: Option<mpsc::Receiver<PreparedFiles>>,
        prepared: Option<PreparedFiles>,
        memory: Vec<*mut c_void>,
    }
    #[repr(C)]
    struct Vtable {
        query: unsafe extern "system" fn(*mut Data, *const GUID, *mut *mut c_void) -> Hr,
        add: unsafe extern "system" fn(*mut Data) -> u32,
        release: unsafe extern "system" fn(*mut Data) -> u32,
        get: unsafe extern "system" fn(*mut Data, *const Format, *mut Medium) -> Hr,
        get_here: unsafe extern "system" fn(*mut Data, *const Format, *mut Medium) -> Hr,
        query_get: unsafe extern "system" fn(*mut Data, *const Format) -> Hr,
        canonical: unsafe extern "system" fn(*mut Data, *const Format, *mut Format) -> Hr,
        set: unsafe extern "system" fn(*mut Data, *const Format, *const Medium, i32) -> Hr,
        enumerate: unsafe extern "system" fn(*mut Data, u32, *mut *mut c_void) -> Hr,
        advise:
            unsafe extern "system" fn(*mut Data, *const Format, u32, *mut c_void, *mut u32) -> Hr,
        unadvise: unsafe extern "system" fn(*mut Data, u32) -> Hr,
        enum_advise: unsafe extern "system" fn(*mut Data, *mut *mut c_void) -> Hr,
    }
    #[link(name = "ole32")]
    extern "system" {
        fn OleInitialize(reserved: *mut c_void) -> Hr;
        fn OleUninitialize();
    }
    #[link(name = "shell32")]
    extern "system" {
        fn SHDoDragDrop(
            window: *mut c_void,
            data: *mut c_void,
            source: *mut c_void,
            effects: u32,
            result: *mut u32,
        ) -> Hr;
        fn SHCreateStdEnumFmtEtc(
            count: u32,
            formats: *const Format,
            result: *mut *mut c_void,
        ) -> Hr;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalAlloc(flags: u32, bytes: usize) -> *mut c_void;
        fn GlobalLock(handle: *mut c_void) -> *mut c_void;
        fn GlobalUnlock(handle: *mut c_void) -> i32;
        fn GlobalFree(handle: *mut c_void) -> *mut c_void;
    }
    static RETAINED_DRAG_DIRS: std::sync::Mutex<Option<std::collections::VecDeque<tempfile::TempDir>>> =
        std::sync::Mutex::new(None);
    fn retain_temp(temp: tempfile::TempDir) {
        if let Ok(mut guard) = RETAINED_DRAG_DIRS.lock() {
            let queue = guard.get_or_insert_with(std::collections::VecDeque::new);
            queue.push_back(temp);
            while queue.len() > 32 {
                queue.pop_front();
            }
        }
    }
    unsafe fn retain_if_dropped(data: *mut Data, effect: u32) {
        if effect != 0 {
            if let Some(temp) = (*data)
                .prepared
                .as_mut()
                .and_then(|prepared| prepared.temporary.take())
            {
                retain_temp(temp);
            }
        }
    }
    fn recv_pumping_messages(
        receiver: &mpsc::Receiver<PreparedFiles>,
        timeout: std::time::Duration,
    ) -> std::result::Result<PreparedFiles, mpsc::RecvTimeoutError> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE,
        };
        let deadline = std::time::Instant::now() + timeout;
        loop {
            unsafe {
                let mut message: MSG = std::mem::zeroed();
                while PeekMessageW(&mut message, ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return Err(mpsc::RecvTimeoutError::Timeout);
            }
            let slice = remaining.min(std::time::Duration::from_millis(15));
            match receiver.recv_timeout(slice) {
                Ok(prepared) => return Ok(prepared),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(mpsc::RecvTimeoutError::Disconnected);
                }
            }
        }
    }
    fn same(a: &GUID, b: &GUID) -> bool {
        a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
    }
    unsafe extern "system" fn query(
        this: *mut Data,
        iid: *const GUID,
        out: *mut *mut c_void,
    ) -> Hr {
        if out.is_null() || iid.is_null() {
            return INVALID;
        }
        *out = ptr::null_mut();
        if same(&*iid, &IID_DATA) || same(&*iid, &IID_UNKNOWN) {
            *out = this.cast();
            add(this);
            OK
        } else {
            NO_INTERFACE
        }
    }
    unsafe extern "system" fn add(this: *mut Data) -> u32 {
        (*this).references.fetch_add(1, Ordering::Relaxed) + 1
    }
    unsafe extern "system" fn release(this: *mut Data) -> u32 {
        let remaining = (*this).references.fetch_sub(1, Ordering::AcqRel) - 1;
        if remaining == 0 {
            let data = Box::from_raw(this);
            for handle in &data.memory {
                GlobalFree(*handle);
            }
            drop(data);
        }
        remaining
    }
    unsafe extern "system" fn query_get(_this: *mut Data, format: *const Format) -> Hr {
        if format.is_null() {
            return INVALID;
        }
        if (*format).format == CF_HDROP
            && (*format).aspect == 1
            && (*format).index == -1
            && (*format).medium & 1 != 0
        {
            OK
        } else {
            BAD_FORMAT
        }
    }
    unsafe extern "system" fn get(
        this: *mut Data,
        format: *const Format,
        medium: *mut Medium,
    ) -> Hr {
        if medium.is_null() {
            return INVALID;
        }
        ptr::write(
            medium,
            Medium {
                kind: 0,
                handle: ptr::null_mut(),
                owner: ptr::null_mut(),
            },
        );
        let status = query_get(this, format);
        if status != OK {
            return status;
        }
        if (*this).prepared.is_none() {
            let Some(receiver) = (*this).receiver.take() else {
                return 0x80004005u32 as i32;
            };
            match recv_pumping_messages(&receiver, std::time::Duration::from_secs(1800)) {
                Ok(prepared) => (*this).prepared = Some(prepared),
                Err(_) => return 0x80004005u32 as i32,
            }
        }
        let Ok(bytes) = hdrop_bytes(&(*this).prepared.as_ref().unwrap().paths) else {
            return INVALID;
        };
        let handle = GlobalAlloc(0x42, bytes.len());
        if handle.is_null() {
            return 0x8007000eu32 as i32;
        }
        let pointer = GlobalLock(handle);
        if pointer.is_null() {
            GlobalFree(handle);
            return 0x8007000eu32 as i32;
        }
        ptr::copy_nonoverlapping(bytes.as_ptr(), pointer.cast::<u8>(), bytes.len());
        GlobalUnlock(handle);
        (*this).memory.push(handle);
        add(this);
        ptr::write(
            medium,
            Medium {
                kind: 1,
                handle,
                owner: this.cast(),
            },
        );
        OK
    }
    unsafe extern "system" fn get_here(_: *mut Data, _: *const Format, _: *mut Medium) -> Hr {
        NOT_IMPL
    }
    unsafe extern "system" fn canonical(_: *mut Data, _: *const Format, out: *mut Format) -> Hr {
        if !out.is_null() {
            (*out).device = ptr::null_mut();
        }
        NOT_IMPL
    }
    unsafe extern "system" fn set(_: *mut Data, _: *const Format, _: *const Medium, _: i32) -> Hr {
        NOT_IMPL
    }
    unsafe extern "system" fn enumerate(_: *mut Data, direction: u32, out: *mut *mut c_void) -> Hr {
        if out.is_null() {
            return INVALID;
        }
        *out = ptr::null_mut();
        if direction != 1 {
            return NOT_IMPL;
        }
        let format = Format {
            format: CF_HDROP,
            device: ptr::null_mut(),
            aspect: 1,
            index: -1,
            medium: 1,
        };
        SHCreateStdEnumFmtEtc(1, &format, out)
    }
    unsafe extern "system" fn advise(
        _: *mut Data,
        _: *const Format,
        _: u32,
        _: *mut c_void,
        _: *mut u32,
    ) -> Hr {
        0x80040003u32 as i32
    }
    unsafe extern "system" fn unadvise(_: *mut Data, _: u32) -> Hr {
        0x80040003u32 as i32
    }
    unsafe extern "system" fn enum_advise(_: *mut Data, _: *mut *mut c_void) -> Hr {
        0x80040003u32 as i32
    }
    static VTABLE: Vtable = Vtable {
        query,
        add,
        release,
        get,
        get_here,
        query_get,
        canonical,
        set,
        enumerate,
        advise,
        unadvise,
        enum_advise,
    };
    pub(super) unsafe fn run(receiver: mpsc::Receiver<PreparedFiles>) -> Result<()> {
        let status = OleInitialize(ptr::null_mut());
        if status < 0 {
            bail!(crate::i18n::phrase(
                "msg.e551ec098555a062",
                &[("status", format!("{status:#x}"))]
            ));
        }
        let data = Box::into_raw(Box::new(Data {
            vtable: &VTABLE,
            references: AtomicU32::new(1),
            receiver: Some(receiver),
            prepared: None,
            memory: Vec::new(),
        }));
        let mut effect = 0;
        let status = SHDoDragDrop(
            ptr::null_mut(),
            data.cast(),
            ptr::null_mut(),
            1,
            &mut effect,
        );
        retain_if_dropped(data, effect);
        release(data);
        OleUninitialize();
        if status < 0 {
            bail!(crate::tr_format!("msg.51fe3501f9e78074", status = status));
        }
        Ok(())
    }
    
}


