//! SSH (3-tier adaptive streaming) and SFTP (pipelined binary v3 BFS) Troy Disk Auditor
//! scan drivers and storage operations backends for QUASAR Terminal.
//!
//! # Architecture
//! - **Tier 1 (`SSH-exec`)**: Dedicated read-only SSH `exec` channel (never touches the user's
//!   interactive PTY) running GNU `find <quoted> -xdev -printf '%y\0%D\0%i\0%n\0%b\0%s\0%u\0%p\0'`
//!   with 64 KiB chunked NUL parsing, parallel bounded stderr drain (marking `RESTRICTED`),
//!   and a `30s` start / `15s` stall watchdog.
//! - **Tier 2 (`SSH-python3` / `SSH-posix`)**: Inline read-only `python3` `os.scandir`
//!   (`follow_symlinks=False`, same `st_dev`) emitting the identical 8-field NUL stream, or
//!   POSIX `find`/`du` fallback for BSD/macOS/BusyBox systems.
//! - **Tier 3 (`SFTP`)**: Automatic fallback to pipelined SFTP v3 BFS (`OPENDIR`/`READDIR`/`CLOSE`
//!   window of `8..32` in-flight packets, optional `2..4` channels with auto-fallback to `1`,
//!   zero extra `LSTAT`, symlink skip via `S_IFLNK`, and `statvfs@openssh.com` free-space probe).
//! - **Storage Operations (`SshSftpStorageBackend`)**: Implements [`troy_platform::StorageOpsBackend`]
//!   with same-server `cp -a` / `mv` & `posix-rename@openssh.com` fast paths, `SftpWindowTuner`
//!   pipelined read/write streams, `sftp_tar_stream::decide_tar_stream` small-file turbo helper,
//!   pipelined post-order delete batches (32 in-flight), 16 KiB quick preview, and strict remote
//!   POSIX system root protection.

#![allow(dead_code)]

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use rand_core::{OsRng, RngCore};
use troy_platform::{
    BackupSourceItem, DeleteBatchReport, DeleteMode, ServerSideTransferOutcome, StorageOpsBackend,
    StorageWalkEntry, StorageWriteStream, TargetVerification, PREVIEW_HEAD_BYTES,
};
use troy_scanner::{
    CancellationToken, FileIdentity, ScanDriver, ScanError, ScanSink, StreamScanEntry,
    StreamScanMetadata, VolumeStats,
};

use crate::openssh_sftp::{
    enforce_sftp_enterprise_policy, FileAttrs, SftpStatusError, SftpWindowTuner,
    TransferLaneKind, EXT_POSIX_RENAME, SSH_FXF_CREAT, SSH_FXF_EXCL, SSH_FXF_READ, SSH_FXF_TRUNC,
    SSH_FXF_WRITE, SSH_FX_EOF, SSH_FX_NO_SUCH_FILE, SSH_FX_OK, SSH_FX_OP_UNSUPPORTED,
    SSH_FX_PERMISSION_DENIED,
};
use crate::session::Session;
use crate::sftp::live_scan;
use crate::sftp_tar_stream::{decide_tar_stream, TarStreamDecision};
use crate::troy_audit::types::{AuditProtocol, QuasarEndpoint, RevealRequest};

/// Protected POSIX remote system roots that must NEVER be deleted via Troy Disk Auditor.
pub const PROTECTED_POSIX_SYSTEM_ROOTS: &[&str] = &[
    "/", "/bin", "/boot", "/dev", "/etc", "/lib", "/lib64", "/proc", "/root", "/run", "/sbin",
    "/sys", "/usr", "/var",
];

/// OpenSSH SFTP `statvfs@openssh.com` extension name.
pub const EXT_STATVFS: &str = "statvfs@openssh.com";

/// Default initial start timeout before the first stdout byte arrives from remote `exec`.
pub const EXEC_START_TIMEOUT: Duration = Duration::from_secs(30);
/// Default inter-chunk stall timeout once remote `exec` streaming has started.
pub const EXEC_STALL_TIMEOUT: Duration = Duration::from_secs(15);
/// Chunk size used to drain remote `exec` stdout into the NUL parser.
const EXEC_STDOUT_CHUNK_BYTES: usize = 64 * 1024;
/// Upper bound on captured stderr bytes to prevent pipe deadlock or unbounded RAM growth.
const EXEC_STDERR_CAP_BYTES: usize = 64 * 1024;

/// Default minimum and maximum pipelined SFTP directory-listing requests in flight per channel.
pub const SFTP_BFS_MIN_WINDOW: usize = 8;
pub const SFTP_BFS_DEFAULT_WINDOW: usize = 32;
pub const SFTP_BFS_MAX_WINDOW: usize = 64;
/// Maximum parallel SFTP channels opened during BFS before falling back to 1 on server limit.
pub const SFTP_MAX_PARALLEL_CHANNELS: usize = 4;
/// Pipelined batch size for post-order SFTP `REMOVE` / `RMDIR` deletion.
pub const SFTP_DELETE_PIPELINE_BATCH: usize = 32;

/// Maximum idle authenticated `ssh2::Session`s retained per [`Ssh2SessionPool`].
const SSH2_POOL_MAX_IDLE: usize = 4;
/// Maximum idle lifetime before an unused pooled `ssh2::Session` is discarded.
const SSH2_POOL_IDLE_TTL: Duration = Duration::from_secs(180);
/// Idle duration after which a pooled `ssh2::Session` is probed via SSH keepalive before reuse.
const SSH2_POOL_KEEPALIVE_CHECK_AFTER: Duration = Duration::from_secs(15);

// SFTP v3 wire constants (RFC draft-ietf-secsh-filexfer-02).
const SSH_FXP_INIT: u8 = 1;
const SSH_FXP_VERSION: u8 = 2;
const SSH_FXP_OPEN: u8 = 3;
const SSH_FXP_CLOSE: u8 = 4;
const SSH_FXP_READ: u8 = 5;
const SSH_FXP_WRITE: u8 = 6;
const SSH_FXP_LSTAT: u8 = 7;
const SSH_FXP_OPENDIR: u8 = 11;
const SSH_FXP_READDIR: u8 = 12;
const SSH_FXP_REMOVE: u8 = 13;
const SSH_FXP_MKDIR: u8 = 14;
const SSH_FXP_RMDIR: u8 = 15;
const SSH_FXP_REALPATH: u8 = 16;
const SSH_FXP_STAT: u8 = 17;
const SSH_FXP_RENAME: u8 = 18;
const SSH_FXP_STATUS: u8 = 101;
const SSH_FXP_HANDLE: u8 = 102;
const SSH_FXP_DATA: u8 = 103;
const SSH_FXP_NAME: u8 = 104;
const SSH_FXP_ATTRS: u8 = 105;
const SSH_FXP_EXTENDED: u8 = 200;
const SSH_FXP_EXTENDED_REPLY: u8 = 201;

const SSH_FILEXFER_ATTR_SIZE: u32 = 0x0000_0001;
const SSH_FILEXFER_ATTR_UIDGID: u32 = 0x0000_0002;
const SSH_FILEXFER_ATTR_PERMISSIONS: u32 = 0x0000_0004;
const SSH_FILEXFER_ATTR_ACMODTIME: u32 = 0x0000_0008;
const SSH_FILEXFER_ATTR_EXTENDED: u32 = 0x8000_0000;
const SFTP_PROTOCOL_VERSION: u32 = 3;
const MAX_SFTP_PACKET_BYTES: usize = 4 * 1024 * 1024;

// ---------------------------------------------------------------------------
// Path normalization, POSIX quoting, and system-root safety guard
// ---------------------------------------------------------------------------

/// Strict POSIX single-quote escaping safe for filenames with spaces, newlines, quotes,
/// `$()`, backticks, semicolons, and non-ASCII UTF-8 (e.g. Cyrillic).
#[must_use]
pub fn posix_shell_quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for ch in value.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

/// Normalizes a POSIX remote path: converts `\` to `/`, collapses duplicate `/`,
/// strips trailing `/` (except for `"/"`), and rejects NUL bytes or `..` segments.
pub fn normalize_posix_path(raw: &str) -> Result<String, String> {
    if raw.contains('\0') {
        return Err("remote path contains NUL byte".to_string());
    }
    let replaced = raw.replace('\\', "/");
    let trimmed = replaced.trim();
    if trimmed.is_empty() {
        return Ok("/".to_string());
    }
    let mut parts: Vec<&str> = Vec::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(format!("path traversal '..' is forbidden: {raw}"));
        }
        parts.push(seg);
    }
    if parts.is_empty() {
        Ok("/".to_string())
    } else {
        Ok(format!("/{}", parts.join("/")))
    }
}

/// Classifies a remote path as either a home-directory alias (`Ok(Some(subpath))`, where
/// `subpath` is `""` for `""`/`"."`/`"~"`/`"/~"`/`"~/"`/`"/~/"` or `"a/b"` for `"~/a/b"` / `"/~/a/b"`),
/// or a regular non-home path (`Ok(None)`). Rejects NUL bytes and `".."` traversal segments.
pub fn classify_home_alias(raw: &str) -> Result<Option<String>, String> {
    if raw.contains('\0') {
        return Err("remote path contains NUL byte".to_string());
    }
    let replaced = raw.replace('\\', "/");
    let trimmed = replaced.trim();
    if trimmed.is_empty() || matches!(trimmed, "." | "~" | "/~" | "~/" | "/~/") {
        return Ok(Some(String::new()));
    }
    if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("/~/"))
    {
        let mut parts = Vec::new();
        for seg in rest.split('/') {
            if seg.is_empty() || seg == "." {
                continue;
            }
            if seg == ".." {
                return Err(format!("path traversal '..' is forbidden: {raw}"));
            }
            parts.push(seg);
        }
        return Ok(Some(parts.join("/")));
    }
    Ok(None)
}

/// Resolves `raw` on an open [`PipelinedSftpChannel`], expanding home aliases (`~`, `.`, `/~`,
/// `~/sub`, `/~/sub`) via `SSH_FXP_REALPATH(".")` when present.
pub fn resolve_sftp_channel_path(ch: &mut PipelinedSftpChannel, raw: &str) -> String {
    match classify_home_alias(raw) {
        Ok(Some(sub)) => {
            let home = ch
                .realpath(".")
                .ok()
                .and_then(|p| normalize_posix_path(&p).ok())
                .unwrap_or_else(|| "/".to_string());
            if sub.is_empty() {
                home
            } else {
                normalize_posix_path(&join_posix_path(&home, &sub)).unwrap_or(home)
            }
        }
        Ok(None) => normalize_posix_path(raw).unwrap_or_else(|_| "/".to_string()),
        Err(_) => "/".to_string(),
    }
}

/// Joins a normalized POSIX base path and a child segment cleanly.
#[must_use]
pub fn join_posix_path(base: &str, child: &str) -> String {
    let base_trimmed = base.trim_end_matches('/');
    let child_trimmed = child.trim_start_matches('/');
    if child_trimmed.is_empty() {
        if base_trimmed.is_empty() {
            "/".to_string()
        } else {
            base_trimmed.to_string()
        }
    } else if base_trimmed.is_empty() {
        format!("/{child_trimmed}")
    } else {
        format!("{base_trimmed}/{child_trimmed}")
    }
}

/// Enforces the strict protected remote system root guard before any destructive operation.
///
/// Rejects `/`, `/bin`, `/boot`, `/dev`, `/etc`, `/lib`, `/lib64`, `/proc`, `/root`,
/// `/run`, `/sbin`, `/sys`, `/usr`, `/var` as well as any path with NUL bytes or `..`.
pub fn check_protected_posix_path(path: &str) -> Result<(), String> {
    let normalized = normalize_posix_path(path)?;
    if PROTECTED_POSIX_SYSTEM_ROOTS.contains(&normalized.as_str()) {
        return Err(format!("refusing destructive operation on protected remote system root: {normalized}"));
    }
    Ok(())
}

/// Strips `root` from an emitted absolute `full_path` to produce a clean relative path.
#[must_use]
fn strip_root_prefix(root: &str, full_path: &str) -> Option<String> {
    let norm_root = root.trim_end_matches('/');
    let full = full_path.trim_end_matches('/');
    if norm_root.is_empty() {
        // Root is "/"
        let rel = full.trim_start_matches('/');
        if rel.is_empty() {
            None
        } else {
            Some(rel.to_string())
        }
    } else if full == norm_root {
        None
    } else if let Some(rest) = full.strip_prefix(norm_root) {
        rest.strip_prefix('/').map(str::to_string)
    } else {
        // Relative output (e.g. "./foo/bar")
        let rel = full.trim_start_matches("./").trim_start_matches('/');
        if rel.is_empty() || rel == "." {
            None
        } else {
            Some(rel.to_string())
        }
    }
}

// ---------------------------------------------------------------------------
// SSH 3-Tier Adaptive Streaming ScanDriver
// ---------------------------------------------------------------------------

/// Detected remote SSH scan tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SshScanTier {
    /// Tier 1: GNU `find -xdev -printf '%y\0%D\0%i\0%n\0%b\0%s\0%u\0%p\0'`
    GnuFind,
    /// Tier 2a: inline read-only `python3` `os.scandir` (`follow_symlinks=False`, same `st_dev`)
    Python3Scandir,
    /// Tier 2b: POSIX `find` / `du` fallback for BSD/macOS/BusyBox without GNU find or python3
    PosixFindDu,
    /// Tier 3: Automatic fallback to pipelined SFTP v3 BFS
    PipelinedSftp,
}

impl SshScanTier {
    /// Short protocol mode badge surfaced in Troy's embedded status bar.
    #[must_use]
    pub const fn badge(self) -> &'static str {
        match self {
            Self::GnuFind => "SSH-exec",
            Self::Python3Scandir => "SSH-python3",
            Self::PosixFindDu => "SSH-posix",
            Self::PipelinedSftp => "SFTP",
        }
    }
}

/// Streaming handle for a single dedicated read-only SSH `exec` invocation.
pub struct ExecStreamHandle {
    pub stdout: Box<dyn Read + Send>,
    pub stderr: Box<dyn Read + Send>,
    pub killer: Arc<dyn Fn() + Send + Sync>,
    pub wait_exit: Box<dyn FnOnce() -> io::Result<i32> + Send>,
}

/// Transport abstraction for read-only SSH `exec` commands (never touches user PTY).
pub trait SshExecTransport: Send + Sync {
    /// Spawns a dedicated read-only `exec` command and returns its raw stdout/stderr pipes.
    fn spawn_exec(&self, remote_command: &str) -> io::Result<ExecStreamHandle>;

    /// Executes a short read-only command and collects bounded stdout + stderr + exit code.
    fn run_exec_buffered(
        &self,
        remote_command: &str,
        max_stdout_bytes: usize,
        cancel: &AtomicBool,
    ) -> io::Result<(i32, Vec<u8>, String)>;

    /// Sanitizes and redacts raw stderr bytes (strips control chars, bounds length, and masks secrets).
    fn redact_stderr(&self, raw: &[u8]) -> String {
        crate::openssh_sftp::sanitize_openssh_stderr_public(raw, None)
    }
}

fn classify_openssh_exec_buffered_result(
    exit_code: i32,
    stdout: Vec<u8>,
    stderr: String,
) -> io::Result<(i32, Vec<u8>, String)> {
    if exit_code == 255 && stdout.is_empty() {
        let detail = stderr.trim();
        let msg = if detail.is_empty() {
            "OpenSSH exited with code 255".to_string()
        } else {
            format!("OpenSSH exited with code 255: {detail}")
        };
        return Err(io::Error::other(msg));
    }
    Ok((exit_code, stdout, stderr))
}

/// Real dedicated-process OpenSSH `exec` transport backed by QUASAR's OpenSSH invocation rules
/// (using `ssh_executable_for_profile`, projected `known_hosts`, proxy args, `SSH_AUTH_SOCK`,
/// and `AskpassGuard` for password / encrypted-key passphrase delivery).
pub struct OpenSshExecTransport {
    profile: Session,
    password: Option<zeroize::Zeroizing<String>>,
    passphrase: Option<zeroize::Zeroizing<String>>,
    agent_socket: Option<PathBuf>,
}

impl OpenSshExecTransport {
    #[must_use]
    pub fn new(
        profile: Session,
        password: Option<zeroize::Zeroizing<String>>,
        passphrase: Option<zeroize::Zeroizing<String>>,
    ) -> Self {
        Self {
            profile,
            password,
            passphrase,
            agent_socket: None,
        }
    }

    #[must_use]
    pub fn with_agent_socket(mut self, agent_socket: Option<PathBuf>) -> Self {
        self.agent_socket = agent_socket;
        self
    }
}

impl SshExecTransport for OpenSshExecTransport {
    fn spawn_exec(&self, remote_command: &str) -> io::Result<ExecStreamHandle> {
        let (stdout, stderr, guard) = crate::openssh_sftp::spawn_openssh_exec_stream(
            &self.profile,
            self.password.as_deref().map(String::as_str),
            self.passphrase.as_deref().map(String::as_str),
            self.agent_socket.as_deref(),
            remote_command,
        )
        .map_err(|e| io::Error::other(e.to_string()))?;

        let killer = guard.killer();
        let wait_exit: Box<dyn FnOnce() -> io::Result<i32> + Send> =
            Box::new(move || guard.wait_exit());

        Ok(ExecStreamHandle {
            stdout: Box::new(stdout),
            stderr: Box::new(stderr),
            killer,
            wait_exit,
        })
    }

    fn run_exec_buffered(
        &self,
        remote_command: &str,
        max_stdout_bytes: usize,
        cancel: &AtomicBool,
    ) -> io::Result<(i32, Vec<u8>, String)> {
        let stop = AtomicBool::new(false);
        let clean_pw = self
            .password
            .as_deref()
            .map(String::as_str)
            .filter(|s| !s.is_empty());
        let clean_pp = self
            .passphrase
            .as_deref()
            .map(String::as_str)
            .filter(|s| !s.is_empty());
        let (exit_code, stdout, stderr) =
            crate::openssh_sftp::run_openssh_remote_command_with_agent(
                &self.profile,
                clean_pw,
                clean_pp,
                self.agent_socket.as_deref(),
                remote_command,
                None,
                max_stdout_bytes,
                clean_pw.or(clean_pp),
                &stop,
                cancel,
            )
            .map_err(|e| io::Error::other(e.to_string()))?;
        classify_openssh_exec_buffered_result(exit_code, stdout, stderr)
    }

    fn redact_stderr(&self, raw: &[u8]) -> String {
        crate::openssh_sftp::sanitize_openssh_stderr_secrets(
            raw,
            &[
                self.password.as_deref().map(String::as_str),
                self.passphrase.as_deref().map(String::as_str),
            ],
        )
    }
}

// ---------------------------------------------------------------------------
// In-process pipe adapters + Native `ssh2` Exec / SFTP transports & Hybrid fallback
// ---------------------------------------------------------------------------

const CHANNEL_PIPE_READ_TIMEOUT: Duration = Duration::from_secs(20);
const CHANNEL_PIPE_POLL_SLICE: Duration = Duration::from_millis(200);

fn classify_ssh_io_error_kind(message: &str) -> io::ErrorKind {
    let lower = message.to_ascii_lowercase();
    if lower.contains("timed out") || lower.contains("timeout") {
        io::ErrorKind::TimedOut
    } else if lower.contains("connection reset") || lower.contains("forcibly closed") {
        io::ErrorKind::ConnectionReset
    } else if lower.contains("broken pipe") {
        io::ErrorKind::BrokenPipe
    } else if lower.contains("connection aborted") {
        io::ErrorKind::ConnectionAborted
    } else if lower.contains("connection refused") {
        io::ErrorKind::ConnectionRefused
    } else if lower.contains("unexpected eof")
        || lower.contains("connection closed")
        || lower.contains("failed to fill whole buffer")
        || lower.contains("failed getting banner")
        || lower.contains("session(-13)")
    {
        io::ErrorKind::UnexpectedEof
    } else if lower.contains("permission denied") || lower.contains("access denied") {
        io::ErrorKind::PermissionDenied
    } else if lower.contains("no such file") || lower.contains("not found") {
        io::ErrorKind::NotFound
    } else {
        io::ErrorKind::Other
    }
}

const SSH_FX_NO_CONNECTION: u32 = 6;
const SSH_FX_CONNECTION_LOST: u32 = 7;

fn sftp_status_to_io_error(st: &SftpStatusError) -> io::Error {
    let kind = match st.code {
        SSH_FX_PERMISSION_DENIED => io::ErrorKind::PermissionDenied,
        SSH_FX_NO_SUCH_FILE => io::ErrorKind::NotFound,
        SSH_FX_NO_CONNECTION | SSH_FX_CONNECTION_LOST => io::ErrorKind::ConnectionReset,
        _ => classify_ssh_io_error_kind(&st.message),
    };
    io::Error::new(kind, st.to_string())
}

fn anyhow_to_typed_io_error(err: anyhow::Error) -> io::Error {
    if let Some(st) = err.downcast_ref::<SftpStatusError>() {
        return sftp_status_to_io_error(st);
    }
    if let Some(io_err) = err.downcast_ref::<io::Error>() {
        return io::Error::new(io_err.kind(), err.to_string());
    }
    for cause in err.chain() {
        if let Some(st) = cause.downcast_ref::<SftpStatusError>() {
            return sftp_status_to_io_error(st);
        }
        if let Some(io_err) = cause.downcast_ref::<io::Error>() {
            return io::Error::new(io_err.kind(), err.to_string());
        }
    }
    let text = err.to_string();
    io::Error::new(classify_ssh_io_error_kind(&text), text)
}

struct ChannelPipeReader {
    rx: mpsc::Receiver<io::Result<Vec<u8>>>,
    buf: Vec<u8>,
    pos: usize,
    read_timeout: Duration,
    cancel: Option<Arc<AtomicBool>>,
}

impl ChannelPipeReader {
    fn new(rx: mpsc::Receiver<io::Result<Vec<u8>>>) -> Self {
        Self {
            rx,
            buf: Vec::new(),
            pos: 0,
            read_timeout: CHANNEL_PIPE_READ_TIMEOUT,
            cancel: None,
        }
    }

    fn with_cancel(rx: mpsc::Receiver<io::Result<Vec<u8>>>, cancel: Arc<AtomicBool>) -> Self {
        Self {
            rx,
            buf: Vec::new(),
            pos: 0,
            read_timeout: CHANNEL_PIPE_READ_TIMEOUT,
            cancel: Some(cancel),
        }
    }

    
}

impl Read for ChannelPipeReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        let deadline = Instant::now() + self.read_timeout;
        loop {
            if self.pos < self.buf.len() {
                let avail = &self.buf[self.pos..];
                let take = avail.len().min(out.len());
                out[..take].copy_from_slice(&avail[..take]);
                self.pos += take;
                if self.pos >= self.buf.len() {
                    self.buf.clear();
                    self.pos = 0;
                }
                return Ok(take);
            }
            if let Some(ref c) = self.cancel {
                if c.load(Ordering::Acquire) {
                    return Err(io::Error::new(
                        io::ErrorKind::Interrupted,
                        "SSH channel read cancelled",
                    ));
                }
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!(
                        "SSH channel read timed out after {}s",
                        self.read_timeout.as_secs().max(1)
                    ),
                ));
            }
            let slice = deadline
                .saturating_duration_since(now)
                .min(CHANNEL_PIPE_POLL_SLICE);
            match self.rx.recv_timeout(slice) {
                Ok(Ok(chunk)) if chunk.is_empty() => continue,
                Ok(Ok(chunk)) => {
                    self.buf = chunk;
                    self.pos = 0;
                }
                Ok(Err(err)) => return Err(err),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(0),
            }
        }
    }
}

struct ChannelPipeWriter {
    tx: mpsc::SyncSender<Vec<u8>>,
}

impl ChannelPipeWriter {
    fn new(tx: mpsc::SyncSender<Vec<u8>>) -> Self {
        Self { tx }
    }
}

impl Write for ChannelPipeWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        self.tx
            .send(buf.to_vec())
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "ssh2 channel writer closed"))?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct LiveExec {
    client: live_scan::Client,
    redactor: Arc<dyn SshExecTransport>,
}

fn live_exit(exit: mpsc::Receiver<io::Result<i32>>) -> io::Result<i32> {
    exit.recv().map_err(|_| io::ErrorKind::ConnectionAborted)?
}

impl SshExecTransport for LiveExec {
    fn spawn_exec(&self, command: &str) -> io::Result<ExecStreamHandle> {
        let pipes = self.client.open(Some(command), &AtomicBool::new(false))?;
        Ok(ExecStreamHandle {
            stdout: Box::new(ChannelPipeReader::new(pipes.stdout)),
            stderr: Box::new(ChannelPipeReader::new(pipes.stderr)),
            killer: Arc::new(move || pipes.stop.store(true, Ordering::Release)),
            wait_exit: Box::new(move || live_exit(pipes.exit)),
        })
    }

    fn run_exec_buffered(
        &self,
        command: &str,
        max_stdout_bytes: usize,
        cancel: &AtomicBool,
    ) -> io::Result<(i32, Vec<u8>, String)> {
        let pipes = self.client.open(Some(command), cancel)?;
        let deadline = Instant::now() + EXEC_START_TIMEOUT;
        let mut stdout = Vec::new();
        loop {
            if cancel.load(Ordering::Acquire) || Instant::now() >= deadline {
                pipes.stop.store(true, Ordering::Release);
                return Err(if cancel.load(Ordering::Acquire) {
                    io::ErrorKind::Interrupted
                } else {
                    io::ErrorKind::TimedOut
                }.into());
            }
            match pipes.stdout.recv_timeout(Duration::from_millis(25)) {
                Ok(chunk) => {
                    let chunk = chunk?;
                    let take = chunk.len().min(max_stdout_bytes.saturating_sub(stdout.len()));
                    stdout.extend_from_slice(&chunk[..take]);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        let status = live_exit(pipes.exit)?;
        let stderr = pipes.stderr.try_recv().unwrap_or_else(|_| Ok(Vec::new()))?;
        Ok((status, stdout, self.redact_stderr(&stderr)))
    }

    fn redact_stderr(&self, raw: &[u8]) -> String {
        self.redactor.redact_stderr(raw)
    }
}

impl SftpChannelFactory for live_scan::Client {
    fn open_channel(&self) -> Result<PipelinedSftpChannel> {
        let pipes = self.open(None, &AtomicBool::new(false))?;
        let stop = pipes.stop.clone();
        let channel = PipelinedSftpChannel::connect(
            Box::new(ChannelPipeReader::new(pipes.stdout)),
            Box::new(ChannelPipeWriter::new(pipes.stdin)),
            Some(Box::new(move || stop.store(true, Ordering::Release))),
        )?;
        Ok(channel.with_killer(Arc::new(move || pipes.stop.store(true, Ordering::Release))))
    }
}

fn is_would_block_io(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

/// Adaptive non-blocking pump backoff: zero sleep on hot LAN/loopback traffic,
/// ramping gently to 2 ms during idle pauses instead of paying fixed 2-5 ms jitter per RPC.
#[inline]
fn adaptive_pump_sleep(idle_spins: &mut u32) {
    *idle_spins = idle_spins.saturating_add(1);
    if *idle_spins <= 4 {
        std::thread::yield_now();
    } else if *idle_spins <= 12 {
        std::thread::sleep(Duration::from_micros(250));
    } else if *idle_spins <= 28 {
        std::thread::sleep(Duration::from_micros(750));
    } else {
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Endpoint-scoped pool of authenticated native `ssh2` sessions shared across `Ssh2ExecTransport`
/// and `Ssh2SftpChannelFactory` so probe + scan + Preview/Delete/Backup/Browse reuse warm SSH
/// connections instead of paying full TCP + KEX + host-key + auth handshakes on every operation.
pub struct Ssh2SessionPool {
    profile: Session,
    password: Option<zeroize::Zeroizing<String>>,
    passphrase: Option<zeroize::Zeroizing<String>>,
    transport: crate::run_on_hosts::TransportContext,
    idle: Mutex<VecDeque<(crate::run_on_hosts::ConnectedSshSession, Instant)>>,
}

/// Returns `true` when an SSH connection failure looks like a transient banner drop or
/// server-side `MaxStartups` / per-IP rate-limit close that can succeed after a short backoff.
fn is_transient_ssh_banner_or_close(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("failed getting banner")
        || lower.contains("session(-13)")
        || lower.contains("connection closed")
        || lower.contains("connection reset")
        || lower.contains("broken pipe")
        || lower.contains("unexpected eof")
        || lower.contains("failed to fill whole buffer")
        || lower.contains("banner exchange")
        || lower.contains("maxstartups")
}

/// Sleeps for `duration` in short slices, returning `false` immediately if `cancel` is set.
fn sleep_cancellable(duration: Duration, cancel: &AtomicBool) -> bool {
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline {
        if cancel.load(Ordering::Acquire) {
            return false;
        }
        let rem = deadline.saturating_duration_since(Instant::now());
        std::thread::sleep(rem.min(Duration::from_millis(40)));
    }
    !cancel.load(Ordering::Acquire)
}

impl Ssh2SessionPool {
    #[must_use]
    pub fn new(
        profile: Session,
        password: Option<zeroize::Zeroizing<String>>,
        passphrase: Option<zeroize::Zeroizing<String>>,
        transport: crate::run_on_hosts::TransportContext,
    ) -> Self {
        Self {
            profile,
            password,
            passphrase,
            transport,
            idle: Mutex::new(VecDeque::new()),
        }
    }

    fn connect_fresh(
        &self,
        cancel: &AtomicBool,
    ) -> io::Result<crate::run_on_hosts::ConnectedSshSession> {
        enforce_sftp_enterprise_policy()
            .map_err(|e| io::Error::new(io::ErrorKind::PermissionDenied, e.to_string()))?;
        // Backoff delays when the server drops the connection before the SSH banner
        // (common with MaxStartups / ufw limit / fail2ban bursts right after terminal+SFTP login).
        const BACKOFF_MS: [u64; 3] = [350, 900, 1_800];
        let mut last_err: Option<io::Error> = None;
        for attempt in 0..=BACKOFF_MS.len() {
            if cancel.load(Ordering::Acquire) {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "SSH2 connection cancelled",
                ));
            }
            let deadline = Instant::now() + Duration::from_secs(20);
            let mut tried_pw = false;
            match crate::run_on_hosts::connect_authenticated_ssh2_session(
                &self.profile,
                deadline,
                self.password.as_deref().map(String::as_str),
                self.passphrase.as_deref().map(String::as_str),
                &self.transport,
                cancel,
                || true,
                &mut tried_pw,
            ) {
                Ok(session) => {
                    session.session.set_keepalive(true, 15);
                    return Ok(session);
                }
                Err((status, msg)) => {
                    let text = msg
                        .filter(|m| !m.trim().is_empty())
                        .unwrap_or_else(|| format!("SSH2 connection failed ({status:?})"));
                    let retryable = is_transient_ssh_banner_or_close(&text);
                    last_err = Some(io::Error::new(classify_ssh_io_error_kind(&text), text));
                    if retryable && attempt < BACKOFF_MS.len() {
                        if !sleep_cancellable(Duration::from_millis(BACKOFF_MS[attempt]), cancel) {
                            return Err(io::Error::new(
                                io::ErrorKind::Interrupted,
                                "SSH2 connection cancelled",
                            ));
                        }
                        continue;
                    }
                    break;
                }
            }
        }
        Err(last_err.unwrap_or_else(|| {
            io::Error::new(io::ErrorKind::ConnectionReset, "SSH2 connection failed")
        }))
    }

    /// Checks out a healthy pooled session `(conn, true)` or dials a fresh one `(conn, false)`.
    fn checkout(
        &self,
        cancel: &AtomicBool,
    ) -> io::Result<(crate::run_on_hosts::ConnectedSshSession, bool)> {
        loop {
            let candidate = {
                let mut guard = self.idle.lock().unwrap_or_else(|e| e.into_inner());
                guard.pop_back()
            };
            let Some((conn, returned_at)) = candidate else {
                break;
            };
            if returned_at.elapsed() > SSH2_POOL_IDLE_TTL || !conn.session.authenticated() {
                drop(conn);
                continue;
            }
            if returned_at.elapsed() > SSH2_POOL_KEEPALIVE_CHECK_AFTER {
                conn.session.set_blocking(true);
                conn.session.set_timeout(3_000);
                conn.session.set_keepalive(true, 15);
                if conn.session.keepalive_send().is_err() {
                    drop(conn);
                    continue;
                }
            }
            return Ok((conn, true));
        }
        Ok((self.connect_fresh(cancel)?, false))
    }

    /// Returns a cleanly-closed authenticated session to the idle pool.
    fn checkin(&self, conn: crate::run_on_hosts::ConnectedSshSession) {
        if !conn.session.authenticated() {
            return;
        }
        conn.session.set_blocking(true);
        conn.session.set_timeout(15_000);
        let mut guard = self.idle.lock().unwrap_or_else(|e| e.into_inner());
        while guard.len() >= SSH2_POOL_MAX_IDLE {
            guard.pop_front();
        }
        guard.push_back((conn, Instant::now()));
    }

    /// Opens an `exec` channel on a pooled session, automatically reconnecting once if a reused
    /// idle session was dropped server-side.
    fn open_exec_channel(
        &self,
        remote_command: &str,
        cancel: &AtomicBool,
    ) -> io::Result<(crate::run_on_hosts::ConnectedSshSession, ssh2::Channel)> {
        for attempt in 0..2 {
            let (conn, reused) = self.checkout(cancel)?;
            conn.session.set_blocking(true);
            conn.session.set_timeout(15_000);
            let opened = conn.session.channel_session().and_then(|mut ch| {
                let _ = ch.handle_extended_data(ssh2::ExtendedData::Normal);
                ch.exec(remote_command)?;
                Ok(ch)
            });
            match opened {
                Ok(channel) => return Ok((conn, channel)),
                Err(_err) if reused && attempt == 0 && !cancel.load(Ordering::Acquire) => {
                    drop(conn);
                    continue;
                }
                Err(err) => {
                    return Err(io::Error::other(format!("ssh2 exec failed: {err}")));
                }
            }
        }
        Err(io::Error::other("ssh2 exec failed after reconnect"))
    }

    /// Opens an SFTP subsystem channel on a pooled session, automatically reconnecting once if a
    /// reused idle session was dropped server-side.
    fn open_sftp_channel(
        &self,
        cancel: &AtomicBool,
    ) -> io::Result<(crate::run_on_hosts::ConnectedSshSession, ssh2::Channel, bool)> {
        for attempt in 0..2 {
            let (conn, reused) = self.checkout(cancel)?;
            conn.session.set_blocking(true);
            conn.session.set_timeout(15_000);
            let opened = conn.session.channel_session().and_then(|mut ch| {
                let _ = ch.handle_extended_data(ssh2::ExtendedData::Normal);
                ch.subsystem("sftp")?;
                Ok(ch)
            });
            match opened {
                Ok(channel) => return Ok((conn, channel, reused)),
                Err(_err) if reused && attempt == 0 && !cancel.load(Ordering::Acquire) => {
                    drop(conn);
                    continue;
                }
                Err(err) => {
                    return Err(io::Error::other(format!(
                        "ssh2 sftp subsystem failed: {err}"
                    )));
                }
            }
        }
        Err(io::Error::other(
            "ssh2 sftp subsystem failed after reconnect",
        ))
    }

    fn redact_stderr(&self, raw: &[u8]) -> String {
        crate::openssh_sftp::sanitize_openssh_stderr_secrets(
            raw,
            &[
                self.password.as_deref().map(String::as_str),
                self.passphrase.as_deref().map(String::as_str),
            ],
        )
    }
}

/// Native in-process `ssh2` exec transport backed by [`Ssh2SessionPool`] and QUASAR's
/// `connect_authenticated_ssh2_session` (supports password, keyboard-interactive, PEM & PPK keys,
/// passphrases, QUASAR agent, Pageant, OpenSSH agent, jump hosts, proxies, Vault certificates,
/// and QUASAR `known_hosts` without spawning an external `ssh` binary or temporary askpass scripts).
pub struct Ssh2ExecTransport {
    pool: Arc<Ssh2SessionPool>,
}

impl Ssh2ExecTransport {
    #[must_use]
    pub fn new(
        profile: Session,
        password: Option<zeroize::Zeroizing<String>>,
        passphrase: Option<zeroize::Zeroizing<String>>,
        transport: crate::run_on_hosts::TransportContext,
    ) -> Self {
        Self::with_pool(Arc::new(Ssh2SessionPool::new(
            profile, password, passphrase, transport,
        )))
    }

    #[must_use]
    pub fn with_pool(pool: Arc<Ssh2SessionPool>) -> Self {
        Self { pool }
    }
}

impl SshExecTransport for Ssh2ExecTransport {
    fn spawn_exec(&self, remote_command: &str) -> io::Result<ExecStreamHandle> {
        let cancel_connect = AtomicBool::new(false);
        let (conn, mut channel) = self
            .pool
            .open_exec_channel(remote_command, &cancel_connect)?;
        conn.session.set_blocking(false);

        let (stdout_tx, stdout_rx) = mpsc::sync_channel::<io::Result<Vec<u8>>>(32);
        let (stderr_tx, stderr_rx) = mpsc::sync_channel::<io::Result<Vec<u8>>>(16);
        let (exit_tx, exit_rx) = mpsc::channel::<io::Result<i32>>();
        let killed = Arc::new(AtomicBool::new(false));
        let pump_killed = Arc::clone(&killed);
        let pump_pool = Arc::clone(&self.pool);

        std::thread::Builder::new()
            .name("troy-ssh2-exec".into())
            .spawn(move || {
                let mut out_buf = vec![0u8; 128 * 1024];
                let mut err_buf = [0u8; 4096];
                let mut stdout_done = false;
                let mut stderr_done = false;
                let mut io_failed = false;
                let mut idle_spins: u32 = 0;

                loop {
                    if pump_killed.load(Ordering::Acquire) {
                        break;
                    }
                    let mut progress = false;

                    if !stdout_done {
                        match channel.read(&mut out_buf) {
                            Ok(0) => {
                                stdout_done = true;
                            }
                            Ok(n) => {
                                progress = true;
                                if stdout_tx.send(Ok(out_buf[..n].to_vec())).is_err() {
                                    io_failed = true;
                                    break;
                                }
                            }
                            Err(ref e) if is_would_block_io(e) => {}
                            Err(e) => {
                                io_failed = true;
                                let _ = stdout_tx.send(Err(e));
                                break;
                            }
                        }
                    }

                    if !stderr_done {
                        match channel.stderr().read(&mut err_buf) {
                            Ok(0) => {
                                stderr_done = true;
                            }
                            Ok(n) => {
                                progress = true;
                                let _ = stderr_tx.send(Ok(err_buf[..n].to_vec()));
                            }
                            Err(ref e) if is_would_block_io(e) => {}
                            Err(_) => {
                                stderr_done = true;
                            }
                        }
                    }

                    if (stdout_done && stderr_done) || (!progress && channel.eof()) {
                        // Drain any trailing buffered bytes before closing.
                        loop {
                            match channel.read(&mut out_buf) {
                                Ok(n) if n > 0 => {
                                    if stdout_tx.send(Ok(out_buf[..n].to_vec())).is_err() {
                                        io_failed = true;
                                        break;
                                    }
                                }
                                _ => break,
                            }
                        }
                        loop {
                            match channel.stderr().read(&mut err_buf) {
                                Ok(n) if n > 0 => {
                                    let _ = stderr_tx.send(Ok(err_buf[..n].to_vec()));
                                }
                                _ => break,
                            }
                        }
                        break;
                    }

                    if progress {
                        idle_spins = 0;
                    } else {
                        adaptive_pump_sleep(&mut idle_spins);
                    }
                }

                drop(stdout_tx);
                drop(stderr_tx);

                let mut clean_close = false;
                let exit_code = if pump_killed.load(Ordering::Acquire) {
                    let _ = channel.close();
                    1
                } else {
                    conn.session.set_blocking(true);
                    conn.session.set_timeout(2_000);
                    clean_close = !io_failed && channel.wait_close().is_ok();
                    channel.exit_status().unwrap_or(0)
                };
                drop(channel);
                if clean_close {
                    pump_pool.checkin(conn);
                } else {
                    drop(conn);
                }
                let _ = exit_tx.send(Ok(exit_code));
            })
            .map_err(|e| io::Error::other(format!("failed to spawn ssh2 exec pump: {e}")))?;

        let reader_cancel = Arc::clone(&killed);
        let stderr_cancel = Arc::clone(&killed);
        let killer: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            killed.store(true, Ordering::Release);
        });
        let wait_exit: Box<dyn FnOnce() -> io::Result<i32> + Send> = Box::new(move || {
            exit_rx
                .recv_timeout(Duration::from_secs(5))
                .unwrap_or(Ok(0))
        });

        Ok(ExecStreamHandle {
            stdout: Box::new(ChannelPipeReader::with_cancel(stdout_rx, reader_cancel)),
            stderr: Box::new(ChannelPipeReader::with_cancel(stderr_rx, stderr_cancel)),
            killer,
            wait_exit,
        })
    }

    fn run_exec_buffered(
        &self,
        remote_command: &str,
        max_stdout_bytes: usize,
        cancel: &AtomicBool,
    ) -> io::Result<(i32, Vec<u8>, String)> {
        if cancel.load(Ordering::Acquire) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        let (conn, mut channel) = self.pool.open_exec_channel(remote_command, cancel)?;
        conn.session.set_blocking(false);

        let deadline = Instant::now() + Duration::from_secs(30);
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut out_buf = vec![0u8; 32 * 1024];
        let mut err_buf = [0u8; 4096];
        let mut idle_spins: u32 = 0;

        loop {
            if cancel.load(Ordering::Acquire) {
                let _ = channel.close();
                return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
            }
            if Instant::now() >= deadline {
                let _ = channel.close();
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "ssh2 exec command timed out",
                ));
            }
            let mut progress = false;
            match channel.read(&mut out_buf) {
                Ok(0) => {}
                Ok(n) => {
                    progress = true;
                    let rem = max_stdout_bytes.saturating_sub(stdout.len());
                    if rem > 0 {
                        stdout.extend_from_slice(&out_buf[..n.min(rem)]);
                    }
                }
                Err(ref e) if is_would_block_io(e) => {}
                Err(e) => return Err(e),
            }
            match channel.stderr().read(&mut err_buf) {
                Ok(n) if n > 0 => {
                    progress = true;
                    let rem = EXEC_STDERR_CAP_BYTES.saturating_sub(stderr.len());
                    if rem > 0 {
                        stderr.extend_from_slice(&err_buf[..n.min(rem)]);
                    }
                }
                _ => {}
            }
            if !progress && channel.eof() {
                break;
            }
            if progress {
                idle_spins = 0;
            } else {
                adaptive_pump_sleep(&mut idle_spins);
            }
        }

        conn.session.set_blocking(true);
        conn.session.set_timeout(2_000);
        let clean_close = channel.wait_close().is_ok();
        let exit_code = channel.exit_status().unwrap_or(0);
        drop(channel);
        if clean_close {
            self.pool.checkin(conn);
        }
        let stderr_text = self.redact_stderr(&stderr);
        Ok((exit_code, stdout, stderr_text))
    }

    fn redact_stderr(&self, raw: &[u8]) -> String {
        self.pool.redact_stderr(raw)
    }
}

/// Hybrid SSH exec transport trying `primary` first and automatically falling back to `fallback`
/// if `primary` fails to connect or authenticate (caching the working path for subsequent calls).
pub struct HybridSshExecTransport {
    primary: Arc<dyn SshExecTransport>,
    fallback: Arc<dyn SshExecTransport>,
    use_fallback: AtomicBool,
}

impl HybridSshExecTransport {
    #[must_use]
    pub fn new(primary: Arc<dyn SshExecTransport>, fallback: Arc<dyn SshExecTransport>) -> Self {
        Self {
            primary,
            fallback,
            use_fallback: AtomicBool::new(false),
        }
    }
}

impl SshExecTransport for HybridSshExecTransport {
    fn spawn_exec(&self, remote_command: &str) -> io::Result<ExecStreamHandle> {
        if self.use_fallback.load(Ordering::Acquire) {
            return self.fallback.spawn_exec(remote_command);
        }
        match self.primary.spawn_exec(remote_command) {
            Ok(h) => Ok(h),
            Err(primary_err) => {
                if is_transient_ssh_banner_or_close(&primary_err.to_string()) {
                    std::thread::sleep(Duration::from_millis(450));
                }
                match self.fallback.spawn_exec(remote_command) {
                    Ok(h) => {
                        self.use_fallback.store(true, Ordering::Release);
                        Ok(h)
                    }
                    Err(fallback_err) => Err(io::Error::other(format!(
                        "{primary_err}; fallback: {fallback_err}"
                    ))),
                }
            }
        }
    }

    fn run_exec_buffered(
        &self,
        remote_command: &str,
        max_stdout_bytes: usize,
        cancel: &AtomicBool,
    ) -> io::Result<(i32, Vec<u8>, String)> {
        if self.use_fallback.load(Ordering::Acquire) {
            return self
                .fallback
                .run_exec_buffered(remote_command, max_stdout_bytes, cancel);
        }
        match self
            .primary
            .run_exec_buffered(remote_command, max_stdout_bytes, cancel)
        {
            Ok(res) => Ok(res),
            Err(primary_err) => {
                if cancel.load(Ordering::Acquire) {
                    return Err(primary_err);
                }
                if is_transient_ssh_banner_or_close(&primary_err.to_string())
                    && !sleep_cancellable(Duration::from_millis(450), cancel)
                {
                    return Err(primary_err);
                }
                match self
                    .fallback
                    .run_exec_buffered(remote_command, max_stdout_bytes, cancel)
                {
                    Ok(res) => {
                        self.use_fallback.store(true, Ordering::Release);
                        Ok(res)
                    }
                    Err(fallback_err) => Err(io::Error::other(format!(
                        "{primary_err}; fallback: {fallback_err}"
                    ))),
                }
            }
        }
    }

    fn redact_stderr(&self, raw: &[u8]) -> String {
        let pass1 = self.primary.redact_stderr(raw);
        self.fallback.redact_stderr(pass1.as_bytes())
    }
}

/// Returns `true` when OpenSSH should be tried before native `ssh2` for this SSH profile.
#[must_use]
pub fn profile_prefers_openssh(profile: &Session) -> bool {
    !profile.certificate.is_empty()
        || (profile.gssapi && profile.key.is_empty())
        || profile.options.connect_method.is_openssh()
        || profile.options.client == crate::ssh_options::Client::OpenSsh
}

/// Builds paired hybrid SSH `exec` and SFTP channel transports for `profile`.
///
/// Native `ssh2` is preferred by default (zero external process overhead; supports `.ppk`,
/// Pageant, QUASAR agent, keyboard-interactive, jump hosts, proxies, and QUASAR `known_hosts`),
/// with automatic fallback to QUASAR's OpenSSH invocation (`AskpassGuard`, projected `known_hosts`,
/// proxy args, and `SSH_AUTH_SOCK`). When [`profile_prefers_openssh`] is `true`, OpenSSH is
/// tried first with native `ssh2` fallback.
#[must_use]
pub fn build_hybrid_ssh_transports(
    profile: Session,
    password: Option<zeroize::Zeroizing<String>>,
    passphrase: Option<zeroize::Zeroizing<String>>,
    transport: crate::run_on_hosts::TransportContext,
) -> (Arc<dyn SshExecTransport>, Arc<dyn SftpChannelFactory>) {
    let prefer_openssh = profile_prefers_openssh(&profile);
    let agent_socket = transport.agent_socket.clone();
    let ssh2_pool = Arc::new(Ssh2SessionPool::new(
        profile.clone(),
        password.clone(),
        passphrase.clone(),
        transport,
    ));

    let ssh2_exec: Arc<dyn SshExecTransport> =
        Arc::new(Ssh2ExecTransport::with_pool(Arc::clone(&ssh2_pool)));
    let openssh_exec: Arc<dyn SshExecTransport> = Arc::new(
        OpenSshExecTransport::new(profile.clone(), password.clone(), passphrase.clone())
            .with_agent_socket(agent_socket.clone()),
    );

    let ssh2_sftp: Arc<dyn SftpChannelFactory> =
        Arc::new(Ssh2SftpChannelFactory::with_pool(ssh2_pool));
    let openssh_sftp: Arc<dyn SftpChannelFactory> = Arc::new(
        OpenSshSftpChannelFactory::new(profile, password, passphrase)
            .with_agent_socket(agent_socket),
    );

    if prefer_openssh {
        (
            Arc::new(HybridSshExecTransport::new(openssh_exec, ssh2_exec)),
            Arc::new(HybridSftpChannelFactory::new(openssh_sftp, ssh2_sftp)),
        )
    } else {
        (
            Arc::new(HybridSshExecTransport::new(ssh2_exec, openssh_exec)),
            Arc::new(HybridSftpChannelFactory::new(ssh2_sftp, openssh_sftp)),
        )
    }
}

/// Builds the Tier 1 GNU `find` command for `root`.
///
/// Traverses `root` with `-xdev` and, on Linux Btrfs volumes, also scans disjoint same-source
/// Btrfs subvolume mounts beneath `root` (such as `/home` when scanning `/`) while skipping
/// foreign filesystems, overmounts, and overlapping bind/top-level mounts.
#[must_use]
pub fn build_gnu_find_command(root: &str) -> String {
    let q = posix_shell_quote(root);
    let body = concat!(
        "export LC_ALL=C; R=$1; ",
        "find -H \"$1\" -xdev -printf \"%y\\0%D\\0%i\\0%n\\0%b\\0%s\\0%u\\0%p\\0\"; rc=$?; ",
        "if [ -r /proc/self/mountinfo ]; then ",
        "set -f; rn=${R%/}; [ -z \"$rn\" ] && rn=/; rmp=; rmr=; rfs=; rsrc=; ",
        "while IFS= read -r l; do ",
        "case \"$l\" in *\" - \"*) ;; *) continue ;; esac; ",
        "lf=${l%% - *}; rf=${l#* - }; ",
        "set -- $lf; mr=$4; mp=$5; set -- $rf; fs=$1; src=$2; ",
        "case \"$mp\" in *\\\\*) mp=$(printf \"%b\" \"$mp\") ;; esac; ",
        "case \"$mr\" in *\\\\*) mr=$(printf \"%b\" \"$mr\") ;; esac; ",
        "case \"$mp\" in /) ok=1 ;; *) case \"$rn\" in \"$mp\"|\"$mp\"/*) ok=1 ;; *) ok=0 ;; esac ;; esac; ",
        "if [ \"$ok\" = 1 ] && [ \"${#mp}\" -ge \"${#rmp}\" ]; then rmp=$mp; rmr=$mr; rfs=$fs; rsrc=$src; fi; ",
        "done < /proc/self/mountinfo; ",
        "if [ \"$rfs\" = btrfs ]; then ",
        "if [ \"$rmp\" = / ]; then tl=${rn#/}; else tl=${rn#\"$rmp\"}; tl=${tl#/}; fi; ",
        "if [ -z \"$tl\" ]; then ri=$rmr; elif [ \"$rmr\" = / ]; then ri=\"/$tl\"; else ri=\"$rmr/$tl\"; fi; ",
        "seen=\"$ri\"; ",
        "while IFS= read -r l; do ",
        "case \"$l\" in *\" - \"*) ;; *) continue ;; esac; ",
        "lf=${l%% - *}; rf=${l#* - }; ",
        "set -- $lf; mr=$4; mp=$5; set -- $rf; fs=$1; src=$2; ",
        "[ \"$fs\" = btrfs ] && [ \"$src\" = \"$rsrc\" ] || continue; ",
        "case \"$mp\" in *\\\\*) mp=$(printf \"%b\" \"$mp\") ;; esac; ",
        "case \"$mr\" in *\\\\*) mr=$(printf \"%b\" \"$mr\") ;; esac; ",
        "[ \"$mp\" = \"$rn\" ] && continue; ",
        "case \"$rn\" in /) case \"$mp\" in /*) ;; *) continue ;; esac ;; *) case \"$mp\" in \"$rn\"/*) ;; *) continue ;; esac ;; esac; ",
        "if command -v stat >/dev/null 2>&1; then [ \"$(stat -f -c %T \"$mp\" 2>/dev/null)\" = btrfs ] || continue; fi; ",
        "ov=0; OLDIFS=$IFS; IFS=\"\n\"; ",
        "for s in $seen; do ",
        "if [ \"$s\" = \"$mr\" ] || [ \"$s\" = / ] || [ \"$mr\" = / ]; then ov=1; break; fi; ",
        "case \"$mr\" in \"$s\"/*) ov=1; break ;; esac; ",
        "case \"$s\" in \"$mr\"/*) ov=1; break ;; esac; ",
        "done; IFS=$OLDIFS; ",
        "[ \"$ov\" = 1 ] && continue; ",
        "seen=\"$seen\n$mr\"; ",
        "find -H \"$mp\" -xdev -printf \"%y\\0%D\\0%i\\0%n\\0%b\\0%s\\0%u\\0%p\\0\"; ",
        "done < /proc/self/mountinfo; ",
        "fi; fi; exit \"$rc\""
    );
    format!("sh -c '{body}' _ {q}")
}

/// Builds the Tier 2a inline read-only `python3` `os.scandir` command emitting the exact same
/// 8-field NUL-delimited record format as Tier 1 GNU `find` (`follow_symlinks=False`, same
/// filesystem including disjoint same-pool Linux Btrfs subvolumes).
#[must_use]
pub fn build_python3_scandir_command(root: &str) -> String {
    let q = posix_shell_quote(root);
    // Single-quoted Python script emitting: type\0dev\0ino\0nlink\0blocks\0size\0owner\0path\0
    // Strictly read-only, follows symlinked root once via os.stat(root) while never following child symlinks,
    // stays on root filesystem (including disjoint Btrfs subvolumes on the same pool), and reports permission errors to stderr.
    let script = concat!(
        "import os,sys,stat,pwd,re\n",
        "root=sys.argv[1]\n",
        "w=sys.stdout.buffer.write\n",
        "uc={}\n",
        "def owner(u):\n",
        " r=uc.get(u)\n",
        " if r is None:\n",
        "  try: r=pwd.getpwuid(u).pw_name\n",
        "  except Exception: r=str(u)\n",
        "  uc[u]=r\n",
        " return r\n",
        "def norm(p):\n",
        " t=p.rstrip('/')\n",
        " return '/' if (not t and p.startswith('/')) else t\n",
        "def sub(a,b):\n",
        " return a!=b and (b.startswith('/') if a=='/' else b.startswith(a+'/'))\n",
        "def ov(a,b):\n",
        " return a==b or sub(a,b) or sub(b,a)\n",
        "def ue(s):\n",
        " return os.fsdecode(re.sub(rb'\\\\([0-7]{3})',lambda m:bytes([int(m.group(1),8)]),s.encode('utf-8','surrogateescape')))\n",
        "rs=os.stat(root)\n",
        "rdev=rs.st_dev\n",
        "sroot=norm(root)\n",
        "croot=norm(os.path.realpath(root))\n",
        "btrfs=False;amp=set();bmp=set();adev=set();rfsid=0\n",
        "try:\n",
        " act={}\n",
        " with open('/proc/self/mountinfo','r',encoding='utf-8',errors='surrogateescape') as f:\n",
        "  for ln in f:\n",
        "   if ' - ' not in ln: continue\n",
        "   lf,rf=ln.split(' - ',1);lp=lf.split();rp=rf.split()\n",
        "   if len(lp)<5 or len(rp)<2: continue\n",
        "   act[norm(ue(lp[4]))]=(norm(ue(lp[3])),rp[0],ue(rp[1]))\n",
        " rm=None\n",
        " for mp,info in act.items():\n",
        "  if mp=='/' or croot==mp or croot.startswith(mp+'/'):\n",
        "   if rm is None or len(mp)>=len(rm[0]): rm=(mp,info)\n",
        " if rm and rm[1][1].lower()=='btrfs':\n",
        "  btrfs=True;rmp,(rmr,_,rsrc)=rm\n",
        "  tl=croot[1:] if rmp=='/' else croot[len(rmp):].lstrip('/')\n",
        "  ri=rmr if not tl else ('/'+tl if rmr=='/' else rmr+'/'+tl)\n",
        "  cands=[];subs=[]\n",
        "  for mp,(mr,fs,src) in act.items():\n",
        "   if sub(croot,mp):\n",
        "    subs.append(mp)\n",
        "    if fs.lower()=='btrfs' and src==rsrc: cands.append((mp,mr))\n",
        "  cands.sort(key=lambda x:(len(x[0]),x[0]))\n",
        "  cov=[ri]\n",
        "  for mp,mr in cands:\n",
        "   if any(ov(x,mr) for x in cov): continue\n",
        "   cov.append(mr);amp.add(mp)\n",
        "   try: adev.add(os.stat(mp).st_dev)\n",
        "   except OSError: pass\n",
        "  bmp={mp for mp in subs if mp not in amp}\n",
        "  try: rfsid=os.statvfs(croot).f_fsid\n",
        "  except OSError: rfsid=0\n",
        "except OSError: pass\n",
        "def same_fs(p,dev):\n",
        " if dev==rdev: return True\n",
        " if not btrfs: return False\n",
        " lp=norm(p)\n",
        " if croot!=sroot:\n",
        "  if lp==sroot: lp=croot\n",
        "  elif lp.startswith(sroot+'/'): lp=croot.rstrip('/')+lp[len(sroot):]\n",
        " if lp in bmp: return False\n",
        " if lp in amp or dev in adev: return True\n",
        " if rfsid:\n",
        "  try:\n",
        "   if os.statvfs(p).f_fsid==rfsid:\n",
        "    adev.add(dev)\n",
        "    return True\n",
        "  except OSError: pass\n",
        " return False\n",
        "stk=[root]\n",
        "while stk:\n",
        " d=stk.pop()\n",
        " try:\n",
        "  with os.scandir(d) as it:\n",
        "   for e in it:\n",
        "    try:\n",
        "     st=e.stat(follow_symlinks=False)\n",
        "    except OSError as ex:\n",
        "     sys.stderr.write(f'Permission denied: {e.path}: {ex}\\n')\n",
        "     continue\n",
        "    m=st.st_mode\n",
        "    if stat.S_ISLNK(m): k='l'\n",
        "    elif stat.S_ISDIR(m): k='d'\n",
        "    elif stat.S_ISREG(m): k='f'\n",
        "    else: k='o'\n",
        "    blk=getattr(st,'st_blocks',(st.st_size+511)//512)\n",
        "    w(f'{k}\\0{st.st_dev}\\0{st.st_ino}\\0{st.st_nlink}\\0{blk}\\0{st.st_size}\\0{owner(st.st_uid)}\\0{e.path}\\0'.encode('utf-8','surrogateescape'))\n",
        "    if k=='d' and same_fs(e.path,st.st_dev): stk.append(e.path)\n",
        " except OSError as ex:\n",
        "  sys.stderr.write(f'Permission denied: {d}: {ex}\\n')\n"
    );
    let sq = posix_shell_quote(script);
    format!("sh -c 'export LC_ALL=C; exec python3 -c \"$1\" \"$2\"' _ {sq} {q}")
}

/// Builds the Tier 2b POSIX fallback command (`find -H -xdev` + `ls -ldn`) for BSD/macOS/BusyBox.
#[must_use]
pub fn build_posix_find_du_command(root: &str) -> String {
    let q = posix_shell_quote(root);
    format!("sh -c 'export LC_ALL=C; exec find -H \"$1\" -xdev -exec ls -ldn -- {{}} +' _ {q}")
}

/// Builds a lightweight one-shot probe command to detect remote scan tier, resolved root, and volume capacity.
#[must_use]
pub fn build_probe_command(root: &str) -> String {
    let trimmed = root.trim();
    let (setup, argument) = match classify_home_alias(trimmed) {
        Ok(Some(sub)) if sub.is_empty() => (
            r#"TARGET=${HOME:-/}; if [ ! -d "$TARGET" ]; then TARGET=/; fi;"#,
            String::new(),
        ),
        Ok(Some(sub)) => (
            r#"BASE=${HOME:-/}; BASE=${BASE%/}; TARGET="${BASE}/$1";"#,
            format!(" _ {}", posix_shell_quote(&sub)),
        ),
        _ => ("TARGET=$1;", format!(" _ {}", posix_shell_quote(trimmed))),
    };
    let probe = r#"printf "ROOT=%s\n" "$TARGET"; if find /dev/null -maxdepth 0 -printf "" >/dev/null 2>&1; then echo TIER=GNU_FIND; elif command -v python3 >/dev/null 2>&1; then echo TIER=PYTHON3; elif command -v find >/dev/null 2>&1; then echo TIER=POSIX; else echo TIER=NONE; fi; if gzip -1c </dev/null >/dev/null 2>&1; then echo GZIP=1; fi; id -u 2>/dev/null | sed "s/^/UID=/"; df -Pk -- "$TARGET" 2>/dev/null | tail -n 1 | sed "s/^/DF=/""#;
    format!("sh -c 'export LC_ALL=C; {setup} {probe}'{argument}")
}

fn compressed_scan_command(command: &str) -> String {
    let wrapper = r#"exec 4>&1; rc=$( { { "$@"; printf "%d" "$?" >&3; } | gzip -1c >&4; } 3>&1 ) || exit 125; exit "${rc:-125}""#;
    format!("sh -c '{wrapper}' _ {command}")
}

/// Result of probing a remote SSH host's scan capabilities.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshProbeResult {
    pub gzip: bool,
    pub tier: SshScanTier,
    pub is_admin: bool,
    pub volume_stats: Option<VolumeStats>,
    pub resolved_root: Option<String>,
}

/// Parses stdout from [`build_probe_command`] into [`SshProbeResult`].
#[must_use]
pub fn parse_ssh_probe_output(stdout: &str) -> SshProbeResult {
    let mut tier = SshScanTier::PipelinedSftp;
    let mut is_admin = false;
    let mut volume_stats = None;
    let mut resolved_root = None;

    for line in stdout.lines().map(str::trim) {
        if let Some(val) = line.strip_prefix("ROOT=") {
            if !val.trim().is_empty() {
                resolved_root = Some(val.trim().to_string());
            }
        } else if let Some(val) = line.strip_prefix("TIER=") {
            tier = match val {
                "GNU_FIND" => SshScanTier::GnuFind,
                "PYTHON3" => SshScanTier::Python3Scandir,
                "POSIX" => SshScanTier::PosixFindDu,
                _ => SshScanTier::PipelinedSftp,
            };
        } else if let Some(val) = line.strip_prefix("UID=") {
            is_admin = val.trim() == "0";
        } else if let Some(df_line) = line.strip_prefix("DF=") {
            volume_stats = parse_df_pk_line(df_line);
        }
    }

    SshProbeResult {
        gzip: stdout.lines().any(|line| line.trim() == "GZIP=1"),
        tier,
        is_admin,
        volume_stats,
        resolved_root,
    }
}

/// Parses a POSIX `df -Pk` data row (`Filesystem 1024-blocks Used Available Capacity Mounted`).
#[must_use]
pub fn parse_df_pk_line(line: &str) -> Option<VolumeStats> {
    let cols: Vec<&str> = line.split_whitespace().collect();
    // Columns from right or standard 6-col layout: [fs, total_k, used_k, avail_k, pct, mount...]
    if cols.len() < 5 {
        return None;
    }
    // Locate the first run of 3 numeric columns (handles filesystems with spaces/wraps).
    for i in 0..cols.len().saturating_sub(2) {
        if let (Ok(total_k), Ok(used_k), Ok(avail_k)) = (
            cols[i].parse::<u64>(),
            cols[i + 1].parse::<u64>(),
            cols[i + 2].parse::<u64>(),
        ) {
            return Some(VolumeStats {
                total_bytes: total_k.saturating_mul(1024),
                used_bytes: used_k.saturating_mul(1024),
                free_bytes: avail_k.saturating_mul(1024),
                purgeable_bytes: 0,
                other_volumes_bytes: 0,
            });
        }
    }
    None
}

/// Incremental chunked parser for the 8-field NUL-delimited stream emitted by Tier 1 GNU `find`
/// and Tier 2a `python3 os.scandir`:
/// `%y\0%D\0%i\0%n\0%b\0%s\0%u\0%p\0`
pub struct GnuFindStreamParser {
    root: String,
    partial: Vec<u8>,
    fields: Vec<Vec<u8>>,
}

impl GnuFindStreamParser {
    #[must_use]
    pub fn new(root: impl Into<String>) -> Self {
        Self {
            root: root.into(),
            partial: Vec::with_capacity(256),
            fields: Vec::with_capacity(8),
        }
    }

    /// Feeds raw stdout bytes and emits every complete [`StreamScanEntry`] into `out`.
    pub fn feed(&mut self, chunk: &[u8], out: &mut Vec<StreamScanEntry>) {
        for &byte in chunk {
            if byte == 0 {
                let field = std::mem::take(&mut self.partial);
                self.fields.push(field);
                if self.fields.len() == 8 {
                    if let Some(entry) = self.build_entry() {
                        out.push(entry);
                    }
                    self.fields.clear();
                }
            } else {
                self.partial.push(byte);
            }
        }
    }

    fn build_entry(&self) -> Option<StreamScanEntry> {
        let kind = std::str::from_utf8(&self.fields[0]).ok()?.trim();
        let dev: u64 = std::str::from_utf8(&self.fields[1]).ok()?.trim().parse().unwrap_or(0);
        let ino: u128 = std::str::from_utf8(&self.fields[2]).ok()?.trim().parse().unwrap_or(0);
        let nlink: u32 = std::str::from_utf8(&self.fields[3]).ok()?.trim().parse().unwrap_or(1);
        let blocks: u64 = std::str::from_utf8(&self.fields[4]).ok()?.trim().parse().unwrap_or(0);
        let logical: u64 = std::str::from_utf8(&self.fields[5]).ok()?.trim().parse().unwrap_or(0);
        let owner_str = String::from_utf8_lossy(&self.fields[6]).trim().to_string();
        let full_path = String::from_utf8_lossy(&self.fields[7]).into_owned();

        let relative_path = strip_root_prefix(&self.root, &full_path)?;
        let is_dir = kind == "d";
        let is_symlink = kind == "l";
        let allocated = if is_dir || is_symlink {
            0
        } else {
            blocks.saturating_mul(512)
        };
        let logical_bytes = if is_dir { 0 } else { logical };
        let file_id = if !is_dir && !is_symlink && ino != 0 {
            Some(FileIdentity::new(dev, ino))
        } else {
            None
        };

        Some(StreamScanEntry {
            relative_path,
            is_dir,
            is_symlink,
            is_cloud_only: false,
            is_restricted: false,
            allocated_bytes: allocated,
            logical_bytes,
            file_id,
            nlink: if is_dir { 1 } else { nlink.max(1) },
            owner: (!owner_str.is_empty()).then_some(owner_str),
        })
    }
}

/// Parses Tier 2b POSIX `ls -ldn` lines into [`StreamScanEntry`] records.
pub fn parse_posix_ls_line(root: &str, line: &str) -> Option<StreamScanEntry> {
    let trimmed = line.trim_end_matches(['\r', '\n']);
    let bytes = trimmed.as_bytes();
    if bytes.len() < 12 {
        return None;
    }
    let kind = bytes[0];
    if !matches!(kind, b'-' | b'd' | b'l') {
        return None;
    }
    // Format: perms links uid gid size mon day time_or_year path...
    // Track exact byte offsets of the 8 whitespace-separated columns so identical tokens
    // in earlier columns (e.g. uid/size == year) never corrupt the extracted path.
    let mut cursor = 0usize;
    let mut tokens: [(&str, usize); 8] = [("", 0); 8];
    for slot in &mut tokens {
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if cursor >= bytes.len() {
            return None;
        }
        let start = cursor;
        while cursor < bytes.len() && !bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        *slot = (&trimmed[start..cursor], cursor);
    }
    let uid = tokens[2].0;
    let size: u64 = tokens[4].0.parse().ok()?;
    let after_anchor = &trimmed[tokens[7].1..];
    let raw_path = after_anchor.trim_start();
    if raw_path.is_empty() {
        return None;
    }
    let actual_path = if kind == b'l' {
        raw_path.split(" -> ").next().unwrap_or(raw_path)
    } else {
        raw_path
    };
    let relative_path = strip_root_prefix(root, actual_path)?;
    let is_dir = kind == b'd';
    let is_symlink = kind == b'l';
    Some(StreamScanEntry {
        relative_path,
        is_dir,
        is_symlink,
        is_cloud_only: false,
        is_restricted: false,
        allocated_bytes: if is_dir || is_symlink { 0 } else { size },
        logical_bytes: if is_dir { 0 } else { size },
        file_id: None,
        nlink: 1,
        owner: (!uid.is_empty()).then(|| uid.to_string()),
    })
}

/// Extracts restricted/access-denied paths reported on `find`/`python3` stderr.
fn extract_restricted_path_from_stderr(line: &str) -> Option<PathBuf> {
    let lower = line.to_ascii_lowercase();
    if !(lower.contains("permission denied")
        || lower.contains("operation not permitted")
        || lower.contains("access denied"))
    {
        return None;
    }
    // GNU find: `find: ‘/var/secret’: Permission denied` or `find: '/var/secret': Permission denied`
    // Python3: `Permission denied: /var/secret: ...`
    for quote in ['\'', '‘', '"'] {
        if let Some(start) = line.find(quote) {
            let rest = &line[start + quote.len_utf8()..];
            let close = if quote == '‘' { '’' } else { quote };
            if let Some(end) = rest.find(close) {
                let candidate = rest[..end].trim();
                if !candidate.is_empty() {
                    return Some(PathBuf::from(candidate));
                }
            }
        }
    }
    if let Some(after) = line.split_once("Permission denied:") {
        let candidate = after.1.trim().split(':').next().unwrap_or("").trim();
        if !candidate.is_empty() {
            return Some(PathBuf::from(candidate));
        }
    }
    Some(PathBuf::from(line.trim()))
}

/// Three-tier adaptive streaming SSH [`ScanDriver`]:
/// Tier 1 (GNU `find`) -> Tier 2 (`python3 os.scandir` / POSIX `find`) -> Tier 3 (Pipelined SFTP).
pub struct SshScanDriver {
    exec: Option<Arc<dyn SshExecTransport>>,
    sftp_fallback: Option<Arc<SftpScanDriver>>,
    start_timeout: Duration,
    stall_timeout: Duration,
    cached_probe: Mutex<Option<(String, SshProbeResult)>>,
    last_resolved_root: Mutex<Option<String>>,
}

impl SshScanDriver {
    pub(super) fn for_scan(
        exec: Option<Arc<dyn SshExecTransport>>,
        factory: Arc<dyn SftpChannelFactory>,
        live: Option<&live_scan::Client>,
    ) -> Self {
        let exec = match (live, exec) {
            (Some(client), Some(redactor)) => Some(Arc::new(LiveExec {
                client: client.clone(),
                redactor,
            }) as Arc<dyn SshExecTransport>),
            (_, exec) => exec,
        };
        Self::new(exec, Some(Arc::new(SftpScanDriver::for_scan(factory, live))))
    }

    #[must_use]
    pub fn new(
        exec: Option<Arc<dyn SshExecTransport>>,
        sftp_fallback: Option<Arc<SftpScanDriver>>,
    ) -> Self {
        Self {
            exec,
            sftp_fallback,
            start_timeout: EXEC_START_TIMEOUT,
            stall_timeout: EXEC_STALL_TIMEOUT,
            cached_probe: Mutex::new(None),
            last_resolved_root: Mutex::new(None),
        }
    }

    #[must_use]
    pub fn with_timeouts(mut self, start_timeout: Duration, stall_timeout: Duration) -> Self {
        self.start_timeout = start_timeout;
        self.stall_timeout = stall_timeout;
        self
    }

    /// Returns the last canonical remote root resolved during probe or scan (e.g. `"/home/ops"`).
    #[must_use]
    pub fn resolved_root(&self) -> Option<String> {
        self.last_resolved_root
            .lock()
            .ok()
            .and_then(|g| g.clone())
    }

    fn record_resolved_root(&self, root: &str) {
        if let Ok(mut g) = self.last_resolved_root.lock() {
            *g = Some(root.to_string());
        }
    }

    fn run_probe_cancellable(
        exec: &dyn SshExecTransport,
        raw_root: &str,
        cancel: &CancellationToken,
    ) -> Result<SshProbeResult, String> {
        let cancel_flag = Arc::new(AtomicBool::new(cancel.is_stopping()));
        let stop_watcher = Arc::new(AtomicBool::new(false));
        let watch_flag = Arc::clone(&cancel_flag);
        let watch_done = Arc::clone(&stop_watcher);
        let watch_token = cancel.clone();
        let watcher = std::thread::spawn(move || {
            while !watch_done.load(Ordering::Acquire) {
                if watch_token.is_stopping() {
                    watch_flag.store(true, Ordering::Release);
                    break;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        });

        let probe_res =
            exec.run_exec_buffered(&build_probe_command(raw_root), 16 * 1024, &cancel_flag);
        stop_watcher.store(true, Ordering::Release);
        let _ = watcher.join();

        match probe_res {
            Ok((0, stdout, _)) => Ok(parse_ssh_probe_output(&String::from_utf8_lossy(&stdout))),
            Ok((code, stdout, stderr)) => {
                let parsed = parse_ssh_probe_output(&String::from_utf8_lossy(&stdout));
                if parsed.tier != SshScanTier::PipelinedSftp || parsed.resolved_root.is_some() {
                    Ok(parsed)
                } else {
                    let detail = stderr.trim();
                    Err(if detail.is_empty() {
                        format!("SSH probe exited with code {code}")
                    } else {
                        format!("SSH probe exited with code {code}: {detail}")
                    })
                }
            }
            Err(err) => Err(format!("SSH exec probe failed: {err}")),
        }
    }

    /// Pre-resolves home aliases (`~`, `.`, `/~`, `~/sub`, `/~/sub`) before `run_scan_driver`
    /// starts so `ScanTree::new` receives the real canonical remote root without an extra round-trip.
    pub fn resolve_root_if_home_alias(
        &self,
        root: &Path,
        cancel: &CancellationToken,
    ) -> Option<String> {
        let raw_root = root.to_string_lossy().into_owned();
        let trimmed_raw = raw_root.trim();
        if !matches!(classify_home_alias(trimmed_raw), Ok(Some(_))) || cancel.is_stopping() {
            return None;
        }
        if let Some(exec) = &self.exec {
            if let Ok(probe) = Self::run_probe_cancellable(exec.as_ref(), trimmed_raw, cancel) {
                if let Some(ref resolved) = probe.resolved_root {
                    if let Ok(norm) = normalize_posix_path(resolved) {
                        if probe.tier != SshScanTier::PipelinedSftp {
                            if let Ok(mut cache) = self.cached_probe.lock() {
                                *cache = Some((norm.clone(), probe));
                            }
                        }
                        self.record_resolved_root(&norm);
                        return Some(norm);
                    }
                }
            }
        }
        if let Some(sftp) = &self.sftp_fallback {
            if let Some(norm) = sftp.resolve_root_if_home_alias(root, cancel) {
                self.record_resolved_root(&norm);
                return Some(norm);
            }
        }
        None
    }

    fn run_exec_stream(
        &self,
        exec: &dyn SshExecTransport,
        tier: SshScanTier,
        root_str: &str,
        probe: &SshProbeResult,
        delivered: &mut bool,
        cancel: &CancellationToken,
        sink: &mut dyn ScanSink,
    ) -> Result<(), ScanError> {
        let cmd = match tier {
            SshScanTier::GnuFind => build_gnu_find_command(root_str),
            SshScanTier::Python3Scandir => build_python3_scandir_command(root_str),
            SshScanTier::PosixFindDu => build_posix_find_du_command(root_str),
            SshScanTier::PipelinedSftp => unreachable!(),
        };

        sink.set_metadata(StreamScanMetadata {
            protocol_mode: tier.badge().to_string(),
            volume_stats: probe.volume_stats,
            is_admin: probe.is_admin,
            logical_size_only: matches!(tier, SshScanTier::PosixFindDu),
        });
        sink.report_current_path(root_str);

        let compressed = probe.gzip;
        let cmd = if compressed { compressed_scan_command(&cmd) } else { cmd };
        let handle = exec.spawn_exec(&cmd).map_err(|e| ScanError::Io {
            path: PathBuf::from(root_str),
            message: format!("failed to start SSH exec scan: {e}"),
        })?;

        let killer = Arc::clone(&handle.killer);

        // Parallel bounded stderr drain thread so stderr never deadlocks stdout pipe.
        let stderr_lines: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let stderr_sink = Arc::clone(&stderr_lines);
        let mut stderr_reader = handle.stderr;
        let stderr_thread = std::thread::spawn(move || {
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                match stderr_reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if raw.len() < EXEC_STDERR_CAP_BYTES {
                            let take = (EXEC_STDERR_CAP_BYTES - raw.len()).min(n);
                            raw.extend_from_slice(&buf[..take]);
                        }
                    }
                }
            }
            let text = String::from_utf8_lossy(&raw);
            if let Ok(mut guard) = stderr_sink.lock() {
                for line in text.lines() {
                    if !line.trim().is_empty() {
                        guard.push(line.to_string());
                    }
                }
            }
        });

        // Dedicated stdout chunk reader feeding a bounded channel so the main loop can enforce
        // the 30s start / 15s stall watchdog and cooperative cancel/partial-stop cleanly.
        let (tx, rx) = mpsc::sync_channel::<io::Result<Vec<u8>>>(16);
        let stdout_thread = std::thread::spawn(move || {
            let mut stdout_reader: Box<dyn Read + Send> = if compressed {
                Box::new(flate2::read::MultiGzDecoder::new(handle.stdout))
            } else {
                handle.stdout
            };
            let mut buf = vec![0u8; EXEC_STDOUT_CHUNK_BYTES];
            loop {
                match stdout_reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if tx.send(Ok(buf[..n].to_vec())).is_err() {
                            break;
                        }
                    }
                    Err(err) => {
                        let _ = tx.send(Err(err));
                        break;
                    }
                }
            }
        });

        let started_at = Instant::now();
        let mut last_activity = started_at;
        let mut received_any = false;
        let mut nul_parser = GnuFindStreamParser::new(root_str.to_string());
        let mut posix_tail = String::new();
        let mut batch = Vec::with_capacity(256);
        let mut stream_err: Option<ScanError> = None;

        loop {
            if cancel.is_stopping() || sink.is_stopping() {
                killer();
                stream_err = Some(ScanError::Cancelled);
                break;
            }

            let timeout_budget = if !received_any {
                self.start_timeout
                    .saturating_sub(started_at.elapsed())
            } else {
                self.stall_timeout
                    .saturating_sub(last_activity.elapsed())
            };
            if timeout_budget.is_zero() {
                killer();
                stream_err = Some(ScanError::Io {
                    path: PathBuf::from(root_str),
                    message: format!(
                        "SSH exec scan stalled (no output within {}s)",
                        if received_any {
                            self.stall_timeout.as_secs()
                        } else {
                            self.start_timeout.as_secs()
                        }
                    ),
                });
                break;
            }

            let wait_slice = timeout_budget.min(Duration::from_millis(50));
            match rx.recv_timeout(wait_slice) {
                Ok(Ok(chunk)) => {
                    received_any = true;
                    last_activity = Instant::now();
                    batch.clear();
                    match tier {
                        SshScanTier::GnuFind | SshScanTier::Python3Scandir => {
                            nul_parser.feed(&chunk, &mut batch);
                        }
                        SshScanTier::PosixFindDu => {
                            posix_tail.push_str(&String::from_utf8_lossy(&chunk));
                            while let Some(nl) = posix_tail.find('\n') {
                                let line: String = posix_tail.drain(..=nl).collect();
                                if let Some(entry) = parse_posix_ls_line(root_str, &line) {
                                    batch.push(entry);
                                }
                            }
                        }
                        SshScanTier::PipelinedSftp => unreachable!(),
                    }
                    if nul_parser.partial.len() > 1024 * 1024 || posix_tail.len() > 1024 * 1024 {
                        killer();
                        stream_err = Some(ScanError::Io {
                            path: PathBuf::from(root_str),
                            message: io::ErrorKind::InvalidData.to_string(),
                        });
                        break;
                    }
                    if !batch.is_empty() {
                        *delivered = true;
                        if let Err(err) = sink.push_batch(&batch) {
                            killer();
                            stream_err = Some(err);
                            break;
                        }
                    }
                }
                Ok(Err(io_err)) => {
                    killer();
                    stream_err = Some(ScanError::Io {
                        path: PathBuf::from(root_str),
                        message: io_err.to_string(),
                    });
                    break;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }

        drop(rx);
        if let Some(err) = stream_err {
            // Reap pipes and child process off the scan path so cancel/stall returns
            // immediately even if an OS grandchild inherited stderr or a socket is dead.
            let wait_exit = handle.wait_exit;
            let _ = std::thread::Builder::new()
                .name("troy-ssh-exec-reap".into())
                .spawn(move || {
                    let _ = stdout_thread.join();
                    let _ = stderr_thread.join();
                    let _ = wait_exit();
                });
            if let Ok(lines) = stderr_lines.lock() {
                for line in lines.iter() {
                    if let Some(restricted_path) = extract_restricted_path_from_stderr(line) {
                        sink.report_access_denied(restricted_path);
                    }
                }
            }
            return Err(err);
        }

        let _ = stdout_thread.join();
        let _ = stderr_thread.join();
        let exit_code = (handle.wait_exit)().map_err(|err| ScanError::Io {
            path: PathBuf::from(root_str),
            message: err.to_string(),
        })?;

        if !nul_parser.partial.is_empty() || !nul_parser.fields.is_empty() {
            return Err(ScanError::Io {
                path: PathBuf::from(root_str),
                message: io::ErrorKind::UnexpectedEof.to_string(),
            });
        }

        if tier == SshScanTier::PosixFindDu && !posix_tail.trim().is_empty() {
            if let Some(entry) = parse_posix_ls_line(root_str, &posix_tail) {
                *delivered = true;
                if let Err(err) = sink.push_entry(entry) {
                    stream_err = Some(err);
                }
            }
        }

        // Report every restricted/permission-denied path collected from stderr.
        if let Ok(lines) = stderr_lines.lock() {
            for line in lines.iter() {
                if let Some(restricted_path) = extract_restricted_path_from_stderr(line) {
                    sink.report_access_denied(restricted_path);
                }
            }
        }

        if let Some(err) = stream_err {
            return Err(err);
        }

        if exit_code != 0 && !(exit_code == 1 && received_any) {
            let raw_detail = stderr_lines
                .lock()
                .ok()
                .map(|v| v.join("; "))
                .unwrap_or_default();
            let detail = exec.redact_stderr(raw_detail.as_bytes());
            let message = if detail.is_empty() {
                format!("SSH exec scan exited with code {exit_code}")
            } else {
                format!("SSH exec scan exited with code {exit_code}: {detail}")
            };
            return Err(ScanError::Io {
                path: PathBuf::from(root_str),
                message,
            });
        }

        Ok(())
    }
}

impl ScanDriver for SshScanDriver {
    fn driver_name(&self) -> &str {
        "SSH-exec"
    }

    fn scan_stream(
        &self,
        root: &Path,
        cancel: &CancellationToken,
        sink: &mut dyn ScanSink,
    ) -> Result<(), ScanError> {
        let raw_root = root.to_string_lossy().into_owned();
        let trimmed_raw = raw_root.trim();
        let home_alias = classify_home_alias(trimmed_raw).map_err(|_| ScanError::InvalidPath {
            path: root.to_path_buf(),
        })?;
        let is_home_alias = home_alias.is_some();
        let mut root_str = if is_home_alias {
            trimmed_raw.to_string()
        } else {
            normalize_posix_path(trimmed_raw).map_err(|_| ScanError::InvalidPath {
                path: root.to_path_buf(),
            })?
        };
        let mut resolved_from_probe = false;
        let mut exec_failure: Option<String> = None;

        // Immediately surface the initial path so Troy's status/radar updates without waiting
        // for the first probe or directory round-trip.
        sink.report_current_path(if root_str.is_empty() { "/" } else { &root_str });

        if let Some(exec) = &self.exec {
            if cancel.is_stopping() {
                return Err(ScanError::Cancelled);
            }
            let cached = if !is_home_alias {
                self.cached_probe
                    .lock()
                    .ok()
                    .and_then(|mut g| g.take())
                    .filter(|(cached_root, _)| cached_root == &root_str)
                    .map(|(_, p)| p)
            } else {
                None
            };

            let probe = if let Some(cached_probe) = cached {
                resolved_from_probe = true;
                cached_probe
            } else {
                let res = Self::run_probe_cancellable(exec.as_ref(), &root_str, cancel);
                if cancel.is_stopping() {
                    return Err(ScanError::Cancelled);
                }
                match res {
                    Ok(p) => p,
                    Err(msg) => {
                        exec_failure = Some(msg);
                        SshProbeResult {
                            gzip: false,
                            tier: SshScanTier::PipelinedSftp,
                            is_admin: false,
                            volume_stats: None,
                            resolved_root: None,
                        }
                    }
                }
            };

            if let Some(ref resolved) = probe.resolved_root {
                if let Ok(norm) = normalize_posix_path(resolved) {
                    root_str = norm;
                    resolved_from_probe = true;
                }
            } else if is_home_alias && !resolved_from_probe {
                root_str = "/".to_string();
            }

            if !is_home_alias || resolved_from_probe {
                self.record_resolved_root(&root_str);
            }

            if probe.tier != SshScanTier::PipelinedSftp {
                let mut delivered = false;
                let mut run = |probe: &SshProbeResult, delivered: &mut bool| {
                    self.run_exec_stream(exec.as_ref(), probe.tier, &root_str, probe, delivered, cancel, sink)
                };
                let mut result = run(&probe, &mut delivered);
                if probe.gzip && !delivered && !cancel.is_stopping()
                    && matches!(&result, Err(ScanError::Io { .. }))
                {
                    let plain = SshProbeResult { gzip: false, ..probe };
                    result = run(&plain, &mut delivered);
                }
                match result {
                    Ok(()) => return Ok(()),
                    Err(ScanError::Cancelled) => return Err(ScanError::Cancelled),
                    Err(err) if !delivered && self.sftp_fallback.is_some() => {
                        exec_failure = Some(err.to_string());
                        // Fall through to Tier 3 pipelined SFTP fallback.
                    }
                    Err(err) => return Err(err),
                }
            }
        }

        if let Some(sftp) = &self.sftp_fallback {
            let sftp_root = if is_home_alias && !resolved_from_probe {
                Path::new(if trimmed_raw.is_empty() {
                    "."
                } else {
                    trimmed_raw
                })
            } else if root_str.is_empty() {
                Path::new(".")
            } else {
                Path::new(&root_str)
            };
            let res = sftp.scan_stream(sftp_root, cancel, sink);
            if let Some(resolved) = sftp.resolved_root() {
                self.record_resolved_root(&resolved);
            }
            return res.map_err(|sftp_err| {
                if let (ScanError::Io { path, message }, Some(exec_msg)) = (&sftp_err, &exec_failure)
                {
                    ScanError::Io {
                        path: path.clone(),
                        message: format!("{exec_msg}; SFTP fallback failed: {message}"),
                    }
                } else {
                    sftp_err
                }
            });
        }

        Err(ScanError::Io {
            path: PathBuf::from(if root_str.is_empty() { "/" } else { &root_str }),
            message: exec_failure.unwrap_or_else(|| {
                "SSH exec unavailable and no SFTP fallback configured".to_string()
            }),
        })
    }
}

// ---------------------------------------------------------------------------
// Binary SFTP v3 Pipelined Wire Channel (reusable for real SSH pipes & mocks)
// ---------------------------------------------------------------------------

struct WireOut {
    buf: Vec<u8>,
}

impl WireOut {
    fn new() -> Self {
        Self {
            buf: Vec::with_capacity(64),
        }
    }
    fn u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }
    fn bytes(&mut self, b: &[u8]) {
        self.u32(b.len() as u32);
        self.buf.extend_from_slice(b);
    }
    fn str(&mut self, s: &str) {
        self.bytes(s.as_bytes());
    }
    fn attrs(&mut self, a: &FileAttrs) {
        let mut flags = 0u32;
        if a.size.is_some() {
            flags |= SSH_FILEXFER_ATTR_SIZE;
        }
        if a.uid.is_some() && a.gid.is_some() {
            flags |= SSH_FILEXFER_ATTR_UIDGID;
        }
        if a.permissions.is_some() {
            flags |= SSH_FILEXFER_ATTR_PERMISSIONS;
        }
        if a.atime.is_some() && a.mtime.is_some() {
            flags |= SSH_FILEXFER_ATTR_ACMODTIME;
        }
        self.u32(flags);
        if let Some(s) = a.size {
            self.u64(s);
        }
        if let (Some(u), Some(g)) = (a.uid, a.gid) {
            self.u32(u);
            self.u32(g);
        }
        if let Some(p) = a.permissions {
            self.u32(p);
        }
        if let (Some(at), Some(mt)) = (a.atime, a.mtime) {
            self.u32(at);
            self.u32(mt);
        }
    }
    fn into_vec(self) -> Vec<u8> {
        self.buf
    }
}

struct WireIn<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> WireIn<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    fn rem(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }
    fn u32(&mut self) -> Result<u32> {
        if self.rem() < 4 {
            bail!("truncated sftp u32");
        }
        let v = u32::from_be_bytes(self.data[self.pos..self.pos + 4].try_into().unwrap());
        self.pos += 4;
        Ok(v)
    }
    fn u64(&mut self) -> Result<u64> {
        if self.rem() < 8 {
            bail!("truncated sftp u64");
        }
        let v = u64::from_be_bytes(self.data[self.pos..self.pos + 8].try_into().unwrap());
        self.pos += 8;
        Ok(v)
    }
    fn bytes(&mut self) -> Result<Vec<u8>> {
        let len = self.u32()? as usize;
        if self.rem() < len {
            bail!("truncated sftp bytes");
        }
        let out = self.data[self.pos..self.pos + len].to_vec();
        self.pos += len;
        Ok(out)
    }
    fn string(&mut self) -> Result<String> {
        Ok(String::from_utf8_lossy(&self.bytes()?).into_owned())
    }
    fn attrs(&mut self) -> Result<FileAttrs> {
        let flags = self.u32()?;
        let mut a = FileAttrs::default();
        if (flags & SSH_FILEXFER_ATTR_SIZE) != 0 {
            a.size = Some(self.u64()?);
        }
        if (flags & SSH_FILEXFER_ATTR_UIDGID) != 0 {
            a.uid = Some(self.u32()?);
            a.gid = Some(self.u32()?);
        }
        if (flags & SSH_FILEXFER_ATTR_PERMISSIONS) != 0 {
            a.permissions = Some(self.u32()?);
        }
        if (flags & SSH_FILEXFER_ATTR_ACMODTIME) != 0 {
            a.atime = Some(self.u32()?);
            a.mtime = Some(self.u32()?);
        }
        if (flags & SSH_FILEXFER_ATTR_EXTENDED) != 0 {
            let count = self.u32()?;
            for _ in 0..count {
                let _ = self.bytes()?;
                let _ = self.bytes()?;
            }
        }
        Ok(a)
    }
    fn status(&mut self) -> Result<SftpStatusError> {
        let code = self.u32()?;
        let message = if self.rem() >= 4 {
            self.string()?
        } else {
            String::new()
        };
        Ok(SftpStatusError { code, message })
    }
}

/// Pipelined binary SFTP v3 channel supporting asynchronous multi-packet `OPENDIR`/`READDIR`/`CLOSE`,
/// `statvfs@openssh.com`, `posix-rename@openssh.com`, `SftpWindowTuner` streaming read/write,
/// and 32-in-flight post-order delete batches.
pub struct PipelinedSftpChannel {
    reader: Box<dyn Read + Send>,
    writer: Box<dyn Write + Send>,
    next_id: u32,
    version: u32,
    extensions: BTreeMap<String, String>,
    poisoned: bool,
    on_drop: Option<Box<dyn FnOnce() + Send>>,
    killer: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl Drop for PipelinedSftpChannel {
    fn drop(&mut self) {
        if let Some(cb) = self.on_drop.take() {
            cb();
        }
    }
}

impl PipelinedSftpChannel {
    /// Performs the SFTP v3 `INIT` / `VERSION` handshake over raw `reader`/`writer` streams.
    pub fn connect(
        reader: Box<dyn Read + Send>,
        writer: Box<dyn Write + Send>,
        on_drop: Option<Box<dyn FnOnce() + Send>>,
    ) -> Result<Self> {
        let mut ch = Self {
            reader,
            writer,
            next_id: 1,
            version: 0,
            extensions: BTreeMap::new(),
            poisoned: false,
            on_drop,
            killer: None,
        };
        let mut out = WireOut::new();
        out.u32(SFTP_PROTOCOL_VERSION);
        ch.send_packet(SSH_FXP_INIT, &out.into_vec())?;
        let (ptype, payload) = ch.recv_packet()?;
        if ptype != SSH_FXP_VERSION {
            bail!("unexpected SFTP handshake packet type {ptype}");
        }
        let mut r = WireIn::new(&payload);
        ch.version = r.u32()?;
        while r.rem() >= 4 {
            let Ok(name) = r.string() else { break };
            let Ok(data) = r.string() else { break };
            ch.extensions.insert(name, data);
        }
        Ok(ch)
    }

    #[must_use]
    pub fn with_killer(mut self, killer: Arc<dyn Fn() + Send + Sync>) -> Self {
        self.killer = Some(killer);
        self
    }

    #[must_use]
    pub fn killer(&self) -> Option<Arc<dyn Fn() + Send + Sync>> {
        self.killer.clone()
    }

    #[must_use]
    pub fn has_extension(&self, name: &str) -> bool {
        self.extensions.contains_key(name)
    }

    #[must_use]
    pub fn supports_statvfs(&self) -> bool {
        self.has_extension(EXT_STATVFS)
    }

    #[must_use]
    pub fn supports_posix_rename(&self) -> bool {
        self.has_extension(EXT_POSIX_RENAME)
    }

    #[must_use]
    pub fn is_poisoned(&self) -> bool {
        self.poisoned
    }

    fn alloc_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        id
    }

    fn send_unflushed(&mut self, ptype: u8, payload: &[u8]) -> Result<()> {
        if self.poisoned {
            bail!("SFTP channel poisoned");
        }
        let total_len = payload
            .len()
            .checked_add(1)
            .ok_or_else(|| anyhow!("SFTP packet length overflow"))?;
        if total_len > MAX_SFTP_PACKET_BYTES {
            bail!("SFTP packet exceeds max size");
        }
        let mut frame = Vec::with_capacity(5 + payload.len());
        frame.extend_from_slice(&(total_len as u32).to_be_bytes());
        frame.push(ptype);
        frame.extend_from_slice(payload);
        self.writer.write_all(&frame)?;
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        self.writer.flush()?;
        Ok(())
    }

    fn send_packet(&mut self, ptype: u8, payload: &[u8]) -> Result<()> {
        self.send_unflushed(ptype, payload)?;
        self.flush()
    }

    fn recv_packet(&mut self) -> Result<(u8, Vec<u8>)> {
        if self.poisoned {
            bail!("SFTP channel poisoned");
        }
        let mut len_buf = [0u8; 4];
        if let Err(e) = self.reader.read_exact(&mut len_buf) {
            self.poisoned = true;
            return Err(e.into());
        }
        let total_len = u32::from_be_bytes(len_buf) as usize;
        if total_len == 0 || total_len > MAX_SFTP_PACKET_BYTES {
            self.poisoned = true;
            bail!("invalid SFTP packet length {total_len}");
        }
        let mut body = vec![0u8; total_len];
        if let Err(e) = self.reader.read_exact(&mut body) {
            self.poisoned = true;
            return Err(e.into());
        }
        Ok((body[0], body[1..].to_vec()))
    }

    fn send_opendir(&mut self, path: &str) -> Result<u32> {
        let id = self.alloc_id();
        let mut w = WireOut::new();
        w.u32(id);
        w.str(path);
        self.send_unflushed(SSH_FXP_OPENDIR, &w.into_vec())?;
        Ok(id)
    }

    fn send_readdir(&mut self, handle: &[u8]) -> Result<u32> {
        let id = self.alloc_id();
        let mut w = WireOut::new();
        w.u32(id);
        w.bytes(handle);
        self.send_unflushed(SSH_FXP_READDIR, &w.into_vec())?;
        Ok(id)
    }

    fn send_close(&mut self, handle: &[u8]) -> Result<u32> {
        let id = self.alloc_id();
        let mut w = WireOut::new();
        w.u32(id);
        w.bytes(handle);
        self.send_unflushed(SSH_FXP_CLOSE, &w.into_vec())?;
        Ok(id)
    }

    fn send_remove(&mut self, path: &str) -> Result<u32> {
        let id = self.alloc_id();
        let mut w = WireOut::new();
        w.u32(id);
        w.str(path);
        self.send_unflushed(SSH_FXP_REMOVE, &w.into_vec())?;
        Ok(id)
    }

    fn send_rmdir(&mut self, path: &str) -> Result<u32> {
        let id = self.alloc_id();
        let mut w = WireOut::new();
        w.u32(id);
        w.str(path);
        self.send_unflushed(SSH_FXP_RMDIR, &w.into_vec())?;
        Ok(id)
    }

    /// Probes remote filesystem capacity via `statvfs@openssh.com` if advertised by the server.
    pub fn statvfs(&mut self, path: &str) -> Result<Option<VolumeStats>> {
        if !self.supports_statvfs() {
            return Ok(None);
        }
        let id = self.alloc_id();
        let mut w = WireOut::new();
        w.u32(id);
        w.str(EXT_STATVFS);
        w.str(path);
        self.send_packet(SSH_FXP_EXTENDED, &w.into_vec())?;
        let (ptype, payload) = self.recv_packet()?;
        let mut r = WireIn::new(&payload);
        let resp_id = r.u32()?;
        if resp_id != id {
            self.poisoned = true;
            bail!("mismatched SFTP statvfs reply id");
        }
        match ptype {
            SSH_FXP_EXTENDED_REPLY => {
                let _f_bsize = r.u64()?;
                let f_frsize = r.u64()?;
                let f_blocks = r.u64()?;
                let f_bfree = r.u64()?;
                let f_bavail = r.u64()?;
                let total_bytes = f_blocks.saturating_mul(f_frsize);
                let free_bytes = f_bavail.saturating_mul(f_frsize);
                let used_bytes = f_blocks
                    .saturating_sub(f_bfree)
                    .saturating_mul(f_frsize);
                Ok(Some(VolumeStats {
                    total_bytes,
                    free_bytes,
                    used_bytes,
                    purgeable_bytes: 0,
                    other_volumes_bytes: 0,
                }))
            }
            SSH_FXP_STATUS => {
                let status = r.status()?;
                if status.code == SSH_FX_OP_UNSUPPORTED {
                    Ok(None)
                } else {
                    Err(anyhow::Error::new(status))
                }
            }
            _ => bail!("unexpected SFTP reply type {ptype} to statvfs"),
        }
    }

    pub fn realpath(&mut self, path: &str) -> Result<String> {
        let id = self.alloc_id();
        let mut w = WireOut::new();
        w.u32(id);
        w.str(path);
        self.send_packet(SSH_FXP_REALPATH, &w.into_vec())?;
        let (ptype, payload) = self.recv_packet()?;
        let mut r = WireIn::new(&payload);
        if r.u32()? != id {
            self.poisoned = true;
            bail!("mismatched SFTP realpath reply id");
        }
        match ptype {
            SSH_FXP_NAME => {
                let count = r.u32()?;
                if count == 0 {
                    bail!("empty SFTP realpath reply");
                }
                r.string()
            }
            SSH_FXP_STATUS => Err(anyhow::Error::new(r.status()?)),
            _ => bail!("unexpected SFTP realpath reply {ptype}"),
        }
    }

    pub fn stat(&mut self, path: &str) -> Result<FileAttrs> {
        let id = self.alloc_id();
        let mut w = WireOut::new();
        w.u32(id);
        w.str(path);
        self.send_packet(SSH_FXP_STAT, &w.into_vec())?;
        let (ptype, payload) = self.recv_packet()?;
        let mut r = WireIn::new(&payload);
        if r.u32()? != id {
            self.poisoned = true;
            bail!("mismatched SFTP stat reply id");
        }
        match ptype {
            SSH_FXP_ATTRS => r.attrs(),
            SSH_FXP_STATUS => Err(anyhow::Error::new(r.status()?)),
            _ => bail!("unexpected SFTP stat reply {ptype}"),
        }
    }

    pub fn lstat(&mut self, path: &str) -> Result<FileAttrs> {
        let id = self.alloc_id();
        let mut w = WireOut::new();
        w.u32(id);
        w.str(path);
        self.send_packet(SSH_FXP_LSTAT, &w.into_vec())?;
        let (ptype, payload) = self.recv_packet()?;
        let mut r = WireIn::new(&payload);
        if r.u32()? != id {
            self.poisoned = true;
            bail!("mismatched SFTP lstat reply id");
        }
        match ptype {
            SSH_FXP_ATTRS => r.attrs(),
            SSH_FXP_STATUS => Err(anyhow::Error::new(r.status()?)),
            _ => bail!("unexpected SFTP lstat reply {ptype}"),
        }
    }

    pub fn mkdir(&mut self, path: &str, mode: u32) -> Result<()> {
        let id = self.alloc_id();
        let mut w = WireOut::new();
        w.u32(id);
        w.str(path);
        w.attrs(&FileAttrs {
            permissions: Some(mode),
            ..Default::default()
        });
        self.send_packet(SSH_FXP_MKDIR, &w.into_vec())?;
        self.expect_status_ok(id)
    }

    pub fn mkdir_all(&mut self, path: &str) -> Result<()> {
        let norm = normalize_posix_path(path).map_err(|e| anyhow!(e))?;
        if norm == "/" {
            return Ok(());
        }
        let mut cur = String::new();
        for seg in norm.trim_start_matches('/').split('/') {
            cur.push('/');
            cur.push_str(seg);
            match self.mkdir(&cur, 0o755) {
                Ok(()) => {}
                Err(e) => {
                    // Ignore already-exists when stat confirms it is a directory.
                    if self.stat(&cur).is_ok_and(|a| a.is_dir()) {
                        continue;
                    }
                    return Err(e);
                }
            }
        }
        Ok(())
    }

    pub fn posix_rename(&mut self, old_path: &str, new_path: &str) -> Result<()> {
        if self.supports_posix_rename() {
            let id = self.alloc_id();
            let mut w = WireOut::new();
            w.u32(id);
            w.str(EXT_POSIX_RENAME);
            w.str(old_path);
            w.str(new_path);
            self.send_packet(SSH_FXP_EXTENDED, &w.into_vec())?;
            match self.expect_status_ok(id) {
                Ok(()) => return Ok(()),
                Err(e)
                    if e.downcast_ref::<SftpStatusError>()
                        .is_some_and(|s| s.code == SSH_FX_OP_UNSUPPORTED) => {}
                Err(e) => return Err(e),
            }
        }
        let id = self.alloc_id();
        let mut w = WireOut::new();
        w.u32(id);
        w.str(old_path);
        w.str(new_path);
        self.send_packet(SSH_FXP_RENAME, &w.into_vec())?;
        self.expect_status_ok(id)
    }

    /// Lists immediate directory entries (name + attrs), excluding `"."` and `".."`.
    pub fn list_dir(&mut self, path: &str) -> Result<Vec<(String, FileAttrs)>> {
        let open_id = self.send_opendir(path)?;
        self.flush()?;
        let (ptype, payload) = self.recv_packet()?;
        let mut r = WireIn::new(&payload);
        if r.u32()? != open_id {
            self.poisoned = true;
            bail!("mismatched SFTP opendir reply id");
        }
        let handle = match ptype {
            SSH_FXP_HANDLE => r.bytes()?,
            SSH_FXP_STATUS => return Err(anyhow::Error::new(r.status()?)),
            _ => {
                self.poisoned = true;
                bail!("unexpected SFTP opendir reply {ptype}");
            }
        };

        let mut entries = Vec::new();
        let read_res: Result<()> = (|| {
            loop {
                let rd_id = self.send_readdir(&handle)?;
                self.flush()?;
                let (pt, pl) = self.recv_packet()?;
                let mut rr = WireIn::new(&pl);
                if rr.u32()? != rd_id {
                    self.poisoned = true;
                    bail!("mismatched SFTP readdir reply id");
                }
                match pt {
                    SSH_FXP_NAME => {
                        let count = rr.u32()? as usize;
                        if count == 0 {
                            break;
                        }
                        for _ in 0..count {
                            let name = rr.string()?;
                            let _long = rr.string()?;
                            let attrs = rr.attrs()?;
                            if name == "." || name == ".." || name.is_empty() {
                                continue;
                            }
                            entries.push((name, attrs));
                        }
                    }
                    SSH_FXP_STATUS => {
                        let st = rr.status()?;
                        if st.code == SSH_FX_EOF {
                            break;
                        }
                        return Err(anyhow::Error::new(st));
                    }
                    _ => {
                        self.poisoned = true;
                        bail!("unexpected SFTP readdir reply {pt}");
                    }
                }
            }
            Ok(())
        })();
        let _ = self.close_handle(&handle);
        read_res?;
        Ok(entries)
    }

    /// Lists immediate directory entries and best-effort queries volume free space via
    /// `statvfs@openssh.com` on the same open SFTP channel (eliminates extra SSH handshakes
    /// during Backup destination browsing).
    pub fn list_dir_with_free_space(
        &mut self,
        path: &str,
    ) -> Result<(Vec<(String, FileAttrs)>, Option<u64>)> {
        let entries = self.list_dir(path)?;
        let free_bytes = if !self.poisoned {
            self.statvfs(path).ok().flatten().map(|s| s.free_bytes)
        } else {
            None
        };
        Ok((entries, free_bytes))
    }

    pub fn open(&mut self, path: &str, flags: u32) -> Result<Vec<u8>> {
        let id = self.alloc_id();
        let mut w = WireOut::new();
        w.u32(id);
        w.str(path);
        w.u32(flags);
        w.attrs(&FileAttrs::default());
        self.send_packet(SSH_FXP_OPEN, &w.into_vec())?;
        let (ptype, payload) = self.recv_packet()?;
        let mut r = WireIn::new(&payload);
        if r.u32()? != id {
            self.poisoned = true;
            bail!("mismatched SFTP open reply id");
        }
        match ptype {
            SSH_FXP_HANDLE => r.bytes(),
            SSH_FXP_STATUS => Err(anyhow::Error::new(r.status()?)),
            _ => bail!("unexpected SFTP open reply {ptype}"),
        }
    }

    pub fn close_handle(&mut self, handle: &[u8]) -> Result<()> {
        let id = self.send_close(handle)?;
        self.flush()?;
        self.expect_status_ok(id)
    }

    /// Reads at most `max_bytes` from `path` in a single `OPEN` + `READ` + `CLOSE` round-trip.
    pub fn read_head(&mut self, path: &str, max_bytes: usize) -> Result<Vec<u8>> {
        let handle = self.open(path, SSH_FXF_READ)?;
        let mut out = Vec::with_capacity(max_bytes.min(PREVIEW_HEAD_BYTES));
        let mut offset = 0u64;
        let read_res: Result<()> = (|| {
            while out.len() < max_bytes {
                let want = (max_bytes - out.len()).min(16 * 1024) as u32;
                let id = self.alloc_id();
                let mut w = WireOut::new();
                w.u32(id);
                w.bytes(&handle);
                w.u64(offset);
                w.u32(want);
                self.send_packet(SSH_FXP_READ, &w.into_vec())?;
                let (ptype, payload) = self.recv_packet()?;
                let mut r = WireIn::new(&payload);
                if r.u32()? != id {
                    self.poisoned = true;
                    bail!("mismatched SFTP read reply id");
                }
                match ptype {
                    SSH_FXP_DATA => {
                        let chunk = r.bytes()?;
                        if chunk.is_empty() {
                            break;
                        }
                        offset = offset.saturating_add(chunk.len() as u64);
                        out.extend_from_slice(&chunk);
                        if chunk.len() < want as usize {
                            break;
                        }
                    }
                    SSH_FXP_STATUS => {
                        let st = r.status()?;
                        if st.code == SSH_FX_EOF {
                            break;
                        }
                        return Err(anyhow::Error::new(st));
                    }
                    _ => bail!("unexpected SFTP read reply {ptype}"),
                }
            }
            Ok(())
        })();
        let _ = self.close_handle(&handle);
        read_res?;
        Ok(out)
    }

    /// Pipelined post-order batch deletion sending up to `SFTP_DELETE_PIPELINE_BATCH` (32)
    /// `SSH_FXP_REMOVE` or `SSH_FXP_RMDIR` requests in flight simultaneously.
    pub fn delete_pipelined_batch(
        &mut self,
        items: &[(String, bool)],
    ) -> Vec<(String, Result<()>)> {
        let mut results = Vec::with_capacity(items.len());
        let mut cursor = 0usize;
        while cursor < items.len() {
            let end = (cursor + SFTP_DELETE_PIPELINE_BATCH).min(items.len());
            let mut in_flight: HashMap<u32, String> = HashMap::new();
            for (path, is_dir) in &items[cursor..end] {
                let send_res = if *is_dir {
                    self.send_rmdir(path)
                } else {
                    self.send_remove(path)
                };
                match send_res {
                    Ok(id) => {
                        in_flight.insert(id, path.clone());
                    }
                    Err(e) => results.push((path.clone(), Err(e))),
                }
            }
            if let Err(e) = self.flush() {
                for (_, path) in in_flight.drain() {
                    results.push((path, Err(anyhow!("{e}"))));
                }
                break;
            }
            while !in_flight.is_empty() {
                match self.recv_packet() {
                    Ok((SSH_FXP_STATUS, payload)) => {
                        let mut r = WireIn::new(&payload);
                        let Ok(id) = r.u32() else {
                            self.poisoned = true;
                            break;
                        };
                        let status_res = r.status();
                        if let Some(path) = in_flight.remove(&id) {
                            match status_res {
                                Ok(st) if st.code == SSH_FX_OK || st.code == SSH_FX_NO_SUCH_FILE => {
                                    results.push((path, Ok(())));
                                }
                                Ok(st) => results.push((path, Err(anyhow::Error::new(st)))),
                                Err(e) => results.push((path, Err(e))),
                            }
                        }
                    }
                    Ok((ptype, _)) => {
                        self.poisoned = true;
                        for (_, path) in in_flight.drain() {
                            results.push((path, Err(anyhow!("unexpected SFTP packet {ptype}"))));
                        }
                        break;
                    }
                    Err(e) => {
                        for (_, path) in in_flight.drain() {
                            results.push((path, Err(anyhow!("{e}"))));
                        }
                        break;
                    }
                }
            }
            cursor = end;
        }
        results
    }

    fn expect_status_ok(&mut self, expected_id: u32) -> Result<()> {
        let (ptype, payload) = self.recv_packet()?;
        if ptype != SSH_FXP_STATUS {
            self.poisoned = true;
            bail!("expected SFTP STATUS, got {ptype}");
        }
        let mut r = WireIn::new(&payload);
        if r.u32()? != expected_id {
            self.poisoned = true;
            bail!("mismatched SFTP status reply id");
        }
        let st = r.status()?;
        if st.code == SSH_FX_OK {
            Ok(())
        } else {
            Err(anyhow::Error::new(st))
        }
    }
}

/// Factory opening one or more independent SFTP v3 channels (supports optional 2..4 parallel
/// channels with immediate fallback to 1 when the server enforces `MaxSessions=1`).
pub trait SftpChannelFactory: Send + Sync {
    fn open_channel(&self) -> Result<PipelinedSftpChannel>;
}

/// Production [`SftpChannelFactory`] spawning dedicated `ssh -s sftp` channels with
/// QUASAR's `ssh_executable_for_profile`, projected `known_hosts`, proxy args, `SSH_AUTH_SOCK`,
/// `AskpassGuard`, and sanitized stderr diagnostics.
pub struct OpenSshSftpChannelFactory {
    profile: Session,
    password: Option<zeroize::Zeroizing<String>>,
    passphrase: Option<zeroize::Zeroizing<String>>,
    agent_socket: Option<PathBuf>,
}

impl OpenSshSftpChannelFactory {
    #[must_use]
    pub fn new(
        profile: Session,
        password: Option<zeroize::Zeroizing<String>>,
        passphrase: Option<zeroize::Zeroizing<String>>,
    ) -> Self {
        Self {
            profile,
            password,
            passphrase,
            agent_socket: None,
        }
    }

    #[must_use]
    pub fn with_agent_socket(mut self, agent_socket: Option<PathBuf>) -> Self {
        self.agent_socket = agent_socket;
        self
    }
}

impl SftpChannelFactory for OpenSshSftpChannelFactory {
    fn open_channel(&self) -> Result<PipelinedSftpChannel> {
        let (stdout, stdin, mut stderr, guard) = crate::openssh_sftp::spawn_openssh_sftp_stream(
            &self.profile,
            self.password.as_deref().map(String::as_str),
            self.passphrase.as_deref().map(String::as_str),
            self.agent_socket.as_deref(),
        )?;

        let stderr_buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
        let stderr_slot = Arc::clone(&stderr_buf);
        let stderr_thread = std::thread::spawn(move || {
            let mut chunk = [0u8; 1024];
            loop {
                match stderr.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if let Ok(mut g) = stderr_slot.lock() {
                            if g.len() < 4096 {
                                let take = (4096 - g.len()).min(n);
                                g.extend_from_slice(&chunk[..take]);
                            }
                        }
                    }
                }
            }
        });

        let child_killer = guard.killer();
        let guard_slot: Arc<Mutex<Option<crate::openssh_sftp::OpenSshStreamChild>>> =
            Arc::new(Mutex::new(Some(guard)));
        let drop_slot = Arc::clone(&guard_slot);
        let on_drop: Box<dyn FnOnce() + Send> = Box::new(move || {
            if let Ok(mut g) = drop_slot.lock() {
                drop(g.take());
            }
        });

        match PipelinedSftpChannel::connect(Box::new(stdout), Box::new(stdin), Some(on_drop)) {
            Ok(ch) => Ok(ch.with_killer(child_killer)),
            Err(err) => {
                if let Ok(mut g) = guard_slot.lock() {
                    drop(g.take());
                }
                let _ = stderr_thread.join();
                let raw = stderr_buf.lock().map(|g| g.clone()).unwrap_or_default();
                let detail = crate::openssh_sftp::sanitize_openssh_stderr_secrets(
                    &raw,
                    &[
                        self.password.as_deref().map(String::as_str),
                        self.passphrase.as_deref().map(String::as_str),
                    ],
                );
                if !detail.is_empty() {
                    bail!("{err}: {detail}");
                }
                Err(err)
            }
        }
    }
}

/// Native in-process `ssh2` SFTP v3 channel factory opening `channel.subsystem("sftp")`
/// directly over [`Ssh2SessionPool`] (reusing warm authenticated SSH connections across scans,
/// quick previews, deletes, transfers, and backup destination browsing).
pub struct Ssh2SftpChannelFactory {
    pool: Arc<Ssh2SessionPool>,
}

impl Ssh2SftpChannelFactory {
    #[must_use]
    pub fn new(
        profile: Session,
        password: Option<zeroize::Zeroizing<String>>,
        passphrase: Option<zeroize::Zeroizing<String>>,
        transport: crate::run_on_hosts::TransportContext,
    ) -> Self {
        Self::with_pool(Arc::new(Ssh2SessionPool::new(
            profile, password, passphrase, transport,
        )))
    }

    #[must_use]
    pub fn with_pool(pool: Arc<Ssh2SessionPool>) -> Self {
        Self { pool }
    }
}

impl SftpChannelFactory for Ssh2SftpChannelFactory {
    fn open_channel(&self) -> Result<PipelinedSftpChannel> {
        let cancel = AtomicBool::new(false);
        for attempt in 0..2 {
            let (conn, mut channel, reused) = self
                .pool
                .open_sftp_channel(&cancel)
                .map_err(|e| anyhow!("{e}"))?;
            conn.session.set_blocking(false);

            let (to_remote_tx, to_remote_rx) = mpsc::sync_channel::<Vec<u8>>(128);
            let (from_remote_tx, from_remote_rx) = mpsc::sync_channel::<io::Result<Vec<u8>>>(64);
            let drop_stop = Arc::new(AtomicBool::new(false));
            let kill_stop = Arc::new(AtomicBool::new(false));
            let pump_drop = Arc::clone(&drop_stop);
            let pump_kill = Arc::clone(&kill_stop);
            let err_kill = Arc::clone(&kill_stop);
            let pump_pool = Arc::clone(&self.pool);
            let stderr_buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
            let pump_stderr = Arc::clone(&stderr_buf);

            let pump_handle = std::thread::Builder::new()
                .name("troy-ssh2-sftp".into())
                .spawn(move || {
                    const COMPACT_THRESHOLD: usize = 64 * 1024;
                    const WRITE_HIGH_WATER: usize = 512 * 1024;
                    const STDERR_CAP_BYTES: usize = 4096;
                    let mut pending_write: Vec<u8> = Vec::new();
                    let mut write_pos: usize = 0;
                    let mut pending_read: VecDeque<io::Result<Vec<u8>>> = VecDeque::new();
                    let mut pending_read_bytes: usize = 0;
                    let mut writer_closed = false;
                    let mut remote_eof = false;
                    let mut had_io_error = false;
                    let mut was_killed = false;
                    let mut idle_spins: u32 = 0;
                    let mut read_buf = vec![0u8; 128 * 1024];
                    let mut err_buf = [0u8; 2048];

                    loop {
                        if pump_kill.load(Ordering::Acquire) {
                            was_killed = true;
                            let _ = from_remote_tx.try_send(Err(io::Error::new(
                                io::ErrorKind::Interrupted,
                                "SFTP channel cancelled",
                            )));
                            break;
                        }
                        if pump_drop.load(Ordering::Acquire) {
                            break;
                        }
                        let mut progress = false;

                        // 1. Flush buffered inbound chunks without blocking so `to_remote_rx`
                        //    never stalls in an AB-BA deadlock during pipelined bursts.
                        let mut reader_closed = false;
                        while let Some(item) = pending_read.pop_front() {
                            let item_len = item.as_ref().map_or(0, Vec::len);
                            match from_remote_tx.try_send(item) {
                                Ok(()) => {
                                    pending_read_bytes =
                                        pending_read_bytes.saturating_sub(item_len);
                                    progress = true;
                                }
                                Err(mpsc::TrySendError::Full(item)) => {
                                    pending_read.push_front(item);
                                    break;
                                }
                                Err(mpsc::TrySendError::Disconnected(_)) => {
                                    reader_closed = true;
                                    break;
                                }
                            }
                        }
                        if reader_closed {
                            break;
                        }

                        // 2. Drain outbound packets from caller into `pending_write`.
                        if !writer_closed
                            && pending_write.len().saturating_sub(write_pos) < WRITE_HIGH_WATER
                        {
                            loop {
                                match to_remote_rx.try_recv() {
                                    Ok(chunk) => {
                                        if write_pos >= pending_write.len() {
                                            pending_write.clear();
                                            write_pos = 0;
                                        } else if write_pos >= COMPACT_THRESHOLD {
                                            pending_write.drain(..write_pos);
                                            write_pos = 0;
                                        }
                                        pending_write.extend_from_slice(&chunk);
                                        progress = true;
                                        if pending_write.len().saturating_sub(write_pos)
                                            >= WRITE_HIGH_WATER
                                        {
                                            break;
                                        }
                                    }
                                    Err(mpsc::TryRecvError::Empty) => break,
                                    Err(mpsc::TryRecvError::Disconnected) => {
                                        writer_closed = true;
                                        break;
                                    }
                                }
                            }
                        }

                        // 3. Write outgoing bytes to the SSH channel, compacting consumed prefix.
                        if write_pos < pending_write.len() {
                            match channel.write(&pending_write[write_pos..]) {
                                Ok(0) => {}
                                Ok(n) => {
                                    write_pos += n;
                                    progress = true;
                                    if write_pos >= pending_write.len() {
                                        pending_write.clear();
                                        write_pos = 0;
                                    } else if write_pos >= COMPACT_THRESHOLD {
                                        pending_write.drain(..write_pos);
                                        write_pos = 0;
                                    }
                                }
                                Err(ref e) if is_would_block_io(e) => {}
                                Err(e) => {
                                    had_io_error = true;
                                    pending_read.push_back(Err(e));
                                    pending_write.clear();
                                    write_pos = 0;
                                    writer_closed = true;
                                    remote_eof = true;
                                    progress = true;
                                }
                            }
                        }

                        // 4. Always drain extended stderr so noisy servers never stall the channel window.
                        loop {
                            match channel.stderr().read(&mut err_buf) {
                                Ok(0) => break,
                                Ok(n) => {
                                    progress = true;
                                    if let Ok(mut g) = pump_stderr.lock() {
                                        if g.len() < STDERR_CAP_BYTES {
                                            let take = (STDERR_CAP_BYTES - g.len()).min(n);
                                            g.extend_from_slice(&err_buf[..take]);
                                        }
                                    }
                                }
                                Err(ref e) if is_would_block_io(e) => break,
                                Err(_) => break,
                            }
                        }

                        // 5. Read inbound SFTP data into `from_remote_tx` / `pending_read` (never blocking).
                        let read_cap = if write_pos < pending_write.len() {
                            32 * 1024 * 1024
                        } else {
                            4 * 1024 * 1024
                        };
                        if !remote_eof && pending_read_bytes < read_cap {
                            match channel.read(&mut read_buf) {
                                Ok(0) => {
                                    remote_eof = true;
                                    progress = true;
                                }
                                Ok(n) => {
                                    progress = true;
                                    let chunk = read_buf[..n].to_vec();
                                    if pending_read.is_empty() {
                                        match from_remote_tx.try_send(Ok(chunk)) {
                                            Ok(()) => {}
                                            Err(mpsc::TrySendError::Full(item)) => {
                                                pending_read_bytes =
                                                    pending_read_bytes.saturating_add(n);
                                                pending_read.push_back(item);
                                            }
                                            Err(mpsc::TrySendError::Disconnected(_)) => {
                                                break;
                                            }
                                        }
                                    } else {
                                        pending_read_bytes = pending_read_bytes.saturating_add(n);
                                        pending_read.push_back(Ok(chunk));
                                    }
                                }
                                Err(ref e) if is_would_block_io(e) => {}
                                Err(e) => {
                                    had_io_error = true;
                                    pending_read.push_back(Err(e));
                                    remote_eof = true;
                                    progress = true;
                                }
                            }
                        }

                        if progress {
                            idle_spins = 0;
                        } else {
                            if (remote_eof || channel.eof()) && pending_read.is_empty() {
                                break;
                            }
                            if writer_closed
                                && write_pos >= pending_write.len()
                                && pending_read.is_empty()
                            {
                                break;
                            }
                            if write_pos >= pending_write.len()
                                && !writer_closed
                                && pending_read.is_empty()
                            {
                                idle_spins = idle_spins.saturating_add(1);
                                if idle_spins <= 4 {
                                    std::thread::yield_now();
                                } else {
                                    let wait = if idle_spins <= 12 {
                                        Duration::from_micros(250)
                                    } else if idle_spins <= 28 {
                                        Duration::from_micros(750)
                                    } else if idle_spins <= 60 {
                                        Duration::from_millis(2)
                                    } else {
                                        Duration::from_millis(8)
                                    };
                                    match to_remote_rx.recv_timeout(wait) {
                                        Ok(chunk) => {
                                            pending_write.clear();
                                            write_pos = 0;
                                            pending_write.extend_from_slice(&chunk);
                                            idle_spins = 0;
                                        }
                                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                                        Err(mpsc::RecvTimeoutError::Disconnected) => {
                                            writer_closed = true;
                                        }
                                    }
                                }
                            } else {
                                adaptive_pump_sleep(&mut idle_spins);
                            }
                        }
                    }

                    // Drain any trailing stderr diagnostics before closing.
                    loop {
                        match channel.stderr().read(&mut err_buf) {
                            Ok(n) if n > 0 => {
                                if let Ok(mut g) = pump_stderr.lock() {
                                    if g.len() < STDERR_CAP_BYTES {
                                        let take = (STDERR_CAP_BYTES - g.len()).min(n);
                                        g.extend_from_slice(&err_buf[..take]);
                                    }
                                }
                            }
                            _ => break,
                        }
                    }

                    if !was_killed && !had_io_error {
                        let _ = channel.send_eof();
                        let _ = channel.close();
                        conn.session.set_blocking(true);
                        conn.session.set_timeout(1_500);
                        let clean_close = channel.wait_close().is_ok();
                        drop(channel);
                        if clean_close {
                            pump_pool.checkin(conn);
                        } else {
                            drop(conn);
                        }
                    } else {
                        let _ = channel.close();
                        drop(channel);
                        drop(conn);
                    }
                })
                .map_err(|e| anyhow!("failed to spawn ssh2 sftp pump: {e}"))?;

            let reader_stop = Arc::clone(&drop_stop);
            let on_drop: Box<dyn FnOnce() + Send> = Box::new(move || {
                drop_stop.store(true, Ordering::Release);
            });

            match PipelinedSftpChannel::connect(
                Box::new(ChannelPipeReader::with_cancel(from_remote_rx, reader_stop)),
                Box::new(ChannelPipeWriter::new(to_remote_tx)),
                Some(on_drop),
            ) {
                Ok(ch) => {
                    return Ok(ch.with_killer(Arc::new(move || {
                        kill_stop.store(true, Ordering::Release);
                    })));
                }
                Err(err) => {
                    err_kill.store(true, Ordering::Release);
                    let _ = pump_handle.join();
                    if reused && attempt == 0 {
                        continue;
                    }
                    let raw = stderr_buf.lock().map(|g| g.clone()).unwrap_or_default();
                    let detail = self.pool.redact_stderr(&raw);
                    if !detail.is_empty() {
                        bail!("{err}: {detail}");
                    }
                    return Err(err);
                }
            }
        }
        bail!("SSH2 SFTP handshake failed after reconnect")
    }
}

/// Hybrid SFTP channel factory trying `primary` first and falling back to `fallback`.
pub struct HybridSftpChannelFactory {
    primary: Arc<dyn SftpChannelFactory>,
    fallback: Arc<dyn SftpChannelFactory>,
    use_fallback: AtomicBool,
}

impl HybridSftpChannelFactory {
    #[must_use]
    pub fn new(
        primary: Arc<dyn SftpChannelFactory>,
        fallback: Arc<dyn SftpChannelFactory>,
    ) -> Self {
        Self {
            primary,
            fallback,
            use_fallback: AtomicBool::new(false),
        }
    }
}

impl SftpChannelFactory for HybridSftpChannelFactory {
    fn open_channel(&self) -> Result<PipelinedSftpChannel> {
        if self.use_fallback.load(Ordering::Acquire) {
            return self.fallback.open_channel();
        }
        match self.primary.open_channel() {
            Ok(ch) => Ok(ch),
            Err(primary_err) => match self.fallback.open_channel() {
                Ok(ch) => {
                    self.use_fallback.store(true, Ordering::Release);
                    Ok(ch)
                }
                Err(fallback_err) => bail!("{primary_err}; fallback: {fallback_err}"),
            },
        }
    }
}

// ---------------------------------------------------------------------------
// Pipelined SFTP BFS ScanDriver (window 8..32, optional 2..4 channels, zero LSTAT)
// ---------------------------------------------------------------------------

enum BfsInFlight {
    OpenDir { dir_path: String },
    ReadDir { dir_path: String, handle: Vec<u8> },
    Close { _dir_path: String },
}

const SFTP_DEFAULT_STALL_TIMEOUT: Duration = Duration::from_secs(30);

/// Pipelined SFTP v3 BFS [`ScanDriver`].
///
/// - Adaptive `OPENDIR`/`READDIR`/`CLOSE` pipeline window (`8..32` in-flight requests per channel).
/// - Optional `2..4` parallel SFTP channels with automatic fallback to `1` on `MaxSessions` limits.
/// - Zero extra `LSTAT` RPCs (`SSH_FXP_NAME` `ATTRS` provide size, `S_IFMT` type, uid).
/// - Skips symlinks (`S_IFLNK`) and tracks visited canonical paths to prevent cycles.
/// - Queries `statvfs@openssh.com` for remote volume free/used capacity when supported.
pub struct SftpScanDriver {
    factory: Arc<dyn SftpChannelFactory>,
    desired_channels: usize,
    initial_window: usize,
    stall_timeout: Duration,
    cached_channel: Mutex<Option<PipelinedSftpChannel>>,
    last_resolved_root: Mutex<Option<String>>,
}

impl SftpScanDriver {
    pub(super) fn for_scan(
        factory: Arc<dyn SftpChannelFactory>,
        live: Option<&live_scan::Client>,
    ) -> Self {
        match live {
            Some(client) => Self::new(Arc::new(HybridSftpChannelFactory::new(
                Arc::new(client.clone()),
                factory,
            )))
            .with_concurrency(1, SFTP_BFS_DEFAULT_WINDOW),
            None => Self::new(factory),
        }
    }

    #[must_use]
    pub fn new(factory: Arc<dyn SftpChannelFactory>) -> Self {
        Self {
            factory,
            desired_channels: 3,
            initial_window: SFTP_BFS_DEFAULT_WINDOW,
            stall_timeout: SFTP_DEFAULT_STALL_TIMEOUT,
            cached_channel: Mutex::new(None),
            last_resolved_root: Mutex::new(None),
        }
    }

    #[must_use]
    pub fn with_concurrency(mut self, channels: usize, window: usize) -> Self {
        self.desired_channels = channels.clamp(1, SFTP_MAX_PARALLEL_CHANNELS);
        self.initial_window = window.clamp(SFTP_BFS_MIN_WINDOW, SFTP_BFS_MAX_WINDOW);
        self
    }

    #[must_use]
    pub fn with_stall_timeout(mut self, timeout: Duration) -> Self {
        self.stall_timeout = timeout;
        self
    }

    /// Returns the last canonical remote root resolved during SFTP scan.
    #[must_use]
    pub fn resolved_root(&self) -> Option<String> {
        self.last_resolved_root
            .lock()
            .ok()
            .and_then(|g| g.clone())
    }

    fn record_resolved_root(&self, root: &str) {
        if let Ok(mut g) = self.last_resolved_root.lock() {
            *g = Some(root.to_string());
        }
    }

    /// Pre-resolves home aliases (`~`, `.`, `/~`, `~/sub`, `/~/sub`) via `SSH_FXP_REALPATH(".")`,
    /// caching the open primary channel for immediate reuse by [`Self::scan_stream`].
    pub fn resolve_root_if_home_alias(
        &self,
        root: &Path,
        cancel: &CancellationToken,
    ) -> Option<String> {
        let raw_root = root.to_string_lossy().into_owned();
        let trimmed_raw = raw_root.trim();
        let Ok(Some(sub)) = classify_home_alias(trimmed_raw) else {
            return None;
        };
        if cancel.is_stopping() {
            return None;
        }
        let mut ch = self.factory.open_channel().ok()?;
        let home = ch
            .realpath(".")
            .ok()
            .and_then(|p| normalize_posix_path(&p).ok())?;
        let resolved = if sub.is_empty() {
            home
        } else {
            normalize_posix_path(&join_posix_path(&home, &sub)).ok()?
        };
        if let Ok(mut slot) = self.cached_channel.lock() {
            *slot = Some(ch);
        }
        self.record_resolved_root(&resolved);
        Some(resolved)
    }

    /// Runs a pipelined BFS on one [`PipelinedSftpChannel`], pulling directories from the shared
    /// work queue and pushing newly discovered subdirectories + streamed entries cleanly.
    #[allow(clippy::too_many_arguments)]
    fn run_channel_bfs(
        ch: &mut PipelinedSftpChannel,
        root_str: &str,
        window_limit: usize,
        queue: &Arc<(Mutex<BfsSharedState>, std::sync::Condvar)>,
        cancel: &CancellationToken,
        sink_tx: &mpsc::SyncSender<BfsChannelEvent>,
        scan_started: Instant,
        stall_timeout: Duration,
        stalled: &Arc<AtomicBool>,
        waiting_reply: &Arc<AtomicBool>,
        last_activity_ms: &Arc<AtomicU64>,
    ) -> Result<(), ScanError> {
        let mut window = window_limit.clamp(SFTP_BFS_MIN_WINDOW, SFTP_BFS_MAX_WINDOW);
        let mut in_flight: HashMap<u32, BfsInFlight> = HashMap::new();
        let mut active_handles: VecDeque<(String, Vec<u8>, usize)> = VecDeque::new();
        let mut draining = HashSet::<String>::new();
        let mut pending_closes: VecDeque<(String, Vec<u8>)> = VecDeque::new();

        loop {
            if cancel.is_stopping() {
                // Best-effort close any open directory handles before exiting.
                for (_, h, _) in active_handles.drain(..) {
                    let _ = ch.send_close(&h);
                }
                let _ = ch.flush();
                return Err(ScanError::Cancelled);
            }

            // Fill the pipeline up to `window` concurrent requests.
            let mut sent_any = false;
            while in_flight.len() < window {
                if let Some((dir_path, handle)) = pending_closes.pop_front() {
                    let id = ch.send_close(&handle).map_err(|e| ScanError::Io {
                        path: PathBuf::from(&dir_path),
                        message: e.to_string(),
                    })?;
                    in_flight.insert(id, BfsInFlight::Close { _dir_path: dir_path });
                    sent_any = true;
                    continue;
                }
                if let Some((dir_path, handle, requests)) = active_handles.pop_front() {
                    for _ in 0..requests.min(window - in_flight.len()) {
                        let id = ch.send_readdir(&handle).map_err(|e| ScanError::Io {
                            path: PathBuf::from(&dir_path),
                            message: e.to_string(),
                        })?;
                        in_flight.insert(id, BfsInFlight::ReadDir {
                            dir_path: dir_path.clone(),
                            handle: handle.clone(),
                        });
                        sent_any = true;
                    }
                    continue;
                }

                // Try popping a directory from the shared BFS queue without blocking if we already
                // have requests in flight.
                let next_dir = {
                    let (lock, cv) = &**queue;
                    let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                    loop {
                        if cancel.is_stopping() {
                            break None;
                        }
                        if let Some(dir) = st.pending_dirs.pop_front() {
                            st.active_dirs += 1;
                            break Some(dir);
                        }
                        if !in_flight.is_empty() {
                            break None;
                        }
                        if st.active_dirs == 0 {
                            st.done = true;
                            cv.notify_all();
                            break None;
                        }
                        let (guard, _) = cv
                            .wait_timeout(st, Duration::from_millis(20))
                            .unwrap_or_else(|e| e.into_inner());
                        st = guard;
                        if st.done {
                            break None;
                        }
                    }
                };

                if let Some(dir_path) = next_dir {
                    let id = ch.send_opendir(&dir_path).map_err(|e| ScanError::Io {
                        path: PathBuf::from(&dir_path),
                        message: e.to_string(),
                    })?;
                    in_flight.insert(id, BfsInFlight::OpenDir { dir_path });
                    sent_any = true;
                } else {
                    break;
                }
            }

            let requeue_unfinished = |in_flight: &HashMap<u32, BfsInFlight>,
                                          active_handles: &VecDeque<(String, Vec<u8>, usize)>| {
                let mut unfinished: HashSet<String> = HashSet::new();
                for req in in_flight.values() {
                    match req {
                        BfsInFlight::OpenDir { dir_path }
                        | BfsInFlight::ReadDir { dir_path, .. } => {
                            unfinished.insert(dir_path.clone());
                        }
                        BfsInFlight::Close { .. } => {}
                    }
                }
                for (dir_path, _, _) in active_handles {
                    unfinished.insert(dir_path.clone());
                }
                if !unfinished.is_empty() {
                    let (lock, cv) = &**queue;
                    let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                    let count = unfinished.len();
                    for dir in unfinished {
                        st.pending_dirs.push_front(dir);
                    }
                    st.active_dirs = st.active_dirs.saturating_sub(count);
                    cv.notify_all();
                }
            };

            if sent_any {
                if let Err(e) = ch.flush() {
                    requeue_unfinished(&in_flight, &active_handles);
                    return Err(ScanError::Io {
                        path: PathBuf::from(root_str),
                        message: e.to_string(),
                    });
                }
            }

            if in_flight.is_empty() {
                let done = {
                    let (lock, _) = &**queue;
                    let st = lock.lock().unwrap_or_else(|e| e.into_inner());
                    st.done || (st.pending_dirs.is_empty() && st.active_dirs == 0)
                };
                if done {
                    return Ok(());
                }
                continue;
            }

            last_activity_ms.store(scan_started.elapsed().as_millis() as u64, Ordering::Release);
            waiting_reply.store(true, Ordering::Release);
            let recv_res = ch.recv_packet();
            waiting_reply.store(false, Ordering::Release);
            let (ptype, payload) = match recv_res {
                Ok(pair) => pair,
                Err(e) => {
                    requeue_unfinished(&in_flight, &active_handles);
                    if cancel.is_stopping() {
                        return Err(ScanError::Cancelled);
                    }
                    if stalled.load(Ordering::Acquire) {
                        return Err(ScanError::Io {
                            path: PathBuf::from(root_str),
                            message: format!(
                                "SFTP scan stalled (no reply within {}s)",
                                stall_timeout.as_secs().max(1)
                            ),
                        });
                    }
                    return Err(ScanError::Io {
                        path: PathBuf::from(root_str),
                        message: e.to_string(),
                    });
                }
            };
            last_activity_ms.store(scan_started.elapsed().as_millis() as u64, Ordering::Release);
            let mut r = WireIn::new(&payload);
            let resp_id = r.u32().map_err(|e| ScanError::Io {
                path: PathBuf::from(root_str),
                message: e.to_string(),
            })?;
            let Some(req) = in_flight.remove(&resp_id) else {
                continue;
            };

            match req {
                BfsInFlight::OpenDir { dir_path } => match ptype {
                    SSH_FXP_HANDLE => {
                        let handle = r.bytes().map_err(|e| ScanError::Io {
                            path: PathBuf::from(&dir_path),
                            message: e.to_string(),
                        })?;
                        active_handles.push_back((dir_path, handle, 1));
                        if window < SFTP_BFS_MAX_WINDOW {
                            window = (window + 1).min(SFTP_BFS_MAX_WINDOW);
                        }
                    }
                    SSH_FXP_STATUS => {
                        let st = r.status().unwrap_or(SftpStatusError {
                            code: SSH_FX_PERMISSION_DENIED,
                            message: String::new(),
                        });
                        if st.code == SSH_FX_PERMISSION_DENIED {
                            if let Some(rel) = strip_root_prefix(root_str, &dir_path) {
                                let mut restricted = StreamScanEntry::dir(rel);
                                restricted.is_restricted = true;
                                let _ = sink_tx.send(BfsChannelEvent::Batch(vec![restricted]));
                            } else {
                                let _ = sink_tx.send(BfsChannelEvent::AccessDenied(PathBuf::from(
                                    &dir_path,
                                )));
                            }
                        }
                        finish_bfs_dir(queue);
                    }
                    _ => finish_bfs_dir(queue),
                },
                BfsInFlight::ReadDir { dir_path, handle } => {
                    let outstanding = in_flight.values().filter(|req| {
                        matches!(req, BfsInFlight::ReadDir { dir_path: other, .. } if other == &dir_path)
                    }).count();
                    let invalid = || ScanError::Io {
                        path: PathBuf::from(&dir_path),
                        message: io::ErrorKind::InvalidData.to_string(),
                    };
                    let count = match ptype {
                        SSH_FXP_NAME => r.u32().map_err(|_| invalid())? as usize,
                        SSH_FXP_STATUS => {
                            let status = r.status().map_err(|_| invalid())?;
                            if status.code == SSH_FX_PERMISSION_DENIED && !draining.contains(&dir_path) {
                                let _ = sink_tx.send(BfsChannelEvent::AccessDenied(PathBuf::from(&dir_path)));
                            } else if status.code != SSH_FX_EOF && !draining.contains(&dir_path) {
                                return Err(invalid());
                            }
                            0
                        }
                        _ => return Err(invalid()),
                    };
                    if count > r.rem() / 12 {
                        return Err(invalid());
                    }
                    if count == 0 {
                        draining.insert(dir_path.clone());
                    } else {
                        let mut batch = Vec::with_capacity(count);
                        let mut new_dirs = Vec::new();
                        for _ in 0..count {
                            let filename = r.string().map_err(|_| invalid())?;
                            r.bytes().map_err(|_| invalid())?;
                            let attrs = r.attrs().map_err(|_| invalid())?;
                            if filename == "." || filename == ".." || filename.is_empty() {
                                continue;
                            }
                            let child_full = join_posix_path(&dir_path, &filename);
                            let Some(rel) = strip_root_prefix(root_str, &child_full) else {
                                continue;
                            };
                            let is_symlink = attrs.is_symlink();
                            let is_dir = !is_symlink && attrs.is_dir();
                            let size = if is_dir { 0 } else { attrs.size.unwrap_or(0) };
                            let owner = attrs.uid.map(|u| u.to_string());
                            batch.push(StreamScanEntry {
                                relative_path: rel,
                                is_dir,
                                is_symlink,
                                is_cloud_only: false,
                                is_restricted: false,
                                allocated_bytes: if is_symlink { 0 } else { size },
                                logical_bytes: size,
                                file_id: None,
                                nlink: 1,
                                owner,
                            });
                            if is_dir {
                                new_dirs.push(child_full);
                            }
                        }
                        if !new_dirs.is_empty() {
                            let (lock, cv) = &**queue;
                            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                            for d in new_dirs {
                                if st.visited.insert(d.clone()) {
                                    st.pending_dirs.push_back(d);
                                }
                            }
                            cv.notify_all();
                        }
                        if !batch.is_empty() && sink_tx.send(BfsChannelEvent::Batch(batch)).is_err() {
                            return Err(ScanError::Cancelled);
                        }
                    }
                    if draining.contains(&dir_path) {
                        if outstanding == 0 {
                            draining.remove(&dir_path);
                            pending_closes.push_back((dir_path, handle));
                            finish_bfs_dir(queue);
                        }
                    } else {
                        let target = if count >= 32 { 4usize } else { 1 };
                        if outstanding < target {
                            active_handles.push_back((dir_path, handle, target - outstanding));
                        }
                    }
                }
                BfsInFlight::Close { .. } => {}
            }
        }
    }
}

struct BfsSharedState {
    pending_dirs: VecDeque<String>,
    visited: HashSet<String>,
    active_dirs: usize,
    done: bool,
}

enum BfsChannelEvent {
    Batch(Vec<StreamScanEntry>),
    AccessDenied(PathBuf),
}

fn finish_bfs_dir(queue: &Arc<(Mutex<BfsSharedState>, std::sync::Condvar)>) {
    let (lock, cv) = &**queue;
    let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
    st.active_dirs = st.active_dirs.saturating_sub(1);
    if st.active_dirs == 0 && st.pending_dirs.is_empty() {
        st.done = true;
    }
    cv.notify_all();
}

impl ScanDriver for SftpScanDriver {
    fn driver_name(&self) -> &str {
        "SFTP"
    }

    fn scan_stream(
        &self,
        root: &Path,
        cancel: &CancellationToken,
        sink: &mut dyn ScanSink,
    ) -> Result<(), ScanError> {
        let raw_root = root.to_string_lossy().into_owned();
        let trimmed_raw = raw_root.trim();
        let home_alias = classify_home_alias(trimmed_raw).map_err(|_| ScanError::InvalidPath {
            path: root.to_path_buf(),
        })?;
        let initial_root = if home_alias.is_some() {
            "/".to_string()
        } else {
            normalize_posix_path(trimmed_raw).map_err(|_| ScanError::InvalidPath {
                path: root.to_path_buf(),
            })?
        };

        // Open primary SFTP channel (reusing pre-resolved channel if cached) + up to
        // `desired_channels - 1` secondary channels with automatic fallback to 1 on `MaxSessions`.
        let mut primary = match self.cached_channel.lock().ok().and_then(|mut g| g.take()) {
            Some(ch) => ch,
            None => self.factory.open_channel().map_err(|e| ScanError::Io {
                path: PathBuf::from(&initial_root),
                message: format!("failed to open SFTP channel: {e}"),
            })?,
        };

        let root_str = if let Some(sub) = home_alias {
            let home = primary
                .realpath(".")
                .ok()
                .and_then(|p| normalize_posix_path(&p).ok())
                .unwrap_or(initial_root);
            if sub.is_empty() {
                home
            } else {
                normalize_posix_path(&join_posix_path(&home, &sub)).unwrap_or(home)
            }
        } else {
            initial_root
        };
        self.record_resolved_root(&root_str);

        let volume_stats = primary.statvfs(&root_str).ok().flatten();
        sink.set_metadata(StreamScanMetadata {
            protocol_mode: "SFTP".to_string(),
            volume_stats,
            is_admin: false,
            logical_size_only: true,
        });
        sink.report_current_path(&root_str);

        let mut initial_visited = HashSet::new();
        initial_visited.insert(root_str.clone());
        let mut initial_pending = VecDeque::new();
        initial_pending.push_back(root_str.clone());

        let shared = Arc::new((
            Mutex::new(BfsSharedState {
                pending_dirs: initial_pending,
                visited: initial_visited,
                active_dirs: 0,
                done: false,
            }),
            std::sync::Condvar::new(),
        ));

        let (tx, rx) = mpsc::sync_channel::<BfsChannelEvent>(64);
        let worker_errors: Arc<Mutex<Option<ScanError>>> = Arc::new(Mutex::new(None));
        let window_limit = self.initial_window;
        let scan_started = Instant::now();
        let stall_timeout = self.stall_timeout;
        let stall_timeout_ms = stall_timeout.as_millis().clamp(1, u64::MAX as u128) as u64;
        let stalled = Arc::new(AtomicBool::new(false));
        let scan_done = Arc::new(AtomicBool::new(false));

        let channel_killers: Arc<Mutex<Vec<Arc<dyn Fn() + Send + Sync>>>> =
            Arc::new(Mutex::new(Vec::new()));
        let worker_trackers: Arc<Mutex<Vec<(Arc<AtomicBool>, Arc<AtomicU64>)>>> =
            Arc::new(Mutex::new(Vec::with_capacity(self.desired_channels)));
        let mut handles = Vec::with_capacity(self.desired_channels);

        // Start primary channel immediately (zero upfront wait for secondary handshakes).
        if let Some(k) = primary.killer() {
            if let Ok(mut g) = channel_killers.lock() {
                g.push(k);
            }
        }
        {
            let waiting_reply = Arc::new(AtomicBool::new(false));
            let last_activity_ms = Arc::new(AtomicU64::new(0));
            if let Ok(mut g) = worker_trackers.lock() {
                g.push((Arc::clone(&waiting_reply), Arc::clone(&last_activity_ms)));
            }
            let factory = Arc::clone(&self.factory);
            let q = Arc::clone(&shared);
            let root_owned = root_str.clone();
            let cancel_clone = cancel.clone();
            let tx_clone = tx.clone();
            let err_slot = Arc::clone(&worker_errors);
            let stalled_clone = Arc::clone(&stalled);
            let killers_arc = Arc::clone(&channel_killers);
            handles.push(std::thread::spawn(move || {
                let mut retries = 0usize;
                loop {
                    match Self::run_channel_bfs(
                        &mut primary,
                        &root_owned,
                        window_limit,
                        &q,
                        &cancel_clone,
                        &tx_clone,
                        scan_started,
                        stall_timeout,
                        &stalled_clone,
                        &waiting_reply,
                        &last_activity_ms,
                    ) {
                        Ok(()) => break,
                        Err(err) => {
                            if !matches!(err, ScanError::Cancelled)
                                && !cancel_clone.is_stopping()
                                && !stalled_clone.load(Ordering::Acquire)
                                && retries < 3
                            {
                                retries += 1;
                                if let Ok(fresh) = factory.open_channel() {
                                    if let Some(k) = fresh.killer() {
                                        if let Ok(mut g) = killers_arc.lock() {
                                            g.push(k);
                                        }
                                    }
                                    primary = fresh;
                                    continue;
                                }
                            }
                            if let Ok(mut guard) = err_slot.lock() {
                                if guard.is_none() {
                                    *guard = Some(err);
                                }
                            }
                            let (lock, cv) = &*q;
                            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                            st.done = true;
                            cv.notify_all();
                            break;
                        }
                    }
                }
            }));
        }

        // Spawn auxiliary channels lazily in the background only once the BFS queue exposes
        // parallel directory work (never blocks primary startup, avoids wasted handshakes on
        // small/flat roots, and gracefully yields on server MaxSessions limits).
        for _ in 1..self.desired_channels {
            let factory = Arc::clone(&self.factory);
            let q = Arc::clone(&shared);
            let root_owned = root_str.clone();
            let cancel_clone = cancel.clone();
            let tx_clone = tx.clone();
            let err_slot = Arc::clone(&worker_errors);
            let stalled_clone = Arc::clone(&stalled);
            let done_flag = Arc::clone(&scan_done);
            let killers_arc = Arc::clone(&channel_killers);
            let trackers_arc = Arc::clone(&worker_trackers);
            handles.push(std::thread::spawn(move || {
                let should_connect = {
                    let (lock, cv) = &*q;
                    let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                    loop {
                        if st.done
                            || cancel_clone.is_stopping()
                            || done_flag.load(Ordering::Acquire)
                        {
                            break false;
                        }
                        if st.pending_dirs.len() >= 2 {
                            break true;
                        }
                        let (guard, _) = cv
                            .wait_timeout(st, Duration::from_millis(25))
                            .unwrap_or_else(|e| e.into_inner());
                        st = guard;
                    }
                };
                if !should_connect {
                    return;
                }
                let Ok(mut ch) = factory.open_channel() else {
                    return;
                };
                if cancel_clone.is_stopping() || done_flag.load(Ordering::Acquire) {
                    if let Some(k) = ch.killer() {
                        k();
                    }
                    return;
                }
                if let Some(k) = ch.killer() {
                    if let Ok(mut g) = killers_arc.lock() {
                        g.push(k);
                    }
                }
                let waiting_reply = Arc::new(AtomicBool::new(false));
                let last_activity_ms = Arc::new(AtomicU64::new(
                    scan_started.elapsed().as_millis() as u64,
                ));
                if let Ok(mut g) = trackers_arc.lock() {
                    g.push((Arc::clone(&waiting_reply), Arc::clone(&last_activity_ms)));
                }
                let mut aux_retries = 0usize;
                loop {
                    match Self::run_channel_bfs(
                        &mut ch,
                        &root_owned,
                        window_limit,
                        &q,
                        &cancel_clone,
                        &tx_clone,
                        scan_started,
                        stall_timeout,
                        &stalled_clone,
                        &waiting_reply,
                        &last_activity_ms,
                    ) {
                        Ok(()) => break,
                        Err(ScanError::Cancelled) => {
                            let _ = &err_slot;
                            break;
                        }
                        Err(_) => {
                            if cancel_clone.is_stopping()
                                || done_flag.load(Ordering::Acquire)
                                || stalled_clone.load(Ordering::Acquire)
                                || aux_retries >= 2
                            {
                                break;
                            }
                            aux_retries += 1;
                            let Ok(fresh) = factory.open_channel() else {
                                break;
                            };
                            if let Some(k) = fresh.killer() {
                                if let Ok(mut g) = killers_arc.lock() {
                                    g.push(k);
                                }
                            }
                            ch = fresh;
                        }
                    }
                }
            }));
        }
        drop(tx);

        // Cancel + stall watchdog killing blocked SFTP channels so worker `join()` never hangs.
        let watch_done = Arc::clone(&scan_done);
        let watch_cancel = cancel.clone();
        let watch_stalled = Arc::clone(&stalled);
        let watch_shared = Arc::clone(&shared);
        let watch_killers = Arc::clone(&channel_killers);
        let watch_trackers = Arc::clone(&worker_trackers);
        let watchdog = std::thread::spawn(move || {
            while !watch_done.load(Ordering::Acquire) {
                if watch_cancel.is_stopping() {
                    let killers: Vec<_> = watch_killers
                        .lock()
                        .map(|g| g.clone())
                        .unwrap_or_default();
                    for k in &killers {
                        k();
                    }
                    let (lock, cv) = &*watch_shared;
                    let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                    st.done = true;
                    cv.notify_all();
                    break;
                }
                let now_ms = scan_started.elapsed().as_millis() as u64;
                let any_stalled = watch_trackers
                    .lock()
                    .map(|g| {
                        g.iter().any(|(waiting, last_ms)| {
                            waiting.load(Ordering::Acquire)
                                && now_ms.saturating_sub(last_ms.load(Ordering::Acquire))
                                    >= stall_timeout_ms
                        })
                    })
                    .unwrap_or(false);
                if any_stalled {
                    watch_stalled.store(true, Ordering::Release);
                    let killers: Vec<_> = watch_killers
                        .lock()
                        .map(|g| g.clone())
                        .unwrap_or_default();
                    for k in &killers {
                        k();
                    }
                    let (lock, cv) = &*watch_shared;
                    let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                    st.done = true;
                    cv.notify_all();
                    break;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        });

        let mut sink_err: Option<ScanError> = None;
        for event in &rx {
            match event {
                BfsChannelEvent::Batch(entries) => {
                    if let Err(err) = sink.push_batch(&entries) {
                        sink_err = Some(err);
                        break;
                    }
                }
                BfsChannelEvent::AccessDenied(p) => {
                    sink.report_access_denied(p);
                }
            }
        }
        drop(rx);

        scan_done.store(true, Ordering::Release);
        if sink_err.is_some() || cancel.is_stopping() {
            let killers: Vec<_> = channel_killers
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();
            for k in &killers {
                k();
            }
        }

        // Wake any parked workers on early exit.
        {
            let (lock, cv) = &*shared;
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            st.done = true;
            cv.notify_all();
        }
        if cancel.is_stopping() {
            // Detach teardown when user cancelled so stuck secondary dials never delay cancel.
            let _ = std::thread::Builder::new()
                .name("troy-sftp-scan-reap".into())
                .spawn(move || {
                    for h in handles {
                        let _ = h.join();
                    }
                    let _ = watchdog.join();
                });
            if let Some(err) = sink_err {
                return Err(err);
            }
            return Err(ScanError::Cancelled);
        }
        for h in handles {
            let _ = h.join();
        }
        let _ = watchdog.join();

        if let Some(err) = sink_err {
            return Err(err);
        }
        if let Ok(mut guard) = worker_errors.lock() {
            if let Some(err) = guard.take() {
                return Err(err);
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// SSH/SFTP StorageOpsBackend (Read, Non-Seeking Write, Copy/Move, Tar Turbo, Delete, Preview)
// ---------------------------------------------------------------------------

/// Streaming SFTP reader using [`SftpWindowTuner`] (128 KiB pipelined chunks, no `Seek` required).
pub struct SftpReadStream {
    ch: PipelinedSftpChannel,
    handle: Vec<u8>,
    tuner: SftpWindowTuner,
    in_flight: HashMap<u32, (u64, usize, Instant)>,
    ready: BTreeMap<u64, Vec<u8>>,
    next_req_offset: u64,
    next_out_offset: u64,
    eof_offset: Option<u64>,
    current_buf: Vec<u8>,
    current_pos: usize,
    closed: bool,
}

impl SftpReadStream {
    pub fn open(mut ch: PipelinedSftpChannel, path: &str) -> io::Result<Self> {
        let known_size = ch.stat(path).ok().and_then(|a| a.size);
        let handle = ch
            .open(path, SSH_FXF_READ)
            .map_err(|e| io::Error::other(e.to_string()))?;
        Ok(Self {
            ch,
            handle,
            tuner: SftpWindowTuner::new(TransferLaneKind::Owned),
            in_flight: HashMap::new(),
            ready: BTreeMap::new(),
            next_req_offset: 0,
            next_out_offset: 0,
            eof_offset: known_size,
            current_buf: Vec::new(),
            current_pos: 0,
            closed: false,
        })
    }

    fn refill_pipeline(&mut self) -> io::Result<()> {
        let mut sent = false;
        while self.in_flight.len() < self.tuner.effective_max_in_flight() {
            let len = if let Some(eof) = self.eof_offset {
                if self.next_req_offset >= eof {
                    break;
                }
                ((eof - self.next_req_offset) as usize).min(self.tuner.chunk_bytes)
            } else {
                self.tuner.chunk_bytes
            };
            let id = self.ch.alloc_id();
            let mut w = WireOut::new();
            w.u32(id);
            w.bytes(&self.handle);
            w.u64(self.next_req_offset);
            w.u32(len as u32);
            self.ch
                .send_unflushed(SSH_FXP_READ, &w.into_vec())
                .map_err(anyhow_to_typed_io_error)?;
            self.in_flight
                .insert(id, (self.next_req_offset, len, Instant::now()));
            self.next_req_offset = self.next_req_offset.saturating_add(len as u64);
            sent = true;
        }
        if sent {
            self.ch.flush().map_err(anyhow_to_typed_io_error)?;
        }
        Ok(())
    }

    fn pump_one_reply(&mut self) -> io::Result<()> {
        let (ptype, payload) = self
            .ch
            .recv_packet()
            .map_err(anyhow_to_typed_io_error)?;
        let mut r = WireIn::new(&payload);
        let id = r.u32().map_err(anyhow_to_typed_io_error)?;
        let Some((off, req_len, sent_at)) = self.in_flight.remove(&id) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unexpected SFTP read reply id",
            ));
        };
        match ptype {
            SSH_FXP_DATA => {
                let data = r.bytes().map_err(anyhow_to_typed_io_error)?;
                if data.is_empty() {
                    self.eof_offset = Some(self.eof_offset.map_or(off, |e| e.min(off)));
                } else {
                    if data.len() == req_len {
                        self.tuner.on_full_chunk(sent_at.elapsed().as_millis() as u64);
                    } else {
                        self.tuner.on_short_read(data.len());
                    }
                    self.ready.insert(off, data);
                }
                Ok(())
            }
            SSH_FXP_STATUS => {
                let st = r.status().map_err(anyhow_to_typed_io_error)?;
                if st.code == SSH_FX_EOF {
                    self.eof_offset = Some(self.eof_offset.map_or(off, |e| e.min(off)));
                    Ok(())
                } else {
                    Err(sftp_status_to_io_error(&st))
                }
            }
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unexpected SFTP read packet {ptype}"),
            )),
        }
    }
}

impl Read for SftpReadStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            if self.current_pos < self.current_buf.len() {
                let avail = &self.current_buf[self.current_pos..];
                let take = avail.len().min(buf.len());
                buf[..take].copy_from_slice(&avail[..take]);
                self.current_pos += take;
                return Ok(take);
            }
            if let Some(chunk) = self.ready.remove(&self.next_out_offset) {
                self.next_out_offset = self.next_out_offset.saturating_add(chunk.len() as u64);
                self.current_buf = chunk;
                self.current_pos = 0;
                continue;
            }
            if self.eof_offset.is_some_and(|e| self.next_out_offset >= e)
                && self.in_flight.is_empty()
            {
                if !self.closed {
                    let _ = self.ch.close_handle(&self.handle);
                    self.closed = true;
                }
                return Ok(0);
            }
            self.refill_pipeline()?;
            if self.in_flight.is_empty() {
                if !self.closed {
                    let _ = self.ch.close_handle(&self.handle);
                    self.closed = true;
                }
                return Ok(0);
            }
            self.pump_one_reply()?;
        }
    }
}

impl Drop for SftpReadStream {
    fn drop(&mut self) {
        if !self.closed && !self.ch.poisoned {
            let _ = self.ch.close_handle(&self.handle);
            self.closed = true;
        }
    }
}

/// Non-seeking pipelined SFTP write stream writing to a temporary `.troy.<nonce>.part` sibling
/// using [`SftpWindowTuner`], atomically committing via `posix-rename@openssh.com` on [`Self::commit`]
/// and cleaning up the `.part` file on [`Self::abort`] or [`Drop`].
pub struct SftpWriteStream {
    ch: PipelinedSftpChannel,
    handle: Option<Vec<u8>>,
    part_path: String,
    final_path: String,
    tuner: SftpWindowTuner,
    in_flight: HashMap<u32, (usize, Instant)>,
    next_offset: u64,
    buffer: Vec<u8>,
    finalized: bool,
}

impl SftpWriteStream {
    pub fn create(mut ch: PipelinedSftpChannel, final_path: String) -> io::Result<Self> {
        if let Some((parent, _)) = final_path.rsplit_once('/') {
            if !parent.is_empty() {
                ch.mkdir_all(parent)
                    .map_err(|e| io::Error::other(e.to_string()))?;
            }
        }
        let mut nonce = [0u8; 8];
        OsRng.fill_bytes(&mut nonce);
        let hex: String = nonce.iter().map(|b| format!("{b:02x}")).collect();
        let part_path = format!("{final_path}.troy.{hex}.part");
        let handle = ch
            .open(&part_path, SSH_FXF_WRITE | SSH_FXF_CREAT | SSH_FXF_EXCL)
            .or_else(|_| ch.open(&part_path, SSH_FXF_WRITE | SSH_FXF_CREAT | SSH_FXF_TRUNC))
            .map_err(|e| io::Error::other(e.to_string()))?;
        Ok(Self {
            ch,
            handle: Some(handle),
            part_path,
            final_path,
            tuner: SftpWindowTuner::new(TransferLaneKind::Owned),
            in_flight: HashMap::new(),
            next_offset: 0,
            buffer: Vec::with_capacity(64 * 1024),
            finalized: false,
        })
    }

    fn flush_chunk(&mut self, data: &[u8]) -> io::Result<()> {
        let Some(handle) = self.handle.clone() else {
            return Err(io::Error::other("SFTP write stream already closed"));
        };
        let id = self.ch.alloc_id();
        let mut w = WireOut::new();
        w.u32(id);
        w.bytes(&handle);
        w.u64(self.next_offset);
        w.bytes(data);
        self.ch
            .send_unflushed(SSH_FXP_WRITE, &w.into_vec())
            .map_err(anyhow_to_typed_io_error)?;
        self.in_flight.insert(id, (data.len(), Instant::now()));
        self.next_offset = self.next_offset.saturating_add(data.len() as u64);

        if self.in_flight.len() >= self.tuner.effective_max_in_flight() {
            self.ch.flush().map_err(anyhow_to_typed_io_error)?;
            self.recv_one_ack()?;
        }
        Ok(())
    }

    fn recv_one_ack(&mut self) -> io::Result<()> {
        let (ptype, payload) = self
            .ch
            .recv_packet()
            .map_err(anyhow_to_typed_io_error)?;
        if ptype != SSH_FXP_STATUS {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unexpected SFTP write reply {ptype}"),
            ));
        }
        let mut r = WireIn::new(&payload);
        let id = r.u32().map_err(anyhow_to_typed_io_error)?;
        let Some((_, sent_at)) = self.in_flight.remove(&id) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "mismatched SFTP write ack id",
            ));
        };
        let st = r.status().map_err(anyhow_to_typed_io_error)?;
        if st.code != SSH_FX_OK {
            return Err(sftp_status_to_io_error(&st));
        }
        self.tuner.on_full_chunk(sent_at.elapsed().as_millis() as u64);
        Ok(())
    }

    fn drain_all_acks(&mut self) -> io::Result<()> {
        if !self.buffer.is_empty() {
            let pending = std::mem::take(&mut self.buffer);
            self.flush_chunk(&pending)?;
        }
        if !self.in_flight.is_empty() {
            self.ch.flush().map_err(anyhow_to_typed_io_error)?;
        }
        while !self.in_flight.is_empty() {
            self.recv_one_ack()?;
        }
        Ok(())
    }
}

impl Write for SftpWriteStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut offset = 0usize;
        while offset < buf.len() {
            let target = self.tuner.chunk_bytes;
            let space = target.saturating_sub(self.buffer.len());
            let take = space.min(buf.len() - offset);
            self.buffer.extend_from_slice(&buf[offset..offset + take]);
            offset += take;
            if self.buffer.len() >= target {
                let full = std::mem::take(&mut self.buffer);
                self.flush_chunk(&full)?;
            }
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.drain_all_acks()
    }
}

impl StorageWriteStream for SftpWriteStream {
    fn commit(mut self: Box<Self>) -> io::Result<()> {
        self.finalized = true;
        self.drain_all_acks()?;
        if let Some(h) = self.handle.take() {
            self.ch
                .close_handle(&h)
                .map_err(|e| io::Error::other(e.to_string()))?;
        }
        self.ch
            .posix_rename(&self.part_path, &self.final_path)
            .map_err(|e| io::Error::other(e.to_string()))?;
        Ok(())
    }

    fn abort(mut self: Box<Self>) -> io::Result<()> {
        self.finalized = true;
        if let Some(h) = self.handle.take() {
            let _ = self.ch.close_handle(&h);
        }
        let _ = self.ch.delete_pipelined_batch(&[(self.part_path.clone(), false)]);
        Ok(())
    }
}

impl Drop for SftpWriteStream {
    fn drop(&mut self) {
        if !self.finalized {
            if let Some(h) = self.handle.take() {
                let _ = self.ch.close_handle(&h);
            }
            if !self.ch.poisoned {
                let _ = self
                    .ch
                    .delete_pipelined_batch(&[(self.part_path.clone(), false)]);
            }
        }
    }
}

/// Decides whether a batch of SSH/SFTP files should use the streaming `tar` fast path
/// (reusing QUASAR's [`crate::sftp_tar_stream::decide_tar_stream`] heuristic).
#[must_use]
pub fn should_use_tar_stream_batch(files: &[(String, u64)], is_resume: bool) -> TarStreamDecision {
    decide_tar_stream(files, is_resume)
}

/// Builds a read-only remote POSIX `tar` pack command for streaming small-file downloads over SSH.
#[must_use]
pub fn build_ssh_tar_pack_command(root: &str, relative_paths: &[String], use_gzip: bool) -> String {
    let flag = if use_gzip { "-czf" } else { "-cf" };
    let mut cmd = format!(
        "sh -c 'export LC_ALL=C; root=$1; shift; exec tar -C \"$root\" {flag} - -- \"$@\"' _ {}",
        posix_shell_quote(root)
    );
    for rel in relative_paths {
        cmd.push(' ');
        cmd.push_str(&posix_shell_quote(rel));
    }
    cmd
}

/// Builds a remote POSIX `tar` extract command for streaming small-file uploads over SSH.
#[must_use]
pub fn build_ssh_tar_unpack_command(dest_dir: &str, use_gzip: bool) -> String {
    let flag = if use_gzip { "-xzf" } else { "-xf" };
    let q = posix_shell_quote(dest_dir);
    format!("sh -c 'export LC_ALL=C; mkdir -p -- \"$1\" && tar -C \"$1\" {flag} -' _ {q}")
}

/// SSH + SFTP implementation of [`troy_platform::StorageOpsBackend`].
pub struct SshSftpStorageBackend {
    label: String,
    endpoint: QuasarEndpoint,
    factory: Arc<dyn SftpChannelFactory>,
    exec: Option<Arc<dyn SshExecTransport>>,
    reveal_sink: Option<Arc<dyn Fn(RevealRequest) + Send + Sync>>,
    cached_channel: Mutex<Option<PipelinedSftpChannel>>,
}

impl SshSftpStorageBackend {
    #[must_use]
    pub fn new(
        label: impl Into<String>,
        endpoint: QuasarEndpoint,
        factory: Arc<dyn SftpChannelFactory>,
        exec: Option<Arc<dyn SshExecTransport>>,
        reveal_sink: Option<Arc<dyn Fn(RevealRequest) + Send + Sync>>,
    ) -> Self {
        Self {
            label: label.into(),
            endpoint,
            factory,
            exec,
            reveal_sink,
            cached_channel: Mutex::new(None),
        }
    }

    /// Runs `op` against a persistent warm [`PipelinedSftpChannel`], keeping the channel open
    /// across metadata/preview/delete/rename operations and transparently reconnecting once if a
    /// reused idle channel was dropped server-side.
    fn with_cached_channel<T, F>(&self, mut op: F) -> Result<T>
    where
        F: FnMut(&mut PipelinedSftpChannel) -> Result<T>,
    {
        let existing = self
            .cached_channel
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .filter(|ch| !ch.is_poisoned());

        if let Some(mut ch) = existing {
            match op(&mut ch) {
                Ok(val) => {
                    if !ch.is_poisoned() {
                        let mut guard = self
                            .cached_channel
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        if guard.is_none() {
                            *guard = Some(ch);
                        }
                    }
                    return Ok(val);
                }
                Err(err) => {
                    // Genuine SFTP status error on a healthy channel: return directly and keep
                    // the warm channel cached instead of reconnecting unnecessarily.
                    if !ch.is_poisoned() && err.downcast_ref::<SftpStatusError>().is_some() {
                        let mut guard = self
                            .cached_channel
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        if guard.is_none() {
                            *guard = Some(ch);
                        }
                        return Err(err);
                    }
                    drop(ch);
                }
            }
        }

        let mut ch = self.factory.open_channel()?;
        let res = op(&mut ch);
        if !ch.is_poisoned() {
            let mut guard = self
                .cached_channel
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if guard.is_none() {
                *guard = Some(ch);
            }
        }
        res
    }

    /// Recursively collects post-order `(path, is_dir)` pairs for safe deletion without following symlinks.
    fn collect_post_order_delete_list(
        ch: &mut PipelinedSftpChannel,
        root: &str,
    ) -> Result<Vec<(String, bool)>> {
        let attrs = ch.lstat(root)?;
        if attrs.is_symlink() || !attrs.is_dir() {
            return Ok(vec![(root.to_string(), false)]);
        }

        let mut stack = vec![root.to_string()];
        let mut files: Vec<(String, bool)> = Vec::new();
        let mut dirs_preorder: Vec<String> = Vec::new();
        let mut visited: HashSet<String> = HashSet::new();
        visited.insert(root.to_string());

        while let Some(dir) = stack.pop() {
            dirs_preorder.push(dir.clone());
            let open_id = ch.send_opendir(&dir)?;
            ch.flush()?;
            let (ptype, payload) = ch.recv_packet()?;
            let mut r = WireIn::new(&payload);
            if r.u32()? != open_id {
                bail!("mismatched opendir id during delete walk");
            }
            let handle = match ptype {
                SSH_FXP_HANDLE => r.bytes()?,
                SSH_FXP_STATUS => return Err(anyhow::Error::new(r.status()?)),
                _ => bail!("unexpected opendir packet {ptype}"),
            };

            loop {
                let rd_id = ch.send_readdir(&handle)?;
                ch.flush()?;
                let (pt, pl) = ch.recv_packet()?;
                let mut rr = WireIn::new(&pl);
                if rr.u32()? != rd_id {
                    let _ = ch.close_handle(&handle);
                    bail!("mismatched readdir id during delete walk");
                }
                match pt {
                    SSH_FXP_NAME => {
                        let count = rr.u32()? as usize;
                        if count == 0 {
                            break;
                        }
                        for _ in 0..count {
                            let name = rr.string()?;
                            let _long = rr.string()?;
                            let a = rr.attrs()?;
                            if name == "." || name == ".." || name.is_empty() {
                                continue;
                            }
                            let full = join_posix_path(&dir, &name);
                            if a.is_symlink() || !a.is_dir() {
                                files.push((full, false));
                            } else if visited.insert(full.clone()) {
                                stack.push(full);
                            }
                        }
                    }
                    SSH_FXP_STATUS => {
                        let st = rr.status()?;
                        if st.code == SSH_FX_EOF {
                            break;
                        }
                        let _ = ch.close_handle(&handle);
                        return Err(anyhow::Error::new(st));
                    }
                    _ => {
                        let _ = ch.close_handle(&handle);
                        bail!("unexpected readdir packet {pt}");
                    }
                }
            }
            let _ = ch.close_handle(&handle);
        }

        // Post-order: all files first, then directories deepest-first.
        dirs_preorder.reverse();
        for d in dirs_preorder {
            files.push((d, true));
        }
        Ok(files)
    }

    /// Recursively walks a source directory on SFTP (never following symlinks) for backup/archive.
    fn walk_sftp_dir(
        ch: &mut PipelinedSftpChannel,
        src_root: &str,
        rel_root: &Path,
    ) -> io::Result<Vec<StorageWalkEntry>> {
        let mut out = Vec::new();
        let mut stack = vec![(src_root.to_string(), rel_root.to_path_buf())];
        let mut visited = HashSet::new();
        visited.insert(src_root.to_string());

        while let Some((cur_dir, cur_rel)) = stack.pop() {
            let open_id = ch
                .send_opendir(&cur_dir)
                .map_err(anyhow_to_typed_io_error)?;
            ch.flush().map_err(anyhow_to_typed_io_error)?;
            let (pt, pl) = ch.recv_packet().map_err(anyhow_to_typed_io_error)?;
            let mut r = WireIn::new(&pl);
            let reply_id = r.u32().map_err(anyhow_to_typed_io_error)?;
            if reply_id != open_id {
                ch.poisoned = true;
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "SFTP opendir request_id mismatch: expected {open_id}, got {reply_id}"
                    ),
                ));
            }
            let handle = match pt {
                SSH_FXP_HANDLE => r.bytes().map_err(anyhow_to_typed_io_error)?,
                SSH_FXP_STATUS => {
                    let st = r.status().map_err(anyhow_to_typed_io_error)?;
                    if st.code == SSH_FX_PERMISSION_DENIED && cur_dir != src_root {
                        continue;
                    }
                    return Err(sftp_status_to_io_error(&st));
                }
                _ => {
                    ch.poisoned = true;
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "unexpected opendir reply",
                    ));
                }
            };

            loop {
                let rd_id = ch
                    .send_readdir(&handle)
                    .map_err(anyhow_to_typed_io_error)?;
                ch.flush().map_err(anyhow_to_typed_io_error)?;
                let (rpt, rpl) = ch.recv_packet().map_err(anyhow_to_typed_io_error)?;
                let mut rr = WireIn::new(&rpl);
                let rd_reply_id = rr.u32().map_err(anyhow_to_typed_io_error)?;
                if rd_reply_id != rd_id {
                    ch.poisoned = true;
                    let _ = ch.close_handle(&handle);
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "SFTP readdir request_id mismatch: expected {rd_id}, got {rd_reply_id}"
                        ),
                    ));
                }
                match rpt {
                    SSH_FXP_NAME => {
                        let count = rr.u32().map_err(anyhow_to_typed_io_error)? as usize;
                        if count == 0 {
                            break;
                        }
                        for _ in 0..count {
                            let name = rr.string().map_err(anyhow_to_typed_io_error)?;
                            let _ = rr.string().map_err(anyhow_to_typed_io_error)?;
                            let attrs = rr.attrs().map_err(anyhow_to_typed_io_error)?;
                            if name == "." || name == ".." || name.is_empty() || attrs.is_symlink()
                            {
                                continue;
                            }
                            let child_full = join_posix_path(&cur_dir, &name);
                            let cur_rel_str = cur_rel.to_string_lossy().replace('\\', "/");
                            let cur_rel_trimmed = cur_rel_str.trim_end_matches('/');
                            let child_rel = if cur_rel_trimmed.is_empty() {
                                PathBuf::from(&name)
                            } else {
                                PathBuf::from(format!("{cur_rel_trimmed}/{name}"))
                            };
                            if attrs.is_dir() {
                                if visited.insert(child_full.clone()) {
                                    stack.push((child_full, child_rel));
                                }
                            } else {
                                out.push(StorageWalkEntry {
                                    source_path: PathBuf::from(child_full),
                                    relative_path: child_rel,
                                    size_bytes: attrs.size.unwrap_or(0),
                                    is_dir: false,
                                });
                            }
                        }
                    }
                    SSH_FXP_STATUS => {
                        let st = rr.status().map_err(anyhow_to_typed_io_error)?;
                        if st.code == SSH_FX_EOF {
                            break;
                        }
                        let _ = ch.close_handle(&handle);
                        if st.code == SSH_FX_PERMISSION_DENIED && cur_dir != src_root {
                            break;
                        }
                        return Err(sftp_status_to_io_error(&st));
                    }
                    _ => {
                        ch.poisoned = true;
                        let _ = ch.close_handle(&handle);
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "unexpected readdir reply",
                        ));
                    }
                }
            }
            let _ = ch.close_handle(&handle);
        }
        Ok(out)
    }
}

impl StorageOpsBackend for SshSftpStorageBackend {
    fn backend_label(&self) -> &str {
        &self.label
    }

    fn probe_free_space(&self, path: &Path) -> io::Result<Option<u64>> {
        let norm = normalize_posix_path(&path.to_string_lossy())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        if let Ok(Some(stats)) = self.with_cached_channel(|ch| ch.statvfs(&norm)) {
            return Ok(Some(stats.free_bytes));
        }
        if let Some(exec) = &self.exec {
            let cancel = AtomicBool::new(false);
            let cmd = format!(
                "sh -c 'export LC_ALL=C; df -Pk -- \"$1\" 2>/dev/null | tail -n 1' _ {}",
                posix_shell_quote(&norm)
            );
            if let Ok((0, stdout, _)) = exec.run_exec_buffered(&cmd, 4096, &cancel) {
                if let Some(stats) = parse_df_pk_line(&String::from_utf8_lossy(&stdout)) {
                    return Ok(Some(stats.free_bytes));
                }
            }
        }
        Ok(None)
    }

    fn open_read(&self, path: &Path) -> io::Result<Box<dyn Read + Send>> {
        let norm = normalize_posix_path(&path.to_string_lossy())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        let ch = self
            .factory
            .open_channel()
            .map_err(|e| io::Error::other(e.to_string()))?;
        Ok(Box::new(SftpReadStream::open(ch, &norm)?))
    }

    fn create_write_stream(
        &self,
        path: &Path,
        _expected_size: Option<u64>,
    ) -> io::Result<Box<dyn StorageWriteStream>> {
        let norm = normalize_posix_path(&path.to_string_lossy())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        let ch = self
            .factory
            .open_channel()
            .map_err(|e| io::Error::other(e.to_string()))?;
        Ok(Box::new(SftpWriteStream::create(ch, norm)?))
    }

    fn mkdir_all(&self, path: &Path) -> io::Result<()> {
        let norm = normalize_posix_path(&path.to_string_lossy())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        self.with_cached_channel(|ch| ch.mkdir_all(&norm))
            .map_err(|e| io::Error::other(e.to_string()))
    }

    fn verify_target(
        &self,
        path: &Path,
        _expected_size: Option<u64>,
    ) -> io::Result<TargetVerification> {
        let norm = normalize_posix_path(&path.to_string_lossy())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        match self.with_cached_channel(|ch| ch.stat(&norm)) {
            Ok(attrs) => Ok(TargetVerification {
                exists: true,
                size_bytes: attrs.size.unwrap_or(0),
                checksum_or_etag: None,
            }),
            Err(e)
                if e.downcast_ref::<SftpStatusError>()
                    .is_some_and(|s| s.code == SSH_FX_NO_SUCH_FILE) =>
            {
                Ok(TargetVerification {
                    exists: false,
                    size_bytes: 0,
                    checksum_or_etag: None,
                })
            }
            Err(e) => Err(io::Error::other(e.to_string())),
        }
    }

    fn try_server_side_copy_or_move(
        &self,
        src: &Path,
        dst: &Path,
        is_move: bool,
    ) -> io::Result<ServerSideTransferOutcome> {
        let src_norm = normalize_posix_path(&src.to_string_lossy())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        let dst_norm = normalize_posix_path(&dst.to_string_lossy())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;

        if is_move {
            // Fast path 1: O(1) SFTP `posix-rename@openssh.com` / `SSH_FXP_RENAME`.
            if self
                .with_cached_channel(|ch| {
                    if let Some((parent, _)) = dst_norm.rsplit_once('/') {
                        if !parent.is_empty() {
                            let _ = ch.mkdir_all(parent);
                        }
                    }
                    ch.posix_rename(&src_norm, &dst_norm)
                })
                .is_ok()
            {
                return Ok(ServerSideTransferOutcome::Completed);
            }
            // Fast path 2: SSH `mv -f -- <src> <dst>` (handles cross-mount rename on same host).
            if let Some(exec) = &self.exec {
                let parent = dst_norm
                    .rsplit_once('/')
                    .map(|(p, _)| if p.is_empty() { "/" } else { p })
                    .unwrap_or("/");
                let cmd = format!(
                    "sh -c 'export LC_ALL=C; mkdir -p -- \"$1\" && mv -f -- \"$2\" \"$3\"' _ {} {} {}",
                    posix_shell_quote(parent),
                    posix_shell_quote(&src_norm),
                    posix_shell_quote(&dst_norm),
                );
                let cancel = AtomicBool::new(false);
                if let Ok((0, _, _)) = exec.run_exec_buffered(&cmd, 4096, &cancel) {
                    return Ok(ServerSideTransferOutcome::Completed);
                }
            }
            return Ok(ServerSideTransferOutcome::Unsupported);
        }

        // Server-side copy via SSH `cp -a -- <src> <dst>` when `exec` is available.
        if let Some(exec) = &self.exec {
            let parent = dst_norm
                .rsplit_once('/')
                .map(|(p, _)| if p.is_empty() { "/" } else { p })
                .unwrap_or("/");
            let cmd = format!(
                "sh -c 'export LC_ALL=C; mkdir -p -- \"$1\" && cp -a -- \"$2\" \"$3\"' _ {} {} {}",
                posix_shell_quote(parent),
                posix_shell_quote(&src_norm),
                posix_shell_quote(&dst_norm),
            );
            let cancel = AtomicBool::new(false);
            if let Ok((0, _, _)) = exec.run_exec_buffered(&cmd, 4096, &cancel) {
                return Ok(ServerSideTransferOutcome::Completed);
            }
        }
        Ok(ServerSideTransferOutcome::Unsupported)
    }

    fn delete_batch(&self, paths: &[(PathBuf, u64)], _mode: DeleteMode) -> DeleteBatchReport {
        let mut report = DeleteBatchReport::default();

        for (path, bytes) in paths {
            let raw = path.to_string_lossy();
            if let Err(reason) = check_protected_posix_path(&raw) {
                report.failed.push((path.clone(), reason));
                continue;
            }
            let norm = match normalize_posix_path(&raw) {
                Ok(n) => n,
                Err(reason) => {
                    report.failed.push((path.clone(), reason));
                    continue;
                }
            };
            let res = self.with_cached_channel(|ch| {
                let post_order = Self::collect_post_order_delete_list(ch, &norm)?;
                let outcomes = ch.delete_pipelined_batch(&post_order);
                if let Some(err) = outcomes.into_iter().find_map(|(_, r)| r.err()) {
                    return Err(err);
                }
                Ok(())
            });
            match res {
                Ok(()) => {
                    report.succeeded.push(path.clone());
                    report.total_freed_bytes = report.total_freed_bytes.saturating_add(*bytes);
                }
                Err(err) => {
                    report.failed.push((path.clone(), err.to_string()));
                }
            }
        }
        report
    }

    fn preview_head_16k(&self, path: &Path) -> io::Result<Vec<u8>> {
        let norm = normalize_posix_path(&path.to_string_lossy())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        self.with_cached_channel(|ch| ch.read_head(&norm, PREVIEW_HEAD_BYTES))
            .map_err(|e| io::Error::other(e.to_string()))
    }

    fn reveal_in_host(&self, path: &Path) -> Result<(), String> {
        let norm = normalize_posix_path(&path.to_string_lossy())?;
        if let Some(sink) = &self.reveal_sink {
            sink(RevealRequest {
                protocol: self.endpoint.protocol(),
                endpoint: self.endpoint.clone(),
                path: PathBuf::from(&norm),
                remote_path: norm,
            });
            Ok(())
        } else {
            Err("host reveal bridge not attached".to_string())
        }
    }

    fn is_protected_path(&self, path: &Path) -> Result<(), String> {
        check_protected_posix_path(&path.to_string_lossy())
    }

    fn walk_source(&self, source: &BackupSourceItem) -> io::Result<Vec<StorageWalkEntry>> {
        let norm = normalize_posix_path(&source.path.to_string_lossy())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        if !source.is_dir {
            let size = self
                .verify_target(&source.path, None)
                .ok()
                .filter(|v| v.exists)
                .map_or(source.allocated_bytes, |v| v.size_bytes);
            return Ok(vec![StorageWalkEntry {
                source_path: PathBuf::from(norm),
                relative_path: PathBuf::from(&source.name),
                size_bytes: size,
                is_dir: false,
            }]);
        }
        self.with_cached_channel(|ch| {
            Self::walk_sftp_dir(ch, &norm, Path::new(&source.name)).map_err(anyhow::Error::from)
        })
        .map_err(|e| io::Error::other(e.to_string()))
    }
}

/// Convenience helper returning the protocol badge for an SSH/SFTP endpoint.
#[must_use]
pub const fn ssh_or_sftp_protocol(allow_exec: bool) -> AuditProtocol {
    if allow_exec {
        AuditProtocol::Ssh
    } else {
        AuditProtocol::Sftp
    }
}

// ---------------------------------------------------------------------------
// 20-thread-safe Unit & Mock/Loopback Integration Tests
// ---------------------------------------------------------------------------


