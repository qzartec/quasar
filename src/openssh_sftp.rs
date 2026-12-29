use crate::{session::Session, ssh_options::ConnectMethod};
use anyhow::{anyhow, bail, Context, Result};
use rand_core::{OsRng, RngCore};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    ffi::OsString,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};

const SSH_FXP_INIT: u8 = 1;
const SSH_FXP_VERSION: u8 = 2;
const SSH_FXP_OPEN: u8 = 3;
const SSH_FXP_CLOSE: u8 = 4;
const SSH_FXP_READ: u8 = 5;
const SSH_FXP_WRITE: u8 = 6;
const SSH_FXP_LSTAT: u8 = 7;
const SSH_FXP_SETSTAT: u8 = 9;
const SSH_FXP_OPENDIR: u8 = 11;
const SSH_FXP_READDIR: u8 = 12;
const SSH_FXP_REMOVE: u8 = 13;
const SSH_FXP_MKDIR: u8 = 14;
const SSH_FXP_RMDIR: u8 = 15;
const SSH_FXP_REALPATH: u8 = 16;
const SSH_FXP_STAT: u8 = 17;
const SSH_FXP_RENAME: u8 = 18;
const SSH_FXP_EXTENDED: u8 = 200;

const SSH_FXP_STATUS: u8 = 101;
const SSH_FXP_HANDLE: u8 = 102;
const SSH_FXP_DATA: u8 = 103;
const SSH_FXP_NAME: u8 = 104;
const SSH_FXP_ATTRS: u8 = 105;

pub const EXT_POSIX_RENAME: &str = "posix-rename@openssh.com";
pub const EXT_HARDLINK: &str = "hardlink@openssh.com";

pub const SSH_FXF_READ: u32 = 0x0000_0001;
pub const SSH_FXF_WRITE: u32 = 0x0000_0002;
pub const SSH_FXF_CREAT: u32 = 0x0000_0008;
pub const SSH_FXF_TRUNC: u32 = 0x0000_0010;
pub const SSH_FXF_EXCL: u32 = 0x0000_0020;

const SSH_FILEXFER_ATTR_SIZE: u32 = 0x0000_0001;
const SSH_FILEXFER_ATTR_UIDGID: u32 = 0x0000_0002;
const SSH_FILEXFER_ATTR_PERMISSIONS: u32 = 0x0000_0004;
const SSH_FILEXFER_ATTR_ACMODTIME: u32 = 0x0000_0008;
const SSH_FILEXFER_ATTR_EXTENDED: u32 = 0x8000_0000;

pub const SSH_FX_OK: u32 = 0;
pub const SSH_FX_EOF: u32 = 1;
pub const SSH_FX_NO_SUCH_FILE: u32 = 2;
pub const SSH_FX_PERMISSION_DENIED: u32 = 3;
pub const SSH_FX_FAILURE: u32 = 4;
pub const SSH_FX_OP_UNSUPPORTED: u32 = 8;

const SFTP_PROTOCOL_VERSION: u32 = 3;
const MAX_PACKET_SIZE: usize = 4 * 1024 * 1024;
const IO_CHUNK_SIZE: usize = 32 * 1024;
const MIN_PIPELINE_CHUNK_BYTES: usize = 4 * 1024;
const OWNED_MAX_CHUNK_BYTES: usize = 128 * 1024;
const OWNED_START_IN_FLIGHT: usize = 16;
const OWNED_MAX_IN_FLIGHT: usize = 64;
const OWNED_MAX_BYTES_IN_FLIGHT: usize = 16 * 1024 * 1024;
const SHARED_CHUNK_BYTES: usize = 128 * 1024;
const SHARED_MAX_IN_FLIGHT: usize = 2;
const SHARED_MAX_BYTES_IN_FLIGHT: usize = 2 * 128 * 1024;
const SILENT_CHANNEL_TIMEOUT_SECS: u64 = 15;
const RELAY_MAX_BUFFER_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferLaneKind {
    Owned,
    Shared,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SftpWindowTuner {
    pub kind: TransferLaneKind,
    pub chunk_bytes: usize,
    pub max_in_flight: usize,
    pub max_bytes_in_flight: usize,
}

#[allow(dead_code)]
impl SftpWindowTuner {
    pub fn new(kind: TransferLaneKind) -> Self {
        match kind {
            TransferLaneKind::Owned => Self {
                kind,
                chunk_bytes: IO_CHUNK_SIZE,
                max_in_flight: OWNED_START_IN_FLIGHT,
                max_bytes_in_flight: OWNED_MAX_BYTES_IN_FLIGHT,
            },
            TransferLaneKind::Shared => Self {
                kind,
                chunk_bytes: SHARED_CHUNK_BYTES,
                max_in_flight: SHARED_MAX_IN_FLIGHT,
                max_bytes_in_flight: SHARED_MAX_BYTES_IN_FLIGHT,
            },
        }
    }

    pub fn effective_max_in_flight(&self) -> usize {
        let by_bytes = (self.max_bytes_in_flight / self.chunk_bytes.max(1)).max(1);
        let cap = match self.kind {
            TransferLaneKind::Owned => OWNED_MAX_IN_FLIGHT,
            TransferLaneKind::Shared => SHARED_MAX_IN_FLIGHT,
        };
        self.max_in_flight.min(by_bytes).min(cap).max(1)
    }

    pub fn on_full_chunk(&mut self, rtt_ms: u64) {
        if self.kind == TransferLaneKind::Shared {
            self.chunk_bytes = self
                .chunk_bytes
                .clamp(MIN_PIPELINE_CHUNK_BYTES, SHARED_CHUNK_BYTES);
            self.max_in_flight = self.max_in_flight.clamp(1, SHARED_MAX_IN_FLIGHT);
            self.max_bytes_in_flight = SHARED_MAX_BYTES_IN_FLIGHT;
            return;
        }
        if rtt_ms <= 250 {
            self.chunk_bytes = self
                .chunk_bytes
                .saturating_mul(2)
                .clamp(IO_CHUNK_SIZE, OWNED_MAX_CHUNK_BYTES);
            let step = if rtt_ms <= 100 { 2 } else { 1 };
            self.max_in_flight = self
                .max_in_flight
                .saturating_add(step)
                .min(OWNED_MAX_IN_FLIGHT);
        }
    }

    pub fn on_short_read(&mut self, received: usize) {
        if received > 0 && received < self.chunk_bytes {
            self.chunk_bytes = received.max(MIN_PIPELINE_CHUNK_BYTES);
        }
    }

    pub fn on_timeout_or_congestion(&mut self) {
        self.max_in_flight = (self.max_in_flight / 2).max(1);
        if self.kind == TransferLaneKind::Owned && self.chunk_bytes > IO_CHUNK_SIZE {
            self.chunk_bytes = (self.chunk_bytes / 2).max(IO_CHUNK_SIZE);
        }
    }
}

impl Default for SftpWindowTuner {
    fn default() -> Self {
        Self::new(TransferLaneKind::Owned)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReaddirLimits {
    pub max_entries: usize,
    pub max_total_bytes: usize,
    pub empty_reply_timeout_secs: u64,
    pub total_timeout_secs: u64,
}

impl Default for ReaddirLimits {
    fn default() -> Self {
        Self {
            max_entries: 200_000,
            max_total_bytes: 128 * 1024 * 1024,
            empty_reply_timeout_secs: 60,
            total_timeout_secs: 600,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileAttrs {
    pub size: Option<u64>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub permissions: Option<u32>,
    pub atime: Option<u32>,
    pub mtime: Option<u32>,
}

impl FileAttrs {
    pub fn is_dir(&self) -> bool {
        self.permissions
            .is_some_and(|mode| (mode & 0o170_000) == 0o040_000)
    }

    pub fn is_symlink(&self) -> bool {
        self.permissions
            .is_some_and(|mode| (mode & 0o170_000) == 0o120_000)
    }

    pub fn is_file(&self) -> bool {
        self.permissions
            .is_some_and(|mode| (mode & 0o170_000) == 0o100_000)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirEntry {
    pub filename: String,
    pub longname: String,
    pub attrs: FileAttrs,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SftpStatusError {
    pub code: u32,
    pub message: String,
}

impl std::fmt::Display for SftpStatusError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let base = match self.code {
            SSH_FX_NO_SUCH_FILE => crate::i18n::text("msg.912196c89e3279d2"),
            SSH_FX_PERMISSION_DENIED => crate::i18n::text("msg.0087ae35d05258e6"),
            SSH_FX_OP_UNSUPPORTED => crate::i18n::text("msg.143bc7b0650072a7"),
            _ => crate::i18n::text("msg.053e94142fa0b947"),
        };
        if self.message.is_empty() {
            write!(f, "{base} ({})", self.code)
        } else {
            write!(f, "{base} ({}): {}", self.code, self.message)
        }
    }
}

impl std::error::Error for SftpStatusError {}

struct WireWriter {
    buf: Vec<u8>,
}

impl WireWriter {
    fn new() -> Self {
        Self { buf: Vec::new() }
    }

    fn write_u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    fn write_u64(&mut self, v: u64) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    fn write_bytes(&mut self, data: &[u8]) {
        self.write_u32(data.len() as u32);
        self.buf.extend_from_slice(data);
    }

    fn write_str(&mut self, s: &str) {
        self.write_bytes(s.as_bytes());
    }

    fn write_attrs(&mut self, attrs: &FileAttrs) {
        let mut flags = 0u32;
        if attrs.size.is_some() {
            flags |= SSH_FILEXFER_ATTR_SIZE;
        }
        if attrs.uid.is_some() && attrs.gid.is_some() {
            flags |= SSH_FILEXFER_ATTR_UIDGID;
        }
        if attrs.permissions.is_some() {
            flags |= SSH_FILEXFER_ATTR_PERMISSIONS;
        }
        if attrs.atime.is_some() && attrs.mtime.is_some() {
            flags |= SSH_FILEXFER_ATTR_ACMODTIME;
        }
        self.write_u32(flags);
        if let Some(size) = attrs.size {
            self.write_u64(size);
        }
        if let (Some(uid), Some(gid)) = (attrs.uid, attrs.gid) {
            self.write_u32(uid);
            self.write_u32(gid);
        }
        if let Some(perm) = attrs.permissions {
            self.write_u32(perm);
        }
        if let (Some(atime), Some(mtime)) = (attrs.atime, attrs.mtime) {
            self.write_u32(atime);
            self.write_u32(mtime);
        }
    }

    fn into_bytes(self) -> Vec<u8> {
        self.buf
    }
}

struct WireReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> WireReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    fn read_u32(&mut self) -> Result<u32> {
        if self.remaining() < 4 {
            bail!(crate::i18n::text("msg.4146350008a5b577"));
        }
        let val = u32::from_be_bytes(self.data[self.pos..self.pos + 4].try_into().unwrap());
        self.pos += 4;
        Ok(val)
    }

    fn read_u64(&mut self) -> Result<u64> {
        if self.remaining() < 8 {
            bail!(crate::i18n::text("msg.4146350008a5b577"));
        }
        let val = u64::from_be_bytes(self.data[self.pos..self.pos + 8].try_into().unwrap());
        self.pos += 8;
        Ok(val)
    }

    fn read_bytes(&mut self) -> Result<Vec<u8>> {
        let len = self.read_u32()? as usize;
        if self.remaining() < len {
            bail!(crate::i18n::text("msg.4146350008a5b577"));
        }
        let slice = self.data[self.pos..self.pos + len].to_vec();
        self.pos += len;
        Ok(slice)
    }

    fn read_string(&mut self) -> Result<String> {
        let raw = self.read_bytes()?;
        Ok(String::from_utf8_lossy(&raw).into_owned())
    }

    fn read_attrs(&mut self) -> Result<FileAttrs> {
        let flags = self.read_u32()?;
        let mut attrs = FileAttrs::default();
        if (flags & SSH_FILEXFER_ATTR_SIZE) != 0 {
            attrs.size = Some(self.read_u64()?);
        }
        if (flags & SSH_FILEXFER_ATTR_UIDGID) != 0 {
            attrs.uid = Some(self.read_u32()?);
            attrs.gid = Some(self.read_u32()?);
        }
        if (flags & SSH_FILEXFER_ATTR_PERMISSIONS) != 0 {
            attrs.permissions = Some(self.read_u32()?);
        }
        if (flags & SSH_FILEXFER_ATTR_ACMODTIME) != 0 {
            attrs.atime = Some(self.read_u32()?);
            attrs.mtime = Some(self.read_u32()?);
        }
        if (flags & SSH_FILEXFER_ATTR_EXTENDED) != 0 {
            let count = self.read_u32()?;
            for _ in 0..count {
                let _ = self.read_bytes()?;
                let _ = self.read_bytes()?;
            }
        }
        Ok(attrs)
    }
}

struct RecvWatchdogState {
    deadline: Option<Instant>,
    stalled: bool,
    shutdown: bool,
}

struct RecvWatchdog {
    shared: Arc<(Mutex<RecvWatchdogState>, std::sync::Condvar)>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl RecvWatchdog {
    fn new(on_stall: Arc<dyn Fn() + Send + Sync>) -> Self {
        let shared = Arc::new((
            Mutex::new(RecvWatchdogState {
                deadline: None,
                stalled: false,
                shutdown: false,
            }),
            std::sync::Condvar::new(),
        ));
        let worker_shared = shared.clone();
        let thread = std::thread::Builder::new()
            .name("openssh-sftp-watchdog".into())
            .spawn(move || {
                let (lock, cvar) = &*worker_shared;
                let mut state = match lock.lock() {
                    Ok(g) => g,
                    Err(e) => e.into_inner(),
                };
                loop {
                    if state.shutdown {
                        break;
                    }
                    let Some(deadline) = state.deadline else {
                        state = match cvar.wait(state) {
                            Ok(g) => g,
                            Err(e) => e.into_inner(),
                        };
                        continue;
                    };
                    let now = Instant::now();
                    if now >= deadline {
                        state.deadline = None;
                        state.stalled = true;
                        drop(state);
                        on_stall();
                        state = match lock.lock() {
                            Ok(g) => g,
                            Err(e) => e.into_inner(),
                        };
                        continue;
                    }
                    let wait_for = deadline.saturating_duration_since(now);
                    let (next_state, _) = match cvar.wait_timeout(state, wait_for) {
                        Ok(pair) => pair,
                        Err(e) => e.into_inner(),
                    };
                    state = next_state;
                }
            })
            .ok();
        Self { shared, thread }
    }

    fn arm(&self, timeout: Duration) {
        let (lock, cvar) = &*self.shared;
        let mut state = match lock.lock() {
            Ok(g) => g,
            Err(e) => e.into_inner(),
        };
        state.deadline = Some(Instant::now() + timeout);
        state.stalled = false;
        cvar.notify_one();
    }

    fn disarm(&self) -> bool {
        let (lock, cvar) = &*self.shared;
        let mut state = match lock.lock() {
            Ok(g) => g,
            Err(e) => e.into_inner(),
        };
        state.deadline = None;
        let stalled = state.stalled;
        state.stalled = false;
        cvar.notify_one();
        stalled
    }
}

impl Drop for RecvWatchdog {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.shared;
        {
            let mut state = match lock.lock() {
                Ok(g) => g,
                Err(e) => e.into_inner(),
            };
            state.shutdown = true;
            state.deadline = None;
            cvar.notify_one();
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

pub struct SftpTransport<R: Read, W: Write> {
    reader: R,
    writer: W,
    next_id: u32,
    version: u32,
    extensions: BTreeMap<String, String>,
    last_heard: Instant,
    poisoned: bool,
    lane_kind: TransferLaneKind,
    silent_timeout: Duration,
    watchdog: Option<RecvWatchdog>,
}

pub struct OpenHandle<'a, R: Read, W: Write> {
    transport: &'a mut SftpTransport<R, W>,
    handle: Vec<u8>,
    closed: bool,
}

#[allow(dead_code)]
impl<'a, R: Read, W: Write> OpenHandle<'a, R, W> {
    pub fn new(transport: &'a mut SftpTransport<R, W>, handle: Vec<u8>) -> Self {
        Self {
            transport,
            handle,
            closed: false,
        }
    }

    pub fn handle(&self) -> &[u8] {
        &self.handle
    }

    pub fn transport_mut(&mut self) -> &mut SftpTransport<R, W> {
        self.transport
    }

    pub fn close(mut self) -> Result<()> {
        self.closed = true;
        if self.transport.poisoned {
            return Ok(());
        }
        self.transport.close_handle(&self.handle)
    }
}

impl<R: Read, W: Write> Drop for OpenHandle<'_, R, W> {
    fn drop(&mut self) {
        if !self.closed && !self.transport.poisoned {
            let _ = self.transport.close_handle(&self.handle);
            self.closed = true;
        }
    }
}

#[cfg_attr(not(test), allow(dead_code))]
impl<R: Read, W: Write> SftpTransport<R, W> {
    pub fn new(reader: R, writer: W) -> Result<Self> {
        let mut transport = Self {
            reader,
            writer,
            next_id: 1,
            version: 0,
            extensions: BTreeMap::new(),
            last_heard: Instant::now(),
            poisoned: false,
            lane_kind: TransferLaneKind::Owned,
            silent_timeout: Duration::from_secs(SILENT_CHANNEL_TIMEOUT_SECS),
            watchdog: None,
        };
        transport.init()?;
        Ok(transport)
    }

    pub fn set_stall_killer(&mut self, on_stall: Arc<dyn Fn() + Send + Sync>) {
        self.watchdog = Some(RecvWatchdog::new(on_stall));
    }

    

    #[allow(dead_code)]
    pub fn is_poisoned(&self) -> bool {
        self.poisoned
    }

    #[allow(dead_code)]
    pub fn last_heard(&self) -> Instant {
        self.last_heard
    }

    #[allow(dead_code)]
    pub fn is_channel_silent(&self) -> bool {
        self.last_heard.elapsed() >= self.silent_timeout
    }

    #[allow(dead_code)]
    pub fn set_lane_kind(&mut self, kind: TransferLaneKind) {
        self.lane_kind = kind;
    }

    #[allow(dead_code)]
    pub fn lane_kind(&self) -> TransferLaneKind {
        self.lane_kind
    }

    #[allow(dead_code)]
    pub fn protocol_version(&self) -> u32 {
        self.version
    }

    #[allow(dead_code)]
    pub fn extensions(&self) -> &BTreeMap<String, String> {
        &self.extensions
    }

    pub fn has_extension(&self, name: &str) -> bool {
        self.extensions.contains_key(name)
    }

    pub fn supports_posix_rename(&self) -> bool {
        self.has_extension(EXT_POSIX_RENAME)
    }

    #[allow(dead_code)]
    pub fn supports_hardlink(&self) -> bool {
        self.has_extension(EXT_HARDLINK)
    }

    fn alloc_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        id
    }

    fn send_packet_unflushed(&mut self, packet_type: u8, payload: &[u8]) -> Result<()> {
        if self.poisoned {
            bail!(crate::i18n::text("msg.12eaccb666110278"));
        }
        let total_len = payload
            .len()
            .checked_add(1)
            .ok_or_else(|| anyhow!(crate::i18n::text("msg.5f0f31cc1e51cfd4")))?;
        if total_len > MAX_PACKET_SIZE {
            bail!(crate::i18n::text("msg.5f0f31cc1e51cfd4"));
        }
        self.writer.write_all(&(total_len as u32).to_be_bytes())?;
        self.writer.write_all(&[packet_type])?;
        self.writer.write_all(payload)?;
        Ok(())
    }

    fn send_packet(&mut self, packet_type: u8, payload: &[u8]) -> Result<()> {
        self.send_packet_unflushed(packet_type, payload)?;
        self.writer.flush()?;
        Ok(())
    }

    fn recv_packet(&mut self) -> Result<(u8, Vec<u8>)> {
        if self.poisoned {
            bail!(crate::i18n::text("msg.12eaccb666110278"));
        }
        let started = Instant::now();
        if let Some(watchdog) = &self.watchdog {
            watchdog.arm(self.silent_timeout);
        }
        let read_res = (|| -> std::io::Result<(u8, Vec<u8>)> {
            let mut len_buf = [0u8; 4];
            self.reader.read_exact(&mut len_buf)?;
            let total_len = u32::from_be_bytes(len_buf) as usize;
            if total_len == 0 || total_len > MAX_PACKET_SIZE {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "invalid sftp packet size",
                ));
            }
            let mut body = vec![0u8; total_len];
            self.reader.read_exact(&mut body)?;
            let packet_type = body[0];
            Ok((packet_type, body[1..].to_vec()))
        })();
        let stalled = self.watchdog.as_ref().is_some_and(RecvWatchdog::disarm);
        match read_res {
            Ok((packet_type, payload)) => {
                self.last_heard = Instant::now();
                Ok((packet_type, payload))
            }
            Err(error) => {
                self.poisoned = true;
                if stalled || started.elapsed() >= self.silent_timeout {
                    return Err(anyhow::Error::new(crate::sftp::StallTimeout {
                        elapsed_secs: started
                            .elapsed()
                            .as_secs()
                            .max(self.silent_timeout.as_secs()),
                    }));
                }
                if error.kind() == std::io::ErrorKind::InvalidData {
                    bail!(crate::i18n::text("msg.4146350008a5b577"));
                }
                Err(anyhow::Error::from(error).context(crate::i18n::text("msg.12eaccb666110278")))
            }
        }
    }

    fn init(&mut self) -> Result<()> {
        let mut w = WireWriter::new();
        w.write_u32(SFTP_PROTOCOL_VERSION);
        self.send_packet(SSH_FXP_INIT, &w.into_bytes())?;
        let (ptype, payload) = self.recv_packet()?;
        if ptype != SSH_FXP_VERSION {
            bail!(crate::i18n::text("msg.4146350008a5b577"));
        }
        let mut r = WireReader::new(&payload);
        self.version = r.read_u32()?;
        self.extensions.clear();
        while r.remaining() >= 4 {
            let Ok(name) = r.read_string() else {
                break;
            };
            let Ok(data) = r.read_string() else {
                break;
            };
            self.extensions.insert(name, data);
        }
        Ok(())
    }

    fn parse_status_error(r: &mut WireReader<'_>) -> Result<SftpStatusError> {
        let code = r.read_u32()?;
        let message = if r.remaining() >= 4 {
            r.read_string()?
        } else {
            String::new()
        };
        Ok(SftpStatusError { code, message })
    }

    fn expect_status_ok(&mut self, expected_id: u32) -> Result<()> {
        let (ptype, payload) = self.recv_packet()?;
        if ptype != SSH_FXP_STATUS {
            bail!(crate::i18n::text("msg.4146350008a5b577"));
        }
        let mut r = WireReader::new(&payload);
        let id = r.read_u32()?;
        if id != expected_id {
            bail!(crate::i18n::text("msg.4146350008a5b577"));
        }
        let status = Self::parse_status_error(&mut r)?;
        if status.code == SSH_FX_OK {
            Ok(())
        } else {
            Err(anyhow::Error::new(status))
        }
    }

    fn expect_handle(&mut self, expected_id: u32) -> Result<Vec<u8>> {
        let (ptype, payload) = self.recv_packet()?;
        let mut r = WireReader::new(&payload);
        let id = r.read_u32()?;
        if id != expected_id {
            bail!(crate::i18n::text("msg.4146350008a5b577"));
        }
        match ptype {
            SSH_FXP_HANDLE => r.read_bytes(),
            SSH_FXP_STATUS => Err(anyhow::Error::new(Self::parse_status_error(&mut r)?)),
            _ => bail!(crate::i18n::text("msg.4146350008a5b577")),
        }
    }

    fn expect_attrs(&mut self, expected_id: u32) -> Result<FileAttrs> {
        let (ptype, payload) = self.recv_packet()?;
        let mut r = WireReader::new(&payload);
        let id = r.read_u32()?;
        if id != expected_id {
            bail!(crate::i18n::text("msg.4146350008a5b577"));
        }
        match ptype {
            SSH_FXP_ATTRS => r.read_attrs(),
            SSH_FXP_STATUS => Err(anyhow::Error::new(Self::parse_status_error(&mut r)?)),
            _ => bail!(crate::i18n::text("msg.4146350008a5b577")),
        }
    }

    fn close_handle(&mut self, handle: &[u8]) -> Result<()> {
        let id = self.alloc_id();
        let mut w = WireWriter::new();
        w.write_u32(id);
        w.write_bytes(handle);
        self.send_packet(SSH_FXP_CLOSE, &w.into_bytes())?;
        self.expect_status_ok(id)
    }

    pub fn realpath(&mut self, path: &str) -> Result<String> {
        let id = self.alloc_id();
        let mut w = WireWriter::new();
        w.write_u32(id);
        w.write_str(path);
        self.send_packet(SSH_FXP_REALPATH, &w.into_bytes())?;
        let (ptype, payload) = self.recv_packet()?;
        let mut r = WireReader::new(&payload);
        let resp_id = r.read_u32()?;
        if resp_id != id {
            bail!(crate::i18n::text("msg.4146350008a5b577"));
        }
        match ptype {
            SSH_FXP_NAME => {
                let count = r.read_u32()?;
                if count == 0 {
                    bail!(crate::i18n::text("msg.4146350008a5b577"));
                }
                r.read_string()
            }
            SSH_FXP_STATUS => Err(anyhow::Error::new(Self::parse_status_error(&mut r)?)),
            _ => bail!(crate::i18n::text("msg.4146350008a5b577")),
        }
    }

    pub fn stat(&mut self, path: &str) -> Result<FileAttrs> {
        let id = self.alloc_id();
        let mut w = WireWriter::new();
        w.write_u32(id);
        w.write_str(path);
        self.send_packet(SSH_FXP_STAT, &w.into_bytes())?;
        self.expect_attrs(id)
    }

    pub fn stat_or_readdir_fallback(&mut self, path: &str) -> Result<FileAttrs> {
        match self.stat(path) {
            Ok(attrs) => Ok(attrs),
            Err(error)
                if error.downcast_ref::<SftpStatusError>().is_some_and(|s| {
                    s.code == SSH_FX_OP_UNSUPPORTED || s.code == SSH_FX_FAILURE
                }) =>
            {
                let trimmed = path.trim_end_matches('/');
                if trimmed.is_empty() {
                    return Err(error);
                }
                let (parent, name) = match trimmed.rfind('/') {
                    Some(0) => ("/", &trimmed[1..]),
                    Some(idx) => (&trimmed[..idx], &trimmed[idx + 1..]),
                    None => (".", trimmed),
                };
                let entries = self.readdir(parent)?;
                entries
                    .into_iter()
                    .find(|entry| entry.filename == name)
                    .map(|entry| entry.attrs)
                    .ok_or_else(|| {
                        anyhow::Error::new(SftpStatusError {
                            code: SSH_FX_NO_SUCH_FILE,
                            message: path.to_owned(),
                        })
                    })
            }
            Err(error) => Err(error),
        }
    }

    pub fn lstat(&mut self, path: &str) -> Result<FileAttrs> {
        let id = self.alloc_id();
        let mut w = WireWriter::new();
        w.write_u32(id);
        w.write_str(path);
        self.send_packet(SSH_FXP_LSTAT, &w.into_bytes())?;
        self.expect_attrs(id)
    }

    pub fn setstat(&mut self, path: &str, attrs: &FileAttrs) -> Result<()> {
        let id = self.alloc_id();
        let mut w = WireWriter::new();
        w.write_u32(id);
        w.write_str(path);
        w.write_attrs(attrs);
        self.send_packet(SSH_FXP_SETSTAT, &w.into_bytes())?;
        self.expect_status_ok(id)
    }

    pub fn readdir(&mut self, path: &str) -> Result<Vec<DirEntry>> {
        self.readdir_with_limits(path, ReaddirLimits::default())
    }

    pub fn readdir_with_limits(
        &mut self,
        path: &str,
        limits: ReaddirLimits,
    ) -> Result<Vec<DirEntry>> {
        let open_id = self.alloc_id();
        let mut w = WireWriter::new();
        w.write_u32(open_id);
        w.write_str(path);
        self.send_packet(SSH_FXP_OPENDIR, &w.into_bytes())?;
        let raw_handle = self.expect_handle(open_id)?;
        let mut open_handle = OpenHandle::new(self, raw_handle);

        let mut entries = Vec::new();
        let mut total_bytes = 0usize;
        let started = Instant::now();
        let mut last_non_empty = started;
        let total_timeout = Duration::from_secs(limits.total_timeout_secs);
        let empty_timeout = Duration::from_secs(limits.empty_reply_timeout_secs);

        let result: Result<()> = (|| loop {
            if started.elapsed() >= total_timeout {
                bail!(crate::i18n::text("msg.2805bb9c1a33ded0"));
            }
            if last_non_empty.elapsed() >= empty_timeout {
                bail!(crate::i18n::text("msg.fc784e2b3abcf979"));
            }
            let handle_bytes = open_handle.handle().to_vec();
            let transport = open_handle.transport_mut();
            let read_id = transport.alloc_id();
            let mut rw = WireWriter::new();
            rw.write_u32(read_id);
            rw.write_bytes(&handle_bytes);
            transport.send_packet(SSH_FXP_READDIR, &rw.into_bytes())?;
            let (ptype, payload) = transport.recv_packet()?;
            let mut r = WireReader::new(&payload);
            let resp_id = r.read_u32()?;
            if resp_id != read_id {
                transport.poisoned = true;
                bail!(crate::i18n::text("msg.4146350008a5b577"));
            }
            match ptype {
                SSH_FXP_NAME => {
                    let count = r.read_u32()?;
                    if count == 0 {
                        break Ok(());
                    }
                    let count_usize = count as usize;
                    if entries.len().saturating_add(count_usize) > limits.max_entries {
                        bail!(crate::i18n::text("msg.a53e83a04c5b9e37"));
                    }
                    for _ in 0..count_usize {
                        let filename = r.read_string()?;
                        let longname = r.read_string()?;
                        let attrs = r.read_attrs()?;
                        let entry_bytes = filename
                            .len()
                            .saturating_add(longname.len())
                            .saturating_add(std::mem::size_of::<DirEntry>());
                        total_bytes = total_bytes.saturating_add(entry_bytes);
                        if total_bytes > limits.max_total_bytes {
                            bail!(crate::i18n::text("msg.9cede0eaeee9a424"));
                        }
                        entries.push(DirEntry {
                            filename,
                            longname,
                            attrs,
                        });
                        if entries.len() > limits.max_entries {
                            bail!(crate::i18n::text("msg.a53e83a04c5b9e37"));
                        }
                    }
                    last_non_empty = Instant::now();
                }
                SSH_FXP_STATUS => {
                    let status = Self::parse_status_error(&mut r)?;
                    if status.code == SSH_FX_EOF {
                        break Ok(());
                    }
                    return Err(anyhow::Error::new(status));
                }
                _ => {
                    transport.poisoned = true;
                    bail!(crate::i18n::text("msg.4146350008a5b577"));
                }
            }
        })();

        let close_res = open_handle.close();
        result?;
        close_res?;
        Ok(entries)
    }

    pub fn read_file_to_writer(&mut self, path: &str, out: &mut dyn Write) -> Result<u64> {
        let cancel = AtomicBool::new(false);
        self.read_file_to_writer_with_progress(path, out, &cancel, |_| {})
    }

    pub fn read_file_to_writer_with_progress(
        &mut self,
        path: &str,
        out: &mut dyn Write,
        cancel: &AtomicBool,
        on_progress: impl FnMut(u64),
    ) -> Result<u64> {
        self.read_file_from_offset_to_writer_with_progress(path, 0, out, cancel, on_progress)
    }

    pub fn read_file_from_offset_to_writer_with_progress(
        &mut self,
        path: &str,
        start_offset: u64,
        out: &mut dyn Write,
        cancel: &AtomicBool,
        mut on_progress: impl FnMut(u64),
    ) -> Result<u64> {
        if cancel.load(Ordering::Relaxed) {
            bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
        }
        if self.poisoned {
            bail!(crate::i18n::text("msg.12eaccb666110278"));
        }
        let known_size = self.stat_or_readdir_fallback(path).ok().and_then(|a| a.size);
        if let Some(sz) = known_size {
            if start_offset >= sz {
                on_progress(sz);
                return Ok(sz);
            }
        }

        let open_id = self.alloc_id();
        let mut w = WireWriter::new();
        w.write_u32(open_id);
        w.write_str(path);
        w.write_u32(SSH_FXF_READ);
        w.write_attrs(&FileAttrs::default());
        self.send_packet(SSH_FXP_OPEN, &w.into_bytes())?;
        let raw_handle = self.expect_handle(open_id)?;
        let mut open_handle = OpenHandle::new(self, raw_handle);

        let mut tuner = SftpWindowTuner::new(open_handle.transport_mut().lane_kind);
        let mut in_flight: HashMap<u32, (u64, usize, Instant)> = HashMap::new();
        let mut ready: BTreeMap<u64, Vec<u8>> = BTreeMap::new();
        let mut retry_queue: VecDeque<(u64, usize)> = VecDeque::new();
        let mut bytes_in_flight = 0usize;
        let mut ready_bytes = 0usize;
        let mut next_request_offset = start_offset;
        let mut next_write_offset = start_offset;
        let mut eof_offset = known_size;

        let result: Result<()> = (|| loop {
            if cancel.load(Ordering::Relaxed) {
                if !in_flight.is_empty() {
                    open_handle.transport_mut().poisoned = true;
                }
                bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
            }

            while let Some(chunk) = ready.remove(&next_write_offset) {
                ready_bytes = ready_bytes.saturating_sub(chunk.len());
                if !chunk.is_empty() {
                    out.write_all(&chunk)?;
                    next_write_offset = next_write_offset.saturating_add(chunk.len() as u64);
                    on_progress(next_write_offset);
                    if cancel.load(Ordering::Relaxed) {
                        if !in_flight.is_empty() {
                            open_handle.transport_mut().poisoned = true;
                        }
                        bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
                    }
                }
            }

            if let Some(eof_off) = eof_offset {
                retry_queue.retain(|(off, _)| *off < eof_off);
                if next_write_offset >= eof_off && in_flight.is_empty() && retry_queue.is_empty() {
                    break Ok(());
                }
            }

            let handle_bytes = open_handle.handle().to_vec();
            let transport = open_handle.transport_mut();
            let mut sent_any = false;

            while in_flight.len() < tuner.effective_max_in_flight() {
                let (off, len, is_retry) = if let Some((r_off, r_len)) = retry_queue.pop_front() {
                    if eof_offset.is_some_and(|e| r_off >= e) {
                        continue;
                    }
                    let capped = match eof_offset {
                        Some(e) => r_len.min((e - r_off) as usize).min(tuner.chunk_bytes),
                        None => r_len.min(tuner.chunk_bytes),
                    };
                    if capped == 0 {
                        continue;
                    }
                    if capped < r_len {
                        retry_queue.push_front((r_off.saturating_add(capped as u64), r_len - capped));
                    }
                    (r_off, capped, true)
                } else if let Some(eof_off) = eof_offset {
                    if next_request_offset >= eof_off {
                        break;
                    }
                    let rem = (eof_off - next_request_offset) as usize;
                    let len = rem.min(tuner.chunk_bytes);
                    if !in_flight.is_empty()
                        && bytes_in_flight
                            .saturating_add(ready_bytes)
                            .saturating_add(len)
                            > tuner.max_bytes_in_flight
                    {
                        break;
                    }
                    let off = next_request_offset;
                    next_request_offset = next_request_offset.saturating_add(len as u64);
                    (off, len, false)
                } else {
                    let len = tuner.chunk_bytes;
                    if !in_flight.is_empty()
                        && bytes_in_flight
                            .saturating_add(ready_bytes)
                            .saturating_add(len)
                            > tuner.max_bytes_in_flight
                    {
                        break;
                    }
                    let off = next_request_offset;
                    next_request_offset = next_request_offset.saturating_add(len as u64);
                    (off, len, false)
                };

                if !is_retry
                    && !in_flight.is_empty()
                    && bytes_in_flight.saturating_add(len) > tuner.max_bytes_in_flight
                {
                    retry_queue.push_front((off, len));
                    break;
                }

                let read_id = transport.alloc_id();
                let mut rw = WireWriter::new();
                rw.write_u32(read_id);
                rw.write_bytes(&handle_bytes);
                rw.write_u64(off);
                rw.write_u32(len as u32);
                transport.send_packet_unflushed(SSH_FXP_READ, &rw.into_bytes())?;
                in_flight.insert(read_id, (off, len, Instant::now()));
                bytes_in_flight = bytes_in_flight.saturating_add(len);
                sent_any = true;
            }
            if sent_any {
                transport.writer.flush()?;
            }

            if in_flight.is_empty() {
                break Ok(());
            }

            let (ptype, payload) = transport.recv_packet()?;
            let mut r = WireReader::new(&payload);
            let resp_id = r.read_u32()?;
            let Some((req_offset, req_len, sent_at)) = in_flight.remove(&resp_id) else {
                transport.poisoned = true;
                bail!(crate::i18n::text("msg.4146350008a5b577"));
            };
            bytes_in_flight = bytes_in_flight.saturating_sub(req_len);
            let rtt_ms = sent_at.elapsed().as_millis() as u64;

            match ptype {
                SSH_FXP_DATA => {
                    let chunk = r.read_bytes()?;
                    let got = chunk.len();
                    if got == 0 {
                        eof_offset = Some(eof_offset.map_or(req_offset, |e| e.min(req_offset)));
                        continue;
                    }
                    if got > req_len {
                        transport.poisoned = true;
                        bail!(crate::i18n::text("msg.4146350008a5b577"));
                    }
                    if got < req_len {
                        let at_known_eof = eof_offset
                            .is_some_and(|e| req_offset.saturating_add(got as u64) >= e);
                        if !at_known_eof {
                            tuner.on_short_read(got);
                            let tail_offset = req_offset.saturating_add(got as u64);
                            let tail_len = req_len - got;
                            retry_queue.push_front((tail_offset, tail_len));
                        }
                    } else {
                        tuner.on_full_chunk(rtt_ms);
                    }
                    ready_bytes = ready_bytes.saturating_add(got);
                    ready.insert(req_offset, chunk);
                }
                SSH_FXP_STATUS => {
                    let status = Self::parse_status_error(&mut r)?;
                    if status.code == SSH_FX_EOF {
                        eof_offset = Some(eof_offset.map_or(req_offset, |e| e.min(req_offset)));
                    } else {
                        if !in_flight.is_empty() {
                            transport.poisoned = true;
                        }
                        return Err(anyhow::Error::new(status));
                    }
                }
                _ => {
                    transport.poisoned = true;
                    bail!(crate::i18n::text("msg.4146350008a5b577"));
                }
            }
        })();

        let close_res = open_handle.close();
        result?;
        close_res?;
        Ok(next_write_offset)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn read_file(&mut self, path: &str) -> Result<Vec<u8>> {
        let mut buf = Vec::new();
        self.read_file_to_writer(path, &mut buf)?;
        Ok(buf)
    }

    pub fn read_file_capped(
        &mut self,
        path: &str,
        max_bytes: usize,
        cancel: &AtomicBool,
    ) -> Result<Vec<u8>> {
        let attrs = self.stat(path)?;
        if attrs.is_dir() {
            bail!(crate::file_ops::LocalizedFileError("msg.582f2f916f8ef4f9"));
        }
        if attrs.size.is_some_and(|sz| sz > max_bytes as u64) {
            bail!(crate::file_ops::LocalizedFileError("msg.4d67a7eba3ad539d"));
        }
        let mut writer = CappedVecWriter {
            buf: Vec::with_capacity(attrs.size.unwrap_or(0).min(max_bytes as u64) as usize),
            max_bytes,
            exceeded: false,
        };
        if let Err(error) = self.read_file_to_writer_with_progress(path, &mut writer, cancel, |_| {})
        {
            if writer.exceeded {
                bail!(crate::file_ops::LocalizedFileError("msg.4d67a7eba3ad539d"));
            }
            return Err(error);
        }
        Ok(writer.buf)
    }

    pub fn write_file_from_reader(
        &mut self,
        path: &str,
        src: &mut dyn Read,
        exclusive: bool,
    ) -> Result<u64> {
        let cancel = AtomicBool::new(false);
        self.write_file_from_reader_with_progress(path, src, exclusive, &cancel, |_| {})
    }

    fn recv_one_write_status(
        &mut self,
        in_flight: &mut HashMap<u32, (u64, usize, Instant)>,
        bytes_in_flight: &mut usize,
        tuner: &mut SftpWindowTuner,
        confirmed_bytes: &mut u64,
        on_progress: &mut impl FnMut(u64),
    ) -> Result<()> {
        let (ptype, payload) = self.recv_packet()?;
        if ptype != SSH_FXP_STATUS {
            self.poisoned = true;
            bail!(crate::i18n::text("msg.4146350008a5b577"));
        }
        let mut r = WireReader::new(&payload);
        let resp_id = r.read_u32()?;
        let Some((_req_offset, req_len, sent_at)) = in_flight.remove(&resp_id) else {
            self.poisoned = true;
            bail!(crate::i18n::text("msg.4146350008a5b577"));
        };
        *bytes_in_flight = bytes_in_flight.saturating_sub(req_len);
        let status = Self::parse_status_error(&mut r)?;
        if status.code != SSH_FX_OK {
            if !in_flight.is_empty() {
                self.poisoned = true;
            }
            return Err(anyhow::Error::new(status));
        }
        tuner.on_full_chunk(sent_at.elapsed().as_millis() as u64);
        *confirmed_bytes = confirmed_bytes.saturating_add(req_len as u64);
        on_progress(*confirmed_bytes);
        Ok(())
    }

    fn drain_writes(
        &mut self,
        in_flight: &mut HashMap<u32, (u64, usize, Instant)>,
        bytes_in_flight: &mut usize,
        tuner: &mut SftpWindowTuner,
        confirmed_bytes: &mut u64,
        cancel: &AtomicBool,
        on_progress: &mut impl FnMut(u64),
    ) -> Result<()> {
        while !in_flight.is_empty() {
            if cancel.load(Ordering::Relaxed) {
                self.poisoned = true;
                bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
            }
            self.recv_one_write_status(
                in_flight,
                bytes_in_flight,
                tuner,
                confirmed_bytes,
                on_progress,
            )?;
        }
        Ok(())
    }

    pub fn write_file_from_reader_with_progress(
        &mut self,
        path: &str,
        src: &mut dyn Read,
        exclusive: bool,
        cancel: &AtomicBool,
        mut on_progress: impl FnMut(u64),
    ) -> Result<u64> {
        if cancel.load(Ordering::Relaxed) {
            bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
        }
        if self.poisoned {
            bail!(crate::i18n::text("msg.12eaccb666110278"));
        }
        let open_id = self.alloc_id();
        let mut flags = SSH_FXF_WRITE | SSH_FXF_CREAT;
        if exclusive {
            flags |= SSH_FXF_EXCL;
        } else {
            flags |= SSH_FXF_TRUNC;
        }
        let mut w = WireWriter::new();
        w.write_u32(open_id);
        w.write_str(path);
        w.write_u32(flags);
        w.write_attrs(&FileAttrs::default());
        self.send_packet(SSH_FXP_OPEN, &w.into_bytes())?;
        let raw_handle = self.expect_handle(open_id)?;
        let mut open_handle = OpenHandle::new(self, raw_handle);

        let mut tuner = SftpWindowTuner::new(open_handle.transport_mut().lane_kind);
        let mut in_flight: HashMap<u32, (u64, usize, Instant)> = HashMap::new();
        let mut bytes_in_flight = 0usize;
        let mut next_offset = 0u64;
        let mut confirmed_bytes = 0u64;
        let mut src_eof = false;
        let mut chunk_buf = vec![0u8; OWNED_MAX_CHUNK_BYTES];

        let result: Result<()> = (|| {
            loop {
                if cancel.load(Ordering::Relaxed) {
                    if !in_flight.is_empty() {
                        open_handle.transport_mut().poisoned = true;
                    }
                    bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
                }

                let handle_bytes = open_handle.handle().to_vec();
                let transport = open_handle.transport_mut();
                let mut sent_any = false;

                while !src_eof && in_flight.len() < tuner.effective_max_in_flight() {
                    let target_len = tuner.chunk_bytes.min(chunk_buf.len());
                    if !in_flight.is_empty()
                        && bytes_in_flight.saturating_add(target_len) > tuner.max_bytes_in_flight
                    {
                        break;
                    }
                    let mut filled = 0usize;
                    while filled < target_len {
                        let n = src.read(&mut chunk_buf[filled..target_len])?;
                        if n == 0 {
                            src_eof = true;
                            break;
                        }
                        filled += n;
                    }
                    if filled == 0 {
                        src_eof = true;
                        break;
                    }
                    let write_id = transport.alloc_id();
                    let mut ww = WireWriter::new();
                    ww.write_u32(write_id);
                    ww.write_bytes(&handle_bytes);
                    ww.write_u64(next_offset);
                    ww.write_bytes(&chunk_buf[..filled]);
                    transport.send_packet_unflushed(SSH_FXP_WRITE, &ww.into_bytes())?;
                    in_flight.insert(write_id, (next_offset, filled, Instant::now()));
                    bytes_in_flight = bytes_in_flight.saturating_add(filled);
                    next_offset = next_offset.saturating_add(filled as u64);
                    sent_any = true;
                }
                if sent_any {
                    transport.writer.flush()?;
                }

                if src_eof {
                    break;
                }

                if !in_flight.is_empty() {
                    transport.recv_one_write_status(
                        &mut in_flight,
                        &mut bytes_in_flight,
                        &mut tuner,
                        &mut confirmed_bytes,
                        &mut on_progress,
                    )?;
                }
            }

            open_handle.transport_mut().drain_writes(
                &mut in_flight,
                &mut bytes_in_flight,
                &mut tuner,
                &mut confirmed_bytes,
                cancel,
                &mut on_progress,
            )
        })();

        let close_res = open_handle.close();
        result?;
        close_res?;
        Ok(confirmed_bytes)
    }

    pub fn write_file(&mut self, path: &str, data: &[u8]) -> Result<()> {
        let mut cursor = std::io::Cursor::new(data);
        self.write_file_from_reader(path, &mut cursor, false)?;
        Ok(())
    }

    pub fn write_file_exclusive(&mut self, path: &str, data: &[u8]) -> Result<()> {
        let mut cursor = std::io::Cursor::new(data);
        self.write_file_from_reader(path, &mut cursor, true)?;
        Ok(())
    }

    pub fn mkdir(&mut self, path: &str, mode: u32) -> Result<()> {
        let id = self.alloc_id();
        let mut w = WireWriter::new();
        w.write_u32(id);
        w.write_str(path);
        w.write_attrs(&FileAttrs {
            permissions: Some(mode),
            ..Default::default()
        });
        self.send_packet(SSH_FXP_MKDIR, &w.into_bytes())?;
        self.expect_status_ok(id)
    }

    pub fn rmdir(&mut self, path: &str) -> Result<()> {
        let id = self.alloc_id();
        let mut w = WireWriter::new();
        w.write_u32(id);
        w.write_str(path);
        self.send_packet(SSH_FXP_RMDIR, &w.into_bytes())?;
        self.expect_status_ok(id)
    }

    pub fn remove(&mut self, path: &str) -> Result<()> {
        let id = self.alloc_id();
        let mut w = WireWriter::new();
        w.write_u32(id);
        w.write_str(path);
        self.send_packet(SSH_FXP_REMOVE, &w.into_bytes())?;
        self.expect_status_ok(id)
    }

    pub fn rename(&mut self, old_path: &str, new_path: &str) -> Result<()> {
        let id = self.alloc_id();
        let mut w = WireWriter::new();
        w.write_u32(id);
        w.write_str(old_path);
        w.write_str(new_path);
        self.send_packet(SSH_FXP_RENAME, &w.into_bytes())?;
        self.expect_status_ok(id)
    }

    pub fn posix_rename(&mut self, old_path: &str, new_path: &str) -> Result<()> {
        if !self.supports_posix_rename() {
            return self.rename(old_path, new_path);
        }
        let id = self.alloc_id();
        let mut w = WireWriter::new();
        w.write_u32(id);
        w.write_str(EXT_POSIX_RENAME);
        w.write_str(old_path);
        w.write_str(new_path);
        self.send_packet(SSH_FXP_EXTENDED, &w.into_bytes())?;
        match self.expect_status_ok(id) {
            Ok(()) => Ok(()),
            Err(error)
                if error
                    .downcast_ref::<SftpStatusError>()
                    .is_some_and(|status| status.code == SSH_FX_OP_UNSUPPORTED) =>
            {
                self.rename(old_path, new_path)
            }
            Err(error) => Err(error),
        }
    }

    #[allow(dead_code)]
    pub fn hardlink(&mut self, old_path: &str, new_path: &str) -> Result<()> {
        if !self.supports_hardlink() {
            return Err(anyhow::Error::new(SftpStatusError {
                code: SSH_FX_OP_UNSUPPORTED,
                message: EXT_HARDLINK.to_owned(),
            }));
        }
        let id = self.alloc_id();
        let mut w = WireWriter::new();
        w.write_u32(id);
        w.write_str(EXT_HARDLINK);
        w.write_str(old_path);
        w.write_str(new_path);
        self.send_packet(SSH_FXP_EXTENDED, &w.into_bytes())?;
        self.expect_status_ok(id)
    }

    pub fn sha256_remote_file(&mut self, path: &str) -> Result<[u8; 32]> {
        let mut hasher = Sha256Writer::new();
        self.read_file_to_writer(path, &mut hasher)?;
        Ok(hasher.finalize())
    }

    pub fn verify_remote_file_sha256(&mut self, remote_path: &str, expected: &[u8; 32]) -> Result<()> {
        let actual = self.sha256_remote_file(remote_path)?;
        verify_transfer_sha256(expected, &actual)
    }

    pub fn verify_upload_sha256(&mut self, local_path: &Path, remote_path: &str) -> Result<()> {
        let expected = sha256_file(local_path)?;
        self.verify_remote_file_sha256(remote_path, &expected)
    }

    pub fn verify_download_sha256(&mut self, remote_path: &str, local_path: &Path) -> Result<()> {
        let expected = self.sha256_remote_file(remote_path)?;
        let actual = sha256_file(local_path)?;
        verify_transfer_sha256(&expected, &actual)
    }
}

struct Sha256Writer {
    hasher: Sha256,
}

impl Sha256Writer {
    fn new() -> Self {
        Self {
            hasher: Sha256::new(),
        }
    }

    fn finalize(self) -> [u8; 32] {
        self.hasher.finalize().into()
    }
}

impl Write for Sha256Writer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.hasher.update(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct CappedVecWriter {
    buf: Vec<u8>,
    max_bytes: usize,
    exceeded: bool,
}

impl Write for CappedVecWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.buf.len().saturating_add(buf.len()) > self.max_bytes {
            self.exceeded = true;
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                crate::i18n::text("msg.4d67a7eba3ad539d"),
            ));
        }
        self.buf.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub fn sha256_reader(reader: &mut dyn Read) -> Result<[u8; 32]> {
    let mut hasher = Sha256::new();
    let mut buf = [0u8; IO_CHUNK_SIZE];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().into())
}

pub fn sha256_file(path: &Path) -> Result<[u8; 32]> {
    let mut file = std::fs::File::open(path)?;
    sha256_reader(&mut file)
}

pub fn sha256_hex(digest: &[u8; 32]) -> String {
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

pub fn verify_transfer_sha256(expected: &[u8; 32], actual: &[u8; 32]) -> Result<()> {
    if expected == actual {
        Ok(())
    } else {
        bail!(
            "{} ({} != {})",
            crate::i18n::text("msg.e9bb0c68a0dcf863"),
            sha256_hex(expected),
            sha256_hex(actual)
        )
    }
}

fn escape_openssh_known_hosts_path(path: &Path) -> String {
    format!(
        "\"{}\"",
        path.to_string_lossy()
            .replace('\\', "/")
            .replace('%', "%%")
            .replace('"', "\\\"")
    )
}

fn random_hex_token_128() -> Result<String> {
    let mut random = [0u8; 16];
    OsRng
        .try_fill_bytes(&mut random)
        .map_err(|_| anyhow!(crate::i18n::text("msg.611a671412c4195d")))?;
    let mut hex = String::with_capacity(32);
    for byte in random {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Ok(hex)
}

struct KnownHostsGuard {
    file_path: PathBuf,
}

impl KnownHostsGuard {
    fn create(record: &str) -> Result<Self> {
        let dir = std::env::temp_dir();
        let token = random_hex_token_128()?;
        let file_path = dir.join(format!("quasar-kh-{token}"));
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            opts.custom_flags(0x0020_0000);
        }
        let mut file = opts.open(&file_path)?;
        file.write_all(record.as_bytes())?;
        file.sync_all()?;
        Ok(Self { file_path })
    }
}

impl Drop for KnownHostsGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.file_path);
    }
}

fn prepare_known_hosts_options(profile: &Session) -> Result<(Vec<String>, Option<KnownHostsGuard>)> {
    let projected = crate::sftp::openssh_host_record(profile).ok().flatten();
    let isolated = cfg!(test) || crate::storage::is_temporary();
    if isolated {
        let primary = crate::storage::path("openssh_known_hosts")?;
        if let Some(parent) = primary.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Some(record) = projected.filter(|r| !r.is_empty()) {
            let guard = KnownHostsGuard::create(&record)?;
            let opt = format!(
                "UserKnownHostsFile={} {}",
                escape_openssh_known_hosts_path(&primary),
                escape_openssh_known_hosts_path(&guard.file_path)
            );
            return Ok((
                vec![
                    "-o".to_owned(),
                    opt,
                    "-o".to_owned(),
                    "GlobalKnownHostsFile=none".to_owned(),
                ],
                Some(guard),
            ));
        }
        let opt = format!(
            "UserKnownHostsFile={}",
            escape_openssh_known_hosts_path(&primary)
        );
        return Ok((
            vec![
                "-o".to_owned(),
                opt,
                "-o".to_owned(),
                "GlobalKnownHostsFile=none".to_owned(),
            ],
            None,
        ));
    }
    if let Some(record) = projected.filter(|r| !r.is_empty()) {
        let guard = KnownHostsGuard::create(&record)?;
        let opt = if let Some(base) = directories::BaseDirs::new() {
            let ssh_dir = base.home_dir().join(".ssh");
            let kh1 = ssh_dir.join("known_hosts");
            let kh2 = ssh_dir.join("known_hosts2");
            format!(
                "UserKnownHostsFile={} {} {}",
                escape_openssh_known_hosts_path(&kh1),
                escape_openssh_known_hosts_path(&kh2),
                escape_openssh_known_hosts_path(&guard.file_path)
            )
        } else {
            format!(
                "UserKnownHostsFile={}",
                escape_openssh_known_hosts_path(&guard.file_path)
            )
        };
        return Ok((vec!["-o".to_owned(), opt], Some(guard)));
    }
    Ok((Vec::new(), None))
}

fn build_ssh_common_args(
    profile: &Session,
    batch_mode: bool,
    known_hosts_opts: Option<&[String]>,
) -> Result<Vec<String>> {
    profile.validate_endpoint()?;
    crate::session_catalog::validate_user(&profile.user)?;
    crate::session_catalog::validate_jump(&profile.jump)?;
    crate::session_catalog::validate_key(&profile.key)?;
    profile.options.validate()?;
    if profile.certificate.chars().any(char::is_control) {
        bail!(crate::i18n::text("msg.d022ad3874509767"));
    }

    let mut args = vec![
        "-T".to_owned(),
        "-x".to_owned(),
        "-p".to_owned(),
        profile.port.to_string(),
    ];
    if !profile.user.is_empty() {
        args.extend(["-l".to_owned(), profile.user.clone()]);
    }
    if !profile.key.is_empty() {
        args.extend(["-i".to_owned(), profile.key.clone()]);
    }
    if !profile.jump.is_empty() && profile.file_proxy.is_none() {
        args.extend(["-J".to_owned(), profile.jump.clone()]);
    }
    let bind_nic = profile.bind_interface.trim();
    if !bind_nic.is_empty() {
        #[cfg(target_os = "linux")]
        {
            let bare = bind_nic
                .strip_prefix('[')
                .and_then(|s| s.strip_suffix(']'))
                .unwrap_or(bind_nic);
            if bare.parse::<std::net::IpAddr>().is_ok() {
                let ip = crate::ssh_connect::resolve_bind_ip_for_openssh(bind_nic)?;
                args.extend(["-b".to_owned(), ip.to_string()]);
            } else {
                let available = crate::ssh_connect::discover_all_network_interfaces();
                let selector = crate::ssh_connect::parse_nic_selector(bind_nic, &available);
                let nic = crate::ssh_connect::resolve_selected_nic(&selector, &available)?;
                args.extend(["-B".to_owned(), nic.name.clone()]);
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let ip = crate::ssh_connect::resolve_bind_ip_for_openssh(bind_nic)?;
            args.extend(["-b".to_owned(), ip.to_string()]);
        }
    } else {
        match profile.options.connect_method {
            ConnectMethod::OpenSshBypassVpn => {
                args.push("-4".to_owned());
                if let Some(local_ip) = crate::ssh_connect::primary_physical_ipv4() {
                    args.extend(["-b".to_owned(), local_ip.to_string()]);
                }
                #[cfg(target_os = "linux")]
                if let Some(iface) = crate::ssh_connect::primary_physical_interface() {
                    args.extend(["-B".to_owned(), iface]);
                }
            }
            ConnectMethod::DirectIpv4 => {
                args.push("-4".to_owned());
            }
            _ => {}
        }
    }
    args.extend(["-o".to_owned(), "ForwardAgent=no".to_owned()]);
    if !profile.certificate.is_empty() {
        let escaped = profile
            .certificate
            .replace('\\', "\\\\")
            .replace('"', "\\\"");
        args.extend(["-o".to_owned(), format!("CertificateFile=\"{escaped}\"")]);
    }
    if profile.compression {
        args.push("-C".to_owned());
    } else {
        args.extend(["-o".to_owned(), "Compression=no".to_owned()]);
    }
    if profile.gssapi {
        args.extend([
            "-o".to_owned(),
            "GSSAPIAuthentication=yes".to_owned(),
            "-o".to_owned(),
            "GSSAPIDelegateCredentials=no".to_owned(),
        ]);
    }
    if batch_mode {
        args.extend(["-o".to_owned(), "BatchMode=yes".to_owned()]);
    } else {
        args.extend(["-o".to_owned(), "BatchMode=no".to_owned()]);
    }
    args.extend(["-o".to_owned(), "ConnectTimeout=15".to_owned()]);
    let keepalive = profile.effective_keepalive_seconds();
    if keepalive > 0 {
        args.extend([
            "-o".to_owned(),
            format!("ServerAliveInterval={keepalive}"),
            "-o".to_owned(),
            "ServerAliveCountMax=3".to_owned(),
        ]);
    }
    for (opt, val) in [
        ("Ciphers", &profile.algorithms.ciphers),
        ("KexAlgorithms", &profile.algorithms.key_exchange),
        ("MACs", &profile.algorithms.macs),
        ("HostKeyAlgorithms", &profile.algorithms.host_keys),
        ("PubkeyAcceptedAlgorithms", &profile.algorithms.public_keys),
    ] {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            args.extend(["-o".to_owned(), format!("{opt}={trimmed}")]);
        }
    }
    if profile.options.allow_legacy_algorithms {
        for &arg in crate::ssh_options::legacy_openssh_args() {
            args.push(arg.to_owned());
        }
    }
    if let Some(kh_opts) = known_hosts_opts {
        args.extend(kh_opts.iter().cloned());
    } else if cfg!(test) || crate::storage::is_temporary() {
        let primary = crate::storage::path("openssh_known_hosts")?;
        if let Some(parent) = primary.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        args.extend([
            "-o".to_owned(),
            format!(
                "UserKnownHostsFile={}",
                escape_openssh_known_hosts_path(&primary)
            ),
            "-o".to_owned(),
            "GlobalKnownHostsFile=none".to_owned(),
        ]);
    }
    args.extend(["-o".to_owned(), "StrictHostKeyChecking=accept-new".to_owned()]);
    args.push("--".to_owned());
    let host = profile
        .host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(&profile.host);
    args.push(host.to_owned());
    Ok(args)
}

fn build_ssh_sftp_args_inner(
    profile: &Session,
    batch_mode: bool,
    known_hosts_opts: Option<&[String]>,
) -> Result<Vec<String>> {
    let mut args = build_ssh_common_args(profile, batch_mode, known_hosts_opts)?;
    let sep = args
        .iter()
        .position(|a| a == "--")
        .unwrap_or(args.len());
    args.insert(sep, "-s".to_owned());
    args.push("sftp".to_owned());
    Ok(args)
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn build_ssh_sftp_args(profile: &Session, batch_mode: bool) -> Result<Vec<String>> {
    build_ssh_sftp_args_inner(profile, batch_mode, None)
}

fn build_ssh_sftp_args_with_kh(
    profile: &Session,
    batch_mode: bool,
    known_hosts_opts: &[String],
) -> Result<Vec<String>> {
    build_ssh_sftp_args_inner(profile, batch_mode, Some(known_hosts_opts))
}

fn build_ssh_exec_args_with_kh(
    profile: &Session,
    batch_mode: bool,
    known_hosts_opts: &[String],
    remote_command: &str,
) -> Result<Vec<String>> {
    let mut args = build_ssh_common_args(profile, batch_mode, Some(known_hosts_opts))?;
    args.push(remote_command.to_owned());
    Ok(args)
}

fn ssh_executable_for_profile(profile: &Session) -> Result<(PathBuf, Option<OsString>)> {
    #[cfg(windows)]
    if !profile.options.windows_path {
        let system = std::env::var_os("SystemRoot")
            .context(crate::i18n::text("msg.644f4d2ba1a84302"))?;
        let system = PathBuf::from(system);
        let system32 = system.join("System32");
        let openssh = system32.join("OpenSSH");
        let exe = openssh.join("ssh.exe");
        let path_env = std::env::join_paths([openssh, system32, system])?;
        return Ok((exe, Some(path_env)));
    }
    #[cfg(not(windows))]
    let _ = profile;
    Ok((PathBuf::from("ssh"), None))
}

struct AskpassGuard {
    script_path: PathBuf,
}

impl AskpassGuard {
    fn create() -> Result<Self> {
        let dir = std::env::temp_dir();
        let token = random_hex_token_128()?;
        #[cfg(windows)]
        let script_path = dir.join(format!("quasar-askpass-{token}.cmd"));
        #[cfg(not(windows))]
        let script_path = dir.join(format!("quasar-askpass-{token}.sh"));

        #[cfg(windows)]
        let content = "@echo off\r\nsetlocal EnableDelayedExpansion\r\nif defined QZARTEC_SSH_ASKPASS_SECRET echo(!QZARTEC_SSH_ASKPASS_SECRET!\r\n";
        #[cfg(not(windows))]
        let content = "#!/bin/sh\nprintf '%s\\n' \"$QZARTEC_SSH_ASKPASS_SECRET\"\n";

        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o700).custom_flags(libc::O_NOFOLLOW);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            opts.custom_flags(0x0020_0000);
        }
        let mut file = opts.open(&script_path)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        Ok(Self { script_path })
    }
}

impl Drop for AskpassGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.script_path);
    }
}

fn sanitize_openssh_stderr_many(raw: &[u8], secrets: &[Option<&str>]) -> String {
    let mut text = String::from_utf8_lossy(raw).into_owned();
    for sec in secrets.iter().flatten().copied().filter(|s| !s.is_empty()) {
        text = text.replace(sec, "***");
    }
    text.chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .collect::<String>()
        .trim()
        .chars()
        .take(512)
        .collect()
}

fn sanitize_openssh_stderr(raw: &[u8], secret: Option<&str>) -> String {
    sanitize_openssh_stderr_many(raw, &[secret])
}

fn select_openssh_askpass_secret<'a>(
    profile: &Session,
    password: Option<&'a str>,
    passphrase: Option<&'a str>,
) -> (Option<&'a str>, bool) {
    let clean_pw = password.filter(|s| !s.is_empty());
    let clean_pp = passphrase.filter(|s| !s.is_empty());
    match (clean_pw, clean_pp) {
        (Some(pw), Some(pp)) => {
            let key_raw = profile.key.trim();
            if !key_raw.is_empty() {
                let key_path = crate::ssh_session_info::expand_user_path(key_raw);
                if crate::sftp::is_key_file_encrypted(&key_path).unwrap_or(true) {
                    return (Some(pp), true);
                }
            }
            (Some(pw), false)
        }
        (None, Some(pp)) => (Some(pp), true),
        (Some(pw), None) => (Some(pw), false),
        (None, None) => (None, false),
    }
}

fn append_passphrase_only_auth_guards(args: &mut Vec<String>) {
    let insert_at = args.iter().position(|a| a == "--").unwrap_or(args.len());
    args.splice(
        insert_at..insert_at,
        [
            "-o".to_owned(),
            "PasswordAuthentication=no".to_owned(),
            "-o".to_owned(),
            "KbdInteractiveAuthentication=no".to_owned(),
        ],
    );
}

pub fn is_openssh_auth_error_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if lower.contains("host key verification failed")
        || lower.contains("remote host identification has changed")
        || lower.contains("connection timed out")
        || lower.contains("connection refused")
        || lower.contains("could not resolve hostname")
        || lower.contains("no matching key exchange")
        || lower.contains("no matching host key")
        || lower.contains("no matching cipher")
    {
        return false;
    }
    lower.contains("permission denied")
        || lower.contains("authentication failed")
        || lower.contains("too many authentication failures")
        || lower.contains("passphrase")
        || lower.contains("publickey,password")
        || lower.contains("keyboard-interactive")
}

fn spawn_bounded_stderr_reader(
    mut stderr: std::process::ChildStderr,
) -> (Arc<Mutex<Vec<u8>>>, std::thread::JoinHandle<()>) {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let out = Arc::clone(&captured);
    let handle = std::thread::spawn(move || {
        let mut chunk = [0u8; 1024];
        loop {
            match stderr.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if let Ok(mut guard) = out.lock() {
                        if guard.len() < 4096 {
                            let take = (4096 - guard.len()).min(n);
                            guard.extend_from_slice(&chunk[..take]);
                        }
                    }
                }
            }
        }
    });
    (captured, handle)
}

fn splice_proxy_args(profile: &Session, args: &mut Vec<String>) -> Result<Option<String>> {
    let bare_host = profile
        .host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(&profile.host);
    if let Some(proxy) = &profile.file_proxy {
        let opt = proxy.command_option(bare_host, profile.port, &profile.jump)?;
        let insert_at = args
            .iter()
            .position(|a| a == "--")
            .unwrap_or(args.len());
        args.splice(
            insert_at..insert_at,
            [
                "-o".to_owned(),
                opt.clone(),
                "-o".to_owned(),
                format!("HostName={bare_host}"),
                "-o".to_owned(),
                "ProxyUseFdpass=no".to_owned(),
            ],
        );
        Ok(Some(opt))
    } else {
        let mut proxy_env = portable_pty::CommandBuilder::new("ssh");
        if let Some(opt) =
            crate::network_proxy::ssh_option(&mut proxy_env, bare_host, profile.port, &profile.jump)?
        {
            let insert_at = args
                .iter()
                .position(|a| a == "--")
                .unwrap_or(args.len());
            args.splice(insert_at..insert_at, ["-o".to_owned(), opt.clone()]);
            Ok(Some(opt))
        } else {
            Ok(None)
        }
    }
}

pub fn enforce_sftp_enterprise_policy() -> Result<()> {
    let policy = crate::enterprise_policy::current();
    if !policy.allow_ssh {
        bail!(crate::i18n::text("msg.c1412715ab2ece66"));
    }
    if !policy.allow_sftp {
        bail!(crate::i18n::text(
            "msg.d0681c01189d02c0"
        ));
    }
    Ok(())
}

pub struct OpenSshSftpClient {
    child: Arc<Mutex<Option<Child>>>,
    transport: Option<SftpTransport<ChildStdout, ChildStdin>>,
    proxy_option: Option<String>,
    _stderr_buf: Arc<Mutex<Vec<u8>>>,
}

#[cfg_attr(not(test), allow(dead_code))]
impl OpenSshSftpClient {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn connect(
        profile: &Session,
        password: Option<&str>,
        passphrase: Option<&str>,
    ) -> Result<Self> {
        Self::connect_with_stop(profile, password, passphrase, None)
    }

    #[allow(dead_code)]
    pub fn connect_with_lane(
        profile: &Session,
        password: Option<&str>,
        passphrase: Option<&str>,
        stop: Option<&AtomicBool>,
        lane_kind: TransferLaneKind,
    ) -> Result<Self> {
        let mut client = Self::connect_with_stop(profile, password, passphrase, stop)?;
        client.set_lane_kind(lane_kind);
        Ok(client)
    }

    pub fn connect_with_stop(
        profile: &Session,
        password: Option<&str>,
        passphrase: Option<&str>,
        stop: Option<&AtomicBool>,
    ) -> Result<Self> {
        enforce_sftp_enterprise_policy()?;
        let (secret, passphrase_only) =
            select_openssh_askpass_secret(profile, password, passphrase);
        let batch_mode = secret.is_none();
        let (kh_opts, kh_guard) = prepare_known_hosts_options(profile)?;
        let mut args = build_ssh_sftp_args_with_kh(profile, batch_mode, &kh_opts)?;
        if passphrase_only {
            append_passphrase_only_auth_guards(&mut args);
        }
        let (exe, path_override) = ssh_executable_for_profile(profile)?;
        let proxy_option = splice_proxy_args(profile, &mut args)?;

        let mut cmd = Command::new(&exe);
        if let Some(path_env) = path_override {
            cmd.env("PATH", path_env);
        }

        let askpass_guard = match secret {
            Some(sec) => {
                let guard = match AskpassGuard::create() {
                    Ok(guard) => guard,
                    Err(error) => {
                        if let Some(opt) = proxy_option.as_deref() {
                            crate::network_proxy::cleanup_proxy_option_file(opt);
                        }
                        return Err(error);
                    }
                };
                cmd.env("SSH_ASKPASS", &guard.script_path);
                cmd.env("SSH_ASKPASS_REQUIRE", "force");
                cmd.env("DISPLAY", "quasar:0");
                cmd.env("QZARTEC_SSH_ASKPASS_SECRET", sec);
                Some(guard)
            }
            None => None,
        };

        cmd.args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(error) => {
                drop(askpass_guard);
                drop(kh_guard);
                if let Some(opt) = proxy_option.as_deref() {
                    crate::network_proxy::cleanup_proxy_option_file(opt);
                }
                return Err(error).with_context(|| {
                    format!(
                        "{}: {}",
                        crate::i18n::text("msg.560f039a1fcf66c0"),
                        exe.display()
                    )
                });
            }
        };

        let (stderr_buf, stderr_handle) = match child.stderr.take() {
            Some(stderr) => {
                let (buf, handle) = spawn_bounded_stderr_reader(stderr);
                (buf, Some(handle))
            }
            None => (Arc::new(Mutex::new(Vec::new())), None),
        };

        let stdin = match child.stdin.take() {
            Some(stdin) => stdin,
            None => {
                let _ = child.kill();
                let _ = child.wait();
                drop(askpass_guard);
                drop(kh_guard);
                if let Some(opt) = proxy_option.as_deref() {
                    crate::network_proxy::cleanup_proxy_option_file(opt);
                }
                bail!(crate::i18n::text(
                    "msg.d566541cd1c4ece0"
                ));
            }
        };
        let stdout = match child.stdout.take() {
            Some(stdout) => stdout,
            None => {
                let _ = child.kill();
                let _ = child.wait();
                drop(askpass_guard);
                drop(kh_guard);
                if let Some(opt) = proxy_option.as_deref() {
                    crate::network_proxy::cleanup_proxy_option_file(opt);
                }
                bail!(crate::i18n::text(
                    "msg.d566541cd1c4ece0"
                ));
            }
        };

        let (hs_tx, hs_rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = hs_tx.send(SftpTransport::new(stdout, stdin));
        });

        let deadline = Instant::now() + Duration::from_secs(30);
        let handshake_result = loop {
            if stop.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                let _ = child.kill();
                break Err(anyhow::Error::new(crate::file_ops::LocalizedFileError(
                    "msg.efdfb28539c04e04",
                )));
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                break Err(anyhow!(crate::i18n::text(
                    "msg.73bb0ae61d909180"
                )));
            }
            match hs_rx.recv_timeout(Duration::from_millis(50)) {
                Ok(result) => break result,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    let _ = child.kill();
                    break Err(anyhow!(crate::i18n::text(
                        "msg.cd15c6eb9e99ab0d"
                    )));
                }
            }
        };

        drop(askpass_guard);
        drop(kh_guard);

        let mut transport = match handshake_result {
            Ok(t) => t,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                if let Some(handle) = stderr_handle {
                    let _ = handle.join();
                }
                if let Some(opt) = proxy_option.as_deref() {
                    crate::network_proxy::cleanup_proxy_option_file(opt);
                }
                if error
                    .downcast_ref::<crate::file_ops::LocalizedFileError>()
                    .is_some()
                {
                    return Err(error);
                }
                let raw_stderr = stderr_buf.lock().map(|g| g.clone()).unwrap_or_default();
                let stderr_text =
                    sanitize_openssh_stderr_many(&raw_stderr, &[password, passphrase]);
                if !stderr_text.is_empty() && is_openssh_auth_error_text(&stderr_text) {
                    return Err(anyhow::Error::new(crate::sftp::AuthFailure(stderr_text)));
                }
                if !stderr_text.is_empty() {
                    bail!(
                        "{}: {stderr_text}",
                        crate::i18n::text("msg.cd15c6eb9e99ab0d")
                    );
                }
                return Err(error)
                    .context(crate::i18n::text("msg.cd15c6eb9e99ab0d"));
            }
        };

        let child_handle = Arc::new(Mutex::new(Some(child)));
        let killer_child = child_handle.clone();
        transport.set_stall_killer(Arc::new(move || {
            if let Ok(mut guard) = killer_child.lock() {
                if let Some(proc) = guard.as_mut() {
                    let _ = proc.kill();
                }
            }
        }));

        Ok(Self {
            child: child_handle,
            transport: Some(transport),
            proxy_option,
            _stderr_buf: stderr_buf,
        })
    }

    

    pub(crate) fn transport_mut(&mut self) -> Result<&mut SftpTransport<ChildStdout, ChildStdin>> {
        self.transport
            .as_mut()
            .ok_or_else(|| anyhow!(crate::i18n::text("msg.12eaccb666110278")))
    }

    #[allow(dead_code)]
    pub fn protocol_version(&self) -> u32 {
        self.transport.as_ref().map_or(0, SftpTransport::protocol_version)
    }

    #[allow(dead_code)]
    pub fn has_extension(&self, name: &str) -> bool {
        self.transport
            .as_ref()
            .is_some_and(|t| t.has_extension(name))
    }

    #[allow(dead_code)]
    pub fn supports_posix_rename(&self) -> bool {
        self.transport
            .as_ref()
            .is_some_and(SftpTransport::supports_posix_rename)
    }

    #[allow(dead_code)]
    pub fn supports_hardlink(&self) -> bool {
        self.transport
            .as_ref()
            .is_some_and(SftpTransport::supports_hardlink)
    }

    pub fn realpath(&mut self, path: &str) -> Result<String> {
        self.transport_mut()?.realpath(path)
    }

    #[allow(dead_code)]
    pub fn stat(&mut self, path: &str) -> Result<FileAttrs> {
        self.transport_mut()?.stat(path)
    }

    #[allow(dead_code)]
    pub fn lstat(&mut self, path: &str) -> Result<FileAttrs> {
        self.transport_mut()?.lstat(path)
    }

    pub fn setstat(&mut self, path: &str, attrs: &FileAttrs) -> Result<()> {
        self.transport_mut()?.setstat(path, attrs)
    }

    #[allow(dead_code)]
    pub fn is_poisoned(&self) -> bool {
        self.transport.as_ref().is_none_or(SftpTransport::is_poisoned)
    }

    #[allow(dead_code)]
    pub fn is_channel_silent(&self) -> bool {
        self.transport
            .as_ref()
            .is_some_and(SftpTransport::is_channel_silent)
    }

    #[allow(dead_code)]
    pub fn set_lane_kind(&mut self, kind: TransferLaneKind) {
        if let Some(transport) = self.transport.as_mut() {
            transport.set_lane_kind(kind);
        }
    }

    #[allow(dead_code)]
    pub fn lane_kind(&self) -> TransferLaneKind {
        self.transport
            .as_ref()
            .map_or(TransferLaneKind::Owned, SftpTransport::lane_kind)
    }

    #[allow(dead_code)]
    pub fn stat_or_readdir_fallback(&mut self, path: &str) -> Result<FileAttrs> {
        self.transport_mut()?.stat_or_readdir_fallback(path)
    }

    pub fn readdir(&mut self, path: &str) -> Result<Vec<DirEntry>> {
        self.transport_mut()?.readdir(path)
    }

    #[allow(dead_code)]
    pub fn readdir_with_limits(
        &mut self,
        path: &str,
        limits: ReaddirLimits,
    ) -> Result<Vec<DirEntry>> {
        self.transport_mut()?.readdir_with_limits(path, limits)
    }

    #[allow(dead_code)]
    pub fn read_file(&mut self, path: &str) -> Result<Vec<u8>> {
        self.transport_mut()?.read_file(path)
    }

    #[allow(dead_code)]
    pub fn read_file_capped(
        &mut self,
        path: &str,
        max_bytes: usize,
        cancel: &AtomicBool,
    ) -> Result<Vec<u8>> {
        self.transport_mut()?
            .read_file_capped(path, max_bytes, cancel)
    }

    #[allow(dead_code)]
    pub fn read_file_to_writer(&mut self, path: &str, out: &mut dyn Write) -> Result<u64> {
        self.transport_mut()?.read_file_to_writer(path, out)
    }

    #[allow(dead_code)]
    pub fn read_file_to_writer_with_progress(
        &mut self,
        path: &str,
        out: &mut dyn Write,
        cancel: &AtomicBool,
        on_progress: impl FnMut(u64),
    ) -> Result<u64> {
        self.transport_mut()?
            .read_file_to_writer_with_progress(path, out, cancel, on_progress)
    }

    #[allow(dead_code)]
    pub fn write_file(&mut self, path: &str, data: &[u8]) -> Result<()> {
        self.transport_mut()?.write_file(path, data)
    }

    pub fn write_file_exclusive(&mut self, path: &str, data: &[u8]) -> Result<()> {
        self.transport_mut()?.write_file_exclusive(path, data)
    }

    #[allow(dead_code)]
    pub fn write_file_from_reader(
        &mut self,
        path: &str,
        src: &mut dyn Read,
        exclusive: bool,
    ) -> Result<u64> {
        self.transport_mut()?
            .write_file_from_reader(path, src, exclusive)
    }

    #[allow(dead_code)]
    pub fn write_file_from_reader_with_progress(
        &mut self,
        path: &str,
        src: &mut dyn Read,
        exclusive: bool,
        cancel: &AtomicBool,
        on_progress: impl FnMut(u64),
    ) -> Result<u64> {
        self.transport_mut()?
            .write_file_from_reader_with_progress(path, src, exclusive, cancel, on_progress)
    }

    pub fn mkdir(&mut self, path: &str, mode: u32) -> Result<()> {
        self.transport_mut()?.mkdir(path, mode)
    }

    pub fn rmdir(&mut self, path: &str) -> Result<()> {
        self.transport_mut()?.rmdir(path)
    }

    pub fn remove(&mut self, path: &str) -> Result<()> {
        self.transport_mut()?.remove(path)
    }

    #[allow(dead_code)]
    pub fn rename(&mut self, old_path: &str, new_path: &str) -> Result<()> {
        self.transport_mut()?.rename(old_path, new_path)
    }

    pub fn posix_rename(&mut self, old_path: &str, new_path: &str) -> Result<()> {
        self.transport_mut()?.posix_rename(old_path, new_path)
    }

    #[allow(dead_code)]
    pub fn hardlink(&mut self, old_path: &str, new_path: &str) -> Result<()> {
        self.transport_mut()?.hardlink(old_path, new_path)
    }

    #[allow(dead_code)]
    pub fn sha256_remote_file(&mut self, path: &str) -> Result<[u8; 32]> {
        self.transport_mut()?.sha256_remote_file(path)
    }

    #[allow(dead_code)]
    pub fn verify_remote_file_sha256(&mut self, remote_path: &str, expected: &[u8; 32]) -> Result<()> {
        self.transport_mut()?
            .verify_remote_file_sha256(remote_path, expected)
    }

    #[allow(dead_code)]
    pub fn verify_upload_sha256(&mut self, local_path: &Path, remote_path: &str) -> Result<()> {
        self.transport_mut()?
            .verify_upload_sha256(local_path, remote_path)
    }

    #[allow(dead_code)]
    pub fn verify_download_sha256(&mut self, remote_path: &str, local_path: &Path) -> Result<()> {
        self.transport_mut()?
            .verify_download_sha256(remote_path, local_path)
    }
}

impl Drop for OpenSshSftpClient {
    fn drop(&mut self) {
        self.transport.take();
        if let Ok(mut guard) = self.child.lock() {
            if let Some(mut child) = guard.take() {
                let deadline = Instant::now() + Duration::from_millis(200);
                loop {
                    match child.try_wait() {
                        Ok(Some(_)) => break,
                        Ok(None) if Instant::now() < deadline => {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        _ => {
                            let _ = child.kill();
                            let _ = child.wait();
                            break;
                        }
                    }
                }
            }
        }
        if let Some(opt) = self.proxy_option.as_deref() {
            crate::network_proxy::cleanup_proxy_option_file(opt);
        }
    }
}

#[allow(dead_code)]
pub type Client = OpenSshSftpClient;

pub trait SftpRelayClient {
    fn relay_stat_size(&mut self, path: &str) -> Option<u64>;
    fn relay_open_read(&mut self, path: &str) -> Result<Vec<u8>>;
    fn relay_open_write_exclusive(&mut self, path: &str) -> Result<Vec<u8>>;
    fn relay_send_read(&mut self, handle: &[u8], offset: u64, len: u32) -> Result<u32>;
    fn relay_send_write(&mut self, handle: &[u8], offset: u64, data: &[u8]) -> Result<u32>;
    fn relay_flush(&mut self) -> Result<()>;
    fn relay_recv_packet(&mut self) -> Result<(u8, Vec<u8>)>;
    fn relay_close_handle(&mut self, handle: &[u8]) -> Result<()>;
    fn relay_posix_rename(&mut self, old_path: &str, new_path: &str) -> Result<()>;
    fn relay_remove(&mut self, path: &str) -> Result<()>;
    fn relay_mark_poisoned(&mut self);
    fn relay_is_poisoned(&self) -> bool;
}

impl<R: Read, W: Write> SftpRelayClient for SftpTransport<R, W> {
    fn relay_stat_size(&mut self, path: &str) -> Option<u64> {
        self.stat_or_readdir_fallback(path).ok().and_then(|a| a.size)
    }

    fn relay_open_read(&mut self, path: &str) -> Result<Vec<u8>> {
        let open_id = self.alloc_id();
        let mut w = WireWriter::new();
        w.write_u32(open_id);
        w.write_str(path);
        w.write_u32(SSH_FXF_READ);
        w.write_attrs(&FileAttrs::default());
        self.send_packet(SSH_FXP_OPEN, &w.into_bytes())?;
        self.expect_handle(open_id)
    }

    fn relay_open_write_exclusive(&mut self, path: &str) -> Result<Vec<u8>> {
        let open_id = self.alloc_id();
        let mut w = WireWriter::new();
        w.write_u32(open_id);
        w.write_str(path);
        w.write_u32(SSH_FXF_WRITE | SSH_FXF_CREAT | SSH_FXF_EXCL);
        w.write_attrs(&FileAttrs::default());
        self.send_packet(SSH_FXP_OPEN, &w.into_bytes())?;
        self.expect_handle(open_id)
    }

    fn relay_send_read(&mut self, handle: &[u8], offset: u64, len: u32) -> Result<u32> {
        let id = self.alloc_id();
        let mut w = WireWriter::new();
        w.write_u32(id);
        w.write_bytes(handle);
        w.write_u64(offset);
        w.write_u32(len);
        self.send_packet_unflushed(SSH_FXP_READ, &w.into_bytes())?;
        Ok(id)
    }

    fn relay_send_write(&mut self, handle: &[u8], offset: u64, data: &[u8]) -> Result<u32> {
        let id = self.alloc_id();
        let mut w = WireWriter::new();
        w.write_u32(id);
        w.write_bytes(handle);
        w.write_u64(offset);
        w.write_bytes(data);
        self.send_packet_unflushed(SSH_FXP_WRITE, &w.into_bytes())?;
        Ok(id)
    }

    fn relay_flush(&mut self) -> Result<()> {
        self.writer.flush()?;
        Ok(())
    }

    fn relay_recv_packet(&mut self) -> Result<(u8, Vec<u8>)> {
        self.recv_packet()
    }

    fn relay_close_handle(&mut self, handle: &[u8]) -> Result<()> {
        self.close_handle(handle)
    }

    fn relay_posix_rename(&mut self, old_path: &str, new_path: &str) -> Result<()> {
        self.posix_rename(old_path, new_path)
    }

    fn relay_remove(&mut self, path: &str) -> Result<()> {
        self.remove(path)
    }

    fn relay_mark_poisoned(&mut self) {
        self.poisoned = true;
    }

    fn relay_is_poisoned(&self) -> bool {
        self.poisoned
    }
}

impl SftpRelayClient for OpenSshSftpClient {
    fn relay_stat_size(&mut self, path: &str) -> Option<u64> {
        self.transport_mut().ok()?.relay_stat_size(path)
    }

    fn relay_open_read(&mut self, path: &str) -> Result<Vec<u8>> {
        self.transport_mut()?.relay_open_read(path)
    }

    fn relay_open_write_exclusive(&mut self, path: &str) -> Result<Vec<u8>> {
        self.transport_mut()?.relay_open_write_exclusive(path)
    }

    fn relay_send_read(&mut self, handle: &[u8], offset: u64, len: u32) -> Result<u32> {
        self.transport_mut()?.relay_send_read(handle, offset, len)
    }

    fn relay_send_write(&mut self, handle: &[u8], offset: u64, data: &[u8]) -> Result<u32> {
        self.transport_mut()?.relay_send_write(handle, offset, data)
    }

    fn relay_flush(&mut self) -> Result<()> {
        self.transport_mut()?.relay_flush()
    }

    fn relay_recv_packet(&mut self) -> Result<(u8, Vec<u8>)> {
        self.transport_mut()?.relay_recv_packet()
    }

    fn relay_close_handle(&mut self, handle: &[u8]) -> Result<()> {
        self.transport_mut()?.relay_close_handle(handle)
    }

    fn relay_posix_rename(&mut self, old_path: &str, new_path: &str) -> Result<()> {
        self.transport_mut()?.relay_posix_rename(old_path, new_path)
    }

    fn relay_remove(&mut self, path: &str) -> Result<()> {
        self.transport_mut()?.relay_remove(path)
    }

    fn relay_mark_poisoned(&mut self) {
        if let Some(transport) = self.transport.as_mut() {
            transport.poisoned = true;
        }
    }

    fn relay_is_poisoned(&self) -> bool {
        self.is_poisoned()
    }
}

fn unique_relay_part_path(dst_path: &str) -> String {
    let mut nonce = [0u8; 8];
    OsRng.fill_bytes(&mut nonce);
    let mut suffix = String::with_capacity(16);
    for byte in nonce {
        suffix.push_str(&format!("{byte:02x}"));
    }
    format!("{dst_path}.{suffix}.part")
}

#[allow(dead_code)]
pub fn relay_file_pipelined<S: SftpRelayClient, D: SftpRelayClient>(
    src: &mut S,
    src_path: &str,
    dst: &mut D,
    dst_path: &str,
    max_buffer_bytes: usize,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(u64),
) -> Result<u64> {
    if cancel.load(Ordering::Relaxed) {
        bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
    }
    if src.relay_is_poisoned() || dst.relay_is_poisoned() {
        bail!(crate::i18n::text("msg.12eaccb666110278"));
    }

    let budget = if max_buffer_bytes == 0 {
        RELAY_MAX_BUFFER_BYTES
    } else {
        max_buffer_bytes.min(RELAY_MAX_BUFFER_BYTES).max(IO_CHUNK_SIZE)
    };
    let known_size = src.relay_stat_size(src_path);

    let src_handle = src.relay_open_read(src_path)?;
    let mut part_path = String::new();
    let mut dst_handle_res: Result<Vec<u8>> = Err(anyhow!(crate::i18n::text("msg.12eaccb666110278")));
    for _ in 0..4 {
        let candidate = unique_relay_part_path(dst_path);
        match dst.relay_open_write_exclusive(&candidate) {
            Ok(h) => {
                part_path = candidate;
                dst_handle_res = Ok(h);
                break;
            }
            Err(error) => {
                let retryable = error
                    .downcast_ref::<SftpStatusError>()
                    .is_some_and(|s| s.code == SSH_FX_FAILURE);
                dst_handle_res = Err(error);
                if !retryable {
                    break;
                }
            }
        }
    }
    let dst_handle = match dst_handle_res {
        Ok(h) => h,
        Err(error) => {
            if !src.relay_is_poisoned() {
                let _ = src.relay_close_handle(&src_handle);
            }
            return Err(error);
        }
    };

    let mut tuner = SftpWindowTuner {
        kind: TransferLaneKind::Owned,
        chunk_bytes: IO_CHUNK_SIZE.min(budget),
        max_in_flight: (budget / IO_CHUNK_SIZE).clamp(1, 16),
        max_bytes_in_flight: budget,
    };
    let max_dst_in_flight = (budget / 2 / IO_CHUNK_SIZE).clamp(1, 16);

    let mut src_in_flight: HashMap<u32, (u64, usize, Instant)> = HashMap::new();
    let mut dst_in_flight: HashMap<u32, (u64, usize)> = HashMap::new();
    let mut ready: BTreeMap<u64, Vec<u8>> = BTreeMap::new();
    let mut retry_queue: VecDeque<(u64, usize)> = VecDeque::new();
    let mut src_bytes_in_flight = 0usize;
    let mut dst_bytes_in_flight = 0usize;
    let mut ready_bytes = 0usize;
    let mut next_read_offset = 0u64;
    let mut next_write_offset = 0u64;
    let mut confirmed_written = 0u64;
    let mut eof_offset = known_size;

    let transfer_result: Result<u64> = (|| loop {
        if cancel.load(Ordering::Relaxed) {
            if !src_in_flight.is_empty() {
                src.relay_mark_poisoned();
            }
            bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
        }

        let mut dst_sent = false;
        while dst_in_flight.len() < max_dst_in_flight {
            let Some(chunk) = ready.remove(&next_write_offset) else {
                break;
            };
            let len = chunk.len();
            ready_bytes = ready_bytes.saturating_sub(len);
            if len == 0 {
                continue;
            }
            let write_id = dst.relay_send_write(&dst_handle, next_write_offset, &chunk)?;
            dst_in_flight.insert(write_id, (next_write_offset, len));
            dst_bytes_in_flight = dst_bytes_in_flight.saturating_add(len);
            next_write_offset = next_write_offset.saturating_add(len as u64);
            dst_sent = true;
        }
        if dst_sent {
            dst.relay_flush()?;
        }

        if let Some(eof_off) = eof_offset {
            retry_queue.retain(|(off, _)| *off < eof_off);
        }

        let src_done = eof_offset.is_some_and(|eof_off| {
            next_write_offset >= eof_off
                && src_in_flight.is_empty()
                && retry_queue.is_empty()
                && ready.is_empty()
        });

        if src_done && dst_in_flight.is_empty() {
            break Ok(confirmed_written);
        }

        let mut src_sent = false;
        while !src_done && src_in_flight.len() < tuner.effective_max_in_flight() {
            let total_buffered = src_bytes_in_flight
                .saturating_add(ready_bytes)
                .saturating_add(dst_bytes_in_flight);

            let next_req = if let Some((r_off, r_len)) = retry_queue.pop_front() {
                if eof_offset.is_some_and(|e| r_off >= e) {
                    continue;
                }
                let capped = match eof_offset {
                    Some(e) => r_len.min((e - r_off) as usize).min(tuner.chunk_bytes),
                    None => r_len.min(tuner.chunk_bytes),
                };
                if capped == 0 {
                    continue;
                }
                if capped < r_len {
                    retry_queue.push_front((r_off.saturating_add(capped as u64), r_len - capped));
                }
                Some((r_off, capped))
            } else if let Some(eof_off) = eof_offset {
                if next_read_offset >= eof_off {
                    None
                } else {
                    let rem = (eof_off - next_read_offset) as usize;
                    let len = rem.min(tuner.chunk_bytes);
                    if !src_in_flight.is_empty()
                        && total_buffered.saturating_add(len) > budget
                    {
                        None
                    } else {
                        let off = next_read_offset;
                        next_read_offset = next_read_offset.saturating_add(len as u64);
                        Some((off, len))
                    }
                }
            } else {
                let len = tuner.chunk_bytes;
                if !src_in_flight.is_empty() && total_buffered.saturating_add(len) > budget {
                    None
                } else {
                    let off = next_read_offset;
                    next_read_offset = next_read_offset.saturating_add(len as u64);
                    Some((off, len))
                }
            };

            let Some((off, len)) = next_req else {
                break;
            };
            let read_id = src.relay_send_read(&src_handle, off, len as u32)?;
            src_in_flight.insert(read_id, (off, len, Instant::now()));
            src_bytes_in_flight = src_bytes_in_flight.saturating_add(len);
            src_sent = true;
        }
        if src_sent {
            src.relay_flush()?;
        }

        if !src_in_flight.is_empty() {
            let (ptype, payload) = src.relay_recv_packet()?;
            let mut r = WireReader::new(&payload);
            let resp_id = r.read_u32()?;
            let Some((req_offset, req_len, sent_at)) = src_in_flight.remove(&resp_id) else {
                src.relay_mark_poisoned();
                bail!(crate::i18n::text("msg.4146350008a5b577"));
            };
            src_bytes_in_flight = src_bytes_in_flight.saturating_sub(req_len);
            let rtt_ms = sent_at.elapsed().as_millis() as u64;

            match ptype {
                SSH_FXP_DATA => {
                    let chunk = r.read_bytes()?;
                    let got = chunk.len();
                    if got == 0 {
                        eof_offset = Some(eof_offset.map_or(req_offset, |e| e.min(req_offset)));
                    } else if got > req_len {
                        src.relay_mark_poisoned();
                        bail!(crate::i18n::text("msg.4146350008a5b577"));
                    } else {
                        if got < req_len {
                            let at_known_eof = eof_offset
                                .is_some_and(|e| req_offset.saturating_add(got as u64) >= e);
                            if !at_known_eof {
                                tuner.on_short_read(got);
                                retry_queue.push_front((
                                    req_offset.saturating_add(got as u64),
                                    req_len - got,
                                ));
                            }
                        } else {
                            tuner.on_full_chunk(rtt_ms);
                        }
                        ready_bytes = ready_bytes.saturating_add(got);
                        ready.insert(req_offset, chunk);
                    }
                }
                SSH_FXP_STATUS => {
                    let status = SftpTransport::<std::io::Empty, std::io::Sink>::parse_status_error(
                        &mut r,
                    )?;
                    if status.code == SSH_FX_EOF {
                        eof_offset = Some(eof_offset.map_or(req_offset, |e| e.min(req_offset)));
                    } else {
                        if !src_in_flight.is_empty() {
                            src.relay_mark_poisoned();
                        }
                        return Err(anyhow::Error::new(status));
                    }
                }
                _ => {
                    src.relay_mark_poisoned();
                    bail!(crate::i18n::text("msg.4146350008a5b577"));
                }
            }
        }

        let need_dst_drain = !dst_in_flight.is_empty()
            && (dst_in_flight.len() >= max_dst_in_flight
                || src_in_flight.is_empty()
                || src_bytes_in_flight
                    .saturating_add(ready_bytes)
                    .saturating_add(dst_bytes_in_flight)
                    >= budget);
        if need_dst_drain {
            let (ptype, payload) = dst.relay_recv_packet()?;
            if ptype != SSH_FXP_STATUS {
                dst.relay_mark_poisoned();
                bail!(crate::i18n::text("msg.4146350008a5b577"));
            }
            let mut r = WireReader::new(&payload);
            let resp_id = r.read_u32()?;
            let Some((_off, len)) = dst_in_flight.remove(&resp_id) else {
                dst.relay_mark_poisoned();
                bail!(crate::i18n::text("msg.4146350008a5b577"));
            };
            dst_bytes_in_flight = dst_bytes_in_flight.saturating_sub(len);
            let status =
                SftpTransport::<std::io::Empty, std::io::Sink>::parse_status_error(&mut r)?;
            if status.code != SSH_FX_OK {
                if !dst_in_flight.is_empty() {
                    dst.relay_mark_poisoned();
                }
                return Err(anyhow::Error::new(status));
            }
            confirmed_written = confirmed_written.saturating_add(len as u64);
            on_progress(confirmed_written);
        }
    })();

    match transfer_result {
        Ok(total) => {
            let src_close = src.relay_close_handle(&src_handle);
            let dst_close = dst.relay_close_handle(&dst_handle);
            src_close?;
            dst_close?;
            if let Err(rename_err) = dst.relay_posix_rename(&part_path, dst_path) {
                if !dst.relay_is_poisoned() {
                    let _ = dst.relay_remove(&part_path);
                }
                return Err(rename_err);
            }
            Ok(total)
        }
        Err(error) => {
            if !dst.relay_is_poisoned() {
                while !dst_in_flight.is_empty() {
                    match dst.relay_recv_packet() {
                        Ok((SSH_FXP_STATUS, payload)) => {
                            let mut r = WireReader::new(&payload);
                            if let Ok(resp_id) = r.read_u32() {
                                dst_in_flight.remove(&resp_id);
                            } else {
                                dst.relay_mark_poisoned();
                                break;
                            }
                        }
                        _ => {
                            dst.relay_mark_poisoned();
                            break;
                        }
                    }
                }
            }
            if !src.relay_is_poisoned() {
                let _ = src.relay_close_handle(&src_handle);
            }
            if !dst.relay_is_poisoned() {
                let _ = dst.relay_close_handle(&dst_handle);
                let _ = dst.relay_remove(&part_path);
            }
            Err(error)
        }
    }
}

pub(crate) struct OpenSshStreamChild {
    child: Arc<Mutex<Option<Child>>>,
    _askpass_guard: Option<AskpassGuard>,
    _kh_guard: Option<KnownHostsGuard>,
    proxy_option: Option<String>,
}

impl OpenSshStreamChild {
    pub(crate) fn killer(&self) -> Arc<dyn Fn() + Send + Sync> {
        let slot = Arc::clone(&self.child);
        Arc::new(move || {
            if let Ok(mut guard) = slot.lock() {
                if let Some(proc) = guard.as_mut() {
                    let _ = proc.kill();
                }
            }
        })
    }

    pub(crate) fn wait_exit(mut self) -> std::io::Result<i32> {
        let child_opt = self.child.lock().ok().and_then(|mut g| g.take());
        let code = match child_opt {
            Some(mut proc) => proc.wait()?.code().unwrap_or(1),
            None => 0,
        };
        if let Some(opt) = self.proxy_option.take() {
            crate::network_proxy::cleanup_proxy_option_file(&opt);
        }
        Ok(code)
    }
}

impl Drop for OpenSshStreamChild {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.child.lock() {
            if let Some(mut proc) = guard.take() {
                let _ = proc.kill();
                let _ = proc.wait();
            }
        }
        if let Some(opt) = self.proxy_option.take() {
            crate::network_proxy::cleanup_proxy_option_file(&opt);
        }
    }
}

fn spawn_openssh_stream_inner(
    profile: &Session,
    password: Option<&str>,
    passphrase: Option<&str>,
    agent_socket: Option<&Path>,
    sftp_subsystem: bool,
    remote_command: Option<&str>,
) -> Result<(
    ChildStdout,
    Option<ChildStdin>,
    std::process::ChildStderr,
    OpenSshStreamChild,
)> {
    enforce_sftp_enterprise_policy()?;
    let (secret, passphrase_only) = select_openssh_askpass_secret(profile, password, passphrase);
    let batch_mode = secret.is_none();
    let (kh_opts, kh_guard) = prepare_known_hosts_options(profile)?;
    let mut args = if sftp_subsystem {
        build_ssh_sftp_args_with_kh(profile, batch_mode, &kh_opts)?
    } else {
        build_ssh_exec_args_with_kh(profile, batch_mode, &kh_opts, remote_command.unwrap_or(""))?
    };
    if passphrase_only {
        append_passphrase_only_auth_guards(&mut args);
    }
    let (exe, path_override) = ssh_executable_for_profile(profile)?;
    let proxy_option = splice_proxy_args(profile, &mut args)?;

    let mut cmd = Command::new(&exe);
    if let Some(path_env) = path_override {
        cmd.env("PATH", path_env);
    }
    if let Some(sock) = agent_socket.filter(|p| !p.as_os_str().is_empty()) {
        cmd.env("SSH_AUTH_SOCK", sock);
    }

    let askpass_guard = match secret {
        Some(sec) => {
            let guard = match AskpassGuard::create() {
                Ok(guard) => guard,
                Err(error) => {
                    if let Some(opt) = proxy_option.as_deref() {
                        crate::network_proxy::cleanup_proxy_option_file(opt);
                    }
                    return Err(error);
                }
            };
            cmd.env("SSH_ASKPASS", &guard.script_path);
            cmd.env("SSH_ASKPASS_REQUIRE", "force");
            cmd.env("DISPLAY", "quasar:0");
            cmd.env("QZARTEC_SSH_ASKPASS_SECRET", sec);
            Some(guard)
        }
        None => None,
    };

    cmd.args(&args)
        .stdin(if sftp_subsystem {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(error) => {
            drop(askpass_guard);
            drop(kh_guard);
            if let Some(opt) = proxy_option.as_deref() {
                crate::network_proxy::cleanup_proxy_option_file(opt);
            }
            return Err(error).with_context(|| {
                format!(
                    "{}: {}",
                    crate::i18n::text("msg.560f039a1fcf66c0"),
                    exe.display()
                )
            });
        }
    };

    let stdin = if sftp_subsystem {
        child.stdin.take()
    } else {
        None
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        drop(askpass_guard);
        drop(kh_guard);
        if let Some(opt) = proxy_option.as_deref() {
            crate::network_proxy::cleanup_proxy_option_file(opt);
        }
        bail!(crate::i18n::text("msg.d566541cd1c4ece0"));
    };
    let Some(stderr) = child.stderr.take() else {
        let _ = child.kill();
        let _ = child.wait();
        drop(askpass_guard);
        drop(kh_guard);
        if let Some(opt) = proxy_option.as_deref() {
            crate::network_proxy::cleanup_proxy_option_file(opt);
        }
        bail!(crate::i18n::text("msg.d566541cd1c4ece0"));
    };
    if sftp_subsystem && stdin.is_none() {
        let _ = child.kill();
        let _ = child.wait();
        drop(askpass_guard);
        drop(kh_guard);
        if let Some(opt) = proxy_option.as_deref() {
            crate::network_proxy::cleanup_proxy_option_file(opt);
        }
        bail!(crate::i18n::text("msg.d566541cd1c4ece0"));
    }

    let guard = OpenSshStreamChild {
        child: Arc::new(Mutex::new(Some(child))),
        _askpass_guard: askpass_guard,
        _kh_guard: kh_guard,
        proxy_option,
    };
    Ok((stdout, stdin, stderr, guard))
}

pub(crate) fn spawn_openssh_exec_stream(
    profile: &Session,
    password: Option<&str>,
    passphrase: Option<&str>,
    agent_socket: Option<&Path>,
    remote_command: &str,
) -> Result<(ChildStdout, std::process::ChildStderr, OpenSshStreamChild)> {
    let (stdout, _stdin, stderr, guard) = spawn_openssh_stream_inner(
        profile,
        password,
        passphrase,
        agent_socket,
        false,
        Some(remote_command),
    )?;
    Ok((stdout, stderr, guard))
}

pub(crate) fn spawn_openssh_sftp_stream(
    profile: &Session,
    password: Option<&str>,
    passphrase: Option<&str>,
    agent_socket: Option<&Path>,
) -> Result<(
    ChildStdout,
    ChildStdin,
    std::process::ChildStderr,
    OpenSshStreamChild,
)> {
    let (stdout, stdin, stderr, guard) =
        spawn_openssh_stream_inner(profile, password, passphrase, agent_socket, true, None)?;
    let stdin = stdin.ok_or_else(|| anyhow!(crate::i18n::text("msg.d566541cd1c4ece0")))?;
    Ok((stdout, stdin, stderr, guard))
}

pub(crate) fn sanitize_openssh_stderr_public(raw: &[u8], secret: Option<&str>) -> String {
    sanitize_openssh_stderr(raw, secret)
}

pub(crate) fn sanitize_openssh_stderr_secrets(raw: &[u8], secrets: &[Option<&str>]) -> String {
    sanitize_openssh_stderr_many(raw, secrets)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_openssh_remote_command_with_agent(
    profile: &Session,
    password: Option<&str>,
    passphrase: Option<&str>,
    agent_socket: Option<&Path>,
    remote_command: &str,
    stdin_payload: Option<&[u8]>,
    max_stdout_bytes: usize,
    redact_secret: Option<&str>,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<(i32, Vec<u8>, String)> {
    enforce_sftp_enterprise_policy()?;
    if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
        bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
    }
    let (secret, passphrase_only) = select_openssh_askpass_secret(profile, password, passphrase);
    let batch_mode = secret.is_none();
    let (kh_opts, kh_guard) = prepare_known_hosts_options(profile)?;
    let mut args = build_ssh_exec_args_with_kh(profile, batch_mode, &kh_opts, remote_command)?;
    if passphrase_only {
        append_passphrase_only_auth_guards(&mut args);
    }
    let (exe, path_override) = ssh_executable_for_profile(profile)?;
    let proxy_option = splice_proxy_args(profile, &mut args)?;

    let mut cmd = Command::new(&exe);
    if let Some(path_env) = path_override {
        cmd.env("PATH", path_env);
    }
    if let Some(sock) = agent_socket.filter(|p| !p.as_os_str().is_empty()) {
        cmd.env("SSH_AUTH_SOCK", sock);
    }

    let askpass_guard = match secret {
        Some(sec) => {
            let guard = match AskpassGuard::create() {
                Ok(guard) => guard,
                Err(error) => {
                    if let Some(opt) = proxy_option.as_deref() {
                        crate::network_proxy::cleanup_proxy_option_file(opt);
                    }
                    return Err(error);
                }
            };
            cmd.env("SSH_ASKPASS", &guard.script_path);
            cmd.env("SSH_ASKPASS_REQUIRE", "force");
            cmd.env("DISPLAY", "quasar:0");
            cmd.env("QZARTEC_SSH_ASKPASS_SECRET", sec);
            Some(guard)
        }
        None => None,
    };

    cmd.args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(error) => {
            drop(askpass_guard);
            drop(kh_guard);
            if let Some(opt) = proxy_option.as_deref() {
                crate::network_proxy::cleanup_proxy_option_file(opt);
            }
            return Err(error).with_context(|| {
                format!(
                    "{}: {}",
                    crate::i18n::text("msg.560f039a1fcf66c0"),
                    exe.display()
                )
            });
        }
    };

    let (stderr_buf, stderr_handle) = match child.stderr.take() {
        Some(stderr) => {
            let (buf, handle) = spawn_bounded_stderr_reader(stderr);
            (buf, Some(handle))
        }
        None => (Arc::new(Mutex::new(Vec::new())), None),
    };

    let stdin_handle = if let Some(mut stdin) = child.stdin.take() {
        let payload = zeroize::Zeroizing::new(stdin_payload.map(<[u8]>::to_vec).unwrap_or_default());
        Some(std::thread::spawn(move || {
            if !payload.is_empty() {
                let _ = stdin.write_all(&payload);
                let _ = stdin.flush();
            }
            drop(stdin);
        }))
    } else {
        None
    };

    let stdout_exceeded = Arc::new(AtomicBool::new(false));
    let stdout_handle = if let Some(mut stdout) = child.stdout.take() {
        let exceeded = Arc::clone(&stdout_exceeded);
        Some(std::thread::spawn(move || {
            let mut out = Vec::new();
            let mut chunk = [0u8; 8192];
            loop {
                match stdout.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if out.len().saturating_add(n) > max_stdout_bytes {
                            exceeded.store(true, Ordering::Release);
                            break;
                        }
                        out.extend_from_slice(&chunk[..n]);
                    }
                }
            }
            out
        }))
    } else {
        None
    };

    let deadline = Instant::now() + Duration::from_secs(45);
    let wait_result: Result<i32> = loop {
        if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            break Err(anyhow::Error::new(crate::file_ops::LocalizedFileError(
                "msg.efdfb28539c04e04",
            )));
        }
        if stdout_exceeded.load(Ordering::Acquire) {
            let _ = child.kill();
            let _ = child.wait();
            break Err(anyhow::Error::new(crate::file_ops::LocalizedFileError(
                "msg.4d67a7eba3ad539d",
            )));
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            break Err(anyhow::Error::new(crate::file_ops::LocalizedFileError(
                "msg.0c385e47419c1cc3",
            )));
        }
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status.code().unwrap_or(1)),
            Ok(None) => std::thread::sleep(Duration::from_millis(15)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(error.into());
            }
        }
    };

    drop(askpass_guard);
    drop(kh_guard);
    if let Some(opt) = proxy_option.as_deref() {
        crate::network_proxy::cleanup_proxy_option_file(opt);
    }
    if let Some(h) = stdin_handle {
        let _ = h.join();
    }
    let stdout = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    if let Some(h) = stderr_handle {
        let _ = h.join();
    }
    if stdout_exceeded.load(Ordering::Acquire) {
        bail!(crate::file_ops::LocalizedFileError("msg.4d67a7eba3ad539d"));
    }
    let exit_code = wait_result?;
    let raw_stderr = stderr_buf.lock().map(|g| g.clone()).unwrap_or_default();
    let stderr_text =
        sanitize_openssh_stderr_many(&raw_stderr, &[redact_secret, password, passphrase]);
    Ok((exit_code, stdout, stderr_text))
}

#[allow(clippy::too_many_arguments)]
pub fn run_openssh_remote_command(
    profile: &Session,
    password: Option<&str>,
    passphrase: Option<&str>,
    remote_command: &str,
    stdin_payload: Option<&[u8]>,
    max_stdout_bytes: usize,
    redact_secret: Option<&str>,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<(i32, Vec<u8>, String)> {
    run_openssh_remote_command_with_agent(
        profile,
        password,
        passphrase,
        None,
        remote_command,
        stdin_payload,
        max_stdout_bytes,
        redact_secret,
        stop,
        cancel,
    )
}


