use anyhow::{bail, Result};

#[cfg_attr(not(windows), allow(dead_code))]
pub const INFINITE_TIMEOUT: u32 = 0xFFFF_FFFF;

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComParity {
    None,
    Odd,
    Even,
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComFlowControl {
    None,
    Hardware,
    Software,
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComConfig {
    pub device: String,
    pub baud: u32,
    pub data_bits: u8,
    pub stop_bits: u8,
    pub parity: ComParity,
    pub flow: ComFlowControl,
    pub dtr: bool,
    pub rts: bool,
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModemLines {
    pub cts: bool,
    pub dsr: bool,
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadOutcome {
    Bytes(usize),
    IdleTimeout,
    Closed,
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn format_comm_error_flags(flags: u32) -> Option<String> {
    const CE_RXOVER: u32 = 0x0001;
    const CE_OVERRUN: u32 = 0x0002;
    const CE_RXPARITY: u32 = 0x0004;
    const CE_FRAME: u32 = 0x0008;
    const CE_BREAK: u32 = 0x0010;
    let mut parts = Vec::new();
    if (flags & CE_FRAME) != 0 {
        parts.push("CE_FRAME (baud/framing mismatch)");
    }
    if (flags & (CE_OVERRUN | CE_RXOVER)) != 0 {
        parts.push("CE_OVERRUN/CE_RXOVER (UART buffer overflow)");
    }
    if (flags & CE_RXPARITY) != 0 {
        parts.push("CE_RXPARITY (parity error)");
    }
    if (flags & CE_BREAK) != 0 {
        parts.push("CE_BREAK (line break)");
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(", "))
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn normalize_windows_com_path(device: &str) -> String {
    let trimmed = device.trim();
    if trimmed.len() >= 4
        && (trimmed.as_bytes()[..4].eq_ignore_ascii_case(br"\\.\")
            || trimmed.as_bytes()[..4].eq_ignore_ascii_case(br"\\?\"))
    {
        trimmed.to_owned()
    } else {
        format!(r"\\.\{trimmed}")
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::{
        ffi::OsStr,
        io,
        os::windows::ffi::OsStrExt,
        ptr,
        sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        },
        time::{Duration, Instant},
    };

    pub(super) type Handle = *mut core::ffi::c_void;

    const INVALID_HANDLE_VALUE: Handle = (-1isize) as Handle;
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const OPEN_EXISTING: u32 = 3;
    const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
    const ERROR_IO_PENDING: u32 = 997;
    const ERROR_OPERATION_ABORTED: u32 = 995;
    const ERROR_BROKEN_PIPE: u32 = 109;
    const ERROR_PIPE_NOT_CONNECTED: u32 = 233;
    const WAIT_OBJECT_0: u32 = 0;
    const WAIT_TIMEOUT: u32 = 258;
    const PURGE_TXABORT: u32 = 0x0001;
    const PURGE_RXABORT: u32 = 0x0002;
    const PURGE_TXCLEAR: u32 = 0x0004;
    const PURGE_RXCLEAR: u32 = 0x0008;
    const SETRTS: u32 = 3;
    const CLRRTS: u32 = 4;
    const SETDTR: u32 = 5;
    const CLRDTR: u32 = 6;
    const MS_CTS_ON: u32 = 0x0010;
    const MS_DSR_ON: u32 = 0x0020;
    const NOPARITY: u8 = 0;
    const ODDPARITY: u8 = 1;
    const EVENPARITY: u8 = 2;
    const ONESTOPBIT: u8 = 0;
    const TWOSTOPBITS: u8 = 2;
    const DCB_BINARY: u32 = 0x0000_0001;
    const DCB_PARITY: u32 = 0x0000_0002;
    const DCB_OUTX_CTS_FLOW: u32 = 0x0000_0004;
    const DCB_DTR_CONTROL_ENABLE: u32 = 0x0000_0010;
    const DCB_OUTX: u32 = 0x0000_0100;
    const DCB_INX: u32 = 0x0000_0200;
    const DCB_RTS_CONTROL_ENABLE: u32 = 0x0000_1000;
    const DCB_RTS_CONTROL_HANDSHAKE: u32 = 0x0000_2000;
    const COM_IDLE_READ_TIMEOUT_MS: u32 = 60_000;
    const WRITE_STOP_POLL_MS: u32 = 25;
    const CANCEL_WAIT_TIMEOUT_MS: u32 = 600;

    #[repr(C)]
    struct CommStat {
        flags: u32,
        cb_in_que: u32,
        cb_out_que: u32,
    }

    #[repr(C)]
    struct Overlapped {
        internal: usize,
        internal_high: usize,
        offset: u32,
        offset_high: u32,
        h_event: Handle,
    }

    impl Overlapped {
        fn with_event(h_event: Handle) -> Self {
            Self {
                internal: 0,
                internal_high: 0,
                offset: 0,
                offset_high: 0,
                h_event,
            }
        }
    }

    #[repr(C)]
    struct Dcb {
        dcb_length: u32,
        baud_rate: u32,
        flags: u32,
        w_reserved: u16,
        xon_lim: u16,
        xoff_lim: u16,
        byte_size: u8,
        parity: u8,
        stop_bits: u8,
        xon_char: u8,
        xoff_char: u8,
        error_char: u8,
        eof_char: u8,
        evt_char: u8,
        w_reserved1: u16,
    }

    #[repr(C)]
    struct CommTimeouts {
        read_interval_timeout: u32,
        read_total_timeout_multiplier: u32,
        read_total_timeout_constant: u32,
        write_total_timeout_multiplier: u32,
        write_total_timeout_constant: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateFileW(
            file_name: *const u16,
            desired_access: u32,
            share_mode: u32,
            security_attributes: *mut core::ffi::c_void,
            creation_disposition: u32,
            flags_and_attributes: u32,
            template_file: Handle,
        ) -> Handle;
        fn CreateEventW(
            event_attributes: *mut core::ffi::c_void,
            manual_reset: i32,
            initial_state: i32,
            name: *const u16,
        ) -> Handle;
        fn SetEvent(h_event: Handle) -> i32;
        fn ResetEvent(h_event: Handle) -> i32;
        fn WaitForSingleObject(handle: Handle, milliseconds: u32) -> u32;
        fn WaitForMultipleObjects(
            count: u32,
            handles: *const Handle,
            wait_all: i32,
            milliseconds: u32,
        ) -> u32;
        fn ClearCommError(file: Handle, errors: *mut u32, stat: *mut CommStat) -> i32;
        fn ReadFile(
            file: Handle,
            buffer: *mut u8,
            bytes_to_read: u32,
            bytes_read: *mut u32,
            overlapped: *mut Overlapped,
        ) -> i32;
        fn WriteFile(
            file: Handle,
            buffer: *const u8,
            bytes_to_write: u32,
            bytes_written: *mut u32,
            overlapped: *mut Overlapped,
        ) -> i32;
        fn GetOverlappedResult(
            file: Handle,
            overlapped: *const Overlapped,
            bytes_transferred: *mut u32,
            wait: i32,
        ) -> i32;
        fn CancelIoEx(file: Handle, overlapped: *const Overlapped) -> i32;
        fn CloseHandle(object: Handle) -> i32;
        fn GetLastError() -> u32;
        fn GetCommState(file: Handle, dcb: *mut Dcb) -> i32;
        fn SetCommState(file: Handle, dcb: *const Dcb) -> i32;
        fn SetCommTimeouts(file: Handle, timeouts: *const CommTimeouts) -> i32;
        fn PurgeComm(file: Handle, flags: u32) -> i32;
        fn EscapeCommFunction(file: Handle, func: u32) -> i32;
        fn SetCommBreak(file: Handle) -> i32;
        fn ClearCommBreak(file: Handle) -> i32;
        fn GetCommModemStatus(file: Handle, modem_stat: *mut u32) -> i32;
    }

    fn encode_wide_null(text: &str) -> Vec<u16> {
        OsStr::new(text)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn create_manual_reset_event() -> io::Result<Handle> {
        let handle = unsafe { CreateEventW(ptr::null_mut(), 1, 0, ptr::null()) };
        if handle.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(handle)
        }
    }

    struct OwnedEvent(Handle);

    unsafe impl Send for OwnedEvent {}

    impl OwnedEvent {
        fn new_manual_reset() -> io::Result<Self> {
            Ok(Self(create_manual_reset_event()?))
        }

        fn raw(&self) -> Handle {
            self.0
        }
    }

    impl Drop for OwnedEvent {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    pub(super) struct SharedHandle {
        raw: Handle,
        close_event: Handle,
        closed: AtomicBool,
    }

    unsafe impl Send for SharedHandle {}
    unsafe impl Sync for SharedHandle {}

    impl SharedHandle {
        pub(super) unsafe fn from_raw(raw: Handle) -> io::Result<Arc<Self>> {
            if raw.is_null() || raw == INVALID_HANDLE_VALUE {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid overlapped handle",
                ));
            }
            let close_event = match create_manual_reset_event() {
                Ok(ev) => ev,
                Err(error) => {
                    let _ = CloseHandle(raw);
                    return Err(error);
                }
            };
            Ok(Arc::new(Self {
                raw,
                close_event,
                closed: AtomicBool::new(false),
            }))
        }

        pub(super) fn is_closed(&self) -> bool {
            self.closed.load(Ordering::Acquire)
        }

        pub(super) fn close(&self) {
            if !self.closed.swap(true, Ordering::AcqRel) {
                unsafe {
                    let _ = SetEvent(self.close_event);
                    let _ = CancelIoEx(self.raw, ptr::null());
                }
            }
        }
    }

    impl Drop for SharedHandle {
        fn drop(&mut self) {
            self.close();
            unsafe {
                if !self.close_event.is_null() {
                    let _ = CloseHandle(self.close_event);
                }
                if !self.raw.is_null() && self.raw != INVALID_HANDLE_VALUE {
                    let _ = CloseHandle(self.raw);
                }
            }
        }
    }

    pub struct OverlappedCloseHandle {
        shared: Arc<SharedHandle>,
    }

    impl Clone for OverlappedCloseHandle {
        fn clone(&self) -> Self {
            Self {
                shared: Arc::clone(&self.shared),
            }
        }
    }

    impl OverlappedCloseHandle {
        pub fn close(&self) {
            self.shared.close();
        }

        pub fn is_closed(&self) -> bool {
            self.shared.is_closed()
        }
    }

    pub struct OverlappedReader {
        shared: Arc<SharedHandle>,
        read_event: OwnedEvent,
    }

    fn cancel_overlapped_bounded(
        handle: Handle,
        event: Handle,
        overlapped: Box<Overlapped>,
    ) -> (bool, u32) {
        let mut transferred = 0u32;
        // SAFETY: `overlapped` is heap-boxed and pinned in memory until either the kernel signals `event` or we intentionally leak it on timeout.
        let wait = unsafe {
            let _ = CancelIoEx(handle, &*overlapped);
            WaitForSingleObject(event, CANCEL_WAIT_TIMEOUT_MS)
        };
        if wait == WAIT_OBJECT_0 {
            // SAFETY: `event` is signaled so the IRP has completed; non-blocking `bWait = 0` reads the result without hanging.
            let completed = unsafe { GetOverlappedResult(handle, &*overlapped, &mut transferred, 0) };
            drop(overlapped);
            (completed != 0, transferred)
        } else {
            let _leaked = Box::into_raw(overlapped);
            (false, 0)
        }
    }

    fn query_clear_comm_error(handle: Handle) -> io::Result<Option<String>> {
        let mut errors = 0u32;
        let mut stat = CommStat {
            flags: 0,
            cb_in_que: 0,
            cb_out_que: 0,
        };
        // SAFETY: `handle` is an open COM handle; `errors` and `stat` are valid writable out-parameters.
        if unsafe { ClearCommError(handle, &mut errors, &mut stat) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(format_comm_error_flags(errors))
    }

    impl OverlappedReader {
        pub fn clear_comm_error(&self) -> io::Result<Option<String>> {
            query_clear_comm_error(self.shared.raw)
        }

        pub fn read_chunk(&mut self, buf: &mut [u8], timeout_ms: u32) -> io::Result<ReadOutcome> {
            if buf.is_empty() {
                return Ok(ReadOutcome::Bytes(0));
            }
            if self.shared.is_closed() {
                return Ok(ReadOutcome::Closed);
            }
            // SAFETY: `read_event` is a valid manual-reset event owned by `self`.
            unsafe {
                if ResetEvent(self.read_event.raw()) == 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            let mut overlapped = Box::new(Overlapped::with_event(self.read_event.raw()));
            let mut immediate = 0u32;
            let req_len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
            // SAFETY: `self.shared.raw` is a valid overlapped handle, `buf` is writable for `req_len` bytes, and `overlapped` is heap-boxed.
            let ok = unsafe {
                ReadFile(
                    self.shared.raw,
                    buf.as_mut_ptr(),
                    req_len,
                    &mut immediate,
                    &mut *overlapped,
                )
            };
            if ok != 0 {
                let mut transferred = immediate;
                // SAFETY: `ReadFile` completed synchronously; `GetOverlappedResult` retrieves the final byte count.
                let res = unsafe {
                    GetOverlappedResult(self.shared.raw, &*overlapped, &mut transferred, 0)
                };
                if res == 0 {
                    return Self::classify_read_error(&self.shared, unsafe { GetLastError() });
                }
                return Ok(if transferred == 0 {
                    if self.shared.is_closed() {
                        ReadOutcome::Closed
                    } else {
                        ReadOutcome::IdleTimeout
                    }
                } else {
                    ReadOutcome::Bytes(transferred as usize)
                });
            }
            let err = unsafe { GetLastError() };
            if err != ERROR_IO_PENDING {
                return Self::classify_read_error(&self.shared, err);
            }
            let handles = [self.read_event.raw(), self.shared.close_event];
            // SAFETY: Both handles in `handles` are valid live Win32 event handles.
            let wait = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, timeout_ms) };
            match wait {
                WAIT_OBJECT_0 => {
                    let mut transferred = 0u32;
                    // SAFETY: `read_event` is signaled, so `overlapped` has completed.
                    let res = unsafe {
                        GetOverlappedResult(self.shared.raw, &*overlapped, &mut transferred, 0)
                    };
                    if res == 0 {
                        return Self::classify_read_error(&self.shared, unsafe { GetLastError() });
                    }
                    Ok(if transferred == 0 {
                        if self.shared.is_closed() {
                            ReadOutcome::Closed
                        } else {
                            ReadOutcome::IdleTimeout
                        }
                    } else {
                        ReadOutcome::Bytes(transferred as usize)
                    })
                }
                w if w == WAIT_OBJECT_0 + 1 => {
                    let _ = cancel_overlapped_bounded(
                        self.shared.raw,
                        self.read_event.raw(),
                        overlapped,
                    );
                    Ok(ReadOutcome::Closed)
                }
                WAIT_TIMEOUT => {
                    let (completed, transferred) = cancel_overlapped_bounded(
                        self.shared.raw,
                        self.read_event.raw(),
                        overlapped,
                    );
                    if completed && transferred > 0 {
                        Ok(ReadOutcome::Bytes(transferred as usize))
                    } else if self.shared.is_closed() {
                        Ok(ReadOutcome::Closed)
                    } else {
                        Ok(ReadOutcome::IdleTimeout)
                    }
                }
                _ => {
                    let wait_err = io::Error::last_os_error();
                    let _ = cancel_overlapped_bounded(
                        self.shared.raw,
                        self.read_event.raw(),
                        overlapped,
                    );
                    Err(wait_err)
                }
            }
        }

        fn classify_read_error(shared: &SharedHandle, code: u32) -> io::Result<ReadOutcome> {
            match code {
                ERROR_BROKEN_PIPE | ERROR_PIPE_NOT_CONNECTED => Ok(ReadOutcome::Closed),
                ERROR_OPERATION_ABORTED if shared.is_closed() => Ok(ReadOutcome::Closed),
                other => Err(io::Error::from_raw_os_error(other as i32)),
            }
        }
    }

    pub struct OverlappedWriter {
        shared: Arc<SharedHandle>,
        write_event: OwnedEvent,
    }

    impl OverlappedWriter {
        

        fn write_chunk_inner(
            &mut self,
            data: &[u8],
            timeout_ms: u32,
            stop: Option<&AtomicBool>,
        ) -> io::Result<usize> {
            if data.is_empty() {
                return Ok(0);
            }
            if stop.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                self.shared.close();
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "overlapped write cancelled on stop",
                ));
            }
            if self.shared.is_closed() {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "overlapped port closed",
                ));
            }
            unsafe {
                if ResetEvent(self.write_event.raw()) == 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            let mut overlapped = Box::new(Overlapped::with_event(self.write_event.raw()));
            let mut immediate = 0u32;
            let req_len = u32::try_from(data.len()).unwrap_or(u32::MAX);
            // SAFETY: `self.shared.raw` is a valid overlapped handle, `data` is readable for `req_len` bytes, and `overlapped` is heap-boxed.
            let ok = unsafe {
                WriteFile(
                    self.shared.raw,
                    data.as_ptr(),
                    req_len,
                    &mut immediate,
                    &mut *overlapped,
                )
            };
            if ok != 0 {
                let mut transferred = immediate;
                // SAFETY: `WriteFile` completed synchronously.
                let res = unsafe {
                    GetOverlappedResult(self.shared.raw, &*overlapped, &mut transferred, 0)
                };
                if res == 0 {
                    return Err(io::Error::last_os_error());
                }
                return Ok(transferred as usize);
            }
            let err = unsafe { GetLastError() };
            if err != ERROR_IO_PENDING {
                return Err(io::Error::from_raw_os_error(err as i32));
            }
            let handles = [self.write_event.raw(), self.shared.close_event];
            let started = Instant::now();
            let deadline = (timeout_ms != INFINITE_TIMEOUT)
                .then(|| Duration::from_millis(u64::from(timeout_ms)));
            loop {
                if stop.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                    self.shared.close();
                    let _ = cancel_overlapped_bounded(
                        self.shared.raw,
                        self.write_event.raw(),
                        overlapped,
                    );
                    return Err(io::Error::new(
                        io::ErrorKind::BrokenPipe,
                        "overlapped write cancelled on stop",
                    ));
                }
                let slice_ms = if stop.is_some() {
                    if let Some(total) = deadline {
                        let elapsed = started.elapsed();
                        if elapsed >= total {
                            let (completed, transferred) = cancel_overlapped_bounded(
                                self.shared.raw,
                                self.write_event.raw(),
                                overlapped,
                            );
                            return if completed && transferred > 0 {
                                Ok(transferred as usize)
                            } else {
                                Err(io::Error::new(
                                    io::ErrorKind::TimedOut,
                                    "overlapped write timed out",
                                ))
                            };
                        }
                        let rem = total
                            .saturating_sub(elapsed)
                            .as_millis()
                            .min(u128::from(WRITE_STOP_POLL_MS))
                            as u32;
                        rem.max(1)
                    } else {
                        WRITE_STOP_POLL_MS
                    }
                } else {
                    timeout_ms
                };
                // SAFETY: Both handles in `handles` are valid live Win32 event handles.
                let wait = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, slice_ms) };
                match wait {
                    WAIT_OBJECT_0 => {
                        let mut transferred = 0u32;
                        // SAFETY: `write_event` is signaled so `overlapped` has completed.
                        let res = unsafe {
                            GetOverlappedResult(self.shared.raw, &*overlapped, &mut transferred, 0)
                        };
                        if res == 0 {
                            return Err(io::Error::last_os_error());
                        }
                        return Ok(transferred as usize);
                    }
                    w if w == WAIT_OBJECT_0 + 1 => {
                        let _ = cancel_overlapped_bounded(
                            self.shared.raw,
                            self.write_event.raw(),
                            overlapped,
                        );
                        return Err(io::Error::new(
                            io::ErrorKind::BrokenPipe,
                            "overlapped write cancelled on close",
                        ));
                    }
                    WAIT_TIMEOUT => {
                        if stop.is_some() {
                            continue;
                        }
                        let (completed, transferred) = cancel_overlapped_bounded(
                            self.shared.raw,
                            self.write_event.raw(),
                            overlapped,
                        );
                        return if completed && transferred > 0 {
                            Ok(transferred as usize)
                        } else {
                            Err(io::Error::new(
                                io::ErrorKind::TimedOut,
                                "overlapped write timed out",
                            ))
                        };
                    }
                    _ => {
                        let wait_err = io::Error::last_os_error();
                        let _ = cancel_overlapped_bounded(
                            self.shared.raw,
                            self.write_event.raw(),
                            overlapped,
                        );
                        return Err(wait_err);
                    }
                }
            }
        }

        

        pub fn write_all_cancellable(
            &mut self,
            data: &[u8],
            timeout_ms: u32,
            stop: &AtomicBool,
        ) -> io::Result<()> {
            self.write_all_inner(data, timeout_ms, Some(stop))
        }

        fn write_all_inner(
            &mut self,
            mut data: &[u8],
            timeout_ms: u32,
            stop: Option<&AtomicBool>,
        ) -> io::Result<()> {
            while !data.is_empty() {
                let written = self.write_chunk_inner(data, timeout_ms, stop)?;
                if written == 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "overlapped write returned zero bytes",
                    ));
                }
                data = &data[written..];
            }
            Ok(())
        }

        pub fn set_break(&self) -> Result<()> {
            if unsafe { SetCommBreak(self.shared.raw) } == 0 {
                return Err(io::Error::last_os_error().into());
            }
            Ok(())
        }

        pub fn clear_break(&self) -> Result<()> {
            if unsafe { ClearCommBreak(self.shared.raw) } == 0 {
                return Err(io::Error::last_os_error().into());
            }
            Ok(())
        }

        pub fn set_dtr(&self, high: bool) -> Result<()> {
            let func = if high { SETDTR } else { CLRDTR };
            if unsafe { EscapeCommFunction(self.shared.raw, func) } == 0 {
                return Err(io::Error::last_os_error().into());
            }
            Ok(())
        }

        pub fn set_rts(&self, high: bool) -> Result<()> {
            let func = if high { SETRTS } else { CLRRTS };
            if unsafe { EscapeCommFunction(self.shared.raw, func) } == 0 {
                return Err(io::Error::last_os_error().into());
            }
            Ok(())
        }

        pub fn modem_lines(&self) -> io::Result<ModemLines> {
            let mut status = 0u32;
            if unsafe { GetCommModemStatus(self.shared.raw, &mut status) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(ModemLines {
                cts: (status & MS_CTS_ON) != 0,
                dsr: (status & MS_DSR_ON) != 0,
            })
        }
    }

    pub struct OverlappedComPort {
        shared: Arc<SharedHandle>,
    }

    impl OverlappedComPort {
        pub fn open(config: &ComConfig) -> Result<Self> {
            if !(50..=4_000_000).contains(&config.baud) {
                bail!(crate::i18n::text("msg.97946426c0dcfe96"));
            }
            let path = normalize_windows_com_path(&config.device);
            let wide = encode_wide_null(&path);
            let raw = unsafe {
                CreateFileW(
                    wide.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    ptr::null_mut(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED,
                    ptr::null_mut(),
                )
            };
            if raw == INVALID_HANDLE_VALUE || raw.is_null() {
                return Err(io::Error::last_os_error().into());
            }
            let shared = unsafe { SharedHandle::from_raw(raw) }?;
            configure_com_handle(shared.raw, config)?;
            Ok(Self { shared })
        }

        

        pub fn split(
            self,
        ) -> io::Result<(OverlappedReader, OverlappedWriter, OverlappedCloseHandle)> {
            let read_event = OwnedEvent::new_manual_reset()?;
            let write_event = OwnedEvent::new_manual_reset()?;
            let reader = OverlappedReader {
                shared: Arc::clone(&self.shared),
                read_event,
            };
            let writer = OverlappedWriter {
                shared: Arc::clone(&self.shared),
                write_event,
            };
            let closer = OverlappedCloseHandle {
                shared: self.shared,
            };
            Ok((reader, writer, closer))
        }
    }

    fn configure_com_handle(handle: Handle, config: &ComConfig) -> Result<()> {
        let mut dcb: Dcb = unsafe { std::mem::zeroed() };
        dcb.dcb_length = std::mem::size_of::<Dcb>() as u32;
        if unsafe { GetCommState(handle, &mut dcb) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        dcb.baud_rate = config.baud;
        dcb.byte_size = config.data_bits;
        dcb.parity = match config.parity {
            ComParity::None => NOPARITY,
            ComParity::Odd => ODDPARITY,
            ComParity::Even => EVENPARITY,
        };
        dcb.stop_bits = if config.stop_bits == 2 {
            TWOSTOPBITS
        } else {
            ONESTOPBIT
        };
        let mut flags = DCB_BINARY;
        if config.parity != ComParity::None {
            flags |= DCB_PARITY;
        }
        if config.dtr {
            flags |= DCB_DTR_CONTROL_ENABLE;
        }
        match config.flow {
            ComFlowControl::None => {
                if config.rts {
                    flags |= DCB_RTS_CONTROL_ENABLE;
                }
            }
            ComFlowControl::Hardware => {
                flags |= DCB_OUTX_CTS_FLOW | DCB_RTS_CONTROL_HANDSHAKE;
            }
            ComFlowControl::Software => {
                flags |= DCB_OUTX | DCB_INX;
                if config.rts {
                    flags |= DCB_RTS_CONTROL_ENABLE;
                }
            }
        }
        dcb.flags = flags;
        dcb.xon_char = 0x11;
        dcb.xoff_char = 0x13;
        if unsafe { SetCommState(handle, &dcb) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let timeouts = CommTimeouts {
            read_interval_timeout: u32::MAX,
            read_total_timeout_multiplier: u32::MAX,
            read_total_timeout_constant: COM_IDLE_READ_TIMEOUT_MS,
            write_total_timeout_multiplier: 0,
            write_total_timeout_constant: 0,
        };
        if unsafe { SetCommTimeouts(handle, &timeouts) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        unsafe {
            let _ = PurgeComm(
                handle,
                PURGE_RXABORT | PURGE_TXABORT | PURGE_RXCLEAR | PURGE_TXCLEAR,
            );
        }
        Ok(())
    }

    pub fn is_fatal_os_error(error: &io::Error) -> bool {
        matches!(
            error.raw_os_error(),
            Some(2 | 5 | 22 | 31 | 109 | 233 | 995 | 1167)
        ) || matches!(
            error.kind(),
            io::ErrorKind::NotFound
                | io::ErrorKind::BrokenPipe
                | io::ErrorKind::ConnectionReset
                | io::ErrorKind::ConnectionAborted
                | io::ErrorKind::UnexpectedEof
        )
    }

    
}

#[cfg(not(windows))]
#[allow(dead_code)]
mod imp {
    use super::*;

    pub struct OverlappedComPort;
    pub struct OverlappedReader;
    pub struct OverlappedWriter;
    #[derive(Clone)]
    pub struct OverlappedCloseHandle;

    fn unsupported_msg() -> &'static str {
        crate::i18n::text("msg.013a8454eebeec75")
    }

    impl OverlappedComPort {
        pub fn open(_config: &ComConfig) -> Result<Self> {
            bail!("{}", unsupported_msg())
        }

        pub fn split(
            self,
        ) -> std::io::Result<(OverlappedReader, OverlappedWriter, OverlappedCloseHandle)> {
            Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                unsupported_msg(),
            ))
        }
    }

    impl OverlappedReader {
        pub fn read_chunk(
            &mut self,
            _buf: &mut [u8],
            _timeout_ms: u32,
        ) -> std::io::Result<ReadOutcome> {
            Ok(ReadOutcome::Closed)
        }
    }

    impl OverlappedWriter {
        pub fn write_chunk(&mut self, _data: &[u8], _timeout_ms: u32) -> std::io::Result<usize> {
            Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                unsupported_msg(),
            ))
        }

        pub fn write_all(&mut self, _data: &[u8], _timeout_ms: u32) -> std::io::Result<()> {
            Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                unsupported_msg(),
            ))
        }

        pub fn write_all_cancellable(
            &mut self,
            _data: &[u8],
            _timeout_ms: u32,
            _stop: &std::sync::atomic::AtomicBool,
        ) -> std::io::Result<()> {
            Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                unsupported_msg(),
            ))
        }

        pub fn set_break(&self) -> Result<()> {
            bail!("{}", unsupported_msg())
        }

        pub fn clear_break(&self) -> Result<()> {
            bail!("{}", unsupported_msg())
        }

        pub fn set_dtr(&self, _high: bool) -> Result<()> {
            bail!("{}", unsupported_msg())
        }

        pub fn set_rts(&self, _high: bool) -> Result<()> {
            bail!("{}", unsupported_msg())
        }

        pub fn modem_lines(&self) -> std::io::Result<ModemLines> {
            Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                unsupported_msg(),
            ))
        }
    }

    impl OverlappedCloseHandle {
        pub fn close(&self) {}
        pub fn is_closed(&self) -> bool {
            true
        }
    }

    pub fn is_fatal_os_error(_error: &std::io::Error) -> bool {
        false
    }
}

#[allow(unused_imports)]
pub use imp::{
    is_fatal_os_error, OverlappedCloseHandle, OverlappedComPort, OverlappedReader,
    OverlappedWriter,
};




