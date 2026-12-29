use crate::{
    network_diagnostics::{is_l3_tunnel_interface, is_virtual_or_vpn_interface},
    network_proxy::{self, Kind as ProxyKind, Route as ProxyRoute},
    ssh_options::ConnectMethod,
};
use anyhow::{bail, Context, Result};
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream, ToSocketAddrs, UdpSocket},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PhysicalUplink {
    pub index: u32,
    pub name: String,
    pub ipv4: Ipv4Addr,
    pub gateway: Ipv4Addr,
    pub metric: u32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct UplinkState {
    pub vpn_active: bool,
    pub uplinks: Vec<PhysicalUplink>,
}

#[derive(Clone)]
pub(crate) struct SystemProxyCandidate {
    pub route: ProxyRoute,
    pub password: Zeroizing<String>,
    pub label: String,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ProbeEnvironment {
    pub vpn_active: bool,
    pub has_physical_uplink: bool,
    pub has_system_proxy: bool,
    pub target_is_loopback: bool,
    pub has_dual_stack: bool,
    pub explicit_proxy_or_jump: bool,
}

pub(crate) fn is_loopback_host(host: &str) -> bool {
    let bare = host.trim().trim_matches(['[', ']']);
    if bare.eq_ignore_ascii_case("localhost") {
        return true;
    }
    bare.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

pub(crate) fn is_fake_ip(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    a == 198 && (b == 18 || b == 19)
}

pub(crate) fn order_addresses_ipv4_first(addresses: Vec<SocketAddr>) -> Vec<SocketAddr> {
    let mut v4 = Vec::with_capacity(addresses.len());
    let mut v6 = Vec::new();
    for addr in addresses {
        match addr {
            SocketAddr::V4(_) => {
                if !v4.contains(&addr) {
                    v4.push(addr);
                }
            }
            SocketAddr::V6(_) => {
                if !v6.contains(&addr) {
                    v6.push(addr);
                }
            }
        }
    }
    v4.extend(v6);
    v4
}

pub(crate) fn plan_builtin_methods(
    saved: ConnectMethod,
    env: &ProbeEnvironment,
) -> Vec<ConnectMethod> {
    let mut list = Vec::new();
    let mut push = |method: ConnectMethod| {
        if !list.contains(&method) {
            list.push(method);
        }
    };
    if env.explicit_proxy_or_jump {
        match saved {
            ConnectMethod::DirectCompat => {
                push(ConnectMethod::DirectCompat);
                push(ConnectMethod::Direct);
            }
            _ => {
                push(ConnectMethod::Direct);
                push(ConnectMethod::DirectCompat);
            }
        }
        return list;
    }
    let bypass_allowed = env.has_physical_uplink && !env.target_is_loopback;
    let proxy_allowed = env.has_system_proxy && !env.target_is_loopback;
    match saved {
        ConnectMethod::Direct => push(ConnectMethod::Direct),
        ConnectMethod::DirectIpv4 => push(ConnectMethod::DirectIpv4),
        ConnectMethod::BypassVpn if bypass_allowed => push(ConnectMethod::BypassVpn),
        ConnectMethod::SystemProxy if proxy_allowed => push(ConnectMethod::SystemProxy),
        ConnectMethod::DirectCompat => push(ConnectMethod::DirectCompat),
        ConnectMethod::Auto
        | ConnectMethod::BypassVpn
        | ConnectMethod::SystemProxy
        | ConnectMethod::OpenSsh
        | ConnectMethod::OpenSshBypassVpn => {}
    }
    if env.vpn_active {
        push(ConnectMethod::Direct);
        if bypass_allowed {
            push(ConnectMethod::BypassVpn);
        }
        if proxy_allowed {
            push(ConnectMethod::SystemProxy);
        }
        if env.has_dual_stack {
            push(ConnectMethod::DirectIpv4);
        }
        push(ConnectMethod::DirectCompat);
    } else {
        push(ConnectMethod::Direct);
        if env.has_dual_stack {
            push(ConnectMethod::DirectIpv4);
        }
        if proxy_allowed {
            push(ConnectMethod::SystemProxy);
        }
        if bypass_allowed {
            push(ConnectMethod::BypassVpn);
        }
        push(ConnectMethod::DirectCompat);
    }
    list
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn plan_openssh_methods(
    saved: ConnectMethod,
    has_physical_uplink: bool,
    target_is_loopback: bool,
) -> Vec<ConnectMethod> {
    let bypass_allowed = has_physical_uplink && !target_is_loopback;
    let mut list = Vec::new();
    let mut push = |method: ConnectMethod| {
        if !list.contains(&method) {
            list.push(method);
        }
    };
    match saved {
        ConnectMethod::OpenSshBypassVpn if bypass_allowed => {
            push(ConnectMethod::OpenSshBypassVpn);
            push(ConnectMethod::OpenSsh);
        }
        ConnectMethod::OpenSsh => {
            push(ConnectMethod::OpenSsh);
            if bypass_allowed {
                push(ConnectMethod::OpenSshBypassVpn);
            }
        }
        _ => {
            push(ConnectMethod::OpenSsh);
            if bypass_allowed {
                push(ConnectMethod::OpenSshBypassVpn);
            }
        }
    }
    list
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn is_openssh_transport_failure(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    for auth_or_hostkey in [
        "permission denied",
        "authentication fail",
        "too many authentication",
        "passphrase",
        "host key verification failed",
        "remote host identification has changed",
        "offending ",
        "host key for ",
        "cancelled",
        "canceled",
        "отмен",
    ] {
        if lower.contains(auth_or_hostkey) {
            return false;
        }
    }
    true
}

pub(crate) fn primary_physical_ipv4() -> Option<Ipv4Addr> {
    discover_uplink_state().uplinks.first().map(|u| u.ipv4)
}

#[cfg(target_os = "linux")]
pub(crate) fn primary_physical_interface() -> Option<String> {
    discover_uplink_state()
        .uplinks
        .first()
        .map(|u| u.name.clone())
}

#[cfg(windows)]
pub(crate) fn discover_uplink_state() -> UplinkState {
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct MibIpForwardRow {
        dest: u32,
        mask: u32,
        policy: u32,
        next_hop: u32,
        if_index: u32,
        forward_type: u32,
        forward_proto: u32,
        forward_age: u32,
        next_hop_as: u32,
        metric1: u32,
        metric2: u32,
        metric3: u32,
        metric4: u32,
        metric5: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct MibIpAddrRow {
        addr: u32,
        index: u32,
        mask: u32,
        bcast_addr: u32,
        reasm_size: u32,
        unused1: u16,
        wtype: u16,
    }

    #[link(name = "iphlpapi")]
    extern "system" {
        fn GetIpForwardTable(table: *mut u8, size: *mut u32, order: i32) -> u32;
        fn GetIpAddrTable(table: *mut u8, size: *mut u32, order: i32) -> u32;
        fn ConvertInterfaceIndexToLuid(interface_index: u32, interface_luid: *mut u64) -> u32;
        fn ConvertInterfaceLuidToAlias(
            interface_luid: *const u64,
            interface_alias: *mut u16,
            length: usize,
        ) -> u32;
    }

    fn alias_for_index(index: u32) -> String {
        let mut luid: u64 = 0;
        // SAFETY: `luid` is a valid writable 64-bit output pointer.
        if unsafe { ConvertInterfaceIndexToLuid(index, &mut luid) } != 0 {
            return format!("if-{index}");
        }
        let mut buf = [0u16; 257];
        // SAFETY: `luid` is initialized and `buf` holds 257 UTF-16 code units.
        if unsafe { ConvertInterfaceLuidToAlias(&luid, buf.as_mut_ptr(), buf.len()) } != 0 {
            return format!("if-{index}");
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..len])
    }

    fn read_ip_table(query: unsafe extern "system" fn(*mut u8, *mut u32, i32) -> u32) -> Vec<u32> {
        let mut size: u32 = 0;
        // SAFETY: Querying required buffer size with null pointer is documented by IP Helper API.
        let rc = unsafe { query(std::ptr::null_mut(), &mut size, 0) };
        if rc != 122 || size < 4 {
            return Vec::new();
        }
        let words = ((size as usize) + 64).div_ceil(4);
        let mut buf = vec![0u32; words];
        let mut cap = (buf.len() * 4) as u32;
        // SAFETY: `buf` is 4-byte aligned and `cap` matches its exact byte capacity.
        let rc = unsafe { query(buf.as_mut_ptr().cast(), &mut cap, 0) };
        if rc != 0 {
            return Vec::new();
        }
        buf
    }

    let addr_buf = read_ip_table(GetIpAddrTable);
    let mut iface_ips: std::collections::HashMap<u32, Ipv4Addr> = std::collections::HashMap::new();
    let mut vpn_active = false;
    if !addr_buf.is_empty() {
        let count = addr_buf[0] as usize;
        let row_bytes = std::mem::size_of::<MibIpAddrRow>();
        let avail_bytes = addr_buf.len().saturating_mul(4).saturating_sub(4);
        let safe_count = count.min(avail_bytes / row_bytes);
        let base = addr_buf.as_ptr().cast::<u8>();
        for i in 0..safe_count {
            // SAFETY: `4 + (i + 1) * row_bytes <= addr_buf.len() * 4` and unaligned read avoids alignment UB.
            let row = unsafe {
                std::ptr::read_unaligned(base.add(4 + i * row_bytes).cast::<MibIpAddrRow>())
            };
            if row.wtype & (0x0008 | 0x0040 | 0x0080) != 0 {
                continue;
            }
            let ip = Ipv4Addr::from(row.addr.to_ne_bytes());
            if ip.is_unspecified() || ip.is_loopback() || ip.is_link_local() {
                continue;
            }
            let alias = alias_for_index(row.index);
            if is_l3_tunnel_interface(&alias) {
                vpn_active = true;
            }
            iface_ips.entry(row.index).or_insert(ip);
        }
    }

    let fwd_buf = read_ip_table(GetIpForwardTable);
    let mut uplinks = Vec::new();
    if !fwd_buf.is_empty() {
        let count = fwd_buf[0] as usize;
        let row_bytes = std::mem::size_of::<MibIpForwardRow>();
        let avail_bytes = fwd_buf.len().saturating_mul(4).saturating_sub(4);
        let safe_count = count.min(avail_bytes / row_bytes);
        let base = fwd_buf.as_ptr().cast::<u8>();
        for i in 0..safe_count {
            // SAFETY: `4 + (i + 1) * row_bytes <= fwd_buf.len() * 4` and unaligned read avoids alignment UB.
            let row = unsafe {
                std::ptr::read_unaligned(base.add(4 + i * row_bytes).cast::<MibIpForwardRow>())
            };
            if row.dest != 0 || row.mask != 0 {
                continue;
            }
            let gw = Ipv4Addr::from(row.next_hop.to_ne_bytes());
            let alias = alias_for_index(row.if_index);
            if gw.is_unspecified() || is_l3_tunnel_interface(&alias) {
                vpn_active = true;
                continue;
            }
            if gw.is_loopback() || is_virtual_or_vpn_interface(&alias) {
                continue;
            }
            if let Some(&ipv4) = iface_ips.get(&row.if_index) {
                if !uplinks.iter().any(|u: &PhysicalUplink| u.index == row.if_index) {
                    uplinks.push(PhysicalUplink {
                        index: row.if_index,
                        name: alias,
                        ipv4,
                        gateway: gw,
                        metric: row.metric1,
                    });
                }
            }
        }
    }
    uplinks.sort_by_key(|u| (u.metric, u.index));
    UplinkState {
        vpn_active,
        uplinks,
    }
}

#[cfg(any(target_os = "linux", test))]
fn run_command_stdout_with_timeout(
    program: &str,
    args: &[&str],
    env_lc_all_c: bool,
    timeout: Duration,
) -> Option<String> {
    use std::io::Read;
    let mut cmd = std::process::Command::new(program);
    if env_lc_all_c {
        cmd.env("LC_ALL", "C");
    }
    let mut child = cmd
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let bytes = reader.join().ok().unwrap_or_default();
    status
        .filter(|s| s.success())
        .map(|_| String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(target_os = "linux")]
pub(crate) fn discover_uplink_state() -> UplinkState {
    let run = |args: &[&str]| -> String {
        run_command_stdout_with_timeout("ip", args, true, Duration::from_secs(2))
            .unwrap_or_default()
    };
    parse_linux_uplink_state(
        &run(&["-4", "-o", "addr", "show", "up"]),
        &run(&["-4", "route", "show", "default"]),
        &run(&["-o", "link", "show"]),
    )
}

#[cfg(not(any(windows, target_os = "linux")))]
pub(crate) fn discover_uplink_state() -> UplinkState {
    UplinkState::default()
}

#[allow(dead_code)]
pub(crate) fn parse_linux_uplink_state(
    addr_out: &str,
    route_out: &str,
    link_out: &str,
) -> UplinkState {
    let mut blocked = std::collections::HashSet::new();
    let mut indices = std::collections::HashMap::new();
    let mut vpn_active = false;
    for line in link_out.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.len() < 3 {
            continue;
        }
        let idx = tokens[0].trim_end_matches(':').parse::<u32>().unwrap_or(0);
        let iface = tokens[1]
            .trim_end_matches(':')
            .split('@')
            .next()
            .unwrap_or("");
        if iface.is_empty() {
            continue;
        }
        indices.insert(iface.to_owned(), idx);
        let flags = tokens[2].trim_matches(['<', '>']);
        let is_up = flags.split(',').any(|f| f == "UP");
        if is_up && is_l3_tunnel_interface(iface) {
            vpn_active = true;
        }
        if flags
            .split(',')
            .any(|f| matches!(f, "NO-CARRIER" | "POINTOPOINT" | "NOARP" | "LOOPBACK"))
        {
            blocked.insert(iface.to_owned());
        }
    }
    let mut ips: std::collections::HashMap<String, Ipv4Addr> = std::collections::HashMap::new();
    for line in addr_out.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        let Some(inet_pos) = tokens.iter().position(|&t| t == "inet") else {
            continue;
        };
        if tokens.len() <= inet_pos + 1 || tokens.len() < 2 {
            continue;
        }
        let iface = tokens[1].trim_end_matches(':').to_owned();
        if is_l3_tunnel_interface(&iface) {
            vpn_active = true;
        }
        let Some((ip_str, _)) = tokens[inet_pos + 1].split_once('/') else {
            continue;
        };
        let Ok(ip) = ip_str.parse::<Ipv4Addr>() else {
            continue;
        };
        if !ip.is_loopback() && !ip.is_link_local() && !ip.is_unspecified() {
            ips.entry(iface).or_insert(ip);
        }
    }
    let mut uplinks = Vec::new();
    for line in route_out.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.first().copied() != Some("default") {
            continue;
        }
        let dev = tokens
            .iter()
            .position(|&t| t == "dev")
            .and_then(|p| tokens.get(p + 1))
            .copied()
            .unwrap_or("");
        if dev.is_empty() {
            continue;
        }
        let via = tokens
            .iter()
            .position(|&t| t == "via")
            .and_then(|p| tokens.get(p + 1))
            .and_then(|s| s.parse::<Ipv4Addr>().ok());
        let metric = tokens
            .iter()
            .position(|&t| t == "metric")
            .and_then(|p| tokens.get(p + 1))
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(100);
        if via.is_none() || is_l3_tunnel_interface(dev) {
            vpn_active = true;
            continue;
        }
        let Some(gateway) = via else {
            continue;
        };
        if gateway.is_unspecified()
            || gateway.is_loopback()
            || blocked.contains(dev)
            || is_virtual_or_vpn_interface(dev)
        {
            continue;
        }
        if let Some(&ipv4) = ips.get(dev) {
            if !uplinks.iter().any(|u: &PhysicalUplink| u.name == dev) {
                uplinks.push(PhysicalUplink {
                    index: *indices.get(dev).unwrap_or(&0),
                    name: dev.to_owned(),
                    ipv4,
                    gateway,
                    metric,
                });
            }
        }
    }
    uplinks.sort_by_key(|u| (u.metric, u.index));
    UplinkState {
        vpn_active,
        uplinks,
    }
}

#[cfg(windows)]
fn ensure_winsock() -> std::io::Result<()> {
    use std::sync::OnceLock;
    use windows_sys::Win32::Networking::WinSock::{WSAStartup, WSADATA};
    static READY: OnceLock<bool> = OnceLock::new();
    let ok = *READY.get_or_init(|| {
        let mut data: WSADATA = unsafe { std::mem::zeroed() };
        // SAFETY: `data` is a valid writable `WSADATA` output buffer for Winsock 2.2.
        unsafe { WSAStartup(0x0202, &mut data) == 0 }
    });
    if ok {
        Ok(())
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::Other,
            "WSAStartup failed",
        ))
    }
}

#[cfg(windows)]
pub(crate) fn dial_via_uplink(
    dest: SocketAddrV4,
    uplink: &PhysicalUplink,
    timeout: Duration,
    stop: &AtomicBool,
) -> std::io::Result<TcpStream> {
    use std::os::windows::io::{FromRawSocket, RawSocket};
    use windows_sys::Win32::Networking::WinSock::{
        bind, closesocket, connect, getsockopt, ioctlsocket, select, setsockopt, socket,
        WSAGetLastError, AF_INET, FD_SET, FIONBIO, INVALID_SOCKET, IN_ADDR, IN_ADDR_0,
        IPPROTO_IP, IPPROTO_TCP, SOCKADDR, SOCKADDR_IN, SOCKET, SOCK_STREAM, SOL_SOCKET,
        SO_ERROR, TIMEVAL, WSAEWOULDBLOCK,
    };

    const IP_UNICAST_IF: i32 = 31;

    ensure_winsock()?;

    struct Guard(SOCKET);
    impl Drop for Guard {
        fn drop(&mut self) {
            if self.0 != INVALID_SOCKET {
                // SAFETY: `self.0` is an owned WinSock handle not yet transferred.
                unsafe {
                    closesocket(self.0);
                }
            }
        }
    }

    // SAFETY: Creating a standard IPv4 TCP socket after WSAStartup.
    let raw = unsafe { socket(AF_INET as i32, SOCK_STREAM as i32, IPPROTO_TCP as i32) };
    if raw == INVALID_SOCKET {
        return Err(std::io::Error::last_os_error());
    }
    let mut guard = Guard(raw);

    let if_be: u32 = uplink.index.to_be();
    // SAFETY: `raw` is valid and `if_be` is a 4-byte network-order interface index for IP_UNICAST_IF.
    if unsafe {
        setsockopt(
            raw,
            IPPROTO_IP as i32,
            IP_UNICAST_IF,
            (&if_be as *const u32).cast(),
            std::mem::size_of::<u32>() as i32,
        )
    } != 0
    {
        return Err(std::io::Error::last_os_error());
    }

    let local = SOCKADDR_IN {
        sin_family: AF_INET,
        sin_port: 0,
        sin_addr: IN_ADDR {
            S_un: IN_ADDR_0 {
                S_addr: u32::from_ne_bytes(uplink.ipv4.octets()),
            },
        },
        sin_zero: [0; 8],
    };
    // SAFETY: `local` is a valid `SOCKADDR_IN` of exact byte size.
    if unsafe {
        bind(
            raw,
            (&local as *const SOCKADDR_IN).cast::<SOCKADDR>(),
            std::mem::size_of::<SOCKADDR_IN>() as i32,
        )
    } != 0
    {
        return Err(std::io::Error::last_os_error());
    }

    let mut nonblocking: u32 = 1;
    // SAFETY: `raw` is valid and `nonblocking` is a writable `u32` flag for `FIONBIO`.
    if unsafe { ioctlsocket(raw, FIONBIO, &mut nonblocking) } != 0 {
        return Err(std::io::Error::last_os_error());
    }

    let remote = SOCKADDR_IN {
        sin_family: AF_INET,
        sin_port: dest.port().to_be(),
        sin_addr: IN_ADDR {
            S_un: IN_ADDR_0 {
                S_addr: u32::from_ne_bytes(dest.ip().octets()),
            },
        },
        sin_zero: [0; 8],
    };
    // SAFETY: `remote` is a valid `SOCKADDR_IN` of exact byte size.
    let rc = unsafe {
        connect(
            raw,
            (&remote as *const SOCKADDR_IN).cast::<SOCKADDR>(),
            std::mem::size_of::<SOCKADDR_IN>() as i32,
        )
    };
    if rc != 0 {
        // SAFETY: Reading thread-local WinSock error code right after `connect`.
        let err = unsafe { WSAGetLastError() };
        if err != WSAEWOULDBLOCK {
            return Err(std::io::Error::from_raw_os_error(err));
        }
        let deadline = Instant::now() + timeout;
        loop {
            if stop.load(Ordering::Relaxed) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "cancelled",
                ));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(std::io::Error::from(std::io::ErrorKind::TimedOut));
            }
            let slice = remaining.min(Duration::from_millis(50));
            let mut write_set = FD_SET {
                fd_count: 1,
                fd_array: [0; 64],
            };
            write_set.fd_array[0] = raw;
            let mut except_set = write_set;
            let tv = TIMEVAL {
                tv_sec: slice.as_secs() as i32,
                tv_usec: slice.subsec_micros() as i32,
            };
            // SAFETY: `write_set`, `except_set`, and `tv` are initialized WinSock structures.
            let ready = unsafe {
                select(
                    0,
                    std::ptr::null_mut(),
                    &mut write_set,
                    &mut except_set,
                    &tv,
                )
            };
            if ready < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if ready == 0 {
                continue;
            }
            let mut so_err: i32 = 0;
            let mut len = std::mem::size_of::<i32>() as i32;
            // SAFETY: `so_err` and `len` are valid writable outputs for `SO_ERROR`.
            if unsafe {
                getsockopt(
                    raw,
                    SOL_SOCKET,
                    SO_ERROR,
                    (&mut so_err as *mut i32).cast(),
                    &mut len,
                )
            } != 0
            {
                return Err(std::io::Error::last_os_error());
            }
            if so_err != 0 {
                return Err(std::io::Error::from_raw_os_error(so_err));
            }
            if except_set.fd_count > 0 && write_set.fd_count == 0 {
                return Err(std::io::Error::from(std::io::ErrorKind::ConnectionRefused));
            }
            break;
        }
    }

    let mut blocking: u32 = 0;
    // SAFETY: Restoring blocking mode on the connected WinSock handle.
    if unsafe { ioctlsocket(raw, FIONBIO, &mut blocking) } != 0 {
        return Err(std::io::Error::last_os_error());
    }

    let socket_handle = guard.0;
    guard.0 = INVALID_SOCKET;
    // SAFETY: Ownership of `socket_handle` is uniquely transferred to `TcpStream`.
    Ok(unsafe { TcpStream::from_raw_socket(socket_handle as RawSocket) })
}

#[cfg(unix)]
pub(crate) fn dial_via_uplink(
    dest: SocketAddrV4,
    uplink: &PhysicalUplink,
    timeout: Duration,
    stop: &AtomicBool,
) -> std::io::Result<TcpStream> {
    use std::os::unix::io::FromRawFd;

    struct Guard(libc::c_int);
    impl Drop for Guard {
        fn drop(&mut self) {
            if self.0 >= 0 {
                // SAFETY: `self.0` is an owned open file descriptor.
                unsafe {
                    libc::close(self.0);
                }
            }
        }
    }

    // SAFETY: Creating a standard IPv4 TCP socket.
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM, libc::IPPROTO_TCP) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut guard = Guard(fd);

    #[cfg(target_os = "linux")]
    if let Ok(name) = std::ffi::CString::new(uplink.name.as_str()) {
        // SAFETY: `fd` is valid and `name` is a NUL-terminated C string.
        if unsafe {
            libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_BINDTODEVICE,
                name.as_ptr().cast(),
                name.as_bytes_with_nul().len() as libc::socklen_t,
            )
        } != 0
        {
            return Err(std::io::Error::last_os_error());
        }
    }

    let mut local: libc::sockaddr_in = unsafe { std::mem::zeroed() };
    local.sin_family = libc::AF_INET as libc::sa_family_t;
    local.sin_port = 0;
    local.sin_addr = libc::in_addr {
        s_addr: u32::from_ne_bytes(uplink.ipv4.octets()),
    };
    // SAFETY: `local` is a valid initialized `sockaddr_in`.
    if unsafe {
        libc::bind(
            fd,
            (&local as *const libc::sockaddr_in).cast::<libc::sockaddr>(),
            std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
        )
    } != 0
    {
        return Err(std::io::Error::last_os_error());
    }

    // SAFETY: Reading and setting `O_NONBLOCK` on owned `fd`.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(std::io::Error::last_os_error());
    }

    let mut remote: libc::sockaddr_in = unsafe { std::mem::zeroed() };
    remote.sin_family = libc::AF_INET as libc::sa_family_t;
    remote.sin_port = dest.port().to_be();
    remote.sin_addr = libc::in_addr {
        s_addr: u32::from_ne_bytes(dest.ip().octets()),
    };
    // SAFETY: `remote` is a valid initialized `sockaddr_in`.
    let rc = unsafe {
        libc::connect(
            fd,
            (&remote as *const libc::sockaddr_in).cast::<libc::sockaddr>(),
            std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
        )
    };
    if rc != 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::EINPROGRESS) {
            return Err(err);
        }
        let deadline = Instant::now() + timeout;
        loop {
            if stop.load(Ordering::Relaxed) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "cancelled",
                ));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(std::io::Error::from(std::io::ErrorKind::TimedOut));
            }
            let slice_ms = remaining.min(Duration::from_millis(50)).as_millis() as libc::c_int;
            let mut pfd = libc::pollfd {
                fd,
                events: libc::POLLOUT,
                revents: 0,
            };
            // SAFETY: `pfd` points to a valid single `pollfd` struct.
            let ready = unsafe { libc::poll(&mut pfd, 1, slice_ms.max(1)) };
            if ready < 0 {
                let err = std::io::Error::last_os_error();
                if err.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(err);
            }
            if ready == 0 {
                continue;
            }
            let mut so_err: libc::c_int = 0;
            let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
            // SAFETY: `so_err` and `len` are valid writable outputs for `SO_ERROR`.
            if unsafe {
                libc::getsockopt(
                    fd,
                    libc::SOL_SOCKET,
                    libc::SO_ERROR,
                    (&mut so_err as *mut libc::c_int).cast(),
                    &mut len,
                )
            } != 0
            {
                return Err(std::io::Error::last_os_error());
            }
            if so_err != 0 {
                return Err(std::io::Error::from_raw_os_error(so_err));
            }
            break;
        }
    }

    // SAFETY: Restoring original blocking flags on owned `fd`.
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags & !libc::O_NONBLOCK) } < 0 {
        return Err(std::io::Error::last_os_error());
    }

    let raw_fd = guard.0;
    guard.0 = -1;
    // SAFETY: Ownership of `raw_fd` is uniquely transferred to `TcpStream`.
    Ok(unsafe { TcpStream::from_raw_fd(raw_fd) })
}

#[cfg(not(any(windows, unix)))]
pub(crate) fn dial_via_uplink(
    dest: SocketAddrV4,
    _uplink: &PhysicalUplink,
    timeout: Duration,
    _stop: &AtomicBool,
) -> std::io::Result<TcpStream> {
    TcpStream::connect_timeout(&SocketAddr::V4(dest), timeout)
}

pub const WIN_IP_UNICAST_IF: i32 = 31;
pub const WIN_IPV6_UNICAST_IF: i32 = 31;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkInterface {
    pub index: u32,
    pub name: String,
    pub is_up: bool,
    pub ipv4: Option<Ipv4Addr>,
    pub ipv6: Option<std::net::Ipv6Addr>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NicSelector {
    Index(u32),
    Name(String),
}

fn is_ipv6_link_local(ip: std::net::Ipv6Addr) -> bool {
    (ip.segments()[0] & 0xffc0) == 0xfe80
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn encode_windows_ipv4_unicast_if(index: u32) -> [u8; 4] {
    index.to_be_bytes()
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn encode_windows_ipv6_unicast_if(index: u32) -> [u8; 4] {
    index.to_ne_bytes()
}

pub fn parse_nic_selector(bind_interface: &str, available: &[NetworkInterface]) -> NicSelector {
    let trimmed = bind_interface.trim();
    let bare = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    if let Ok(ip) = bare.parse::<IpAddr>() {
        if let Some(nic) = available.iter().find(|nic| match ip {
            IpAddr::V4(v4) => nic.ipv4 == Some(v4),
            IpAddr::V6(v6) => nic.ipv6 == Some(v6),
        }) {
            return NicSelector::Index(nic.index);
        }
        return NicSelector::Name(bare.to_owned());
    }
    if let Ok(index) = trimmed.parse::<u32>() {
        if index > 0 {
            return NicSelector::Index(index);
        }
    }
    NicSelector::Name(trimmed.to_owned())
}

pub fn resolve_selected_nic<'a>(
    selector: &NicSelector,
    available: &'a [NetworkInterface],
) -> std::io::Result<&'a NetworkInterface> {
    let found = match selector {
        NicSelector::Index(idx) => available.iter().find(|nic| nic.index == *idx),
        NicSelector::Name(name) => {
            let trimmed = name.trim();
            available
                .iter()
                .find(|nic| nic.name.trim().eq_ignore_ascii_case(trimmed))
        }
    };
    let Some(nic) = found else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "selected network adapter is missing",
        ));
    };
    if !nic.is_up {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AddrNotAvailable,
            format!("selected network adapter '{}' is down", nic.name),
        ));
    }
    Ok(nic)
}

pub fn resolve_bind_ip_for_openssh_in(
    selector: &str,
    available: &[NetworkInterface],
) -> Result<IpAddr> {
    let trimmed = selector.trim();
    if trimmed.is_empty() {
        bail!(crate::i18n::text("msg.f6b56494a399565a"));
    }
    let bare = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    if let Ok(ip) = bare.parse::<IpAddr>() {
        if ip.is_loopback() {
            return Ok(ip);
        }
        let matching = available.iter().find(|nic| match ip {
            IpAddr::V4(v4) => nic.ipv4 == Some(v4),
            IpAddr::V6(v6) => nic.ipv6 == Some(v6),
        });
        match matching {
            Some(nic) if nic.is_up => return Ok(ip),
            Some(nic) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AddrNotAvailable,
                    format!("selected network adapter '{}' is down", nic.name),
                )
                .into());
            }
            None => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "selected network adapter is missing",
                )
                .into());
            }
        }
    }
    let parsed = parse_nic_selector(trimmed, available);
    let nic = resolve_selected_nic(&parsed, available)?;
    nic.ipv4
        .map(IpAddr::V4)
        .or_else(|| nic.ipv6.map(IpAddr::V6))
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::AddrNotAvailable,
                format!("selected network adapter '{}' has no IP address", nic.name),
            )
            .into()
        })
}

pub fn resolve_bind_ip_for_openssh(selector: &str) -> Result<IpAddr> {
    let available = discover_all_network_interfaces();
    resolve_bind_ip_for_openssh_in(selector, &available)
}

#[cfg(windows)]
pub fn discover_all_network_interfaces() -> Vec<NetworkInterface> {
    use windows_sys::Win32::Networking::WinSock::{
        AF_INET, AF_INET6, SOCKADDR_IN, SOCKADDR_IN6, SOCKET_ADDRESS,
    };

    const AF_UNSPEC: u32 = 0;
    const GAA_FLAG_SKIP_ANYCAST: u32 = 0x0002;
    const GAA_FLAG_SKIP_MULTICAST: u32 = 0x0004;
    const GAA_FLAG_SKIP_DNS_SERVER: u32 = 0x0008;
    const ERROR_SUCCESS: u32 = 0;
    const ERROR_BUFFER_OVERFLOW: u32 = 111;
    const IF_OPER_STATUS_UP: i32 = 1;
    const IF_TYPE_SOFTWARE_LOOPBACK: u32 = 24;

    #[repr(C, align(8))]
    struct UnicastAddress {
        length: u32,
        flags: u32,
        next: *const UnicastAddress,
        address: SOCKET_ADDRESS,
    }

    #[repr(C, align(8))]
    struct AdapterAddresses {
        length: u32,
        if_index: u32,
        next: *const AdapterAddresses,
        adapter_name: *const u8,
        first_unicast_address: *const UnicastAddress,
        first_anycast_address: *const u8,
        first_multicast_address: *const u8,
        first_dns_server_address: *const u8,
        dns_suffix: *const u16,
        description: *const u16,
        friendly_name: *const u16,
        physical_address: [u8; 8],
        physical_address_length: u32,
        flags: u32,
        mtu: u32,
        if_type: u32,
        oper_status: i32,
        ipv6_if_index: u32,
    }

    #[link(name = "iphlpapi")]
    extern "system" {
        fn GetAdaptersAddresses(
            family: u32,
            flags: u32,
            reserved: *mut std::ffi::c_void,
            adapter_addresses: *mut u8,
            size_pointer: *mut u32,
        ) -> u32;
    }

    fn read_wide(ptr: *const u16) -> String {
        if ptr.is_null() {
            return String::new();
        }
        let mut units = Vec::new();
        for offset in 0..512usize {
            // SAFETY: `ptr` points to a NUL-terminated UTF-16 string owned by the `GetAdaptersAddresses` buffer.
            let unit = unsafe { *ptr.add(offset) };
            if unit == 0 {
                break;
            }
            units.push(unit);
        }
        String::from_utf16_lossy(&units)
    }

    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size: u32 = 16 * 1024;
    let mut buf: Vec<u64> = Vec::new();
    for _ in 0..4 {
        buf.resize((size as usize).div_ceil(8), 0u64);
        let mut cap = (buf.len() * 8) as u32;
        // SAFETY: `buf` is 8-byte aligned and `cap` matches its exact byte capacity.
        let rc = unsafe {
            GetAdaptersAddresses(
                AF_UNSPEC,
                flags,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut cap,
            )
        };
        if rc == ERROR_SUCCESS {
            size = cap;
            break;
        }
        if rc == ERROR_BUFFER_OVERFLOW && cap > size && cap <= 8 * 1024 * 1024 {
            size = cap;
            continue;
        }
        return Vec::new();
    }
    if size == 0 || buf.is_empty() {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut current = buf.as_ptr().cast::<AdapterAddresses>();
    let mut visited = 0usize;
    while !current.is_null() && visited < 512 {
        visited += 1;
        // SAFETY: `current` points to an initialized `IP_ADAPTER_ADDRESSES_LH` node inside `buf`.
        let node = unsafe { &*current };
        let index = if node.if_index != 0 {
            node.if_index
        } else {
            node.ipv6_if_index
        };
        if index != 0 {
            let is_loopback = node.if_type == IF_TYPE_SOFTWARE_LOOPBACK;
            let mut name = read_wide(node.friendly_name);
            if name.trim().is_empty() {
                name = read_wide(node.description);
            }
            if name.trim().is_empty() {
                name = format!("if-{index}");
            }
            let is_up = node.oper_status == IF_OPER_STATUS_UP;
            let mut primary_v4: Option<Ipv4Addr> = None;
            let mut fallback_v4: Option<Ipv4Addr> = None;
            let mut primary_v6: Option<std::net::Ipv6Addr> = None;
            let mut fallback_v6: Option<std::net::Ipv6Addr> = None;
            let mut unicast = node.first_unicast_address;
            let mut addr_hops = 0usize;
            while !unicast.is_null() && addr_hops < 128 {
                addr_hops += 1;
                // SAFETY: `unicast` points to an initialized `IP_ADAPTER_UNICAST_ADDRESS_LH` node inside `buf`.
                let u = unsafe { &*unicast };
                let sa = u.address.lpSockaddr;
                let sa_len = u.address.iSockaddrLength;
                if !sa.is_null() && sa_len >= 2 {
                    // SAFETY: `sa` points to at least 2 bytes containing `sa_family`.
                    let family = unsafe { (*sa).sa_family };
                    if family == AF_INET && sa_len as usize >= std::mem::size_of::<SOCKADDR_IN>() {
                        // SAFETY: `sa` is a valid `SOCKADDR_IN` within the buffer and `S_addr` is always initialized for AF_INET.
                        let octets = unsafe {
                            let sin = std::ptr::read_unaligned(sa.cast::<SOCKADDR_IN>());
                            sin.sin_addr.S_un.S_addr.to_ne_bytes()
                        };
                        let ip = Ipv4Addr::from(octets);
                        if !ip.is_unspecified() && (is_loopback || !ip.is_loopback()) {
                            if !ip.is_link_local() {
                                if primary_v4.is_none() {
                                    primary_v4 = Some(ip);
                                }
                            } else if fallback_v4.is_none() {
                                fallback_v4 = Some(ip);
                            }
                        }
                    } else if family == AF_INET6
                        && sa_len as usize >= std::mem::size_of::<SOCKADDR_IN6>()
                    {
                        // SAFETY: `sa` is a valid `SOCKADDR_IN6` within the buffer and `Byte` is always initialized for AF_INET6.
                        let octets = unsafe {
                            let sin6 = std::ptr::read_unaligned(sa.cast::<SOCKADDR_IN6>());
                            sin6.sin6_addr.u.Byte
                        };
                        let ip = std::net::Ipv6Addr::from(octets);
                        if !ip.is_unspecified() && (is_loopback || !ip.is_loopback()) {
                            if !is_ipv6_link_local(ip) {
                                if primary_v6.is_none() {
                                    primary_v6 = Some(ip);
                                }
                            } else if fallback_v6.is_none() {
                                fallback_v6 = Some(ip);
                            }
                        }
                    }
                }
                unicast = u.next;
            }
            out.push(NetworkInterface {
                index,
                name,
                is_up,
                ipv4: primary_v4.or(fallback_v4),
                ipv6: primary_v6.or(fallback_v6),
            });
        }
        current = node.next;
    }
    out.sort_by_key(|nic| nic.index);
    out
}

#[cfg(target_os = "linux")]
pub fn discover_all_network_interfaces() -> Vec<NetworkInterface> {
    let run = |args: &[&str]| -> String {
        run_command_stdout_with_timeout("ip", args, true, Duration::from_secs(2))
            .unwrap_or_default()
    };
    parse_linux_network_interfaces(
        &run(&["-o", "addr", "show"]),
        &run(&["-o", "link", "show"]),
    )
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn discover_all_network_interfaces() -> Vec<NetworkInterface> {
    Vec::new()
}

#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub(crate) fn parse_linux_network_interfaces(
    addr_out: &str,
    link_out: &str,
) -> Vec<NetworkInterface> {
    let mut by_name: std::collections::HashMap<String, (u32, bool, Option<Ipv4Addr>, Option<Ipv4Addr>, Option<std::net::Ipv6Addr>, Option<std::net::Ipv6Addr>)> =
        std::collections::HashMap::new();
    for line in link_out.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.len() < 3 {
            continue;
        }
        let idx = tokens[0].trim_end_matches(':').parse::<u32>().unwrap_or(0);
        let iface = tokens[1]
            .trim_end_matches(':')
            .split('@')
            .next()
            .unwrap_or("");
        if idx == 0 || iface.is_empty() {
            continue;
        }
        let flags = tokens[2].trim_matches(['<', '>']);
        let is_up = flags.split(',').any(|f| f == "UP")
            && !flags.split(',').any(|f| f == "NO-CARRIER");
        by_name
            .entry(iface.to_owned())
            .or_insert((idx, is_up, None, None, None, None));
    }
    for line in addr_out.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.len() < 4 {
            continue;
        }
        let idx = tokens[0].trim_end_matches(':').parse::<u32>().unwrap_or(0);
        let iface = tokens[1]
            .trim_end_matches(':')
            .split('@')
            .next()
            .unwrap_or("");
        if iface.is_empty() {
            continue;
        }
        let is_loopback = iface == "lo";
        let entry = by_name
            .entry(iface.to_owned())
            .or_insert((idx, true, None, None, None, None));
        if entry.0 == 0 && idx != 0 {
            entry.0 = idx;
        }
        if let Some(pos) = tokens.iter().position(|&t| t == "inet") {
            if let Some(cidr) = tokens.get(pos + 1) {
                let ip_str = cidr.split('/').next().unwrap_or(cidr);
                if let Ok(ip) = ip_str.parse::<Ipv4Addr>() {
                    if !ip.is_unspecified() && (is_loopback || !ip.is_loopback()) {
                        if !ip.is_link_local() {
                            if entry.2.is_none() {
                                entry.2 = Some(ip);
                            }
                        } else if entry.3.is_none() {
                            entry.3 = Some(ip);
                        }
                    }
                }
            }
        } else if let Some(pos) = tokens.iter().position(|&t| t == "inet6") {
            if let Some(cidr) = tokens.get(pos + 1) {
                let ip_str = cidr.split('/').next().unwrap_or(cidr);
                if let Ok(ip) = ip_str.parse::<std::net::Ipv6Addr>() {
                    if !ip.is_unspecified() && (is_loopback || !ip.is_loopback()) {
                        if !is_ipv6_link_local(ip) {
                            if entry.4.is_none() {
                                entry.4 = Some(ip);
                            }
                        } else if entry.5.is_none() {
                            entry.5 = Some(ip);
                        }
                    }
                }
            }
        }
    }
    let mut out: Vec<NetworkInterface> = by_name
        .into_iter()
        .filter(|(_, (idx, ..))| *idx != 0)
        .map(|(name, (index, is_up, p4, f4, p6, f6))| NetworkInterface {
            index,
            name,
            is_up,
            ipv4: p4.or(f4),
            ipv6: p6.or(f6),
        })
        .collect();
    out.sort_by_key(|nic| nic.index);
    out
}

#[cfg(windows)]
#[allow(dead_code)]
pub(crate) fn dial_via_nic(
    dest: SocketAddr,
    selector: &NicSelector,
    available: &[NetworkInterface],
    timeout: Duration,
    stop: &AtomicBool,
) -> std::io::Result<TcpStream> {
    use std::os::windows::io::{FromRawSocket, RawSocket};
    use windows_sys::Win32::Networking::WinSock::{
        bind, closesocket, connect, getsockopt, ioctlsocket, select, setsockopt, socket,
        WSAGetLastError, AF_INET, AF_INET6, FD_SET, FIONBIO, IN6_ADDR, IN6_ADDR_0, INVALID_SOCKET,
        IN_ADDR, IN_ADDR_0, IPPROTO_IP, IPPROTO_IPV6, IPPROTO_TCP, SOCKADDR, SOCKADDR_IN,
        SOCKADDR_IN6, SOCKADDR_IN6_0, SOCKET, SOCK_STREAM, SOL_SOCKET, SO_ERROR, TIMEVAL,
        WSAEWOULDBLOCK,
    };

    let nic = resolve_selected_nic(selector, available)?;
    if nic.index == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AddrNotAvailable,
            "selected network adapter has invalid interface index 0",
        ));
    }
    ensure_winsock()?;

    struct Guard(SOCKET);
    impl Drop for Guard {
        fn drop(&mut self) {
            if self.0 != INVALID_SOCKET {
                // SAFETY: `self.0` is an owned WinSock handle not yet transferred.
                unsafe {
                    closesocket(self.0);
                }
            }
        }
    }

    let family = match dest {
        SocketAddr::V4(_) => AF_INET as i32,
        SocketAddr::V6(_) => AF_INET6 as i32,
    };
    // SAFETY: Creating a TCP socket for the selected address family after `WSAStartup`.
    let raw = unsafe { socket(family, SOCK_STREAM as i32, IPPROTO_TCP as i32) };
    if raw == INVALID_SOCKET {
        return Err(std::io::Error::last_os_error());
    }
    let mut guard = Guard(raw);

    match dest {
        SocketAddr::V4(_) => {
            let opt_bytes = encode_windows_ipv4_unicast_if(nic.index);
            // SAFETY: `raw` is a valid IPv4 socket and `opt_bytes` is a 4-byte big-endian interface index for `IP_UNICAST_IF`.
            if unsafe {
                setsockopt(
                    raw,
                    IPPROTO_IP as i32,
                    WIN_IP_UNICAST_IF,
                    opt_bytes.as_ptr(),
                    opt_bytes.len() as i32,
                )
            } != 0
            {
                return Err(std::io::Error::last_os_error());
            }
            if let Some(local_v4) = nic.ipv4 {
                let local = SOCKADDR_IN {
                    sin_family: AF_INET,
                    sin_port: 0,
                    sin_addr: IN_ADDR {
                        S_un: IN_ADDR_0 {
                            S_addr: u32::from_ne_bytes(local_v4.octets()),
                        },
                    },
                    sin_zero: [0; 8],
                };
                // SAFETY: `local` is a valid initialized `SOCKADDR_IN`.
                if unsafe {
                    bind(
                        raw,
                        (&local as *const SOCKADDR_IN).cast::<SOCKADDR>(),
                        std::mem::size_of::<SOCKADDR_IN>() as i32,
                    )
                } != 0
                {
                    return Err(std::io::Error::last_os_error());
                }
            }
        }
        SocketAddr::V6(_) => {
            let opt_bytes = encode_windows_ipv6_unicast_if(nic.index);
            // SAFETY: `raw` is a valid IPv6 socket and `opt_bytes` is a 4-byte host-endian interface index for `IPV6_UNICAST_IF`.
            if unsafe {
                setsockopt(
                    raw,
                    IPPROTO_IPV6 as i32,
                    WIN_IPV6_UNICAST_IF,
                    opt_bytes.as_ptr(),
                    opt_bytes.len() as i32,
                )
            } != 0
            {
                return Err(std::io::Error::last_os_error());
            }
            if let Some(local_v6) = nic.ipv6 {
                let local = SOCKADDR_IN6 {
                    sin6_family: AF_INET6,
                    sin6_port: 0,
                    sin6_flowinfo: 0,
                    sin6_addr: IN6_ADDR {
                        u: IN6_ADDR_0 {
                            Byte: local_v6.octets(),
                        },
                    },
                    Anonymous: SOCKADDR_IN6_0 {
                        sin6_scope_id: if is_ipv6_link_local(local_v6) {
                            nic.index
                        } else {
                            0
                        },
                    },
                };
                // SAFETY: `local` is a valid initialized `SOCKADDR_IN6`.
                if unsafe {
                    bind(
                        raw,
                        (&local as *const SOCKADDR_IN6).cast::<SOCKADDR>(),
                        std::mem::size_of::<SOCKADDR_IN6>() as i32,
                    )
                } != 0
                {
                    return Err(std::io::Error::last_os_error());
                }
            }
        }
    }

    let mut nonblocking: u32 = 1;
    // SAFETY: `raw` is valid and `nonblocking` is a writable `u32` flag for `FIONBIO`.
    if unsafe { ioctlsocket(raw, FIONBIO, &mut nonblocking) } != 0 {
        return Err(std::io::Error::last_os_error());
    }

    let rc = match dest {
        SocketAddr::V4(dest_v4) => {
            let remote = SOCKADDR_IN {
                sin_family: AF_INET,
                sin_port: dest_v4.port().to_be(),
                sin_addr: IN_ADDR {
                    S_un: IN_ADDR_0 {
                        S_addr: u32::from_ne_bytes(dest_v4.ip().octets()),
                    },
                },
                sin_zero: [0; 8],
            };
            // SAFETY: `remote` is a valid initialized `SOCKADDR_IN`.
            unsafe {
                connect(
                    raw,
                    (&remote as *const SOCKADDR_IN).cast::<SOCKADDR>(),
                    std::mem::size_of::<SOCKADDR_IN>() as i32,
                )
            }
        }
        SocketAddr::V6(dest_v6) => {
            let remote = SOCKADDR_IN6 {
                sin6_family: AF_INET6,
                sin6_port: dest_v6.port().to_be(),
                sin6_flowinfo: dest_v6.flowinfo(),
                sin6_addr: IN6_ADDR {
                    u: IN6_ADDR_0 {
                        Byte: dest_v6.ip().octets(),
                    },
                },
                Anonymous: SOCKADDR_IN6_0 {
                    sin6_scope_id: dest_v6.scope_id(),
                },
            };
            // SAFETY: `remote` is a valid initialized `SOCKADDR_IN6`.
            unsafe {
                connect(
                    raw,
                    (&remote as *const SOCKADDR_IN6).cast::<SOCKADDR>(),
                    std::mem::size_of::<SOCKADDR_IN6>() as i32,
                )
            }
        }
    };

    if rc != 0 {
        // SAFETY: Reading thread-local WinSock error code right after `connect`.
        let err = unsafe { WSAGetLastError() };
        if err != WSAEWOULDBLOCK {
            return Err(std::io::Error::from_raw_os_error(err));
        }
        let deadline = Instant::now() + timeout;
        loop {
            if stop.load(Ordering::Relaxed) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "cancelled",
                ));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(std::io::Error::from(std::io::ErrorKind::TimedOut));
            }
            let slice = remaining.min(Duration::from_millis(50));
            let mut write_set = FD_SET {
                fd_count: 1,
                fd_array: [0; 64],
            };
            write_set.fd_array[0] = raw;
            let mut except_set = write_set;
            let tv = TIMEVAL {
                tv_sec: slice.as_secs() as i32,
                tv_usec: slice.subsec_micros() as i32,
            };
            // SAFETY: `write_set`, `except_set`, and `tv` are initialized WinSock structures.
            let ready = unsafe {
                select(
                    0,
                    std::ptr::null_mut(),
                    &mut write_set,
                    &mut except_set,
                    &tv,
                )
            };
            if ready < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if ready == 0 {
                continue;
            }
            let mut so_err: i32 = 0;
            let mut len = std::mem::size_of::<i32>() as i32;
            // SAFETY: `so_err` and `len` are valid writable outputs for `SO_ERROR`.
            if unsafe {
                getsockopt(
                    raw,
                    SOL_SOCKET,
                    SO_ERROR,
                    (&mut so_err as *mut i32).cast(),
                    &mut len,
                )
            } != 0
            {
                return Err(std::io::Error::last_os_error());
            }
            if so_err != 0 {
                return Err(std::io::Error::from_raw_os_error(so_err));
            }
            if except_set.fd_count > 0 && write_set.fd_count == 0 {
                return Err(std::io::Error::from(std::io::ErrorKind::ConnectionRefused));
            }
            break;
        }
    }

    let mut blocking: u32 = 0;
    // SAFETY: Restoring blocking mode on the connected WinSock handle.
    if unsafe { ioctlsocket(raw, FIONBIO, &mut blocking) } != 0 {
        return Err(std::io::Error::last_os_error());
    }

    let socket_handle = guard.0;
    guard.0 = INVALID_SOCKET;
    // SAFETY: Ownership of `socket_handle` is uniquely transferred to `TcpStream`.
    Ok(unsafe { TcpStream::from_raw_socket(socket_handle as RawSocket) })
}

#[cfg(unix)]
#[allow(dead_code)]
pub(crate) fn dial_via_nic(
    dest: SocketAddr,
    selector: &NicSelector,
    available: &[NetworkInterface],
    timeout: Duration,
    stop: &AtomicBool,
) -> std::io::Result<TcpStream> {
    use std::os::unix::io::FromRawFd;

    let nic = resolve_selected_nic(selector, available)?;
    struct Guard(libc::c_int);
    impl Drop for Guard {
        fn drop(&mut self) {
            if self.0 >= 0 {
                // SAFETY: `self.0` is an owned open file descriptor.
                unsafe {
                    libc::close(self.0);
                }
            }
        }
    }

    let family = match dest {
        SocketAddr::V4(_) => libc::AF_INET,
        SocketAddr::V6(_) => libc::AF_INET6,
    };
    // SAFETY: Creating a TCP socket for the requested address family.
    let fd = unsafe { libc::socket(family, libc::SOCK_STREAM, libc::IPPROTO_TCP) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut guard = Guard(fd);

    #[cfg(target_os = "linux")]
    {
        let name = std::ffi::CString::new(nic.name.as_str()).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "network interface name contains NUL",
            )
        })?;
        // SAFETY: `fd` is valid and `name` is a NUL-terminated C string.
        if unsafe {
            libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_BINDTODEVICE,
                name.as_ptr().cast(),
                name.as_bytes_with_nul().len() as libc::socklen_t,
            )
        } != 0
        {
            return Err(std::io::Error::last_os_error());
        }
    }

    match dest {
        SocketAddr::V4(_) => {
            if let Some(local_v4) = nic.ipv4 {
                // SAFETY: Zero-initializing C `sockaddr_in`.
                let mut local: libc::sockaddr_in = unsafe { std::mem::zeroed() };
                local.sin_family = libc::AF_INET as libc::sa_family_t;
                local.sin_port = 0;
                local.sin_addr = libc::in_addr {
                    s_addr: u32::from_ne_bytes(local_v4.octets()),
                };
                // SAFETY: `local` is a valid initialized `sockaddr_in`.
                if unsafe {
                    libc::bind(
                        fd,
                        (&local as *const libc::sockaddr_in).cast::<libc::sockaddr>(),
                        std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
                    )
                } != 0
                {
                    return Err(std::io::Error::last_os_error());
                }
            }
        }
        SocketAddr::V6(_) => {
            if let Some(local_v6) = nic.ipv6 {
                // SAFETY: Zero-initializing C `sockaddr_in6`.
                let mut local: libc::sockaddr_in6 = unsafe { std::mem::zeroed() };
                local.sin6_family = libc::AF_INET6 as libc::sa_family_t;
                local.sin6_port = 0;
                local.sin6_addr = libc::in6_addr {
                    s6_addr: local_v6.octets(),
                };
                local.sin6_scope_id = if is_ipv6_link_local(local_v6) {
                    nic.index
                } else {
                    0
                };
                // SAFETY: `local` is a valid initialized `sockaddr_in6`.
                if unsafe {
                    libc::bind(
                        fd,
                        (&local as *const libc::sockaddr_in6).cast::<libc::sockaddr>(),
                        std::mem::size_of::<libc::sockaddr_in6>() as libc::socklen_t,
                    )
                } != 0
                {
                    return Err(std::io::Error::last_os_error());
                }
            }
        }
    }

    // SAFETY: Reading and setting `O_NONBLOCK` on owned `fd`.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(std::io::Error::last_os_error());
    }

    let rc = match dest {
        SocketAddr::V4(dest_v4) => {
            // SAFETY: Zero-initializing C `sockaddr_in`.
            let mut remote: libc::sockaddr_in = unsafe { std::mem::zeroed() };
            remote.sin_family = libc::AF_INET as libc::sa_family_t;
            remote.sin_port = dest_v4.port().to_be();
            remote.sin_addr = libc::in_addr {
                s_addr: u32::from_ne_bytes(dest_v4.ip().octets()),
            };
            // SAFETY: `remote` is a valid initialized `sockaddr_in`.
            unsafe {
                libc::connect(
                    fd,
                    (&remote as *const libc::sockaddr_in).cast::<libc::sockaddr>(),
                    std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
                )
            }
        }
        SocketAddr::V6(dest_v6) => {
            // SAFETY: Zero-initializing C `sockaddr_in6`.
            let mut remote: libc::sockaddr_in6 = unsafe { std::mem::zeroed() };
            remote.sin6_family = libc::AF_INET6 as libc::sa_family_t;
            remote.sin6_port = dest_v6.port().to_be();
            remote.sin6_flowinfo = dest_v6.flowinfo();
            remote.sin6_addr = libc::in6_addr {
                s6_addr: dest_v6.ip().octets(),
            };
            remote.sin6_scope_id = dest_v6.scope_id();
            // SAFETY: `remote` is a valid initialized `sockaddr_in6`.
            unsafe {
                libc::connect(
                    fd,
                    (&remote as *const libc::sockaddr_in6).cast::<libc::sockaddr>(),
                    std::mem::size_of::<libc::sockaddr_in6>() as libc::socklen_t,
                )
            }
        }
    };

    if rc != 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::EINPROGRESS) {
            return Err(err);
        }
        let deadline = Instant::now() + timeout;
        loop {
            if stop.load(Ordering::Relaxed) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "cancelled",
                ));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(std::io::Error::from(std::io::ErrorKind::TimedOut));
            }
            let slice_ms = remaining.min(Duration::from_millis(50)).as_millis() as libc::c_int;
            let mut pfd = libc::pollfd {
                fd,
                events: libc::POLLOUT,
                revents: 0,
            };
            // SAFETY: `pfd` points to a valid single `pollfd` struct.
            let ready = unsafe { libc::poll(&mut pfd, 1, slice_ms.max(1)) };
            if ready < 0 {
                let err = std::io::Error::last_os_error();
                if err.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(err);
            }
            if ready == 0 {
                continue;
            }
            let mut so_err: libc::c_int = 0;
            let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
            // SAFETY: `so_err` and `len` are valid writable outputs for `SO_ERROR`.
            if unsafe {
                libc::getsockopt(
                    fd,
                    libc::SOL_SOCKET,
                    libc::SO_ERROR,
                    (&mut so_err as *mut libc::c_int).cast(),
                    &mut len,
                )
            } != 0
            {
                return Err(std::io::Error::last_os_error());
            }
            if so_err != 0 {
                return Err(std::io::Error::from_raw_os_error(so_err));
            }
            break;
        }
    }

    // SAFETY: Restoring original blocking flags on owned `fd`.
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags & !libc::O_NONBLOCK) } < 0 {
        return Err(std::io::Error::last_os_error());
    }

    let raw_fd = guard.0;
    guard.0 = -1;
    // SAFETY: Ownership of `raw_fd` is uniquely transferred to `TcpStream`.
    Ok(unsafe { TcpStream::from_raw_fd(raw_fd) })
}

#[cfg(not(any(windows, unix)))]
#[allow(dead_code)]
pub(crate) fn dial_via_nic(
    _dest: SocketAddr,
    selector: &NicSelector,
    available: &[NetworkInterface],
    _timeout: Duration,
    _stop: &AtomicBool,
) -> std::io::Result<TcpStream> {
    let _ = resolve_selected_nic(selector, available)?;
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "NIC binding is not supported on this platform",
    ))
}

#[cfg(windows)]
fn bind_udp_via_uplink(uplink: &PhysicalUplink) -> std::io::Result<UdpSocket> {
    use std::os::windows::io::{FromRawSocket, RawSocket};
    use windows_sys::Win32::Networking::WinSock::{
        bind, closesocket, setsockopt, socket, AF_INET, INVALID_SOCKET, IN_ADDR, IN_ADDR_0,
        IPPROTO_IP, IPPROTO_UDP, SOCKADDR, SOCKADDR_IN, SOCK_DGRAM,
    };

    const IP_UNICAST_IF: i32 = 31;

    ensure_winsock()?;
    // SAFETY: Creating a standard IPv4 UDP socket.
    let raw = unsafe { socket(AF_INET as i32, SOCK_DGRAM as i32, IPPROTO_UDP as i32) };
    if raw == INVALID_SOCKET {
        return Err(std::io::Error::last_os_error());
    }
    let if_be: u32 = uplink.index.to_be();
    // SAFETY: `raw` is valid and `if_be` is a 4-byte network-order interface index.
    if unsafe {
        setsockopt(
            raw,
            IPPROTO_IP as i32,
            IP_UNICAST_IF,
            (&if_be as *const u32).cast(),
            std::mem::size_of::<u32>() as i32,
        )
    } != 0
    {
        let err = std::io::Error::last_os_error();
        // SAFETY: Closing failed socket before returning.
        unsafe {
            closesocket(raw);
        }
        return Err(err);
    }
    let local = SOCKADDR_IN {
        sin_family: AF_INET,
        sin_port: 0,
        sin_addr: IN_ADDR {
            S_un: IN_ADDR_0 {
                S_addr: u32::from_ne_bytes(uplink.ipv4.octets()),
            },
        },
        sin_zero: [0; 8],
    };
    // SAFETY: `local` is a valid initialized `SOCKADDR_IN`.
    if unsafe {
        bind(
            raw,
            (&local as *const SOCKADDR_IN).cast::<SOCKADDR>(),
            std::mem::size_of::<SOCKADDR_IN>() as i32,
        )
    } != 0
    {
        let err = std::io::Error::last_os_error();
        // SAFETY: Closing failed socket before returning.
        unsafe {
            closesocket(raw);
        }
        return Err(err);
    }
    // SAFETY: Ownership of `raw` is uniquely transferred to `UdpSocket`.
    Ok(unsafe { UdpSocket::from_raw_socket(raw as RawSocket) })
}

#[cfg(not(windows))]
fn bind_udp_via_uplink(uplink: &PhysicalUplink) -> std::io::Result<UdpSocket> {
    let socket = UdpSocket::bind((uplink.ipv4, 0))?;
    #[cfg(target_os = "linux")]
    if let Ok(name) = std::ffi::CString::new(uplink.name.as_str()) {
        use std::os::unix::io::AsRawFd;
        // SAFETY: `socket` is a valid open UDP fd and `name` is NUL-terminated.
        if unsafe {
            libc::setsockopt(
                socket.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_BINDTODEVICE,
                name.as_ptr().cast(),
                name.as_bytes_with_nul().len() as libc::socklen_t,
            )
        } != 0
        {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(socket)
}

pub(crate) fn encode_dns_a_query(host: &str, txid: u16) -> Option<Vec<u8>> {
    let trimmed = host.trim().trim_end_matches('.');
    if trimmed.is_empty() || trimmed.len() > 253 {
        return None;
    }
    let mut packet = Vec::with_capacity(64);
    packet.extend_from_slice(&txid.to_be_bytes());
    packet.extend_from_slice(&[0x01, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
    for label in trimmed.split('.') {
        if label.is_empty() || label.len() > 63 {
            return None;
        }
        packet.push(label.len() as u8);
        packet.extend_from_slice(label.as_bytes());
    }
    packet.push(0);
    packet.extend_from_slice(&[0x00, 0x01, 0x00, 0x01]);
    Some(packet)
}



pub(crate) fn decode_dns_a_response_for_host(
    packet: &[u8],
    expected_txid: u16,
    expected_host: Option<&str>,
) -> Vec<Ipv4Addr> {
    if packet.len() < 12 {
        return Vec::new();
    }
    if u16::from_be_bytes([packet[0], packet[1]]) != expected_txid {
        return Vec::new();
    }
    let flags = u16::from_be_bytes([packet[2], packet[3]]);
    if (flags & 0x8000) == 0 || (flags & 0x000f) != 0 {
        return Vec::new();
    }
    let qdcount = u16::from_be_bytes([packet[4], packet[5]]) as usize;
    let ancount = u16::from_be_bytes([packet[6], packet[7]]) as usize;
    let mut pos = 12usize;
    let read_name = |mut idx: usize| -> Option<(String, usize)> {
        let mut labels = Vec::new();
        let mut jumped = false;
        let mut end_idx = idx;
        let mut steps = 0usize;
        while idx < packet.len() && steps < 128 {
            steps += 1;
            let len = packet[idx];
            if len == 0 {
                if !jumped {
                    end_idx = idx + 1;
                }
                return Some((labels.join("."), end_idx));
            }
            if (len & 0xc0) == 0xc0 {
                if idx + 1 >= packet.len() {
                    return None;
                }
                if !jumped {
                    end_idx = idx + 2;
                    jumped = true;
                }
                let ptr = (usize::from(len & 0x3f) << 8) | usize::from(packet[idx + 1]);
                if ptr >= packet.len() {
                    return None;
                }
                idx = ptr;
                continue;
            }
            if (len & 0xc0) != 0 {
                return None;
            }
            let start = idx + 1;
            let next = start.checked_add(usize::from(len))?;
            if next > packet.len() {
                return None;
            }
            labels.push(String::from_utf8_lossy(&packet[start..next]).into_owned());
            idx = next;
        }
        None
    };
    let skip_name = |mut idx: usize| -> Option<usize> {
        let mut steps = 0usize;
        while idx < packet.len() && steps < 128 {
            steps += 1;
            let len = packet[idx];
            if len == 0 {
                return Some(idx + 1);
            }
            if (len & 0xc0) == 0xc0 {
                if idx + 1 >= packet.len() {
                    return None;
                }
                return Some(idx + 2);
            }
            if (len & 0xc0) != 0 {
                return None;
            }
            idx = idx.checked_add(1 + usize::from(len))?;
        }
        None
    };
    if let Some(expected) = expected_host {
        if qdcount == 0 {
            return Vec::new();
        }
        let expected_norm = expected.trim().trim_end_matches('.');
        let Some((qname, _)) = read_name(pos) else {
            return Vec::new();
        };
        if !qname.eq_ignore_ascii_case(expected_norm) {
            return Vec::new();
        }
    }
    for _ in 0..qdcount {
        let Some(next) = skip_name(pos) else {
            return Vec::new();
        };
        if next + 4 > packet.len() {
            return Vec::new();
        }
        pos = next + 4;
    }
    let mut results = Vec::new();
    for _ in 0..ancount.min(32) {
        let Some(next) = skip_name(pos) else {
            break;
        };
        if next + 10 > packet.len() {
            break;
        }
        let rtype = u16::from_be_bytes([packet[next], packet[next + 1]]);
        let rclass = u16::from_be_bytes([packet[next + 2], packet[next + 3]]);
        let rdlength = u16::from_be_bytes([packet[next + 8], packet[next + 9]]) as usize;
        let rdata_start = next + 10;
        let Some(rdata_end) = rdata_start.checked_add(rdlength) else {
            break;
        };
        if rdata_end > packet.len() {
            break;
        }
        if rtype == 1 && rclass == 1 && rdlength == 4 {
            let ip = Ipv4Addr::new(
                packet[rdata_start],
                packet[rdata_start + 1],
                packet[rdata_start + 2],
                packet[rdata_start + 3],
            );
            if !ip.is_unspecified() && !is_fake_ip(ip) && !results.contains(&ip) {
                results.push(ip);
            }
        }
        pos = rdata_end;
    }
    results
}

fn dns_fallback_servers(gateway: Ipv4Addr, airgapped: bool) -> Vec<Ipv4Addr> {
    if airgapped {
        vec![gateway]
    } else {
        vec![gateway, Ipv4Addr::new(1, 1, 1, 1), Ipv4Addr::new(8, 8, 8, 8)]
    }
}

pub(crate) fn resolve_ipv4_for_uplink(
    host: &str,
    port: u16,
    uplink: &PhysicalUplink,
    stop: &AtomicBool,
) -> Vec<SocketAddrV4> {
    let bare = host.trim().trim_matches(['[', ']']);
    if let Ok(v4) = bare.parse::<Ipv4Addr>() {
        return vec![SocketAddrV4::new(v4, port)];
    }
    if bare.parse::<IpAddr>().is_ok() {
        return Vec::new();
    }
    let mut os_v4 = Vec::new();
    let mut saw_fake = false;
    if let Ok(addrs) = (bare, port).to_socket_addrs() {
        for addr in addrs.take(8) {
            if let SocketAddr::V4(v4) = addr {
                if is_fake_ip(*v4.ip()) {
                    saw_fake = true;
                } else if !os_v4.contains(&v4) {
                    os_v4.push(v4);
                }
            }
        }
    }
    if !os_v4.is_empty() && !saw_fake {
        return os_v4;
    }
    if let Ok(socket) = bind_udp_via_uplink(uplink) {
        let _ = socket.set_read_timeout(Some(Duration::from_millis(800)));
        let _ = socket.set_write_timeout(Some(Duration::from_millis(500)));
        let servers = dns_fallback_servers(
            uplink.gateway,
            crate::enterprise_policy::current().is_airgapped(),
        );
        for dns_ip in servers {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            if dns_ip.is_unspecified() {
                continue;
            }
            let mut tx_bytes = [0u8; 2];
            rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut tx_bytes);
            let txid = u16::from_be_bytes(tx_bytes);
            let Some(query) = encode_dns_a_query(bare, txid) else {
                break;
            };
            let target = SocketAddrV4::new(dns_ip, 53);
            if socket.send_to(&query, target).is_err() {
                continue;
            }
            let mut buf = [0u8; 512];
            for _ in 0..4 {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                match socket.recv_from(&mut buf) {
                    Ok((len, from)) => {
                        if from != SocketAddr::V4(target) {
                            continue;
                        }
                        let ips = decode_dns_a_response_for_host(&buf[..len], txid, Some(bare));
                        if !ips.is_empty() {
                            return ips
                                .into_iter()
                                .map(|ip| SocketAddrV4::new(ip, port))
                                .collect();
                        }
                    }
                    Err(_) => break,
                }
            }
        }
    }
    os_v4
}

fn percent_decode(input: &str) -> Zeroizing<String> {
    let bytes = input.as_bytes();
    let mut decoded = Zeroizing::new(Vec::with_capacity(bytes.len()));
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                decoded.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
        }
        decoded.push(bytes[i]);
        i += 1;
    }
    Zeroizing::new(String::from_utf8_lossy(&decoded).into_owned())
}

pub(crate) fn parse_proxy_url(raw: &str, bypass: &str) -> Vec<SystemProxyCandidate> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let (explicit_scheme, candidate_url) = if trimmed.contains("://") {
        (true, trimmed.to_owned())
    } else {
        (false, format!("http://{trimmed}"))
    };
    let Ok(parsed) = url::Url::parse(&candidate_url) else {
        return Vec::new();
    };
    let Some(host) = parsed.host_str().filter(|h| !h.is_empty()) else {
        return Vec::new();
    };
    let Some(port) = parsed.port_or_known_default().filter(|&p| p > 0) else {
        return Vec::new();
    };
    let user = percent_decode(parsed.username()).as_str().to_owned();
    let password = percent_decode(parsed.password().unwrap_or_default());
    let host_owned = host.trim_matches(['[', ']']).to_owned();
    let mut out = Vec::new();
    if explicit_scheme {
        let (kind, remote_dns, label_kind) = match parsed.scheme().to_ascii_lowercase().as_str() {
            "socks5" | "socks5h" | "socks" => (ProxyKind::Socks5, true, "SOCKS5"),
            "socks4" | "socks4a" => (ProxyKind::Socks4, true, "SOCKS4a"),
            "http" => (ProxyKind::Http, false, "HTTP CONNECT"),
            _ => return Vec::new(),
        };
        out.push(SystemProxyCandidate {
            route: ProxyRoute {
                enabled: true,
                kind,
                host: host_owned.clone(),
                port,
                user,
                remote_dns,
                bypass: normalize_proxy_bypass(bypass),
            },
            password,
            label: format!("{label_kind} {host_owned}:{port}"),
        });
    } else {
        out.push(SystemProxyCandidate {
            route: ProxyRoute {
                enabled: true,
                kind: ProxyKind::Http,
                host: host_owned.clone(),
                port,
                user: user.clone(),
                remote_dns: false,
                bypass: normalize_proxy_bypass(bypass),
            },
            password: password.clone(),
            label: format!("HTTP CONNECT {host_owned}:{port}"),
        });
        out.push(SystemProxyCandidate {
            route: ProxyRoute {
                enabled: true,
                kind: ProxyKind::Socks5,
                host: host_owned.clone(),
                port,
                user,
                remote_dns: true,
                bypass: normalize_proxy_bypass(bypass),
            },
            password,
            label: format!("SOCKS5 {host_owned}:{port}"),
        });
    }
    out
}

pub(crate) fn parse_windows_proxy_server(
    proxy_server: &str,
    proxy_override: &str,
) -> Vec<SystemProxyCandidate> {
    let trimmed = proxy_server.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let bypass = normalize_proxy_bypass(proxy_override);
    let mut out = Vec::new();
    if trimmed.contains('=') {
        let mut entries: Vec<(&str, &str)> = Vec::new();
        for part in trimmed.split(';') {
            let part = part.trim();
            if let Some((proto, addr)) = part.split_once('=') {
                entries.push((proto.trim(), addr.trim()));
            }
        }
        for wanted in ["socks", "https", "http"] {
            for (proto, addr) in &entries {
                if proto.eq_ignore_ascii_case(wanted) {
                    let prefixed = if addr.contains("://") {
                        (*addr).to_owned()
                    } else if wanted == "socks" {
                        format!("socks5://{addr}")
                    } else {
                        format!("http://{addr}")
                    };
                    out.extend(parse_proxy_url(&prefixed, &bypass));
                }
            }
        }
    } else {
        out.extend(parse_proxy_url(trimmed, &bypass));
    }
    out
}

fn normalize_proxy_bypass(raw: &str) -> String {
    raw.split([';', ',', '\n'])
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(|entry| {
            if entry.eq_ignore_ascii_case("<local>") {
                "<local>"
            } else if entry == "*" {
                "*"
            } else {
                entry.trim_start_matches('*')
            }
        })
        .filter(|entry| !entry.is_empty())
        .collect::<Vec<_>>()
        .join(",")
}

fn system_proxy_bypasses(route: &ProxyRoute, host: &str) -> bool {
    let bare = host.trim().trim_matches(['[', ']']);
    if route
        .bypass
        .split([',', ';', '\n'])
        .any(|entry| entry.trim().eq_ignore_ascii_case("<local>"))
        && !bare.contains('.')
        && !bare.contains(':')
    {
        return true;
    }
    route.bypasses(bare)
}

#[cfg(windows)]
fn discover_windows_registry_proxies() -> Vec<SystemProxyCandidate> {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
        REG_DWORD, REG_EXPAND_SZ, REG_SZ,
    };

    let subkey: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings\0"
        .encode_utf16()
        .collect();
    let mut hkey: HKEY = std::ptr::null_mut();
    // SAFETY: `subkey` is NUL-terminated UTF-16 and `hkey` is a valid output pointer.
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) } != 0 {
        return Vec::new();
    }
    struct KeyGuard(HKEY);
    impl Drop for KeyGuard {
        fn drop(&mut self) {
            // SAFETY: `self.0` is an open registry key handle.
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }
    let _guard = KeyGuard(hkey);

    let read_dword = |name: &str| -> Option<u32> {
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let mut kind: u32 = 0;
        let mut val: u32 = 0;
        let mut size: u32 = std::mem::size_of::<u32>() as u32;
        // SAFETY: `wide` is NUL-terminated UTF-16 and `val` has exact `REG_DWORD` size.
        let rc = unsafe {
            RegQueryValueExW(
                hkey,
                wide.as_ptr(),
                std::ptr::null_mut(),
                &mut kind,
                (&mut val as *mut u32).cast(),
                &mut size,
            )
        };
        (rc == 0 && kind == REG_DWORD).then_some(val)
    };
    let read_string = |name: &str| -> String {
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let mut kind: u32 = 0;
        let mut size: u32 = 0;
        // SAFETY: Querying registry value byte length first.
        let rc = unsafe {
            RegQueryValueExW(
                hkey,
                wide.as_ptr(),
                std::ptr::null_mut(),
                &mut kind,
                std::ptr::null_mut(),
                &mut size,
            )
        };
        if rc != 0 || size == 0 || size > 16_384 || (kind != REG_SZ && kind != REG_EXPAND_SZ) {
            return String::new();
        }
        let mut buf = vec![0u16; (size as usize).div_ceil(2)];
        let mut cap = (buf.len() * 2) as u32;
        // SAFETY: `buf` is properly aligned for UTF-16 and `cap` matches its byte length.
        let rc = unsafe {
            RegQueryValueExW(
                hkey,
                wide.as_ptr(),
                std::ptr::null_mut(),
                &mut kind,
                buf.as_mut_ptr().cast(),
                &mut cap,
            )
        };
        if rc != 0 {
            return String::new();
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..len])
    };

    if read_dword("ProxyEnable").unwrap_or(0) == 0 {
        return Vec::new();
    }
    let server = read_string("ProxyServer");
    let override_list = read_string("ProxyOverride");
    parse_windows_proxy_server(&server, &override_list)
}

#[cfg(target_os = "linux")]
fn discover_linux_gnome_proxies() -> Vec<SystemProxyCandidate> {
    let gsettings = |schema: &str, key: &str| -> Option<String> {
        let out = run_command_stdout_with_timeout(
            "gsettings",
            &["get", schema, key],
            false,
            Duration::from_secs(2),
        )?;
        Some(out.trim().trim_matches('\'').to_owned())
    };
    if gsettings("org.gnome.system.proxy", "mode").as_deref() != Some("manual") {
        return Vec::new();
    }
    let ignore_hosts = gsettings("org.gnome.system.proxy", "ignore-hosts")
        .map(|raw| {
            raw.trim_matches(['[', ']'])
                .split(',')
                .map(|s| s.trim().trim_matches('\''))
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(",")
        })
        .unwrap_or_default();
    let bypass = normalize_proxy_bypass(&ignore_hosts);
    let mut out = Vec::new();
    for (sub, scheme) in [("socks", "socks5"), ("https", "http"), ("http", "http")] {
        let schema = format!("org.gnome.system.proxy.{sub}");
        let host = gsettings(&schema, "host").unwrap_or_default();
        let port = gsettings(&schema, "port")
            .and_then(|v| v.parse::<u16>().ok())
            .unwrap_or(0);
        if !host.is_empty() && port > 0 {
            let formatted = if host.contains(':') {
                format!("{scheme}://[{host}]:{port}")
            } else {
                format!("{scheme}://{host}:{port}")
            };
            let mut candidates = parse_proxy_url(&formatted, &bypass);
            if sub == "http"
                && gsettings(&schema, "use-authentication").as_deref() == Some("true")
            {
                let user = gsettings(&schema, "authentication-user").unwrap_or_default();
                let password = Zeroizing::new(
                    gsettings(&schema, "authentication-password").unwrap_or_default(),
                );
                for c in &mut candidates {
                    c.route.user = user.clone();
                    c.password = password.clone();
                }
            }
            out.extend(candidates);
        }
    }
    out
}

pub(crate) fn discover_system_proxies() -> Vec<SystemProxyCandidate> {
    let mut out = Vec::new();
    let no_proxy = std::env::var("NO_PROXY")
        .or_else(|_| std::env::var("no_proxy"))
        .unwrap_or_default();
    let bypass = normalize_proxy_bypass(&no_proxy);
    for key in [
        "ALL_PROXY",
        "all_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
    ] {
        if let Ok(value) = std::env::var(key) {
            for candidate in parse_proxy_url(&value, &bypass) {
                if !out.iter().any(|existing: &SystemProxyCandidate| {
                    existing.route.kind == candidate.route.kind
                        && existing.route.host == candidate.route.host
                        && existing.route.port == candidate.route.port
                }) {
                    out.push(candidate);
                }
            }
        }
    }
    #[cfg(windows)]
    for candidate in discover_windows_registry_proxies() {
        if !out.iter().any(|existing: &SystemProxyCandidate| {
            existing.route.kind == candidate.route.kind
                && existing.route.host == candidate.route.host
                && existing.route.port == candidate.route.port
        }) {
            out.push(candidate);
        }
    }
    #[cfg(target_os = "linux")]
    for candidate in discover_linux_gnome_proxies() {
        if !out.iter().any(|existing: &SystemProxyCandidate| {
            existing.route.kind == candidate.route.kind
                && existing.route.host == candidate.route.host
                && existing.route.port == candidate.route.port
        }) {
            out.push(candidate);
        }
    }
    out
}

pub(crate) fn dial_via_system_proxy(
    candidate: &SystemProxyCandidate,
    host: &str,
    port: u16,
    timeout: Duration,
    stop: &AtomicBool,
) -> Result<TcpStream> {
    if stop.load(Ordering::Relaxed) {
        bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
    }
    if system_proxy_bypasses(&candidate.route, host) {
        bail!("System proxy {} bypassed for {host}", candidate.label);
    }
    let mut route = candidate.route.clone();
    route.bypass.clear();
    network_proxy::connect_explicit_route(&route, &candidate.password, host, port, timeout)
        .with_context(|| format!("System proxy {}", candidate.label))
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ServerKexInit {
    pub banner: String,
    pub kex_algorithms: Vec<String>,
    pub host_key_algorithms: Vec<String>,
    pub encryption_c2s: Vec<String>,
}

fn read_ssh_namelist(payload: &[u8], cursor: &mut usize) -> Result<Vec<String>> {
    if payload.len().saturating_sub(*cursor) < 4 {
        bail!("truncated SSH name-list length");
    }
    let len = u32::from_be_bytes(payload[*cursor..*cursor + 4].try_into().unwrap()) as usize;
    *cursor += 4;
    if payload.len().saturating_sub(*cursor) < len {
        bail!("truncated SSH name-list body");
    }
    let raw = std::str::from_utf8(&payload[*cursor..*cursor + len])
        .context("non-UTF-8 SSH name-list")?;
    *cursor += len;
    Ok(raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect())
}

pub(crate) fn parse_kexinit_payload(payload: &[u8]) -> Result<ServerKexInit> {
    if payload.len() < 17 {
        bail!("SSH_MSG_KEXINIT payload too short");
    }
    if payload[0] != 20 {
        bail!("unexpected SSH message type {} (expected 20)", payload[0]);
    }
    let mut cursor = 17;
    let kex_algorithms = read_ssh_namelist(payload, &mut cursor)?;
    let host_key_algorithms = read_ssh_namelist(payload, &mut cursor)?;
    let encryption_c2s = read_ssh_namelist(payload, &mut cursor)?;
    Ok(ServerKexInit {
        banner: String::new(),
        kex_algorithms,
        host_key_algorithms,
        encryption_c2s,
    })
}

pub(crate) fn parse_ssh_binary_packet_from_reader<R: std::io::Read>(
    reader: &mut R,
) -> Result<Vec<u8>> {
    let mut len_buf = [0u8; 4];
    reader
        .read_exact(&mut len_buf)
        .context("failed reading SSH packet length")?;
    let packet_len = u32::from_be_bytes(len_buf) as usize;
    if !(2..=65_536).contains(&packet_len) {
        bail!("invalid SSH binary packet length: {packet_len}");
    }
    let mut body = vec![0u8; packet_len];
    reader
        .read_exact(&mut body)
        .context("failed reading SSH binary packet body")?;
    let padding_len = usize::from(body[0]);
    if 1 + padding_len > packet_len {
        bail!("invalid SSH packet padding length: {padding_len}");
    }
    Ok(body[1..packet_len - padding_len].to_vec())
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn probe_server_kexinit(
    host: &str,
    port: u16,
    timeout: Duration,
) -> Result<ServerKexInit> {
    probe_server_kexinit_with_stop(host, port, timeout, &AtomicBool::new(false))
}

pub(crate) fn probe_server_kexinit_with_stop(
    host: &str,
    port: u16,
    timeout: Duration,
    stop: &AtomicBool,
) -> Result<ServerKexInit> {
    if stop.load(Ordering::Relaxed) {
        bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
    }
    let policy = crate::enterprise_policy::current();
    if !policy.allow_ssh || policy.preset == crate::enterprise_policy::Preset::Airgapped {
        bail!("KEX probe disabled by enterprise policy");
    }
    let bare = host.trim().trim_matches(['[', ']']);
    let capped = timeout.min(Duration::from_secs(2));
    let stream = if network_proxy::connection_uses_proxy(bare) {
        network_proxy::connect(host, port, capped)
            .with_context(|| format!("KEX probe proxy connect failed for {bare}:{port}"))?
    } else {
        let addrs = (bare, port)
            .to_socket_addrs()
            .with_context(|| format!("failed resolving {bare}:{port}"))?;
        network_proxy::dial_addresses(addrs, capped, || {
            if stop.load(Ordering::Relaxed) {
                bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
            }
            Ok(())
        })
        .with_context(|| format!("KEX probe TCP connect failed for {bare}:{port}"))?
    };
    probe_server_kexinit_on_stream(stream, capped, stop)
}

pub(crate) fn probe_server_kexinit_on_stream(
    mut stream: TcpStream,
    timeout: Duration,
    stop: &AtomicBool,
) -> Result<ServerKexInit> {
    use std::io::{BufRead, BufReader, Write};

    let capped = timeout.min(Duration::from_secs(2));
    let _ = stream.set_read_timeout(Some(capped));
    let _ = stream.set_write_timeout(Some(capped));

    let mut reader = BufReader::new(stream.try_clone()?);
    let mut banner = String::new();
    let mut total_banner_bytes = 0usize;
    for _ in 0..32 {
        if stop.load(Ordering::Relaxed) {
            bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
        }
        let mut line = String::new();
        let read = reader.read_line(&mut line)?;
        if read == 0 {
            bail!("EOF before SSH server banner");
        }
        total_banner_bytes += read;
        if total_banner_bytes > 4096 {
            bail!("SSH pre-banner exceeded 4096 bytes");
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.starts_with("SSH-") {
            banner = trimmed.to_owned();
            break;
        }
    }
    if banner.is_empty() {
        bail!("SSH server banner not found");
    }
    if stop.load(Ordering::Relaxed) {
        bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
    }

    stream.write_all(b"SSH-2.0-QUASAR_KEX_PROBE\r\n")?;
    stream.flush()?;

    for _ in 0..4 {
        if stop.load(Ordering::Relaxed) {
            bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
        }
        let payload = parse_ssh_binary_packet_from_reader(&mut reader)?;
        if let Some(&msg_type) = payload.first() {
            if msg_type == 20 {
                let mut parsed = parse_kexinit_payload(&payload)?;
                parsed.banner = banner;
                return Ok(parsed);
            }
            if matches!(msg_type, 2 | 4 | 7) {
                continue;
            }
            bail!("unexpected SSH packet type {msg_type} before KEXINIT");
        }
    }
    bail!("server did not send SSH_MSG_KEXINIT")
}

pub(crate) fn format_kex_mismatch_diagnostic(
    server: &ServerKexInit,
    client_kex: &[&str],
    client_hostkey: &[&str],
) -> String {
    let banner = if server.banner.is_empty() {
        "unknown"
    } else {
        server.banner.as_str()
    };
    let s_kex = server.kex_algorithms.join(", ");
    let s_hk = server.host_key_algorithms.join(", ");
    let s_enc = server.encryption_c2s.join(", ");
    let c_kex = client_kex.join(", ");
    let c_hk = client_hostkey.join(", ");
    format!(
        "KEX probe (banner: {banner}) — server KEX: [{s_kex}]; server host keys: [{s_hk}]; server ciphers: [{s_enc}]; client KEX: [{c_kex}]; client host keys: [{c_hk}]"
    )
}


