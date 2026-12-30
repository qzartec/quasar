#[path = "app_update_notes.rs"]
mod notes;

use anyhow::{bail, ensure, Context, Result};
use eframe::egui;
use serde::Deserialize;
use sha2::{Digest, Sha256};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(target_os = "linux")]
use std::path::Path;
use std::path::PathBuf;
use std::{
    cell::RefCell,
    io::{Read, Seek, SeekFrom, Write},
    process::{Command, Stdio},
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
        Arc,
    },
    time::{Duration, Instant},
};

const RELEASES: &str = "https://api.github.com/repos/qzartec/quasar/releases";
const DOWNLOADS: &str = "https://github.com/qzartec/quasar/releases/download";
const PREFERENCES_FILE: &str = "update-preferences.json";
const PROTOCOL_LOG_FILE: &str = "update-protocol.log";
const PROTOCOL_LOG_HEADER: &str = "QUASAR-UPDATE-PROTOCOL-V1";
const MAX_PROTOCOL_LOG_CHARS: usize = 60_000;
const REMIND_LATER_SECS: i64 = 24 * 60 * 60;
const CHECK_INTERVAL: Duration = Duration::from_secs(15 * 60);
const RETRY_DELAYS: &[Duration] = &[
    Duration::from_secs(15),
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(120),
    Duration::from_secs(300),
    CHECK_INTERVAL,
];
const MAX_ARCHIVE: u64 = 512 * 1024 * 1024;
const UPDATE_ERROR: &str = "msg.dd696035083446f7";
const UPDATE_TITLE: &str = "msg.61bd74f8aecbcb7d";
const UPDATE_LOG_NAME: &str = "msg.c94eb8240739797d";
const UPDATE_CANCELLED: &str = "msg.04dd7eac191f617d";
const UPDATE_READY_CAPTION: &str = "msg.359260512bf6b376";
const UPDATE_RESTART_CONFIRM: &str = "msg.8aa4a7d57d755b83";
const DOWNGRADE_RESTART_CONFIRM: &str = "msg.aca625053c1cfba4";

pub const RELEASE_SSHSIG_NAMESPACE: &str = "quasar-release";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReleaseSignaturePolicy {
    Optional,
    Required,
}

const MAX_SIGNATURE_ASSET: u64 = 64 * 1024;

fn configured_release_pubkey() -> Option<&'static str> {
    option_env!("QUASAR_RELEASE_SIGNING_PUBKEY")
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn release_signature_policy(pinned_pubkey: Option<&str>) -> ReleaseSignaturePolicy {
    if pinned_pubkey.map(str::trim).is_some_and(|s| !s.is_empty()) {
        ReleaseSignaturePolicy::Required
    } else {
        ReleaseSignaturePolicy::Optional
    }
}

fn release_signature_message(channel: &str, version: &str, payload: &[u8]) -> Result<Vec<u8>> {
    ensure!(
        !channel.is_empty()
            && channel
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')),
        "Invalid release channel for signature verification."
    );
    ensure!(
        !version.is_empty()
            && version
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')),
        "Invalid release version for signature verification."
    );
    let payload_sha256 = Sha256::digest(payload);
    let mut message = Vec::with_capacity(channel.len() + version.len() + 96);
    message.extend_from_slice(channel.as_bytes());
    message.push(b' ');
    message.extend_from_slice(version.as_bytes());
    message.push(b'\n');
    message.extend_from_slice(format!("{payload_sha256:x}").as_bytes());
    message.push(b'\n');
    Ok(message)
}

pub fn verify_release_sshsig(
    pinned_openssh_pubkey: &str,
    channel: &str,
    version: &str,
    payload: &[u8],
    armored_sig: &str,
) -> anyhow::Result<()> {
    let pubkey = ssh_key::PublicKey::from_openssh(pinned_openssh_pubkey.trim())
        .context("Invalid pinned OpenSSH release public key.")?;
    ensure!(
        pubkey.algorithm() == ssh_key::Algorithm::Ed25519,
        "Pinned release public key must use ssh-ed25519."
    );
    let sig = ssh_key::SshSig::from_pem(armored_sig.trim())
        .context("Invalid armored SSHSIG release signature.")?;
    ensure!(
        sig.namespace() == RELEASE_SSHSIG_NAMESPACE,
        "Unexpected SSHSIG namespace."
    );
    let message = release_signature_message(channel, version, payload)?;
    pubkey
        .verify(RELEASE_SSHSIG_NAMESPACE, &message, &sig)
        .context("Release Ed25519 SSHSIG verification failed.")?;
    Ok(())
}

pub fn enforce_release_signature(
    policy: ReleaseSignaturePolicy,
    pinned_openssh_pubkey: Option<&str>,
    channel: &str,
    version: &str,
    payload: &[u8],
    armored_sig: Option<&str>,
) -> anyhow::Result<()> {
    match policy {
        ReleaseSignaturePolicy::Required => {
            let key = pinned_openssh_pubkey
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .context("Release signature is required but no pinned public key is configured.")?;
            let sig = armored_sig
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .context("Release signature is required but .sig payload is missing.")?;
            verify_release_sshsig(key, channel, version, payload, sig)
        }
        ReleaseSignaturePolicy::Optional => {
            if let (Some(key), Some(sig)) = (
                pinned_openssh_pubkey.map(str::trim).filter(|s| !s.is_empty()),
                armored_sig.map(str::trim).filter(|s| !s.is_empty()),
            ) {
                verify_release_sshsig(key, channel, version, payload, sig)?;
            }
            Ok(())
        }
    }
}

#[derive(Clone, Debug)]
struct UpdateTraceInner {
    started: Instant,
    mode: CheckMode,
    current_version: String,
    target_version: Option<String>,
    lines: Vec<String>,
}

#[derive(Clone, Debug)]
struct UpdateTrace(Arc<std::sync::Mutex<UpdateTraceInner>>);

impl UpdateTrace {
    fn new(mode: CheckMode) -> Self {
        Self(Arc::new(std::sync::Mutex::new(UpdateTraceInner {
            started: Instant::now(),
            mode,
            current_version: env!("QUASAR_RELEASE_VERSION").to_owned(),
            target_version: None,
            lines: Vec::new(),
        })))
    }

    fn lock_inner(&self) -> std::sync::MutexGuard<'_, UpdateTraceInner> {
        self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn set_target(&mut self, version: &str) {
        self.lock_inner().target_version = Some(version.to_owned());
    }

    fn log(&mut self, stage: &str, message: impl std::fmt::Display) {
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f %:z");
        let mut inner = self.lock_inner();
        let elapsed_ms = inner.started.elapsed().as_millis();
        inner
            .lines
            .push(format!("[{now}] [+{elapsed_ms}ms] [{stage}] {message}"));
    }

    fn log_block(&mut self, stage: &str, title: &str, body: &str) {
        self.log(stage, format!("--- BEGIN {title} ---"));
        let trimmed = body.trim();
        let mut inner = self.lock_inner();
        if trimmed.is_empty() {
            inner.lines.push("  (empty)".to_owned());
        } else {
            let mut chars = 0usize;
            for line in trimmed.lines() {
                let len = line.chars().count();
                if chars + len > 16_384 {
                    inner.lines.push("  ...(truncated)".to_owned());
                    break;
                }
                inner.lines.push(format!("  {line}"));
                chars += len + 1;
            }
        }
        drop(inner);
        self.log(stage, format!("--- END {title} ---"));
    }

    fn log_environment(&mut self) {
        let (current_version, mode_label) = {
            let inner = self.lock_inner();
            (inner.current_version.clone(), inner.mode.label())
        };
        self.log(
            "ENV",
            format!(
                "version={current_version} batat_version={} mode={mode_label} os={} arch={} pid={} portable={}",
                option_env!("BATAT_VERSION").unwrap_or(env!("QUASAR_RELEASE_VERSION")),
                std::env::consts::OS,
                std::env::consts::ARCH,
                std::process::id(),
                crate::storage::is_portable()
            ),
        );
        match std::env::current_exe() {
            Ok(exe) => {
                let canonical = std::fs::canonicalize(&exe).ok();
                self.log(
                    "ENV",
                    format!(
                        "current_exe={} canonical={}",
                        exe.display(),
                        canonical
                            .as_ref()
                            .map(|p| p.display().to_string())
                            .unwrap_or_else(|| "(same/unavailable)".to_owned())
                    ),
                );
            }
            Err(err) => self.log("ENV", format!("current_exe error={err:#}")),
        }
        let log_path = crate::storage::path(PROTOCOL_LOG_FILE)
            .map(|p| p.display().to_string())
            .unwrap_or_else(|e| format!("(error: {e:#})"));
        self.log(
            "ENV",
            format!(
                "temp_dir={} protocol_log_path={}",
                std::env::temp_dir().display(),
                log_path
            ),
        );
        let (route, password) = crate::network_proxy::connection_snapshot();
        self.log(
            "PROXY",
            format!(
                "enabled={} connection_enabled={} credentials_ready={} kind={:?} host={} port={} remote_dns={} bypass='{}' user_set={} secret_set={}",
                route.enabled,
                crate::network_proxy::connection_enabled(),
                crate::network_proxy::credentials_ready(),
                route.kind,
                if route.host.is_empty() { "(none)" } else { &route.host },
                route.port,
                route.remote_dns,
                route.bypass.trim(),
                !route.user.is_empty(),
                !password.is_empty()
            ),
        );
        #[cfg(target_os = "linux")]
        self.log_linux_environment();
        #[cfg(windows)]
        self.log_windows_environment();
    }

    #[cfg(windows)]
    fn log_windows_environment(&mut self) {
        let ps = powershell()
            .map(|p| format!("{} (exists={})", p.display(), p.is_file()))
            .unwrap_or_else(|e| format!("error: {e:#}"));
        let installed_manifest = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|dir| dir.join("manifest.json")))
            .map(|p| format!("{} (exists={})", p.display(), p.is_file()))
            .unwrap_or_else(|| "(unknown)".to_owned());
        self.log(
            "WIN",
            format!("powershell={ps} installed_manifest={installed_manifest}"),
        );
    }

    #[cfg(target_os = "linux")]
    fn log_linux_environment(&mut self) {
        let uid = unsafe { libc::getuid() };
        let euid = unsafe { libc::geteuid() };
        let env_val = |name: &str| {
            std::env::var(name).unwrap_or_else(|_| "(unset)".to_owned())
        };
        let dbus_set = std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some();
        self.log(
            "LINUX",
            format!(
                "uid={uid} euid={euid} XDG_SESSION_TYPE={} XDG_CURRENT_DESKTOP={} XDG_SESSION_DESKTOP={} XDG_SESSION_ID={} XDG_RUNTIME_DIR={} WAYLAND_DISPLAY={} DISPLAY={} DBUS_SESSION_BUS_ADDRESS_set={dbus_set} LANG={} LC_ALL={} LANGUAGE={} LC_MESSAGES={}",
                env_val("XDG_SESSION_TYPE"),
                env_val("XDG_CURRENT_DESKTOP"),
                env_val("XDG_SESSION_DESKTOP"),
                env_val("XDG_SESSION_ID"),
                env_val("XDG_RUNTIME_DIR"),
                env_val("WAYLAND_DISPLAY"),
                env_val("DISPLAY"),
                env_val("LANG"),
                env_val("LC_ALL"),
                env_val("LANGUAGE"),
                env_val("LC_MESSAGES")
            ),
        );
        match std::fs::read_to_string("/etc/os-release") {
            Ok(os) => {
                let summary: Vec<&str> = os
                    .lines()
                    .filter(|line| {
                        line.starts_with("PRETTY_NAME=")
                            || line.starts_with("ID=")
                            || line.starts_with("VERSION_ID=")
                            || line.starts_with("VARIANT_ID=")
                    })
                    .collect();
                self.log("LINUX", format!("os-release: {}", summary.join("; ")));
            }
            Err(err) => self.log("LINUX", format!("/etc/os-release read error: {err}")),
        }
        let tools = [
            "/usr/bin/rpm",
            "/usr/bin/dnf5",
            "/usr/bin/pkexec",
            "/usr/bin/flock",
            "/usr/bin/sha256sum",
            "/bin/sh",
        ];
        let tool_status: Vec<String> = tools
            .iter()
            .map(|p| format!("{p}={}", Path::new(p).is_file()))
            .collect();
        self.log("LINUX", format!("tools: {}", tool_status.join(" ")));
        for (label, bin, args) in [
            ("uname", "/usr/bin/uname", &["-a"][..]),
            ("rpm --version", "/usr/bin/rpm", &["--version"][..]),
            (
                "rpm _pkgverify_level",
                "/usr/bin/rpm",
                &["--eval", "%_pkgverify_level"][..],
            ),
            ("dnf5 --version", "/usr/bin/dnf5", &["--version"][..]),
            ("pkexec --version", "/usr/bin/pkexec", &["--version"][..]),
        ] {
            let mut cmd = Command::new(bin);
            configure_posix_locale(&mut cmd);
            match cmd.args(args).output() {
                Ok(out) => {
                    let stdout = String::from_utf8_lossy(&out.stdout);
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    let first_lines = stdout
                        .trim()
                        .lines()
                        .take(3)
                        .collect::<Vec<_>>()
                        .join(" | ");
                    let err_trim = stderr.trim();
                    self.log(
                        "LINUX",
                        format!(
                            "{label} rc={:?} out='{}'{}",
                            out.status.code(),
                            first_lines,
                            if err_trim.is_empty() {
                                String::new()
                            } else {
                                format!(" err='{err_trim}'")
                            }
                        ),
                    );
                }
                Err(err) => self.log("LINUX", format!("{label} spawn error: {err}")),
            }
        }
    }

    fn endpoint_label(&self, status: &str) -> String {
        let inner = self.lock_inner();
        let base = match &inner.target_version {
            Some(target) => format!("{} -> {target}", inner.current_version),
            None => inner.current_version.clone(),
        };
        let mode_tag = if inner.mode.is_downgrade() {
            "downgrade"
        } else {
            "upgrade"
        };
        if status.is_empty() {
            format!("{base} ({mode_tag})")
        } else {
            format!("{base} ({mode_tag}, {status})")
        }
    }

    fn render_body(&self) -> String {
        let joined = self.lock_inner().lines.join("\n");
        bound_protocol_text(&joined)
    }

    fn render_handoff_file(&self, status: &str) -> String {
        let (mode_label, current_version, target) = {
            let inner = self.lock_inner();
            (
                inner.mode.label(),
                inner.current_version.clone(),
                inner
                    .target_version
                    .clone()
                    .unwrap_or_else(|| "unknown".to_owned()),
            )
        };
        format!(
            "{PROTOCOL_LOG_HEADER}\nMODE: {mode_label}\nOLD_VERSION: {current_version}\nNEW_VERSION: {target}\nENDPOINT: {}\n---\n{}\n",
            self.endpoint_label(status),
            self.render_body()
        )
    }
}

static UPDATE_PANIC_HOOK_ONCE: std::sync::Once = std::sync::Once::new();

thread_local! {
    static UPDATE_PANIC_CAPTURE_ACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static UPDATE_LAST_PANIC_REPORT: RefCell<Option<(String, String)>> = const { RefCell::new(None) };
}

struct UpdatePanicCaptureGuard;

impl UpdatePanicCaptureGuard {
    fn enter() -> Self {
        UPDATE_PANIC_HOOK_ONCE.call_once(|| {
            let previous = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                let capture = UPDATE_PANIC_CAPTURE_ACTIVE.with(|flag| flag.get());
                if capture {
                    let msg = panic_payload_text(info.payload());
                    let loc = info
                        .location()
                        .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                        .unwrap_or_else(|| "(unknown location)".to_owned());
                    let headline = format!("{msg} at {loc}");
                    let bt = std::backtrace::Backtrace::force_capture().to_string();
                    UPDATE_LAST_PANIC_REPORT.with(|slot| {
                        *slot.borrow_mut() = Some((headline, bt));
                    });
                }
                previous(info);
            }));
        });
        UPDATE_LAST_PANIC_REPORT.with(|slot| *slot.borrow_mut() = None);
        UPDATE_PANIC_CAPTURE_ACTIVE.with(|flag| flag.set(true));
        Self
    }
}

impl Drop for UpdatePanicCaptureGuard {
    fn drop(&mut self) {
        UPDATE_PANIC_CAPTURE_ACTIVE.with(|flag| flag.set(false));
    }
}

fn panic_payload_text(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "non-string panic payload".to_owned()
    }
}

fn record_worker_panic(trace: &mut UpdateTrace, payload: Box<dyn std::any::Any + Send>) -> String {
    let captured = UPDATE_LAST_PANIC_REPORT.with(|slot| slot.borrow_mut().take());
    let (headline, bt) = match captured {
        Some((h, b)) => (h, b),
        None => (
            panic_payload_text(payload.as_ref()),
            std::backtrace::Backtrace::force_capture().to_string(),
        ),
    };
    trace.log("PANIC", format!("Worker thread panicked: {headline}"));
    if !bt.trim().is_empty() {
        trace.log_block("PANIC", "Rust backtrace", &bt);
    }
    headline
}

fn bound_protocol_text(text: &str) -> String {
    let total = text.chars().count();
    if total <= MAX_PROTOCOL_LOG_CHARS {
        return text.to_owned();
    }
    let head_keep = 16_000;
    let tail_keep = MAX_PROTOCOL_LOG_CHARS.saturating_sub(head_keep + 96);
    let head: String = text.chars().take(head_keep).collect();
    let tail: String = text
        .chars()
        .skip(total.saturating_sub(tail_keep))
        .collect();
    format!(
        "{head}\n\n... [omitted {} characters in middle of update protocol] ...\n\n{tail}",
        total.saturating_sub(head_keep + tail_keep)
    )
}

fn write_protocol_handoff(path: &std::path::Path, content: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(content.as_bytes())?;
    file.flush()?;
    file.sync_all()?;
    Ok(())
}

fn append_protocol_line(path: &std::path::Path, stage: &str, message: &str) {
    let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f %:z");
    let line = format!("[{now}] [{stage}] {message}\n");
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    if let Ok(mut file) = options.open(path) {
        let _ = file.write_all(line.as_bytes());
        let _ = file.flush();
    }
}

fn parse_handoff_protocol_log(
    raw: &str,
    failed_env: bool,
    cancelled_env: bool,
    recovery_env: Option<&str>,
    error_env: Option<&str>,
) -> (String, String) {
    let mut mode = "upgrade";
    let mut old_ver = "";
    let mut new_ver = "";
    let mut endpoint_hdr = "";
    let body = if let Some(rest) = raw.strip_prefix(PROTOCOL_LOG_HEADER) {
        let mut content = raw;
        if let Some((head, tail)) = rest.split_once("\n---\n") {
            for line in head.lines() {
                if let Some(v) = line.strip_prefix("MODE: ") {
                    mode = v.trim();
                } else if let Some(v) = line.strip_prefix("OLD_VERSION: ") {
                    old_ver = v.trim();
                } else if let Some(v) = line.strip_prefix("NEW_VERSION: ") {
                    new_ver = v.trim();
                } else if let Some(v) = line.strip_prefix("ENDPOINT: ") {
                    endpoint_hdr = v.trim();
                }
            }
            content = tail;
        }
        content
    } else {
        raw
    };
    let status = if failed_env || body.contains("STATUS=FAILED") {
        "FAIL"
    } else if cancelled_env || body.contains("STATUS=CANCELLED") {
        "CANCELLED"
    } else if body.contains("STATUS=LOCKED") {
        "LOCKED"
    } else if body.contains("STATUS=SUCCESS") {
        "OK"
    } else {
        "INCOMPLETE"
    };
    let endpoint = if !old_ver.is_empty() && !new_ver.is_empty() {
        format!("{old_ver} -> {new_ver} ({mode}, {status})")
    } else if !endpoint_hdr.is_empty() {
        format!("{endpoint_hdr} [{status}]")
    } else {
        format!("{} ({status})", env!("QUASAR_RELEASE_VERSION"))
    };
    let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f %:z");
    let startup_line = format!(
        "[{now}] [STARTUP] QUASAR started: running_version={} pid={} env_failed={} env_cancelled={} env_recovery={} env_error={}",
        env!("QUASAR_RELEASE_VERSION"),
        std::process::id(),
        failed_env,
        cancelled_env,
        recovery_env.unwrap_or("(none)"),
        error_env.unwrap_or("(none)")
    );
    let combined = format!("{}\n{startup_line}", body.trim_end());
    (endpoint, bound_protocol_text(&combined))
}

#[derive(Clone, Debug)]
struct UpdateLogRecord {
    profile: String,
    endpoint: String,
    details: String,
    cleanup_path: Option<PathBuf>,
}

fn retry_delay(failures: u32) -> Duration {
    RETRY_DELAYS[(failures.saturating_sub(1) as usize).min(RETRY_DELAYS.len() - 1)]
}

type Version = [u16; 4];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Platform {
    #[cfg_attr(not(windows), allow(dead_code))]
    Windows,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Fedora(u16),
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    LinuxGeneric,
}

fn parse_linux_generic_version(tag: &str) -> Option<Version> {
    let tag = tag.strip_prefix('v').unwrap_or(tag);
    if let Some((base, release)) = tag.split_once('-') {
        if base.split('.').count() == 3 {
            if let Some((revision, suffix)) = release.split_once(".fc") {
                if !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()) {
                    return version(&format!("{base}.{revision}"));
                }
            }
            if !release.is_empty() && release.bytes().all(|b| b.is_ascii_digit()) {
                return version(&format!("{base}.{release}"));
            }
        }
    }
    version(tag)
}

fn is_unified_base_tag(tag: &str) -> Option<(String, [u16; 3])> {
    let stripped = tag.strip_prefix('v').unwrap_or(tag);
    let mut parts = stripped.split('.');
    let mut base = [0u16; 3];
    for slot in &mut base {
        let part = parts.next()?;
        if part.is_empty()
            || (part.len() > 1 && part.starts_with('0'))
            || !part.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        *slot = part.parse().ok()?;
    }
    parts.next().is_none().then(|| (stripped.to_owned(), base))
}

fn parse_positive_build_number(s: &str) -> Option<u16> {
    if s.is_empty()
        || (s.len() > 1 && s.starts_with('0'))
        || !s.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    s.parse().ok()
}

impl Platform {
    fn number(self, tag: &str) -> Option<Version> {
        match self {
            Self::Windows => version(tag),
            Self::Fedora(distro) => {
                let tag = tag.strip_prefix('v').unwrap_or(tag);
                let (base, release) = tag.split_once('-')?;
                let (revision, suffix) = release.split_once(".fc")?;
                if suffix != distro.to_string() || base.split('.').count() != 3 {
                    return None;
                }
                version(&format!("{base}.{revision}"))
            }
            Self::LinuxGeneric => parse_linux_generic_version(tag),
        }
    }

    fn matches_mode(self, mode: CheckMode, current: Version, candidate: Version) -> bool {
        if matches!(self, Self::LinuxGeneric) && current[3] == 0 {
            let cur3 = [current[0], current[1], current[2]];
            let cand3 = [candidate[0], candidate[1], candidate[2]];
            return match mode {
                CheckMode::Upgrade => cand3 > cur3,
                CheckMode::Downgrade => cand3 < cur3,
            };
        }
        mode.matches(current, candidate)
    }

    fn matches_release_branch(self, target_commitish: &str) -> bool {
        match self {
            Self::Windows => matches!(target_commitish, "windows" | "main"),
            Self::Fedora(_) => matches!(target_commitish, "linux" | "main"),
            Self::LinuxGeneric => matches!(target_commitish, "linux" | "main" | "windows"),
        }
    }

    fn resolve_asset<'a>(
        self,
        release: &'a GitHubRelease,
    ) -> Option<(Version, String, String, String, &'a Asset)> {
        let is_valid_asset = |asset: &Asset| -> bool {
            let expected_url = format!("{DOWNLOADS}/{}/{}", release.tag_name, asset.name);
            asset.browser_download_url == expected_url
                && asset.state == "uploaded"
                && (1..=MAX_ARCHIVE).contains(&asset.size)
        };
        if release.target_commitish == "main" {
            let (base_str, base) = is_unified_base_tag(&release.tag_name)?;
            match self {
                Self::Windows => {
                    let prefix = format!("QUASAR-{base_str}.");
                    let best = release
                        .assets
                        .iter()
                        .filter(|asset| is_valid_asset(asset))
                        .filter_map(|asset| {
                            let rest = asset.name.strip_prefix(&prefix)?;
                            let (build_str, is_setup) =
                                if let Some(b) = rest.strip_suffix("-win64-setup.exe") {
                                    (b, 1u8)
                                } else if let Some(b) = rest.strip_suffix("-win64.zip") {
                                    (b, 0u8)
                                } else {
                                    return None;
                                };
                            let build_num = parse_positive_build_number(build_str)?;
                            let num = [base[0], base[1], base[2], build_num];
                            let ver = format!("{base_str}.{build_num}");
                            Some((build_num, is_setup, num, ver, asset))
                        })
                        .max_by_key(|(build_num, is_setup, _, _, _)| (*build_num, *is_setup))?;
                    let (_, _, num, ver, asset) = best;
                    return Some((
                        num,
                        ver,
                        asset.name.clone(),
                        asset.browser_download_url.clone(),
                        asset,
                    ));
                }
                Self::Fedora(distro) => {
                    let prefix = format!("quasar-terminal-{base_str}-");
                    let suffix = format!(".fc{distro}.x86_64.rpm");
                    let best = release
                        .assets
                        .iter()
                        .filter(|asset| is_valid_asset(asset))
                        .filter_map(|asset| {
                            let build_str = asset
                                .name
                                .strip_prefix(&prefix)?
                                .strip_suffix(&suffix)?;
                            let build_num = parse_positive_build_number(build_str)?;
                            let num = [base[0], base[1], base[2], build_num];
                            let ver = format!("{base_str}-{build_num}.fc{distro}");
                            Some((build_num, num, ver, asset))
                        })
                        .max_by_key(|(build_num, _, _, _)| *build_num)?;
                    let (_, num, ver, asset) = best;
                    return Some((
                        num,
                        ver,
                        asset.name.clone(),
                        asset.browser_download_url.clone(),
                        asset,
                    ));
                }
                Self::LinuxGeneric => return None,
            }
        }
        let number = self.number(&release.tag_name)?;
        let version_str = release.tag_name.trim_start_matches('v').to_owned();
        let preferred_names: Vec<String> = match self {
            Self::Windows => vec![
                format!("QUASAR-{version_str}-win64-setup.exe"),
                self.asset_name(&version_str),
            ],
            Self::Fedora(_) => vec![self.asset_name(&version_str)],
            Self::LinuxGeneric => return None,
        };
        let (name, url, asset) = preferred_names.into_iter().find_map(|candidate_name| {
            let candidate_url = format!("{DOWNLOADS}/{}/{candidate_name}", release.tag_name);
            let found = release.assets.iter().find(|asset| {
                asset.name == candidate_name
                    && asset.browser_download_url == candidate_url
                    && asset.state == "uploaded"
                    && (1..=MAX_ARCHIVE).contains(&asset.size)
            })?;
            Some((candidate_name, candidate_url, found))
        })?;
        Some((number, version_str, name, url, asset))
    }

    fn release_version_for_notes(self, release: &GitHubRelease) -> Option<(Version, String)> {
        if matches!(self, Self::LinuxGeneric) {
            let number = self.number(&release.tag_name)?;
            return Some((number, release.tag_name.trim_start_matches('v').to_owned()));
        }
        if release.target_commitish == "main" {
            let (number, version_str, _, _, _) = self.resolve_asset(release)?;
            return Some((number, version_str));
        }
        let number = self.number(&release.tag_name)?;
        Some((number, release.tag_name.trim_start_matches('v').to_owned()))
    }

    fn asset_name(self, version: &str) -> String {
        match self {
            Self::Windows => format!("QUASAR-{version}-win64.zip"),
            Self::Fedora(_) | Self::LinuxGeneric => {
                format!("quasar-terminal-{version}.x86_64.rpm")
            }
        }
    }

    fn branch(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Fedora(_) | Self::LinuxGeneric => "linux",
        }
    }

    fn installed_traced(mut trace: Option<&mut UpdateTrace>) -> Option<Self> {
        #[cfg(windows)]
        {
            if let Some(t) = trace.as_deref_mut() {
                t.log("PLATFORM", "Detected Windows x64 platform");
            }
            return Some(Self::Windows);
        }
        #[cfg(target_os = "linux")]
        {
            let version = env!("QUASAR_RELEASE_VERSION");
            let Some((_, distro)) = version.rsplit_once(".fc") else {
                if let Some(t) = trace.as_deref_mut() {
                    t.log(
                        "PLATFORM",
                        format!(
                            "Build version '{version}' has no '.fc' suffix; using LinuxGeneric browser-download update check"
                        ),
                    );
                }
                return Some(Self::LinuxGeneric);
            };
            let os = match std::fs::read_to_string("/etc/os-release") {
                Ok(text) => text,
                Err(err) => {
                    if let Some(t) = trace.as_deref_mut() {
                        t.log(
                            "PLATFORM",
                            format!("Cannot read /etc/os-release ({err}); using LinuxGeneric update check"),
                        );
                    }
                    return Some(Self::LinuxGeneric);
                }
            };
            let field = |key| {
                os.lines()
                    .filter_map(|line| line.split_once('='))
                    .find_map(|(name, value)| (name == key).then_some(value.trim_matches('"')))
            };
            let os_id = field("ID");
            let os_ver = field("VERSION_ID");
            let cur_exe = std::env::current_exe().ok();
            let installed_rpm = fedora_installed_traced(trace.as_deref_mut());
            let dnf5_ok = Path::new("/usr/bin/dnf5").is_file();
            let pkexec_ok = Path::new("/usr/bin/pkexec").is_file();
            if let Some(t) = trace.as_deref_mut() {
                t.log(
                    "PLATFORM",
                    format!(
                        "Fedora check: build_version='{version}' expected_fc='{distro}' os_id={os_id:?} os_version_id={os_ver:?} current_exe={:?} expected_exe='{FEDORA_EXE}' rpm_installed={installed_rpm:?} dnf5={dnf5_ok} pkexec={pkexec_ok}",
                        cur_exe.as_ref().map(|p| p.display().to_string())
                    ),
                );
            }
            if os_id != Some("fedora")
                || os_ver != Some(distro)
                || cur_exe.as_deref() != Some(Path::new(FEDORA_EXE))
                || installed_rpm.as_deref() != Some(version)
                || !dnf5_ok
                || !pkexec_ok
            {
                if let Some(t) = trace.as_deref_mut() {
                    t.log(
                        "PLATFORM",
                        "Not an eligible Fedora dnf5 RPM install; falling back to LinuxGeneric browser-download update check",
                    );
                }
                return Some(Self::LinuxGeneric);
            }
            let Some(parsed) = distro.parse().ok() else {
                return Some(Self::LinuxGeneric);
            };
            if let Some(t) = trace.as_deref_mut() {
                t.log("PLATFORM", format!("Detected eligible Fedora {parsed} RPM install"));
            }
            Some(Self::Fedora(parsed))
        }
    }
}

fn version(tag: &str) -> Option<Version> {
    let mut parts = tag.strip_prefix('v').unwrap_or(tag).split('.');
    let mut number = [0; 4];
    for (index, slot) in number.iter_mut().enumerate() {
        let Some(part) = parts.next() else {
            return (index == 3).then_some(number);
        };
        if part.len() > 1 && part.starts_with('0') || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *slot = part.parse().ok()?;
    }
    parts.next().is_none().then_some(number)
}

#[derive(Deserialize)]
struct GitHubRelease {
    tag_name: String,
    #[serde(default)]
    target_commitish: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    size: u64,
    #[serde(default)]
    state: String,
    digest: Option<String>,
}

#[derive(Clone)]
struct Release {
    version: String,
    notes: String,
    url: String,
    size: u64,
    sha256: String,
    channel: String,
    signature_url: Option<String>,
    signature_size: Option<u64>,
}

impl Release {
    fn is_manual_download(&self) -> bool {
        self.sha256.is_empty()
            && self
                .url
                .starts_with("https://github.com/qzartec/quasar/releases/tag/")
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct UpdatePreferences {
    skipped_version: Option<String>,
    remind_version: Option<String>,
    remind_after_unix: Option<i64>,
}

fn now_unix_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn clean_release_notes(raw: &str) -> String {
    let mut lines: Vec<&str> = raw.trim().lines().collect();
    while let Some(last) = lines.last() {
        let trimmed = last.trim();
        if trimmed.is_empty()
            || (trimmed.starts_with('[') && trimmed.contains("LICENSE.txt"))
        {
            lines.pop();
        } else {
            break;
        }
    }
    lines.join("\n").trim().to_owned()
}

fn collect_release_notes(
    releases: &[GitHubRelease],
    platform: Platform,
    eligible: &impl Fn(Version) -> bool,
) -> Vec<(Version, String, String)> {
    let mut entries: Vec<(Version, u8, String, String)> = releases
        .iter()
        .filter(|release| {
            !release.draft
                && !release.prerelease
                && platform.matches_release_branch(&release.target_commitish)
        })
        .filter_map(|release| {
            let (number, version) = platform.release_version_for_notes(release)?;
            if !eligible(number) {
                return None;
            }
            let priority = if release.target_commitish == "main" {
                0u8
            } else if release.target_commitish == platform.branch() {
                1u8
            } else {
                2u8
            };
            let cleaned = clean_release_notes(release.body.as_deref().unwrap_or_default());
            Some((number, priority, version, cleaned))
        })
        .collect();
    entries.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    entries
        .into_iter()
        .map(|(number, _, version, cleaned)| (number, version, cleaned))
        .collect()
}

fn compose_release_notes(entries: &[(Version, String, String)], target: Version) -> String {
    let mut relevant: Vec<(Version, &str, &str)> = entries
        .iter()
        .filter(|(number, _, _)| *number <= target)
        .map(|(number, version, notes)| (*number, version.as_str(), notes.as_str()))
        .collect();
    relevant.sort_by(|a, b| b.0.cmp(&a.0));
    relevant.dedup_by_key(|(number, _, _)| *number);
    if relevant.len() <= 1 {
        return relevant
            .first()
            .map(|(_, _, notes)| (*notes).to_owned())
            .unwrap_or_default();
    }
    let sections: Vec<String> = relevant
        .into_iter()
        .filter(|(_, _, notes)| !notes.is_empty())
        .map(|(_, version, notes)| format!("## v{version}\n{notes}"))
        .collect();
    sections.join("\n\n")
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum CheckMode {
    #[default]
    Upgrade,
    Downgrade,
}

impl CheckMode {
    fn is_downgrade(self) -> bool {
        matches!(self, Self::Downgrade)
    }

    fn label(self) -> &'static str {
        match self {
            Self::Upgrade => "upgrade",
            Self::Downgrade => "downgrade",
        }
    }

    fn matches(self, current: Version, candidate: Version) -> bool {
        match self {
            Self::Upgrade => candidate > current,
            Self::Downgrade => candidate < current,
        }
    }
}



fn select_release_with_notes(
    releases: Vec<GitHubRelease>,
    platform: Platform,
    eligible: impl Fn(Version) -> bool,
    aggregate_notes: bool,
) -> Option<(Version, Release)> {
    let notes_entries = if aggregate_notes {
        collect_release_notes(&releases, platform, &eligible)
    } else {
        Vec::new()
    };
    let (target_number, mut selected) = releases
        .into_iter()
        .filter(|release| {
            !release.draft
                && !release.prerelease
                && platform.matches_release_branch(&release.target_commitish)
        })
        .filter_map(|release| {
            let branch_rank: u8 = if release.target_commitish == "main" {
                2
            } else if release.target_commitish == platform.branch() {
                1
            } else {
                0
            };
            if matches!(platform, Platform::LinuxGeneric) {
                let number = platform.number(&release.tag_name)?;
                if !eligible(number) {
                    return None;
                }
                let version = release.tag_name.trim_start_matches('v');
                if release.tag_name.is_empty()
                    || !release
                        .tag_name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
                {
                    return None;
                }
                let notes = clean_release_notes(release.body.as_deref().unwrap_or_default());
                let page_url = format!(
                    "https://github.com/qzartec/quasar/releases/tag/{}",
                    release.tag_name
                );
                return Some((
                    number,
                    branch_rank,
                    Release {
                        version: version.into(),
                        notes,
                        url: page_url,
                        size: 0,
                        sha256: String::new(),
                        channel: platform.branch().to_owned(),
                        signature_url: None,
                        signature_size: None,
                    },
                ));
            }
            let (number, version, name, url, asset) = platform.resolve_asset(&release)?;
            if !eligible(number) {
                return None;
            }
            let sha256 = asset
                .digest
                .as_deref()?
                .strip_prefix("sha256:")?
                .to_ascii_lowercase();
            if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            let sig_asset_name = format!("{name}.sig");
            let sig_asset_url = format!("{DOWNLOADS}/{}/{sig_asset_name}", release.tag_name);
            let sums_sig_url = format!("{DOWNLOADS}/{}/SHA256SUMS.sig", release.tag_name);
            let sig_asset = release
                .assets
                .iter()
                .find(|candidate| {
                    candidate.name == sig_asset_name
                        && candidate.browser_download_url == sig_asset_url
                        && candidate.state == "uploaded"
                        && (1..=MAX_SIGNATURE_ASSET).contains(&candidate.size)
                })
                .or_else(|| {
                    release.assets.iter().find(|candidate| {
                        candidate.name == "SHA256SUMS.sig"
                            && candidate.browser_download_url == sums_sig_url
                            && candidate.state == "uploaded"
                            && (1..=MAX_SIGNATURE_ASSET).contains(&candidate.size)
                    })
                });
            let (signature_url, signature_size) = match sig_asset {
                Some(sig) => (Some(sig.browser_download_url.clone()), Some(sig.size)),
                None => (None, None),
            };
            let notes = clean_release_notes(release.body.as_deref().unwrap_or_default());
            Some((
                number,
                branch_rank,
                Release {
                    version,
                    notes,
                    url,
                    size: asset.size,
                    sha256,
                    channel: platform.branch().to_owned(),
                    signature_url,
                    signature_size,
                },
            ))
        })
        .max_by_key(|(number, branch_rank, _)| (*number, *branch_rank))
        .map(|(number, _, release)| (number, release))?;
    if aggregate_notes {
        let composed = compose_release_notes(&notes_entries, target_number);
        if !composed.is_empty() {
            selected.notes = composed;
        }
    }
    Some((target_number, selected))
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?)
}

fn configure_reqwest_for_route_with_system_proxy(
    builder: reqwest::ClientBuilder,
    route: &crate::network_proxy::Route,
    password: &str,
    allow_system_proxy: bool,
) -> Result<reqwest::ClientBuilder> {
    if !route.enabled {
        return Ok(if allow_system_proxy {
            builder
        } else {
            builder.no_proxy()
        });
    }
    ensure!(
        route.user.is_empty() || !password.is_empty(),
        "Proxy server password is not configured for update checks."
    );
    let scheme = match (route.kind, route.remote_dns) {
        (crate::network_proxy::Kind::Http, _) => "http",
        (crate::network_proxy::Kind::Socks4, false) => "socks4",
        (crate::network_proxy::Kind::Socks4, true) => "socks4a",
        (crate::network_proxy::Kind::Socks5, false) => "socks5",
        (crate::network_proxy::Kind::Socks5, true) => "socks5h",
    };
    let host = if route.host.contains(':') && !route.host.starts_with('[') {
        format!("[{}]", route.host)
    } else {
        route.host.clone()
    };
    let url = format!("{scheme}://{host}:{}", route.port);
    let mut proxy = reqwest::Proxy::all(&url)?;
    if !route.user.is_empty() {
        proxy = proxy.basic_auth(&route.user, password);
    }
    if !route.bypass.trim().is_empty() {
        proxy = proxy.no_proxy(reqwest::NoProxy::from_string(&route.bypass));
    }
    Ok(builder.no_proxy().proxy(proxy))
}

#[cfg_attr(not(test), allow(dead_code))]
fn configure_reqwest_for_route(
    builder: reqwest::ClientBuilder,
    route: &crate::network_proxy::Route,
    password: &str,
) -> Result<reqwest::ClientBuilder> {
    configure_reqwest_for_route_with_system_proxy(builder, route, password, false)
}

fn build_http_client_mode(
    builder: reqwest::ClientBuilder,
    allow_system_proxy: bool,
) -> Result<reqwest::Client> {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    let (route, password) = crate::network_proxy::connection_snapshot();
    if !route.enabled && crate::network_proxy::connection_enabled() {
        if crate::network_proxy::require_direct_transport("api.github.com", "HTTPS").is_err() {
            anyhow::bail!(
                "Direct HTTPS update requests are blocked by QUASAR proxy settings or invalid proxy configuration."
            );
        }
    }
    Ok(configure_reqwest_for_route_with_system_proxy(
        builder,
        &route,
        &password,
        allow_system_proxy,
    )?
    .build()?)
}

#[cfg_attr(not(test), allow(dead_code))]
fn build_http_client(builder: reqwest::ClientBuilder) -> Result<reqwest::Client> {
    build_http_client_mode(builder, false)
}

enum DiscoverOutcome {
    Found {
        release: Option<Release>,
        etag: Option<String>,
    },
    NotModified,
}

#[derive(Debug)]
struct HttpStatusError {
    message: String,
    retry_after: Option<Duration>,
}

impl std::fmt::Display for HttpStatusError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for HttpStatusError {}

fn parse_rate_limit_delay(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    if let Some(raw) = headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
    {
        if let Ok(secs) = raw.trim().parse::<u64>() {
            return Some(Duration::from_secs(secs.clamp(1, 3600)));
        }
    }
    if let Some(raw) = headers
        .get("x-ratelimit-reset")
        .and_then(|v| v.to_str().ok())
    {
        if let Ok(reset_epoch) = raw.trim().parse::<u64>() {
            let now_epoch = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            if reset_epoch > now_epoch {
                let delta = (reset_epoch - now_epoch).clamp(1, 3600);
                return Some(Duration::from_secs(delta));
            }
        }
    }
    None
}

enum CheckResult {
    Found {
        release: Option<Release>,
        etag: Option<String>,
    },
    NotModified,
    Failed {
        detail: Option<String>,
        retry_after: Option<Duration>,
    },
}



async fn discover_from_with_notes_traced(
    releases_url: &str,
    platform: Platform,
    eligible: impl Fn(Version) -> bool,
    etag: Option<&str>,
    aggregate_notes: bool,
    mut trace: Option<&mut UpdateTrace>,
) -> Result<DiscoverOutcome> {
    let build_discover_client = |allow_system_proxy: bool| {
        build_http_client_mode(
            reqwest::Client::builder()
                .user_agent(concat!("QUASAR/", env!("QUASAR_RELEASE_VERSION")))
                .http1_only()
                .pool_max_idle_per_host(0)
                .redirect(reqwest::redirect::Policy::custom(|attempt| {
                    let url = attempt.url();
                    if attempt.previous().len() <= 3
                        && url.scheme() == "https"
                        && url.port_or_known_default() == Some(443)
                        && url.host_str() == Some("api.github.com")
                    {
                        attempt.follow()
                    } else {
                        attempt.stop()
                    }
                }))
                .connect_timeout(Duration::from_secs(12))
                .timeout(Duration::from_secs(20)),
            allow_system_proxy,
        )
    };
    let is_loopback = reqwest::Url::parse(releases_url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .is_some_and(|h| matches!(h.as_str(), "127.0.0.1" | "localhost" | "::1"));
    let modes: &[bool] = if is_loopback {
        &[false]
    } else {
        &[true, false, true]
    };
    if let Some(t) = trace.as_deref_mut() {
        t.log(
            "DISCOVER",
            format!(
                "url={releases_url} branch={} etag={} loopback={is_loopback} aggregate_notes={aggregate_notes}",
                platform.branch(),
                etag.unwrap_or("(none)")
            ),
        );
    }
    let mut last_error: Option<anyhow::Error> = None;
    let mut attempt_errors: Vec<String> = Vec::new();
    for (attempt, &allow_system_proxy) in modes.iter().enumerate() {
        let mode_label = if allow_system_proxy {
            "system-proxy"
        } else {
            "direct"
        };
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(450 * attempt as u64)).await;
        }
        let client = match build_discover_client(allow_system_proxy) {
            Ok(c) => c,
            Err(err) => {
                if let Some(t) = trace.as_deref_mut() {
                    t.log(
                        "DISCOVER",
                        format!("attempt={} mode={mode_label} client build error: {err:#}", attempt + 1),
                    );
                }
                return Err(err);
            }
        };
        let mut latest = None;
        let mut collected_notes = Vec::new();
        let mut page1_etag = None;
        let mut attempt_error: Option<anyhow::Error> = None;
        for page in 1..=10 {
            let page_started = Instant::now();
            let mut request = client
                .get(releases_url)
                .header(reqwest::header::ACCEPT, "application/vnd.github+json")
                .header("X-GitHub-Api-Version", "2022-11-28")
                .query(&[("per_page", 100), ("page", page)]);
            if page == 1 {
                if let Some(tag) = etag {
                    request = request.header(reqwest::header::IF_NONE_MATCH, tag);
                }
            }
            let mut response = match request.send().await {
                Ok(resp) => resp,
                Err(err) => {
                    if let Some(t) = trace.as_deref_mut() {
                        t.log(
                            "DISCOVER",
                            format!(
                                "attempt={} mode={mode_label} page={page} request error ({}ms): {err:#}",
                                attempt + 1,
                                page_started.elapsed().as_millis()
                            ),
                        );
                    }
                    attempt_error = Some(err.into());
                    break;
                }
            };
            let status = response.status();
            let rate_rem = response
                .headers()
                .get("x-ratelimit-remaining")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("-")
                .to_owned();
            let rate_reset = response
                .headers()
                .get("x-ratelimit-reset")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("-")
                .to_owned();
            let resp_etag = response
                .headers()
                .get(reqwest::header::ETAG)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            if let Some(t) = trace.as_deref_mut() {
                t.log(
                    "DISCOVER",
                    format!(
                        "attempt={} mode={mode_label} page={page} HTTP {} ({}ms) ratelimit_rem={rate_rem} ratelimit_reset={rate_reset} etag={}",
                        attempt + 1,
                        status.as_u16(),
                        page_started.elapsed().as_millis(),
                        resp_etag.as_deref().unwrap_or("-")
                    ),
                );
            }
            if page == 1 && status == reqwest::StatusCode::NOT_MODIFIED {
                if let Some(t) = trace.as_deref_mut() {
                    t.log("DISCOVER", "Result: 304 Not Modified");
                }
                return Ok(DiscoverOutcome::NotModified);
            }
            if !status.is_success() {
                let retry_after = parse_rate_limit_delay(response.headers());
                let err = anyhow::Error::new(HttpStatusError {
                    message: format!("Release list unavailable (HTTP {status})."),
                    retry_after,
                });
                if let Some(t) = trace.as_deref_mut() {
                    t.log(
                        "DISCOVER",
                        format!("HTTP failure status={status} retry_after={retry_after:?}"),
                    );
                }
                if status.is_server_error() && attempt + 1 < modes.len() {
                    attempt_error = Some(err);
                    break;
                }
                return Err(err);
            }
            if page == 1 {
                page1_etag = resp_etag;
            }
            let mut json = Vec::new();
            let mut chunk_failed = false;
            loop {
                match response.chunk().await {
                    Ok(Some(chunk)) => {
                        ensure!(
                            json.len() + chunk.len() <= 16 * 1024 * 1024,
                            "Release list exceeds maximum allowed size."
                        );
                        json.extend_from_slice(&chunk);
                    }
                    Ok(None) => break,
                    Err(err) => {
                        if let Some(t) = trace.as_deref_mut() {
                            t.log(
                                "DISCOVER",
                                format!(
                                    "attempt={} mode={mode_label} page={page} body chunk error after {} bytes: {err:#}",
                                    attempt + 1,
                                    json.len()
                                ),
                            );
                        }
                        attempt_error = Some(err.into());
                        chunk_failed = true;
                        break;
                    }
                }
            }
            if chunk_failed {
                break;
            }
            let items: Vec<serde_json::Value> = match serde_json::from_slice(&json) {
                Ok(parsed) => parsed,
                Err(err) => {
                    if let Some(t) = trace.as_deref_mut() {
                        t.log(
                            "DISCOVER",
                            format!(
                                "attempt={} mode={mode_label} page={page} invalid JSON ({} bytes): {err}",
                                attempt + 1,
                                json.len()
                            ),
                        );
                    }
                    attempt_error = Some(anyhow::anyhow!(
                        "Invalid GitHub Releases JSON response: {err}"
                    ));
                    break;
                }
            };
            let last = items.len() < 100;
            let raw_count = items.len();
            let releases: Vec<GitHubRelease> = items
                .into_iter()
                .filter_map(|item| serde_json::from_value(item).ok())
                .collect();
            if let Some(t) = trace.as_deref_mut() {
                let branch_tags: Vec<String> = releases
                    .iter()
                    .filter(|r| r.target_commitish == platform.branch())
                    .take(8)
                    .map(|r| {
                        let ver = r.tag_name.trim_start_matches('v');
                        let expected_asset = platform.asset_name(ver);
                        let asset_info = r
                            .assets
                            .iter()
                            .find(|a| a.name == expected_asset)
                            .map(|a| {
                                format!(
                                    "asset=ok(state={},size={},digest={})",
                                    a.state,
                                    a.size,
                                    a.digest.is_some()
                                )
                            })
                            .unwrap_or_else(|| format!("asset=missing({expected_asset})"));
                        format!(
                            "{}(draft={},pre={},num={:?},{asset_info})",
                            r.tag_name,
                            r.draft,
                            r.prerelease,
                            platform.number(&r.tag_name)
                        )
                    })
                    .collect();
                t.log(
                    "DISCOVER",
                    format!(
                        "page={page} body_bytes={} raw_items={raw_count} parsed={} matching_branch_sample=[{}]",
                        json.len(),
                        releases.len(),
                        branch_tags.join(", ")
                    ),
                );
            }
            if aggregate_notes {
                collected_notes.extend(collect_release_notes(&releases, platform, &eligible));
            }
            if let Some(found) =
                select_release_with_notes(releases, platform, &eligible, aggregate_notes)
            {
                if latest.as_ref().is_none_or(|(number, _)| found.0 > *number) {
                    latest = Some(found);
                }
            }
            if last {
                break;
            }
        }
        if let Some(err) = attempt_error {
            let entry = format!("{mode_label}: {err:#}");
            if !attempt_errors.contains(&entry) {
                attempt_errors.push(entry);
            }
            last_error = Some(err);
            continue;
        }
        let release = latest.map(|(target_number, mut release)| {
            if aggregate_notes {
                let composed = compose_release_notes(&collected_notes, target_number);
                if !composed.is_empty() {
                    release.notes = composed;
                }
            }
            release
        });
        if let Some(t) = trace.as_deref_mut() {
            match &release {
                Some(r) => t.log(
                    "DISCOVER",
                    format!(
                        "Selected release: version={} channel={} size={} sha256={} url={} sig_url={}",
                        r.version,
                        r.channel,
                        r.size,
                        r.sha256,
                        r.url,
                        r.signature_url.as_deref().unwrap_or("(none)")
                    ),
                ),
                None => t.log("DISCOVER", "No eligible release found for current version/mode"),
            }
        }
        return Ok(DiscoverOutcome::Found {
            release,
            etag: page1_etag,
        });
    }
    if attempt_errors.len() > 1 {
        anyhow::bail!(
            "Update check failed across connection modes ({}).",
            attempt_errors.join(" | ")
        );
    }
    Err(last_error.unwrap_or_else(|| anyhow::anyhow!("Update check request failed.")))
}

async fn discover_with_notes_traced(
    platform: Platform,
    eligible: impl Fn(Version) -> bool,
    aggregate_notes: bool,
    trace: Option<&mut UpdateTrace>,
) -> Result<Option<Release>> {
    match discover_from_with_notes_traced(RELEASES, platform, eligible, None, aggregate_notes, trace)
        .await?
    {
        DiscoverOutcome::Found { release, .. } => Ok(release),
        DiscoverOutcome::NotModified => Ok(None),
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
async fn discover_traced(
    platform: Platform,
    eligible: impl Fn(Version) -> bool,
    trace: Option<&mut UpdateTrace>,
) -> Result<Option<Release>> {
    discover_with_notes_traced(platform, eligible, true, trace).await
}

fn check_latest_update_with_trace(
    etag: Option<String>,
    mode: CheckMode,
    trace: &mut UpdateTrace,
) -> CheckResult {
    trace.log(
        "CHECK",
        format!(
            "Starting update check (etag={})",
            etag.as_deref().unwrap_or("(none)")
        ),
    );
    trace.log_environment();
    let Some(platform) = Platform::installed_traced(Some(trace)) else {
        trace.log(
            "CHECK",
            "Platform::installed returned None; skipping GitHub Releases query",
        );
        return CheckResult::Found {
            release: None,
            etag: None,
        };
    };
    let Some(number) = platform.number(env!("QUASAR_RELEASE_VERSION")) else {
        trace.log(
            "CHECK",
            format!("Invalid build version format: {}", env!("QUASAR_RELEASE_VERSION")),
        );
        return CheckResult::Failed {
            detail: Some("Invalid build version format.".to_owned()),
            retry_after: None,
        };
    };
    let rt = match runtime() {
        Ok(rt) => rt,
        Err(err) => {
            trace.log("CHECK", format!("Failed to build tokio runtime: {err:#}"));
            return CheckResult::Failed {
                detail: Some(format!("{err:#}")),
                retry_after: None,
            };
        }
    };
    let outcome = rt.block_on(async {
        tokio::time::timeout(
            Duration::from_secs(75),
            discover_from_with_notes_traced(
                RELEASES,
                platform,
                |candidate| platform.matches_mode(mode, number, candidate),
                etag.as_deref(),
                !mode.is_downgrade(),
                Some(trace),
            ),
        )
        .await
    });
    match outcome {
        Ok(Ok(DiscoverOutcome::Found { release, etag })) => {
            if let Some(rel) = &release {
                trace.set_target(&rel.version);
            }
            CheckResult::Found { release, etag }
        }
        Ok(Ok(DiscoverOutcome::NotModified)) => CheckResult::NotModified,
        Ok(Err(err)) => {
            let retry_after = err
                .downcast_ref::<HttpStatusError>()
                .and_then(|e| e.retry_after);
            trace.log("CHECK", format!("ERROR: {err:#} (retry_after={retry_after:?})"));
            CheckResult::Failed {
                detail: Some(format!("{err:#}")),
                retry_after,
            }
        }
        Err(_) => {
            trace.log("CHECK", "ERROR: Update check timed out (75s)");
            CheckResult::Failed {
                detail: Some("Update check timed out.".into()),
                retry_after: None,
            }
        }
    }
}

fn latest_update_for_mode(
    mode: CheckMode,
    trace: &mut UpdateTrace,
) -> Result<Option<Release>> {
    let Some(platform) = Platform::installed_traced(Some(trace)) else {
        trace.log("RECHECK", "Platform::installed returned None before download");
        return Ok(None);
    };
    let number = platform
        .number(env!("QUASAR_RELEASE_VERSION"))
        .context("Invalid build version format.")?;
    runtime()?.block_on(async {
        tokio::time::timeout(
            Duration::from_secs(70),
            discover_with_notes_traced(
                platform,
                |candidate| platform.matches_mode(mode, number, candidate),
                !mode.is_downgrade(),
                Some(trace),
            ),
        )
        .await?
    })
}

const DOWNLOAD_BACKOFF_MS: [u64; 7] = [0, 500, 1_000, 2_000, 4_000, 8_000, 15_000];

fn validate_content_range(header: &str, expected_start: u64, expected_total: u64) -> bool {
    let Some(rest) = header.trim().strip_prefix("bytes ") else {
        return false;
    };
    let Some((range_part, total_part)) = rest.trim().split_once('/') else {
        return false;
    };
    let Some((start_str, end_str)) = range_part.trim().split_once('-') else {
        return false;
    };
    let Ok(start) = start_str.trim().parse::<u64>() else {
        return false;
    };
    let Ok(end) = end_str.trim().parse::<u64>() else {
        return false;
    };
    if start != expected_start || end < start {
        return false;
    }
    let total_str = total_part.trim();
    if total_str == "*" {
        return expected_total == 0 || end < expected_total;
    }
    let Ok(total) = total_str.parse::<u64>() else {
        return false;
    };
    total == expected_total && end < total
}

async fn download(
    release: &Release,
    mut file: std::fs::File,
    cancel: &AtomicBool,
    mut trace: Option<&mut UpdateTrace>,
    mut progress: impl FnMut(f32),
) -> Result<()> {
    ensure!(
        !cancel.load(Ordering::Relaxed),
        "Update download was canceled."
    );
    if let Some(t) = trace.as_deref_mut() {
        t.log(
            "DOWNLOAD",
            format!(
                "Starting download: version={} url={} expected_size={} expected_sha256={}",
                release.version, release.url, release.size, release.sha256
            ),
        );
    }
    let build_download_client = |allow_system_proxy: bool| {
        build_http_client_mode(
            reqwest::Client::builder()
                .user_agent(concat!("QUASAR/", env!("QUASAR_RELEASE_VERSION")))
                .http1_only()
                .pool_max_idle_per_host(0)
                .connect_timeout(Duration::from_secs(15))
                .read_timeout(Duration::from_secs(30))
                .timeout(Duration::from_secs(30 * 60))
                .redirect(reqwest::redirect::Policy::custom(|attempt| {
                    let url = attempt.url();
                    if attempt.previous().len() <= 4
                        && url.scheme() == "https"
                        && url.port_or_known_default() == Some(443)
                        && matches!(
                            url.host_str(),
                            Some(
                                "release-assets.githubusercontent.com"
                                    | "objects.githubusercontent.com"
                            )
                        )
                    {
                        attempt.follow()
                    } else {
                        attempt.error("Unexpected redirect while downloading update.")
                    }
                })),
            allow_system_proxy,
        )
    };
    let is_loopback = reqwest::Url::parse(&release.url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .is_some_and(|h| matches!(h.as_str(), "127.0.0.1" | "localhost" | "::1"));
    let mut received: u64 = 0;
    let mut hash = Sha256::new();
    let mut percent = 0;
    let mut next_log_milestone: u64 = 25;
    let mut last_error: Option<anyhow::Error> = None;
    let mut sticky_proxy_mode: Option<bool> = None;
    for (attempt, &delay_ms) in DOWNLOAD_BACKOFF_MS.iter().enumerate() {
        ensure!(
            !cancel.load(Ordering::Relaxed),
            "Update download was canceled."
        );
        if delay_ms > 0 {
            let mut slept = 0u64;
            while slept < delay_ms {
                let step = (delay_ms - slept).min(100);
                tokio::time::sleep(Duration::from_millis(step)).await;
                slept += step;
                ensure!(
                    !cancel.load(Ordering::Relaxed),
                    "Update download was canceled."
                );
            }
        }
        let allow_system_proxy = if is_loopback {
            false
        } else if let Some(sticky) = sticky_proxy_mode {
            sticky
        } else {
            attempt % 2 == 0
        };
        let mode_label = if allow_system_proxy {
            "system-proxy"
        } else {
            "direct"
        };
        let attempt_started = Instant::now();
        let client = build_download_client(allow_system_proxy)?;
        let mut req = client.get(&release.url);
        if received > 0 {
            req = req.header(reqwest::header::RANGE, format!("bytes={received}-"));
        }
        if let Some(t) = trace.as_deref_mut() {
            t.log(
                "DOWNLOAD",
                format!(
                    "attempt={} mode={mode_label} resume_offset={received}",
                    attempt + 1
                ),
            );
        }
        let mut response = match req.send().await {
            Ok(resp) => resp,
            Err(err) => {
                if let Some(t) = trace.as_deref_mut() {
                    t.log(
                        "DOWNLOAD",
                        format!(
                            "attempt={} mode={mode_label} send error ({}ms): {err:#}",
                            attempt + 1,
                            attempt_started.elapsed().as_millis()
                        ),
                    );
                }
                last_error = Some(err.into());
                continue;
            }
        };
        ensure!(
            !cancel.load(Ordering::Relaxed),
            "Update download was canceled."
        );
        let status = response.status();
        let final_host = response
            .url()
            .host_str()
            .unwrap_or("(unknown)")
            .to_owned();
        let content_len = response
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("-")
            .to_owned();
        let content_range = response
            .headers()
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("-")
            .to_owned();
        if let Some(t) = trace.as_deref_mut() {
            t.log(
                "DOWNLOAD",
                format!(
                    "attempt={} mode={mode_label} HTTP {} final_host={final_host} content_length={content_len} content_range={content_range} ({}ms)",
                    attempt + 1,
                    status.as_u16(),
                    attempt_started.elapsed().as_millis()
                ),
            );
        }
        if received > 0 && status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
            if let Some(t) = trace.as_deref_mut() {
                t.log("DOWNLOAD", "HTTP 416 Range Not Satisfiable: resetting partial file to 0");
            }
            file.seek(SeekFrom::Start(0))?;
            file.set_len(0)?;
            received = 0;
            hash = Sha256::new();
            percent = 0;
            continue;
        }
        if !status.is_success() {
            let err = anyhow::anyhow!("Update archive unavailable for download (HTTP {status}).");
            if status.is_server_error() || status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                last_error = Some(err);
                continue;
            }
            return Err(err);
        }
        if received > 0 && status == reqwest::StatusCode::PARTIAL_CONTENT {
            if !validate_content_range(&content_range, received, release.size) {
                if let Some(t) = trace.as_deref_mut() {
                    t.log(
                        "DOWNLOAD",
                        format!(
                            "HTTP 206 Content-Range mismatch (got '{content_range}', expected start={received} total={}): resetting partial file to 0",
                            release.size
                        ),
                    );
                }
                file.seek(SeekFrom::Start(0))?;
                file.set_len(0)?;
                received = 0;
                hash = Sha256::new();
                percent = 0;
                continue;
            }
        }
        if received > 0 && status == reqwest::StatusCode::OK {
            if let Some(t) = trace.as_deref_mut() {
                t.log("DOWNLOAD", "Server ignored Range (HTTP 200): restarting download from 0");
            }
            file.seek(SeekFrom::Start(0))?;
            file.set_len(0)?;
            received = 0;
            hash = Sha256::new();
            percent = 0;
        }
        let mut stream_err: Option<anyhow::Error> = None;
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    ensure!(
                        !cancel.load(Ordering::Relaxed),
                        "Update download was canceled."
                    );
                    if !chunk.is_empty() && !is_loopback && sticky_proxy_mode.is_none() {
                        sticky_proxy_mode = Some(allow_system_proxy);
                    }
                    received += chunk.len() as u64;
                    ensure!(
                        received <= release.size,
                        "Unexpected update archive size (exceeded {} bytes).",
                        release.size
                    );
                    file.write_all(&chunk)?;
                    hash.update(&chunk);
                    let next = 100 * received / release.size.max(1);
                    if next != percent {
                        percent = next;
                        if percent >= next_log_milestone {
                            if let Some(t) = trace.as_deref_mut() {
                                let elapsed_ms = attempt_started.elapsed().as_millis().max(1);
                                let kbps = (received as u128 * 1000) / (elapsed_ms * 1024);
                                t.log(
                                    "DOWNLOAD",
                                    format!(
                                        "Progress: {percent}% ({received}/{} bytes, ~{kbps} KiB/s)",
                                        release.size
                                    ),
                                );
                            }
                            while next_log_milestone <= percent {
                                next_log_milestone += 25;
                            }
                        }
                        progress(received as f32 / release.size.max(1) as f32);
                    }
                }
                Ok(None) => break,
                Err(err) => {
                    if let Some(t) = trace.as_deref_mut() {
                        t.log(
                            "DOWNLOAD",
                            format!(
                                "attempt={} stream error at {received}/{} bytes: {err:#}",
                                attempt + 1,
                                release.size
                            ),
                        );
                    }
                    stream_err = Some(err.into());
                    break;
                }
            }
        }
        if let Some(err) = stream_err {
            last_error = Some(err);
            continue;
        }
        if received == release.size {
            if let Some(t) = trace.as_deref_mut() {
                t.log(
                    "DOWNLOAD",
                    format!(
                        "Received all {received} bytes in {}ms",
                        attempt_started.elapsed().as_millis()
                    ),
                );
            }
            last_error = None;
            break;
        }
        let size_err = anyhow::anyhow!(
            "Update archive integrity check failed (size mismatch: received {} of {} bytes).",
            received,
            release.size
        );
        if let Some(t) = trace.as_deref_mut() {
            t.log("DOWNLOAD", format!("attempt={} {size_err}", attempt + 1));
        }
        last_error = Some(size_err);
    }
    if let Some(err) = last_error {
        return Err(err);
    }
    ensure!(
        !cancel.load(Ordering::Relaxed),
        "Update download was canceled."
    );
    ensure!(
        received == release.size,
        "Update archive integrity check failed (size mismatch: received {} of {} bytes).",
        received,
        release.size
    );
    let actual_sha256 = format!("{:x}", hash.finalize());
    if let Some(t) = trace.as_deref_mut() {
        t.log(
            "DOWNLOAD",
            format!(
                "SHA-256 check: actual={actual_sha256} expected={} match={}",
                release.sha256,
                actual_sha256 == release.sha256
            ),
        );
    }
    ensure!(
        actual_sha256 == release.sha256,
        "Update archive integrity check failed (SHA-256 mismatch)."
    );
    file.flush()?;
    file.sync_all()?;
    Ok(())
}

async fn download_signature(
    sig_url: &str,
    expected_size: Option<u64>,
    cancel: &AtomicBool,
    mut trace: Option<&mut UpdateTrace>,
) -> Result<String> {
    ensure!(
        !cancel.load(Ordering::Relaxed),
        "Update signature download was canceled."
    );
    let build_sig_client = |allow_system_proxy: bool| {
        build_http_client_mode(
            reqwest::Client::builder()
                .user_agent(concat!("QUASAR/", env!("QUASAR_RELEASE_VERSION")))
                .http1_only()
                .pool_max_idle_per_host(0)
                .connect_timeout(Duration::from_secs(12))
                .read_timeout(Duration::from_secs(15))
                .timeout(Duration::from_secs(30))
                .redirect(reqwest::redirect::Policy::custom(|attempt| {
                    let url = attempt.url();
                    if attempt.previous().len() <= 4
                        && url.scheme() == "https"
                        && url.port_or_known_default() == Some(443)
                        && matches!(
                            url.host_str(),
                            Some(
                                "release-assets.githubusercontent.com"
                                    | "objects.githubusercontent.com"
                            )
                        )
                    {
                        attempt.follow()
                    } else {
                        attempt.error("Unexpected redirect while downloading release signature.")
                    }
                })),
            allow_system_proxy,
        )
    };
    let is_loopback = reqwest::Url::parse(sig_url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .is_some_and(|h| matches!(h.as_str(), "127.0.0.1" | "localhost" | "::1"));
    let modes: &[bool] = if is_loopback {
        &[false]
    } else {
        &[true, false, true]
    };
    let mut last_error: Option<anyhow::Error> = None;
    for (attempt, &allow_system_proxy) in modes.iter().enumerate() {
        ensure!(
            !cancel.load(Ordering::Relaxed),
            "Update signature download was canceled."
        );
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(300 * attempt as u64)).await;
        }
        let client = build_sig_client(allow_system_proxy)?;
        let mut response = match client.get(sig_url).send().await {
            Ok(resp) => resp,
            Err(err) => {
                last_error = Some(err.into());
                continue;
            }
        };
        let status = response.status();
        if !status.is_success() {
            let err = anyhow::anyhow!("Release signature unavailable (HTTP {status}).");
            if status.is_server_error() || status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                last_error = Some(err);
                continue;
            }
            return Err(err);
        }
        let mut bytes = Vec::new();
        let mut stream_err: Option<anyhow::Error> = None;
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    ensure!(
                        !cancel.load(Ordering::Relaxed),
                        "Update signature download was canceled."
                    );
                    ensure!(
                        (bytes.len() + chunk.len()) as u64 <= MAX_SIGNATURE_ASSET,
                        "Release signature exceeds maximum allowed size."
                    );
                    bytes.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(err) => {
                    stream_err = Some(err.into());
                    break;
                }
            }
        }
        if let Some(err) = stream_err {
            last_error = Some(err);
            continue;
        }
        if let Some(expected) = expected_size.filter(|&sz| sz > 0) {
            ensure!(
                bytes.len() as u64 == expected,
                "Release signature size mismatch: received {} of {} bytes.",
                bytes.len(),
                expected
            );
        }
        let text = String::from_utf8(bytes).context("Release signature is not valid UTF-8.")?;
        if let Some(t) = trace.as_deref_mut() {
            t.log(
                "SIGNATURE",
                format!(
                    "Downloaded companion signature asset ({} bytes) from {sig_url}",
                    text.len()
                ),
            );
        }
        return Ok(text);
    }
    Err(last_error.unwrap_or_else(|| anyhow::anyhow!("Release signature download failed.")))
}

async fn verify_staged_release_signature(
    release: &Release,
    package_path: &std::path::Path,
    pinned_pubkey: Option<&str>,
    policy: ReleaseSignaturePolicy,
    cancel: &AtomicBool,
    trace: &mut UpdateTrace,
) -> Result<()> {
    let pinned_pubkey = pinned_pubkey.map(str::trim).filter(|s| !s.is_empty());
    let has_pinned_key = pinned_pubkey.is_some();
    let sig_text = match release.signature_url.as_deref() {
        Some(sig_url) => match download_signature(sig_url, release.signature_size, cancel, Some(trace)).await {
            Ok(text) => Some(text),
            Err(err) => {
                if policy == ReleaseSignaturePolicy::Required || has_pinned_key {
                    trace.log(
                        "SIGNATURE",
                        format!(
                            "Ed25519 SSHSIG verification FAILED (policy={policy:?}, channel={}, version={}): failed to download signature: {err:#}",
                            release.channel, release.version
                        ),
                    );
                    return Err(err);
                }
                trace.log(
                    "SIGNATURE",
                    format!(
                        "Optional companion .sig asset unavailable without pinned key (channel={}, version={}): {err:#}",
                        release.channel, release.version
                    ),
                );
                None
            }
        },
        None => None,
    };

    let payload = if has_pinned_key && sig_text.is_some() {
        std::fs::read(package_path)
            .context("Failed to read staged update package for signature verification.")?
    } else {
        Vec::new()
    };

    let verdict = enforce_release_signature(
        policy,
        pinned_pubkey,
        &release.channel,
        &release.version,
        &payload,
        sig_text.as_deref(),
    );
    match &verdict {
        Ok(()) => {
            if has_pinned_key && sig_text.is_some() {
                trace.log(
                    "SIGNATURE",
                    format!(
                        "Ed25519 SSHSIG verification PASSED (policy={policy:?}, channel={}, version={})",
                        release.channel, release.version
                    ),
                );
            } else {
                trace.log(
                    "SIGNATURE",
                    format!(
                        "Ed25519 SSHSIG verification skipped (policy={policy:?}, pinned_pubkey={has_pinned_key}, sig_present={})",
                        sig_text.is_some()
                    ),
                );
            }
        }
        Err(err) => {
            trace.log(
                "SIGNATURE",
                format!(
                    "Ed25519 SSHSIG verification FAILED (policy={policy:?}, channel={}, version={}): {err:#}",
                    release.channel, release.version
                ),
            );
        }
    }
    verdict
}

struct Prepared {
    stage: tempfile::TempDir,
    protocol_log: Option<PathBuf>,
    trace: UpdateTrace,
    #[cfg(windows)]
    powershell: PathBuf,
    #[cfg(windows)]
    setup_exe: Option<PathBuf>,
    #[cfg(windows)]
    portable: bool,
    #[cfg(target_os = "linux")]
    target: String,
    #[cfg(target_os = "linux")]
    candidate_sha256: String,
    #[cfg(target_os = "linux")]
    recovery_sha256: String,
    #[cfg(target_os = "linux")]
    is_downgrade: bool,
}

#[cfg(windows)]
fn powershell() -> Result<PathBuf> {
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buffer = [0; 32768];
    let size = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    ensure!(
        size > 0 && size < buffer.len(),
        "Windows system directory is unavailable."
    );
    use std::os::windows::ffi::OsStringExt;
    Ok(
        PathBuf::from(std::ffi::OsString::from_wide(&buffer[..size]))
            .join("WindowsPowerShell/v1.0/powershell.exe"),
    )
}

#[cfg(windows)]
fn decode_windows_output(bytes: &[u8]) -> String {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.trim().to_owned();
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetOEMCP() -> u32;
    }
    let cp = unsafe { GetOEMCP() };
    let encoding = match cp {
        866 => encoding_rs::IBM866,
        1251 => encoding_rs::WINDOWS_1251,
        1250 => encoding_rs::WINDOWS_1250,
        1252 | 437 | 850 => encoding_rs::WINDOWS_1252,
        936 => encoding_rs::GBK,
        932 => encoding_rs::SHIFT_JIS,
        949 => encoding_rs::EUC_KR,
        950 => encoding_rs::BIG5,
        _ => encoding_rs::UTF_8,
    };
    let (decoded, _, _) = encoding.decode(bytes);
    decoded.trim().to_owned()
}

#[cfg(windows)]
fn windows_powershell_command_script(mode: &str) -> String {
    format!(
        "$ErrorActionPreference='Stop';\
         try{{[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)}}catch{{}};\
         try{{[Threading.Thread]::CurrentThread.CurrentUICulture=[Globalization.CultureInfo]::InvariantCulture;\
         [Threading.Thread]::CurrentThread.CurrentCulture=[Globalization.CultureInfo]::InvariantCulture}}catch{{}};\
         $s=if($env:QUASAR_UPDATE_STAGE){{$env:QUASAR_UPDATE_STAGE}}else{{(Get-Location).Path}};\
         $c=[IO.File]::ReadAllText((Join-Path $s 'update.ps1'),[Text.UTF8Encoding]::new($false));\
         & ([scriptblock]::Create($c)) -Mode '{mode}' -Stage $s"
    )
}

impl Prepared {
    #[cfg(windows)]
    fn command(&self, mode: &str) -> Command {
        let script = windows_powershell_command_script(mode);
        let mut command = Command::new(&self.powershell);
        if mode == "Install" {
            command.arg("-STA");
        }
        command
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                &script,
            ])
            .current_dir(self.stage.path())
            .env("QUASAR_UPDATE_STAGE", self.stage.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x08000000);
        command
    }

    #[cfg(windows)]
    fn launch_windows_setup(&self) -> Result<u32> {
        let setup_exe = self
            .setup_exe
            .as_ref()
            .context("Missing native Windows setup installer path.")?;
        let target_exe = std::env::current_exe()?;
        let pid_str = std::process::id().to_string();
        let lang_code = crate::i18n::language().code();
        if let Some(log_path) = &self.protocol_log {
            append_protocol_line(
                log_path,
                "LAUNCH",
                &format!(
                    "Spawning native Windows setup installer: exe={} target={} parent_pid={pid_str} portable={}",
                    setup_exe.display(),
                    target_exe.display(),
                    self.portable
                ),
            );
        }
        let mut cmd = Command::new(setup_exe);
        cmd.args(["--update", "--target-exe"])
            .arg(&target_exe)
            .args(["--parent-pid", &pid_str, "--lang", lang_code]);
        if self.portable {
            cmd.arg("--portable");
        }
        if let Some(log_path) = &self.protocol_log {
            cmd.arg("--protocol-log").arg(log_path);
        }
        let mut child = cmd
            .current_dir(self.stage.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let pid = child.id();
        let probe_deadline = Instant::now() + Duration::from_millis(120);
        while Instant::now() < probe_deadline {
            match child.try_wait() {
                Ok(Some(status)) => {
                    ensure!(
                        status.success(),
                        "Windows setup installer exited immediately with status {:?}.",
                        status.code()
                    );
                    break;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                Err(_) => break,
            }
        }
        if let Some(log_path) = &self.protocol_log {
            append_protocol_line(
                log_path,
                "LAUNCH",
                &format!("Spawned native Windows setup installer pid={pid}"),
            );
        }
        Ok(pid)
    }

    fn launch(self) -> Result<()> {
        #[cfg(target_os = "linux")]
        let protocol_log_arg = self
            .protocol_log
            .as_ref()
            .and_then(|p| p.to_str())
            .unwrap_or("");
        #[cfg(windows)]
        {
            if self.setup_exe.is_some() {
                let _ = self.launch_windows_setup()?;
            } else {
                if let Some(log_path) = &self.protocol_log {
                    append_protocol_line(
                        log_path,
                        "LAUNCH",
                        &format!(
                            "Spawning Windows PowerShell Install helper: exe={} stage={}",
                            self.powershell.display(),
                            self.stage.path().display()
                        ),
                    );
                }
                let child = self.command("Install").spawn()?;
                if let Some(log_path) = &self.protocol_log {
                    append_protocol_line(
                        log_path,
                        "LAUNCH",
                        &format!("Spawned Windows installer helper pid={}", child.id()),
                    );
                }
            }
        }
        #[cfg(target_os = "linux")]
        {
            let action = if self.is_downgrade {
                "downgrade"
            } else {
                "upgrade"
            };
            let parent_pid = std::process::id().to_string();
            if let Some(log_path) = &self.protocol_log {
                append_protocol_line(
                    log_path,
                    "LAUNCH",
                    &format!(
                        "Spawning /bin/sh update.sh old={} new={} action={action} parent_pid={parent_pid} stage={} protocol_log={protocol_log_arg}",
                        env!("QUASAR_RELEASE_VERSION"),
                        self.target,
                        self.stage.path().display()
                    ),
                );
            }
            let child = Command::new("/bin/sh")
                .args([
                    "update.sh",
                    env!("QUASAR_RELEASE_VERSION"),
                    &self.target,
                    &self.candidate_sha256,
                    &self.recovery_sha256,
                    &parent_pid,
                    action,
                    protocol_log_arg,
                ])
                .current_dir(self.stage.path())
                .env_remove("QUASAR_UPDATE_FAILED")
                .env_remove("QUASAR_UPDATE_RECOVERY")
                .env_remove("QUASAR_UPDATE_CANCELLED")
                .env_remove("QUASAR_UPDATE_ERROR")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?;
            if let Some(log_path) = &self.protocol_log {
                append_protocol_line(
                    log_path,
                    "LAUNCH",
                    &format!("Spawned /bin/sh update.sh pid={}", child.id()),
                );
            }
        }
        let _ = self.stage.keep();
        Ok(())
    }
}



#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn configure_posix_locale(command: &mut Command) {
    command
        .env("LC_ALL", "C")
        .env("LANG", "C")
        .env_remove("LANGUAGE")
        .env_remove("LC_MESSAGES");
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn rpm_digest_ok(status_ok: bool, _output: &str) -> bool {
    status_ok
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn rpm_verify_digest_args() -> &'static [&'static str] {
    &["--define", "_pkgverify_level digest", "-K", "--nosignature"]
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_rpm_version_output(raw: &str) -> Option<String> {
    let text = raw.trim();
    let version = text
        .strip_prefix("quasar-terminal 0 ")?
        .strip_suffix(" x86_64")?;
    (!version.is_empty() && !version.contains(char::is_whitespace)).then(|| version.to_owned())
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn rpm_header_sha256_valid(value: &str) -> bool {
    let trimmed = value.trim();
    trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit())
}

fn prepare(
    release: &Release,
    portable: bool,
    is_downgrade: bool,
    ctx: &egui::Context,
    sender: &Sender<Event>,
    cancel: &AtomicBool,
    trace: &mut UpdateTrace,
) -> Result<Prepared> {
    trace.set_target(&release.version);
    trace.log(
        "PREPARE",
        format!(
            "Starting preparation: target={} portable={portable} is_downgrade={is_downgrade} size={} sha256={}",
            release.version, release.size, release.sha256
        ),
    );
    ensure!(
        !cancel.load(Ordering::Relaxed),
        "Update preparation was canceled."
    );
    let stage = tempfile::Builder::new()
        .prefix("QUASAR-update-")
        .tempdir()?;
    trace.log(
        "PREPARE",
        format!("Created staging dir: {}", stage.path().display()),
    );
    #[cfg(windows)]
    crate::storage::protect_directory(stage.path())?;
    let protocol_log = crate::storage::path(PROTOCOL_LOG_FILE).ok();
    trace.log(
        "PREPARE",
        format!(
            "Handoff protocol log path: {}",
            protocol_log
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "(unavailable)".to_owned())
        ),
    );
    #[cfg(windows)]
    let is_setup_exe = release.url.ends_with("-win64-setup.exe");
    let mut prepared = Prepared {
        stage,
        protocol_log,
        trace: trace.clone(),
        #[cfg(windows)]
        powershell: powershell()?,
        #[cfg(windows)]
        setup_exe: None,
        #[cfg(windows)]
        portable,
        #[cfg(target_os = "linux")]
        target: release.version.clone(),
        #[cfg(target_os = "linux")]
        candidate_sha256: release.sha256.clone(),
        #[cfg(target_os = "linux")]
        recovery_sha256: String::new(),
        #[cfg(target_os = "linux")]
        is_downgrade,
    };
    #[cfg(windows)]
    let _ = is_downgrade;
    let dir = prepared.stage.path().to_path_buf();
    #[cfg(windows)]
    let package_path = if is_setup_exe {
        dir.join("setup.exe")
    } else {
        dir.join("package.zip")
    };
    #[cfg(target_os = "linux")]
    let package_path = dir.join("candidate.rpm");
    let file = std::fs::File::create_new(&package_path)?;
    let rt = runtime()?;
    rt.block_on(download(release, file, cancel, Some(trace), |fraction| {
        publish(ctx, sender, Event::Progress(fraction));
    }))?;
    ensure!(
        !cancel.load(Ordering::Relaxed),
        "Update preparation was canceled."
    );
    let pinned_pubkey = configured_release_pubkey();
    let sig_policy = release_signature_policy(pinned_pubkey);
    rt.block_on(verify_staged_release_signature(
        release,
        &package_path,
        pinned_pubkey,
        sig_policy,
        cancel,
        trace,
    ))?;
    ensure!(
        !cancel.load(Ordering::Relaxed),
        "Update preparation was canceled."
    );
    trace.log(
        "EXTRACT",
        "Download finished; starting package verification and extraction",
    );
    publish(ctx, sender, Event::Extracting);
    #[cfg(windows)]
    {
        if is_setup_exe {
            verify_windows_setup_binary(&package_path, &release.version, trace)?;
            prepared.setup_exe = Some(package_path);
        } else {
            prepare_windows(&prepared, release, portable, cancel, trace)?;
        }
    }
    #[cfg(target_os = "linux")]
    {
        let _ = portable;
        prepare_fedora(&mut prepared, release, cancel, trace)?;
    }
    ensure!(
        !cancel.load(Ordering::Relaxed),
        "Update preparation was canceled."
    );
    trace.log("PREPARE", "Preparation completed successfully");
    prepared.trace = trace.clone();
    Ok(prepared)
}

#[cfg(windows)]
fn verify_windows_setup_binary(
    path: &std::path::Path,
    expected_version: &str,
    trace: &mut UpdateTrace,
) -> Result<()> {
    let mut file = std::fs::File::open(path)?;
    let total_len = file.seek(SeekFrom::End(0))?;
    ensure!(total_len > 88, "Windows setup installer is truncated.");
    file.seek(SeekFrom::Start(0))?;
    let mut mz = [0u8; 2];
    file.read_exact(&mut mz)?;
    ensure!(&mz == b"MZ", "Missing MZ header in Windows setup installer.");
    file.seek(SeekFrom::Start(0x3c))?;
    let mut pe_off = [0u8; 4];
    file.read_exact(&mut pe_off)?;
    file.seek(SeekFrom::Start(u64::from(u32::from_le_bytes(pe_off))))?;
    let mut pe_sig = [0u8; 6];
    file.read_exact(&mut pe_sig)?;
    ensure!(
        &pe_sig[0..4] == b"PE\0\0" && u16::from_le_bytes([pe_sig[4], pe_sig[5]]) == 0x8664,
        "Expected a Windows x64 setup installer."
    );
    file.seek(SeekFrom::Start(total_len - 88))?;
    let mut trailer = [0u8; 88];
    file.read_exact(&mut trailer)?;
    ensure!(
        &trailer[0..8] == b"QSRSETUP",
        "Missing QSRSETUP payload trailer in Windows setup installer."
    );
    let payload_offset = u64::from_le_bytes(trailer[8..16].try_into().unwrap());
    let payload_len = u64::from_le_bytes(trailer[16..24].try_into().unwrap());
    ensure!(
        payload_offset > 0 && payload_len > 0 && payload_offset + payload_len + 88 == total_len,
        "Invalid payload trailer bounds in Windows setup installer."
    );
    let ver_raw = &trailer[56..88];
    let ver_end = ver_raw.iter().position(|&b| b == 0).unwrap_or(ver_raw.len());
    let ver_str = std::str::from_utf8(&ver_raw[..ver_end])?.trim();
    ensure!(
        ver_str == expected_version,
        "Windows setup installer version mismatch: {ver_str} != {expected_version}"
    );
    trace.log(
        "WIN_SETUP",
        format!(
            "Verified native Windows setup installer: version={ver_str} payload_len={payload_len}"
        ),
    );
    Ok(())
}

#[cfg(windows)]
fn prepare_windows(
    prepared: &Prepared,
    release: &Release,
    portable: bool,
    cancel: &AtomicBool,
    trace: &mut UpdateTrace,
) -> Result<()> {
    ensure!(
        !cancel.load(Ordering::Relaxed),
        "Update preparation was canceled."
    );
    let dir = prepared.stage.path();
    std::fs::write(dir.join("update.ps1"), include_bytes!("app_update.ps1"))?;
    let exe_str = std::env::current_exe()?
        .to_str()
        .context("Unsupported executable path.")?
        .to_owned();
    let protocol_log_str = prepared
        .protocol_log
        .as_ref()
        .and_then(|p| p.to_str())
        .unwrap_or("")
        .to_owned();
    let base_plan = serde_json::json!({
        "version": release.version,
        "current_version": env!("BATAT_VERSION"),
        "exe": exe_str,
        "pid": std::process::id(),
        "portable": portable,
        "protocol_log": protocol_log_str,
        "error": crate::i18n::text(UPDATE_ERROR),
        "rollback_error": crate::i18n::text("msg.b23998989a319a48"),
        "title": crate::i18n::text(UPDATE_TITLE),
        "ui": {
            "step_wait": crate::i18n::text("msg.679d6ea3c76c7e39"),
            "step_verify": crate::i18n::text("msg.2a11d20baaca625a"),
            "step_backup": crate::i18n::text("msg.233153713b8ba1c2"),
            "step_install": crate::i18n::text("msg.6523a43c08479d1f"),
            "step_launch": crate::i18n::text("msg.da363c94e58917c7"),
            "rollback": crate::i18n::text("msg.0eb9fab44b33f94c"),
            "notice": crate::i18n::text("msg.e422d24ede1e25b8"),
        },
    });
    std::fs::write(dir.join("plan.json"), serde_json::to_vec(&base_plan)?)?;
    trace.log(
        "WIN_PREPARE",
        format!(
            "Running PowerShell Prepare: ps={} exe={exe_str} stage={}",
            prepared.powershell.display(),
            dir.display()
        ),
    );
    let ps_started = Instant::now();
    let mut child = prepared
        .command("Prepare")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let child_stdout = child.stdout.take();
    let child_stderr = child.stderr.take();
    let stdout_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(s) = child_stdout {
            let _ = s.take(65536).read_to_end(&mut buf);
        }
        buf
    });
    let stderr_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(s) = child_stderr {
            let _ = s.take(65536).read_to_end(&mut buf);
        }
        buf
    });
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stdout_reader.join();
            let _ = stderr_reader.join();
            bail!("Update preparation was canceled.");
        }
        if let Some(status) = child.try_wait()? {
            break status;
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    let stdout_bytes = stdout_reader.join().unwrap_or_default();
    let stderr_bytes = stderr_reader.join().unwrap_or_default();
    let stderr = decode_windows_output(&stderr_bytes);
    let stdout = decode_windows_output(&stdout_bytes);
    trace.log(
        "WIN_PREPARE",
        format!(
            "PowerShell Prepare finished rc={:?} elapsed={}ms stdout_len={} stderr_len={}",
            status.code(),
            ps_started.elapsed().as_millis(),
            stdout.len(),
            stderr.len()
        ),
    );
    if !stdout.is_empty() {
        trace.log_block("WIN_PREPARE", "powershell stdout", &stdout);
    }
    if !stderr.is_empty() {
        trace.log_block("WIN_PREPARE", "powershell stderr", &stderr);
    }
    if !status.success() {
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        if detail.is_empty() {
            bail!("Failed to prepare update installation (exit {:?}).", status.code());
        }
        bail!("Failed to prepare update installation: {detail}");
    }
    ensure!(
        !cancel.load(Ordering::Relaxed),
        "Update preparation was canceled."
    );
    let manifest_bytes = std::fs::read(dir.join("payload").join("manifest.json"))?;
    let manifest_sha256 = format!("{:x}", Sha256::digest(&manifest_bytes));
    trace.log(
        "WIN_PREPARE",
        format!("Verified payload manifest.json sha256={manifest_sha256}"),
    );
    let mut final_plan = base_plan;
    final_plan["manifest_sha256"] = serde_json::Value::String(manifest_sha256);
    std::fs::write(dir.join("plan.json"), serde_json::to_vec(&final_plan)?)?;
    Ok(())
}

#[cfg(target_os = "linux")]
const FEDORA_EXE: &str = "/usr/bin/quasar-terminal";

#[cfg(target_os = "linux")]
const RPM_FORMAT: &str = "%{NAME} %{EPOCHNUM} %{VERSION}-%{RELEASE} %{ARCH}\n";

#[cfg(target_os = "linux")]
fn rpm_command() -> Command {
    let mut cmd = Command::new("/usr/bin/rpm");
    configure_posix_locale(&mut cmd);
    cmd
}

#[cfg(target_os = "linux")]
fn fedora_installed_traced(trace: Option<&mut UpdateTrace>) -> Option<String> {
    let mut rpm = rpm_command();
    rpm.args(["-q", "--queryformat", RPM_FORMAT, "-f", FEDORA_EXE]);
    match rpm.output() {
        Ok(output) => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            let parsed = if output.status.success() {
                parse_rpm_version_output(&stdout)
            } else {
                None
            };
            if let Some(t) = trace {
                t.log(
                    "RPM_QUERY",
                    format!(
                        "rpm -q -f {FEDORA_EXE} rc={:?} stdout='{}' stderr='{}' parsed={parsed:?}",
                        output.status.code(),
                        stdout.trim(),
                        stderr.trim()
                    ),
                );
            }
            parsed
        }
        Err(err) => {
            if let Some(t) = trace {
                t.log(
                    "RPM_QUERY",
                    format!("rpm -q -f {FEDORA_EXE} spawn error: {err}"),
                );
            }
            None
        }
    }
}

#[cfg(target_os = "linux")]
fn verify_rpm(path: &Path, version: &str, trace: &mut UpdateTrace) -> Result<()> {
    trace.log(
        "VERIFY_RPM",
        format!(
            "Verifying RPM path={} expected_version={version} size={:?}",
            path.display(),
            std::fs::metadata(path).map(|m| m.len()).ok()
        ),
    );
    let sig_args = rpm_verify_digest_args();
    let sig_output = rpm_command()
        .args(sig_args)
        .arg(path)
        .output()
        .context("Failed to execute /usr/bin/rpm -K")?;
    let sig_text = String::from_utf8_lossy(&sig_output.stdout);
    let sig_err = String::from_utf8_lossy(&sig_output.stderr);
    trace.log(
        "VERIFY_RPM",
        format!(
            "step1 rpm {:?} {} -> rc={:?} stdout='{}' stderr='{}'",
            sig_args,
            path.display(),
            sig_output.status.code(),
            sig_text.trim(),
            sig_err.trim()
        ),
    );
    ensure!(
        rpm_digest_ok(sig_output.status.success(), &sig_text),
        "RPM digest verification failed (exit {:?}): {} {}",
        sig_output.status.code(),
        sig_text.trim(),
        sig_err.trim()
    );
    let header_sha_out = rpm_command()
        .args(["-qp", "--nosignature", "--queryformat", "%{SHA256HEADER}"])
        .arg(path)
        .output()
        .context("Failed to execute /usr/bin/rpm -qp SHA256HEADER")?;
    let header_sha = String::from_utf8_lossy(&header_sha_out.stdout);
    let header_err = String::from_utf8_lossy(&header_sha_out.stderr);
    let header_ok = header_sha_out.status.success() && rpm_header_sha256_valid(&header_sha);
    trace.log(
        "VERIFY_RPM",
        format!(
            "step2 rpm -qp SHA256HEADER -> rc={:?} valid_hex={header_ok} stdout='{}' stderr='{}'",
            header_sha_out.status.code(),
            header_sha.trim(),
            header_err.trim()
        ),
    );
    ensure!(
        header_ok,
        "RPM package missing valid SHA256HEADER digest tag (exit {:?}): stdout='{}' stderr='{}'",
        header_sha_out.status.code(),
        header_sha.trim(),
        header_err.trim()
    );
    let ver_output = rpm_command()
        .args(["-qp", "--nosignature", "--queryformat", RPM_FORMAT])
        .arg(path)
        .output()
        .context("Failed to execute /usr/bin/rpm -qp version query")?;
    let ver_stdout = String::from_utf8_lossy(&ver_output.stdout);
    let ver_stderr = String::from_utf8_lossy(&ver_output.stderr);
    let actual = if ver_output.status.success() {
        parse_rpm_version_output(&ver_stdout)
    } else {
        None
    };
    trace.log(
        "VERIFY_RPM",
        format!(
            "step3 rpm -qp version -> rc={:?} parsed={actual:?} expected='{version}' stdout='{}' stderr='{}'",
            ver_output.status.code(),
            ver_stdout.trim(),
            ver_stderr.trim()
        ),
    );
    ensure!(
        actual.as_deref() == Some(version),
        "RPM package version mismatch: expected {version}, found {} (exit {:?}, stdout='{}', stderr='{}')",
        actual.as_deref().unwrap_or("unknown"),
        ver_output.status.code(),
        ver_stdout.trim(),
        ver_stderr.trim()
    );
    Ok(())
}

#[cfg(any(target_os = "linux", test))]
fn block_on_timeout<F: std::future::Future>(
    rt: &tokio::runtime::Runtime,
    limit: Duration,
    fut: F,
) -> std::result::Result<F::Output, tokio::time::error::Elapsed> {
    rt.block_on(async move { tokio::time::timeout(limit, fut).await })
}

#[cfg(target_os = "linux")]
fn prepare_fedora(
    prepared: &mut Prepared,
    release: &Release,
    cancel: &AtomicBool,
    trace: &mut UpdateTrace,
) -> Result<()> {
    ensure!(
        !cancel.load(Ordering::Relaxed),
        "Update preparation was canceled."
    );
    let platform = Platform::installed_traced(Some(trace))
        .filter(|p| matches!(p, Platform::Fedora(_)))
        .context("Fedora package changed or /usr/bin/dnf5 / /usr/bin/pkexec missing")?;
    let installed = env!("QUASAR_RELEASE_VERSION");
    let version = platform
        .number(installed)
        .context("Invalid installed RPM version")?;
    let dir = prepared.stage.path();
    verify_rpm(&dir.join("candidate.rpm"), &release.version, trace)?;
    if !cancel.load(Ordering::Relaxed) {
        trace.log(
            "FEDORA_RECOVERY",
            format!("Searching GitHub Releases for optional recovery RPM matching installed '{installed}'"),
        );
        if let Ok(rt) = runtime() {
            let recovery = block_on_timeout(
                &rt,
                Duration::from_secs(15),
                discover_traced(platform, |number| number == version, Some(trace)),
            )
            .ok()
            .and_then(|res| res.ok())
            .flatten();
            if let Some(recovery) = recovery {
                let backup = dir.join("recovery.rpm");
                match std::fs::File::create_new(&backup) {
                    Ok(file) => {
                        let dl = block_on_timeout(
                            &rt,
                            Duration::from_secs(30),
                            download(&recovery, file, cancel, Some(trace), |_| {}),
                        );
                        let downloaded = matches!(dl, Ok(Ok(())));
                        let sig_ok = if downloaded {
                            let pinned_pubkey = configured_release_pubkey();
                            let sig_policy = release_signature_policy(pinned_pubkey);
                            matches!(
                                block_on_timeout(
                                    &rt,
                                    Duration::from_secs(15),
                                    verify_staged_release_signature(
                                        &recovery,
                                        &backup,
                                        pinned_pubkey,
                                        sig_policy,
                                        cancel,
                                        trace,
                                    ),
                                ),
                                Ok(Ok(()))
                            )
                        } else {
                            false
                        };
                        if downloaded && sig_ok && verify_rpm(&backup, installed, trace).is_ok() {
                            trace.log(
                                "FEDORA_RECOVERY",
                                format!("Verified recovery.rpm sha256={}", recovery.sha256),
                            );
                            prepared.recovery_sha256 = recovery.sha256;
                        } else {
                            trace.log(
                                "FEDORA_RECOVERY",
                                format!("Optional recovery.rpm download/verify failed (dl={dl:?}); continuing without recovery.rpm"),
                            );
                            let _ = std::fs::remove_file(&backup);
                        }
                    }
                    Err(err) => trace.log(
                        "FEDORA_RECOVERY",
                        format!("Could not create recovery.rpm: {err}"),
                    ),
                }
            } else {
                trace.log(
                    "FEDORA_RECOVERY",
                    "No matching recovery.rpm found on GitHub Releases (normal for local unpublished builds)",
                );
            }
        }
    }
    ensure!(
        !cancel.load(Ordering::Relaxed),
        "Update preparation was canceled."
    );
    let recovery_exe = dir.join("quasar-recovery");
    match std::fs::copy(FEDORA_EXE, &recovery_exe) {
        Ok(bytes) => trace.log(
            "FEDORA_PREPARE",
            format!("Copied {FEDORA_EXE} to quasar-recovery ({bytes} bytes)"),
        ),
        Err(err) => {
            trace.log(
                "FEDORA_PREPARE",
                format!("Best-effort copy of quasar-recovery failed ({err}); removing partial file"),
            );
            let _ = std::fs::remove_file(&recovery_exe);
        }
    }
    let script_bytes = include_bytes!("app_update.sh");
    std::fs::write(dir.join("update.sh"), script_bytes)
        .context("Failed to write Fedora update script into staging directory")?;
    trace.log(
        "FEDORA_PREPARE",
        format!(
            "Wrote update.sh ({} bytes) into {}",
            script_bytes.len(),
            dir.display()
        ),
    );
    Ok(())
}

enum Event {
    Checked(CheckMode, CheckResult, UpdateTrace),
    Superseded(Release, UpdateTrace),
    Progress(f32),
    Extracting,
    Prepared(Result<Prepared>, UpdateTrace),
}

fn publish(ctx: &egui::Context, sender: &Sender<Event>, event: Event) {
    if sender.send(event).is_ok() {
        ctx.request_repaint();
    }
}

#[derive(Clone, Default)]
pub struct InstallOnExit(Rc<RefCell<Option<Prepared>>>);

impl InstallOnExit {
    pub fn launch(self) {
        if let Some(prepared) = self.0.borrow_mut().take() {
            let log_path = prepared.protocol_log.clone();
            if let Err(error) = prepared.launch() {
                let reason = format!("{error:#}");
                if let Some(path) = &log_path {
                    append_protocol_line(path, "LAUNCH_ERROR", &reason);
                    append_protocol_line(
                        path,
                        "LAUNCH_ERROR",
                        "=== END OF UPDATE PROTOCOL (STATUS=FAILED) ===",
                    );
                }
                #[cfg(windows)]
                {
                    use windows_sys::Win32::UI::WindowsAndMessaging::{
                        MessageBoxW, MB_ICONERROR, MB_SETFOREGROUND, MB_TOPMOST,
                    };
                    let wide = |text: &str| {
                        text.encode_utf16().chain([0]).collect::<Vec<_>>()
                    };
                    let body = format!("{}\n\n{reason}", crate::i18n::text(UPDATE_ERROR));
                    unsafe {
                        MessageBoxW(
                            std::ptr::null_mut(),
                            wide(&body).as_ptr(),
                            wide(crate::i18n::text(UPDATE_TITLE)).as_ptr(),
                            MB_ICONERROR | MB_TOPMOST | MB_SETFOREGROUND,
                        );
                    }
                    let mut restart = std::env::current_exe().map(Command::new);
                    if let Ok(restart) = &mut restart {
                        if crate::storage::is_portable() {
                            restart.arg("--portable");
                        }
                        let _ = restart.spawn();
                    }
                }
                #[cfg(target_os = "linux")]
                {
                    let mut restart = Command::new(FEDORA_EXE);
                    if crate::storage::is_portable() {
                        restart.arg("--portable");
                    }
                    let _ = restart
                        .env_remove("QUASAR_UPDATE_RECOVERY")
                        .env_remove("QUASAR_UPDATE_CANCELLED")
                        .env("QUASAR_UPDATE_FAILED", "1")
                        .env("QUASAR_UPDATE_ERROR", &reason)
                        .spawn();
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ManualNotice {
    Checking,
    UpToDate,
    Failed(Option<String>),
}

fn cleanup_stale_update_dirs() {
    let max_age = Duration::from_secs(24 * 60 * 60);
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    let now = std::time::SystemTime::now();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !name_str.starts_with("QUASAR-update-") {
            continue;
        }
        if let Ok(meta) = entry.metadata() {
            if meta.is_dir() {
                let stale = meta
                    .modified()
                    .ok()
                    .and_then(|m| now.duration_since(m).ok())
                    .is_some_and(|age| age >= max_age);
                if stale {
                    let _ = std::fs::remove_dir_all(entry.path());
                }
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UpdateNotificationStatus {
    pub skipped_version: Option<String>,
    pub remind_version: Option<String>,
    pub remind_after_unix: Option<i64>,
    pub remind_active: bool,
    pub remind_until_local: Option<String>,
    pub available_version: Option<String>,
    pub preferences_error: Option<String>,
}

pub fn format_unix_timestamp_local(unix_secs: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp(unix_secs, 0)
        .map(|dt| {
            dt.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|| unix_secs.to_string())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PreferencesErrorKind {
    Load,
    Save,
}

#[derive(Default)]
pub struct Update {
    worker: Option<Receiver<Event>>,
    worker_cancel: Option<Arc<AtomicBool>>,
    release: Option<Release>,
    preferences: UpdatePreferences,
    preferences_error: Option<(PreferencesErrorKind, String)>,
    
    etag: Option<String>,
    consecutive_failures: u32,
    proxy_state: Option<(bool, String)>,
    confirm: bool,
    manual_check: bool,
    manual_notice: Option<ManualNotice>,
    progress: Option<f32>,
    extracting: bool,
    failed: bool,
    failure_detail: Option<String>,
    cancelled: bool,
    recovery: Option<String>,
    preparing_generation: Option<u64>,
    ready: Option<(u64, Prepared)>,
    waiting_restart_confirm: bool,
    waiting_disconnect: bool,
    closing: bool,
    next_check: Option<Instant>,
    portable: bool,
    mode: CheckMode,
    downgrade_dismissed: bool,
    active_trace: Option<UpdateTrace>,
    pending_logs: Vec<UpdateLogRecord>,
    last_auto_check_error: Option<String>,
    exit: InstallOnExit,
}

impl Update {
    #[cfg(all(any(test, feature = "test-support"), windows))]
    pub fn qa_show_banner(&mut self) {
        self.release = Some(Release {
            version: "6.17.0.1".into(),
            notes: "- Sample release note".into(),
            url: String::new(),
            size: 0,
            sha256: String::new(),
            channel: "windows".into(),
            signature_url: None,
            signature_size: None,
        });
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn qa_preview_release(
        version: &str,
        notes: &str,
        size: u64,
        confirm: bool,
        progress: Option<f32>,
    ) -> Self {
        Self {
            release: Some(Release {
                version: version.into(),
                notes: notes.into(),
                url: format!("{DOWNLOADS}/v{version}/QUASAR-{version}-win64.zip"),
                size,
                sha256: "a".repeat(64),
                channel: "windows".into(),
                signature_url: None,
                signature_size: None,
            }),
            confirm,
            progress,
            ..Self::default()
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    fn load_preferences() -> UpdatePreferences {
        crate::storage::load(PREFERENCES_FILE).unwrap_or_default()
    }

    fn current_unix_secs(&self) -> i64 {
        
        now_unix_secs()
    }

    fn preferences_error_text(&self) -> Option<String> {
        let (kind, detail) = self.preferences_error.as_ref()?;
        let key = match kind {
            PreferencesErrorKind::Load => "msg.a72ec07f08188ea3",
            PreferencesErrorKind::Save => "msg.bff08c3b5c73dc2f",
        };
        Some(match key {
            "msg.a72ec07f08188ea3" => {
                crate::tr_format!("msg.a72ec07f08188ea3", error = detail.as_str())
            }
            _ => crate::tr_format!("msg.bff08c3b5c73dc2f", error = detail.as_str()),
        })
    }

    pub fn reload_preferences(&mut self) -> Result<()> {
        match crate::storage::load::<UpdatePreferences>(PREFERENCES_FILE) {
            Ok(prefs) => {
                self.preferences = prefs;
                self.preferences_error = None;
                Ok(())
            }
            Err(error) => {
                self.preferences_error = Some((PreferencesErrorKind::Load, format!("{error:#}")));
                Err(error)
            }
        }
    }

    fn commit_preferences(&mut self, candidate: UpdatePreferences) -> Result<()> {
        match crate::storage::save(PREFERENCES_FILE, &candidate) {
            Ok(()) => {
                self.preferences = candidate;
                self.preferences_error = None;
                Ok(())
            }
            Err(error) => {
                self.preferences_error = Some((PreferencesErrorKind::Save, format!("{error:#}")));
                Err(error)
            }
        }
    }

    pub fn notification_status(&self) -> UpdateNotificationStatus {
        self.notification_status_at(self.current_unix_secs())
    }

    pub fn notification_status_at(&self, now_unix: i64) -> UpdateNotificationStatus {
        let remind_active = self.preferences.remind_version.is_some()
            && self
                .preferences
                .remind_after_unix
                .is_some_and(|until| now_unix < until);
        let remind_until_local = self
            .preferences
            .remind_after_unix
            .filter(|_| remind_active)
            .map(format_unix_timestamp_local);
        UpdateNotificationStatus {
            skipped_version: self.preferences.skipped_version.clone(),
            remind_version: self.preferences.remind_version.clone(),
            remind_after_unix: self.preferences.remind_after_unix,
            remind_active,
            remind_until_local,
            available_version: self.release.as_ref().map(|r| r.version.clone()),
            preferences_error: self.preferences_error_text(),
        }
    }

    pub fn has_suppressed_notification(&self) -> bool {
        let status = self.notification_status();
        status.skipped_version.is_some() || status.remind_active || self.downgrade_dismissed
    }

    pub fn clear_skip_and_snooze(&mut self) -> Result<()> {
        let candidate = UpdatePreferences::default();
        self.commit_preferences(candidate)?;
        self.downgrade_dismissed = false;
        Ok(())
    }

    fn is_banner_visible(&self, release: &Release, now_unix: i64) -> bool {
        if self.progress.is_some() || self.extracting || self.ready.is_some() {
            return true;
        }
        if self.mode.is_downgrade() {
            return !self.downgrade_dismissed;
        }
        if self.preferences.skipped_version.as_deref() == Some(release.version.as_str()) {
            return false;
        }
        if self.preferences.remind_version.as_deref() == Some(release.version.as_str())
            && self
                .preferences
                .remind_after_unix
                .is_some_and(|until| now_unix < until)
        {
            return false;
        }
        true
    }

    fn skip_version(&mut self, version: &str) -> Result<()> {
        let mut candidate = self.preferences.clone();
        candidate.skipped_version = Some(version.to_owned());
        if candidate.remind_version.as_deref() == Some(version) {
            candidate.remind_version = None;
            candidate.remind_after_unix = None;
        }
        self.commit_preferences(candidate)
    }

    fn remind_later(&mut self, version: &str, now_unix: i64) -> Result<()> {
        let mut candidate = self.preferences.clone();
        candidate.remind_version = Some(version.to_owned());
        candidate.remind_after_unix = Some(now_unix.saturating_add(REMIND_LATER_SECS));
        if candidate.skipped_version.as_deref() == Some(version) {
            candidate.skipped_version = None;
        }
        self.commit_preferences(candidate)
    }

    fn push_trace_log(&mut self, trace: &UpdateTrace, status: &str) {
        self.pending_logs.push(UpdateLogRecord {
            profile: crate::i18n::text(UPDATE_LOG_NAME).to_owned(),
            endpoint: trace.endpoint_label(status),
            details: trace.render_body(),
            cleanup_path: None,
        });
    }

    fn ingest_handoff_protocol_log(&mut self) {
        let mut ingested = false;
        if let Ok(path) = crate::storage::path(PROTOCOL_LOG_FILE) {
            if let Ok(raw) = std::fs::read_to_string(&path) {
                if !raw.trim().is_empty() {
                    let (endpoint, details) = parse_handoff_protocol_log(
                        &raw,
                        self.failed,
                        self.cancelled,
                        self.recovery.as_deref(),
                        self.failure_detail.as_deref(),
                    );
                    self.pending_logs.push(UpdateLogRecord {
                        profile: crate::i18n::text(UPDATE_LOG_NAME).to_owned(),
                        endpoint,
                        details,
                        cleanup_path: Some(path),
                    });
                    ingested = true;
                } else {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
        if !ingested && (self.failed || self.cancelled) {
            let mut trace = UpdateTrace::new(self.mode);
            trace.log(
                "STARTUP",
                format!(
                    "Handoff protocol log file was absent on restart; recording startup env state: failed={} cancelled={} recovery={:?} error={:?}",
                    self.failed, self.cancelled, self.recovery, self.failure_detail
                ),
            );
            trace.log_environment();
            let status = if self.failed { "FAIL" } else { "CANCELLED" };
            self.push_trace_log(&trace, status);
        }
    }

    pub fn collect_logs(&mut self, journal: &mut crate::connection_error_log::Journal) {
        for record in self.pending_logs.drain(..) {
            if let Some(cleanup) = record.cleanup_path {
                journal.record_raw_and_remove(
                    crate::connection_error_log::Protocol::Update,
                    &record.profile,
                    &record.endpoint,
                    &record.details,
                    cleanup,
                );
            } else {
                journal.record_raw(
                    crate::connection_error_log::Protocol::Update,
                    &record.profile,
                    &record.endpoint,
                    &record.details,
                );
            }
        }
    }

    pub fn start(
        &mut self,
        ctx: &egui::Context,
        portable: bool,
        exit: InstallOnExit,
        downgrade: bool,
    ) {
        self.portable = portable;
        self.exit = exit;
        self.mode = if downgrade {
            CheckMode::Downgrade
        } else {
            CheckMode::Upgrade
        };
        let _ = self.reload_preferences();
        let _ = std::thread::Builder::new()
            .name("quasar-update-cleanup".into())
            .spawn(cleanup_stale_update_dirs);
        #[cfg(target_os = "linux")]
        {
            self.failed = std::env::var_os("QUASAR_UPDATE_FAILED").is_some();
            self.cancelled = !self.failed && std::env::var_os("QUASAR_UPDATE_CANCELLED").is_some();
            self.recovery = std::env::var("QUASAR_UPDATE_RECOVERY").ok();
            self.failure_detail = std::env::var("QUASAR_UPDATE_ERROR")
                .ok()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty());
        }
        self.ingest_handoff_protocol_log();
        self.next_check = Some(Instant::now());
        self.check(ctx, false);
    }

    pub fn start_downgrade(&mut self, ctx: &egui::Context) {
        if self.progress.is_some()
            || self.extracting
            || self.ready.is_some()
            || self.closing
            || (self.mode == CheckMode::Downgrade && self.worker.is_some())
        {
            return;
        }
        if self.mode != CheckMode::Downgrade {
            self.worker = None;
        }
        self.mode = CheckMode::Downgrade;
        self.downgrade_dismissed = false;
        self.etag = None;
        self.release = None;
        self.confirm = false;
        self.consecutive_failures = 0;
        self.next_check = Some(Instant::now());
        self.check(ctx, false);
        ctx.request_repaint();
    }

    fn check(&mut self, ctx: &egui::Context, minimalist_mode: bool) {
        let Some(next) = self.next_check else { return };
        if self.worker.is_some() || self.confirm || self.ready.is_some() || self.closing {
            return;
        }
        let now = Instant::now();
        if now < next {
            if !minimalist_mode {
                ctx.request_repaint_after(next - now);
            }
            return;
        }
        self.next_check = Some(now + CHECK_INTERVAL);
        if !minimalist_mode {
            ctx.request_repaint_after(CHECK_INTERVAL);
        }
        let ctx = ctx.clone();
        let (tx, rx) = mpsc::channel();
        let etag = self.etag.clone();
        let mode = self.mode;
        let shared_trace = UpdateTrace::new(mode);
        let worker_trace = shared_trace.clone();
        if std::thread::Builder::new()
            .name("batat-release-check".into())
            .spawn(move || {
                let mut trace = worker_trace;
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let _guard = UpdatePanicCaptureGuard::enter();
                    check_latest_update_with_trace(etag, mode, &mut trace)
                }));
                let result = match outcome {
                    Ok(res) => res,
                    Err(payload) => {
                        let headline = record_worker_panic(&mut trace, payload);
                        CheckResult::Failed {
                            detail: Some(format!("Update check worker panicked: {headline}")),
                            retry_after: None,
                        }
                    }
                };
                publish(&ctx, &tx, Event::Checked(mode, result, trace));
            })
            .is_ok()
        {
            self.worker = Some(rx);
            self.active_trace = Some(shared_trace);
        }
    }

    pub fn check_now(&mut self, ctx: &egui::Context) {
        if self.progress.is_some() || self.extracting || self.ready.is_some() || self.closing {
            return;
        }
        if self.release.is_some() {
            self.manual_check = false;
            self.manual_notice = None;
            self.downgrade_dismissed = false;
            self.confirm = true;
            ctx.request_repaint();
            return;
        }
        self.manual_check = true;
        self.manual_notice = Some(ManualNotice::Checking);
        self.etag = None;
        if self.worker.is_none() {
            let now = Instant::now();
            self.next_check = Some(now + CHECK_INTERVAL);
            ctx.request_repaint_after(CHECK_INTERVAL);
            let worker_ctx = ctx.clone();
            let (tx, rx) = mpsc::channel();
            let mode = self.mode;
            let shared_trace = UpdateTrace::new(mode);
            let worker_trace = shared_trace.clone();
            match std::thread::Builder::new()
                .name("batat-release-check".into())
                .spawn(move || {
                    let mut trace = worker_trace;
                    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let _guard = UpdatePanicCaptureGuard::enter();
                        check_latest_update_with_trace(None, mode, &mut trace)
                    }));
                    let result = match outcome {
                        Ok(res) => res,
                        Err(payload) => {
                            let headline = record_worker_panic(&mut trace, payload);
                            CheckResult::Failed {
                                detail: Some(format!("Update check worker panicked: {headline}")),
                                retry_after: None,
                            }
                        }
                    };
                    publish(&worker_ctx, &tx, Event::Checked(mode, result, trace));
                }) {
                Ok(_) => {
                    self.worker = Some(rx);
                    self.active_trace = Some(shared_trace);
                }
                Err(err) => {
                    let msg = format!("{err:#}");
                    let mut trace = UpdateTrace::new(mode);
                    trace.log("CHECK", format!("Failed to spawn release-check worker: {msg}"));
                    trace.log_environment();
                    self.push_trace_log(&trace, "CHECK FAIL");
                    self.manual_check = false;
                    self.manual_notice = Some(ManualNotice::Failed(Some(msg)));
                }
            }
        }
        ctx.request_repaint();
    }

    #[allow(dead_code)]
    pub fn poll(&mut self, ctx: &egui::Context, active_connections: bool) -> bool {
        self.poll_with_minimalist(ctx, active_connections, false)
    }

    #[allow(dead_code)]
    pub fn poll_with_minimalist(
        &mut self,
        ctx: &egui::Context,
        active_connections: bool,
        minimalist_mode: bool,
    ) -> bool {
        let proxy_state = (
            crate::network_proxy::credentials_ready(),
            crate::network_proxy::connection_binding(),
        );
        if self.proxy_state.as_ref() != Some(&proxy_state) {
            self.proxy_state = Some(proxy_state.clone());
            if proxy_state.0
                && (self.consecutive_failures > 0 || self.release.is_none())
                && self.next_check.is_some()
            {
                self.etag = None;
                self.next_check = Some(Instant::now());
            }
        }
        let generation = crate::ui_dialogs::application_exit_generation(ctx);
        if self
            .preparing_generation
            .is_some_and(|approved| approved != generation)
        {
            if let Some(cancel) = self.worker_cancel.take() {
                cancel.store(true, Ordering::Relaxed);
            }
            self.worker = None;
            self.preparing_generation = None;
            self.progress = None;
            self.extracting = false;
        }
        if self
            .ready
            .as_ref()
            .is_some_and(|(approved, _)| *approved != generation)
        {
            self.cancel_pending();
        }
        while let Some(worker) = &self.worker {
            match worker.try_recv() {
                Ok(Event::Checked(checked_mode, result, trace)) => {
                    if checked_mode != self.mode {
                        self.worker = None;
                        continue;
                    }
                    let manual = std::mem::take(&mut self.manual_check);
                    match result {
                        CheckResult::Found { release, etag } => {
                            self.consecutive_failures = 0;
                            self.last_auto_check_error = None;
                            self.etag = etag;
                            if release.is_some() {
                                self.release = release;
                                if manual {
                                    self.confirm = true;
                                    self.manual_notice = None;
                                    self.push_trace_log(&trace, "CHECK FOUND");
                                }
                            } else if manual {
                                self.manual_notice = Some(ManualNotice::UpToDate);
                                self.push_trace_log(&trace, "CHECK UP-TO-DATE");
                            }
                            self.next_check = Some(Instant::now() + CHECK_INTERVAL);
                            if !minimalist_mode {
                                ctx.request_repaint_after(CHECK_INTERVAL);
                            }
                        }
                        CheckResult::NotModified => {
                            self.consecutive_failures = 0;
                            self.last_auto_check_error = None;
                            if manual {
                                if self.release.is_some() {
                                    self.confirm = true;
                                    self.manual_notice = None;
                                } else {
                                    self.manual_notice = Some(ManualNotice::UpToDate);
                                }
                                self.push_trace_log(&trace, "CHECK 304");
                            }
                            self.next_check = Some(Instant::now() + CHECK_INTERVAL);
                            if !minimalist_mode {
                                ctx.request_repaint_after(CHECK_INTERVAL);
                            }
                        }
                        CheckResult::Failed {
                            detail,
                            retry_after,
                        } => {
                            self.consecutive_failures = self.consecutive_failures.saturating_add(1);
                            if manual {
                                self.push_trace_log(&trace, "CHECK FAIL");
                                self.manual_notice = Some(ManualNotice::Failed(detail));
                            } else if self.last_auto_check_error != detail {
                                self.last_auto_check_error = detail;
                                self.push_trace_log(&trace, "CHECK FAIL");
                            }
                            let base_delay = retry_delay(self.consecutive_failures);
                            let delay = retry_after
                                .map(|d| d.max(base_delay))
                                .unwrap_or(base_delay);
                            self.next_check = Some(Instant::now() + delay);
                            if !minimalist_mode {
                                ctx.request_repaint_after(delay);
                            }
                        }
                    }
                    self.worker = None;
                    self.active_trace = None;
                }
                Ok(Event::Superseded(release, mut trace)) => {
                    trace.set_target(&release.version);
                    trace.log(
                        "SUPERSEDED",
                        format!("Selected release superseded by newer candidate {}", release.version),
                    );
                    self.push_trace_log(&trace, "SUPERSEDED");
                    self.release = Some(release);
                    self.worker = None;
                    self.active_trace = None;
                    self.worker_cancel = None;
                    self.preparing_generation = None;
                    self.progress = None;
                    self.extracting = false;
                    self.confirm = true;
                }
                Ok(Event::Progress(fraction)) => self.progress = Some(fraction),
                Ok(Event::Extracting) => self.extracting = true,
                Ok(Event::Prepared(result, mut trace)) => {
                    self.worker = None;
                    self.active_trace = None;
                    self.worker_cancel = None;
                    self.preparing_generation = None;
                    self.progress = None;
                    self.extracting = false;
                    match result {
                        Ok(mut prepared) => {
                            prepared.trace.log(
                                "PREPARED",
                                format!(
                                    "Ready for pre-restart confirmation (active_connections={active_connections})"
                                ),
                            );
                            self.ready = Some((generation, prepared));
                            self.waiting_restart_confirm = true;
                            self.waiting_disconnect = active_connections;
                        }
                        Err(error) => {
                            let detail = format!("{error:#}");
                            trace.log("PREPARE_ERROR", &detail);
                            self.push_trace_log(&trace, "PREPARE FAIL");
                            self.failed = true;
                            self.failure_detail = Some(detail);
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.worker = None;
                    let shared_trace = self.active_trace.take();
                    let was_preparing =
                        self.preparing_generation.take().is_some() || self.progress.take().is_some();
                    self.failed = was_preparing;
                    self.extracting = false;
                    if was_preparing {
                        let mut trace = shared_trace.unwrap_or_else(|| {
                            let mut t = UpdateTrace::new(self.mode);
                            t.log_environment();
                            t
                        });
                        if let Some(rel) = &self.release {
                            trace.set_target(&rel.version);
                        }
                        trace.log(
                            "WORKER_ERROR",
                            "Update preparation worker thread terminated unexpectedly without sending result",
                        );
                        self.push_trace_log(&trace, "WORKER CRASH");
                    } else {
                        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
                        if std::mem::take(&mut self.manual_check) {
                            let mut trace = shared_trace.unwrap_or_else(|| {
                                let mut t = UpdateTrace::new(self.mode);
                                t.log_environment();
                                t
                            });
                            trace.log("WORKER_ERROR", "Update check worker thread disconnected");
                            self.push_trace_log(&trace, "CHECK FAIL");
                            self.manual_notice = Some(ManualNotice::Failed(None));
                        }
                        let delay = retry_delay(self.consecutive_failures);
                        self.next_check = Some(Instant::now() + delay);
                        if !minimalist_mode {
                            ctx.request_repaint_after(delay);
                        }
                    }
                }
            }
        }
        if self.waiting_restart_confirm {
            self.waiting_disconnect = active_connections;
        }
        self.check(ctx, minimalist_mode);
        if self.ready.is_some()
            && !self.waiting_restart_confirm
            && !self.waiting_disconnect
            && !self.closing
        {
            self.closing = true;
            return true;
        }
        false
    }

    pub fn cancel_pending(&mut self) {
        self.waiting_restart_confirm = false;
        self.waiting_disconnect = false;
        self.closing = false;
        if let Some((_, mut prepared)) = self.ready.take() {
            prepared.trace.log(
                "CANCELLED",
                "Prepared update was cancelled before restarting QUASAR",
            );
            self.push_trace_log(&prepared.trace, "CANCELLED");
            std::thread::spawn(move || drop(prepared));
        }
    }

    pub fn commit_shutdown(&mut self, ctx: &egui::Context) -> bool {
        if self.closing
            && !self.waiting_restart_confirm
            && !self.waiting_disconnect
            && self.ready.as_ref().is_some_and(|(approved, _)| {
                *approved == crate::ui_dialogs::application_exit_generation(ctx)
            })
        {
            if let Some((_, mut prepared)) = self.ready.take() {
                prepared.trace.log(
                    "HANDOFF",
                    "Shutdown committed; writing handoff protocol log before exiting QUASAR",
                );
                if let Some(log_path) = &prepared.protocol_log {
                    let _ = write_protocol_handoff(
                        log_path,
                        &prepared.trace.render_handoff_file("HANDOFF"),
                    );
                }
                #[cfg(windows)]
                if prepared.setup_exe.is_some() {
                    match prepared.launch_windows_setup() {
                        Ok(pid) => {
                            prepared.trace.log(
                                "LAUNCH",
                                format!(
                                    "Native Windows setup installer started (pid={pid}); exiting QUASAR"
                                ),
                            );
                            let _ = prepared.stage.keep();
                            return true;
                        }
                        Err(error) => {
                            let reason = format!("{error:#}");
                            prepared
                                .trace
                                .log("LAUNCH_ERROR", format!("Failed to start installer: {reason}"));
                            if let Some(log_path) = &prepared.protocol_log {
                                append_protocol_line(log_path, "LAUNCH_ERROR", &reason);
                                append_protocol_line(
                                    log_path,
                                    "LAUNCH_ERROR",
                                    "=== END OF UPDATE PROTOCOL (STATUS=FAILED) ===",
                                );
                            }
                            self.push_trace_log(&prepared.trace, "LAUNCH FAIL");
                            self.closing = false;
                            self.failed = true;
                            self.failure_detail = Some(reason);
                            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                            crate::ui_dialogs::cancel_application_close(ctx);
                            return false;
                        }
                    }
                }
                *self.exit.0.borrow_mut() = Some(prepared);
            }
        }
        true
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn show_banner(&mut self, ctx: &egui::Context, reduced_motion: bool, enabled: bool) {
        self.show_banner_with_minimalist(ctx, reduced_motion, enabled, false);
    }

    pub fn show_banner_with_minimalist(
        &mut self,
        ctx: &egui::Context,
        reduced_motion: bool,
        enabled: bool,
        minimalist: bool,
    ) {
        let Some(release) = &self.release else { return };
        if !self.is_banner_visible(release, self.current_unix_secs()) {
            return;
        }
        let version = &release.version;
        let caption = if self.ready.is_some() {
            UPDATE_READY_CAPTION
        } else if self.extracting {
            "msg.a6a7cbc1f41c14c7"
        } else {
            "msg.1fc09051717381fc"
        };
        let label = if self.mode.is_downgrade() {
            crate::tr_format!("msg.53a751ea87d5058e", version = version)
        } else {
            crate::tr_format!("msg.20c87e5a586aa6ab", version = version)
        };

        let avail = ctx.content_rect();
        let margin = (avail.width().min(avail.height()) * 0.04).clamp(6.0, 16.0);
        let interactive = enabled
            && self.ready.is_none()
            && self.progress.is_none()
            && !self.failed
            && !self.cancelled;
        let order = if self.confirm
            || self.failed
            || self.cancelled
            || self.waiting_restart_confirm
            || self.waiting_disconnect
        {
            egui::Order::Middle
        } else {
            egui::Order::Foreground
        };
        if minimalist {
            let active_progress = self.progress.or_else(|| self.ready.is_some().then_some(1.0));
            let text = if let Some(progress) = active_progress {
                format!(
                    "{} ({}%)",
                    crate::i18n::text(caption),
                    (progress.clamp(0.0, 1.0) * 100.0).round() as u32
                )
            } else {
                label
            };
            egui::Area::new(egui::Id::unique("quasar-update-banner"))
                .order(order)
                .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-margin, -margin))
                .movable(false)
                .fade_in(false)
                .show(ctx, |ui| {
                    let sense = if interactive {
                        egui::Sense::click()
                    } else {
                        egui::Sense::hover()
                    };
                    let color = if interactive {
                        ui.visuals().hyperlink_color
                    } else {
                        ui.visuals().weak_text_color()
                    };
                    let response = ui.add(
                        egui::Label::new(egui::RichText::new(text).small().color(color))
                            .sense(sense),
                    );
                    if interactive && response.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if interactive && response.clicked() {
                        self.confirm = true;
                    }
                });
            return;
        }
        let max_w = (avail.width() - 2.0 * margin).max(120.0);
        let max_h = (avail.height() - 2.0 * margin).max(80.0);
        let mut width = max_w.min(280.0).min(max_h * 1.5);
        let height = (width * 2.0 / 3.0).min(max_h);
        width = (height * 1.5).min(max_w);
        let bubble_size = egui::vec2(width, height);
        let pos = egui::pos2(avail.right() - margin - width, avail.bottom() - margin - height);

        let minimized = ctx.input(|input| input.viewport().minimized.unwrap_or(false));
        let time = if reduced_motion || minimized {
            0.0_f32
        } else {
            let t = ctx.input(|input| input.time) as f32;
            ctx.request_repaint_after(Duration::from_millis(33));
            t
        };
        egui::Area::new(egui::Id::unique("quasar-update-banner"))
            .order(order)
            .fixed_pos(pos)
            .movable(false)
            .fade_in(false)
            .show(ctx, |ui| {
                let sense = if interactive {
                    egui::Sense::click()
                } else {
                    egui::Sense::hover()
                };
                let (rect, response) = ui.allocate_exact_size(bubble_size, sense);
                let hovered = interactive && response.hovered();
                if hovered {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                

                let active_progress = self.progress.or_else(|| self.ready.is_some().then_some(1.0));
                let clip_painter = ui.painter_at(rect);
                paint_update_matrix_swarm(
                    &clip_painter,
                    rect,
                    time,
                    active_progress,
                    hovered,
                );

                let pad = (height * 0.085).clamp(6.0, 14.0);
                let inner = rect.shrink(pad);

                let title_font = egui::FontId::monospace((height * 0.098).clamp(9.5, 13.0));
                let title_text = crate::i18n::text(UPDATE_TITLE).to_owned();
                let title_color = if hovered {
                    egui::Color32::from_rgb(255, 228, 138)
                } else {
                    egui::Color32::from_rgb(255, 206, 98)
                };
                let title_galley = clip_painter.layout(
                    title_text.clone(),
                    title_font.clone(),
                    title_color,
                    inner.width(),
                );

                if let Some(progress) = active_progress {
                    let title_pos = egui::pos2(
                        inner.center().x - title_galley.size().x * 0.5,
                        inner.top() + 1.0,
                    );
                    paint_bright_overlay_text(
                        &clip_painter,
                        ui,
                        title_pos,
                        &title_text,
                        title_font,
                        inner.width(),
                        egui::Align::LEFT,
                        title_color,
                        egui::Color32::from_rgba_unmultiplied(255, 136, 24, 145),
                    );
                    let body_top =
                        title_pos.y + title_galley.size().y + (height * 0.045).clamp(3.0, 6.0);
                    let body_rect = egui::Rect::from_min_max(
                        egui::pos2(inner.left(), body_top),
                        inner.max,
                    );
                    paint_update_vortex_progress(
                        &clip_painter,
                        ui,
                        body_rect,
                        progress.clamp(0.0, 1.0),
                        time,
                        crate::i18n::text(caption),
                    );
                } else {
                    let gap = (height * 0.055).clamp(4.0, 8.0);
                    let body_max_h = (inner.height() - title_galley.size().y - gap).max(16.0);
                    let body_color = if hovered {
                        egui::Color32::WHITE
                    } else {
                        egui::Color32::from_rgb(255, 250, 232)
                    };
                    let mut chosen = None;
                    let mut chosen_size = 13.0_f32;
                    for size in [16.0_f32, 14.5, 13.0, 11.5, 10.0, 9.0] {
                        let mut job = egui::text::LayoutJob::simple(
                            label.clone(),
                            egui::FontId::proportional(size),
                            body_color,
                            (inner.width() - 4.0).max(24.0),
                        );
                        job.halign = egui::Align::Center;
                        let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
                        chosen_size = size;
                        chosen = Some(galley.clone());
                        if galley.size().y <= body_max_h
                            && galley.size().x <= inner.width()
                        {
                            break;
                        }
                    }
                    if let Some(galley) = chosen {
                        let total_h = title_galley.size().y + gap + galley.size().y;
                        let top_y = (inner.center().y - total_h * 0.5).max(inner.top());
                        let title_pos = egui::pos2(
                            inner.center().x - title_galley.size().x * 0.5,
                            top_y,
                        );
                        let text_pulse = 0.5 + 0.5 * (time * 3.1).sin();
                        let title_glow_a = (118.0 + 72.0 * text_pulse) as u8;
                        let body_glow_a = (132.0 + 82.0 * text_pulse) as u8;
                        paint_bright_overlay_text(
                            &clip_painter,
                            ui,
                            title_pos,
                            &title_text,
                            title_font,
                            inner.width(),
                            egui::Align::LEFT,
                            title_color,
                            egui::Color32::from_rgba_unmultiplied(255, 136, 24, title_glow_a),
                        );
                        let body_pos = egui::pos2(
                            inner.center().x,
                            top_y + title_galley.size().y + gap,
                        );
                        paint_bright_overlay_text(
                            &clip_painter,
                            ui,
                            body_pos,
                            &label,
                            egui::FontId::proportional(chosen_size),
                            (inner.width() - 4.0).max(24.0),
                            egui::Align::Center,
                            body_color,
                            egui::Color32::from_rgba_unmultiplied(255, 148, 30, body_glow_a),
                        );
                    }
                    self.confirm |= response.clicked();
                }
            });
    }

    pub fn dialogs(&mut self, ctx: &egui::Context) {
        if self.confirm {
            let Some(release) = self.release.clone() else {
                self.confirm = false;
                return;
            };
            let version = release.version.clone();
            let mut open = true;
            let mut decline = false;
            let mut remind_later = false;
            let mut install = false;
            let mut reset_suppression = false;
            let mut keep_confirm_open = false;
            let now_unix = self.current_unix_secs();
            let status = self.notification_status_at(now_unix);
            let screen = ctx.content_rect();
            let modal_w = (screen.width() - 48.0).clamp(500.0, 1080.0);
            let modal_h = (screen.height() - 64.0).clamp(380.0, 760.0);
            crate::ui_dialogs::Window::new(UPDATE_TITLE)
                .id(egui::Id::unique("batat-update-confirmation"))
                .default_size(egui::vec2(modal_w, modal_h))
                .modal_min_width(540.0)
                .body_scroll(false)
                .open(&mut open)
                .modal(true)
                .collapsible(false)
                .show(ctx, |ui| {
                    let suppressed_notice =
                        if status.skipped_version.as_deref() == Some(version.as_str()) {
                            Some(crate::tr_format!(
                                "msg.75f75f0fcd53463c",
                                version = version.as_str()
                            ))
                        } else if status.remind_active
                            && status.remind_version.as_deref() == Some(version.as_str())
                        {
                            status.remind_until_local.as_deref().map(|date| {
                                crate::tr_format!(
                                    "msg.18c9e6e119f52ab2",
                                    version = version.as_str(),
                                    date = date
                                )
                            })
                        } else {
                            None
                        };
                    if let Some(notice_text) = suppressed_notice {
                        ui.horizontal_wrapped(|ui| {
                            ui.colored_label(
                                egui::Color32::from_rgb(255, 198, 108),
                                notice_text,
                            );
                            if ui
                                .small_button(crate::i18n::text("msg.51a234858eb89c61"))
                                .clicked()
                            {
                                reset_suppression = true;
                            }
                        });
                        ui.add_space(4.0);
                    }
                    if let Some(error) = &status.preferences_error {
                        crate::ui_widgets::error_notification(ui, error);
                        ui.add_space(4.0);
                    }
                    let footer_reserve = if crate::ui_dialogs::native_modal(ui.ctx()) {
                        12.0
                    } else {
                        54.0
                    };
                    notes::show_release_notes_view(
                        ui,
                        &version,
                        env!("QUASAR_RELEASE_VERSION"),
                        release.size,
                        &release.notes,
                        footer_reserve,
                        self.mode.is_downgrade(),
                    );
                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(4.0);
                    let action_key = if release.is_manual_download() {
                        "msg.5a07ca917db2234d"
                    } else if self.mode.is_downgrade() {
                        "msg.baca5006eaf61fdd"
                    } else {
                        "msg.8a858910555f7754"
                    };
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        install = crate::ui_widgets::primary_action(
                            ui,
                            crate::i18n::text(action_key),
                        )
                        .clicked();
                        remind_later = ui
                            .button(crate::i18n::text("msg.b4d2c8d6477fd09a"))
                            .clicked();
                        decline = ui
                            .button(crate::i18n::text("msg.c2cb9369f54d12e8"))
                            .clicked();
                    });
                    if !install
                        && !remind_later
                        && !decline
                        && !ui.input(|i| i.key_pressed(egui::Key::Escape))
                        && crate::ui_widgets::modal_enter_pressed(ui)
                    {
                        install = true;
                    }
                });
            if reset_suppression {
                let _ = self.clear_skip_and_snooze();
                keep_confirm_open = true;
            }
            if decline {
                if self.mode.is_downgrade() {
                    self.downgrade_dismissed = true;
                } else if self.skip_version(&version).is_err() {
                    keep_confirm_open = true;
                }
            } else if remind_later {
                if self.mode.is_downgrade() {
                    self.downgrade_dismissed = true;
                } else if self.remind_later(&version, self.current_unix_secs()).is_err() {
                    keep_confirm_open = true;
                }
            } else if install && open && release.is_manual_download() {
                ctx.open_url(egui::OpenUrl::new_tab(release.url.clone()));
            } else if install && open {
                let generation = crate::ui_dialogs::application_exit_generation(ctx);
                let (tx, rx) = mpsc::channel();
                let cancel_flag = Arc::new(AtomicBool::new(false));
                let worker_cancel = cancel_flag.clone();
                let ctx = ctx.clone();
                let portable = self.portable;
                let mode = self.mode;
                let shared_trace = UpdateTrace::new(mode);
                let worker_trace = shared_trace.clone();
                match std::thread::Builder::new()
                    .name("batat-update-download".into())
                    .spawn(move || {
                        let mut trace = worker_trace;
                        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            let _guard = UpdatePanicCaptureGuard::enter();
                            if worker_cancel.load(Ordering::Relaxed) {
                                return;
                            }
                            trace.set_target(&release.version);
                            trace.log(
                                "START",
                                format!(
                                    "User confirmed update/downgrade to {} (size={}, sha256={})",
                                    release.version, release.size, release.sha256
                                ),
                            );
                            trace.log_environment();
                            let result =
                                latest_update_for_mode(mode, &mut trace).and_then(|candidate| {
                                    candidate.context(
                                        "Selected release is no longer available on GitHub Releases.",
                                    )
                                });
                            if worker_cancel.load(Ordering::Relaxed) {
                                return;
                            }
                            match result {
                                Ok(candidate) if candidate.version != release.version => {
                                    publish(&ctx, &tx, Event::Superseded(candidate, trace.clone()));
                                }
                                Ok(candidate) => {
                                    let result = prepare(
                                        &candidate,
                                        portable,
                                        mode.is_downgrade(),
                                        &ctx,
                                        &tx,
                                        &worker_cancel,
                                        &mut trace,
                                    );
                                    if !worker_cancel.load(Ordering::Relaxed) {
                                        publish(&ctx, &tx, Event::Prepared(result, trace.clone()));
                                    }
                                }
                                Err(error) => {
                                    publish(&ctx, &tx, Event::Prepared(Err(error), trace.clone()));
                                }
                            }
                        }));
                        if let Err(payload) = outcome {
                            let headline = record_worker_panic(&mut trace, payload);
                            if !worker_cancel.load(Ordering::Relaxed) {
                                publish(
                                    &ctx,
                                    &tx,
                                    Event::Prepared(
                                        Err(anyhow::anyhow!("Update worker panicked: {headline}")),
                                        trace,
                                    ),
                                );
                            }
                        }
                    }) {
                    Ok(_) => {
                        self.worker = Some(rx);
                        self.active_trace = Some(shared_trace);
                        self.worker_cancel = Some(cancel_flag);
                        self.preparing_generation = Some(generation);
                        self.progress = Some(0.0);
                    }
                    Err(error) => {
                        let detail = format!("{error:#}");
                        let mut trace = UpdateTrace::new(mode);
                        trace.set_target(&version);
                        trace.log("START_ERROR", format!("Failed to spawn update download thread: {detail}"));
                        trace.log_environment();
                        self.push_trace_log(&trace, "SPAWN FAIL");
                        self.failed = true;
                        self.failure_detail = Some(detail);
                    }
                }
            }
            self.confirm = keep_confirm_open || (open && !decline && !remind_later && !install);
        }
        if self.waiting_restart_confirm || self.waiting_disconnect {
            let mut open = true;
            let mut cancel = false;
            let mut install = false;
            let message_key = if self.mode.is_downgrade() {
                DOWNGRADE_RESTART_CONFIRM
            } else {
                UPDATE_RESTART_CONFIRM
            };
            crate::ui_dialogs::Window::new(UPDATE_TITLE)
                .id(egui::Id::unique("quasar-update-disconnect"))
                .default_width(440.0)
                .open(&mut open)
                .modal(true)
                .collapsible(false)
                .show(ctx, |ui| {
                    ui.add(egui::Label::new(crate::i18n::text(message_key)).wrap());
                    if self.waiting_disconnect {
                        ui.add_space(6.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(crate::i18n::text("msg.1945d0d27c429ea4"))
                                    .color(egui::Color32::from_rgb(255, 198, 108)),
                            )
                            .wrap(),
                        );
                    }
                    ui.add_space(8.0);
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        cancel = ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked();
                        install = crate::ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.dc0de6b1dc5cf3af"),
                        )
                        .clicked();
                    });
                    if !install
                        && !cancel
                        && !ui.input(|i| i.key_pressed(egui::Key::Escape))
                        && crate::ui_widgets::modal_enter_pressed(ui)
                    {
                        install = true;
                    }
                });
            if cancel || !open {
                self.cancel_pending();
            } else if install {
                self.waiting_restart_confirm = false;
                self.waiting_disconnect = false;
                ctx.request_repaint();
            }
        }
        if self.failed || self.cancelled || self.manual_notice.is_some() {
            let screen = ctx.content_rect();
            egui::Area::new(egui::Id::unique("quasar-update-notice-backdrop"))
                .order(egui::Order::Foreground)
                .fixed_pos(screen.min)
                .movable(false)
                .fade_in(false)
                .show(ctx, |ui| {
                    let (rect, _) = ui.allocate_exact_size(screen.size(), egui::Sense::click());
                    ui.painter()
                        .rect_filled(rect, 0.0_f32, egui::Color32::from_black_alpha(150));
                });

            let mut dismiss = ctx.input_mut(|input| {
                input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                    || input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
            });
            let max_card = if self.failure_detail.is_some()
                || matches!(&self.manual_notice, Some(ManualNotice::Failed(Some(_))))
            {
                560.0
            } else {
                440.0
            };
            let card_width = (screen.width() - 32.0).clamp(240.0, max_card);
            egui::Area::new(egui::Id::unique("quasar-update-notice-card"))
                .order(egui::Order::Tooltip)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .movable(false)
                .fade_in(false)
                .show(ctx, |ui| {
                    egui::Frame::window(ui.style())
                        .inner_margin(16)
                        .show(ui, |ui| {
                            ui.set_width(card_width);
                            ui.horizontal(|ui| {
                                ui.strong(crate::i18n::text(UPDATE_TITLE));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if crate::ui_widgets::icon_button(
                                            ui,
                                            crate::ui_widgets::Icon::Close,
                                            crate::i18n::text("msg.db9cc7b22ffdf323"),
                                            false,
                                            true,
                                        )
                                        .clicked()
                                        {
                                            dismiss = true;
                                        }
                                    },
                                );
                            });
                            ui.separator();
                            ui.add_space(4.0);
                            if self.failed {
                                if let Some(directory) = &self.recovery {
                                    ui.add(
                                        egui::Label::new(crate::i18n::text(
                                            "msg.b23998989a319a48",
                                        ))
                                        .wrap(),
                                    );
                                    ui.add(egui::Label::new(directory).wrap());
                                } else {
                                    ui.add(
                                        egui::Label::new(crate::i18n::text(UPDATE_ERROR)).wrap(),
                                    );
                                }
                                if let Some(detail) = &self.failure_detail {
                                    ui.add_space(6.0);
                                    egui::Frame::NONE
                                        .fill(ui.visuals().extreme_bg_color)
                                        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                                        .corner_radius(4)
                                        .inner_margin(egui::Margin::symmetric(8, 6))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            egui::ScrollArea::vertical()
                                                .id_salt("quasar-update-failure-detail")
                                                .max_height(180.0)
                                                .show(ui, |ui| {
                                                    ui.add(
                                                        egui::Label::new(
                                                            egui::RichText::new(detail)
                                                                .monospace()
                                                                .small()
                                                                .color(egui::Color32::LIGHT_RED),
                                                        )
                                                        .wrap()
                                                        .selectable(true),
                                                    );
                                                });
                                        });
                                }
                            } else if self.cancelled {
                                ui.add(
                                    egui::Label::new(crate::i18n::text(UPDATE_CANCELLED)).wrap(),
                                );
                            } else if let Some(notice) = &self.manual_notice {
                                match notice {
                                    ManualNotice::Checking => {
                                        ui.add(
                                            egui::Label::new(crate::i18n::text(
                                                "msg.1049118a1425336e",
                                            ))
                                            .wrap(),
                                        );
                                    }
                                    ManualNotice::UpToDate => {
                                        ui.add(
                                            egui::Label::new(crate::tr_format!(
                                                "msg.6af13e5d3d654a0d",
                                                version = env!("QUASAR_RELEASE_VERSION")
                                            ))
                                            .wrap(),
                                        );
                                    }
                                    ManualNotice::Failed(detail) => {
                                        ui.add(
                                            egui::Label::new(crate::i18n::text(
                                                "msg.1a5ebdb20fded0b8",
                                            ))
                                            .wrap(),
                                        );
                                        if let Some(reason) = detail.as_deref().filter(|s| !s.trim().is_empty()) {
                                            ui.add_space(6.0);
                                            egui::Frame::NONE
                                                .fill(ui.visuals().extreme_bg_color)
                                                .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                                                .corner_radius(4)
                                                .inner_margin(egui::Margin::symmetric(8, 6))
                                                .show(ui, |ui| {
                                                    ui.set_width(ui.available_width());
                                                    egui::ScrollArea::vertical()
                                                        .id_salt("quasar-update-check-error-detail")
                                                        .max_height(180.0)
                                                        .show(ui, |ui| {
                                                            ui.add(
                                                                egui::Label::new(
                                                                    egui::RichText::new(reason)
                                                                        .monospace()
                                                                        .small()
                                                                        .color(egui::Color32::LIGHT_RED),
                                                                )
                                                                .wrap()
                                                                .selectable(true),
                                                            );
                                                        });
                                                });
                                        }
                                    }
                                }
                            }
                            ui.add_space(8.0);
                            crate::ui_widgets::dialog_actions(ui, |ui| {
                                if crate::ui_widgets::primary_action(
                                    ui,
                                    crate::i18n::text("msg.dc0de6b1dc5cf3af"),
                                )
                                .clicked()
                                {
                                    dismiss = true;
                                }
                            });
                        });
                });
            if dismiss {
                self.failed = false;
                self.failure_detail = None;
                self.cancelled = false;
                self.recovery = None;
                self.manual_notice = None;
                self.manual_check = false;
            }
        }
    }
}

const UPDATE_SWARM_GLYPHS: &[char] = &[
    '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', 'A', 'B', 'C', 'D', 'E', 'F', 'Q', 'U',
    'S', 'R', 'X', 'Z', 'K', 'M', 'V', 'W', '+', '*', ':', ';', '/', '\\', '|', '<', '>', '=',
    '#', '~', '^', '%', '@', '?', '!', '[', ']', '{', '}', '-',
];

fn update_swarm_hash(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

fn update_swarm_f32(seed: u32) -> f32 {
    (update_swarm_hash(seed) & 0x00ff_ffff) as f32 / 16_777_216.0
}

fn paint_bright_overlay_text(
    painter: &egui::Painter,
    ui: &egui::Ui,
    pos: egui::Pos2,
    text: &str,
    font: egui::FontId,
    max_width: f32,
    halign: egui::Align,
    color: egui::Color32,
    glow_color: egui::Color32,
) {
    let layout = |fill: egui::Color32| {
        let mut job = egui::text::LayoutJob::simple(text.to_owned(), font.clone(), fill, max_width);
        job.halign = halign;
        ui.fonts_mut(|fonts| fonts.layout_job(job))
    };
    let shadow = layout(egui::Color32::from_rgba_unmultiplied(8, 4, 2, 225));
    for offset in [
        egui::vec2(-1.1, 0.0),
        egui::vec2(1.1, 0.0),
        egui::vec2(0.0, -1.0),
        egui::vec2(0.0, 1.3),
        egui::vec2(0.9, 1.1),
        egui::vec2(-0.9, 1.1),
    ] {
        painter.galley(pos + offset, shadow.clone(), egui::Color32::WHITE);
    }
    let glow = layout(glow_color);
    for offset in [
        egui::vec2(-0.7, 0.0),
        egui::vec2(0.7, 0.0),
        egui::vec2(0.0, 0.6),
    ] {
        painter.galley(pos + offset, glow.clone(), egui::Color32::WHITE);
    }
    let main = layout(color);
    painter.galley(pos, main, egui::Color32::WHITE);
}

fn paint_update_matrix_swarm(
    painter: &egui::Painter,
    rect: egui::Rect,
    time: f32,
    progress: Option<f32>,
    hovered: bool,
) {
    if rect.width() < 24.0 || rect.height() < 24.0 {
        return;
    }
    let center = rect.center();
    let half_w = (rect.width() * 0.5).max(1.0);
    let half_h = (rect.height() * 0.5).max(1.0);
    let vortex_pull = progress.unwrap_or(0.0).clamp(0.0, 1.0);
    let hover_boost = if hovered { 1.24_f32 } else { 1.0_f32 };
    let global_pulse = 0.5 + 0.5 * (time * 3.1).sin();
    let breathing_scale = 0.94 + 0.08 * global_pulse;
    let particle_count: u32 = 320;

    for idx in 0..particle_count {
        let s0 = idx.wrapping_mul(2654435761).wrapping_add(17);
        let base_r = update_swarm_f32(s0 ^ 0x11).powf(0.56) * 0.96;
        let base_a = update_swarm_f32(s0 ^ 0x22) * std::f32::consts::TAU;
        let home_nx = base_r * base_a.cos();
        let home_ny = base_r * base_a.sin();

        let f1 = 0.65 + update_swarm_f32(s0 ^ 0x33) * 1.75;
        let f2 = 1.20 + update_swarm_f32(s0 ^ 0x44) * 2.55;
        let f3 = 2.05 + update_swarm_f32(s0 ^ 0x55) * 3.35;
        let p1 = update_swarm_f32(s0 ^ 0x66) * std::f32::consts::TAU;
        let p2 = update_swarm_f32(s0 ^ 0x77) * std::f32::consts::TAU;
        let p3 = update_swarm_f32(s0 ^ 0x88) * std::f32::consts::TAU;
        let drift_nx = (update_swarm_f32(s0 ^ 0x99) - 0.5) * 0.17;
        let drift_ny = (update_swarm_f32(s0 ^ 0xaa) - 0.5) * 0.19;

        let bx = (time * f1 + p1).sin() * 0.14
            + (time * f2 + p2).cos() * 0.08
            + (time * f3 + p3).sin() * 0.04;
        let by = (time * f1 * 1.13 + p2).cos() * 0.14
            + (time * f2 * 0.89 + p3).sin() * 0.08
            + (time * f3 * 1.07 + p1).cos() * 0.04;

        let raw_nx = ((home_nx + bx + drift_nx * time + 1.0).rem_euclid(2.0) - 1.0) * breathing_scale;
        let raw_ny = ((home_ny + by + drift_ny * time + 1.0).rem_euclid(2.0) - 1.0) * breathing_scale;
        let mut pos = egui::pos2(center.x + raw_nx * half_w, center.y + raw_ny * half_h);

        if progress.is_some() {
            let rel = pos - center;
            let dist = rel.length().max(1.0);
            let radial_scale = 1.0 - (0.10 + 0.24 * vortex_pull);
            let swirl_angle = (0.35 + 1.15 * vortex_pull) * (48.0 / (dist + 32.0));
            let (sa, ca) = swirl_angle.sin_cos();
            let rotated = egui::vec2(rel.x * ca - rel.y * sa, rel.x * sa + rel.y * ca);
            pos = center + rotated * radial_scale;
        }

        let nx = (pos.x - center.x) / half_w;
        let ny = (pos.y - center.y) / half_h;
        let r_norm = (nx * nx + ny * ny).sqrt();
        if r_norm >= 1.0 {
            continue;
        }
        let t_edge = ((1.0 - r_norm) / 0.34).clamp(0.0, 1.0);
        let edge_fade = t_edge * t_edge * (3.0 - 2.0 * t_edge);
        let depth = 0.25 + 0.75 * update_swarm_f32(s0 ^ 0xdd);
        let mutate_hz = 2.8 + update_swarm_f32(s0 ^ 0xbb) * 10.2;
        let step = (time * mutate_hz) as u32;
        let glyph_idx =
            (update_swarm_hash(s0 ^ step.wrapping_mul(0x9e37_79b9)) as usize)
                % UPDATE_SWARM_GLYPHS.len();
        let ch = UPDATE_SWARM_GLYPHS[glyph_idx];

        let local_flicker = 0.5 + 0.5 * (time * (2.2 + f1 * 1.35) + p3).sin();
        let radial_wave = 0.5 + 0.5 * (time * 4.4 - r_norm * 5.2).sin();
        let pulse_energy = (0.26 + 0.44 * global_pulse + 0.30 * radial_wave)
            * (0.45 + 0.55 * local_flicker);
        let center_calm = 0.78 + 0.22 * r_norm;
        let alpha = ((14.0 + 104.0 * pulse_energy * depth) * edge_fade * hover_boost * center_calm)
            .clamp(0.0, 132.0) as u8;
        if alpha < 4 {
            continue;
        }
        let red = (196.0 + 59.0 * (0.45 * depth + 0.55 * pulse_energy)).clamp(0.0, 255.0) as u8;
        let green = (68.0 + 82.0 * pulse_energy * depth).clamp(0.0, 255.0) as u8;
        let blue = (8.0 + 30.0 * pulse_energy).clamp(0.0, 255.0) as u8;
        let glyph_size = (rect.height() * (0.040 + 0.036 * depth) * (0.94 + 0.10 * radial_wave))
            .clamp(6.8, 13.4);
        let mut buf = [0u8; 4];
        let text = ch.encode_utf8(&mut buf);
        painter.text(
            pos,
            egui::Align2::CENTER_CENTER,
            text,
            egui::FontId::monospace(glyph_size),
            egui::Color32::from_rgba_unmultiplied(red, green, blue, alpha),
        );
    }
}

fn paint_update_vortex_progress(
    painter: &egui::Painter,
    ui: &egui::Ui,
    rect: egui::Rect,
    progress: f32,
    time: f32,
    caption: &str,
) {
    let caption_font = egui::FontId::proportional((rect.height() * 0.12).clamp(9.0, 12.0));
    let caption_galley = painter.layout(
        caption.to_owned(),
        caption_font.clone(),
        egui::Color32::from_rgb(255, 240, 204),
        rect.width(),
    );
    let caption_h = caption_galley.size().y;
    let caption_pos = egui::pos2(
        rect.center().x - caption_galley.size().x * 0.5,
        rect.top(),
    );
    paint_bright_overlay_text(
        painter,
        ui,
        caption_pos,
        caption,
        caption_font,
        rect.width(),
        egui::Align::LEFT,
        egui::Color32::from_rgb(255, 242, 208),
        egui::Color32::from_rgba_unmultiplied(255, 140, 26, 145),
    );

    let vortex_rect = egui::Rect::from_min_max(
        egui::pos2(rect.left(), rect.top() + caption_h + 3.0),
        rect.max,
    );
    let avail_w = vortex_rect.width().max(12.0);
    let avail_h = vortex_rect.height().max(12.0);
    let radius = (avail_w.min(avail_h) * 0.45).min(56.0).max(8.0);
    let center = vortex_rect.center();

    painter.circle_filled(
        center,
        radius * 0.96,
        egui::Color32::from_rgba_unmultiplied(10, 6, 3, 185),
    );
    painter.circle_stroke(
        center,
        radius,
        egui::Stroke::new(2.0_f32, egui::Color32::from_rgba_unmultiplied(255, 122, 24, 42)),
    );

    let tau = std::f32::consts::TAU;
    let spin = time * 2.4;
    let fill = progress.clamp(0.0, 1.0);
    let arms = 4usize;
    let arm_steps = 22usize;
    for arm in 0..arms {
        let base_angle = spin + (arm as f32 / arms as f32) * tau;
        let active_steps = ((arm_steps as f32) * (0.20 + 0.80 * fill)).round() as usize;
        let mut pts = Vec::with_capacity(active_steps.max(2));
        for step in 0..active_steps.max(2) {
            let u = step as f32 / (arm_steps - 1) as f32;
            let r = radius * (0.94 - u * (0.58 * fill + 0.16));
            let theta = base_angle + u * (1.85 + 2.35 * fill);
            pts.push(egui::pos2(center.x + theta.cos() * r, center.y + theta.sin() * r));
        }
        let alpha = (68.0 + 135.0 * fill) as u8;
        painter.add(egui::Shape::line(
            pts,
            egui::Stroke::new(
                1.5 + 0.9 * fill,
                egui::Color32::from_rgba_unmultiplied(255, (140.0 + 65.0 * fill) as u8, 38, alpha),
            ),
        ));
    }

    let vortex_glyph_font = egui::FontId::monospace((radius * 0.22).clamp(7.0, 10.0));
    let particle_count = 48u32;
    for i in 0..particle_count {
        let frac = i as f32 / particle_count as f32;
        let filled = frac <= fill.max(0.02);
        let phase = (frac + time * 0.28).fract();
        let r = radius * (0.26 + 0.68 * (1.0 - phase * (0.45 + 0.45 * fill)));
        let theta = -std::f32::consts::FRAC_PI_2 + frac * tau + spin * 0.55 + phase * 1.4;
        let pos = egui::pos2(center.x + theta.cos() * r, center.y + theta.sin() * r);
        let ch = UPDATE_SWARM_GLYPHS[(i as usize + (time * 4.0) as usize) % UPDATE_SWARM_GLYPHS.len()];
        let mut buf = [0u8; 4];
        let color = if filled {
            egui::Color32::from_rgba_unmultiplied(255, 198, 92, 180)
        } else {
            egui::Color32::from_rgba_unmultiplied(220, 108, 28, 42)
        };
        painter.text(
            pos,
            egui::Align2::CENTER_CENTER,
            ch.encode_utf8(&mut buf),
            vortex_glyph_font.clone(),
            color,
        );
    }

    if fill > 0.005 {
        let arc_steps = ((48.0 * fill).ceil() as usize).max(2);
        let mut arc = Vec::with_capacity(arc_steps + 1);
        for step in 0..=arc_steps {
            let u = step as f32 / arc_steps as f32;
            let theta = -std::f32::consts::FRAC_PI_2 + u * fill * tau;
            arc.push(egui::pos2(
                center.x + theta.cos() * radius,
                center.y + theta.sin() * radius,
            ));
        }
        painter.add(egui::Shape::line(
            arc.clone(),
            egui::Stroke::new(4.2_f32, egui::Color32::from_rgba_unmultiplied(255, 134, 24, 120)),
        ));
        painter.add(egui::Shape::line(
            arc.clone(),
            egui::Stroke::new(2.0_f32, egui::Color32::from_rgb(255, 226, 132)),
        ));
        if let Some(&tip) = arc.last() {
            painter.circle_filled(
                tip,
                3.6_f32,
                egui::Color32::from_rgba_unmultiplied(255, 180, 72, 175),
            );
            painter.circle_filled(tip, 2.0_f32, egui::Color32::from_rgb(255, 250, 232));
        }
    }

    let eye_r = (radius * 0.44).clamp(6.0, 24.0).min(radius * 0.72);
    painter.circle_filled(
        center,
        eye_r,
        egui::Color32::from_rgba_unmultiplied(12, 7, 3, 220),
    );
    painter.circle_stroke(
        center,
        eye_r,
        egui::Stroke::new(1.0_f32, egui::Color32::from_rgba_unmultiplied(255, 172, 68, 125)),
    );
    let pct = format!("{}%", (fill * 100.0).round() as u32);
    painter.text(
        center,
        egui::Align2::CENTER_CENTER,
        pct,
        egui::FontId::monospace((eye_r * 0.72).clamp(7.5, 14.0)),
        egui::Color32::from_rgb(255, 248, 228),
    );
}


