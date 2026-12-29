use super::*;

#[cfg(any(windows, target_os = "linux", test))]
const ERR_DRAG_STAGING_FAILED: &str = "msg.13b5db739645d815";
#[cfg(any(windows, target_os = "linux", test))]
const ERR_DRAG_STAGING_TIMEOUT: &str = "msg.a1fed3d67eb03beb";
#[cfg(windows)]
const ERR_DRAG_MEMORY_ALLOC: &str = "msg.2c8a3760c4854111";

pub(super) struct PreparedFiles {
    pub paths: Vec<PathBuf>,
    pub temporary: Option<tempfile::TempDir>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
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
            let mut guard = RETAINED_DRAG_DIRS
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let queue = guard.get_or_insert_with(VecDeque::new);
            queue.push_back(temp);
            while queue.len() > 32 {
                queue.pop_front();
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

        let shared_temp: Arc<TempRetention> = Arc::new(TempRetention::new());

        let temp_writer = Arc::clone(&shared_temp);
        thread::spawn(move || {
            if let Ok(prepared) = ready.recv() {
                if let Some(temp) = prepared.temporary {
                    if let Some(to_retain) = temp_writer.store_temp(temp) {
                        retain_temp(to_retain);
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
                        if let Some(temp) = shared_temp.mark_retained() {
                            retain_temp(temp);
                        }
                        let _ = outcome_tx.send(WaylandOutcome::ExternalDropped);
                        break;
                    }
                    eframe::wayland_dnd::DragOutcome::InternalDrop => {
                        shared_temp.discard();
                        let _ = outcome_tx.send(WaylandOutcome::InternalDrop);
                        break;
                    }
                    eframe::wayland_dnd::DragOutcome::Cancelled => {
                        shared_temp.discard();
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

#[cfg(any(target_os = "linux", test))]
struct TempRetention {
    state: std::sync::Mutex<(bool, Option<tempfile::TempDir>)>,
}

#[cfg(any(target_os = "linux", test))]
impl TempRetention {
    fn new() -> Self {
        Self {
            state: std::sync::Mutex::new((false, None)),
        }
    }

    fn store_temp(&self, temp: tempfile::TempDir) -> Option<tempfile::TempDir> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if guard.0 {
            Some(temp)
        } else {
            guard.1 = Some(temp);
            None
        }
    }

    fn mark_retained(&self) -> Option<tempfile::TempDir> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.0 = true;
        guard.1.take()
    }

    fn discard(&self) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.1.take();
    }
}



#[cfg(any(target_os = "linux", all(unix, test)))]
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

#[cfg(any(target_os = "linux", all(unix, test)))]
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

#[cfg(any(target_os = "linux", all(unix, test)))]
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





#[cfg(all(windows, not(test)))]
pub(super) fn cursor_position() -> Option<egui::Pos2> {
    let mut point = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
    // SAFETY: point is a valid mutable POINT struct for GetCursorPos.
    (unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut point) } != 0)
        .then(|| egui::pos2(point.x as f32, point.y as f32))
}
#[cfg(all(target_os = "linux", not(test)))]
pub(super) fn cursor_position() -> Option<egui::Pos2> {
    linux_x11::query_pointer().map(|(x, y, _)| egui::pos2(x as f32, y as f32))
}
#[cfg(all(not(any(windows, target_os = "linux")), not(test)))]
pub(super) fn cursor_position() -> Option<egui::Pos2> {
    None
}





#[cfg(all(windows, not(test)))]
pub(super) fn left_pressed() -> bool {
    // SAFETY: GetAsyncKeyState takes a virtual-key code and has no pointer preconditions.
    unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(0x01) < 0 }
}
#[cfg(all(target_os = "linux", not(test)))]
pub(super) fn left_pressed() -> bool {
    linux_x11::query_pointer().is_some_and(|(_, _, mask)| (mask & (1 << 8)) != 0)
}
#[cfg(any(not(any(windows, target_os = "linux")), all(target_os = "linux", test)))]
pub(super) fn left_pressed() -> bool {
    false
}


pub(super) fn foreign_window_at(point: egui::Pos2) -> bool {
    
    #[cfg(windows)]
    // SAFETY: WindowFromPoint and GetWindowThreadProcessId accept value/mutable-out args with no lifetime aliasing.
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
    #[cfg(target_os = "linux")]
    {
        return linux_x11::foreign_window_at(point);
    }
    #[cfg(not(any(windows, target_os = "linux")))]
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
        // SAFETY: windows::run initializes and uninitializes OLE on this dedicated STA thread.
        let outcome = unsafe { windows::run(ready) };
        #[cfg(target_os = "linux")]
        let outcome = linux_x11::run(ready);
        #[cfg(not(any(windows, target_os = "linux")))]
        let outcome = {
            let _ = ready;
            Err(anyhow::anyhow!(crate::i18n::text("msg.0cdf5355a1cdcac5")))
        };
        let _ = send.send(outcome);
        ctx.request_repaint();
    });
    result
}

#[cfg(any(windows, test))]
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
    const E_FAIL: Hr = 0x80004005u32 as i32;
    const E_OUTOFMEMORY: Hr = 0x8007000eu32 as i32;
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
    #[allow(dead_code)]
    struct Format {
        format: u16,
        device: *mut c_void,
        aspect: u32,
        index: i32,
        medium: u32,
    }
    #[repr(C)]
    #[allow(dead_code)]
    struct Medium {
        kind: u32,
        handle: *mut c_void,
        owner: *mut c_void,
    }
    #[repr(C)]
    #[allow(dead_code)]
    struct Data {
        vtable: &'static Vtable,
        references: AtomicU32,
        receiver: Option<mpsc::Receiver<PreparedFiles>>,
        prepared: Option<PreparedFiles>,
        staging_error: Option<String>,
        memory: Vec<*mut c_void>,
    }
    #[repr(C)]
    #[allow(dead_code)]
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
        let mut guard = RETAINED_DRAG_DIRS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let queue = guard.get_or_insert_with(std::collections::VecDeque::new);
        queue.push_back(temp);
        while queue.len() > 32 {
            queue.pop_front();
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
            // SAFETY: message is zero-initialized and PeekMessageW/TranslateMessage/DispatchMessageW pump this STA thread queue.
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
                if (*this).staging_error.is_none() {
                    (*this).staging_error =
                        Some(crate::i18n::text(ERR_DRAG_STAGING_FAILED).to_owned());
                }
                return E_FAIL;
            };
            match recv_pumping_messages(&receiver, std::time::Duration::from_secs(1800)) {
                Ok(prepared) => (*this).prepared = Some(prepared),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    (*this).staging_error =
                        Some(crate::i18n::text(ERR_DRAG_STAGING_TIMEOUT).to_owned());
                    return E_FAIL;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    (*this).staging_error =
                        Some(crate::i18n::text(ERR_DRAG_STAGING_FAILED).to_owned());
                    return E_FAIL;
                }
            }
        }
        let Some(prepared) = (*this).prepared.as_ref() else {
            if (*this).staging_error.is_none() {
                (*this).staging_error =
                    Some(crate::i18n::text(ERR_DRAG_STAGING_FAILED).to_owned());
            }
            return E_FAIL;
        };
        let bytes = match hdrop_bytes(&prepared.paths) {
            Ok(bytes) => bytes,
            Err(err) => {
                (*this).staging_error = Some(format!("{err:#}"));
                return INVALID;
            }
        };
        let handle = GlobalAlloc(0x42, bytes.len());
        if handle.is_null() {
            (*this).staging_error = Some(crate::i18n::text(ERR_DRAG_MEMORY_ALLOC).to_owned());
            return E_OUTOFMEMORY;
        }
        let pointer = GlobalLock(handle);
        if pointer.is_null() {
            GlobalFree(handle);
            (*this).staging_error = Some(crate::i18n::text(ERR_DRAG_MEMORY_ALLOC).to_owned());
            return E_OUTOFMEMORY;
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
    fn finalize_drag_outcome(
        status: Hr,
        staging_error: Option<String>,
        receiver_disconnected: bool,
    ) -> Result<()> {
        if let Some(err) = staging_error {
            bail!("{err}");
        }
        if receiver_disconnected {
            bail!(crate::i18n::text(ERR_DRAG_STAGING_FAILED));
        }
        if status < 0 {
            bail!(crate::tr_format!("msg.51fe3501f9e78074", status = status));
        }
        Ok(())
    }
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
            staging_error: None,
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
        let staging_error = (*data).staging_error.take();
        let receiver_disconnected = (*data).prepared.is_none()
            && (*data)
                .receiver
                .as_ref()
                .is_some_and(|rx| matches!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected)));
        release(data);
        OleUninitialize();
        finalize_drag_outcome(status, staging_error, receiver_disconnected)
    }
    
}

#[cfg(any(target_os = "linux", test))]
struct X11DragState {
    current_target: Option<u64>,
    target_accepted: Option<bool>,
    drop_target: Option<u64>,
    drop_pos: (i32, i32),
    cancelled: bool,
    staging_failed: bool,
}

#[cfg(any(target_os = "linux", test))]
impl X11DragState {
    fn new() -> Self {
        Self {
            current_target: None,
            target_accepted: None,
            drop_target: None,
            drop_pos: (0, 0),
            cancelled: false,
            staging_failed: false,
        }
    }

    fn on_motion(&mut self, target: Option<u64>) -> (Option<u64>, Option<u64>) {
        if self.cancelled || self.drop_target.is_some() {
            return (None, None);
        }
        if target != self.current_target {
            let leave = self.current_target.take();
            self.target_accepted = None;
            self.current_target = target;
            return (leave, target);
        }
        (None, None)
    }

    fn on_xdnd_status(&mut self, sender: u64, accepted: bool) {
        if self.current_target == Some(sender) {
            self.target_accepted = Some(accepted);
        }
    }

    fn on_escape(&mut self) -> Option<u64> {
        self.cancelled = true;
        self.drop_target = None;
        self.current_target.take()
    }

    fn on_staging_disconnected(&mut self) -> Option<u64> {
        self.cancelled = true;
        self.staging_failed = true;
        self.drop_target = None;
        self.current_target.take()
    }

    fn on_button_release(
        &mut self,
        target_at_release: Option<u64>,
        pos: (i32, i32),
    ) -> (Option<u64>, Option<u64>) {
        if self.cancelled {
            return (self.current_target.take(), None);
        }
        match target_at_release {
            None => (self.current_target.take(), None),
            Some(target) => {
                if self.current_target == Some(target) && self.target_accepted == Some(false) {
                    return (self.current_target.take(), None);
                }
                let leave = self.current_target.filter(|&prev| prev != target);
                self.current_target = Some(target);
                self.drop_target = Some(target);
                self.drop_pos = pos;
                (leave, Some(target))
            }
        }
    }

    fn current_target(&self) -> Option<u64> {
        self.current_target
    }

    fn captured_drop(&self) -> Option<(u64, (i32, i32))> {
        (!self.cancelled)
            .then(|| self.drop_target.map(|target| (target, self.drop_pos)))
            .flatten()
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled
    }

    fn staging_failed(&self) -> bool {
        self.staging_failed
    }
}



#[cfg(target_os = "linux")]
mod linux_x11 {
    use super::*;
    use std::ffi::{c_char, c_int, c_long, c_uchar, c_uint, c_ulong, c_void};
    use std::ptr;
    use std::time::{Duration, Instant};

    type Display = c_void;
    type Window = c_ulong;
    type Atom = c_ulong;

    #[repr(C)]
    #[derive(Clone, Copy)]
    #[allow(dead_code)]
    struct XClientMessageEvent {
        kind: c_int,
        serial: c_ulong,
        send_event: c_int,
        display: *mut Display,
        window: Window,
        message_type: Atom,
        format: c_int,
        data: [c_long; 5],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    #[allow(dead_code)]
    struct XSelectionRequestEvent {
        kind: c_int,
        serial: c_ulong,
        send_event: c_int,
        display: *mut Display,
        owner: Window,
        requestor: Window,
        selection: Atom,
        target: Atom,
        property: Atom,
        time: c_ulong,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    #[allow(dead_code)]
    struct XSelectionEvent {
        kind: c_int,
        serial: c_ulong,
        send_event: c_int,
        display: *mut Display,
        requestor: Window,
        selection: Atom,
        target: Atom,
        property: Atom,
        time: c_ulong,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    #[allow(dead_code)]
    struct XKeyEvent {
        kind: c_int,
        serial: c_ulong,
        send_event: c_int,
        display: *mut Display,
        window: Window,
        root: Window,
        subwindow: Window,
        time: c_ulong,
        x: c_int,
        y: c_int,
        x_root: c_int,
        y_root: c_int,
        state: c_uint,
        keycode: c_uint,
        same_screen: c_int,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    #[allow(dead_code)]
    struct XButtonEvent {
        kind: c_int,
        serial: c_ulong,
        send_event: c_int,
        display: *mut Display,
        window: Window,
        root: Window,
        subwindow: Window,
        time: c_ulong,
        x: c_int,
        y: c_int,
        x_root: c_int,
        y_root: c_int,
        state: c_uint,
        button: c_uint,
        same_screen: c_int,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    #[allow(dead_code)]
    struct XMotionEvent {
        kind: c_int,
        serial: c_ulong,
        send_event: c_int,
        display: *mut Display,
        window: Window,
        root: Window,
        subwindow: Window,
        time: c_ulong,
        x: c_int,
        y: c_int,
        x_root: c_int,
        y_root: c_int,
        state: c_uint,
        is_hint: c_char,
        same_screen: c_int,
    }

    #[repr(C)]
    #[allow(dead_code)]
    union XEvent {
        kind: c_int,
        key: XKeyEvent,
        button: XButtonEvent,
        motion: XMotionEvent,
        client: XClientMessageEvent,
        selection_request: XSelectionRequestEvent,
        selection_notify: XSelectionEvent,
        pad: [c_long; 24],
    }

    const KEY_PRESS: c_int = 2;
    const BUTTON_RELEASE: c_int = 5;
    const MOTION_NOTIFY: c_int = 6;
    const CLIENT_MESSAGE: c_int = 33;
    const SELECTION_REQUEST: c_int = 30;
    const SELECTION_NOTIFY: c_int = 31;
    const PROP_MODE_REPLACE: c_int = 0;
    const GRAB_SUCCESS: c_int = 0;
    const GRAB_MODE_ASYNC: c_int = 1;
    const CURRENT_TIME: c_ulong = 0;
    const BUTTON_RELEASE_MASK: c_uint = 1 << 3;
    const POINTER_MOTION_MASK: c_uint = 1 << 6;
    const XK_ESCAPE: c_ulong = 0xff1b;

    struct X11Api {
        open_display: unsafe extern "C" fn(*const c_char) -> *mut Display,
        close_display: unsafe extern "C" fn(*mut Display) -> c_int,
        default_root: unsafe extern "C" fn(*mut Display) -> Window,
        intern_atom: unsafe extern "C" fn(*mut Display, *const c_char, c_int) -> Atom,
        query_pointer: unsafe extern "C" fn(
            *mut Display,
            Window,
            *mut Window,
            *mut Window,
            *mut c_int,
            *mut c_int,
            *mut c_int,
            *mut c_int,
            *mut c_uint,
        ) -> c_int,
        grab_pointer: unsafe extern "C" fn(
            *mut Display,
            Window,
            c_int,
            c_uint,
            c_int,
            c_int,
            Window,
            c_ulong,
            c_ulong,
        ) -> c_int,
        ungrab_pointer: unsafe extern "C" fn(*mut Display, c_ulong) -> c_int,
        grab_keyboard: unsafe extern "C" fn(
            *mut Display,
            Window,
            c_int,
            c_int,
            c_int,
            c_ulong,
        ) -> c_int,
        ungrab_keyboard: unsafe extern "C" fn(*mut Display, c_ulong) -> c_int,
        keysym_to_keycode: unsafe extern "C" fn(*mut Display, c_ulong) -> c_uchar,
        create_simple_window: unsafe extern "C" fn(
            *mut Display,
            Window,
            c_int,
            c_int,
            c_uint,
            c_uint,
            c_uint,
            c_ulong,
            c_ulong,
        ) -> Window,
        destroy_window: unsafe extern "C" fn(*mut Display, Window) -> c_int,
        set_selection_owner: unsafe extern "C" fn(*mut Display, Atom, Window, c_ulong) -> c_int,
        send_event: unsafe extern "C" fn(*mut Display, Window, c_int, c_long, *mut XEvent) -> c_int,
        change_property: unsafe extern "C" fn(
            *mut Display,
            Window,
            Atom,
            Atom,
            c_int,
            c_int,
            *const c_uchar,
            c_int,
        ) -> c_int,
        get_window_property: unsafe extern "C" fn(
            *mut Display,
            Window,
            Atom,
            c_long,
            c_long,
            c_int,
            Atom,
            *mut Atom,
            *mut c_int,
            *mut c_ulong,
            *mut c_ulong,
            *mut *mut c_uchar,
        ) -> c_int,
        free: unsafe extern "C" fn(*mut c_void) -> c_int,
        pending: unsafe extern "C" fn(*mut Display) -> c_int,
        next_event: unsafe extern "C" fn(*mut Display, *mut XEvent) -> c_int,
        flush: unsafe extern "C" fn(*mut Display) -> c_int,
    }

    impl X11Api {
        fn load() -> Option<&'static Self> {
            static API: std::sync::OnceLock<Option<X11Api>> = std::sync::OnceLock::new();
            // SAFETY: dlopen/dlsym resolve standard libX11 C ABI symbols whose signatures match the field types.
            API.get_or_init(|| unsafe {
                if wayland_active() || std::env::var_os("DISPLAY").is_none() {
                    return None;
                }
                let lib = libc::dlopen(b"libX11.so.6\0".as_ptr().cast(), libc::RTLD_LAZY);
                if lib.is_null() {
                    return None;
                }
                macro_rules! sym {
                    ($name:literal) => {{
                        let ptr = libc::dlsym(lib, concat!($name, "\0").as_ptr().cast());
                        if ptr.is_null() {
                            return None;
                        }
                        std::mem::transmute(ptr)
                    }};
                }
                Some(X11Api {
                    open_display: sym!("XOpenDisplay"),
                    close_display: sym!("XCloseDisplay"),
                    default_root: sym!("XDefaultRootWindow"),
                    intern_atom: sym!("XInternAtom"),
                    query_pointer: sym!("XQueryPointer"),
                    grab_pointer: sym!("XGrabPointer"),
                    ungrab_pointer: sym!("XUngrabPointer"),
                    grab_keyboard: sym!("XGrabKeyboard"),
                    ungrab_keyboard: sym!("XUngrabKeyboard"),
                    keysym_to_keycode: sym!("XKeysymToKeycode"),
                    create_simple_window: sym!("XCreateSimpleWindow"),
                    destroy_window: sym!("XDestroyWindow"),
                    set_selection_owner: sym!("XSetSelectionOwner"),
                    send_event: sym!("XSendEvent"),
                    change_property: sym!("XChangeProperty"),
                    get_window_property: sym!("XGetWindowProperty"),
                    free: sym!("XFree"),
                    pending: sym!("XPending"),
                    next_event: sym!("XNextEvent"),
                    flush: sym!("XFlush"),
                })
            })
            .as_ref()
        }
    }

    #[cfg(not(test))]
    pub(super) fn query_pointer() -> Option<(i32, i32, u32)> {
        let api = X11Api::load()?;
        // SAFETY: opens a private X11 Display connection, queries root pointer into valid stack outputs, and closes it.
        unsafe {
            let display = (api.open_display)(ptr::null());
            if display.is_null() {
                return None;
            }
            let root = (api.default_root)(display);
            let (mut r_ret, mut c_ret) = (0, 0);
            let (mut rx, mut ry, mut wx, mut wy) = (0, 0, 0, 0);
            let mut mask = 0;
            let ok = (api.query_pointer)(
                display,
                root,
                &mut r_ret,
                &mut c_ret,
                &mut rx,
                &mut ry,
                &mut wx,
                &mut wy,
                &mut mask,
            );
            (api.close_display)(display);
            (ok != 0).then_some((rx, ry, mask))
        }
    }

    fn window_pid(api: &X11Api, display: *mut Display, window: Window, net_wm_pid: Atom) -> Option<u32> {
        // SAFETY: display is a valid open X11 Display; returned property buffer is freed with XFree.
        unsafe {
            let mut actual_type: Atom = 0;
            let mut actual_format: c_int = 0;
            let mut nitems: c_ulong = 0;
            let mut bytes_after: c_ulong = 0;
            let mut prop: *mut c_uchar = ptr::null_mut();
            let status = (api.get_window_property)(
                display,
                window,
                net_wm_pid,
                0,
                1,
                0,
                6,
                &mut actual_type,
                &mut actual_format,
                &mut nitems,
                &mut bytes_after,
                &mut prop,
            );
            if status == 0 && !prop.is_null() && nitems >= 1 && actual_format == 32 {
                let pid = *(prop as *const c_ulong) as u32;
                (api.free)(prop.cast());
                return Some(pid);
            }
            if !prop.is_null() {
                (api.free)(prop.cast());
            }
            None
        }
    }

    pub(super) fn foreign_window_at(_point: egui::Pos2) -> bool {
        let Some(api) = X11Api::load() else {
            return false;
        };
        // SAFETY: opens a private X11 Display connection, queries pointer and _NET_WM_PID, and closes it.
        unsafe {
            let display = (api.open_display)(ptr::null());
            if display.is_null() {
                return false;
            }
            let root = (api.default_root)(display);
            let net_wm_pid = (api.intern_atom)(display, b"_NET_WM_PID\0".as_ptr().cast(), 0);
            let (mut r_ret, mut child) = (0, 0);
            let (mut rx, mut ry, mut wx, mut wy) = (0, 0, 0, 0);
            let mut mask = 0;
            let ok = (api.query_pointer)(
                display,
                root,
                &mut r_ret,
                &mut child,
                &mut rx,
                &mut ry,
                &mut wx,
                &mut wy,
                &mut mask,
            );
            let foreign = ok != 0
                && child != 0
                && window_pid(api, display, child, net_wm_pid)
                    .is_some_and(|pid| pid != 0 && pid != std::process::id());
            (api.close_display)(display);
            foreign
        }
    }

    fn find_xdnd_aware(
        api: &X11Api,
        display: *mut Display,
        mut window: Window,
        xdnd_aware: Atom,
    ) -> Option<Window> {
        for _ in 0..8 {
            if window == 0 {
                return None;
            }
            // SAFETY: display is a valid open X11 Display; returned property buffer is freed with XFree.
            unsafe {
                let mut actual_type: Atom = 0;
                let mut actual_format: c_int = 0;
                let mut nitems: c_ulong = 0;
                let mut bytes_after: c_ulong = 0;
                let mut prop: *mut c_uchar = ptr::null_mut();
                let status = (api.get_window_property)(
                    display,
                    window,
                    xdnd_aware,
                    0,
                    1,
                    0,
                    0,
                    &mut actual_type,
                    &mut actual_format,
                    &mut nitems,
                    &mut bytes_after,
                    &mut prop,
                );
                if !prop.is_null() {
                    (api.free)(prop.cast());
                }
                if status == 0 && nitems >= 1 {
                    return Some(window);
                }
                let (mut r_ret, mut child) = (0, 0);
                let (mut rx, mut ry, mut wx, mut wy) = (0, 0, 0, 0);
                let mut mask = 0;
                if (api.query_pointer)(
                    display,
                    window,
                    &mut r_ret,
                    &mut child,
                    &mut rx,
                    &mut ry,
                    &mut wx,
                    &mut wy,
                    &mut mask,
                ) == 0
                    || child == 0
                {
                    return None;
                }
                window = child;
            }
        }
        None
    }

    pub(super) fn run(ready: mpsc::Receiver<PreparedFiles>) -> Result<()> {
        let api = X11Api::load()
            .ok_or_else(|| anyhow::anyhow!(crate::i18n::text("msg.0cdf5355a1cdcac5")))?;

        // SAFETY: opens a dedicated X11 Display for this drag thread, manages grabs/windows/properties, and cleans up before return.
        unsafe {
            let display = (api.open_display)(ptr::null());
            if display.is_null() {
                bail!(crate::i18n::text("msg.0cdf5355a1cdcac5"));
            }
            let root = (api.default_root)(display);
            let source = (api.create_simple_window)(display, root, -100, -100, 1, 1, 0, 0, 0);

            let atom = |name: &[u8]| (api.intern_atom)(display, name.as_ptr().cast(), 0);
            let xdnd_selection = atom(b"XdndSelection\0");
            let xdnd_aware = atom(b"XdndAware\0");
            let xdnd_enter = atom(b"XdndEnter\0");
            let xdnd_position = atom(b"XdndPosition\0");
            let xdnd_status = atom(b"XdndStatus\0");
            let xdnd_drop = atom(b"XdndDrop\0");
            let xdnd_leave = atom(b"XdndLeave\0");
            let xdnd_finished = atom(b"XdndFinished\0");
            let xdnd_action_copy = atom(b"XdndActionCopy\0");
            let mime_uri_list = atom(b"text/uri-list\0");
            let mime_gnome = atom(b"x-special/gnome-copied-files\0");

            (api.set_selection_owner)(display, xdnd_selection, source, CURRENT_TIME);
            (api.flush)(display);

            let mut pointer_grabbed = false;
            let grab_deadline = Instant::now() + Duration::from_millis(200);
            while Instant::now() < grab_deadline {
                if (api.grab_pointer)(
                    display,
                    root,
                    0,
                    BUTTON_RELEASE_MASK | POINTER_MOTION_MASK,
                    GRAB_MODE_ASYNC,
                    GRAB_MODE_ASYNC,
                    0,
                    0,
                    CURRENT_TIME,
                ) == GRAB_SUCCESS
                {
                    pointer_grabbed = true;
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            let keyboard_grabbed = (api.grab_keyboard)(
                display,
                root,
                0,
                GRAB_MODE_ASYNC,
                GRAB_MODE_ASYNC,
                CURRENT_TIME,
            ) == GRAB_SUCCESS;
            let esc_keycode = (api.keysym_to_keycode)(display, XK_ESCAPE) as c_uint;
            (api.flush)(display);

            let send_client = |target: Window, msg_type: Atom, data: [c_long; 5]| {
                let mut ev = XEvent {
                    client: XClientMessageEvent {
                        kind: CLIENT_MESSAGE,
                        serial: 0,
                        send_event: 1,
                        display,
                        window: target,
                        message_type: msg_type,
                        format: 32,
                        data,
                    },
                };
                (api.send_event)(display, target, 0, 0, &mut ev);
                (api.flush)(display);
            };

            let send_enter = |target: Window| {
                send_client(
                    target,
                    xdnd_enter,
                    [
                        source as c_long,
                        (5i64 << 24) as c_long,
                        mime_uri_list as c_long,
                        mime_gnome as c_long,
                        0,
                    ],
                );
            };

            let send_leave = |target: Window| {
                send_client(target, xdnd_leave, [source as c_long, 0, 0, 0, 0]);
            };

            let send_position = |target: Window, pos: (i32, i32)| {
                let coords = (((pos.0 as u32) << 16) | ((pos.1 as u32) & 0xffff)) as c_long;
                send_client(
                    target,
                    xdnd_position,
                    [source as c_long, 0, coords, 0, xdnd_action_copy as c_long],
                );
            };

            let query_target = || -> Option<(Option<u64>, (i32, i32), c_uint)> {
                let (mut r_ret, mut child) = (0, 0);
                let (mut rx, mut ry, mut wx, mut wy) = (0, 0, 0, 0);
                let mut mask = 0;
                if (api.query_pointer)(
                    display,
                    root,
                    &mut r_ret,
                    &mut child,
                    &mut rx,
                    &mut ry,
                    &mut wx,
                    &mut wy,
                    &mut mask,
                ) == 0
                {
                    return None;
                }
                let target = (child != 0)
                    .then(|| find_xdnd_aware(api, display, child, xdnd_aware))
                    .flatten()
                    .map(|w| w as u64);
                Some((target, (rx, ry), mask))
            };

            let mut state = X11DragState::new();
            let mut prepared: Option<PreparedFiles> = None;
            let mut drop_time: c_ulong = CURRENT_TIME;

            'track: loop {
                if prepared.is_none() {
                    match ready.try_recv() {
                        Ok(files) => prepared = Some(files),
                        Err(mpsc::TryRecvError::Empty) => {}
                        Err(mpsc::TryRecvError::Disconnected) => {
                            if let Some(prev) = state.on_staging_disconnected() {
                                send_leave(prev as Window);
                            }
                            break 'track;
                        }
                    }
                }

                let mut saw_motion = false;
                while (api.pending)(display) > 0 {
                    let mut ev: XEvent = std::mem::zeroed();
                    (api.next_event)(display, &mut ev);
                    if ev.kind == KEY_PRESS && esc_keycode != 0 && ev.key.keycode == esc_keycode {
                        if let Some(prev) = state.on_escape() {
                            send_leave(prev as Window);
                        }
                        break 'track;
                    } else if ev.kind == BUTTON_RELEASE {
                        drop_time = ev.button.time;
                        let release_pos = (ev.button.x_root, ev.button.y_root);
                        let release_target = query_target()
                            .map(|(target, _, _)| target)
                            .unwrap_or_else(|| {
                                (ev.button.subwindow != 0)
                                    .then(|| {
                                        find_xdnd_aware(
                                            api,
                                            display,
                                            ev.button.subwindow,
                                            xdnd_aware,
                                        )
                                    })
                                    .flatten()
                                    .map(|w| w as u64)
                            });
                        let (leave, captured) = state.on_button_release(release_target, release_pos);
                        if let Some(prev) = leave {
                            send_leave(prev as Window);
                            if let Some(next) = captured {
                                send_enter(next as Window);
                            }
                        }
                        break 'track;
                    } else if ev.kind == MOTION_NOTIFY {
                        saw_motion = true;
                    } else if ev.kind == CLIENT_MESSAGE && ev.client.message_type == xdnd_status {
                        let sender = ev.client.data[0] as Window as u64;
                        let accepted = (ev.client.data[1] & 1) != 0;
                        state.on_xdnd_status(sender, accepted);
                    }
                }

                if saw_motion || !pointer_grabbed || state.current_target().is_none() {
                    let Some((target, pos, mask)) = query_target() else {
                        if let Some(prev) = state.on_escape() {
                            send_leave(prev as Window);
                        }
                        break 'track;
                    };
                    let (leave, enter) = state.on_motion(target);
                    if let Some(prev) = leave {
                        send_leave(prev as Window);
                    }
                    if let Some(next) = enter {
                        send_enter(next as Window);
                    }
                    if let Some(active) = state.current_target() {
                        send_position(active as Window, pos);
                    }
                    if (mask & (1 << 8)) == 0 {
                        let (leave_rel, captured) = state.on_button_release(target, pos);
                        if let Some(prev) = leave_rel {
                            send_leave(prev as Window);
                            if let Some(next) = captured {
                                send_enter(next as Window);
                            }
                        }
                        break 'track;
                    }
                }

                thread::sleep(Duration::from_millis(16));
            }

            if keyboard_grabbed {
                (api.ungrab_keyboard)(display, CURRENT_TIME);
            }
            if pointer_grabbed {
                (api.ungrab_pointer)(display, CURRENT_TIME);
            }
            (api.flush)(display);

            let Some((drop_target_u64, drop_pos)) = (!state.is_cancelled())
                .then(|| state.captured_drop())
                .flatten()
            else {
                let staging_failed = state.staging_failed();
                (api.destroy_window)(display, source);
                (api.close_display)(display);
                if staging_failed {
                    bail!(crate::i18n::text(ERR_DRAG_STAGING_FAILED));
                }
                return Ok(());
            };
            let target = drop_target_u64 as Window;

            let prepared = match prepared {
                Some(files) => files,
                None => match ready.recv_timeout(Duration::from_secs(1800)) {
                    Ok(files) => files,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        send_leave(target);
                        (api.destroy_window)(display, source);
                        (api.close_display)(display);
                        bail!(crate::i18n::text(ERR_DRAG_STAGING_TIMEOUT));
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        send_leave(target);
                        (api.destroy_window)(display, source);
                        (api.close_display)(display);
                        bail!(crate::i18n::text(ERR_DRAG_STAGING_FAILED));
                    }
                },
            };

            let mut temp_dir = prepared.temporary;
            let uri_list = format_uri_list(&prepared.paths).into_bytes();
            let gnome_list = format_gnome_copied_files(&prepared.paths).into_bytes();

            send_position(target, drop_pos);
            send_client(target, xdnd_drop, [source as c_long, 0, drop_time as c_long, 0, 0]);

            let deadline = Instant::now() + Duration::from_secs(10);
            let mut served = false;
            'wait: while Instant::now() < deadline {
                while (api.pending)(display) > 0 {
                    let mut ev: XEvent = std::mem::zeroed();
                    (api.next_event)(display, &mut ev);
                    if ev.kind == SELECTION_REQUEST {
                        let req = ev.selection_request;
                        let prop = if req.property != 0 {
                            req.property
                        } else {
                            req.target
                        };
                        let payload = if req.target == mime_gnome {
                            Some(gnome_list.as_slice())
                        } else if req.target == mime_uri_list {
                            Some(uri_list.as_slice())
                        } else {
                            None
                        };
                        let reply_prop = if let Some(bytes) = payload {
                            (api.change_property)(
                                display,
                                req.requestor,
                                prop,
                                req.target,
                                8,
                                PROP_MODE_REPLACE,
                                bytes.as_ptr(),
                                bytes.len() as c_int,
                            );
                            served = true;
                            prop
                        } else {
                            0
                        };
                        let mut reply = XEvent {
                            selection_notify: XSelectionEvent {
                                kind: SELECTION_NOTIFY,
                                serial: 0,
                                send_event: 1,
                                display,
                                requestor: req.requestor,
                                selection: req.selection,
                                target: req.target,
                                property: reply_prop,
                                time: req.time,
                            },
                        };
                        (api.send_event)(display, req.requestor, 0, 0, &mut reply);
                        (api.flush)(display);
                    } else if ev.kind == CLIENT_MESSAGE
                        && ev.client.message_type == xdnd_finished
                    {
                        break 'wait;
                    }
                }
                if served && Instant::now() + Duration::from_secs(8) > deadline {
                    thread::sleep(Duration::from_millis(50));
                } else {
                    thread::sleep(Duration::from_millis(20));
                }
            }
            if served {
                if let Some(temp) = temp_dir.take() {
                    static RETAINED_X11_DRAG_DIRS: std::sync::Mutex<
                        Option<std::collections::VecDeque<tempfile::TempDir>>,
                    > = std::sync::Mutex::new(None);
                    let mut guard = RETAINED_X11_DRAG_DIRS
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let queue = guard.get_or_insert_with(std::collections::VecDeque::new);
                    queue.push_back(temp);
                    while queue.len() > 32 {
                        queue.pop_front();
                    }
                }
            }

            (api.destroy_window)(display, source);
            (api.close_display)(display);
        }
        Ok(())
    }
}
