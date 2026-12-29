use anyhow::Result;
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    sync::mpsc::{self, RecvTimeoutError, SyncSender},
    thread::{self, JoinHandle},
    time::Duration,
};


pub const DEBOUNCE_WINDOW: Duration = Duration::from_millis(300);



pub fn is_ipv6_link_local(ip: Ipv6Addr) -> bool {
    (ip.segments()[0] & 0xffc0) == 0xfe80
}

pub fn is_ignored_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_link_local() || v4.is_unspecified(),
        IpAddr::V6(v6) => v6.is_loopback() || v6.is_unspecified() || is_ipv6_link_local(v6),
    }
}

pub fn should_notify_ip(ip: IpAddr) -> bool {
    !is_ignored_ip(ip)
}







fn spawn_debounce_worker(
    raw_rx: mpsc::Receiver<()>,
    on_change: SyncSender<()>,
    window: Duration,
) -> Result<JoinHandle<()>> {
    thread::Builder::new()
        .name("quasar-netwatch-debounce".into())
        .spawn(move || {
            loop {
                if raw_rx.recv().is_err() {
                    return;
                }
                loop {
                    match raw_rx.recv_timeout(window) {
                        Ok(()) => continue,
                        Err(RecvTimeoutError::Timeout) => {
                            let _ = on_change.try_send(());
                            break;
                        }
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
            }
        })
        .map_err(Into::into)
}

#[cfg(windows)]
mod platform {
    use super::*;
    use anyhow::bail;
    use std::ffi::c_void;
    use std::sync::Mutex;

    const AF_UNSPEC: u16 = 0;
    const AF_INET: u16 = 2;
    const AF_INET6: u16 = 23;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct SockAddrInetBytes {
        bytes: [u8; 28],
    }

    type UnicastIpAddressChangeCallback = unsafe extern "system" fn(
        caller_context: *mut c_void,
        row: *const SockAddrInetBytes,
        notification_type: u32,
    );

    type IpForwardChangeCallback = unsafe extern "system" fn(
        caller_context: *mut c_void,
        row: *const c_void,
        notification_type: u32,
    );

    #[link(name = "iphlpapi")]
    extern "system" {
        fn NotifyUnicastIpAddressChange(
            family: u16,
            callback: UnicastIpAddressChangeCallback,
            caller_context: *mut c_void,
            initial_notification: u8,
            notification_handle: *mut *mut c_void,
        ) -> u32;

        fn NotifyRouteChange2(
            family: u16,
            callback: IpForwardChangeCallback,
            caller_context: *mut c_void,
            initial_notification: u8,
            notification_handle: *mut *mut c_void,
        ) -> u32;

        fn CancelMibChangeNotify2(notification_handle: *mut c_void) -> u32;
    }

    fn parse_sockaddr_inet(raw: &[u8; 28]) -> Option<IpAddr> {
        let family = u16::from_ne_bytes([raw[0], raw[1]]);
        match family {
            AF_INET => Some(IpAddr::V4(Ipv4Addr::new(raw[4], raw[5], raw[6], raw[7]))),
            AF_INET6 => {
                let mut octets = [0u8; 16];
                octets.copy_from_slice(&raw[8..24]);
                Some(IpAddr::V6(Ipv6Addr::from(octets)))
            }
            _ => None,
        }
    }

    unsafe extern "system" fn unicast_change_callback(
        caller_context: *mut c_void,
        row: *const SockAddrInetBytes,
        _notification_type: u32,
    ) {
        if caller_context.is_null() {
            return;
        }
        if !row.is_null() {
            // SAFETY: `row` points to a valid `MIB_UNICASTIPADDRESS_ROW` whose first 28 bytes are `SOCKADDR_INET`.
            let addr_bytes = unsafe { std::ptr::read_unaligned(row) };
            if let Some(ip) = parse_sockaddr_inet(&addr_bytes.bytes) {
                if !should_notify_ip(ip) {
                    return;
                }
            }
        }
        // SAFETY: `caller_context` is a valid `Mutex<SyncSender<()>>` owned by `NetworkWatcher` until all OS callbacks are cancelled in `Drop`.
        let tx = unsafe { &*(caller_context as *const Mutex<SyncSender<()>>) };
        let guard = tx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = guard.try_send(());
    }

    unsafe extern "system" fn route_change_callback(
        caller_context: *mut c_void,
        _row: *const c_void,
        _notification_type: u32,
    ) {
        if caller_context.is_null() {
            return;
        }
        // SAFETY: `caller_context` is a valid `Mutex<SyncSender<()>>` owned by `NetworkWatcher` until all OS callbacks are cancelled in `Drop`.
        let tx = unsafe { &*(caller_context as *const Mutex<SyncSender<()>>) };
        let guard = tx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = guard.try_send(());
    }

    pub struct NetworkWatcher {
        unicast_handle: *mut c_void,
        route_handle: *mut c_void,
        context: *mut Mutex<SyncSender<()>>,
        debounce_thread: Option<JoinHandle<()>>,
    }

    // SAFETY: `NetworkWatcher` exclusively owns `unicast_handle`, `route_handle`, and `context`, cancelling both OS callbacks before freeing `context` in `Drop`.
    unsafe impl Send for NetworkWatcher {}

    impl NetworkWatcher {
        pub fn start(on_change: SyncSender<()>) -> Result<Self> {
            let (raw_tx, raw_rx) = mpsc::sync_channel::<()>(8);
            let debounce_thread = spawn_debounce_worker(raw_rx, on_change, DEBOUNCE_WINDOW)?;
            let context = Box::into_raw(Box::new(Mutex::new(raw_tx)));
            let mut unicast_handle: *mut c_void = std::ptr::null_mut();
            // SAFETY: `unicast_change_callback` has the required `extern "system"` ABI, `context` stays alive until `CancelMibChangeNotify2` completes, and `unicast_handle` is a valid output pointer.
            let status = unsafe {
                NotifyUnicastIpAddressChange(
                    AF_UNSPEC,
                    unicast_change_callback,
                    context.cast(),
                    0,
                    &mut unicast_handle,
                )
            };
            if status != 0 || unicast_handle.is_null() {
                // SAFETY: Registration failed so no callback was registered; reclaim `context`.
                unsafe {
                    drop(Box::from_raw(context));
                }
                let _ = debounce_thread.join();
                bail!("NotifyUnicastIpAddressChange failed with status {status}");
            }
            let mut route_handle: *mut c_void = std::ptr::null_mut();
            // SAFETY: `route_change_callback` has the required `extern "system"` ABI, `context` is synchronized via `Mutex` and outlives the registration, and `route_handle` is a valid output pointer.
            let route_status = unsafe {
                NotifyRouteChange2(
                    AF_UNSPEC,
                    route_change_callback,
                    context.cast(),
                    0,
                    &mut route_handle,
                )
            };
            if route_status != 0 {
                route_handle = std::ptr::null_mut();
            }
            Ok(Self {
                unicast_handle,
                route_handle,
                context,
                debounce_thread: Some(debounce_thread),
            })
        }
    }

    impl Drop for NetworkWatcher {
        fn drop(&mut self) {
            if !self.route_handle.is_null() {
                // SAFETY: `self.route_handle` was returned by `NotifyRouteChange2` and is cancelled synchronously before freeing `self.context`.
                unsafe {
                    let _ = CancelMibChangeNotify2(self.route_handle);
                }
                self.route_handle = std::ptr::null_mut();
            }
            if !self.unicast_handle.is_null() {
                // SAFETY: `self.unicast_handle` was returned by `NotifyUnicastIpAddressChange` and is cancelled synchronously before freeing `self.context`.
                unsafe {
                    let _ = CancelMibChangeNotify2(self.unicast_handle);
                }
                self.unicast_handle = std::ptr::null_mut();
            }
            if !self.context.is_null() {
                // SAFETY: Both `CancelMibChangeNotify2` calls have completed, so no callback can dereference `self.context`.
                unsafe {
                    drop(Box::from_raw(self.context));
                }
                self.context = std::ptr::null_mut();
            }
            if let Some(handle) = self.debounce_thread.take() {
                let _ = handle.join();
            }
        }
    }

    
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };

    const RTMGRP_IPV4_IFADDR: u32 = 0x10;
    const RTMGRP_IPV4_ROUTE: u32 = 0x40;
    const RTMGRP_IPV6_IFADDR: u32 = 0x100;
    const RTMGRP_IPV6_ROUTE: u32 = 0x400;
    const RTM_NEWADDR: u16 = 20;
    const RTM_DELADDR: u16 = 21;
    const RTM_NEWROUTE: u16 = 24;
    const RTM_DELROUTE: u16 = 25;
    const RT_SCOPE_UNIVERSE: u8 = 0;
    const RTN_UNICAST: u8 = 1;
    const IFA_ADDRESS: u16 = 1;
    const IFA_LOCAL: u16 = 2;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct NlMsgHdr {
        nlmsg_len: u32,
        nlmsg_type: u16,
        _nlmsg_flags: u16,
        _nlmsg_seq: u32,
        _nlmsg_pid: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct IfAddrMsg {
        ifa_family: u8,
        _ifa_prefixlen: u8,
        _ifa_flags: u8,
        ifa_scope: u8,
        _ifa_index: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct RtMsg {
        rtm_family: u8,
        _rtm_dst_len: u8,
        _rtm_src_len: u8,
        _rtm_tos: u8,
        _rtm_table: u8,
        _rtm_protocol: u8,
        _rtm_scope: u8,
        rtm_type: u8,
        _rtm_flags: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct RtAttr {
        rta_len: u16,
        rta_type: u16,
    }

    fn align4(len: usize) -> usize {
        (len + 3) & !3
    }

    fn parse_netlink_addr_change(buf: &[u8]) -> bool {
        let hdr_len = std::mem::size_of::<NlMsgHdr>();
        let ifa_len = std::mem::size_of::<IfAddrMsg>();
        let rtm_len = std::mem::size_of::<RtMsg>();
        let rta_len = std::mem::size_of::<RtAttr>();
        let mut offset = 0usize;
        while offset + hdr_len <= buf.len() {
            // SAFETY: Bounds `offset + hdr_len <= buf.len()` verified above; unaligned read avoids alignment UB.
            let hdr = unsafe { std::ptr::read_unaligned(buf.as_ptr().add(offset).cast::<NlMsgHdr>()) };
            let msg_len = hdr.nlmsg_len as usize;
            if msg_len < hdr_len || offset + msg_len > buf.len() {
                break;
            }
            if (hdr.nlmsg_type == RTM_NEWROUTE || hdr.nlmsg_type == RTM_DELROUTE)
                && msg_len >= hdr_len + rtm_len
            {
                // SAFETY: Bounds `offset + hdr_len + rtm_len <= buf.len()` verified above.
                let rtm = unsafe {
                    std::ptr::read_unaligned(buf.as_ptr().add(offset + hdr_len).cast::<RtMsg>())
                };
                if rtm.rtm_type == RTN_UNICAST
                    && (rtm.rtm_family as i32 == libc::AF_INET
                        || rtm.rtm_family as i32 == libc::AF_INET6)
                {
                    return true;
                }
            }
            if (hdr.nlmsg_type == RTM_NEWADDR || hdr.nlmsg_type == RTM_DELADDR)
                && msg_len >= hdr_len + ifa_len
            {
                // SAFETY: Bounds `offset + hdr_len + ifa_len <= buf.len()` verified above.
                let ifa = unsafe {
                    std::ptr::read_unaligned(buf.as_ptr().add(offset + hdr_len).cast::<IfAddrMsg>())
                };
                if ifa.ifa_scope == RT_SCOPE_UNIVERSE {
                    let mut attr_off = offset + hdr_len + align4(ifa_len);
                    let msg_end = offset + msg_len;
                    while attr_off + rta_len <= msg_end {
                        // SAFETY: Bounds `attr_off + rta_len <= msg_end <= buf.len()` verified above.
                        let attr = unsafe {
                            std::ptr::read_unaligned(buf.as_ptr().add(attr_off).cast::<RtAttr>())
                        };
                        let cur_len = attr.rta_len as usize;
                        if cur_len < rta_len || attr_off + cur_len > msg_end {
                            break;
                        }
                        if attr.rta_type == IFA_LOCAL || attr.rta_type == IFA_ADDRESS {
                            let payload = &buf[attr_off + rta_len..attr_off + cur_len];
                            let ip = if ifa.ifa_family as i32 == libc::AF_INET && payload.len() >= 4
                            {
                                Some(IpAddr::V4(Ipv4Addr::new(
                                    payload[0], payload[1], payload[2], payload[3],
                                )))
                            } else if ifa.ifa_family as i32 == libc::AF_INET6 && payload.len() >= 16
                            {
                                let mut octets = [0u8; 16];
                                octets.copy_from_slice(&payload[..16]);
                                Some(IpAddr::V6(Ipv6Addr::from(octets)))
                            } else {
                                None
                            };
                            if let Some(addr) = ip {
                                if should_notify_ip(addr) {
                                    return true;
                                }
                            }
                        }
                        attr_off = attr_off.saturating_add(align4(cur_len));
                    }
                }
            }
            offset = offset.saturating_add(align4(msg_len));
        }
        false
    }

    pub struct NetworkWatcher {
        fd: libc::c_int,
        stop: Arc<AtomicBool>,
        reader_thread: Option<JoinHandle<()>>,
        debounce_thread: Option<JoinHandle<()>>,
    }

    impl NetworkWatcher {
        pub fn start(on_change: SyncSender<()>) -> Result<Self> {
            // SAFETY: Creating a netlink route socket with close-on-exec.
            let fd = unsafe {
                libc::socket(
                    libc::AF_NETLINK,
                    libc::SOCK_RAW | libc::SOCK_CLOEXEC,
                    libc::NETLINK_ROUTE,
                )
            };
            if fd < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            // SAFETY: Zero-initializing C `sockaddr_nl` struct.
            let mut addr: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
            addr.nl_family = libc::AF_NETLINK as libc::sa_family_t;
            addr.nl_groups = RTMGRP_IPV4_IFADDR
                | RTMGRP_IPV6_IFADDR
                | RTMGRP_IPV4_ROUTE
                | RTMGRP_IPV6_ROUTE;
            // SAFETY: `fd` is a valid netlink socket and `addr` is a properly initialized `sockaddr_nl`.
            if unsafe {
                libc::bind(
                    fd,
                    (&addr as *const libc::sockaddr_nl).cast::<libc::sockaddr>(),
                    std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t,
                )
            } < 0
            {
                let err = std::io::Error::last_os_error();
                // SAFETY: Closing owned netlink socket after bind failure.
                unsafe {
                    libc::close(fd);
                }
                return Err(err.into());
            }

            let (raw_tx, raw_rx) = mpsc::sync_channel::<()>(8);
            let debounce_thread = match spawn_debounce_worker(raw_rx, on_change, DEBOUNCE_WINDOW) {
                Ok(handle) => handle,
                Err(err) => {
                    // SAFETY: Closing owned netlink socket on worker spawn failure.
                    unsafe {
                        libc::close(fd);
                    }
                    return Err(err);
                }
            };
            let stop = Arc::new(AtomicBool::new(false));
            let stop_flag = Arc::clone(&stop);
            let reader_thread = match thread::Builder::new()
                .name("quasar-netwatch-netlink".into())
                .spawn(move || {
                    let mut buf = [0u8; 8192];
                    while !stop_flag.load(Ordering::Acquire) {
                        let mut pfd = libc::pollfd {
                            fd,
                            events: libc::POLLIN,
                            revents: 0,
                        };
                        // SAFETY: `pfd` points to a valid single `pollfd` struct.
                        let ready = unsafe { libc::poll(&mut pfd, 1, 100) };
                        if ready <= 0 {
                            continue;
                        }
                        // SAFETY: `fd` is open and `buf` is a writable 8192-byte buffer.
                        let n = unsafe { libc::recv(fd, buf.as_mut_ptr().cast(), buf.len(), 0) };
                        if n > 0 && parse_netlink_addr_change(&buf[..n as usize]) {
                            let _ = raw_tx.try_send(());
                        }
                    }
                }) {
                Ok(handle) => handle,
                Err(err) => {
                    // SAFETY: Closing owned netlink socket on reader spawn failure.
                    unsafe {
                        libc::close(fd);
                    }
                    let _ = debounce_thread.join();
                    return Err(err.into());
                }
            };

            Ok(Self {
                fd,
                stop,
                reader_thread: Some(reader_thread),
                debounce_thread: Some(debounce_thread),
            })
        }
    }

    impl Drop for NetworkWatcher {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            if let Some(handle) = self.reader_thread.take() {
                let _ = handle.join();
            }
            if self.fd >= 0 {
                // SAFETY: Reader thread has exited, so `self.fd` is exclusively owned and closed once.
                unsafe {
                    libc::close(self.fd);
                }
                self.fd = -1;
            }
            if let Some(handle) = self.debounce_thread.take() {
                let _ = handle.join();
            }
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod platform {
    use super::*;

    pub struct NetworkWatcher;

    impl NetworkWatcher {
        pub fn start(_on_change: SyncSender<()>) -> Result<Self> {
            Ok(Self)
        }
    }
}

pub use platform::NetworkWatcher;


