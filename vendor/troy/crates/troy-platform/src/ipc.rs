//! Length-prefixed `postcard` IPC framing and privileged helper abstraction.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crossbeam_channel::Sender;
use serde::de::DeserializeOwned;
use serde::Serialize;
use troy_model::{HelperRequest, ScanStreamEvent};
use troy_scanner::CancellationToken;

/// Maximum allowed IPC frame payload size (16 MiB).
pub const MAX_IPC_FRAME_BYTES: usize = 16 * 1024 * 1024;

/// Default Linux PolicyKit helper install path.
pub const LINUX_HELPER_PATH: &str = "/usr/libexec/troy-disk-helper";

/// Windows Named Pipe SDDL allowing SYSTEM, Administrators, and the creating owner.
pub const WINDOWS_PIPE_SDDL: &str = "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;OW)";

/// Serializes `msg` with `postcard` and writes a 4-byte little-endian length prefix
/// followed by the payload bytes.
///
/// # Errors
///
/// Returns an error if serialization fails, the payload exceeds
/// [`MAX_IPC_FRAME_BYTES`], or the underlying writer fails.
pub fn write_frame<T: Serialize, W: Write>(writer: &mut W, msg: &T) -> Result<(), String> {
    let payload = postcard::to_allocvec(msg).map_err(|e| format!("IPC serialize error: {e}"))?;
    if payload.len() > MAX_IPC_FRAME_BYTES {
        return Err(format!(
            "IPC frame too large: {} bytes (max {MAX_IPC_FRAME_BYTES})",
            payload.len()
        ));
    }
    let len_bytes = (payload.len() as u32).to_le_bytes();
    writer
        .write_all(&len_bytes)
        .map_err(|e| format!("IPC write header error: {e}"))?;
    writer
        .write_all(&payload)
        .map_err(|e| format!("IPC write payload error: {e}"))?;
    writer
        .flush()
        .map_err(|e| format!("IPC flush error: {e}"))?;
    Ok(())
}

/// Reads a single length-prefixed `postcard` frame from `reader`.
///
/// Returns `Ok(None)` on a clean EOF before the first header byte.
///
/// # Errors
///
/// Returns an error on truncated headers/payloads, frames larger than
/// [`MAX_IPC_FRAME_BYTES`], I/O failures, or `postcard` deserialization errors.
pub fn read_frame<T: DeserializeOwned, R: Read>(reader: &mut R) -> Result<Option<T>, String> {
    let mut header = [0u8; 4];
    match reader.read(&mut header[..1]) {
        Ok(0) => return Ok(None),
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(format!("IPC read header error: {e}")),
    }
    reader
        .read_exact(&mut header[1..])
        .map_err(|e| format!("truncated IPC frame header: {e}"))?;

    let len = u32::from_le_bytes(header) as usize;
    if len > MAX_IPC_FRAME_BYTES {
        return Err(format!(
            "IPC frame exceeds limit: {len} bytes (max {MAX_IPC_FRAME_BYTES})"
        ));
    }

    let mut payload = vec![0u8; len];
    reader
        .read_exact(&mut payload)
        .map_err(|e| format!("truncated IPC frame payload: {e}"))?;

    let msg = postcard::from_bytes(&payload).map_err(|e| format!("IPC deserialize error: {e}"))?;
    Ok(Some(msg))
}

/// Pure description of an OS elevation command used to launch `troy-disk-helper`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElevationCommandSpec {
    pub program: String,
    pub args: Vec<String>,
    pub ipc_endpoint: String,
    pub security_descriptor: Option<String>,
}

impl ElevationCommandSpec {
    /// Generates a deterministic Windows Named Pipe path for `session_id`.
    #[must_use]
    pub fn windows_pipe_name(session_id: u64) -> String {
        format!(r"\\.\pipe\troy-disk-helper-{session_id}")
    }

    /// Builds a Windows UAC `runas` elevation command specification with a
    /// restricted Named Pipe DACL.
    #[must_use]
    pub fn for_windows(helper_exe: &Path, pipe_name: &str) -> Self {
        Self {
            program: helper_exe.to_string_lossy().into_owned(),
            args: vec![
                "--pipe".to_string(),
                pipe_name.to_string(),
                "--sddl".to_string(),
                WINDOWS_PIPE_SDDL.to_string(),
            ],
            ipc_endpoint: pipe_name.to_string(),
            security_descriptor: Some(WINDOWS_PIPE_SDDL.to_string()),
        }
    }

    /// Builds a Linux PolicyKit (`pkexec`) command specification.
    #[must_use]
    pub fn for_linux(helper_exe: &Path, socket_path: &str) -> Self {
        Self {
            program: "pkexec".to_string(),
            args: vec![
                helper_exe.to_string_lossy().into_owned(),
                "--socket".to_string(),
                socket_path.to_string(),
            ],
            ipc_endpoint: socket_path.to_string(),
            security_descriptor: None,
        }
    }
}

/// Abstraction over the read-only privileged helper process.
pub trait PrivilegeHelper: Send + Sync {
    /// Sends `req` to the helper and streams events into `tx` until completion,
    /// error, or cancellation via `cancel`.
    ///
    /// # Errors
    ///
    /// Returns an error if the helper cannot be launched or the IPC channel fails.
    fn scan_privileged(
        &self,
        req: HelperRequest,
        tx: Sender<ScanStreamEvent>,
        cancel: CancellationToken,
    ) -> Result<(), String>;
}

/// Deterministic in-memory [`PrivilegeHelper`] for unit and UI tests.
#[derive(Debug, Clone)]
pub struct MockPrivilegeHelper {
    events: Vec<ScanStreamEvent>,
    error: Option<String>,
}

impl MockPrivilegeHelper {
    /// Creates a mock helper emitting `events` in order.
    #[must_use]
    pub fn with_events(events: Vec<ScanStreamEvent>) -> Self {
        Self {
            events,
            error: None,
        }
    }

    /// Creates a mock helper that returns `error` immediately.
    #[must_use]
    pub fn failing(error: impl Into<String>) -> Self {
        Self {
            events: Vec::new(),
            error: Some(error.into()),
        }
    }
}

impl PrivilegeHelper for MockPrivilegeHelper {
    fn scan_privileged(
        &self,
        _req: HelperRequest,
        tx: Sender<ScanStreamEvent>,
        cancel: CancellationToken,
    ) -> Result<(), String> {
        if let Some(err) = &self.error {
            return Err(err.clone());
        }
        for ev in &self.events {
            if cancel.is_cancelled() {
                let _ = tx.send(ScanStreamEvent::Cancelled { request_id: 0 });
                return Ok(());
            }
            tx.send(ev.clone())
                .map_err(|e| format!("channel closed: {e}"))?;
        }
        Ok(())
    }
}

/// [`PrivilegeHelper`] backed by a local `troy-disk-helper --stdio-ipc` subprocess.
#[derive(Debug, Clone)]
pub struct SubprocessPrivilegeHelper {
    helper_exe: PathBuf,
}

impl SubprocessPrivilegeHelper {
    /// Creates a subprocess helper pointing to `helper_exe`.
    #[must_use]
    pub fn new(helper_exe: impl Into<PathBuf>) -> Self {
        Self {
            helper_exe: helper_exe.into(),
        }
    }

    /// Returns the configured helper executable path.
    #[must_use]
    pub fn helper_exe(&self) -> &Path {
        &self.helper_exe
    }
}

fn drive_ipc_session<R: Read, W: Write>(
    req: &HelperRequest,
    reader: &mut R,
    writer: &mut W,
    tx: &Sender<ScanStreamEvent>,
    cancel: &CancellationToken,
) -> Result<(), String> {
    let req_id = match req {
        HelperRequest::ScanPath { request_id, .. }
        | HelperRequest::Cancel { request_id }
        | HelperRequest::GetVolumeStats { request_id, .. } => *request_id,
    };

    write_frame(writer, req)?;

    let mut sent_cancel = false;
    while let Some(ev) = read_frame::<ScanStreamEvent, _>(reader)? {
        let is_terminal = matches!(
            ev,
            ScanStreamEvent::Completed { .. }
                | ScanStreamEvent::Error { .. }
                | ScanStreamEvent::Cancelled { .. }
        );
        let _ = tx.send(ev);
        if is_terminal {
            break;
        }
        if cancel.is_cancelled() && !sent_cancel {
            sent_cancel = true;
            let _ = write_frame(writer, &HelperRequest::Cancel { request_id: req_id });
        }
    }
    Ok(())
}

impl PrivilegeHelper for SubprocessPrivilegeHelper {
    fn scan_privileged(
        &self,
        req: HelperRequest,
        tx: Sender<ScanStreamEvent>,
        cancel: CancellationToken,
    ) -> Result<(), String> {
        let mut child = Command::new(&self.helper_exe)
            .arg("--stdio-ipc")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| {
                format!(
                    "failed to spawn helper {}: {e}",
                    self.helper_exe.display()
                )
            })?;

        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| "helper stdin unavailable".to_string())?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| "helper stdout unavailable".to_string())?;

        let res = drive_ipc_session(&req, &mut stdout, &mut stdin, &tx, &cancel);

        drop(stdin);
        let _ = child.wait();
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use troy_model::HiddenSpaceBreakdown;

    #[test]
    fn frame_roundtrip_and_clean_eof() {
        let mut buf = Vec::new();
        let req = HelperRequest::ScanPath {
            request_id: 7,
            path: PathBuf::from(r"C:\"),
            follow_volume_boundary: true,
        };
        write_frame(&mut buf, &req).expect("write");
        write_frame(&mut buf, &HelperRequest::Cancel { request_id: 7 }).expect("write 2");

        let mut cursor = Cursor::new(buf);
        let first: Option<HelperRequest> = read_frame(&mut cursor).expect("read 1");
        let second: Option<HelperRequest> = read_frame(&mut cursor).expect("read 2");
        let third: Option<HelperRequest> = read_frame(&mut cursor).expect("eof");

        assert_eq!(first, Some(req));
        assert_eq!(second, Some(HelperRequest::Cancel { request_id: 7 }));
        assert_eq!(third, None);
    }

    #[test]
    fn frame_errors_on_truncation_and_oversize() {
        let mut short_hdr = Cursor::new(vec![1u8, 2u8]);
        assert!(read_frame::<HelperRequest, _>(&mut short_hdr).is_err());

        let too_big = ((MAX_IPC_FRAME_BYTES as u32) + 1).to_le_bytes();
        let mut big_cursor = Cursor::new(too_big.to_vec());
        let err = read_frame::<HelperRequest, _>(&mut big_cursor).unwrap_err();
        assert!(err.contains("exceeds limit"));

        let mut short_payload = Vec::from(10u32.to_le_bytes());
        short_payload.extend_from_slice(&[1, 2, 3]);
        let mut sp_cursor = Cursor::new(short_payload);
        assert!(read_frame::<HelperRequest, _>(&mut sp_cursor).is_err());

        // Corrupted postcard payload.
        let mut bad = Vec::from(1u32.to_le_bytes());
        bad.push(0xFF);
        let mut bad_cursor = Cursor::new(bad);
        assert!(read_frame::<HelperRequest, _>(&mut bad_cursor).is_err());

        // Oversized write rejected before touching stream.
        let huge = vec![0u8; MAX_IPC_FRAME_BYTES + 1];
        let mut out = Vec::new();
        let write_err = write_frame(&mut out, &huge).unwrap_err();
        assert!(write_err.contains("too large"));
        assert!(out.is_empty());
    }

    #[test]
    fn elevation_command_spec_builders() {
        let pipe = ElevationCommandSpec::windows_pipe_name(42);
        assert_eq!(pipe, r"\\.\pipe\troy-disk-helper-42");

        let win = ElevationCommandSpec::for_windows(Path::new(r"C:\Troy\helper.exe"), &pipe);
        assert_eq!(win.program, r"C:\Troy\helper.exe");
        assert_eq!(win.ipc_endpoint, pipe);
        assert_eq!(
            win.security_descriptor.as_deref(),
            Some(WINDOWS_PIPE_SDDL)
        );
        assert!(win.args.contains(&"--sddl".to_string()));

        let linux = ElevationCommandSpec::for_linux(
            Path::new(LINUX_HELPER_PATH),
            "/run/user/1000/troy-helper.sock",
        );
        assert_eq!(linux.program, "pkexec");
        assert_eq!(linux.args[0], LINUX_HELPER_PATH);
        assert_eq!(linux.ipc_endpoint, "/run/user/1000/troy-helper.sock");
        assert!(linux.security_descriptor.is_none());
    }

    #[test]
    fn mock_privilege_helper_streams_fails_and_cancels() {
        let evs = vec![
            ScanStreamEvent::Started {
                request_id: 1,
                root_path: PathBuf::from(r"C:\"),
                is_admin: true,
            },
            ScanStreamEvent::Completed {
                request_id: 1,
                total_files: 1,
                total_dirs: 1,
                total_allocated_bytes: 100,
                volume_used_bytes: 100,
                volume_total_bytes: 1000,
                hidden_space: HiddenSpaceBreakdown::default(),
            },
        ];
        let (tx, rx) = crossbeam_channel::unbounded();
        let helper = MockPrivilegeHelper::with_events(evs.clone());
        helper
            .scan_privileged(
                HelperRequest::Cancel { request_id: 1 },
                tx,
                CancellationToken::new(),
            )
            .expect("ok");
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), evs);

        let (tx2, rx2) = crossbeam_channel::unbounded();
        let cancel = CancellationToken::new();
        cancel.cancel();
        helper
            .scan_privileged(HelperRequest::Cancel { request_id: 1 }, tx2, cancel)
            .expect("cancelled ok");
        assert!(matches!(
            rx2.try_iter().next(),
            Some(ScanStreamEvent::Cancelled { .. })
        ));

        let (tx3, _rx3) = crossbeam_channel::unbounded();
        let fail = MockPrivilegeHelper::failing("no permission");
        assert!(fail
            .scan_privileged(
                HelperRequest::Cancel { request_id: 1 },
                tx3,
                CancellationToken::new()
            )
            .is_err());
    }

    #[test]
    fn subprocess_helper_reports_missing_binary() {
        let helper = SubprocessPrivilegeHelper::new("nonexistent-troy-disk-helper-xyz");
        assert_eq!(
            helper.helper_exe(),
            Path::new("nonexistent-troy-disk-helper-xyz")
        );
        let (tx, _rx) = crossbeam_channel::unbounded();
        let err = helper
            .scan_privileged(
                HelperRequest::Cancel { request_id: 1 },
                tx,
                CancellationToken::new(),
            )
            .unwrap_err();
        assert!(err.contains("failed to spawn helper"));
    }

    #[test]
    fn drive_ipc_session_streams_and_sends_cancel() {
        let mut incoming = Vec::new();
        write_frame(
            &mut incoming,
            &ScanStreamEvent::Started {
                request_id: 9,
                root_path: PathBuf::from(r"C:\"),
                is_admin: true,
            },
        )
        .expect("write started");
        write_frame(&mut incoming, &ScanStreamEvent::Cancelled { request_id: 9 })
            .expect("write cancelled");

        let mut outgoing = Vec::new();
        let cancel = CancellationToken::new();
        cancel.cancel();
        let (tx, rx) = crossbeam_channel::unbounded();
        let req = HelperRequest::ScanPath {
            request_id: 9,
            path: PathBuf::from(r"C:\"),
            follow_volume_boundary: false,
        };
        drive_ipc_session(&req, &mut Cursor::new(incoming), &mut outgoing, &tx, &cancel)
            .expect("session ok");

        let received: Vec<_> = rx.try_iter().collect();
        assert_eq!(received.len(), 2);
        assert!(matches!(received[0], ScanStreamEvent::Started { request_id: 9, .. }));
        assert!(matches!(received[1], ScanStreamEvent::Cancelled { request_id: 9 }));

        let mut out_cur = Cursor::new(outgoing);
        let sent_req: Option<HelperRequest> = read_frame(&mut out_cur).expect("req");
        let sent_cancel: Option<HelperRequest> = read_frame(&mut out_cur).expect("cancel");
        assert_eq!(sent_req, Some(req));
        assert_eq!(sent_cancel, Some(HelperRequest::Cancel { request_id: 9 }));

        // Also cover GetVolumeStats + Completed terminal break.
        let mut comp_in = Vec::new();
        write_frame(
            &mut comp_in,
            &ScanStreamEvent::Completed {
                request_id: 10,
                total_files: 0,
                total_dirs: 0,
                total_allocated_bytes: 0,
                volume_used_bytes: 0,
                volume_total_bytes: 0,
                hidden_space: HiddenSpaceBreakdown::default(),
            },
        )
        .expect("write completed");
        let mut comp_out = Vec::new();
        let (tx2, rx2) = crossbeam_channel::unbounded();
        let stats_req = HelperRequest::GetVolumeStats {
            request_id: 10,
            path: PathBuf::from(r"C:\"),
        };
        drive_ipc_session(
            &stats_req,
            &mut Cursor::new(comp_in),
            &mut comp_out,
            &tx2,
            &CancellationToken::new(),
        )
        .expect("completed ok");
        assert_eq!(rx2.try_iter().count(), 1);
    }

    #[test]
    fn drive_ipc_session_handles_error_and_eof() {
        let mut err_in = Vec::new();
        write_frame(
            &mut err_in,
            &ScanStreamEvent::Error {
                request_id: 11,
                kind: troy_model::ScanErrorKind::Io,
                message: "disk read error".to_string(),
            },
        )
        .expect("write error");
        let mut err_out = Vec::new();
        let (tx, rx) = crossbeam_channel::unbounded();
        let req = HelperRequest::Cancel { request_id: 11 };
        drive_ipc_session(
            &req,
            &mut Cursor::new(err_in),
            &mut err_out,
            &tx,
            &CancellationToken::new(),
        )
        .expect("error event ok");
        assert!(matches!(
            rx.try_iter().next(),
            Some(ScanStreamEvent::Error { request_id: 11, .. })
        ));

        let mut eof_out = Vec::new();
        let (tx2, rx2) = crossbeam_channel::unbounded();
        drive_ipc_session(
            &req,
            &mut Cursor::new(Vec::<u8>::new()),
            &mut eof_out,
            &tx2,
            &CancellationToken::new(),
        )
        .expect("clean eof ok");
        assert!(rx2.try_iter().next().is_none());
    }
}
