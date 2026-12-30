use super::*;
use std::time::Instant;

const LIMIT: usize = 1024;
const MINUTE: i64 = 60;
const WINDOW_MINUTES: i64 = 60;
const RETAIN_MINUTES: usize = 168 * 60;
const MAX_IMPORT_BYTES: u64 = 2 * 1024 * 1024;

const KEY_HINT: &str = "msg.25943e74485f374c";
const KEY_INPUT_ERROR: &str = "msg.451cc9054d5f4465";
const KEY_CHART: &str = "msg.e1746e4afc1d074d";
const KEY_RTT: &str = "msg.7012686dd04e6b47";
const KEY_RTT_SHORT: &str = "msg.38e0c13192b60a70";

const KEY_SELECT_ROW: &str = "msg.e697528291e9dde7";
const KEY_DUPLICATE: &str = "msg.8f41ff1ef2974dd1";
const KEY_EDIT_INVALID: &str = "msg.bffe4275f93b337e";
const KEY_DRAG: &str = "msg.af866c32e388e931";
const KEY_JOURNAL: &str = "msg.97c459a6bb7c9174";
const KEY_PACKETS: &str = "msg.77a7f374a901f098";
const KEY_ADD: &str = "msg.87a559e508b873ee";
const KEY_STOP: &str = "msg.44e56520e6c71027";
const KEY_CLEAR: &str = "msg.3c8fcbd73b7ba496";
const KEY_NO_DATA: &str = "msg.76848548e29c0ad0";
const KEY_ADDRESS: &str = "msg.da82e80563d75a61";
const KEY_EDIT: &str = "msg.b8b151d4174391f0";
const KEY_DELETE: &str = "msg.be99b13612015a48";
const KEY_FIELD: &str = "msg.fbfb1f2a14061ca9";
const KEY_IMPORT: &str = "msg.8f6378c7b6d7a7c1";
const KEY_EXPORT: &str = "msg.9b58f686e56158bc";
const KEY_RESOLVE_NAMES: &str = "msg.c16f5fa8a389da31";
const KEY_PACKET_COUNT: &str = "msg.73ab8dd2be90c2d8";
const KEY_IMPORT_EMPTY: &str = "msg.c16946b66a99dec9";

enum MonitorEvent {
    Resolved(IpAddr),
    Hostname(String),
    TransientError(String),
    Probe(chrono::DateTime<chrono::Utc>, anyhow::Result<Echo>),
}

#[derive(Default)]
struct Minute {
    sent: u64,
    received: u64,
    sum: u64,
}

struct Target {
    target: String,
    address: Option<IpAddr>,
    hostname: Option<String>,
    job: Option<Job<MonitorEvent>>,
    log: VecDeque<PingLine>,
    sent: u64,
    received: u64,
    rtt: RttStats,
    minutes: BTreeMap<i64, Minute>,
    error: String,
    active_since: Option<Instant>,
    elapsed: Duration,
    chart_offset: i64,
    chart_minutes: i64,
    chart_pan_remainder: f32,
}

impl Default for Target {
    fn default() -> Self {
        Self {
            target: String::new(),
            address: None,
            hostname: None,
            job: None,
            log: VecDeque::new(),
            sent: 0,
            received: 0,
            rtt: RttStats::default(),
            minutes: BTreeMap::new(),
            error: String::new(),
            active_since: None,
            elapsed: Duration::ZERO,
            chart_offset: 0,
            chart_minutes: WINDOW_MINUTES,
            chart_pan_remainder: 0.,
        }
    }
}

#[cfg_attr(not(test), allow(dead_code))]
impl Target {
    fn has_history(&self) -> bool {
        self.sent > 0 || !self.log.is_empty() || !self.minutes.is_empty()
    }

    fn new(target: String, address: Option<IpAddr>) -> Self {
        Self {
            target,
            address,
            ..Default::default()
        }
    }

    

    fn record_at(&mut self, e: Echo, request: chrono::DateTime<chrono::Utc>) {
        let time = request.timestamp();
        self.sent += 1;
        self.rtt.record(&e);
        let bucket = time.div_euclid(MINUTE) * MINUTE;
        let minute = self.minutes.entry(bucket).or_default();
        minute.sent += 1;
        if e.status == 0 {
            self.received += 1;
            minute.received += 1;
            minute.sum += u64::from(e.rtt_ms.unwrap_or(0));
        }
        while self.minutes.len() > RETAIN_MINUTES {
            self.minutes.pop_first();
        }
        self.log.push_back(PingLine::Reply {
            time: request.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S %:z").to_string(),
            sequence: self.sent,
            target: self.target.clone(),
            ip: e.ip,
            rtt: e.rtt_ms.unwrap_or(0),
            status: e.status,
        });
        if self.log.len() > 1000 {
            self.log.pop_front();
        }
    }

    fn indicator_color(&self) -> egui::Color32 {
        use crate::ssh_reachability::Probe;
        if !self.error.is_empty() {
            return Probe::NoReply.color();
        }
        match self.log.back() {
            Some(PingLine::Reply { status: 0, .. }) => Probe::Replied.color(),
            Some(PingLine::Reply { .. }) => Probe::NoReply.color(),
            _ => egui::Color32::GRAY,
        }
    }

    fn finish_run(&mut self) {
        if let Some(since) = self.active_since.take() {
            self.elapsed += since.elapsed();
        }
    }

    fn stop_job(&mut self) {
        self.job = None;
        self.finish_run();
    }

    fn duration(&self) -> Duration {
        self.elapsed
            + self
                .active_since
                .map(|since| since.elapsed())
                .unwrap_or_default()
    }

    fn reset_history(&mut self) {
        self.job = None;
        self.log.clear();
        self.sent = 0;
        self.received = 0;
        self.rtt = RttStats::default();
        self.minutes.clear();
        self.error.clear();
        self.active_since = None;
        self.elapsed = Duration::ZERO;
        self.chart_offset = 0;
        self.chart_minutes = WINDOW_MINUTES;
        self.chart_pan_remainder = 0.;
    }

    #[cfg_attr(not(test), allow(dead_code))]
    fn start(&mut self) {
        self.start_with(false, None);
    }

    fn start_with(&mut self, resolve_name: bool, max_packets: Option<u32>) {
        if self.job.is_some() {
            return;
        }
        if max_packets.is_some() {
            self.reset_history();
            if !resolve_name {
                self.hostname = None;
            }
        }
        let target = self.target.clone();
        let known = self.address;
        let is_hostname = parse_ip_literal(&target).is_none();
        let (send, receive) = mpsc::sync_channel(8);
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        ping_pool().schedule(ScheduledPing {
            target,
            address: known,
            is_hostname,
            resolved_epoch: NETWORK_EPOCH.load(Ordering::Acquire),
            consecutive_timeouts: 0,
            resolve_name,
            name_looked_up: !resolve_name || self.hostname.is_some(),
            remaining: max_packets,
            send,
            stop,
            next_due: Instant::now(),
            backoff_secs: 1,
        });
        self.error.clear();
        self.active_since = Some(Instant::now());
        self.job = Some(Job { cancel, receive });
    }
}

const PING_POOL_WORKERS: usize = 8;
const DNS_POOL_WORKERS: usize = 8;
const RE_RESOLVE_TIMEOUT_THRESHOLD: u32 = 3;

static NETWORK_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

struct ScheduledPing {
    target: String,
    address: Option<IpAddr>,
    is_hostname: bool,
    resolved_epoch: u64,
    consecutive_timeouts: u32,
    resolve_name: bool,
    name_looked_up: bool,
    remaining: Option<u32>,
    send: mpsc::SyncSender<MonitorEvent>,
    stop: Arc<AtomicBool>,
    next_due: Instant,
    backoff_secs: u64,
}

enum DnsJob {
    Forward(ScheduledPing),
    Reverse {
        ip: IpAddr,
        send: mpsc::SyncSender<MonitorEvent>,
        stop: Arc<AtomicBool>,
    },
}

struct DnsPool {
    queue: Arc<(std::sync::Mutex<VecDeque<DnsJob>>, std::sync::Condvar)>,
}

fn dns_pool() -> &'static DnsPool {
    static POOL: std::sync::OnceLock<DnsPool> = std::sync::OnceLock::new();
    POOL.get_or_init(DnsPool::start)
}

impl DnsPool {
    fn start() -> Self {
        let queue = Arc::new((
            std::sync::Mutex::new(VecDeque::<DnsJob>::new()),
            std::sync::Condvar::new(),
        ));
        for worker_idx in 0..DNS_POOL_WORKERS {
            let queue = Arc::clone(&queue);
            let _ = thread::Builder::new()
                .name(format!("ping-dns-pool-{worker_idx}"))
                .spawn(move || loop {
                    let job = {
                        let (lock, cvar) = &*queue;
                        let mut items = lock.lock().unwrap_or_else(|e| e.into_inner());
                        loop {
                            if let Some(job) = items.pop_front() {
                                break job;
                            }
                            items = cvar.wait(items).unwrap_or_else(|e| e.into_inner());
                        }
                    };
                    match job {
                        DnsJob::Forward(mut task) => {
                            if task.stop.load(Ordering::Relaxed) {
                                continue;
                            }
                            let epoch = NETWORK_EPOCH.load(Ordering::Acquire);
                            match resolve_ip_sync(&task.target) {
                                Ok(ip) => {
                                    task.address = Some(ip);
                                    task.resolved_epoch = epoch;
                                    task.consecutive_timeouts = 0;
                                    if !emit(&task.send, &task.stop, MonitorEvent::Resolved(ip)) {
                                        continue;
                                    }
                                    task.next_due = Instant::now();
                                    ping_pool().schedule(task);
                                }
                                Err(err) => {
                                    let wait = Duration::from_secs(task.backoff_secs);
                                    task.backoff_secs = next_backoff_secs(task.backoff_secs);
                                    let _ = emit(
                                        &task.send,
                                        &task.stop,
                                        MonitorEvent::TransientError(err.to_string()),
                                    );
                                    let ev = MonitorEvent::Probe(
                                        chrono::Utc::now(),
                                        Ok(Echo {
                                            ip: String::new(),
                                            status: 11010,
                                            rtt_ms: None,
                                            ttl: 0,
                                        }),
                                    );
                                    let has_more = match &mut task.remaining {
                                        Some(left) => {
                                            *left = left.saturating_sub(1);
                                            *left > 0
                                        }
                                        None => true,
                                    };
                                    if emit(&task.send, &task.stop, ev)
                                        && has_more
                                        && !task.stop.load(Ordering::Relaxed)
                                    {
                                        task.next_due = Instant::now() + wait;
                                        ping_pool().schedule(task);
                                    }
                                }
                            }
                        }
                        DnsJob::Reverse { ip, send, stop } => {
                            if stop.load(Ordering::Relaxed) {
                                continue;
                            }
                            if let Some(name) = network_probe::reverse_dns(ip) {
                                let _ = emit(&send, &stop, MonitorEvent::Hostname(name));
                            }
                        }
                    }
                });
        }
        Self { queue }
    }

    fn schedule(&self, job: DnsJob) {
        let (lock, cvar) = &*self.queue;
        let mut items = lock.lock().unwrap_or_else(|e| e.into_inner());
        items.push_back(job);
        cvar.notify_one();
    }
}

fn should_re_resolve_cached_ip(task: &ScheduledPing, current_epoch: u64) -> bool {
    task.is_hostname
        && task.address.is_some()
        && (task.resolved_epoch != current_epoch
            || task.consecutive_timeouts >= RE_RESOLVE_TIMEOUT_THRESHOLD)
}

fn record_probe_timeout_state(task: &mut ScheduledPing, event: &MonitorEvent) {
    if let MonitorEvent::Probe(_, Ok(echo)) = event {
        if echo.status == 0 {
            task.consecutive_timeouts = 0;
        } else if matches!(echo.status, 11010 | 11002 | 11003) {
            task.consecutive_timeouts = task.consecutive_timeouts.saturating_add(1);
            if task.is_hostname && task.consecutive_timeouts >= RE_RESOLVE_TIMEOUT_THRESHOLD {
                task.address = None;
                task.consecutive_timeouts = 0;
            }
        }
    }
}

struct PingPool {
    queue: Arc<(std::sync::Mutex<Vec<ScheduledPing>>, std::sync::Condvar)>,
}

fn ping_pool() -> &'static PingPool {
    static POOL: std::sync::OnceLock<PingPool> = std::sync::OnceLock::new();
    POOL.get_or_init(PingPool::start)
}

fn resolve_ip_sync(target: &str) -> anyhow::Result<IpAddr> {
    use std::net::ToSocketAddrs;
    let trimmed = target.trim().trim_matches(['[', ']']);
    if let Ok(ip) = trimmed.parse::<IpAddr>() {
        return Ok(ip);
    }
    let addrs: Vec<IpAddr> = (trimmed, 0u16)
        .to_socket_addrs()?
        .map(|sa| sa.ip())
        .collect();
    let v4 = addrs.iter().copied().find(|ip| ip.is_ipv4());
    let v6 = addrs.iter().copied().find(|ip| ip.is_ipv6());
    v4.or(v6)
        .ok_or_else(|| anyhow::anyhow!(crate::i18n::text("msg.451cc9054d5f4465")))
}

fn next_backoff_secs(current: u64) -> u64 {
    (current.saturating_mul(2)).clamp(1, 16)
}

fn is_fatal_probe_error(err: &anyhow::Error) -> bool {
    if let Some(io_err) = err.downcast_ref::<std::io::Error>() {
        return matches!(
            io_err.kind(),
            std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
        );
    }
    false
}

fn probe_outcome_to_event(
    ip: IpAddr,
    result: anyhow::Result<Echo>,
    backoff_secs: &mut u64,
) -> (MonitorEvent, Duration) {
    let request = chrono::Utc::now();
    match result {
        Ok(echo) => {
            *backoff_secs = 1;
            (
                MonitorEvent::Probe(request, Ok(echo)),
                Duration::from_secs(1),
            )
        }
        Err(err) if is_fatal_probe_error(&err) => {
            (MonitorEvent::Probe(request, Err(err)), Duration::from_secs(1))
        }
        Err(_) => {
            let wait = Duration::from_secs(*backoff_secs);
            *backoff_secs = next_backoff_secs(*backoff_secs);
            (
                MonitorEvent::Probe(
                    request,
                    Ok(Echo {
                        ip: ip.to_string(),
                        status: 11002,
                        rtt_ms: None,
                        ttl: 0,
                    }),
                ),
                wait,
            )
        }
    }
}

#[cfg(windows)]
#[repr(C)]
#[derive(Clone, Copy)]
struct RequestOptions {
    ttl: u8,
    tos: u8,
    flags: u8,
    options_size: u8,
    options_data: *mut u8,
}

#[cfg(windows)]
#[repr(C)]
#[derive(Clone, Copy)]
struct ReplyOptions {
    ttl: u8,
    tos: u8,
    flags: u8,
    options_size: u8,
    #[cfg(target_pointer_width = "64")]
    options_data: u32,
    #[cfg(not(target_pointer_width = "64"))]
    options_data: *mut u8,
}

#[cfg(windows)]
#[repr(C)]
struct Reply {
    address: u32,
    status: u32,
    rtt: u32,
    size: u16,
    reserved: u16,
    #[cfg(target_pointer_width = "64")]
    data: u32,
    #[cfg(not(target_pointer_width = "64"))]
    data: *mut core::ffi::c_void,
    options: ReplyOptions,
}

#[cfg(windows)]
struct WorkerIcmp {
    handle: isize,
}

#[cfg(windows)]
impl WorkerIcmp {
    fn open() -> Option<Self> {
        #[link(name = "iphlpapi")]
        extern "system" {
            fn IcmpCreateFile() -> isize;
        }
        let handle = unsafe { IcmpCreateFile() };
        if handle == 0 || handle == -1 {
            None
        } else {
            Some(Self { handle })
        }
    }

    fn echo(&self, ip: IpAddr, ttl: u8, timeout_ms: u32) -> anyhow::Result<Echo> {
        let IpAddr::V4(ip) = ip else {
            return network_probe::echo(ip, ttl, timeout_ms);
        };
        #[link(name = "iphlpapi")]
        extern "system" {
            fn IcmpSendEcho(
                icmp_handle: isize,
                destination_address: u32,
                request_data: *const core::ffi::c_void,
                request_size: u16,
                request_options: *const RequestOptions,
                reply_buffer: *mut core::ffi::c_void,
                reply_size: u32,
                timeout: u32,
            ) -> u32;
        }
        let payload = [0x51u8; 32];
        let options = RequestOptions {
            ttl,
            tos: 0,
            flags: 0,
            options_size: 0,
            options_data: std::ptr::null_mut(),
        };
        let mut reply_buf = vec![0u64; 128];
        let dest = u32::from_ne_bytes(ip.octets());
        let count = unsafe {
            IcmpSendEcho(
                self.handle,
                dest,
                payload.as_ptr().cast(),
                payload.len() as u16,
                &options,
                reply_buf.as_mut_ptr().cast(),
                (reply_buf.len() * std::mem::size_of::<u64>()) as u32,
                timeout_ms,
            )
        };
        if count > 0 {
            let reply = unsafe { &*(reply_buf.as_ptr().cast::<Reply>()) };
            let reply_ip = Ipv4Addr::from(reply.address.to_ne_bytes()).to_string();
            let status = reply.status;
            let rtt_ms = matches!(status, 0 | 11013).then_some(reply.rtt);
            return Ok(Echo {
                ip: reply_ip,
                status,
                rtt_ms,
                ttl: reply.options.ttl,
            });
        }
        let err = std::io::Error::last_os_error();
        if let Some(code) = err.raw_os_error() {
            let code = code as u32;
            if (11002..=11050).contains(&code) {
                return Ok(Echo {
                    ip: ip.to_string(),
                    status: code,
                    rtt_ms: None,
                    ttl: 0,
                });
            }
        }
        Err(err.into())
    }
}

#[cfg(windows)]
impl Drop for WorkerIcmp {
    fn drop(&mut self) {
        #[link(name = "iphlpapi")]
        extern "system" {
            fn IcmpCloseHandle(icmp_handle: isize) -> i32;
        }
        unsafe {
            IcmpCloseHandle(self.handle);
        }
    }
}

impl PingPool {
    fn start() -> Self {
        let queue = Arc::new((
            std::sync::Mutex::new(Vec::<ScheduledPing>::new()),
            std::sync::Condvar::new(),
        ));
        for worker_idx in 0..PING_POOL_WORKERS {
            let queue = Arc::clone(&queue);
            let _ = thread::Builder::new()
                .name(format!("ping-pool-{worker_idx}"))
                .spawn(move || {
                    #[cfg(windows)]
                    let icmp = WorkerIcmp::open();
                    loop {
                        let mut task = {
                            let (lock, cvar) = &*queue;
                            let mut items = lock.lock().unwrap_or_else(|e| e.into_inner());
                            loop {
                                items.retain(|item| !item.stop.load(Ordering::Relaxed));
                                let now = Instant::now();
                                if let Some((idx, _)) = items
                                    .iter()
                                    .enumerate()
                                    .filter(|(_, item)| item.next_due <= now)
                                    .min_by_key(|(_, item)| item.next_due)
                                {
                                    break items.swap_remove(idx);
                                }
                                let wait = items
                                    .iter()
                                    .map(|item| item.next_due.saturating_duration_since(now))
                                    .min()
                                    .unwrap_or(Duration::from_secs(60));
                                let (guard, _) = cvar
                                    .wait_timeout(items, wait)
                                    .unwrap_or_else(|e| e.into_inner());
                                items = guard;
                            }
                        };
                        if task.stop.load(Ordering::Relaxed) {
                            continue;
                        }
                        let current_epoch = NETWORK_EPOCH.load(Ordering::Acquire);
                        if should_re_resolve_cached_ip(&task, current_epoch) {
                            task.address = None;
                            task.consecutive_timeouts = 0;
                        }
                        let ip = match task.address {
                            Some(ip) => ip,
                            None => {
                                dns_pool().schedule(DnsJob::Forward(task));
                                continue;
                            }
                        };
                        if task.resolve_name && !task.name_looked_up {
                            task.name_looked_up = true;
                            dns_pool().schedule(DnsJob::Reverse {
                                ip,
                                send: task.send.clone(),
                                stop: task.stop.clone(),
                            });
                        }
                        #[cfg(windows)]
                        let result = match &icmp {
                            Some(handle) => handle.echo(ip, 64, 1000),
                            None => network_probe::echo_with_stop(ip, 64, 1000, &task.stop),
                        };
                        #[cfg(not(windows))]
                        let result = network_probe::echo_with_stop(ip, 64, 1000, &task.stop);
                        let transient_err = match &result {
                            Err(err) if !is_fatal_probe_error(err) => Some(err.to_string()),
                            _ => None,
                        };
                        if let Some(err_text) = transient_err {
                            if !emit(
                                &task.send,
                                &task.stop,
                                MonitorEvent::TransientError(err_text),
                            ) {
                                continue;
                            }
                        }
                        let (event, wait) =
                            probe_outcome_to_event(ip, result, &mut task.backoff_secs);
                        record_probe_timeout_state(&mut task, &event);
                        let fatal = matches!(&event, MonitorEvent::Probe(_, Err(_)));
                        if !emit(&task.send, &task.stop, event) || fatal {
                            continue;
                        }
                        let has_more = match &mut task.remaining {
                            Some(left) => {
                                *left = left.saturating_sub(1);
                                *left > 0
                            }
                            None => true,
                        };
                        if has_more && !task.stop.load(Ordering::Relaxed) {
                            task.next_due = Instant::now() + wait;
                            let (lock, cvar) = &*queue;
                            lock.lock().unwrap_or_else(|e| e.into_inner()).push(task);
                            cvar.notify_one();
                        }
                    }
                });
        }
        Self { queue }
    }

    fn schedule(&self, item: ScheduledPing) {
        let (lock, cvar) = &*self.queue;
        lock.lock().unwrap_or_else(|e| e.into_inner()).push(item);
        cvar.notify_one();
    }
}

fn emit(send: &mpsc::SyncSender<MonitorEvent>, stop: &AtomicBool, event: MonitorEvent) -> bool {
    if stop.load(Ordering::Relaxed) {
        return false;
    }
    match send.try_send(event) {
        Ok(()) => true,
        Err(mpsc::TrySendError::Disconnected(_)) => false,
        Err(mpsc::TrySendError::Full(_)) => true,
    }
}

fn parse_ip_literal(token: &str) -> Option<IpAddr> {
    token.trim().trim_matches(['[', ']']).parse::<IpAddr>().ok()
}

fn expand_token(token: &str) -> Option<Vec<IpAddr>> {
    if token.contains(':') {
        let parse_v6 = |s: &str| s.trim().trim_matches(['[', ']']).parse::<std::net::Ipv6Addr>().ok();
        let (first, last) = if let Some((ip, prefix)) = token.split_once('/') {
            let ip = u128::from(parse_v6(ip)?);
            let prefix = prefix.parse::<u32>().ok()?;
            if !(118..=128).contains(&prefix) {
                return None;
            }
            let mask = if prefix == 0 {
                0
            } else {
                u128::MAX.checked_shl(128 - prefix).unwrap_or(0)
            };
            let first = ip & mask;
            let last = first | !mask;
            (first, last)
        } else if let Some((a, b)) = token.split_once('-') {
            (u128::from(parse_v6(a)?), u128::from(parse_v6(b)?))
        } else {
            let ip = u128::from(parse_v6(token)?);
            (ip, ip)
        };
        if first > last || last.saturating_sub(first) >= LIMIT as u128 {
            return None;
        }
        let mut out = Vec::new();
        for ip in first..=last {
            out.push(IpAddr::V6(std::net::Ipv6Addr::from(ip)));
            if out.len() > LIMIT {
                return None;
            }
        }
        return Some(out);
    }
    let (first, last) = if let Some((ip, prefix)) = token.split_once('/') {
        let ip = u32::from(ip.parse::<Ipv4Addr>().ok()?);
        let prefix = if prefix.contains('.') {
            let mask = u32::from(prefix.parse::<Ipv4Addr>().ok()?);
            let n = mask.leading_ones();
            if mask != u32::MAX.checked_shl(32 - n).unwrap_or(0) {
                return None;
            }
            n
        } else {
            prefix.parse::<u32>().ok()?
        };
        if prefix > 32 {
            return None;
        }
        let mask = u32::MAX.checked_shl(32 - prefix).unwrap_or(0);
        let first = ip & mask;
        let last = first | !mask;
        if prefix < 31 {
            (first.checked_add(1)?, last.checked_sub(1)?)
        } else {
            (first, last)
        }
    } else if let Some((a, b)) = token.split_once('-') {
        (
            u32::from(a.parse::<Ipv4Addr>().ok()?),
            u32::from(b.parse::<Ipv4Addr>().ok()?),
        )
    } else {
        let ip = u32::from(token.parse::<Ipv4Addr>().ok()?);
        (ip, ip)
    };
    if first > last || u64::from(last) - u64::from(first) + 1 > LIMIT as u64 {
        return None;
    }
    let mut out = Vec::new();
    for ip in first..=last {
        out.push(IpAddr::V4(Ipv4Addr::from(ip)));
        if out.len() > LIMIT {
            return None;
        }
    }
    Some(out)
}

fn is_ip_range(token: &str) -> bool {
    token
        .split_once('-')
        .is_some_and(|(a, b)| parse_ip_literal(a).is_some() && parse_ip_literal(b).is_some())
}

fn domain(token: &str) -> Option<String> {
    let value = token.trim_end_matches('.').to_ascii_lowercase();
    if value.is_empty() || value.len() > 253 {
        return None;
    }
    if parse_ip_literal(&value).is_some() {
        return None;
    }
    if value.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return None;
    }
    for label in value.split('.') {
        if label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            return None;
        }
    }
    Some(value)
}

fn plan(input: &str) -> Option<Vec<(String, Option<IpAddr>)>> {
    let mut planned = BTreeMap::<String, (String, Option<IpAddr>)>::new();
    for token in input
        .split(|c: char| c.is_whitespace() || c == ',' || c == ';')
        .filter(|s| !s.is_empty())
    {
        if token.contains('/') || is_ip_range(token) {
            for ip in expand_token(token)? {
                planned.insert(ip.to_string(), (ip.to_string(), Some(ip)));
            }
        } else if let Some(ip) = parse_ip_literal(token) {
            planned.insert(ip.to_string(), (ip.to_string(), Some(ip)));
        } else if let Some(host) = domain(token) {
            planned.insert(host.clone(), (host, None));
        } else {
            return None;
        }
        if planned.len() > LIMIT {
            return None;
        }
    }
    if planned.is_empty() {
        None
    } else {
        Some(planned.into_values().collect())
    }
}

fn parse_single(text: &str) -> Option<(String, Option<IpAddr>)> {
    let token = text.trim();
    if token.is_empty()
        || token.split_whitespace().count() != 1
        || token.contains(',')
        || token.contains(';')
        || token.contains('/')
    {
        return None;
    }
    if let Some((a, b)) = token.split_once('-') {
        if parse_ip_literal(a).is_some() || parse_ip_literal(b).is_some() {
            return None;
        }
    }
    if let Some(ip) = parse_ip_literal(token) {
        let target = ip.to_string();
        return Some((target, Some(ip)));
    }
    domain(token).map(|host| (host, None))
}

#[cfg_attr(not(test), allow(dead_code))]
fn expand(input: &str) -> Option<Vec<IpAddr>> {
    let mut out = Vec::new();
    for (_, address) in plan(input)? {
        out.push(address?);
    }
    Some(out)
}

fn color(index: usize) -> egui::Color32 {
    egui::ecolor::Hsva::new((index as f32 * 0.618034) % 1., 0.65, 0.95, 1.).into()
}

fn line_target(line: &PingLine) -> Option<&str> {
    match line {
        PingLine::Reply { target, .. } => Some(target),
        _ => None,
    }
}

fn reply_cell_values(status: u32, rtt: u32) -> String {
    if status == 0 {
        crate::tr_format!("msg.026105126987451c", rtt = rtt)
    } else {
        network_probe::status_text(status).to_string()
    }
}

#[allow(dead_code)]
fn reply_cell(line: &PingLine) -> String {
    let PingLine::Reply { rtt, status, .. } = line else {
        return String::new();
    };
    reply_cell_values(*status, *rtt)
}

fn journal_table<'a>(
    log: &'a VecDeque<PingLine>,
    targets: &[String],
) -> Vec<(&'a str, Vec<Option<&'a PingLine>>)> {
    let target_columns: std::collections::HashMap<&str, usize> = targets
        .iter()
        .enumerate()
        .map(|(index, name)| (name.as_str(), index))
        .collect();
    let mut requests = BTreeMap::<&str, Vec<Vec<Option<&PingLine>>>>::new();
    for line in log {
        let PingLine::Reply { time, target, .. } = line else {
            continue;
        };
        let Some(&column) = target_columns.get(target.as_str()) else {
            continue;
        };
        let rows = requests.entry(time).or_default();
        if let Some(cells) = rows.iter_mut().find(|cells| cells[column].is_none()) {
            cells[column] = Some(line);
        } else {
            let mut cells = vec![None; targets.len()];
            cells[column] = Some(line);
            rows.push(cells);
        }
    }
    requests
        .into_iter()
        .flat_map(|(time, rows)| rows.into_iter().map(move |cells| (time, cells)))
        .collect()
}

fn append_journal(journal: &mut VecDeque<PingLine>, line: PingLine) {
    journal.push_back(line);
    if journal.len() > 1000 {
        journal.pop_front();
    }
}

fn journal_line(line: &PingLine, multiple: bool) -> String {
    if let PingLine::Reply {
        time,
        target,
        ip,
        rtt,
        status,
        ..
    } = line
    {
        let entry = if *status == 0 {
            crate::tr_format!("msg.dc63c22d02c7cce4", time = time, rtt = rtt)
        } else if *status == 11010 {
            crate::tr_format!("msg.290b60bd8636e8eb", time = time)
        } else {
            crate::tr_format!(
                "msg.8577148a53b7e1ee",
                time = time,
                status = network_probe::status_text(*status)
            )
        };
        if multiple {
            crate::tr_format!(
                "msg.cacdc60fcd2ae441",
                ip = if ip.is_empty() { target } else { ip },
                entry = entry
            )
        } else {
            entry
        }
    } else {
        line.display()
    }
}

fn duration_text(duration: Duration) -> String {
    let total = duration.as_secs();
    format!(
        "{:02}:{:02}:{:02}",
        total / 3600,
        (total / 60) % 60,
        total % 60
    )
}

fn footer_text(target: &Target) -> String {
    let (min, average, max) = match (
        target.rtt.minimum(),
        target.rtt.average(),
        target.rtt.maximum(),
    ) {
        (Some(min), Some(average), Some(max)) => {
            (min.to_string(), format!("{average:.1}"), max.to_string())
        }
        _ => ("—".to_string(), "—".to_string(), "—".to_string()),
    };
    let success = if target.sent > 0 {
        format!("{:.1}", 100. * target.received as f64 / target.sent as f64)
    } else {
        "0.0".to_string()
    };
    crate::tr_format!(
        "msg.7f0c6d9e5d7ff7a3",
        duration = duration_text(target.duration()),
        sent = target.sent,
        received = target.received,
        lost = target.sent - target.received,
        success = success,
        min = min,
        avg = average,
        max = max
    )
}

fn response_ms(minute: &Minute) -> Option<f32> {
    (minute.received > 0).then(|| minute.sum as f32 / minute.received as f32)
}

fn nice_top(value: f32) -> f32 {
    let rough = value.max(2.) / 4.;
    let power = 10f32.powf(rough.log10().floor());
    [1., 2., 2.5, 5., 10.]
        .into_iter()
        .map(|n| n * power)
        .find(|n| *n >= rough)
        .unwrap_or(power * 10.)
        * 4.
}

fn zoom_minutes(current: i64, delta: f32) -> i64 {
    ((current as f32 * (-delta * 0.01).exp()).round() as i64).clamp(2, RETAIN_MINUTES as i64)
}

fn tick_label(value: f32, step: f32) -> String {
    if step >= 1.0 && (step.fract()).abs() < 0.001 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}")
    }
}

fn pan_offset(current: i64, drag: f32, pixels_per_minute: f32, maximum: i64) -> i64 {
    if pixels_per_minute <= 0. {
        return current.clamp(0, maximum);
    }
    (current + (drag / pixels_per_minute).round() as i64).clamp(0, maximum)
}

enum IoOutcome {
    Imported(Vec<(String, Option<IpAddr>)>),
    Exported,
}

#[derive(Default)]
struct CachedJournalTable {
    names: Vec<String>,
    rows: Vec<(String, Vec<Option<(u32, u32)>>)>,
}

#[derive(Default)]
pub(super) struct Monitor {
    input: String,
    targets: Vec<Target>,
    journal: VecDeque<PingLine>,
    focused: Option<usize>,
    selected: BTreeSet<usize>,
    selection_anchor: Option<usize>,
    drag_anchor: Option<usize>,
    drag_base: BTreeSet<usize>,
    drag_add: bool,
    view: Target,
    view_table: CachedJournalTable,
    view_dirty: bool,
    view_running: bool,
    chart: bool,
    error: String,
    editing: Option<usize>,
    edit_text: String,
    scroll_to_focus: bool,
    resolve_names: bool,
    limit_packets: bool,
    packet_count: u32,
    picker_request: Option<bool>,
    picker: Option<(crate::file_picker_broker::Ticket, bool)>,
    io_task: Option<mpsc::Receiver<Result<IoOutcome, String>>>,
    pending_delete: Option<(usize, String)>,
}

impl Monitor {
    fn select_row(&mut self, index: usize, control: bool, shift: bool) {
        if index >= self.targets.len() {
            return;
        }
        if shift {
            let anchor = self.selection_anchor.or(self.focused).unwrap_or(index);
            if !control {
                self.selected.clear();
            }
            self.selected.extend(anchor.min(index)..=anchor.max(index));
        } else {
            if control {
                if !self.selected.remove(&index) {
                    self.selected.insert(index);
                }
            } else {
                self.selected.clear();
                self.selected.insert(index);
            }
            self.selection_anchor = Some(index);
        }
        self.focused = Some(index);
        self.view_dirty = true;
    }

    fn refresh_view(&mut self) {
        if self.view_dirty {
            let mut view = self.totals();
            view.chart_offset = self.view.chart_offset;
            view.chart_minutes = self.view.chart_minutes;
            view.chart_pan_remainder = self.view.chart_pan_remainder;
            if self.selected.len() == 1 {
                if let Some(target) = self
                    .selected
                    .first()
                    .and_then(|index| self.targets.get(*index))
                {
                    view.target = target.target.clone();
                    view.log = target.log.clone();
                }
                self.view_table = CachedJournalTable::default();
            } else {
                view.target =
                    crate::tr_format!("msg.81f5c5d602342ae4", count = self.selected.len());
                let ordered_names: Vec<String> = self
                    .selected
                    .iter()
                    .filter_map(|index| self.targets.get(*index))
                    .map(|target| target.target.clone())
                    .collect();
                let names: BTreeSet<&str> =
                    ordered_names.iter().map(String::as_str).collect();
                view.log = self
                    .journal
                    .iter()
                    .filter(|line| line_target(line).is_some_and(|target| names.contains(target)))
                    .cloned()
                    .collect();
                let table_rows = journal_table(&view.log, &ordered_names)
                    .into_iter()
                    .map(|(time, cells)| {
                        let mapped = cells
                            .into_iter()
                            .map(|cell| match cell {
                                Some(PingLine::Reply { status, rtt, .. }) => Some((*status, *rtt)),
                                _ => None,
                            })
                            .collect();
                        (time.to_owned(), mapped)
                    })
                    .collect();
                self.view_table = CachedJournalTable {
                    names: ordered_names,
                    rows: table_rows,
                };
            }
            self.view_running = false;
            for index in &self.selected {
                if let Some(target) = self.targets.get(*index) {
                    self.view_running |= target.job.is_some();
                    for (&bucket, minute) in &target.minutes {
                        let sum = view.minutes.entry(bucket).or_default();
                        sum.sent += minute.sent;
                        sum.received += minute.received;
                        sum.sum += minute.sum;
                    }
                }
            }
            self.view = view;
            self.view_dirty = false;
        }
        self.view.elapsed = self
            .selected
            .iter()
            .filter_map(|index| self.targets.get(*index))
            .map(Target::duration)
            .max()
            .unwrap_or_default();
    }

    

    

    pub(super) fn open(&mut self, ip: &str) {
        self.input = ip.into();
        if let Some((target, address)) = parse_single(ip) {
            if self.targets.len() < LIMIT
                && !self
                    .targets
                    .iter()
                    .any(|candidate| candidate.target.eq_ignore_ascii_case(&target))
            {
                self.targets.push(Target::new(target, address));
                self.select_row(self.targets.len() - 1, false, false);
                self.scroll_to_focus = true;
            }
        }
    }

    pub(super) fn stop(&mut self) {
        self.view_dirty = true;
        for target in &mut self.targets {
            target.stop_job();
        }
    }

    #[allow(dead_code)]
    pub(super) fn on_network_change(&mut self) {
        NETWORK_EPOCH.fetch_add(1, Ordering::AcqRel);
        for target in &mut self.targets {
            if parse_ip_literal(&target.target).is_none() {
                target.address = None;
            }
        }
        self.view_dirty = true;
    }

    fn active(&self) -> bool {
        self.targets.iter().any(|target| target.job.is_some())
    }

    pub(super) fn poll(&mut self) {
        if let Some(receiver) = &self.io_task {
            match receiver.try_recv() {
                Ok(Ok(IoOutcome::Imported(items))) => {
                    self.io_task = None;
                    self.add_imported(items);
                }
                Ok(Ok(IoOutcome::Exported)) => {
                    self.io_task = None;
                    self.error.clear();
                }
                Ok(Err(error)) => {
                    self.io_task = None;
                    self.error = error;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.io_task = None;
                    self.error = crate::i18n::text("msg.338fa715e4c37d54").into();
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        for (index, target) in self.targets.iter_mut().enumerate() {
            for _ in 0..16 {
                let event = target.job.as_ref().map(|job| job.receive.try_recv());
                match event {
                    Some(Ok(MonitorEvent::Resolved(ip))) => {
                        target.address = Some(ip);
                        target.error.clear();
                        self.view_dirty |= self.selected.len() != 1 || self.selected.contains(&index);
                    }
                    Some(Ok(MonitorEvent::Hostname(name))) => {
                        target.hostname = Some(name);
                    }
                    Some(Ok(MonitorEvent::TransientError(error))) => {
                        target.error = error;
                        self.view_dirty |= self.selected.len() != 1 || self.selected.contains(&index);
                    }
                    Some(Ok(MonitorEvent::Probe(request, Ok(echo)))) => {
                        if echo.status == 0 {
                            target.error.clear();
                        }
                        self.view_dirty |= self.selected.len() != 1 || self.selected.contains(&index);
                        target.record_at(echo, request);
                        if let Some(last) = target.log.back() {
                            append_journal(&mut self.journal, last.clone());
                        }
                    }
                    Some(Ok(MonitorEvent::Probe(_, Err(error)))) => {
                        self.view_dirty |= self.selected.len() != 1 || self.selected.contains(&index);
                        target.error = error.to_string();
                        target.stop_job();
                        break;
                    }
                    Some(Err(mpsc::TryRecvError::Disconnected)) => {
                        self.view_dirty |= self.selected.len() != 1 || self.selected.contains(&index);
                        target.stop_job();
                        break;
                    }
                    Some(Err(mpsc::TryRecvError::Empty)) => break,
                    None => break,
                }
            }
        }
    }

    fn add_input(&mut self) {
        let input = self.input.trim().to_owned();
        if input.is_empty() {
            return;
        }
        let Some(planned) = plan(&input) else {
            self.error = crate::i18n::text(KEY_INPUT_ERROR).into();
            return;
        };
        let new: Vec<_> = planned
            .into_iter()
            .filter(|(target, _)| {
                !self
                    .targets
                    .iter()
                    .any(|candidate| candidate.target.eq_ignore_ascii_case(target))
            })
            .collect();
        if new.is_empty() {
            self.error = crate::i18n::text(KEY_DUPLICATE).into();
            return;
        }
        if self.targets.len() + new.len() > LIMIT {
            self.error = crate::i18n::text(KEY_INPUT_ERROR).into();
            return;
        }
        let first = self.targets.len();
        let running = self.active();
        let resolve = self.resolve_names;
        let max_packets = self.limit_packets.then(|| self.packet_count.clamp(1, 10_000));
        for (target, address) in new {
            let mut target = Target::new(target, address);
            if running {
                target.start_with(resolve, max_packets);
            }
            self.targets.push(target);
        }
        self.select_row(first, false, false);
        self.scroll_to_focus = true;
        self.input.clear();
        self.error.clear();
    }

    fn commit_edit(&mut self, index: usize) {
        if self.editing != Some(index) || index >= self.targets.len() {
            return;
        }
        let Some((target, address)) = parse_single(&self.edit_text) else {
            self.error = crate::i18n::text(KEY_EDIT_INVALID).into();
            return;
        };
        if self.targets.iter().enumerate().any(|(other, candidate)| {
            other != index && candidate.target.eq_ignore_ascii_case(&target)
        }) {
            self.error = crate::i18n::text(KEY_DUPLICATE).into();
            return;
        }
        let target_changed = self.targets[index].target != target;
        if target_changed {
            self.journal
                .retain(|line| line_target(line) != Some(self.targets[index].target.as_str()));
            self.targets[index].reset_history();
            self.targets[index].hostname = None;
            self.targets[index].target = target;
            self.targets[index].address = address;
            self.view_dirty = true;
        }
        self.editing = None;
        self.edit_text.clear();
        self.error.clear();
    }

    fn request_remove_target(&mut self, index: usize) {
        let Some(target) = self.targets.get(index) else {
            return;
        };
        if target.has_history() {
            self.pending_delete = Some((index, target.target.clone()));
        } else {
            self.remove_target(index);
        }
    }

    fn delete_confirmation_modal(&mut self, ctx: &egui::Context) {
        let Some((index, host)) = self.pending_delete.clone() else {
            return;
        };
        let mut open = true;
        let mut confirm = false;
        let mut cancel = false;
        crate::ui_dialogs::Window::new("msg.be99b13612015a48")
            .id(egui::Id::unique("ping-delete-target-confirm"))
            .modal(true)
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.add(
                    egui::Label::new(crate::tr_format!("msg.ca6ab015d6d89f43", host = host)).wrap(),
                );
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    cancel = ui
                        .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                        .clicked();
                    confirm = crate::ui_widgets::primary_action(
                        ui,
                        crate::i18n::text("msg.be99b13612015a48"),
                    )
                    .clicked();
                });
            });
        if !open || cancel {
            self.pending_delete = None;
        } else if confirm {
            if let Some(current_idx) = self
                .targets
                .get(index)
                .filter(|t| t.target == host)
                .map(|_| index)
                .or_else(|| self.targets.iter().position(|t| t.target == host))
            {
                self.remove_target(current_idx);
            }
            self.pending_delete = None;
        }
    }

    fn remove_target(&mut self, index: usize) {
        if index >= self.targets.len() {
            return;
        }
        let removed = self.targets.remove(index);
        self.journal
            .retain(|line| line_target(line) != Some(removed.target.as_str()));
        if self.editing == Some(index) {
            self.editing = None;
            self.edit_text.clear();
        } else if let Some(editing) = self.editing {
            if editing > index {
                self.editing = Some(editing - 1);
            }
        }
        self.focused = match self.focused {
            Some(focused) if focused == index => {
                if self.targets.is_empty() {
                    None
                } else {
                    Some(focused.min(self.targets.len() - 1))
                }
            }
            Some(focused) if focused > index => Some(focused - 1),
            focused => focused,
        };
        self.selected = self
            .selected
            .iter()
            .filter_map(|selected| {
                if *selected == index {
                    None
                } else {
                    Some(if *selected > index {
                        *selected - 1
                    } else {
                        *selected
                    })
                }
            })
            .collect();
        self.selection_anchor = self.selection_anchor.and_then(|anchor| {
            if anchor == index {
                self.focused
            } else {
                Some(if anchor > index { anchor - 1 } else { anchor })
            }
        });
        self.drag_anchor = None;
        self.drag_base.clear();
        if self.selected.is_empty() {
            if let Some(focused) = self.focused {
                self.select_row(focused, false, false);
            }
        }
        self.view_dirty = true;
        self.error.clear();
    }

    fn add_imported(&mut self, items: Vec<(String, Option<IpAddr>)>) {
        let new: Vec<_> = items
            .into_iter()
            .filter(|(target, _)| {
                !self
                    .targets
                    .iter()
                    .any(|candidate| candidate.target.eq_ignore_ascii_case(target))
            })
            .collect();
        if new.is_empty() {
            if self.targets.len() >= LIMIT {
                self.error = crate::i18n::text(KEY_INPUT_ERROR).into();
            } else {
                self.error = crate::i18n::text(KEY_DUPLICATE).into();
            }
            return;
        }
        let available = LIMIT.saturating_sub(self.targets.len());
        if available == 0 {
            self.error = crate::i18n::text(KEY_INPUT_ERROR).into();
            return;
        }
        let first = self.targets.len();
        let running = self.active();
        let resolve = self.resolve_names;
        let max_packets = self.limit_packets.then(|| self.packet_count.clamp(1, 10_000));
        let total_new = new.len();
        for (target, address) in new.into_iter().take(available) {
            let mut target = Target::new(target, address);
            if running {
                target.start_with(resolve, max_packets);
            }
            self.targets.push(target);
        }
        self.select_row(first, false, false);
        self.scroll_to_focus = true;
        if total_new > available {
            self.error = format!(
                "{} ({}/{})",
                crate::i18n::text(KEY_INPUT_ERROR),
                available,
                total_new
            );
        } else {
            self.error.clear();
        }
    }

    fn process_file_picker(
        &mut self,
        ctx: &egui::Context,
        broker: Option<&mut crate::file_picker_broker::Broker>,
    ) {
        if let Some((ticket, export)) = self.picker.take() {
            match ticket.try_take() {
                None => self.picker = Some((ticket, export)),
                Some(crate::file_picker_broker::Reply::Selected(selection)) => {
                    let overwrite_confirmed = selection.overwrite_confirmed;
                    if let Some(path) = selection.paths.into_iter().next() {
                        let (send, receive) = mpsc::channel();
                        if export {
                            let csv = format_results_csv(&self.targets);
                            match thread::Builder::new()
                                .name("ping-export".into())
                                .spawn(move || {
                                    let res = write_csv_export(
                                        &path,
                                        csv.as_bytes(),
                                        overwrite_confirmed,
                                    )
                                    .map(|()| IoOutcome::Exported)
                                    .map_err(|e| format!("{e:#}"));
                                    let _ = send.send(res);
                                }) {
                                Ok(_) => self.io_task = Some(receive),
                                Err(e) => self.error = e.to_string(),
                            }
                        } else {
                            match thread::Builder::new()
                                .name("ping-import".into())
                                .spawn(move || {
                                    let res = read_import_file(&path).map(IoOutcome::Imported);
                                    let _ = send.send(res);
                                }) {
                                Ok(_) => self.io_task = Some(receive),
                                Err(e) => self.error = e.to_string(),
                            }
                        }
                    }
                }
                Some(crate::file_picker_broker::Reply::Failed(error)) => {
                    self.error = error.to_string();
                }
                Some(crate::file_picker_broker::Reply::Cancelled) => {}
            }
        }
        let Some(export) = self.picker_request.take() else {
            return;
        };
        let Some(broker) = broker else {
            self.error = crate::i18n::text("msg.bc60df712f641c95").into();
            return;
        };
        let viewport = ctx.viewport_id();
        let Some(owner) = crate::ui_dialogs::owner_identity(ctx, viewport) else {
            self.error = crate::i18n::text("msg.bc60df712f641c95").into();
            return;
        };
        broker.activate_owner(owner);
        let directory = directories::UserDirs::new()
            .and_then(|dirs| dirs.document_dir().map(std::path::Path::to_path_buf))
            .or_else(|| directories::BaseDirs::new().map(|dirs| dirs.home_dir().to_path_buf()))
            .unwrap_or_default();
        let request = crate::file_picker::Request {
            id: egui::Id::unique("ping-monitor-file-picker"),
            owner: viewport,
            title: Some(if export { KEY_EXPORT } else { KEY_IMPORT }),
            mode: if export {
                crate::file_picker::Mode::SaveFile
            } else {
                crate::file_picker::Mode::OpenFile
            },
            directory,
            suggested_name: if export {
                "ping-results.csv".into()
            } else {
                std::ffi::OsString::new()
            },
            filters: if export {
                vec![crate::file_picker::Filter {
                    label: "CSV".into(),
                    extensions: vec!["csv".into()],
                }]
            } else {
                vec![crate::file_picker::Filter {
                    label: "CSV / TXT".into(),
                    extensions: vec!["csv".into(), "txt".into()],
                }]
            },
        };
        match broker.client().submit(request, owner) {
            Ok(ticket) => self.picker = Some((ticket, export)),
            Err(e) => self.error = format!("{e:?}"),
        }
    }

    fn start_all(&mut self) {
        self.view_dirty = true;
        let resolve = self.resolve_names;
        let max_packets = self.limit_packets.then(|| self.packet_count.clamp(1, 10_000));
        for target in &mut self.targets {
            target.start_with(resolve, max_packets);
        }
        if self.focused.is_none() && !self.targets.is_empty() {
            self.select_row(0, false, false);
        }
    }

    fn totals(&self) -> Target {
        let mut total = Target::default();
        for target in self
            .selected
            .iter()
            .filter_map(|index| self.targets.get(*index))
        {
            total.sent += target.sent;
            total.received += target.received;
            total.elapsed = total.elapsed.max(target.duration());
            total.rtt.count += target.rtt.count;
            total.rtt.sum += target.rtt.sum;
            if let Some(min) = target.rtt.min {
                total.rtt.min = Some(total.rtt.min.map_or(min, |v| v.min(min)));
            }
            if let Some(max) = target.rtt.max {
                total.rtt.max = Some(total.rtt.max.map_or(max, |v| v.max(max)));
            }
        }
        total
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        broker: Option<&mut crate::file_picker_broker::Broker>,
    ) {
        if self.packet_count == 0 {
            self.packet_count = 1;
        }
        self.toolbar(ui);
        self.process_file_picker(ui.ctx(), broker);
        if !self.error.is_empty() {
            ui.colored_label(egui::Color32::LIGHT_RED, &self.error);
        }
        if ui.available_width() >= 600. {
            crate::ui_widgets::resizable_columns(ui, "ping-monitor-panes", 2, |panes| {
                self.table(&mut panes[0]);
                self.right(&mut panes[1]);
            });
        } else {
            self.table(ui);
            ui.add_space(6.);
            self.right(ui);
        }
        if self.active()
            || self.io_task.is_some()
            || self.picker.is_some()
            || self.picker_request.is_some()
        {
            ui.ctx().request_repaint_after(Duration::from_millis(50));
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        let active = self.active();
        let caption = if active {
            crate::i18n::text(KEY_STOP)
        } else {
            "PING"
        };
        let button_width = (ui
            .painter()
            .layout_no_wrap(
                caption.into(),
                egui::TextStyle::Button.resolve(ui.style()),
                ui.visuals().text_color(),
            )
            .size()
            .x
            + ui.spacing().button_padding.x * 2.)
            .max(crate::ui_widgets::CONTROL);
        ui.horizontal(|ui| {
            crate::ui_widgets::field_label(ui, crate::i18n::text(KEY_FIELD));
            let gap = ui.spacing().item_spacing.x;
            let width =
                (ui.available_width() - crate::ui_widgets::CONTROL * 2. - button_width - gap * 3.)
                    .max(48.);
            let input = ui
                .allocate_ui_with_layout(
                    egui::vec2(width, crate::ui_widgets::CONTROL),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        crate::ui_widgets::pasteable_singleline_with_id(
                            ui,
                            ui.make_persistent_id("ping-monitor-address-input"),
                            egui::TextEdit::singleline(&mut self.input)
                                .hint_text(crate::i18n::text(KEY_HINT))
                                .desired_width(width)
                                .min_size(egui::vec2(width, crate::ui_widgets::CONTROL)),
                        )
                    },
                )
                .inner;
            
            let add = crate::ui_widgets::icon_button(
                ui,
                crate::ui_widgets::Icon::Plus,
                crate::i18n::text(KEY_ADD),
                false,
                true,
            );
            
            if add.clicked()
                || (input.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)))
            {
                self.add_input();
                input.request_focus();
            }
            let start =
                crate::ui_widgets::primary_enabled(ui, caption, active || !self.targets.is_empty());
            
            if start.clicked() {
                if active {
                    self.stop();
                } else {
                    self.start_all();
                }
            }
            let clear = crate::ui_widgets::icon_button(
                ui,
                crate::ui_widgets::Icon::Delete,
                crate::i18n::text(KEY_CLEAR),
                false,
                self.targets.iter().any(|t| !t.log.is_empty()),
            );
            if clear.clicked() {
                self.view_dirty = true;
                self.journal.clear();
                for target in &mut self.targets {
                    target.log.clear();
                }
            }
        });
        let picker_busy = self.picker.is_some() || self.io_task.is_some();
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled(
                !active,
                egui::Checkbox::new(&mut self.resolve_names, crate::i18n::text(KEY_RESOLVE_NAMES)),
            );
            ui.add_enabled(
                !active,
                egui::Checkbox::new(&mut self.limit_packets, crate::i18n::text(KEY_PACKET_COUNT)),
            );
            ui.add_enabled(
                !active && self.limit_packets,
                egui::DragValue::new(&mut self.packet_count).range(1..=10_000),
            );
            if crate::ui_widgets::icon_button(
                ui,
                crate::ui_widgets::Icon::Folder,
                crate::i18n::text(KEY_IMPORT),
                false,
                !picker_busy,
            )
            .clicked()
            {
                self.picker_request = Some(false);
            }
            if crate::ui_widgets::icon_button(
                ui,
                crate::ui_widgets::Icon::Save,
                crate::i18n::text(KEY_EXPORT),
                false,
                !picker_busy && !self.targets.is_empty(),
            )
            .clicked()
            {
                self.picker_request = Some(true);
            }
        });
    }

    fn table(&mut self, ui: &mut egui::Ui) {
        if !ui.input(|input| input.pointer.primary_down()) {
            self.drag_anchor = None;
        }
        if self.editing.is_none()
            && self.focused.is_some_and(|index| {
                ui.memory(|memory| memory.has_focus(egui::Id::unique(("ping-row-select", index))))
            })
        {
            let (key, modifiers) = ui.input(|input| {
                (
                    [
                        egui::Key::ArrowUp,
                        egui::Key::ArrowDown,
                        egui::Key::Home,
                        egui::Key::End,
                    ]
                    .into_iter()
                    .find(|key| input.key_pressed(*key)),
                    input.modifiers,
                )
            });
            if let Some(key) = key {
                let current = self.focused.unwrap_or(0);
                let next = match key {
                    egui::Key::ArrowUp => current.saturating_sub(1),
                    egui::Key::ArrowDown => (current + 1).min(self.targets.len().saturating_sub(1)),
                    egui::Key::Home => 0,
                    _ => self.targets.len().saturating_sub(1),
                };
                if !modifiers.ctrl && !modifiers.command || modifiers.shift {
                    self.select_row(next, modifiers.ctrl || modifiers.command, modifiers.shift);
                } else {
                    self.focused = Some(next);
                }
                ui.memory_mut(|memory| {
                    memory.request_focus(egui::Id::unique(("ping-row-select", next)))
                });
                self.scroll_to_focus = true;
                ui.ctx().request_repaint();
            }
        }
        ui.horizontal(|ui| {
            ui.add_space(14.);
            ui.label(egui::RichText::new(crate::i18n::text(KEY_ADDRESS)).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.small(format!("{} / {LIMIT}", self.targets.len()));
            });
        });
        ui.separator();
        let editing = self.editing;
        let mut buffer = std::mem::take(&mut self.edit_text);
        let mut scroll_to = std::mem::take(&mut self.scroll_to_focus);
        let mut remove = None;
        let mut begin_edit = None;
        let mut commit = None;
        let mut cancel = false;
        let text_edit_focused = ui
            .ctx()
            .memory(|memory| memory.focused())
            .is_some_and(|id| egui::TextEdit::load_state(ui.ctx(), id).is_some());
        if self.editing.is_none()
            && self.pending_delete.is_none()
            && !text_edit_focused
            && !self.targets.is_empty()
        {
            if ui.input_mut(|input| {
                input.consume_shortcut(&egui::KeyboardShortcut::new(
                    egui::Modifiers::COMMAND,
                    egui::Key::A,
                ))
            }) {
                self.selected = (0..self.targets.len()).collect();
                self.view_dirty = true;
            } else {
                let copy_pressed = ui.input_mut(|input| {
                    let shortcut = input.consume_shortcut(&egui::KeyboardShortcut::new(
                        egui::Modifiers::COMMAND,
                        egui::Key::C,
                    ));
                    let before = input.events.len();
                    input
                        .events
                        .retain(|event| !matches!(event, egui::Event::Copy));
                    shortcut || input.events.len() != before
                });
                if copy_pressed {
                    let indices: Vec<usize> = if !self.selected.is_empty() {
                        self.selected.iter().copied().collect()
                    } else if let Some(focused) = self.focused {
                        vec![focused]
                    } else {
                        Vec::new()
                    };
                    let text: String = indices
                        .into_iter()
                        .filter_map(|idx| self.targets.get(idx))
                        .map(|t| t.target.as_str())
                        .collect::<Vec<_>>()
                        .join("\n");
                    if !text.is_empty() {
                        crate::ui_widgets::copy_text_with_toast(ui.ctx(), text);
                    }
                } else if ui.input_mut(|input| {
                    input.consume_key(egui::Modifiers::NONE, egui::Key::F2)
                }) {
                    if let Some(idx) = self.focused.or_else(|| self.selected.first().copied()) {
                        if idx < self.targets.len() {
                            begin_edit = Some(idx);
                        }
                    }
                } else if ui.input_mut(|input| {
                    input.consume_key(egui::Modifiers::NONE, egui::Key::Delete)
                }) {
                    if let Some(idx) = self.focused.or_else(|| self.selected.first().copied()) {
                        if idx < self.targets.len() {
                            remove = Some(idx);
                        }
                    }
                }
            }
        }
        let spacing = ui.spacing().item_spacing.x;
        let control = crate::ui_widgets::CONTROL;
        egui::ScrollArea::vertical()
            .id_salt("ping-addresses")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                for index in 0..self.targets.len() {
                    let focused_row = self.focused == Some(index);
                    let target = &mut self.targets[index];
                    let mut frame = egui::Frame::NONE
                        .inner_margin(egui::Margin {
                            left: 10,
                            right: 6,
                            top: 2,
                            bottom: 2,
                        })
                        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                        .fill(if index % 2 == 0 {
                            ui.visuals().faint_bg_color
                        } else {
                            egui::Color32::TRANSPARENT
                        });
                    if self.selected.contains(&index) {
                        frame = frame.fill(ui.visuals().selection.bg_fill.gamma_multiply(0.3));
                    }
                    let row_width = (ui.available_width() - 16.).max(0.);
                    let row = frame.show(ui, |ui| {
                        ui.set_min_width(row_width);
                        ui.horizontal(|ui| {
                            let (dot, _) =
                                ui.allocate_exact_size(egui::vec2(10., 10.), egui::Sense::hover());
                            ui.painter().circle_filled(dot.center(), 4., target.indicator_color());
                            let actions = control * 2. + spacing * 2.;
                            let width = (ui.available_width() - actions).max(48.);
                            ui.allocate_ui_with_layout(
                                egui::vec2(width, control),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    ui.set_width(width);
                                    if editing == Some(index) {
                                        crate::ui_dialogs::suppress_escape_close(ui.ctx());
                                        let edit = crate::ui_widgets::pasteable_singleline_with_id(
                                            ui,
                                            egui::Id::unique(("ping-edit", index)),
                                            egui::TextEdit::singleline(&mut buffer)
                                                .desired_width(width)
                                                .min_size(egui::vec2(
                                                    width,
                                                    ui.spacing().interact_size.y,
                                                ))
                                                .hint_text(crate::i18n::text(KEY_FIELD)),
                                        );
                                        if edit.lost_focus() {
                                            commit = Some(index);
                                        }
                                        if ui.input_mut(|input| {
                                            input.consume_key(
                                                egui::Modifiers::NONE,
                                                egui::Key::Escape,
                                            )
                                        }) {
                                            cancel = true;
                                        }
                                    } else {
                                        let text_color = if target.error.is_empty() {
                                            ui.visuals().text_color()
                                        } else {
                                            egui::Color32::LIGHT_RED
                                        };
                                        let label = ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(&target.target)
                                                    .color(text_color),
                                            )
                                            .truncate(),
                                        );
                                        if !target.error.is_empty() {
                                            label.on_hover_text(&target.error);
                                        } else if let Some(name) = &target.hostname {
                                            label.on_hover_text(format!("{} ({name})", target.target));
                                        } else {
                                            label.on_hover_text(&target.target);
                                        }
                                        if let Some(name) = &target.hostname {
                                            ui.small(egui::RichText::new(name).weak());
                                        } else if let Some(address) = target.address {
                                            let text = address.to_string();
                                            if text != target.target {
                                                ui.small(egui::RichText::new(text).weak());
                                            }
                                        } else if target.job.is_some() {
                                            ui.small(egui::RichText::new("DNS…").weak());
                                        }
                                    }
                                },
                            );
                            let edit = crate::ui_widgets::icon_button(
                                ui,
                                crate::ui_widgets::Icon::Edit,
                                crate::i18n::text(KEY_EDIT),
                                false,
                                true,
                            );
                            
                            if edit.clicked() {
                                begin_edit = Some(index);
                            }
                            let delete = crate::ui_widgets::icon_button(
                                ui,
                                crate::ui_widgets::Icon::Delete,
                                crate::i18n::text(KEY_DELETE),
                                false,
                                true,
                            );
                            
                            if delete.clicked() {
                                remove = Some(index);
                            }
                        });
                    });
                    let divider = row.response.rect.right() - (control * 2. + spacing * 2. + 4.);
                    ui.painter().line_segment(
                        [
                            egui::pos2(divider, row.response.rect.top()),
                            egui::pos2(divider, row.response.rect.bottom()),
                        ],
                        ui.visuals().widgets.noninteractive.bg_stroke,
                    );
                    if editing != Some(index) {
                        let hit = egui::Rect::from_min_max(
                            row.response.rect.min,
                            egui::pos2(divider, row.response.rect.bottom()),
                        );
                        let response = ui.interact(
                            hit,
                            egui::Id::unique(("ping-row-select", index)),
                            egui::Sense::click_and_drag(),
                        );
                        let (pressed, down, point, modifiers) = ui.input(|input| {
                            (
                                input.pointer.primary_pressed(),
                                input.pointer.primary_down(),
                                input.pointer.interact_pos(),
                                input.modifiers,
                            )
                        });
                        if pressed && point.is_some_and(|pos| hit.contains(pos)) {
                            let control = modifiers.ctrl || modifiers.command;
                            self.drag_base = if control {
                                self.selected.clone()
                            } else {
                                BTreeSet::new()
                            };
                            self.drag_add =
                                !control || !self.selected.contains(&index) || modifiers.shift;
                            self.drag_anchor = Some(if modifiers.shift {
                                self.selection_anchor.unwrap_or(index)
                            } else {
                                index
                            });
                            self.select_row(index, control, modifiers.shift);
                            response.request_focus();
                        } else if down && point.is_some_and(|pos| hit.contains(pos)) {
                            if let Some(anchor) = self.drag_anchor {
                                let mut selected = self.drag_base.clone();
                                if self.drag_add {
                                    selected.extend(anchor.min(index)..=anchor.max(index));
                                } else {
                                    for row in anchor.min(index)..=anchor.max(index) {
                                        selected.remove(&row);
                                    }
                                }
                                if selected != self.selected {
                                    self.selected = selected;
                                    self.focused = Some(index);
                                    self.view_dirty = true;
                                    response.request_focus();
                                    ui.ctx().request_repaint();
                                }
                            }
                        }
                        let row_target_value = self.targets[index].target.clone();
                        response.context_menu(|ui| {
                            if ui
                                .add(
                                    egui::Button::new(crate::i18n::text("msg.ac848ea8ff2381e6"))
                                        .shortcut_text("Ctrl+C"),
                                )
                                .clicked()
                            {
                                crate::ui_widgets::copy_text_with_toast(
                                    ui.ctx(),
                                    row_target_value.clone(),
                                );
                                ui.close();
                            }
                            ui.separator();
                            if ui
                                .add(
                                    egui::Button::new(crate::i18n::text(KEY_EDIT))
                                        .shortcut_text("F2"),
                                )
                                .clicked()
                            {
                                begin_edit = Some(index);
                                ui.close();
                            }
                            if ui
                                .add(
                                    egui::Button::new(crate::i18n::text(KEY_DELETE))
                                        .shortcut_text("Del"),
                                )
                                .clicked()
                            {
                                remove = Some(index);
                                ui.close();
                            }
                        });
                        if focused_row {
                            ui.painter().rect_stroke(
                                row.response.rect.shrink(1.0_f32),
                                0.0_f32,
                                egui::Stroke::new(1.0_f32, ui.visuals().selection.stroke.color), egui::StrokeKind::Inside,);
                        }
                    }
                    
                    if focused_row && scroll_to {
                        row.response.scroll_to_me(Some(egui::Align::Center));
                        scroll_to = false;
                    }
                }
            });
        self.edit_text = buffer;
        if cancel {
            self.editing = None;
            self.edit_text.clear();
            self.error.clear();
        } else if let Some(index) = begin_edit {
            if let Some(current) = self.editing {
                self.commit_edit(current);
            }
            if self.editing.is_none() {
                self.editing = Some(index);
                self.edit_text = self.targets[index].target.clone();
                self.error.clear();
                ui.memory_mut(|memory| memory.request_focus(egui::Id::unique(("ping-edit", index))));
            } else if self.editing == Some(index) {
                ui.memory_mut(|memory| memory.request_focus(egui::Id::unique(("ping-edit", index))));
            }
        } else if let Some(index) = commit {
            self.commit_edit(index);
            if self.editing == Some(index) {
                ui.memory_mut(|memory| memory.request_focus(egui::Id::unique(("ping-edit", index))));
            }
        }
        if let Some(index) = remove {
            self.request_remove_target(index);
        }
        self.delete_confirmation_modal(ui.ctx());
    }

    fn right(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.chart, false, crate::i18n::text(KEY_JOURNAL));
            ui.selectable_value(&mut self.chart, true, crate::i18n::text(KEY_CHART));
        });
        ui.separator();
        let Some(index) = self.selected.first().copied() else {
            ui.vertical_centered(|ui| {
                ui.add_space(24.);
                ui.add(
                    egui::Label::new(egui::RichText::new(crate::i18n::text(KEY_SELECT_ROW)).weak())
                        .wrap(),
                );
            });
            return;
        };
        if index >= self.targets.len() {
            self.focused = None;
            return;
        }
        if !self.targets[index].error.is_empty() {
            ui.colored_label(egui::Color32::LIGHT_RED, &self.targets[index].error);
        }
        if self.chart {
            self.chart_view(ui, index);
        } else {
            self.journal_view(ui, index);
        }
    }

    fn journal_view(&mut self, ui: &mut egui::Ui, _index: usize) {
        self.refresh_view();
        let footer = footer_text(&self.view);
        let compact = ui.available_width() < 360.;
        egui::Panel::bottom(ui.scope_id().with("ping-footer"))
            .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(0, 4)))
            .show(ui, |ui| {
                ui.separator();
                if compact {
                    egui::ScrollArea::horizontal()
                        .id_salt("ping-footer-scroll")
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(egui::RichText::new(footer).weak())
                                    .wrap_mode(egui::TextWrapMode::Extend),
                            );
                        });
                } else {
                    ui.add(egui::Label::new(egui::RichText::new(footer).weak()).wrap());
                }
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                let log = &self.view.log;
                if log.is_empty() {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(crate::i18n::text(KEY_NO_DATA)).weak(),
                        )
                        .wrap(),
                    );
                    return;
                }
                let line = ui.text_style_height(&egui::TextStyle::Monospace);
                if self.selected.len() > 1 {
                    let row_h = line + 4.0;
                    let font_id = egui::TextStyle::Monospace.resolve(ui.style());
                    let header_font = egui::TextStyle::Body.resolve(ui.style());
                    let text_color = ui.visuals().text_color();
                    let strong_color = ui.visuals().strong_text_color();
                    let stripe_color = ui.visuals().faint_bg_color;
                    let time_header = crate::i18n::text("msg.e08bc1c8b18c165b");
                    let sample_w = ui.ctx().fonts_mut(|f| {
                        f.layout_no_wrap(
                            "2026-12-10 00:00:00 +00:00".to_owned(),
                            font_id.clone(),
                            text_color,
                        )
                        .size()
                        .x
                    });
                    let time_col_w = (sample_w + 16.0).max(110.0);
                    let col_w = 130.0_f32;
                    let col_count = self.view_table.names.len();
                    let total_w = time_col_w + col_w * col_count as f32;
                    egui::ScrollArea::both()
                        .id_salt("ping-log-table")
                        .auto_shrink([false, false])
                        .stick_to_bottom(true)
                        .show_rows(ui, row_h, self.view_table.rows.len() + 1, |ui, range| {
                            for row_idx in range {
                                let (rect, _) = ui.allocate_exact_size(
                                    egui::vec2(total_w, row_h),
                                    egui::Sense::hover(),
                                );
                                let clip = ui.clip_rect();
                                if row_idx > 0 && row_idx % 2 == 0 {
                                    ui.painter().rect_filled(
                                        rect.intersect(clip),
                                        0.0,
                                        stripe_color,
                                    );
                                }
                                let time_rect = egui::Rect::from_min_max(
                                    rect.min,
                                    egui::pos2(rect.left() + time_col_w - 8.0, rect.bottom()),
                                );
                                if time_rect.intersects(clip) {
                                    let painter =
                                        ui.painter().with_clip_rect(time_rect.intersect(clip));
                                    if row_idx == 0 {
                                        painter.text(
                                            egui::pos2(time_rect.left(), time_rect.center().y),
                                            egui::Align2::LEFT_CENTER,
                                            time_header,
                                            header_font.clone(),
                                            strong_color,
                                        );
                                    } else {
                                        painter.text(
                                            egui::pos2(time_rect.left(), time_rect.center().y),
                                            egui::Align2::LEFT_CENTER,
                                            &self.view_table.rows[row_idx - 1].0,
                                            font_id.clone(),
                                            text_color,
                                        );
                                    }
                                }
                                let cols_left = rect.left() + time_col_w;
                                let first_col =
                                    ((clip.left() - cols_left) / col_w).floor().max(0.0) as usize;
                                let last_col = (((clip.right() - cols_left) / col_w)
                                    .ceil()
                                    .max(0.0)
                                    as usize)
                                    .min(col_count);
                                for col in first_col..last_col {
                                    let x = cols_left + col as f32 * col_w;
                                    let cell_rect = egui::Rect::from_min_max(
                                        egui::pos2(x, rect.top()),
                                        egui::pos2(x + col_w - 8.0, rect.bottom()),
                                    );
                                    if !cell_rect.intersects(clip) {
                                        continue;
                                    }
                                    let painter =
                                        ui.painter().with_clip_rect(cell_rect.intersect(clip));
                                    if row_idx == 0 {
                                        painter.text(
                                            egui::pos2(cell_rect.left(), cell_rect.center().y),
                                            egui::Align2::LEFT_CENTER,
                                            &self.view_table.names[col],
                                            header_font.clone(),
                                            strong_color,
                                        );
                                    } else {
                                        let cell_text =
                                            match self.view_table.rows[row_idx - 1].1[col] {
                                                Some((status, rtt)) => {
                                                    reply_cell_values(status, rtt)
                                                }
                                                None => "—".to_owned(),
                                            };
                                        painter.text(
                                            egui::pos2(cell_rect.left(), cell_rect.center().y),
                                            egui::Align2::LEFT_CENTER,
                                            cell_text,
                                            font_id.clone(),
                                            text_color,
                                        );
                                    }
                                }
                            }
                        });
                } else {
                    egui::ScrollArea::both()
                        .id_salt("ping-log")
                        .auto_shrink([false, false])
                        .stick_to_bottom(true)
                        .show_rows(ui, line, log.len(), |ui, range| {
                            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                            for row in range {
                                let text = journal_line(&log[row], self.selected.len() > 1);
                                crate::ui_widgets::copyable_table_cell(ui, &text, &text);
                            }
                        });
                }
            });
    }

    fn chart_view(&mut self, ui: &mut egui::Ui, index: usize) {
        self.refresh_view();
        let tint = color(index);
        let name = self.view.target.clone();
        let compact = ui.available_width() < 340.;
        ui.horizontal_wrapped(|ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            if !compact {
                ui.colored_label(tint, name);
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (sample, _) =
                    ui.allocate_exact_size(egui::vec2(20., 6.), egui::Sense::hover());
                ui.painter().line_segment(
                    [sample.left_center(), sample.right_center()],
                    egui::Stroke::new(3_f32, tint),
                );
                ui.label(crate::i18n::text(if compact {
                    KEY_RTT_SHORT
                } else {
                    KEY_RTT
                }));
            });
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (sample, _) =
                    ui.allocate_exact_size(egui::vec2(20., 6.), egui::Sense::hover());
                ui.painter().line_segment(
                    [sample.left_center(), sample.right_center()],
                    egui::Stroke::new(1.0_f32, tint.gamma_multiply(0.3)),
                );
                if compact {
                    ui.label("0 / 1")
                        .on_hover_text(crate::i18n::text(KEY_PACKETS));
                } else {
                    ui.label(crate::i18n::text(KEY_PACKETS));
                }
            });
        });
        let height = (ui.available_height() - 4.).max(60.);
        let (rect, response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width().max(80.), height),
            egui::Sense::click_and_drag(),
        );
        
        let plot = egui::Rect::from_min_max(
            egui::pos2(rect.left() + 52., rect.top() + 8.),
            egui::pos2(rect.right() - 8., rect.bottom() - 22.),
        );
        if plot.width() < 24. || plot.height() < 24. {
            return;
        }
        let now = chrono::Utc::now().timestamp().div_euclid(MINUTE) * MINUTE;
        let running = self.view_running;
        let first = self.view.minutes.keys().next().copied().unwrap_or(now);
        let last = self.view.minutes.keys().next_back().copied().unwrap_or(now);
        let anchor = if running { now } else { last };
        let mut window = self.view.chart_minutes;
        if response.hovered() {
            let scroll = ui.input(|input| input.smooth_scroll_delta);
            window = zoom_minutes(window, scroll.y);
        }
        let maximum = ((anchor - first) / MINUTE - (window - 1)).max(0);
        let mut offset = self.view.chart_offset.clamp(0, maximum);
        let drag = if response.dragged() {
            ui.input(|input| input.pointer.delta().x)
        } else {
            0.
        };
        let scroll = if response.hovered() {
            ui.input(|input| input.smooth_scroll_delta.x)
        } else {
            0.
        };
        let pixels_per_minute = plot.width() / (window - 1) as f32;
        let remainder = &mut self.view.chart_pan_remainder;
        *remainder += drag + scroll;
        let next = pan_offset(offset, *remainder, pixels_per_minute, maximum);
        *remainder -= (next - offset) as f32 * pixels_per_minute;
        if (next == 0 && *remainder < 0.) || (next == maximum && *remainder > 0.) {
            *remainder = 0.;
        }
        offset = next;
        if response.double_clicked() {
            offset = 0;
            window = WINDOW_MINUTES;
            self.view.chart_pan_remainder = 0.;
        }
        let start = anchor - offset * MINUTE - (window - 1) * MINUTE;
        let end = anchor - offset * MINUTE;
        {
            let target = &self.view;
            let any = target.minutes.range(start..=end).next().is_some();
            let top = nice_top(
                target
                    .minutes
                    .range(start..=end)
                    .filter_map(|(_, minute)| response_ms(minute))
                    .fold(1.0_f32, f32::max),
            );
            const CHART_AXIS_FONT_SIZE: f32 = 12.0;
            let divisions = chart_y_divisions(plot.height());
            let step = top / divisions as f32;
            let weak = ui.visuals().weak_text_color();
            let grid = ui
                .visuals()
                .widgets
                .noninteractive
                .bg_stroke
                .color
                .gamma_multiply(0.55);
            let slot = plot.width() / (window - 1) as f32;
            let painter = ui.painter_at(rect);
            painter.rect_filled(
                rect,
                egui::CornerRadius::same(6),
                ui.visuals().extreme_bg_color,
            );
            painter.rect_stroke(
                rect.shrink(0.5),
                egui::CornerRadius::same(6),
                egui::Stroke::new(1_f32, ui.visuals().widgets.noninteractive.bg_stroke.color), egui::StrokeKind::Inside,);
            let axis_font = egui::FontId::monospace(CHART_AXIS_FONT_SIZE);
            for tick in 0..=divisions {
                let value = top * tick as f32 / divisions as f32;
                let y = plot.bottom() - value.min(top) / top * plot.height();
                if tick > 0 {
                    painter.line_segment(
                        [egui::pos2(plot.left(), y), egui::pos2(plot.right(), y)],
                        egui::Stroke::new(1_f32, grid),
                    );
                }
                painter.text(
                    egui::pos2(plot.left() - 6., y),
                    egui::Align2::RIGHT_CENTER,
                    tick_label(value, step),
                    axis_font.clone(),
                    weak,
                );
            }
            painter.line_segment(
                [plot.left_top(), plot.left_bottom()],
                egui::Stroke::new(1_f32, weak.gamma_multiply(0.7)),
            );
            painter.line_segment(
                [plot.left_bottom(), plot.right_bottom()],
                egui::Stroke::new(1_f32, weak.gamma_multiply(0.7)),
            );
            let label_step = chart_x_label_step_minutes(slot);
            let mut tick = (start + label_step * MINUTE - 1).div_euclid(label_step * MINUTE)
                * label_step
                * MINUTE;
            let mut last_label_right = f32::NEG_INFINITY;
            while tick <= end {
                let k = ((tick - start) / MINUTE) as f32;
                let x = plot.left() + k / (window - 1) as f32 * plot.width();
                painter.line_segment(
                    [egui::pos2(x, plot.top()), egui::pos2(x, plot.bottom())],
                    egui::Stroke::new(1_f32, grid.gamma_multiply(0.6)),
                );
                let label = chrono::DateTime::from_timestamp(tick, 0)
                    .map(|dt| dt.with_timezone(&chrono::Local).format("%H:%M").to_string())
                    .unwrap_or_default();
                let galley = painter.layout_no_wrap(label, axis_font.clone(), weak);
                let label_w = galley.size().x;
                let draw_x = if x > plot.right() - label_w * 0.5 {
                    plot.right() - label_w
                } else if x < plot.left() + label_w * 0.5 {
                    plot.left()
                } else {
                    x - label_w * 0.5
                };
                if draw_x >= last_label_right + 8.0 {
                    painter.galley(egui::pos2(draw_x, plot.bottom() + 4.), galley, weak);
                    last_label_right = draw_x + label_w;
                }
                tick += label_step * MINUTE;
            }
            let data_painter = painter.with_clip_rect(plot.expand(2.));
            for (&bucket, minute) in target.minutes.range(start..=end) {
                if minute.sent == 0 {
                    continue;
                }
                let x = plot.left() + ((bucket - start) / MINUTE) as f32 * slot;
                let dim = tint.gamma_multiply(0.28);
                if minute.received > 0 {
                    data_painter.line_segment(
                        [
                            egui::pos2(x, plot.bottom()),
                            egui::pos2(x, plot.bottom() - plot.height() / top),
                        ],
                        egui::Stroke::new(1.5_f32, dim),
                    );
                }
                if minute.sent > minute.received {
                    data_painter.circle_stroke(
                        egui::pos2(x, plot.bottom()),
                        2.0_f32,
                        egui::Stroke::new(1.0_f32, dim),
                    );
                }
            }
            let mut points = Vec::new();
            let mut dots = Vec::new();
            let mut previous = None;
            for (&bucket, minute) in target.minutes.range(start..=end) {
                if minute.received == 0 {
                    draw_line(&data_painter, &mut points, tint);
                    previous = None;
                    continue;
                }
                let k = ((bucket - start) / MINUTE) as f32;
                let x = plot.left() + k / (window - 1) as f32 * plot.width();
                let Some(value) = response_ms(minute) else {
                    continue;
                };
                let point = egui::pos2(x, plot.bottom() - value.min(top) / top * plot.height());
                if previous.is_some_and(|old| bucket - old == MINUTE) {
                    points.push(point);
                } else {
                    draw_line(&data_painter, &mut points, tint);
                    points.push(point);
                }
                dots.push(point);
                previous = Some(bucket);
            }
            draw_line(&data_painter, &mut points, tint);
            for point in dots {
                data_painter.circle_filled(point, 2., tint);
            }
            if !any {
                painter.text(
                    plot.center(),
                    egui::Align2::CENTER_CENTER,
                    crate::i18n::text(KEY_NO_DATA),
                    egui::FontId::proportional(12.),
                    weak,
                );
            }
        }
        self.view.chart_offset = offset;
        self.view.chart_minutes = window;
        if response.hovered() {
            ui.ctx().set_cursor_icon(if response.dragged() {
                egui::CursorIcon::Grabbing
            } else {
                egui::CursorIcon::Grab
            });
        }
        response.on_hover_ui(|ui| {
            ui.label(crate::i18n::text(KEY_DRAG));
            if let Some(pos) = ui.ctx().pointer_hover_pos() {
                let bucket = start
                    + (((pos.x - plot.left()) / plot.width() * (window - 1) as f32).round() as i64)
                        .clamp(0, window - 1)
                        * MINUTE;
                if let Some(value) = self.view.minutes.get(&bucket).and_then(response_ms) {
                    ui.label(format!("{}: {value:.3}", crate::i18n::text(KEY_RTT)));
                }
            }
        });
    }
}

fn draw_line(painter: &egui::Painter, points: &mut Vec<egui::Pos2>, tint: egui::Color32) {
    if points.len() >= 2 {
        let line = std::mem::take(points);
        painter.add(egui::Shape::line(
            line.clone(),
            egui::Stroke::new(5_f32, tint.gamma_multiply(0.18)),
        ));
        painter.add(egui::Shape::line(line, egui::Stroke::new(2.5_f32, tint)));
    } else {
        points.clear();
    }
}



fn parse_csv_records(text: &str) -> Vec<Vec<(String, bool)>> {
    let mut records = Vec::new();
    let mut record = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut in_quotes = false;
    let mut at_field_start = true;
    let mut chars = text.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
            continue;
        }

        if at_field_start && record.is_empty() && field.trim().is_empty() && ch == '#' {
            for skip in chars.by_ref() {
                if skip == '\n' {
                    break;
                }
            }
            field.clear();
            quoted = false;
            at_field_start = true;
            continue;
        }

        match ch {
            '"' if at_field_start && field.trim().is_empty() => {
                field.clear();
                in_quotes = true;
                quoted = true;
                at_field_start = false;
            }
            ',' | ';' => {
                record.push((std::mem::take(&mut field), quoted));
                quoted = false;
                at_field_start = true;
            }
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                if !record.is_empty() || !field.trim().is_empty() || quoted {
                    record.push((std::mem::take(&mut field), quoted));
                    records.push(std::mem::take(&mut record));
                } else {
                    field.clear();
                }
                quoted = false;
                at_field_start = true;
            }
            '\n' => {
                if !record.is_empty() || !field.trim().is_empty() || quoted {
                    record.push((std::mem::take(&mut field), quoted));
                    records.push(std::mem::take(&mut record));
                } else {
                    field.clear();
                }
                quoted = false;
                at_field_start = true;
            }
            other => {
                field.push(other);
                if !other.is_whitespace() {
                    at_field_start = false;
                }
            }
        }
    }
    if !record.is_empty() || !field.trim().is_empty() || quoted {
        record.push((field, quoted));
        records.push(record);
    }
    records
}

fn header_target_column(record: &[(String, bool)]) -> Option<usize> {
    if record.len() < 2 {
        return None;
    }
    let normalized: Vec<String> = record
        .iter()
        .map(|(value, _)| value.trim().to_ascii_lowercase())
        .collect();
    if normalized.len() >= 4
        && normalized[0] == "target"
        && normalized[1] == "ip"
        && normalized[2] == "hostname"
        && normalized[3] == "status"
    {
        return Some(0);
    }
    let all_header_like = normalized.iter().all(|cell| {
        !cell.is_empty()
            && !cell.contains('.')
            && !cell.contains(':')
            && !cell.contains('/')
            && parse_ip_literal(cell).is_none()
            && !is_ip_range(cell)
    });
    if !all_header_like {
        return None;
    }
    normalized
        .iter()
        .position(|cell| matches!(cell.as_str(), "target" | "ip" | "host" | "hostname" | "address" | "server"))
}

fn push_import_token(
    token: &str,
    seen: &mut BTreeSet<String>,
    out: &mut Vec<(String, Option<IpAddr>)>,
) -> bool {
    let token = token.trim().trim_matches(|c: char| c == '"' || c == '\'');
    if token.is_empty() {
        return false;
    }
    if token.contains('/') || is_ip_range(token) {
        if let Some(ips) = expand_token(token) {
            for ip in ips {
                let s = ip.to_string();
                if seen.insert(s.to_ascii_lowercase()) {
                    out.push((s, Some(ip)));
                }
                if out.len() >= LIMIT {
                    return true;
                }
            }
        }
    } else if let Some(ip) = parse_ip_literal(token) {
        let s = ip.to_string();
        if seen.insert(s.to_ascii_lowercase()) {
            out.push((s, Some(ip)));
        }
    } else if let Some(host) = domain(token) {
        if seen.insert(host.clone()) {
            out.push((host, None));
        }
    }
    out.len() >= LIMIT
}

fn parse_import_text(content: &str) -> Vec<(String, Option<IpAddr>)> {
    let text = content.strip_prefix('\u{feff}').unwrap_or(content);
    let records = parse_csv_records(text);
    let mut seen = BTreeSet::<String>::new();
    let mut out = Vec::new();
    let mut iter = records.into_iter();
    let mut target_column = None;
    let mut first_record = None;
    if let Some(first) = iter.next() {
        if let Some(col) = header_target_column(&first) {
            target_column = Some(col);
        } else {
            first_record = Some(first);
        }
    }
    for record in first_record.into_iter().chain(iter) {
        if let Some(col) = target_column {
            if let Some((value, _)) = record.get(col) {
                if push_import_token(value, &mut seen, &mut out) {
                    return out;
                }
            }
            continue;
        }
        if record.len() == 1 && !record[0].1 {
            for token in record[0].0.split_whitespace() {
                if push_import_token(token, &mut seen, &mut out) {
                    return out;
                }
            }
        } else {
            for (value, _) in &record {
                if push_import_token(value, &mut seen, &mut out) {
                    return out;
                }
            }
        }
    }
    out
}

fn write_csv_export(
    path: &std::path::Path,
    bytes: &[u8],
    overwrite_confirmed: bool,
) -> anyhow::Result<()> {
    use std::io::Write;
    crate::export_file::validate(path)?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    file.flush()?;
    if overwrite_confirmed {
        crate::export_file::publish(file, path)?;
    } else {
        file.as_file().sync_all()?;
        file.persist_noclobber(path).map_err(|e| e.error)?;
        crate::export_file::success();
    }
    Ok(())
}

fn read_import_file(path: &std::path::Path) -> Result<Vec<(String, Option<IpAddr>)>, String> {
    use std::io::Read;
    let meta = std::fs::symlink_metadata(path)
        .map_err(|e| crate::tr_format!("msg.94cd9e0d4f9b90e2", error = e))?;
    if !meta.is_file() || meta.len() > MAX_IMPORT_BYTES {
        return Err(crate::tr_format!(
            "msg.94cd9e0d4f9b90e2",
            error = "invalid file or size > 2 MB"
        ));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(MAX_IMPORT_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|e| crate::tr_format!("msg.94cd9e0d4f9b90e2", error = e))?;
    if bytes.len() as u64 > MAX_IMPORT_BYTES {
        return Err(crate::tr_format!(
            "msg.94cd9e0d4f9b90e2",
            error = "file exceeds 2 MB"
        ));
    }
    let content = String::from_utf8_lossy(&bytes);
    let parsed = parse_import_text(&content);
    if parsed.is_empty() {
        return Err(crate::i18n::text(KEY_IMPORT_EMPTY).to_owned());
    }
    Ok(parsed)
}

fn csv_escape(value: &str) -> String {
    let safe = if value.starts_with(['=', '+', '-', '@', '\t', '\r', '\n'])
        || value.trim_start().starts_with(['=', '+', '-', '@'])
    {
        format!("'{value}")
    } else {
        value.to_owned()
    };
    if safe.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", safe.replace('"', "\"\""))
    } else {
        safe
    }
}

fn format_results_csv(targets: &[Target]) -> String {
    let mut out =
        String::from("\u{feff}Target,IP,Hostname,Status,Sent,Received,Lost,MinMs,AvgMs,MaxMs\r\n");
    for target in targets {
        let ip = target
            .address
            .map(|a| a.to_string())
            .unwrap_or_default();
        let host = target.hostname.as_deref().unwrap_or("");
        let status = if target.received > 0 { "Success" } else { "Fail" };
        let lost = target.sent.saturating_sub(target.received);
        let min = target
            .rtt
            .minimum()
            .map(|v| v.to_string())
            .unwrap_or_default();
        let avg = target
            .rtt
            .average()
            .map(|v| format!("{v:.1}"))
            .unwrap_or_default();
        let max = target
            .rtt
            .maximum()
            .map(|v| v.to_string())
            .unwrap_or_default();
        out.push_str(&format!(
            "{},{},{},{},{},{},{},{},{},{}\r\n",
            csv_escape(&target.target),
            csv_escape(&ip),
            csv_escape(host),
            status,
            target.sent,
            target.received,
            lost,
            min,
            avg,
            max,
        ));
    }
    out
}



fn chart_y_divisions(plot_height: f32) -> usize {
    if plot_height < 64.0 {
        1
    } else if plot_height < 110.0 {
        2
    } else {
        4
    }
}

fn chart_x_label_step_minutes(slot_width: f32) -> i64 {
    let mut label_step = 1i64;
    for candidate in [1, 2, 5, 10, 15, 30, 60, 120, 360, 720, 1440, 2880] {
        label_step = candidate;
        if candidate as f32 * slot_width >= 68.0 {
            break;
        }
    }
    label_step
}
