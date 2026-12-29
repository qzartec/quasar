use eframe::egui;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const FILE: &str = "connection-error-log.json";
const LIMIT: usize = 512;
const DETAILS_LIMIT: usize = 4096;
const UPDATE_DETAILS_LIMIT: usize = 65_536;
const DETAILS_ZOOM_KEY: &str = "connection-error-log-details";
const OBSERVE_DEDUP_TTL: Duration = Duration::from_secs(5);
const OBSERVE_EVICT_AGE: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, Hash, Eq, PartialEq, Serialize, Deserialize)]
pub enum Protocol {
    Ssh,
    Rdp,
    Vnc,
    Ftp,
    Sftp,
    Smb,
    Nfs,
    S3,
    Telnet,
    Serial,
    Update,
    WinRm,
    PortForward,
    Tunnel,
    LocalServer,
    RunOnHosts,
    AiProvider,
    Pty,
}

impl Protocol {
    const ALL: [Self; 18] = [
        Self::Ssh,
        Self::Rdp,
        Self::Vnc,
        Self::Ftp,
        Self::Sftp,
        Self::Smb,
        Self::Nfs,
        Self::S3,
        Self::Telnet,
        Self::Serial,
        Self::Update,
        Self::WinRm,
        Self::PortForward,
        Self::Tunnel,
        Self::LocalServer,
        Self::RunOnHosts,
        Self::AiProvider,
        Self::Pty,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Ssh => "SSH",
            Self::Rdp => "RDP",
            Self::Vnc => "VNC",
            Self::Ftp => "FTP/FTPS",
            Self::Sftp => "SFTP",
            Self::Smb => "SMB",
            Self::Nfs => "NFS",
            Self::S3 => "S3",
            Self::Telnet => "Telnet",
            Self::Serial => "Serial",
            Self::Update => "UPDATE",
            Self::WinRm => "WinRM",
            Self::PortForward => "Port Forward",
            Self::Tunnel => "Tunnel",
            Self::LocalServer => "Local Server",
            Self::RunOnHosts => "Run on Hosts",
            Self::AiProvider => "AI",
            Self::Pty => "PTY",
        }
    }

    pub fn from_kind(kind: crate::connection_errors::ProtocolKind) -> Self {
        use crate::connection_errors::ProtocolKind;
        match kind {
            ProtocolKind::Ssh | ProtocolKind::X11 => Self::Ssh,
            ProtocolKind::Sftp | ProtocolKind::Scp => Self::Sftp,
            ProtocolKind::Rdp => Self::Rdp,
            ProtocolKind::Vnc => Self::Vnc,
            ProtocolKind::Ftp | ProtocolKind::Ftps => Self::Ftp,
            ProtocolKind::Smb => Self::Smb,
            ProtocolKind::Nfs => Self::Nfs,
            ProtocolKind::S3 => Self::S3,
            ProtocolKind::Telnet | ProtocolKind::RawTcp => Self::Telnet,
            ProtocolKind::Serial | ProtocolKind::NamedPipe => Self::Serial,
            ProtocolKind::WinRm => Self::WinRm,
            ProtocolKind::LocalPty => Self::Pty,
            ProtocolKind::PortForward => Self::PortForward,
            ProtocolKind::SshTunnel => Self::Tunnel,
            ProtocolKind::RunOnHosts => Self::RunOnHosts,
            ProtocolKind::LocalServer | ProtocolKind::AgentIpc | ProtocolKind::StorageVault => {
                Self::LocalServer
            }
            ProtocolKind::AiProvider => Self::AiProvider,
            ProtocolKind::Updater => Self::Update,
        }
    }
}

fn redact_ftp_pass_line(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i + 5 <= bytes.len() {
        let boundary = i == 0 || matches!(bytes[i - 1], b' ' | b'\t' | b':' | b'>' | b'|');
        if boundary
            && bytes[i..i + 4].eq_ignore_ascii_case(b"PASS")
            && bytes[i + 4] == b' '
        {
            let mut out = String::with_capacity(i + 15);
            out.push_str(&line[..i]);
            out.push_str("PASS [REDACTED]");
            return out;
        }
        i += 1;
    }
    line.to_owned()
}

fn scrub_connection_log_text(text: &str) -> String {
    let mut scrubbed = String::with_capacity(text.len());
    for (idx, line) in text.split('\n').enumerate() {
        if idx > 0 {
            scrubbed.push('\n');
        }
        scrubbed.push_str(&redact_ftp_pass_line(line));
    }
    crate::ai_security::redact_text(&scrubbed)
}

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    id: u64,
    at: i64,
    protocol: Protocol,
    profile: String,
    endpoint: String,
    details: String,
}

impl Entry {
    fn new(protocol: Protocol, profile: &str, endpoint: &str, details: &str) -> Self {
        let scrub = |text: &str, limit| {
            scrub_connection_log_text(text)
                .chars()
                .take(limit)
                .collect::<String>()
        };
        let details_limit = if matches!(protocol, Protocol::Update) {
            UPDATE_DETAILS_LIMIT
        } else {
            DETAILS_LIMIT
        };
        Self {
            id: 0,
            at: chrono::Utc::now().timestamp_millis(),
            protocol,
            profile: scrub(profile, 256),
            endpoint: scrub(endpoint, 256),
            details: scrub(details, details_limit),
        }
    }

    fn matches(&self, protocol: Option<Protocol>, from: i64, search: &str) -> bool {
        if self.at < from || protocol.is_some_and(|protocol| protocol != self.protocol) {
            return false;
        }
        if search.is_empty() {
            return true;
        }
        let date = format_date_eu(self.at);
        let time = format_time(self.at);
        [
            self.profile.as_str(),
            &self.endpoint,
            &self.details,
            self.protocol.label(),
            &date,
            &time,
        ]
        .iter()
        .any(|text| text.to_lowercase().contains(search))
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct History {
    next: u64,
    entries: VecDeque<Entry>,
    #[serde(default)]
    active_rdp: HashMap<u32, Vec<Entry>>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    rdp_instances: HashMap<u32, u64>,
}

#[derive(PartialEq, Eq)]
pub struct RdpCheckpoint {
    pub profile: String,
    pub endpoint: String,
    pub details: String,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Period {
    #[default]
    All,
    Hour,
    Day,
    Week,
}

impl Period {
    const ALL: [Self; 4] = [Self::All, Self::Hour, Self::Day, Self::Week];

    fn label(self) -> &'static str {
        crate::i18n::text(match self {
            Self::All => "msg.4d61f975636864f1",
            Self::Hour => "msg.0c3c068b288d1549",
            Self::Day => "msg.c92caa909ec794f8",
            Self::Week => "msg.8dde234eeef23df5",
        })
    }

    fn from(self, now: i64) -> i64 {
        match self {
            Self::All => i64::MIN,
            Self::Hour => now.saturating_sub(3600_000),
            Self::Day => now.saturating_sub(24 * 3600_000),
            Self::Week => now.saturating_sub(7 * 24 * 3600_000),
        }
    }
}

enum Change {
    Refresh,
    Push(Entry),
    PushAndRemove {
        entry: Entry,
        cleanup: std::path::PathBuf,
    },
    Clear { from: i64, through: i64 },
    ActiveRdp(Vec<Entry>),
    ExitRdp,
}

impl History {
    fn append(&mut self, entry: Entry) {
        self.next = self.next.saturating_add(1);
        self.entries.push_back(Entry {
            id: self.next,
            ..entry
        });
        while self.entries.len() > LIMIT {
            self.entries.pop_front();
        }
    }

    fn recover_rdp(&mut self, stopped: impl Fn(u32) -> bool) -> bool {
        let previous: Vec<_> = self
            .active_rdp
            .keys()
            .copied()
            .filter(|pid| {
                stopped(*pid)
                    || self.rdp_instances.get(pid).is_some_and(|&previous| {
                        process_instance(*pid).is_some_and(|current| previous != current)
                    })
            })
            .collect();
        for pid in &previous {
            self.rdp_instances.remove(pid);
            if let Some(entries) = self.active_rdp.remove(pid) {
                for mut entry in entries {
                    entry.details = format!(
                        "{}\n{}",
                        crate::i18n::text("msg.8118449421281559"),
                        entry.details
                    );
                    self.append(entry);
                }
            }
        }
        !previous.is_empty()
    }

    fn apply(&mut self, changes: &[Change]) {
        for change in changes {
            match change {
                Change::Refresh => {}
                Change::Push(entry) | Change::PushAndRemove { entry, .. } => {
                    self.append(entry.clone())
                }
                Change::ActiveRdp(entries) if !entries.is_empty() => {
                    let pid = std::process::id();
                    self.active_rdp.insert(pid, entries.clone());
                    if let Some(instance) = process_instance(pid) {
                        self.rdp_instances.insert(pid, instance);
                    }
                }
                Change::ActiveRdp(_) | Change::ExitRdp => {
                    self.active_rdp.remove(&std::process::id());
                    self.rdp_instances.remove(&std::process::id());
                }
                Change::Clear { from, through } => {
                    self.entries
                        .retain(|entry| entry.at < *from || entry.at > *through);
                }
            }
        }
    }
}

#[cfg(windows)]
fn stopped_process(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_INVALID_PARAMETER, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
    };
    unsafe {
        let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if handle.is_null() {
            return GetLastError() == ERROR_INVALID_PARAMETER;
        }
        let exited = WaitForSingleObject(handle, 0) == WAIT_OBJECT_0;
        CloseHandle(handle);
        exited
    }
}

#[cfg(windows)]
fn process_instance(pid: u32) -> Option<u64> {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut creation = std::mem::zeroed::<FILETIME>();
        let mut exit = std::mem::zeroed::<FILETIME>();
        let mut kernel = std::mem::zeroed::<FILETIME>();
        let mut user = std::mem::zeroed::<FILETIME>();
        let result = GetProcessTimes(process, &mut creation, &mut exit, &mut kernel, &mut user);
        CloseHandle(process);
        (result != 0).then(|| {
            (u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime)
        })
    }
}

#[cfg(target_os = "linux")]
fn process_instance(pid: u32) -> Option<u64> {
    let stat = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
    let name_end = stat.iter().rposition(|&byte| byte == b')')?;
    let start_time = stat[name_end + 1..].split(|byte| byte.is_ascii_whitespace())
        .filter(|field| !field.is_empty()).nth(19)?;
    std::str::from_utf8(start_time).ok()?.parse().ok()
}

#[cfg(not(any(windows, target_os = "linux")))]
fn process_instance(_: u32) -> Option<u64> {
    None
}

#[cfg(unix)]
fn stopped_process(pid: u32) -> bool {
    i32::try_from(pid).is_ok_and(|pid| {
        pid > 0 && unsafe { libc::kill(pid, 0) } == -1
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
    })
}

#[cfg(not(any(windows, unix)))]
fn stopped_process(_: u32) -> bool {
    false
}

fn stored(changes: &[Change]) -> anyhow::Result<(History, Option<String>)> {
    for _ in 0..8 {
        let (mut snapshot, loaded) = crate::storage::JsonSnapshot::load::<History>(FILE);
        let (mut history, mut recovery_notice) = match loaded {
            Ok(history) => (history, None),
            Err(error) if error.downcast_ref::<serde_json::Error>().is_some() => {
                let mut history = History::default();
                history.apply(changes);
                let backup = snapshot.replace_with_backup(FILE, &history)?;
                let notice = match backup {
                    Some(path) => format!("{error:#} (backup: {})", path.display()),
                    None => format!("{error:#}"),
                };
                return Ok((history, Some(notice)));
            }
            Err(error) => return Err(error),
        };
        let recovered = changes
            .iter()
            .any(|change| matches!(change, Change::Refresh))
            && history.recover_rdp(stopped_process);
        history.apply(changes);
        if !recovered
            && changes
                .iter()
                .all(|change| matches!(change, Change::Refresh))
        {
            return Ok((history, recovery_notice.take()));
        }
        match snapshot.save(FILE, &history) {
            Ok(()) => return Ok((history, recovery_notice.take())),
            Err(error) => {
                if !snapshot.is_blocked()
                    && !error.downcast_ref::<std::io::Error>().is_some_and(|e| {
                        e.kind() == std::io::ErrorKind::WouldBlock || e.raw_os_error() == Some(33)
                    })
                {
                    return Err(error);
                }
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
        }
    }
    anyhow::bail!("connection error log is busy")
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum SortColumn {
    Protocol,
    Name,
    Ip,
    #[default]
    Date,
    Time,
}

impl SortColumn {
    const ALL: [Self; 5] = [
        Self::Protocol,
        Self::Name,
        Self::Ip,
        Self::Date,
        Self::Time,
    ];

    fn label(self) -> &'static str {
        crate::i18n::text(match self {
            Self::Protocol => "msg.b3680d4b20719aa3",
            Self::Name => "msg.1da7e9372e2f45a2",
            Self::Ip => "msg.bf5505174a73b283",
            Self::Date => "msg.232a0ead182bb391",
            Self::Time => "msg.6711f073ab8b7dfc",
        })
    }
}

struct CoalescingWriterState {
    latest_entries: Option<Vec<Entry>>,
    changes: Vec<(u64, Change)>,
    shutdown: Option<mpsc::Sender<bool>>,
    closed: bool,
}

impl CoalescingWriterState {
    fn new() -> Self {
        Self {
            latest_entries: None,
            changes: Vec::new(),
            shutdown: None,
            closed: false,
        }
    }

    fn enqueue(&mut self, seq: u64, change: Change, snapshot: Option<Vec<Entry>>) -> bool {
        if self.closed {
            return false;
        }
        if snapshot.is_some() {
            self.latest_entries = snapshot;
        }
        match change {
            Change::Refresh => {
                if let Some((existing_seq, _)) = self
                    .changes
                    .iter_mut()
                    .find(|(_, item)| matches!(item, Change::Refresh))
                {
                    *existing_seq = (*existing_seq).max(seq);
                } else {
                    self.changes.push((seq, Change::Refresh));
                }
            }
            Change::ActiveRdp(entries) => {
                self.changes
                    .retain(|(_, item)| !matches!(item, Change::ActiveRdp(_)));
                self.changes.push((seq, Change::ActiveRdp(entries)));
            }
            other => {
                self.changes.push((seq, other));
                let push_count = self
                    .changes
                    .iter()
                    .filter(|(_, item)| matches!(item, Change::Push(_)))
                    .count();
                if push_count > LIMIT {
                    let mut to_drop = push_count - LIMIT;
                    self.changes.retain(|(_, item)| {
                        if to_drop > 0 && matches!(item, Change::Push(_)) {
                            to_drop -= 1;
                            false
                        } else {
                            true
                        }
                    });
                }
            }
        }
        true
    }
}

pub struct Journal {
    pub visible: bool,
    observed: HashMap<(Protocol, u64), (u64, Instant)>,
    history: History,
    in_flight_pushes: VecDeque<(u64, Entry)>,
    next_seq: u64,
    writer: Arc<(Mutex<CoalescingWriterState>, Condvar)>,
    replies: mpsc::Receiver<(u64, History, Option<String>)>,
    disk_error: Option<String>,
    search: String,
    protocol: Option<Protocol>,
    filter: Period,
    clear: Period,
    confirm: bool,
    selected: Option<u64>,
    sort_column: SortColumn,
    sort_descending: bool,
    last_details_selection: Option<(u64, usize, usize)>,
    was_visible: bool,
    last_rdp: Vec<RdpCheckpoint>,
}

impl Journal {
    pub fn entry_count(&self) -> usize {
        self.history.entries.len()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn qa_push_entry(
        &mut self,
        protocol: Protocol,
        profile: &str,
        endpoint: &str,
        details: &str,
    ) {
        self.history
            .append(Entry::new(protocol, profile, endpoint, details));
    }

    pub fn new(ctx: &egui::Context) -> Self {
        let writer = Arc::new((Mutex::new(CoalescingWriterState::new()), Condvar::new()));
        let worker_writer = Arc::clone(&writer);
        let (reply, replies) = mpsc::channel();
        let repaint = ctx.clone();
        let worker = std::thread::Builder::new()
            .name("connection-error-log".into())
            .spawn(move || {
                let mut memory = History::default();
                let mut pending = Vec::new();
                loop {
                    let (drained, shutdown_ack) = {
                        let (lock, cvar) = &*worker_writer;
                        let mut guard = lock
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        guard = cvar
                            .wait_while(guard, |state| {
                                state.changes.is_empty()
                                    && state.shutdown.is_none()
                                    && !state.closed
                            })
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        let drained = std::mem::take(&mut guard.changes);
                        let _ = guard.latest_entries.take();
                        let shutdown_ack = guard.shutdown.take();
                        if drained.is_empty() && shutdown_ack.is_none() && guard.closed {
                            break;
                        }
                        (drained, shutdown_ack)
                    };
                    if !drained.is_empty() {
                        let mut changes = std::mem::take(&mut pending);
                        let waiting = changes.len();
                        let mut acked_seq = 0u64;
                        for (seq, change) in drained {
                            acked_seq = acked_seq.max(seq);
                            changes.push(change);
                        }
                        let failed = match stored(&changes) {
                            Ok((history, notice)) => {
                                for change in &changes {
                                    if let Change::PushAndRemove { cleanup, .. } = change {
                                        let _ = std::fs::remove_file(cleanup);
                                    }
                                }
                                memory = history;
                                notice
                            }
                            Err(error) => {
                                changes[waiting..]
                                    .iter()
                                    .filter_map(|change| match change {
                                        Change::Push(entry)
                                        | Change::PushAndRemove { entry, .. } => {
                                            Some(Change::Push(entry.clone()))
                                        }
                                        Change::Clear { from, through } => Some(Change::Clear {
                                            from: *from,
                                            through: *through,
                                        }),
                                        _ => None,
                                    })
                                    .for_each(|change| memory.apply(&[change]));
                                let checkpoint = changes
                                    .iter()
                                    .rposition(|change| matches!(change, Change::ActiveRdp(_)));
                                let mut index = 0;
                                changes.retain(|change| {
                                    let keep = matches!(
                                        change,
                                        Change::Push(_)
                                            | Change::PushAndRemove { .. }
                                            | Change::Clear { .. }
                                    ) || checkpoint == Some(index);
                                    index += 1;
                                    keep
                                });
                                let keep = changes.len().saturating_sub(LIMIT);
                                pending = changes.split_off(keep);
                                Some(format!("{error:#}"))
                            }
                        };
                        if reply.send((acked_seq, memory.clone(), failed)).is_err() {
                            break;
                        }
                        repaint.request_repaint();
                    }
                    if let Some(ack) = shutdown_ack {
                        pending.push(Change::ExitRdp);
                        let saved = stored(&pending).is_ok();
                        if saved {
                            for change in &pending {
                                if let Change::PushAndRemove { cleanup, .. } = change {
                                    let _ = std::fs::remove_file(cleanup);
                                }
                            }
                        }
                        let _ = ack.send(saved);
                        break;
                    }
                }
            });
        let worker_err = worker.err().map(|error| format!("{error:#}"));
        if worker_err.is_some() {
            let (lock, _) = &*writer;
            let mut guard = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.closed = true;
        }
        let mut journal = Self {
            visible: false,
            observed: HashMap::new(),
            history: History::default(),
            in_flight_pushes: VecDeque::new(),
            next_seq: 0,
            writer,
            replies,
            disk_error: worker_err,
            search: String::new(),
            protocol: None,
            filter: Period::All,
            clear: Period::All,
            confirm: false,
            selected: None,
            sort_column: SortColumn::Date,
            sort_descending: true,
            last_details_selection: None,
            was_visible: false,
            last_rdp: Vec::new(),
        };
        journal.submit(Change::Refresh);
        journal
    }

    fn drain_replies(&mut self) {
        let mut latest = None;
        for reply in self.replies.try_iter() {
            latest = Some(reply);
        }
        if let Some((acked_seq, mut history, failed)) = latest {
            while self
                .in_flight_pushes
                .front()
                .is_some_and(|(seq, _)| *seq <= acked_seq)
            {
                self.in_flight_pushes.pop_front();
            }
            for (_, entry) in &self.in_flight_pushes {
                history.append(entry.clone());
            }
            self.history = history;
            self.disk_error = failed;
        }
    }

    fn submit(&mut self, change: Change) {
        self.drain_replies();
        self.next_seq = self.next_seq.wrapping_add(1);
        let seq = self.next_seq;
        let snapshot = match &change {
            Change::Push(entry) | Change::PushAndRemove { entry, .. } => {
                self.history.append(entry.clone());
                self.in_flight_pushes.push_back((seq, entry.clone()));
                while self.in_flight_pushes.len() > LIMIT {
                    self.in_flight_pushes.pop_front();
                }
                Some(self.history.entries.iter().cloned().collect())
            }
            Change::Clear { from, through } => {
                self.history
                    .entries
                    .retain(|entry| entry.at < *from || entry.at > *through);
                self.in_flight_pushes
                    .retain(|(_, entry)| entry.at < *from || entry.at > *through);
                Some(self.history.entries.iter().cloned().collect())
            }
            Change::Refresh | Change::ActiveRdp(_) | Change::ExitRdp => None,
        };
        let (lock, cvar) = &*self.writer;
        let enqueued = {
            let mut guard = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.enqueue(seq, change, snapshot)
        };
        if enqueued {
            cvar.notify_one();
        } else {
            self.disk_error = Some("connection error log worker stopped".into());
        }
    }

    pub fn checkpoint_rdp(&mut self, checkpoints: Vec<RdpCheckpoint>) {
        if checkpoints == self.last_rdp {
            return;
        }
        let entries = checkpoints
            .iter()
            .map(|item| Entry::new(Protocol::Rdp, &item.profile, &item.endpoint, &item.details))
            .collect();
        self.next_seq = self.next_seq.wrapping_add(1);
        let seq = self.next_seq;
        let (lock, cvar) = &*self.writer;
        let enqueued = {
            let mut guard = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.enqueue(seq, Change::ActiveRdp(entries), None)
        };
        if enqueued {
            cvar.notify_one();
            self.last_rdp = checkpoints;
        } else {
            self.disk_error = Some("connection error log worker stopped".into());
        }
    }

    pub fn finish_rdp(&mut self) -> bool {
        let (ack, reply) = mpsc::channel();
        let (lock, cvar) = &*self.writer;
        let requested = {
            let mut guard = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if guard.closed {
                false
            } else {
                guard.shutdown = Some(ack);
                guard.closed = true;
                true
            }
        };
        if requested {
            cvar.notify_one();
        }
        requested && reply.recv_timeout(Duration::from_secs(3)) == Ok(true)
    }

    pub fn observe(
        &mut self,
        protocol: Protocol,
        id: u64,
        profile: &str,
        endpoint: &str,
        details: &str,
    ) {
        self.observe_details(protocol, id, profile, endpoint, details, false);
    }

    pub fn observe_details(
        &mut self,
        protocol: Protocol,
        id: u64,
        profile: &str,
        endpoint: &str,
        details: &str,
        classified: bool,
    ) {
        if details.trim().is_empty() || endpoint.trim().is_empty() {
            self.observed.remove(&(protocol, id));
            return;
        }
        let now = Instant::now();
        let mut hash = DefaultHasher::new();
        (profile, endpoint, details, classified).hash(&mut hash);
        let fingerprint = hash.finish();
        let is_duplicate = self
            .observed
            .get(&(protocol, id))
            .is_some_and(|&(previous, seen_at)| {
                previous == fingerprint && now.saturating_duration_since(seen_at) < OBSERVE_DEDUP_TTL
            });
        self.observed.insert((protocol, id), (fingerprint, now));
        if !is_duplicate {
            if classified {
                self.submit(Change::Push(Entry::new(protocol, profile, endpoint, details)));
            } else {
                self.record(protocol, profile, endpoint, details);
            }
        }
    }

    pub fn record_envelope(&mut self, envelope: &crate::connection_errors::DiagnosticEnvelope) {
        let protocol = Protocol::from_kind(envelope.protocol);
        let body = if envelope.auto_recovered {
            envelope.format_recovery_summary()
        } else {
            envelope.format_structured()
        };
        self.record_raw(protocol, &envelope.profile_name, &envelope.endpoint, &body);
    }

    pub fn record(
        &mut self,
        protocol: Protocol,
        profile: &str,
        endpoint: &str,
        details: &str,
    ) {
        if details.trim().is_empty() {
            return;
        }
        self.submit(Change::Push(Entry::new(
            protocol,
            profile,
            endpoint,
            &crate::connection_errors::describe(protocol.label(), details),
        )));
    }

    pub fn record_raw(
        &mut self,
        protocol: Protocol,
        profile: &str,
        endpoint: &str,
        details: &str,
    ) {
        if details.trim().is_empty() {
            return;
        }
        self.submit(Change::Push(Entry::new(protocol, profile, endpoint, details)));
    }

    pub fn record_raw_and_remove(
        &mut self,
        protocol: Protocol,
        profile: &str,
        endpoint: &str,
        details: &str,
        cleanup: std::path::PathBuf,
    ) {
        if details.trim().is_empty() {
            let _ = std::fs::remove_file(cleanup);
            return;
        }
        self.submit(Change::PushAndRemove {
            entry: Entry::new(protocol, profile, endpoint, details),
            cleanup,
        });
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn diagnostic_log_snapshot(&self) -> String {
        let mut report = String::new();
        for entry in &self.history.entries {
            report.push_str(&format!(
                "[{} {}] {} | {} | {}\n{}\n\n",
                format_date_eu(entry.at),
                format_time(entry.at),
                entry.protocol.label(),
                entry.profile,
                entry.endpoint,
                entry.details,
            ));
        }
        report
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        let now_instant = Instant::now();
        self.observed.retain(|_, &mut (_, seen_at)| {
            now_instant.saturating_duration_since(seen_at) < OBSERVE_EVICT_AGE
        });
        self.drain_replies();
        if self.visible && !self.was_visible {
            self.submit(Change::Refresh);
        }
        self.was_visible = self.visible;
        if !self.visible {
            self.confirm = false;
            return;
        }
        let now = chrono::Utc::now().timestamp_millis();
        let from = self.filter.from(now);
        let search = self.search.to_lowercase();
        let mut open = true;
        let mut owner = egui::ViewportId::ROOT;
        crate::ui_dialogs::Window::new("msg.7a388eee87a7e5ed")
            .open(&mut open)
            .default_size([1080., 640.])
            .body_scroll(false)
            .show(ctx, |ui| {
                owner = ui.ctx().viewport_id();
                self.render_contents(ui, from, &search);
            });
        self.visible = open;
        if open && self.confirm {
            let mut confirm_open = true;
            let mut delete = false;
            let mut cancel = false;
            crate::ui_dialogs::Window::new("msg.2362f548ebe00eaa")
                .owner(owner)
                .modal(true)
                .open(&mut confirm_open)
                .show(ctx, |ui| {
                    ui.label(crate::i18n::text("msg.d5be4fa0c89d8bf2"));
                    period_picker(ui, "error-log-clear-period", &mut self.clear);
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        cancel = ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked();
                        delete = crate::ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.2362f548ebe00eaa"),
                        )
                        .clicked();
                    });
                    cancel |= ui.input(|input| input.key_pressed(egui::Key::Escape));
                });
            if delete {
                self.submit(Change::Clear {
                    from: self.clear.from(now),
                    through: now,
                });
            }
            self.confirm = confirm_open && !cancel && !delete;
        }
    }

    fn toggle_sort(&mut self, column: SortColumn) {
        if self.sort_column == column {
            self.sort_descending = !self.sort_descending;
        } else {
            self.sort_column = column;
            self.sort_descending = matches!(column, SortColumn::Date | SortColumn::Time);
        }
    }

    fn sorted_rows(&self, from: i64, search: &str) -> Vec<Entry> {
        let mut rows: Vec<Entry> = self
            .history
            .entries
            .iter()
            .filter(|entry| entry.matches(self.protocol, from, search))
            .cloned()
            .collect();
        rows.sort_by(|a, b| compare_entries(a, b, self.sort_column, self.sort_descending));
        rows
    }

    fn render_contents(&mut self, ui: &mut egui::Ui, from: i64, search: &str) {
        let mut copy_clicked = false;
        let has_entries = !self.history.entries.is_empty();
        let has_filtered_rows = !self.sorted_rows(from, search).is_empty();
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("error-log-protocol")
                .selected_text(
                    self.protocol
                        .map_or(crate::i18n::text("msg.c6d3c5f672bea33e"), Protocol::label),
                )
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut self.protocol,
                        None,
                        crate::i18n::text("msg.c6d3c5f672bea33e"),
                    );
                    for protocol in Protocol::ALL {
                        ui.selectable_value(&mut self.protocol, Some(protocol), protocol.label());
                    }
                });
            period_picker(ui, "error-log-period", &mut self.filter);
            if ui
                .add_enabled(
                    has_entries,
                    egui::Button::new(crate::i18n::text("msg.2362f548ebe00eaa")),
                )
                .clicked()
            {
                self.clear = self.filter;
                self.confirm = true;
            }
            if crate::ui_widgets::icon_button(
                ui,
                crate::ui_widgets::Icon::Copy,
                crate::i18n::text("msg.1ecddf40bfeb28ab"),
                false,
                has_filtered_rows,
            )
            .clicked()
            {
                copy_clicked = true;
            }
        });
        if let Some(detail) = &self.disk_error {
            ui.colored_label(
                egui::Color32::LIGHT_RED,
                format!("{}: {detail}", crate::i18n::text("msg.fd517834c491a5f2")),
            );
        }
        ui.separator();
        let mut rows = self.sorted_rows(from, search);
        if self
            .selected
            .is_none_or(|id| !rows.iter().any(|entry| entry.id == id))
        {
            self.selected = rows.first().map(|entry| entry.id);
        }
        if copy_clicked {
            if let Some(entry) = rows.iter().find(|entry| self.selected == Some(entry.id)) {
                let full = format!(
                    "{} · {} · {} · {} {}\n{}",
                    entry.protocol.label(),
                    entry_name(entry),
                    entry_ip(entry),
                    format_date_eu(entry.at),
                    format_time(entry.at),
                    entry.details
                );
                ui.ctx().copy_text(full);
                let cursor = ui.input(|i| i.pointer.latest_pos().or(i.pointer.interact_pos()));
                crate::ui_widgets::cursor_toast_with_fade(
                    ui.ctx(),
                    "msg.cfe5de1fa143a9e5",
                    cursor,
                    2.5,
                );
            }
        }
        crate::ui_widgets::resizable_columns(ui, "connection-error-log", 2, |panels| {
            self.render_left_table(&mut panels[0], from, search, &mut rows);
            let active_entry = rows
                .iter()
                .find(|entry| self.selected == Some(entry.id));
            self.render_right_details(&mut panels[1], active_entry);
        });
    }

    fn render_left_table(
        &mut self,
        ui: &mut egui::Ui,
        from: i64,
        search: &str,
        rows: &mut Vec<Entry>,
    ) {
        crate::ui_widgets::pasteable_singleline_with_id(
            ui,
            ui.scope_id().with("error-log-search"),
            egui::TextEdit::singleline(&mut self.search)
                .hint_text(crate::i18n::text("msg.f859a812a1fdd863"))
                .desired_width(f32::INFINITY),
        );
        ui.add_space(4.0);

        let min_widths = [76.0_f32, 110.0, 124.0, 86.0, 72.0];
        let min_total: f32 = min_widths.iter().sum();
        let avail_w = ui.available_width().max(80.0);
        let extra = (avail_w - min_total).max(0.0);
        let col_widths = [
            min_widths[0],
            min_widths[1] + extra * 0.45,
            min_widths[2] + extra * 0.55,
            min_widths[3],
            min_widths[4],
        ];
        let table_w: f32 = col_widths.iter().sum();
        let header_h = (ui.text_style_height(&egui::TextStyle::Small) + 8.0).max(22.0);
        let row_h = (ui.text_style_height(&egui::TextStyle::Body) + 6.0).max(22.0);
        let body_h = (ui.available_height() - header_h - 6.0).max(60.0);

        egui::ScrollArea::horizontal()
            .id_salt("error-log-table-hscroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_min_width(table_w);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                    let divider_color = ui.visuals().widgets.noninteractive.bg_stroke.color;
                    for (idx, col) in SortColumn::ALL.iter().copied().enumerate() {
                        let width = col_widths[idx];
                        let (rect, resp) =
                            ui.allocate_exact_size(egui::vec2(width, header_h), egui::Sense::click());
                        let active = self.sort_column == col;
                        let bg = if resp.hovered() {
                            ui.visuals().widgets.hovered.weak_bg_fill
                        } else {
                            ui.visuals().faint_bg_color
                        };
                        ui.painter().rect_filled(rect, 0.0, bg);
                        if idx > 0 {
                            ui.painter().line_segment(
                                [rect.left_top(), rect.left_bottom()],
                                egui::Stroke::new(1.0_f32, divider_color),
                            );
                        }
                        let arrow = if active {
                            if self.sort_descending { " ▼" } else { " ▲" }
                        } else {
                            ""
                        };
                        let label = format!("{}{}", col.label(), arrow);
                        let color = if active || resp.hovered() {
                            ui.visuals().strong_text_color()
                        } else {
                            ui.visuals().text_color()
                        };
                        let font = egui::TextStyle::Small.resolve(ui.style());
                        let clip = ui.painter().with_clip_rect(rect.shrink2(egui::vec2(5.0, 0.0)));
                        clip.text(
                            egui::pos2(rect.left() + 6.0, rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            label,
                            font,
                            color,
                        );
                        #[cfg(any(test, feature = "test-support"))]
                        ui.ctx().data_mut(|d| {
                            d.insert_temp(egui::Id::unique(("qa-error-log-header", idx)), rect);
                        });
                        if resp.clicked() {
                            self.toggle_sort(col);
                            *rows = self.sorted_rows(from, search);
                        }
                    }
                });
                let sep_rect = ui.available_rect_before_wrap();
                ui.painter().line_segment(
                    [
                        egui::pos2(sep_rect.left(), sep_rect.top()),
                        egui::pos2(sep_rect.left() + table_w, sep_rect.top()),
                    ],
                    ui.visuals().widgets.noninteractive.bg_stroke,
                );
                ui.add_space(2.0);
                if rows.is_empty() {
                    ui.add_space(6.0);
                    ui.label(crate::i18n::text("msg.3d86c1f204b26395"));
                    return;
                }
                let divider_color = ui
                    .visuals()
                    .widgets
                    .noninteractive
                    .bg_stroke
                    .color
                    .gamma_multiply(0.5);
                egui::ScrollArea::vertical()
                    .id_salt("error-log-entries")
                    .auto_shrink([false, false])
                    .max_height(body_h)
                    .min_scrolled_height(body_h)
                    .show_rows(ui, row_h, rows.len(), |ui, range| {
                        ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                        let font = egui::TextStyle::Body.resolve(ui.style());
                        for row_index in range {
                            let entry = &rows[row_index];
                            let selected = self.selected == Some(entry.id);
                            let (row_rect, row_resp) = ui.allocate_exact_size(
                                egui::vec2(table_w, row_h),
                                egui::Sense::click(),
                            );
                            let fill = if selected {
                                ui.visuals().selection.bg_fill
                            } else if row_resp.hovered() {
                                ui.visuals().widgets.hovered.weak_bg_fill
                            } else if row_index % 2 == 1 {
                                ui.visuals().faint_bg_color.gamma_multiply(0.55)
                            } else {
                                egui::Color32::TRANSPARENT
                            };
                            if fill != egui::Color32::TRANSPARENT {
                                ui.painter().rect_filled(row_rect, 2.0, fill);
                            }
                            if selected {
                                ui.painter().rect_stroke(
                                    row_rect.shrink(0.5),
                                    2.0,
                                    ui.visuals().selection.stroke,
                                    egui::StrokeKind::Inside,
                                );
                            }
                            let date_str = format_date_eu(entry.at);
                            let time_str = format_time(entry.at);
                            let cells = [
                                entry.protocol.label(),
                                entry_name(entry),
                                entry_ip(entry),
                                date_str.as_str(),
                                time_str.as_str(),
                            ];
                            let text_color = if selected {
                                ui.visuals().strong_text_color()
                            } else {
                                ui.visuals().text_color()
                            };
                            let mut x = row_rect.left();
                            for (col_idx, cell_text) in cells.iter().enumerate() {
                                let w = col_widths[col_idx];
                                let cell_rect = egui::Rect::from_min_size(
                                    egui::pos2(x, row_rect.top()),
                                    egui::vec2(w, row_h),
                                );
                                if col_idx > 0 {
                                    ui.painter().line_segment(
                                        [cell_rect.left_top(), cell_rect.left_bottom()],
                                        egui::Stroke::new(1.0_f32, divider_color),
                                    );
                                }
                                let text_max_w = (w - 10.0).max(8.0);
                                let mut job = egui::text::LayoutJob::simple_singleline(
                                    (*cell_text).to_owned(),
                                    font.clone(),
                                    text_color,
                                );
                                job.wrap = egui::text::TextWrapping {
                                    max_width: text_max_w,
                                    max_rows: 1,
                                    break_anywhere: true,
                                    overflow_character: Some('…'),
                                };
                                let galley = ui.fonts_mut(|f| f.layout_job(job));
                                let clip = ui
                                    .painter()
                                    .with_clip_rect(cell_rect.shrink2(egui::vec2(4.0, 0.0)));
                                clip.galley(
                                    egui::pos2(
                                        cell_rect.left() + 6.0,
                                        cell_rect.center().y - galley.size().y * 0.5,
                                    ),
                                    galley,
                                    text_color,
                                );
                                x += w;
                            }
                            let hover_summary = format!(
                                "{} · {} · {} · {} {}",
                                entry.protocol.label(),
                                entry_name(entry),
                                entry_ip(entry),
                                date_str,
                                time_str
                            );
                            #[cfg(any(test, feature = "test-support"))]
                            ui.ctx().data_mut(|d| {
                                d.insert_temp(egui::Id::unique(("qa-error-log-row", entry.id)), row_rect);
                            });
                            let full_ip = entry_ip(entry).to_owned();
                            let full_details = entry.details.clone();
                            let row_resp = row_resp.on_hover_text(&hover_summary);
                            row_resp.context_menu(|ui| {
                                crate::ui_widgets::configure_singleline_menu(ui);
                                if ui
                                    .button(crate::i18n::text("msg.ac848ea8ff2381e6"))
                                    .clicked()
                                {
                                    crate::ui_widgets::copy_text_with_toast(
                                        ui.ctx(),
                                        hover_summary.clone(),
                                    );
                                    ui.close();
                                }
                                if !full_ip.is_empty()
                                    && ui
                                        .button(crate::i18n::text("msg.e7738e2cb98ec6db"))
                                        .clicked()
                                {
                                    crate::ui_widgets::copy_text_with_toast(
                                        ui.ctx(),
                                        full_ip.clone(),
                                    );
                                    ui.close();
                                }
                                if !full_details.is_empty()
                                    && ui
                                        .button(crate::i18n::text("msg.1399431d76a69e6f"))
                                        .clicked()
                                {
                                    crate::ui_widgets::copy_text_with_toast(
                                        ui.ctx(),
                                        full_details.clone(),
                                    );
                                    ui.close();
                                }
                            });
                            if row_resp.clicked() {
                                self.selected = Some(entry.id);
                                self.last_details_selection = None;
                            }
                        }
                    });
            });
    }

    fn render_right_details(&mut self, ui: &mut egui::Ui, active: Option<&Entry>) {
        let outer = ui.available_rect_before_wrap();
        let outer = egui::Rect::from_min_size(
            outer.min,
            egui::vec2(outer.width().max(80.0), outer.height().max(80.0)),
        );
        let legend_text = if let Some(entry) = active {
            format!(
                "{}  ·  {}  ·  {}  ·  {}  {}",
                entry.protocol.label(),
                entry_name(entry),
                entry_ip(entry),
                format_date_eu(entry.at),
                format_time(entry.at),
            )
        } else {
            crate::i18n::text("msg.edd758d3fe28bdd4").to_owned()
        };

        let legend_font = egui::TextStyle::Small.resolve(ui.style());
        let legend_max_w = (outer.width() - 32.0).max(40.0);
        let legend_galley = ui.fonts_mut(|fonts| {
            fonts.layout(
                legend_text.clone(),
                legend_font,
                ui.visuals().strong_text_color(),
                legend_max_w,
            )
        });
        let first_line_h = legend_galley
            .rows
            .first()
            .map(|row| row.rect().height())
            .unwrap_or(14.0);
        let border_top = outer.top() + first_line_h * 0.5;
        let frame_rect = egui::Rect::from_min_max(egui::pos2(outer.left(), border_top), outer.max);

        ui.painter().rect(
            frame_rect,
            4.0,
            ui.visuals().extreme_bg_color,
            ui.visuals().widgets.noninteractive.bg_stroke,
            egui::StrokeKind::Inside,
        );

        let legend_pos = egui::pos2(outer.left() + 12.0, outer.top());
        let legend_bg = egui::Rect::from_min_size(
            egui::pos2(legend_pos.x - 6.0, legend_pos.y - 1.0),
            egui::vec2(legend_galley.size().x + 12.0, legend_galley.size().y + 2.0),
        );
        ui.painter()
            .rect_filled(legend_bg, 2.0, ui.visuals().panel_fill);
        ui.painter()
            .galley(legend_pos, legend_galley, ui.visuals().strong_text_color());
        #[cfg(any(test, feature = "test-support"))]
        ui.ctx().data_mut(|d| {
            d.insert_temp(egui::Id::unique("qa-error-log-frame-legend"), legend_text);
            d.insert_temp(egui::Id::unique("qa-error-log-frame-rect"), frame_rect);
        });

        let details_id = ui.scope_id().with("error-log-details-text");
        let pointer_in_frame = ui.input(|i| {
            i.pointer
                .latest_pos()
                .or(i.pointer.interact_pos())
                .is_some_and(|p| frame_rect.contains(p))
        });
        let details_focused = ui.memory(|m| m.has_focus(details_id));
        let (zoom_steps, zoom_reset) = ui.ctx().input_mut(|input| {
            crate::ui_widgets::take_font_zoom_with_reset_for(
                &mut input.events,
                details_focused || pointer_in_frame,
                pointer_in_frame,
            )
        });
        let default_size = egui::TextStyle::Body.resolve(ui.style()).size;
        if zoom_reset || zoom_steps != 0.0 {
            let next = if zoom_reset {
                default_size
            } else {
                crate::panel_zoom::file_panel_zoom(DETAILS_ZOOM_KEY).unwrap_or(default_size)
                    + zoom_steps
            };
            crate::panel_zoom::record_file_panel_zoom(DETAILS_ZOOM_KEY, next);
        }
        let details_zoom = crate::panel_zoom::file_panel_zoom(DETAILS_ZOOM_KEY);

        let content_top = (legend_bg.bottom() + 6.0).min(frame_rect.bottom());
        let inner_rect = egui::Rect::from_min_max(
            egui::pos2(frame_rect.left() + 8.0, content_top),
            egui::pos2(
                (frame_rect.right() - 8.0).max(frame_rect.left() + 16.0),
                (frame_rect.bottom() - 8.0).max(content_top + 16.0),
            ),
        );
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inner_rect)
                .layout(egui::Layout::top_down(egui::Align::LEFT)),
        );
        child.set_clip_rect(inner_rect);
        if let Some(entry) = active {
            let entry_id = entry.id;
            let details_text = entry.details.as_str();
            child.scope(|ui| {
                if let Some(size) = details_zoom {
                    crate::panel_zoom::apply_panel_zoom(ui, size);
                }
                egui::ScrollArea::vertical()
                    .id_salt("error-log-details")
                    .auto_shrink([false, false])
                    .max_height(inner_rect.height())
                    .min_scrolled_height(inner_rect.height())
                    .show(ui, |ui| {
                        let mut text_slice = details_text;
                        let details_response = crate::ui_widgets::pasteable_readonly_multiline(
                            ui,
                            egui::TextEdit::multiline(&mut text_slice)
                                .id(details_id)
                                .frame(egui::Frame::NONE)
                                .desired_width(f32::INFINITY)
                                .desired_rows(1)
                                .margin(egui::Margin::ZERO),
                        );
                        #[cfg(any(test, feature = "test-support"))]
                        ui.ctx().data_mut(|d| {
                            d.insert_temp(
                                egui::Id::unique("qa-error-log-details-rect"),
                                details_response.rect,
                            );
                        });
                        if let Some(range) = egui::TextEdit::load_state(ui.ctx(), details_id)
                            .and_then(|state| state.cursor.char_range())
                        {
                            let min_idx = range.primary.index.0.min(range.secondary.index.0);
                            let max_idx = range.primary.index.0.max(range.secondary.index.0);
                            let selection_key = (entry_id, min_idx, max_idx);
                            if min_idx < max_idx {
                                let pointer_released = ui.input(|i| i.pointer.primary_released())
                                    || details_response.drag_stopped();
                                if pointer_released
                                    && self.last_details_selection != Some(selection_key)
                                {
                                    let selected =
                                        selected_substring(details_text, min_idx, max_idx);
                                    if !selected.is_empty() {
                                        ui.ctx().copy_text(selected);
                                        let cursor = ui.input(|i| {
                                            i.pointer.latest_pos().or(i.pointer.interact_pos())
                                        });
                                        crate::ui_widgets::cursor_toast_with_fade(
                                            ui.ctx(),
                                            "msg.cfe5de1fa143a9e5",
                                            cursor,
                                            2.5,
                                        );
                                        self.last_details_selection = Some(selection_key);
                                    }
                                }
                            } else if self
                                .last_details_selection
                                .is_some_and(|(id, _, _)| id == entry_id)
                            {
                                self.last_details_selection = None;
                            }
                        }
                    });
            });
        }
        ui.advance_cursor_after_rect(outer);
    }
}

fn entry_name(entry: &Entry) -> &str {
    let trimmed = entry.profile.trim();
    if trimmed.is_empty() {
        "—"
    } else {
        trimmed
    }
}

fn entry_ip(entry: &Entry) -> &str {
    let trimmed = entry.endpoint.trim();
    if trimmed.is_empty() {
        "—"
    } else {
        trimmed
    }
}

fn selected_substring(text: &str, start_char: usize, end_char: usize) -> String {
    text.chars()
        .skip(start_char)
        .take(end_char.saturating_sub(start_char))
        .collect()
}

fn local_datetime(at: i64) -> Option<chrono::DateTime<chrono::Local>> {
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(at)
        .map(|time| time.with_timezone(&chrono::Local))
}

fn format_date_eu(at: i64) -> String {
    local_datetime(at)
        .map(|time| time.format("%d.%m.%Y").to_string())
        .unwrap_or_default()
}

fn format_time(at: i64) -> String {
    local_datetime(at)
        .map(|time| time.format("%H:%M:%S").to_string())
        .unwrap_or_default()
}

fn local_date_key(at: i64) -> (i32, u32, u32) {
    use chrono::Datelike as _;
    local_datetime(at)
        .map(|dt| (dt.year(), dt.month(), dt.day()))
        .unwrap_or((0, 0, 0))
}

fn local_time_key(at: i64) -> (u32, u32, u32, u32) {
    use chrono::Timelike as _;
    local_datetime(at)
        .map(|dt| (dt.hour(), dt.minute(), dt.second(), dt.nanosecond() / 1_000_000))
        .unwrap_or((0, 0, 0, 0))
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum EndpointKey {
    Ipv4([u8; 4], u16),
    Ipv6([u16; 8], u16),
    Other(String),
}

fn parse_endpoint_key(endpoint: &str) -> EndpointKey {
    let trimmed = endpoint.trim();
    if let Ok(ip) = trimmed.parse::<std::net::Ipv4Addr>() {
        return EndpointKey::Ipv4(ip.octets(), 0);
    }
    if let Some((host, port)) = trimmed.rsplit_once(':') {
        if let (Ok(ip), Ok(port)) = (host.parse::<std::net::Ipv4Addr>(), port.parse::<u16>()) {
            return EndpointKey::Ipv4(ip.octets(), port);
        }
    }
    if let Ok(ip) = trimmed.parse::<std::net::Ipv6Addr>() {
        return EndpointKey::Ipv6(ip.segments(), 0);
    }
    if let Some(inner) = trimmed.strip_prefix('[') {
        if let Some(host) = inner.strip_suffix(']') {
            if let Ok(ip) = host.parse::<std::net::Ipv6Addr>() {
                return EndpointKey::Ipv6(ip.segments(), 0);
            }
        }
        if let Some((host, port)) = inner.rsplit_once("]:") {
            if let (Ok(ip), Ok(port)) = (host.parse::<std::net::Ipv6Addr>(), port.parse::<u16>()) {
                return EndpointKey::Ipv6(ip.segments(), port);
            }
        }
    }
    EndpointKey::Other(trimmed.to_lowercase())
}

fn compare_endpoint(a: &str, b: &str) -> std::cmp::Ordering {
    parse_endpoint_key(a)
        .cmp(&parse_endpoint_key(b))
        .then_with(|| a.cmp(b))
}

fn compare_entries(
    a: &Entry,
    b: &Entry,
    column: SortColumn,
    descending: bool,
) -> std::cmp::Ordering {
    let ord = match column {
        SortColumn::Protocol => a
            .protocol
            .label()
            .cmp(b.protocol.label())
            .then_with(|| a.at.cmp(&b.at))
            .then_with(|| a.id.cmp(&b.id)),
        SortColumn::Name => a
            .profile
            .to_lowercase()
            .cmp(&b.profile.to_lowercase())
            .then_with(|| a.profile.cmp(&b.profile))
            .then_with(|| a.at.cmp(&b.at))
            .then_with(|| a.id.cmp(&b.id)),
        SortColumn::Ip => compare_endpoint(&a.endpoint, &b.endpoint)
            .then_with(|| a.at.cmp(&b.at))
            .then_with(|| a.id.cmp(&b.id)),
        SortColumn::Date => local_date_key(a.at)
            .cmp(&local_date_key(b.at))
            .then_with(|| a.at.cmp(&b.at))
            .then_with(|| a.id.cmp(&b.id)),
        SortColumn::Time => local_time_key(a.at)
            .cmp(&local_time_key(b.at))
            .then_with(|| a.at.cmp(&b.at))
            .then_with(|| a.id.cmp(&b.id)),
    };
    if descending {
        ord.reverse()
    } else {
        ord
    }
}

fn period_picker(ui: &mut egui::Ui, id: &str, period: &mut Period) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(period.label())
        .show_ui(ui, |ui| {
            for option in Period::ALL {
                ui.selectable_value(period, option, option.label());
            }
        });
}


