use std::net::TcpStream;

pub const DEFAULT_KEEPALIVE_SECS: u16 = 15;
pub const KEEPALIVE_MIN_SECS: u16 = 5;
pub const KEEPALIVE_MAX_SECS: u16 = 30;
pub const KEEPALIVE_INTERVAL_SECS: u16 = 5;
pub const KEEPALIVE_PROBE_COUNT: i32 = 3;
pub const DEFAULT_TCP_MAXRT_SECS: u32 = 25;
pub const DEFAULT_TCP_USER_TIMEOUT_MS: i32 = 25_000;

pub fn configure_persistent_socket(stream: &TcpStream, keepalive_secs: u16) -> std::io::Result<()> {
    stream.set_nodelay(true)?;
    if keepalive_secs == 0 {
        return Ok(());
    }
    configure_os_keepalive(stream, keepalive_secs)
}

#[cfg(windows)]
fn configure_os_keepalive(stream: &TcpStream, keepalive_secs: u16) -> std::io::Result<()> {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawSocket;

    type Socket = usize;
    const SIO_KEEPALIVE_VALS: u32 = 0x9800_0004;
    const IPPROTO_TCP: i32 = 6;
    const TCP_MAXRT: i32 = 5;

    #[repr(C)]
    struct TcpKeepalive {
        onoff: u32,
        keepalivetime: u32,
        keepaliveinterval: u32,
    }

    #[link(name = "ws2_32")]
    extern "system" {
        fn WSAIoctl(
            s: Socket,
            dw_io_control_code: u32,
            lpv_in_buffer: *const c_void,
            cb_in_buffer: u32,
            lpv_out_buffer: *mut c_void,
            cb_out_buffer: u32,
            lpcb_bytes_returned: *mut u32,
            lp_overlapped: *mut c_void,
            lp_completion_routine: *const c_void,
        ) -> i32;

        fn setsockopt(
            s: Socket,
            level: i32,
            optname: i32,
            optval: *const u8,
            optlen: i32,
        ) -> i32;
    }

    let idle_ms = u32::from(keepalive_secs.clamp(KEEPALIVE_MIN_SECS, KEEPALIVE_MAX_SECS))
        .saturating_mul(1_000);
    let interval_ms = u32::from(KEEPALIVE_INTERVAL_SECS).saturating_mul(1_000);
    let settings = TcpKeepalive {
        onoff: 1,
        keepalivetime: idle_ms,
        keepaliveinterval: interval_ms,
    };
    let mut returned: u32 = 0;
    let sock = stream.as_raw_socket() as Socket;
    // SAFETY: `stream` owns a live WinSock socket for the duration of this call; `settings` is a valid `#[repr(C)]` `TcpKeepalive` with exact byte size and `returned` is a writable `u32`.
    let rc = unsafe {
        WSAIoctl(
            sock,
            SIO_KEEPALIVE_VALS,
            (&settings as *const TcpKeepalive).cast::<c_void>(),
            std::mem::size_of::<TcpKeepalive>() as u32,
            std::ptr::null_mut(),
            0,
            &mut returned,
            std::ptr::null_mut(),
            std::ptr::null(),
        )
    };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let max_rt_secs: u32 = DEFAULT_TCP_MAXRT_SECS;
    // SAFETY: `sock` is a live WinSock socket owned by `stream` and `max_rt_secs` is a valid 4-byte `u32` buffer for `TCP_MAXRT`.
    let _ = unsafe {
        setsockopt(
            sock,
            IPPROTO_TCP,
            TCP_MAXRT,
            (&max_rt_secs as *const u32).cast::<u8>(),
            std::mem::size_of::<u32>() as i32,
        )
    };
    Ok(())
}

#[cfg(unix)]
fn configure_os_keepalive(stream: &TcpStream, keepalive_secs: u16) -> std::io::Result<()> {
    use std::os::unix::io::AsRawFd;

    let fd = stream.as_raw_fd();
    let enable: libc::c_int = 1;
    // SAFETY: `fd` is a valid open socket owned by `stream` and `enable` is a valid `libc::c_int`.
    let rc = unsafe {
        libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_KEEPALIVE,
            (&enable as *const libc::c_int).cast(),
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        )
    };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let idle: libc::c_int = i32::from(keepalive_secs.clamp(KEEPALIVE_MIN_SECS, KEEPALIVE_MAX_SECS));
    let interval: libc::c_int = i32::from(KEEPALIVE_INTERVAL_SECS);
    let count: libc::c_int = KEEPALIVE_PROBE_COUNT;

    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let user_timeout: libc::c_int = DEFAULT_TCP_USER_TIMEOUT_MS;
        // SAFETY: `fd` is a valid open TCP socket owned by `stream` and each option argument is a valid `libc::c_int` of exact size.
        unsafe {
            let _ = libc::setsockopt(
                fd,
                libc::IPPROTO_TCP,
                libc::TCP_KEEPIDLE,
                (&idle as *const libc::c_int).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
            let _ = libc::setsockopt(
                fd,
                libc::IPPROTO_TCP,
                libc::TCP_KEEPINTVL,
                (&interval as *const libc::c_int).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
            let _ = libc::setsockopt(
                fd,
                libc::IPPROTO_TCP,
                libc::TCP_KEEPCNT,
                (&count as *const libc::c_int).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
            let _ = libc::setsockopt(
                fd,
                libc::IPPROTO_TCP,
                libc::TCP_USER_TIMEOUT,
                (&user_timeout as *const libc::c_int).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
        }
    }

    #[cfg(target_os = "macos")]
    {
        // SAFETY: `fd` is a valid open TCP socket owned by `stream` and each option argument is a valid `libc::c_int` of exact size.
        unsafe {
            let _ = libc::setsockopt(
                fd,
                libc::IPPROTO_TCP,
                libc::TCP_KEEPALIVE,
                (&idle as *const libc::c_int).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
            let _ = libc::setsockopt(
                fd,
                libc::IPPROTO_TCP,
                libc::TCP_KEEPINTVL,
                (&interval as *const libc::c_int).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
            let _ = libc::setsockopt(
                fd,
                libc::IPPROTO_TCP,
                libc::TCP_KEEPCNT,
                (&count as *const libc::c_int).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
        }
    }

    #[cfg(target_os = "freebsd")]
    {
        // SAFETY: `fd` is a valid open TCP socket owned by `stream` and each option argument is a valid `libc::c_int` of exact size.
        unsafe {
            let _ = libc::setsockopt(
                fd,
                libc::IPPROTO_TCP,
                libc::TCP_KEEPIDLE,
                (&idle as *const libc::c_int).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
            let _ = libc::setsockopt(
                fd,
                libc::IPPROTO_TCP,
                libc::TCP_KEEPINTVL,
                (&interval as *const libc::c_int).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
            let _ = libc::setsockopt(
                fd,
                libc::IPPROTO_TCP,
                libc::TCP_KEEPCNT,
                (&count as *const libc::c_int).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
        }
    }

    let _ = (idle, interval, count);
    Ok(())
}

#[cfg(not(any(windows, unix)))]
fn configure_os_keepalive(_stream: &TcpStream, _keepalive_secs: u16) -> std::io::Result<()> {
    Ok(())
}


