//! Single shared native QUASAR subwindow (`TroyAuditWindow`) hosting embedded
//! Troy Disk Auditor (`troy_ui::TroyUiApp`) across all 6 protocols (`Local`,
//! `SSH`, `SFTP`, `FTP/FTPS`, `S3`, `SMB`), 6 languages, Streamer Mode,
//! Enterprise Policy, and cross-protocol Copy / Streaming ZIP64 / Move / Delete.

#![allow(dead_code)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::Duration;

use eframe::egui;
use quasar_base::enterprise_policy;
use sha2::{Digest, Sha256};
use troy_model::{
    CollectorRejectReason, Rgba8, ScanErrorKind, ScanStreamEvent, ScanTree, SourceKind,
    ThemePalette,
};
use troy_platform::{
    connect_network_folder, detect_image_info, index_tree_owners, BackupRequest, DeleteMode,
    DeletionService, FileManagerBridge, LocalStorageOpsBackend, OsFileManagerBridge,
    OsMotionPreferencesProvider, OsPreviewProvider, OsSystemPathsPolicy, OsTrashProvider,
    OsVolumeMonitor, PreviewContent, PreviewKind, PreviewProvider, StorageOpsBackend,
    SystemPathsPolicy, TaskQueueManager, PREVIEW_HEAD_BYTES,
};
use troy_scanner::{
    run_scan_driver, CancellationToken, ScanError, StreamScanConfig, DEFAULT_SOFT_NODE_CAP,
};
use troy_state::{RepaintSchedule, ToastMessage};
use troy_ui::{
    show_backup_dialog_with_host, BackupDialogOutcome, DestinationPickerProvider,
    RemoteBrowseOutcome, RemoteDestinationSelection, RemoteDirEntry, SavedDestinationProfile,
    TroyStrings, TroyUiApp, TroyUiHostConfig, UiServices,
};
use zeroize::Zeroizing;

use crate::session::Session;
use crate::streamer_mode::StreamerModeConfig;
use crate::troy_audit::destination_picker::{
    policy_block_reason, DefaultRemoteBrowser, ProtocolBrowseHooks, QuasarDestinationPicker,
    SecretResolver,
};
use crate::troy_audit::ftp::{FtpAuditConfig, FtpConnectionPool, FtpScanDriver, FtpStorageOpsBackend};
use crate::troy_audit::local_smb::{
    extract_smb_share_root, LocalSmbScanDriver, LocalSmbStorageBackend, SmbLeaseContext,
};
use crate::troy_audit::s3::{S3AuditConfig, S3ScanDriver, S3StorageBackend};
use crate::troy_audit::ssh_sftp::{
    build_hybrid_ssh_transports, resolve_sftp_channel_path, PipelinedSftpChannel,
    SftpChannelFactory, SftpScanDriver, SshExecTransport, SshScanDriver, SshSftpStorageBackend,
};
use crate::troy_audit::strings::{self, QuasarTroyStrings};
use crate::troy_audit::transfer::{
    CrossProtocolTransferEngine, QuasarStorageOpsBackend, RevealHandler,
};
use crate::troy_audit::types::{
    AuditAuthInput, AuditProtocol, AuditTarget, EndpointCatalogEntry, QuasarEndpoint,
    RemoteDestination, RevealRequest,
};

/// Optional callback allowing the host to resolve a full QUASAR SSH [`Session`]
/// (including jump host, algorithms, proxy, keepalive, PIV/agent flags) for an
/// SSH/SFTP [`QuasarEndpoint`].
pub type SshSessionResolver =
    Arc<dyn Fn(&QuasarEndpoint) -> Option<Session> + Send + Sync>;

const WINDOW_ID_SEED: &str = "quasar-troy-disk-auditor";
const CLOSE_MODAL_ID_SEED: &str = "quasar-troy-close-active-tasks";
const DEFAULT_WINDOW_WIDTH: f32 = 1180.0;
const DEFAULT_WINDOW_HEIGHT: f32 = 760.0;

/// Harmonizes Troy's chrome [`ThemePalette`] with QUASAR's active dark theme colors
/// while preserving Troy's signature OKLCH sunburst category colors.
#[must_use]
pub fn quasar_troy_palette(ctx: &egui::Context, is_admin: bool) -> ThemePalette {
    let colors = crate::theme::active_colors(ctx);
    let bg = colors.background;
    let fg = colors.foreground;
    let sel = colors.selection;
    let green = colors.ansi[2];
    let yellow = colors.ansi[3];
    let red = colors.ansi[1];
    let muted = colors.ansi[8];

    let lift = |c: [u8; 3], d: u8| {
        Rgba8::rgb(
            c[0].saturating_add(d),
            c[1].saturating_add(d),
            c[2].saturating_add(d),
        )
    };

    let canvas = Rgba8::rgb(bg[0], bg[1], bg[2]);

    ThemePalette {
        canvas,
        surface: lift(bg, 10),
        specular_rim: Rgba8::rgba(
            sel[0].saturating_add(28),
            sel[1].saturating_add(36),
            sel[2].saturating_add(28),
            90,
        ),
        divider: Rgba8::rgba(fg[0], fg[1], fg[2], 22),
        text_primary: Rgba8::rgb(fg[0], fg[1], fg[2]),
        text_secondary: Rgba8::rgb(
            muted[0].max(132),
            muted[1].max(146),
            muted[2].max(134),
        ),
        accent_primary: if is_admin {
            Rgba8::rgb(yellow[0], yellow[1], yellow[2])
        } else {
            Rgba8::rgb(green[0], green[1], green[2])
        },
        accent_secondary: Rgba8::rgb(
            sel[0].saturating_add(24),
            sel[1].saturating_add(44),
            sel[2].saturating_add(24),
        ),
        healthy: Rgba8::rgb(green[0], green[1], green[2]),
        warning: Rgba8::rgb(yellow[0], yellow[1], yellow[2]),
        critical: Rgba8::rgb(red[0], red[1], red[2]),
        is_dark: canvas.relative_luminance() < 0.35,
        is_admin,
    }
}

// ---------------------------------------------------------------------------
// Dynamic UiServices adapters bridging TroyUiApp <-> active QuasarStorageOpsBackend
// ---------------------------------------------------------------------------

/// Drops potentially blocking network/worker handles (`JumpRelayBridge`, `OpenSshStreamChild`,
/// `TaskQueueManager`, `HttpBridge`) on a detached background reaper thread so the UI thread
/// never stalls during window close, source switch, or target rescan.
fn drop_in_background<T: Send + 'static>(value: T) {
    let _ = thread::Builder::new()
        .name("troy-bg-drop".into())
        .spawn(move || {
            drop(value);
        });
}

#[derive(Default)]
struct SharedActiveBackend {
    backend: RwLock<Option<Arc<QuasarStorageOpsBackend>>>,
}

impl SharedActiveBackend {
    fn set(&self, backend: Option<Arc<QuasarStorageOpsBackend>>) {
        let prev = if let Ok(mut guard) = self.backend.write() {
            std::mem::replace(&mut *guard, backend)
        } else {
            None
        };
        if let Some(old) = prev {
            drop_in_background(old);
        }
    }

    fn get(&self) -> Option<Arc<QuasarStorageOpsBackend>> {
        self.backend.read().ok().and_then(|g| g.clone())
    }
}

struct DynamicSystemPathsPolicy {
    active: Arc<SharedActiveBackend>,
    local_policy: OsSystemPathsPolicy,
}

impl SystemPathsPolicy for DynamicSystemPathsPolicy {
    fn check(&self, path: &Path) -> Result<(), CollectorRejectReason> {
        if let Some(backend) = self.active.get() {
            if backend.is_protected_path(path).is_err() {
                return Err(CollectorRejectReason::ProtectedSystemPath);
            }
            if backend.endpoint().protocol() == AuditProtocol::Local {
                return self.local_policy.check(path);
            }
            return Ok(());
        }
        self.local_policy.check(path)
    }
}

const PREVIEW_CACHE_MAX_ENTRIES: usize = 64;
/// Upper bound on UI-thread wait for an uncached remote Quick Preview fetch so a stalled
/// SSH/SFTP/FTP/S3/SMB socket can never freeze the window for 20-35 seconds.
const REMOTE_PREVIEW_UI_TIMEOUT: Duration = Duration::from_millis(1800);

fn build_remote_preview_content(
    protocol: AuditProtocol,
    display_path: &Path,
    raw_path: &Path,
    head: &[u8],
) -> PreviewContent {
    let display_str = display_path.to_string_lossy();
    let title = if protocol.is_posix_remote() {
        display_str
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| display_str.into_owned())
    } else {
        raw_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| raw_path.to_string_lossy().into_owned())
    };
    let size_bytes = head.len() as u64;
    if let Some((width, height, format)) = detect_image_info(head) {
        return PreviewContent {
            path: display_path.to_path_buf(),
            title,
            size_bytes,
            mime_hint: format!("image/{}", format.to_ascii_lowercase()),
            kind: PreviewKind::ImageInfo {
                width,
                height,
                format: format.to_string(),
            },
        };
    }
    let slice = &head[..head.len().min(PREVIEW_HEAD_BYTES)];
    let is_binary = slice.contains(&0);
    if !is_binary {
        if let Ok(text) = std::str::from_utf8(slice) {
            return PreviewContent {
                path: display_path.to_path_buf(),
                title,
                size_bytes,
                mime_hint: "text/plain".to_string(),
                kind: PreviewKind::TextSnippet(text.to_string()),
            };
        }
    }
    PreviewContent {
        path: display_path.to_path_buf(),
        title,
        size_bytes,
        mime_hint: "application/octet-stream".to_string(),
        kind: PreviewKind::MetadataOnly,
    }
}

struct DynamicPreviewProvider {
    active: Arc<SharedActiveBackend>,
    local_preview: OsPreviewProvider,
    cache: Arc<Mutex<HashMap<PathBuf, PreviewContent>>>,
    remote_timeout: Duration,
}

impl PreviewProvider for DynamicPreviewProvider {
    fn load_preview(&self, path: &Path) -> Result<PreviewContent, String> {
        let Some(backend) = self.active.get() else {
            return self.local_preview.load_preview(path);
        };
        let protocol = backend.endpoint().protocol();
        if protocol == AuditProtocol::Local {
            return self.local_preview.load_preview(path);
        }
        let display_path = crate::troy_audit::types::normalize_display_path(protocol, path);
        if let Ok(guard) = self.cache.lock() {
            if let Some(cached) = guard.get(&display_path) {
                return Ok(cached.clone());
            }
        }

        // Run remote preview off the UI thread with a strict bounded wait so a dead/hung
        // remote socket can never freeze the application or block window closing.
        let (tx, rx) = mpsc::sync_channel::<Result<PreviewContent, String>>(1);
        let worker_path = path.to_path_buf();
        let worker_display = display_path.clone();
        let worker_cache = Arc::clone(&self.cache);
        let spawn_res = thread::Builder::new()
            .name("troy-preview-fetch".into())
            .spawn(move || {
                let res = backend
                    .preview_head_16k(&worker_path)
                    .map_err(|e| format!("{e}"))
                    .map(|head| {
                        let content = build_remote_preview_content(
                            protocol,
                            &worker_display,
                            &worker_path,
                            &head,
                        );
                        if let Ok(mut guard) = worker_cache.lock() {
                            if guard.len() >= PREVIEW_CACHE_MAX_ENTRIES
                                && !guard.contains_key(&worker_display)
                            {
                                guard.clear();
                            }
                            guard.insert(worker_display, content.clone());
                        }
                        content
                    });
                let _ = tx.send(res);
            });
        if let Err(err) = spawn_res {
            return Err(format!("Failed to start remote preview worker: {err}"));
        }

        match rx.recv_timeout(self.remote_timeout) {
            Ok(res) => res,
            Err(mpsc::RecvTimeoutError::Timeout) => Err(
                "Remote preview timed out while waiting for the server; try again once the connection settles."
                    .to_string(),
            ),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                Err("Remote preview worker terminated unexpectedly".to_string())
            }
        }
    }
}

struct DynamicFileManagerBridge {
    active: Arc<SharedActiveBackend>,
    reveal_tx: mpsc::Sender<RevealRequest>,
}

impl FileManagerBridge for DynamicFileManagerBridge {
    fn reveal_in_file_manager(&self, path: &Path) -> Result<(), String> {
        if let Some(backend) = self.active.get() {
            return backend.reveal_in_host(path);
        }
        let req = RevealRequest {
            protocol: AuditProtocol::Local,
            endpoint: QuasarEndpoint::Local {
                root_path: path.to_path_buf(),
            },
            path: path.to_path_buf(),
            remote_path: path.to_string_lossy().into_owned(),
        };
        if self.reveal_tx.send(req).is_ok() {
            return Ok(());
        }
        OsFileManagerBridge.reveal_in_file_manager(path)
    }
}

/// Thin cloneable wrapper allowing `TroyUiApp` and `TroyAuditWindow` to share the
/// exact same [`QuasarDestinationPicker`] instance (for browsing + destination resolution).
struct SharedDestinationPicker(Arc<QuasarDestinationPicker>);

impl DestinationPickerProvider for SharedDestinationPicker {
    fn list_profiles(&self) -> Vec<SavedDestinationProfile> {
        self.0.list_profiles()
    }

    fn browse_subfolders(
        &self,
        profile_id: &str,
        path: &str,
        inline_secret: Option<&str>,
    ) -> RemoteBrowseOutcome {
        self.0.browse_subfolders(profile_id, path, inline_secret)
    }

    fn probe_free_space(
        &self,
        profile_id: &str,
        path: &str,
        inline_secret: Option<&str>,
    ) -> Result<Option<u64>, String> {
        self.0.probe_free_space(profile_id, path, inline_secret)
    }
}

// ---------------------------------------------------------------------------
// Internal UI command queue & background scan / owner-index handles
// ---------------------------------------------------------------------------

enum HostUiCommand {
    RescanPath { path: PathBuf, is_admin: bool },
    NavigateParent,
    NavigateRoot,
    StopAndShowPartial(u64),
    RequestIndexOwners,
    RetryFailedDelete { paths: Vec<PathBuf> },
    RemoteBackupConfirm {
        request: BackupRequest,
        destination: RemoteDestinationSelection,
    },
}

enum ScanWorkerOutcome {
    Completed(ScanTree),
    Cancelled,
    Error(String),
}

struct ActiveScanHandle {
    session_id: u64,
    cancel: CancellationToken,
    event_rx: crossbeam_channel::Receiver<ScanStreamEvent>,
    result_rx: mpsc::Receiver<ScanWorkerOutcome>,
}

struct ActiveOwnerIndexHandle {
    cancel: Arc<AtomicBool>,
    result_rx: mpsc::Receiver<ScanTree>,
}

// ---------------------------------------------------------------------------
// Endpoint-scoped reusable remote protocol handles (warm SSH/FTP/S3 pools)
// ---------------------------------------------------------------------------

#[derive(Clone)]
enum ActiveProtocolHandles {
    Ssh {
        endpoint: QuasarEndpoint,
        auth_hash: [u8; 32],
        exec: Arc<dyn SshExecTransport>,
        factory: Arc<dyn SftpChannelFactory>,
    },
    Ftp {
        endpoint: QuasarEndpoint,
        auth_hash: [u8; 32],
        pool: Arc<FtpConnectionPool>,
    },
    S3 {
        endpoint: QuasarEndpoint,
        auth_hash: [u8; 32],
        backend: Arc<S3StorageBackend>,
    },
}

impl ActiveProtocolHandles {
    fn matches(&self, endpoint: &QuasarEndpoint, auth_hash: [u8; 32]) -> bool {
        match self {
            Self::Ssh {
                endpoint: ep,
                auth_hash: h,
                ..
            }
            | Self::Ftp {
                endpoint: ep,
                auth_hash: h,
                ..
            }
            | Self::S3 {
                endpoint: ep,
                auth_hash: h,
                ..
            } => *h == auth_hash && ep.same_endpoint(endpoint),
        }
    }
}

fn hash_audit_auth(auth: &AuditAuthInput) -> [u8; 32] {
    let mut hasher = Sha256::new();
    match auth {
        AuditAuthInput::None => hasher.update([0u8]),
        AuditAuthInput::Password(pw) => {
            hasher.update([1u8]);
            hasher.update(pw.as_bytes());
        }
        AuditAuthInput::Passphrase(pp) => {
            hasher.update([2u8]);
            hasher.update(pp.as_bytes());
        }
        AuditAuthInput::SshSecrets {
            password,
            passphrase,
        } => {
            hasher.update([3u8]);
            if let Some(pw) = password {
                hasher.update(pw.as_bytes());
            }
            hasher.update([0u8]);
            if let Some(pp) = passphrase {
                hasher.update(pp.as_bytes());
            }
        }
        AuditAuthInput::Credentials {
            username,
            password,
            domain,
        } => {
            hasher.update([4u8]);
            hasher.update(username.as_bytes());
            hasher.update([0u8]);
            hasher.update(password.as_bytes());
            hasher.update([0u8]);
            if let Some(dom) = domain {
                hasher.update(dom.as_bytes());
            }
        }
        AuditAuthInput::S3Keys {
            access_key_id,
            secret_access_key,
            session_token,
        } => {
            hasher.update([5u8]);
            hasher.update(access_key_id.as_bytes());
            hasher.update([0u8]);
            hasher.update(secret_access_key.as_bytes());
            hasher.update([0u8]);
            if let Some(tok) = session_token {
                hasher.update(tok.as_bytes());
            }
        }
    }
    hasher.finalize().into()
}

fn build_protocol_handles(
    endpoint: &QuasarEndpoint,
    auth: &AuditAuthInput,
    reveal_tx: &mpsc::Sender<RevealRequest>,
    ssh_resolver: Option<&SshSessionResolver>,
    ssh_transport: &crate::run_on_hosts::TransportContext,
) -> Result<Option<ActiveProtocolHandles>, String> {
    let auth_hash = hash_audit_auth(auth);
    match endpoint {
        QuasarEndpoint::Local { .. } | QuasarEndpoint::Smb { .. } => Ok(None),
        QuasarEndpoint::Ssh { .. } | QuasarEndpoint::Sftp { .. } => {
            let session = synthesize_ssh_session(endpoint, ssh_resolver)
                .ok_or_else(|| "Unable to build SSH/SFTP session for endpoint".to_string())?;
            let (password, passphrase) = extract_ssh_secrets(auth);
            let (exec, factory) = build_hybrid_ssh_transports(
                session,
                password,
                passphrase,
                ssh_transport.clone(),
            );
            Ok(Some(ActiveProtocolHandles::Ssh {
                endpoint: endpoint.clone(),
                auth_hash,
                exec,
                factory,
            }))
        }
        QuasarEndpoint::Ftp { .. } => {
            let cfg = FtpAuditConfig::from_endpoint(endpoint, auth)?;
            Ok(Some(ActiveProtocolHandles::Ftp {
                endpoint: endpoint.clone(),
                auth_hash,
                pool: Arc::new(FtpConnectionPool::new(cfg)),
            }))
        }
        QuasarEndpoint::S3 { .. } => {
            let cfg = S3AuditConfig::from_endpoint(endpoint, auth.clone())
                .map_err(|e| e.to_string())?;
            let tx = reveal_tx.clone();
            let backend = S3StorageBackend::new(
                cfg,
                Some(Arc::new(move |req| {
                    tx.send(req)
                        .map_err(|e| format!("failed to queue reveal request: {e}"))
                })),
            )
            .map_err(|e| e.to_string())?;
            Ok(Some(ActiveProtocolHandles::S3 {
                endpoint: endpoint.clone(),
                auth_hash,
                backend: Arc::new(backend),
            }))
        }
    }
}

// ---------------------------------------------------------------------------
// Endpoint navigation & Session / Backend factory helpers
// ---------------------------------------------------------------------------

fn synthesize_ssh_session(endpoint: &QuasarEndpoint, resolver: Option<&SshSessionResolver>) -> Option<Session> {
    if let Some(res) = resolver {
        if let Some(session) = res(endpoint) {
            return Some(session);
        }
    }
    match endpoint {
        QuasarEndpoint::Ssh {
            profile_name,
            host,
            port,
            username,
            key_path,
            ..
        }
        | QuasarEndpoint::Sftp {
            profile_name,
            host,
            port,
            username,
            key_path,
            ..
        } => {
            let mut session = Session::default();
            session.name = if profile_name.is_empty() {
                host.clone()
            } else {
                profile_name.clone()
            };
            session.host = host.clone();
            session.user = username.clone();
            session.port = if *port == 0 { 22 } else { *port };
            session.key = key_path
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            Some(session)
        }
        _ => None,
    }
}

fn extract_ssh_secrets(
    auth: &AuditAuthInput,
) -> (Option<Zeroizing<String>>, Option<Zeroizing<String>>) {
    match auth {
        AuditAuthInput::SshSecrets {
            password,
            passphrase,
        } => {
            let pw = password.as_ref().filter(|s| !s.is_empty()).cloned();
            let pp = passphrase.as_ref().filter(|s| !s.is_empty()).cloned();
            (pw, pp)
        }
        AuditAuthInput::Password(p) if !p.is_empty() => (Some(p.clone()), None),
        AuditAuthInput::Passphrase(p) if !p.is_empty() => (None, Some(p.clone())),
        AuditAuthInput::Credentials { password, .. } if !password.is_empty() => {
            (Some(password.clone()), None)
        }
        _ => (None, None),
    }
}

fn build_storage_backend_with_handles(
    endpoint: &QuasarEndpoint,
    auth: &AuditAuthInput,
    streamer_mode: bool,
    reveal_tx: &mpsc::Sender<RevealRequest>,
    ssh_resolver: Option<&SshSessionResolver>,
    ssh_transport: &crate::run_on_hosts::TransportContext,
    shared_handles: Option<&ActiveProtocolHandles>,
) -> Result<Arc<QuasarStorageOpsBackend>, String> {
    let reveal_sender = reveal_tx.clone();
    let reveal_handler: RevealHandler = Arc::new(move |req: RevealRequest| {
        reveal_sender
            .send(req)
            .map_err(|e| format!("failed to queue reveal request: {e}"))
    });

    let inner: Arc<dyn StorageOpsBackend> = match endpoint {
        QuasarEndpoint::Local { .. } => Arc::new(LocalSmbStorageBackend::new(
            endpoint.clone(),
            Some(reveal_tx.clone()),
        )),
        QuasarEndpoint::Smb { .. } => Arc::new(LocalSmbStorageBackend::with_auth(
            endpoint.clone(),
            auth.clone(),
            Some(reveal_tx.clone()),
        )),
        QuasarEndpoint::Ssh { allow_exec, .. } => {
            let (exec_transport, factory) = match shared_handles {
                Some(ActiveProtocolHandles::Ssh { exec, factory, .. }) => {
                    (Arc::clone(exec), Arc::clone(factory))
                }
                _ => {
                    let session = synthesize_ssh_session(endpoint, ssh_resolver)
                        .ok_or_else(|| "Unable to build SSH session for endpoint".to_string())?;
                    let (password, passphrase) = extract_ssh_secrets(auth);
                    build_hybrid_ssh_transports(
                        session,
                        password,
                        passphrase,
                        ssh_transport.clone(),
                    )
                }
            };
            let exec = (*allow_exec).then_some(exec_transport);
            let tx = reveal_tx.clone();
            Arc::new(SshSftpStorageBackend::new(
                endpoint.display_label(),
                endpoint.clone(),
                factory,
                exec,
                Some(Arc::new(move |req| {
                    let _ = tx.send(req);
                })),
            ))
        }
        QuasarEndpoint::Sftp { .. } => {
            let factory = match shared_handles {
                Some(ActiveProtocolHandles::Ssh { factory, .. }) => Arc::clone(factory),
                _ => {
                    let session = synthesize_ssh_session(endpoint, ssh_resolver)
                        .ok_or_else(|| "Unable to build SFTP session for endpoint".to_string())?;
                    let (password, passphrase) = extract_ssh_secrets(auth);
                    build_hybrid_ssh_transports(
                        session,
                        password,
                        passphrase,
                        ssh_transport.clone(),
                    )
                    .1
                }
            };
            let tx = reveal_tx.clone();
            Arc::new(SshSftpStorageBackend::new(
                endpoint.display_label(),
                endpoint.clone(),
                factory,
                None,
                Some(Arc::new(move |req| {
                    let _ = tx.send(req);
                })),
            ))
        }
        QuasarEndpoint::Ftp { .. } => {
            let tx = reveal_tx.clone();
            let reveal_cb = Some(Arc::new(move |req| {
                tx.send(req)
                    .map_err(|e| format!("failed to queue reveal request: {e}"))
            }) as Arc<dyn Fn(RevealRequest) -> Result<(), String> + Send + Sync>);
            let ftp_backend: Arc<FtpStorageOpsBackend> = match shared_handles {
                Some(ActiveProtocolHandles::Ftp { pool, .. }) => {
                    Arc::new(FtpStorageOpsBackend::with_pool(Arc::clone(pool), reveal_cb))
                }
                _ => {
                    let cfg = FtpAuditConfig::from_endpoint(endpoint, auth)?;
                    Arc::new(FtpStorageOpsBackend::new(cfg, reveal_cb))
                }
            };
            ftp_backend as Arc<dyn StorageOpsBackend>
        }
        QuasarEndpoint::S3 { .. } => {
            let s3_backend: Arc<S3StorageBackend> = match shared_handles {
                Some(ActiveProtocolHandles::S3 { backend, .. }) => Arc::clone(backend),
                _ => {
                    let cfg = S3AuditConfig::from_endpoint(endpoint, auth.clone())
                        .map_err(|e| e.to_string())?;
                    let tx = reveal_tx.clone();
                    let backend = S3StorageBackend::new(
                        cfg,
                        Some(Arc::new(move |req| {
                            tx.send(req)
                                .map_err(|e| format!("failed to queue reveal request: {e}"))
                        })),
                    )
                    .map_err(|e| e.to_string())?;
                    Arc::new(backend)
                }
            };
            s3_backend as Arc<dyn StorageOpsBackend>
        }
    };

    Ok(Arc::new(QuasarStorageOpsBackend::new(
        endpoint.clone(),
        inner,
        streamer_mode,
        Some(reveal_handler),
    )))
}

fn build_storage_backend(
    endpoint: &QuasarEndpoint,
    auth: &AuditAuthInput,
    streamer_mode: bool,
    reveal_tx: &mpsc::Sender<RevealRequest>,
    ssh_resolver: Option<&SshSessionResolver>,
    ssh_transport: &crate::run_on_hosts::TransportContext,
) -> Result<Arc<QuasarStorageOpsBackend>, String> {
    build_storage_backend_with_handles(
        endpoint,
        auth,
        streamer_mode,
        reveal_tx,
        ssh_resolver,
        ssh_transport,
        None,
    )
}

/// Computes the parent [`QuasarEndpoint`] and target path when the user clicks "Up".
#[must_use]
pub fn endpoint_parent(endpoint: &QuasarEndpoint) -> Option<(QuasarEndpoint, String)> {
    if !endpoint.can_navigate_parent() {
        return None;
    }
    match endpoint {
        QuasarEndpoint::Local { root_path } => {
            let parent = root_path.parent()?.to_path_buf();
            let path_str = parent.to_string_lossy().into_owned();
            Some((QuasarEndpoint::Local { root_path: parent }, path_str))
        }
        QuasarEndpoint::Ssh {
            profile_name,
            host,
            port,
            username,
            root_path,
            key_path,
            allow_exec,
        } => {
            let parent = posix_parent(root_path);
            Some((
                QuasarEndpoint::Ssh {
                    profile_name: profile_name.clone(),
                    host: host.clone(),
                    port: *port,
                    username: username.clone(),
                    root_path: parent.clone(),
                    key_path: key_path.clone(),
                    allow_exec: *allow_exec,
                },
                parent,
            ))
        }
        QuasarEndpoint::Sftp {
            profile_name,
            host,
            port,
            username,
            root_path,
            key_path,
        } => {
            let parent = posix_parent(root_path);
            Some((
                QuasarEndpoint::Sftp {
                    profile_name: profile_name.clone(),
                    host: host.clone(),
                    port: *port,
                    username: username.clone(),
                    root_path: parent.clone(),
                    key_path: key_path.clone(),
                },
                parent,
            ))
        }
        QuasarEndpoint::Ftp {
            profile_name,
            host,
            port,
            username,
            security,
            root_path,
        } => {
            let parent = posix_parent(root_path);
            Some((
                QuasarEndpoint::Ftp {
                    profile_name: profile_name.clone(),
                    host: host.clone(),
                    port: *port,
                    username: username.clone(),
                    security: *security,
                    root_path: parent.clone(),
                },
                parent,
            ))
        }
        QuasarEndpoint::S3 {
            profile_name,
            endpoint_url,
            region,
            bucket,
            prefix,
            force_path_style,
        } => {
            let parent = s3_parent_prefix(prefix);
            Some((
                QuasarEndpoint::S3 {
                    profile_name: profile_name.clone(),
                    endpoint_url: endpoint_url.clone(),
                    region: region.clone(),
                    bucket: bucket.clone(),
                    prefix: parent.clone(),
                    force_path_style: *force_path_style,
                },
                parent,
            ))
        }
        QuasarEndpoint::Smb {
            profile_name,
            share_root,
            mount_path,
            host,
            share,
            domain,
            username,
            is_active_lease,
        } => {
            let candidate = mount_path.parent()?.to_path_buf();
            // Never navigate above the SMB share root.
            let next_mount = if candidate.as_os_str().len() < share_root.as_os_str().len() {
                share_root.clone()
            } else {
                candidate
            };
            let path_str = next_mount.to_string_lossy().into_owned();
            Some((
                QuasarEndpoint::Smb {
                    profile_name: profile_name.clone(),
                    share_root: share_root.clone(),
                    mount_path: next_mount,
                    host: host.clone(),
                    share: share.clone(),
                    domain: domain.clone(),
                    username: username.clone(),
                    is_active_lease: *is_active_lease,
                },
                path_str,
            ))
        }
    }
}

/// Computes the root [`QuasarEndpoint`] and target path when the user clicks "Root".
#[must_use]
pub fn endpoint_root(endpoint: &QuasarEndpoint) -> Option<(QuasarEndpoint, String)> {
    if !endpoint.can_navigate_root() {
        return None;
    }
    match endpoint {
        QuasarEndpoint::Local { root_path } => {
            let root = local_volume_root(root_path);
            let path_str = root.to_string_lossy().into_owned();
            Some((QuasarEndpoint::Local { root_path: root }, path_str))
        }
        QuasarEndpoint::Ssh {
            profile_name,
            host,
            port,
            username,
            key_path,
            allow_exec,
            ..
        } => Some((
            QuasarEndpoint::Ssh {
                profile_name: profile_name.clone(),
                host: host.clone(),
                port: *port,
                username: username.clone(),
                root_path: "/".to_string(),
                key_path: key_path.clone(),
                allow_exec: *allow_exec,
            },
            "/".to_string(),
        )),
        QuasarEndpoint::Sftp {
            profile_name,
            host,
            port,
            username,
            key_path,
            ..
        } => Some((
            QuasarEndpoint::Sftp {
                profile_name: profile_name.clone(),
                host: host.clone(),
                port: *port,
                username: username.clone(),
                root_path: "/".to_string(),
                key_path: key_path.clone(),
            },
            "/".to_string(),
        )),
        QuasarEndpoint::Ftp {
            profile_name,
            host,
            port,
            username,
            security,
            ..
        } => Some((
            QuasarEndpoint::Ftp {
                profile_name: profile_name.clone(),
                host: host.clone(),
                port: *port,
                username: username.clone(),
                security: *security,
                root_path: "/".to_string(),
            },
            "/".to_string(),
        )),
        QuasarEndpoint::S3 {
            profile_name,
            endpoint_url,
            region,
            bucket,
            force_path_style,
            ..
        } => Some((
            QuasarEndpoint::S3 {
                profile_name: profile_name.clone(),
                endpoint_url: endpoint_url.clone(),
                region: region.clone(),
                bucket: bucket.clone(),
                prefix: String::new(),
                force_path_style: *force_path_style,
            },
            String::new(),
        )),
        QuasarEndpoint::Smb {
            profile_name,
            share_root,
            host,
            share,
            domain,
            username,
            is_active_lease,
            ..
        } => {
            let path_str = share_root.to_string_lossy().into_owned();
            Some((
                QuasarEndpoint::Smb {
                    profile_name: profile_name.clone(),
                    share_root: share_root.clone(),
                    mount_path: share_root.clone(),
                    host: host.clone(),
                    share: share.clone(),
                    domain: domain.clone(),
                    username: username.clone(),
                    is_active_lease: *is_active_lease,
                },
                path_str,
            ))
        }
    }
}

fn endpoint_with_path(endpoint: &QuasarEndpoint, new_path: &Path) -> (QuasarEndpoint, String) {
    let raw = new_path.to_string_lossy().into_owned();
    match endpoint {
        QuasarEndpoint::Local { .. } => (
            QuasarEndpoint::Local {
                root_path: new_path.to_path_buf(),
            },
            raw,
        ),
        QuasarEndpoint::Ssh {
            profile_name,
            host,
            port,
            username,
            key_path,
            allow_exec,
            ..
        } => {
            let p = raw.replace('\\', "/");
            (
                QuasarEndpoint::Ssh {
                    profile_name: profile_name.clone(),
                    host: host.clone(),
                    port: *port,
                    username: username.clone(),
                    root_path: p.clone(),
                    key_path: key_path.clone(),
                    allow_exec: *allow_exec,
                },
                p,
            )
        }
        QuasarEndpoint::Sftp {
            profile_name,
            host,
            port,
            username,
            key_path,
            ..
        } => {
            let p = raw.replace('\\', "/");
            (
                QuasarEndpoint::Sftp {
                    profile_name: profile_name.clone(),
                    host: host.clone(),
                    port: *port,
                    username: username.clone(),
                    root_path: p.clone(),
                    key_path: key_path.clone(),
                },
                p,
            )
        }
        QuasarEndpoint::Ftp {
            profile_name,
            host,
            port,
            username,
            security,
            ..
        } => {
            let p = raw.replace('\\', "/");
            (
                QuasarEndpoint::Ftp {
                    profile_name: profile_name.clone(),
                    host: host.clone(),
                    port: *port,
                    username: username.clone(),
                    security: *security,
                    root_path: p.clone(),
                },
                p,
            )
        }
        QuasarEndpoint::S3 {
            profile_name,
            endpoint_url,
            region,
            bucket,
            force_path_style,
            ..
        } => {
            let norm = crate::troy_audit::s3::normalize_s3_key(bucket, new_path)
                .trim_matches('/')
                .to_string();
            let prefix = if norm.is_empty() {
                String::new()
            } else {
                format!("{norm}/")
            };
            (
                QuasarEndpoint::S3 {
                    profile_name: profile_name.clone(),
                    endpoint_url: endpoint_url.clone(),
                    region: region.clone(),
                    bucket: bucket.clone(),
                    prefix: prefix.clone(),
                    force_path_style: *force_path_style,
                },
                prefix,
            )
        }
        QuasarEndpoint::Smb {
            profile_name,
            share_root,
            host,
            share,
            domain,
            username,
            is_active_lease,
            ..
        } => (
            QuasarEndpoint::Smb {
                profile_name: profile_name.clone(),
                share_root: share_root.clone(),
                mount_path: new_path.to_path_buf(),
                host: host.clone(),
                share: share.clone(),
                domain: domain.clone(),
                username: username.clone(),
                is_active_lease: *is_active_lease,
            },
            raw,
        ),
    }
}

fn posix_parent(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() || trimmed == "/" {
        return "/".to_string();
    }
    match trimmed.rfind('/') {
        Some(0) | None => "/".to_string(),
        Some(idx) => trimmed[..idx].to_string(),
    }
}

fn s3_parent_prefix(prefix: &str) -> String {
    let trimmed = prefix.trim_matches('/');
    if trimmed.is_empty() {
        return String::new();
    }
    match trimmed.rfind('/') {
        Some(idx) => format!("{}/", &trimmed[..idx]),
        None => String::new(),
    }
}

fn local_volume_root(path: &Path) -> PathBuf {
    if let Some(share) = extract_smb_share_root(path) {
        return share;
    }
    let mut cur = path;
    while let Some(parent) = cur.parent() {
        cur = parent;
    }
    cur.to_path_buf()
}

struct CachedSshBrowseSession {
    factory: Arc<dyn SftpChannelFactory>,
    channel: Mutex<Option<PipelinedSftpChannel>>,
}

impl CachedSshBrowseSession {
    fn with_channel<T, F>(&self, mut op: F) -> anyhow::Result<T>
    where
        F: FnMut(&mut PipelinedSftpChannel) -> anyhow::Result<T>,
    {
        let existing = self
            .channel
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .filter(|ch| !ch.is_poisoned());
        if let Some(mut ch) = existing {
            match op(&mut ch) {
                Ok(val) => {
                    if !ch.is_poisoned() {
                        let mut guard = self.channel.lock().unwrap_or_else(|e| e.into_inner());
                        if guard.is_none() {
                            *guard = Some(ch);
                        }
                    }
                    return Ok(val);
                }
                Err(err) => {
                    if !ch.is_poisoned()
                        && err
                            .downcast_ref::<crate::openssh_sftp::SftpStatusError>()
                            .is_some()
                    {
                        let mut guard = self.channel.lock().unwrap_or_else(|e| e.into_inner());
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
            let mut guard = self.channel.lock().unwrap_or_else(|e| e.into_inner());
            if guard.is_none() {
                *guard = Some(ch);
            }
        }
        res
    }
}

fn build_browse_hooks(
    ssh_resolver: Option<SshSessionResolver>,
    ssh_transport: crate::run_on_hosts::TransportContext,
) -> ProtocolBrowseHooks {
    let ssh_cache: Arc<Mutex<HashMap<(String, [u8; 32]), Arc<CachedSshBrowseSession>>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let ftp_cache: Arc<Mutex<HashMap<(String, [u8; 32]), Arc<FtpStorageOpsBackend>>>> =
        Arc::new(Mutex::new(HashMap::new()));

    let get_ssh_cached = {
        let resolver = ssh_resolver;
        let transport = ssh_transport;
        let cache = Arc::clone(&ssh_cache);
        Arc::new(
            move |entry: &EndpointCatalogEntry,
                  auth: &AuditAuthInput|
                  -> Result<Arc<CachedSshBrowseSession>, String> {
                let key = (entry.id.clone(), hash_audit_auth(auth));
                if let Ok(guard) = cache.lock() {
                    if let Some(existing) = guard.get(&key) {
                        return Ok(Arc::clone(existing));
                    }
                }
                let session = synthesize_ssh_session(&entry.endpoint, resolver.as_ref())
                    .ok_or_else(|| "Invalid SSH/SFTP endpoint".to_string())?;
                let (password, passphrase) = extract_ssh_secrets(auth);
                let (_exec, factory) = build_hybrid_ssh_transports(
                    session,
                    password,
                    passphrase,
                    transport.clone(),
                );
                let created = Arc::new(CachedSshBrowseSession {
                    factory,
                    channel: Mutex::new(None),
                });
                if let Ok(mut guard) = cache.lock() {
                    if guard.len() >= 8 && !guard.contains_key(&key) {
                        guard.clear();
                    }
                    guard.insert(key, Arc::clone(&created));
                }
                Ok(created)
            },
        )
    };

    let ssh_sftp_browse_with_space = {
        let get_cached = Arc::clone(&get_ssh_cached);
        Arc::new(
            move |entry: &EndpointCatalogEntry,
                  path: &str,
                  auth: &AuditAuthInput|
                  -> (RemoteBrowseOutcome, Option<Result<Option<u64>, String>>) {
                let cached = match get_cached(entry, auth) {
                    Ok(c) => c,
                    Err(err) => return (RemoteBrowseOutcome::Error(err), None),
                };
                let res = cached.with_channel(|ch| {
                    let list_path = if path.trim().is_empty() {
                        "/".to_string()
                    } else {
                        resolve_sftp_channel_path(ch, path)
                    };
                    let (items, free_bytes) = ch.list_dir_with_free_space(&list_path)?;
                    Ok((list_path, items, free_bytes))
                });
                match res {
                    Ok((list_path, items, free_bytes)) => {
                        let base_norm = list_path.replace('\\', "/");
                        let base = base_norm.trim_end_matches('/');
                        let mut out: Vec<RemoteDirEntry> = items
                            .into_iter()
                            .filter(|(_, attrs)| !attrs.is_symlink() && attrs.is_dir())
                            .map(|(name, _)| {
                                let full_path = if base.is_empty() || base == "/" {
                                    format!("/{name}")
                                } else {
                                    format!("{base}/{name}")
                                };
                                RemoteDirEntry {
                                    name,
                                    full_path,
                                    is_dir: true,
                                }
                            })
                            .collect();
                        out.sort_by(|a, b| {
                            b.is_dir
                                .cmp(&a.is_dir)
                                .then_with(|| crate::file_picker::natural_cmp(&a.name, &b.name))
                                .then_with(|| a.full_path.cmp(&b.full_path))
                        });
                        (RemoteBrowseOutcome::Entries(out), Some(Ok(free_bytes)))
                    }
                    Err(err) => (RemoteBrowseOutcome::Error(err.to_string()), None),
                }
            },
        )
    };

    let ssh_sftp_browse = {
        let combined = Arc::clone(&ssh_sftp_browse_with_space);
        Arc::new(
            move |entry: &EndpointCatalogEntry,
                  path: &str,
                  auth: &AuditAuthInput|
                  -> RemoteBrowseOutcome { combined(entry, path, auth).0 },
        )
    };

    let ssh_sftp_free_space = {
        let get_cached = Arc::clone(&get_ssh_cached);
        Arc::new(
            move |entry: &EndpointCatalogEntry,
                  path: &str,
                  auth: &AuditAuthInput|
                  -> Result<Option<u64>, String> {
                let cached = match get_cached(entry, auth) {
                    Ok(c) => c,
                    Err(_) => return Ok(None),
                };
                let res = cached.with_channel(|ch| {
                    let probe_path = if path.trim().is_empty() {
                        "/".to_string()
                    } else {
                        resolve_sftp_channel_path(ch, path)
                    };
                    Ok(ch.statvfs(&probe_path)?.map(|s| s.free_bytes))
                });
                Ok(res.ok().flatten())
            },
        )
    };

    let ftp_browse_with_space = {
        let cache = Arc::clone(&ftp_cache);
        Arc::new(
            move |entry: &EndpointCatalogEntry,
                  path: &str,
                  auth: &AuditAuthInput|
                  -> (RemoteBrowseOutcome, Option<Result<Option<u64>, String>>) {
                let key = (entry.id.clone(), hash_audit_auth(auth));
                let backend = if let Ok(guard) = cache.lock() {
                    guard.get(&key).cloned()
                } else {
                    None
                };
                let backend = match backend {
                    Some(b) => b,
                    None => {
                        let mut cfg = match FtpAuditConfig::from_endpoint(&entry.endpoint, auth) {
                            Ok(c) => c,
                            Err(err) => return (RemoteBrowseOutcome::Error(err), None),
                        };
                        // Keep destination browsing strictly single-connection pooled.
                        cfg.max_concurrency = 1;
                        let created = Arc::new(FtpStorageOpsBackend::new(cfg, None));
                        if let Ok(mut guard) = cache.lock() {
                            if guard.len() >= 8 && !guard.contains_key(&key) {
                                guard.clear();
                            }
                            guard.insert(key, Arc::clone(&created));
                        }
                        created
                    }
                };
                let list_path = if path.trim().is_empty() { "/" } else { path };
                match backend.list_subfolders_with_free_space(list_path) {
                    Ok((dirs, free_bytes)) => {
                        (RemoteBrowseOutcome::Entries(dirs), Some(Ok(free_bytes)))
                    }
                    Err(err) => (RemoteBrowseOutcome::Error(err), None),
                }
            },
        )
    };

    let ftp_browse = {
        let combined = Arc::clone(&ftp_browse_with_space);
        Arc::new(
            move |entry: &EndpointCatalogEntry,
                  path: &str,
                  auth: &AuditAuthInput|
                  -> RemoteBrowseOutcome { combined(entry, path, auth).0 },
        )
    };

    ProtocolBrowseHooks {
        ssh_sftp_browse: Some(ssh_sftp_browse),
        ssh_sftp_free_space: Some(ssh_sftp_free_space),
        ssh_sftp_browse_with_space: Some(ssh_sftp_browse_with_space),
        ftp_browse: Some(ftp_browse),
        ftp_browse_with_space: Some(ftp_browse_with_space),
    }
}

// ---------------------------------------------------------------------------
// TroyAuditWindow
// ---------------------------------------------------------------------------

/// Single shared native QUASAR subwindow hosting embedded Troy Disk Auditor.
///
/// - Renders through QUASAR's standard [`crate::ui_dialogs::Window`] wrapper
///   (system titlebar, centered first open, remembered position/size, work-area clamping).
/// - Hides the standalone Overview screen (`embedded_mode: true`) and syncs all UI text
///   to QUASAR's active 6-language [`crate::i18n`] catalog via [`QuasarTroyStrings`].
/// - Preserves [`TaskQueueManager`] across source switches (`open_target`) so Copy,
///   Streaming ZIP64, Move, and Delete tasks run uninterrupted with source-scoped titles.
const TROY_BACKUP_PREFS_FILE: &str = "troy-backup-prefs.json";

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
struct BackupSourceChoice {
    use_saved_connection: bool,
    selected_profile_id: Option<String>,
    remote_path: String,
    local_dir: String,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
struct TroyBackupPrefs {
    /// Per source connection key -> last confirmed backup destination choice.
    #[serde(default)]
    by_source: HashMap<String, BackupSourceChoice>,
    /// Per destination saved connection profile ID -> last confirmed remote directory path.
    #[serde(default)]
    remote_path_by_profile: HashMap<String, String>,
}

/// - Guards close requests with a localized modal when background tasks are still active.
pub struct TroyAuditWindow {
    visible: bool,
    confirm_close_modal: bool,
    close_modal_focus_pending: bool,
    pending_viewport_cleanup: bool,
    focus_pending: bool,
    ui_app: TroyUiApp,
    active_target: Option<AuditTarget>,
    active_backend_slot: Arc<SharedActiveBackend>,
    active_handles: Option<ActiveProtocolHandles>,
    preview_cache: Arc<Mutex<HashMap<PathBuf, PreviewContent>>>,
    catalog: Vec<EndpointCatalogEntry>,
    streamer_mode: bool,
    streamer_cfg: StreamerModeConfig,
    secret_resolver: Option<SecretResolver>,
    ssh_session_resolver: Option<SshSessionResolver>,
    ssh_transport: crate::run_on_hosts::TransportContext,
    picker: Option<Arc<QuasarDestinationPicker>>,
    commands: Arc<Mutex<Vec<HostUiCommand>>>,
    active_scan: Option<ActiveScanHandle>,
    active_owner_index: Option<ActiveOwnerIndexHandle>,
    reveal_tx: mpsc::Sender<RevealRequest>,
    reveal_rx: mpsc::Receiver<RevealRequest>,
    pending_diagnostic_logs: Vec<(
        crate::connection_error_log::Protocol,
        String,
        String,
        String,
        bool,
    )>,
    backup_prefs: TroyBackupPrefs,
    backup_dialog_prefilled: bool,
    quasar_reduced_motion: bool,
    pre_reduced_motion_preset: Option<troy_model::MotionPreset>,
}

impl Default for TroyAuditWindow {
    fn default() -> Self {
        Self::new()
    }
}

impl TroyAuditWindow {
    /// Creates a new closed [`TroyAuditWindow`] ready to be opened from any QUASAR toolbar.
    #[must_use]
    pub fn new() -> Self {
        let active_backend_slot = Arc::new(SharedActiveBackend::default());
        let preview_cache: Arc<Mutex<HashMap<PathBuf, PreviewContent>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let (reveal_tx, reveal_rx) = mpsc::channel();
        let commands: Arc<Mutex<Vec<HostUiCommand>>> = Arc::new(Mutex::new(Vec::new()));

        let services = UiServices {
            policy: Arc::new(DynamicSystemPathsPolicy {
                active: Arc::clone(&active_backend_slot),
                local_policy: OsSystemPathsPolicy::current(),
            }),
            deletion: DeletionService::new(),
            trash: Arc::new(OsTrashProvider),
            volumes: Box::new(OsVolumeMonitor),
            file_manager: Box::new(DynamicFileManagerBridge {
                active: Arc::clone(&active_backend_slot),
                reveal_tx: reveal_tx.clone(),
            }),
            preview: Box::new(DynamicPreviewProvider {
                active: Arc::clone(&active_backend_slot),
                local_preview: OsPreviewProvider,
                cache: Arc::clone(&preview_cache),
                remote_timeout: REMOTE_PREVIEW_UI_TIMEOUT,
            }),
            motion_prefs: Box::new(OsMotionPreferencesProvider),
        };

        let mut ui_app = TroyUiApp::new(services);
        ui_app.host_config = TroyUiHostConfig {
            embedded_mode: true,
            streamer_mode: false,
            source_info: None,
            strings: Arc::new(QuasarTroyStrings),
            theme_override: None,
            destination_picker: None,
        };

        // Wire host callbacks into the command queue (zero borrow conflicts).
        {
            let q = Arc::clone(&commands);
            ui_app.on_scan_request = Some(Box::new(move |path, _label, is_admin, _is_hdd| {
                if let Ok(mut guard) = q.lock() {
                    guard.push(HostUiCommand::RescanPath { path, is_admin });
                }
            }));
        }
        {
            let q = Arc::clone(&commands);
            ui_app.on_subtree_rescan_request =
                Some(Box::new(move |_gen_id, _node_id, path, is_admin| {
                    if let Ok(mut guard) = q.lock() {
                        guard.push(HostUiCommand::RescanPath { path, is_admin });
                    }
                }));
        }
        {
            let q = Arc::clone(&commands);
            ui_app.on_retry_failed_items = Some(Box::new(move |operation, paths| {
                if operation != "delete" {
                    return Err(troy_model::RichError::new(
                        troy_model::RichErrorCode::UnclassifiedIo,
                        troy_model::ErrorSubsystem::DeletionEngine,
                        troy_model::OperationStage::PreflightValidation,
                        troy_model::FailureSide::Config,
                        "err.retry_failed_unsupported",
                        "Retry is only supported for failed delete operations",
                    ));
                }
                let mut guard = q.lock().map_err(|_| {
                    troy_model::RichError::new(
                        troy_model::RichErrorCode::UnclassifiedIo,
                        troy_model::ErrorSubsystem::DeletionEngine,
                        troy_model::OperationStage::PreflightValidation,
                        troy_model::FailureSide::InternalWorker,
                        "err.retry_failed_queue_locked",
                        "Failed to enqueue delete retry",
                    )
                })?;
                guard.push(HostUiCommand::RetryFailedDelete { paths });
                Ok(0)
            }));
        }
        {
            let q = Arc::clone(&commands);
            ui_app.on_navigate_parent = Some(Box::new(move || {
                if let Ok(mut guard) = q.lock() {
                    guard.push(HostUiCommand::NavigateParent);
                }
            }));
        }
        {
            let q = Arc::clone(&commands);
            ui_app.on_navigate_root = Some(Box::new(move || {
                if let Ok(mut guard) = q.lock() {
                    guard.push(HostUiCommand::NavigateRoot);
                }
            }));
        }
        {
            let q = Arc::clone(&commands);
            ui_app.on_stop_and_show_partial = Some(Box::new(move |session_id| {
                if let Ok(mut guard) = q.lock() {
                    guard.push(HostUiCommand::StopAndShowPartial(session_id));
                }
            }));
        }
        {
            let q = Arc::clone(&commands);
            ui_app.on_request_index_owners = Some(Box::new(move || {
                if let Ok(mut guard) = q.lock() {
                    guard.push(HostUiCommand::RequestIndexOwners);
                }
            }));
        }
        {
            let q = Arc::clone(&commands);
            ui_app.on_remote_backup_confirm = Some(Box::new(move |request, destination| {
                let mut guard = q.lock().map_err(|_| {
                    troy_model::RichError::new(
                        troy_model::RichErrorCode::UnclassifiedIo,
                        troy_model::ErrorSubsystem::BackupCopy,
                        troy_model::OperationStage::PreflightValidation,
                        troy_model::FailureSide::InternalWorker,
                        "err.remote_backup_queue_locked",
                        "Failed to enqueue remote backup",
                    )
                })?;
                guard.push(HostUiCommand::RemoteBackupConfirm {
                    request,
                    destination,
                });
                Ok(0)
            }));
        }
        ui_app.pick_folder = Some(Box::new(|| {
            let _modal = crate::ui_dialogs::ExternalModal::acquire();
            rfd::FileDialog::new().pick_folder()
        }));
        ui_app.pick_save_xlsx = Some(Box::new(|default_name| {
            let _modal = crate::ui_dialogs::ExternalModal::acquire();
            rfd::FileDialog::new()
                .set_file_name(default_name)
                .add_filter("Spreadsheet", &["xlsx"])
                .save_file()
        }));
        ui_app.connect_network_folder = Some(Arc::new(|path, user, pass| {
            connect_network_folder(path, user, pass)
        }));

        Self {
            visible: false,
            confirm_close_modal: false,
            close_modal_focus_pending: false,
            pending_viewport_cleanup: false,
            focus_pending: false,
            ui_app,
            active_target: None,
            active_backend_slot,
            active_handles: None,
            preview_cache,
            catalog: Vec::new(),
            streamer_mode: false,
            streamer_cfg: StreamerModeConfig::default(),
            secret_resolver: None,
            ssh_session_resolver: None,
            ssh_transport: crate::run_on_hosts::TransportContext::default(),
            picker: None,
            commands,
            active_scan: None,
            active_owner_index: None,
            reveal_tx,
            reveal_rx,
            pending_diagnostic_logs: Vec::new(),
            backup_prefs: crate::storage::load::<TroyBackupPrefs>(TROY_BACKUP_PREFS_FILE)
                .unwrap_or_default(),
            backup_dialog_prefilled: false,
            quasar_reduced_motion: false,
            pre_reduced_motion_preset: None,
        }
    }

    /// Installs the QUASAR live-session / Vault secret resolver used by [`QuasarDestinationPicker`].
    pub fn set_secret_resolver(&mut self, resolver: Option<SecretResolver>) {
        self.secret_resolver = resolver;
    }

    /// Installs the QUASAR SSH [`Session`] resolver used for SSH/SFTP scans and transfers.
    pub fn set_ssh_session_resolver(&mut self, resolver: Option<SshSessionResolver>) {
        self.ssh_session_resolver = resolver;
    }

    /// Installs QUASAR's SSH transport context (built-in agent socket, proxy passwords,
    /// hop credentials, and Vault certificates) for native `ssh2` and OpenSSH scans/transfers.
    pub fn set_ssh_transport_context(&mut self, transport: crate::run_on_hosts::TransportContext) {
        self.ssh_transport = transport;
    }

    /// Updates QUASAR's [`StreamerModeConfig`] (salt + enabled state) for label masking.
    pub fn set_streamer_config(&mut self, cfg: StreamerModeConfig) {
        self.streamer_cfg = cfg;
        self.streamer_mode = cfg.enabled;
        self.ui_app.host_config.streamer_mode = cfg.enabled;
    }

    /// Returns `true` when the Troy Disk Auditor window is currently open.
    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.visible
    }

    /// Returns the number of active or queued Copy/ZIP64/Move/Delete background tasks.
    #[must_use]
    pub fn active_task_count(&self) -> usize {
        self.ui_app
            .task_queue
            .as_ref()
            .map(|mgr| {
                mgr.snapshot()
                    .tasks
                    .iter()
                    .filter(|t| t.status.is_active_or_queued())
                    .count()
            })
            .unwrap_or(0)
    }

    /// Returns `true` while any uncancelled background Copy, Streaming ZIP64, Move, or Delete
    /// task is active (already-cancelling tasks never trap window close or application exit).
    #[must_use]
    pub fn has_active_tasks(&self) -> bool {
        self.ui_app
            .task_queue
            .as_ref()
            .is_some_and(TaskQueueManager::has_uncancelled_active_tasks)
    }

    /// Returns the currently targeted endpoint and path, if any.
    #[must_use]
    pub fn active_target(&self) -> Option<&AuditTarget> {
        self.active_target.as_ref()
    }

    /// Drains secret-free remote Disk Auditor diagnostics into QUASAR's Connection Error Log.
    pub fn collect_errors(&mut self, journal: &mut crate::connection_error_log::Journal) {
        for (protocol, profile, endpoint, details, is_error) in
            self.pending_diagnostic_logs.drain(..)
        {
            if is_error {
                journal.record(protocol, &profile, &endpoint, &details);
            } else {
                journal.record_raw(protocol, &profile, &endpoint, &details);
            }
        }
    }

    fn log_remote_target(&mut self, endpoint: &QuasarEndpoint, is_error: bool, details: String) {
        let Some((protocol, profile, ep_str)) = Self::diagnostic_log_identity(endpoint) else {
            return;
        };
        if details.trim().is_empty() {
            return;
        }
        self.pending_diagnostic_logs
            .push((protocol, profile, ep_str, details, is_error));
    }

    fn diagnostic_log_identity(
        endpoint: &QuasarEndpoint,
    ) -> Option<(crate::connection_error_log::Protocol, String, String)> {
        use crate::connection_error_log::Protocol as LogProto;
        match endpoint {
            QuasarEndpoint::Local { .. } => None,
            QuasarEndpoint::Ssh {
                profile_name,
                host,
                port,
                username,
                ..
            } => Some((
                LogProto::Ssh,
                format!("[Disk Auditor] {profile_name}"),
                format!("{username}@{host}:{port}"),
            )),
            QuasarEndpoint::Sftp {
                profile_name,
                host,
                port,
                username,
                ..
            } => Some((
                LogProto::Sftp,
                format!("[Disk Auditor] {profile_name}"),
                format!("{username}@{host}:{port}"),
            )),
            QuasarEndpoint::Ftp {
                profile_name,
                host,
                port,
                username,
                ..
            } => Some((
                LogProto::Ftp,
                format!("[Disk Auditor] {profile_name}"),
                format!("{username}@{host}:{port}"),
            )),
            QuasarEndpoint::S3 {
                profile_name,
                endpoint_url,
                region,
                bucket,
                ..
            } => Some((
                LogProto::S3,
                format!("[Disk Auditor] {profile_name}"),
                endpoint_url
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("s3://{bucket} ({region})")),
            )),
            QuasarEndpoint::Smb {
                profile_name,
                share_root,
                ..
            } => Some((
                LogProto::Smb,
                format!("[Disk Auditor] {profile_name}"),
                share_root.display().to_string(),
            )),
        }
    }

    /// Drains all host Reveal requests emitted by embedded Troy so QUASAR can navigate
    /// its File Manager, SSH Explorer, or S3 Browser to the selected item.
    pub fn drain_reveal_requests(&mut self) -> Vec<RevealRequest> {
        let mut out = Vec::new();
        while let Ok(req) = self.reveal_rx.try_recv() {
            out.push(req);
        }
        out
    }

    /// Updates the saved-connection catalog and Streamer Mode without interrupting active scans
    /// or background transfer tasks.
    pub fn update_catalog(
        &mut self,
        ctx: &egui::Context,
        catalog: Vec<EndpointCatalogEntry>,
        streamer_mode: bool,
    ) {
        self.catalog = catalog;
        self.streamer_mode = streamer_mode;
        self.streamer_cfg.enabled = streamer_mode;
        self.ui_app.host_config.streamer_mode = streamer_mode;
        self.rebuild_destination_picker(Some(ctx));
    }

    /// Opens (or switches) the shared Troy Disk Auditor window to `target`.
    ///
    /// - Enforces QUASAR Enterprise Policy before spawning any scan thread.
    /// - Cancels ONLY any currently running scan; active Copy/ZIP64/Move/Delete tasks in
    ///   [`TaskQueueManager`] continue running uninterrupted with source-scoped titles.
    /// - Starts scanning `target` immediately on a background worker thread.
    pub fn open_target(
        &mut self,
        ctx: &egui::Context,
        target: AuditTarget,
        catalog: Vec<EndpointCatalogEntry>,
        streamer_mode: bool,
    ) {
        let was_open = self.visible;
        let switching_from_active =
            self.active_scan.is_some() || self.ui_app.state.tree.is_some();

        self.visible = true;
        self.confirm_close_modal = false;
        if was_open {
            self.focus_pending = true;
        }

        self.catalog = catalog;
        self.streamer_mode = streamer_mode;
        self.streamer_cfg.enabled = streamer_mode;
        self.ui_app.host_config.embedded_mode = true;
        self.ui_app.host_config.streamer_mode = streamer_mode;
        self.rebuild_destination_picker(Some(ctx));

        // Enforce Enterprise Policy before launching any remote protocol scan.
        let policy = enterprise_policy::current();
        if let Some(_reason) = policy_block_reason(target.endpoint.protocol(), &policy) {
            let msg = strings::policy_blocked_protocol(target.endpoint.protocol().label());
            self.log_remote_target(&target.endpoint, true, msg.clone());
            self.cancel_active_scan();
            self.ui_app.state.last_error = Some(msg);
            ctx.request_repaint();
            return;
        }

        // Cancel ONLY the previous scan; NEVER cancel or reset `self.ui_app.task_queue`.
        self.cancel_active_scan();
        self.cancel_active_owner_index();

        // Reset scan/sunburst view state while keeping background tasks alive.
        self.ui_app.state.tree = None;
        self.ui_app.state.active_scans.clear();
        self.ui_app.state.collector.clear();
        self.ui_app.state.preview = None;
        self.ui_app.state.last_error = None;
        self.ui_app.state.toast = None;
        self.ui_app.state.owner_indexing = false;
        self.ui_app.state.owner_totals.clear();
        self.ui_app.state.selected_owners.clear();
        self.ui_app.confirm_delete_dialog = false;

        let effective_display = if streamer_mode {
            target.endpoint.masked_label()
        } else {
            target.endpoint.display_label()
        };
        if switching_from_active {
            self.ui_app
                .state
                .set_toast(ToastMessage::info(strings::switch_scan_notice(
                    &effective_display,
                )));
        }

        self.ui_app.delete_mode = if target.endpoint.protocol().permanent_delete_only() {
            DeleteMode::Permanent
        } else {
            DeleteMode::SystemTrash
        };
        self.ui_app.host_config.source_info = Some(target.endpoint.to_host_source_info());

        self.log_remote_target(
            &target.endpoint,
            false,
            format!(
                "Disk Auditor connecting ({} scan: {})",
                target.endpoint.protocol().label(),
                target.endpoint.display_label()
            ),
        );
        // Wire the active StorageOpsBackend (reusing warm protocol pools on same endpoint).
        self.clear_preview_cache();
        let handles = match self.ensure_protocol_handles(&target.endpoint, &target.auth) {
            Ok(h) => h,
            Err(err) => {
                self.log_remote_target(&target.endpoint, true, err.clone());
                self.active_backend_slot.set(None);
                self.ui_app.state.last_error = Some(err);
                self.active_target = Some(target);
                ctx.request_repaint();
                return;
            }
        };
        match build_storage_backend_with_handles(
            &target.endpoint,
            &target.auth,
            streamer_mode,
            &self.reveal_tx,
            self.ssh_session_resolver.as_ref(),
            &self.ssh_transport,
            handles.as_ref(),
        ) {
            Ok(backend) => self.active_backend_slot.set(Some(backend)),
            Err(err) => {
                self.log_remote_target(&target.endpoint, true, err.clone());
                self.active_backend_slot.set(None);
                self.ui_app.state.last_error = Some(err);
                self.active_target = Some(target);
                ctx.request_repaint();
                return;
            }
        }

        self.active_target = Some(target.clone());
        self.spawn_scan_worker(ctx, target, false);
        ctx.request_repaint();
    }

    /// Cancels all active scans and transfer tasks and closes the window immediately without
    /// ever blocking the UI thread on network socket / worker teardown.
    pub fn close_and_cancel_all(&mut self) {
        self.cancel_active_scan();
        self.cancel_active_owner_index();
        if let Some(mgr) = self.ui_app.task_queue.take() {
            mgr.cancel_all_active();
            drop_in_background(mgr);
        }
        self.ui_app.backup_dialog = None;
        self.ui_app.confirm_delete_dialog = false;
        self.ui_app.confirm_cancel_all_paused = None;
        self.ui_app.state.last_error = None;
        self.ui_app.state.toast = None;
        self.clear_preview_cache();
        self.active_backend_slot.set(None);
        if let Some(handles) = self.active_handles.take() {
            drop_in_background(handles);
        }
        self.confirm_close_modal = false;
        self.close_modal_focus_pending = false;
        self.pending_viewport_cleanup = true;
        self.visible = false;
    }

    /// Lightweight background polling called from the main loop while the Troy window is closed
    /// so cancelled workers and native viewport state clean up deterministically.
    pub fn poll_background(&mut self, ctx: &egui::Context) {
        self.poll_scan_events(ctx);
        self.poll_owner_index(ctx);
        if !self.visible && self.pending_viewport_cleanup {
            self.pending_viewport_cleanup = false;
            let troy_vp = Self::main_viewport_id();
            let modal_vp = Self::close_modal_viewport_id();
            let mut closed = false;
            crate::ui_dialogs::Window::new_display(self.compute_window_title())
                .id(egui::Id::unique(WINDOW_ID_SEED))
                .open(&mut closed)
                .show(ctx, |_| {});
            let mut modal_closed = false;
            crate::ui_dialogs::Window::new_display(strings::close_active_tasks_title())
                .id(egui::Id::unique(CLOSE_MODAL_ID_SEED))
                .modal(true)
                .open(&mut modal_closed)
                .show(ctx, |_| {});
            if !ctx.embed_viewports() {
                ctx.send_viewport_cmd_to(modal_vp, egui::ViewportCommand::Close);
                ctx.send_viewport_cmd_to(troy_vp, egui::ViewportCommand::Close);
            }
        }
    }

    fn main_viewport_id() -> egui::ViewportId {
        crate::ui_dialogs::Window::new_display("")
            .id(egui::Id::unique(WINDOW_ID_SEED))
            .viewport_id()
    }

    fn close_modal_viewport_id() -> egui::ViewportId {
        crate::ui_dialogs::Window::new_display("")
            .id(egui::Id::unique(CLOSE_MODAL_ID_SEED))
            .viewport_id()
    }

    fn close_native_viewports(ctx: &egui::Context) {
        if !ctx.embed_viewports() {
            ctx.send_viewport_cmd_to(
                Self::close_modal_viewport_id(),
                egui::ViewportCommand::Close,
            );
            ctx.send_viewport_cmd_to(Self::main_viewport_id(), egui::ViewportCommand::Close);
        }
    }

    fn clear_preview_cache(&self) {
        if let Ok(mut guard) = self.preview_cache.lock() {
            guard.clear();
        }
    }

    fn ensure_protocol_handles(
        &mut self,
        endpoint: &QuasarEndpoint,
        auth: &AuditAuthInput,
    ) -> Result<Option<ActiveProtocolHandles>, String> {
        let auth_hash = hash_audit_auth(auth);
        if let Some(existing) = self.active_handles.as_ref() {
            if existing.matches(endpoint, auth_hash) {
                return Ok(Some(existing.clone()));
            }
        }
        let created = build_protocol_handles(
            endpoint,
            auth,
            &self.reveal_tx,
            self.ssh_session_resolver.as_ref(),
            &self.ssh_transport,
        )?;
        if let Some(prev) = std::mem::replace(&mut self.active_handles, created.clone()) {
            drop_in_background(prev);
        }
        Ok(created)
    }

    /// Renders the shared native Troy Disk Auditor window and processes live scan/task updates.
    pub fn show(&mut self, ctx: &egui::Context) {
        // Poll background scan & owner-index updates even if the user just closed the window
        // so finished worker handles clean up deterministically.
        self.poll_scan_events(ctx);
        self.poll_owner_index(ctx);

        if !self.visible {
            return;
        }

        let is_admin = self
            .ui_app
            .state
            .tree
            .as_ref()
            .is_some_and(|t| t.is_admin);
        let palette = quasar_troy_palette(ctx, is_admin);
        self.ui_app.host_config.theme_override = Some(palette);
        self.ui_app.host_config.embedded_mode = true;
        self.ui_app.host_config.streamer_mode = self.streamer_mode;

        let window_title = self.compute_window_title();
        let mut window_open = self.visible;

        let window_builder = crate::ui_dialogs::Window::new_display(window_title)
            .id(egui::Id::unique(WINDOW_ID_SEED))
            .independent(true)
            .automation_key("window.troy_disk_auditor")
            .default_size(egui::vec2(DEFAULT_WINDOW_WIDTH, DEFAULT_WINDOW_HEIGHT))
            .resizable(true)
            .body_scroll(false)
            .close_on_escape(false)
            .open(&mut window_open);
        let troy_vp = window_builder.viewport_id();

        if self.focus_pending {
            self.focus_pending = false;
            window_builder.focus_existing(ctx);
        }

        let mut schedule = RepaintSchedule::None;
        let is_remote_source = self
            .active_target
            .as_ref()
            .is_some_and(|t| t.endpoint.protocol() != AuditProtocol::Local);

        window_builder.show(ctx, |ui| {
            let vp_ctx = ui.ctx().clone();
            let dt = vp_ctx.input(|i| i.stable_dt.clamp(0.0, 0.1));

            // Intercept remote delete countdown right before it hits 0.0 so remote targets
            // execute permanent deletion through `QuasarStorageOpsBackend` (never local fs).
            if is_remote_source && self.ui_app.state.collector.is_countdown_active() {
                if self
                    .ui_app
                    .state
                    .collector
                    .countdown_remaining_sec()
                    .is_some_and(|rem| rem <= dt)
                {
                    self.enqueue_remote_delete(&vp_ctx);
                }
            }

            // Always intercept BackupDialog (both local and remote sources) so we can:
            // 1. Prefill per-source remembered choice (local vs saved connection, profile, path)
            // 2. Persist preferences ONLY when the user actually starts the backup
            // 3. Stream remote sources through `CrossProtocolTransferEngine` (zero temp disk).
            let mut intercepted_backup = self.ui_app.backup_dialog.take();
            if intercepted_backup.is_none() {
                self.backup_dialog_prefilled = false;
            }

            // Save QUASAR's global style so `troy_ui::theme::apply_theme` never leaks out
            // into QUASAR's main window or other subwindows.
            let saved_style = vp_ctx.global_style();
            let reduced_motion = saved_style.animation_time <= 0.0;
            if reduced_motion {
                if !self.quasar_reduced_motion {
                    let current = self.ui_app.state.clock.preset();
                    if current != troy_model::MotionPreset::Reduced {
                        self.pre_reduced_motion_preset = Some(current);
                    }
                    self.quasar_reduced_motion = true;
                }
                if self.ui_app.state.clock.preset() != troy_model::MotionPreset::Reduced {
                    self.ui_app
                        .state
                        .clock
                        .set_preset(troy_model::MotionPreset::Reduced);
                }
            } else if self.quasar_reduced_motion {
                self.quasar_reduced_motion = false;
                if let Some(prev) = self.pre_reduced_motion_preset.take() {
                    self.ui_app.state.clock.set_preset(prev);
                }
            }
            self.ui_app.external_modal_active = intercepted_backup.is_some();
            schedule = self.ui_app.render_ui(ui, dt);
            self.ui_app.external_modal_active = false;

            // If `render_ui` just opened a new backup dialog this frame, take it so we prefill
            // and render it through our unified handler immediately.
            if intercepted_backup.is_none() {
                intercepted_backup = self.ui_app.backup_dialog.take();
            }

            if let Some(mut dialog) = intercepted_backup {
                if !self.backup_dialog_prefilled {
                    self.apply_backup_prefs_to_dialog(&mut dialog);
                    self.backup_dialog_prefilled = true;
                }
                if let Some(ref mgr) = self.ui_app.task_queue {
                    dialog.set_active_tasks(&mgr.snapshot());
                }
                let res = show_backup_dialog_with_host(
                    &vp_ctx,
                    &mut dialog,
                    self.ui_app.state.size_unit,
                    &palette,
                    &mut self.ui_app.pick_folder,
                    self.ui_app.connect_network_folder.as_ref(),
                    &self.ui_app.host_config,
                );
                if dialog.prefilled_dir_missing {
                    dialog.prefilled_dir_missing = false;
                    self.ui_app.last_backup_dir = None;
                }
                match res {
                    BackupDialogOutcome::KeepOpen => {
                        if dialog.is_authenticating() || dialog.remote_browsing {
                            schedule = schedule.merge(RepaintSchedule::AfterMs(33));
                        }
                        self.ui_app.backup_dialog = Some(dialog);
                    }
                    BackupDialogOutcome::Cancelled => {
                        self.backup_dialog_prefilled = false;
                    }
                    BackupDialogOutcome::Confirmed(req) => {
                        self.backup_dialog_prefilled = false;
                        let dest_dir = req.destination_dir.clone();
                        if !dest_dir.as_os_str().is_empty() {
                            self.ui_app.last_backup_dir = Some(dest_dir.clone());
                            self.record_confirmed_local_backup(&dest_dir);
                        }
                        if is_remote_source {
                            self.enqueue_cross_protocol_to_local(&vp_ctx, req);
                        } else {
                            let backup_opts = dialog.to_options();
                            let task_id = self
                                .ensure_task_queue_with_repaint(&vp_ctx)
                                .enqueue_backup_with_options(req, backup_opts);
                            self.ui_app.state.collector.lock_entries_for_task(task_id);
                            self.ui_app.state.clock.motion.set_rolling_bytes(0.0);
                            self.ui_app.task_queue_expanded = true;
                            let msg = self
                                .ui_app
                                .host_config
                                .strings
                                .toast_backup_queued()
                                .into_owned();
                            self.ui_app.state.set_toast(ToastMessage::info(msg));
                        }
                        schedule = schedule.merge(RepaintSchedule::Immediate);
                    }
                    BackupDialogOutcome::ConfirmedRemote {
                        request,
                        destination,
                    } => {
                        match self.enqueue_remote_backup(&vp_ctx, request, destination.clone()) {
                            Ok(()) => {
                                self.backup_dialog_prefilled = false;
                                self.record_confirmed_remote_backup(
                                    &destination.profile_id,
                                    &destination.remote_path,
                                    Some(&vp_ctx),
                                );
                            }
                            Err(_err) => {
                                dialog.confirming = false;
                                self.ui_app.backup_dialog = Some(dialog);
                            }
                        }
                        schedule = schedule.merge(RepaintSchedule::Immediate);
                    }
                }
            }

            vp_ctx.set_global_style(saved_style);
        });

        // Drain UI callbacks queued during `render_ui`.
        self.process_host_commands(ctx);

        // Apply RepaintSchedule from TroyUiApp (Zero-Waste when idle, ~30 FPS while active).
        if self.active_scan.is_some() || self.active_owner_index.is_some() {
            schedule = schedule.merge(RepaintSchedule::AfterMs(33));
        }
        match schedule {
            RepaintSchedule::None => {}
            RepaintSchedule::AfterMs(ms) => {
                ctx.request_repaint_after(Duration::from_millis(ms));
            }
            RepaintSchedule::Immediate => ctx.request_repaint(),
        }

        // Enforce close guard when background Copy/ZIP/Move/Delete tasks are still running,
        // without ever trapping the user (a second close request forces immediate cancel & close).
        if !window_open {
            if self.has_active_tasks() && !self.confirm_close_modal {
                self.visible = true;
                self.confirm_close_modal = true;
                self.close_modal_focus_pending = true;
                ctx.request_repaint();
            } else {
                self.close_and_cancel_all();
                Self::close_native_viewports(ctx);
                ctx.request_repaint();
                return;
            }
        }

        if self.confirm_close_modal {
            self.show_close_guard_modal(ctx, troy_vp);
        }
    }

    fn show_close_guard_modal(&mut self, ctx: &egui::Context, owner_vp: egui::ViewportId) {
        let active_count = self.active_task_count();
        if active_count == 0 {
            self.close_and_cancel_all();
            Self::close_native_viewports(ctx);
            ctx.request_repaint();
            return;
        }

        let mut modal_open = true;
        let mut keep_open = false;
        let mut cancel_and_close = false;

        let modal_builder = crate::ui_dialogs::Window::new_display(strings::close_active_tasks_title())
            .id(egui::Id::unique(CLOSE_MODAL_ID_SEED))
            .automation_key("modal.troy_close_active_tasks")
            .owner(owner_vp)
            .modal(true)
            .resizable(false)
            .default_width(480.0)
            .open(&mut modal_open);
        if self.close_modal_focus_pending {
            self.close_modal_focus_pending = false;
            modal_builder.focus_existing(ctx);
        }
        modal_builder.show(ctx, |ui| {
            ui.add_space(4.0);
            ui.label(strings::close_active_tasks_body(active_count));
            ui.add_space(12.0);
            crate::ui_widgets::dialog_actions(ui, |ui| {
                if ui
                    .button(strings::close_and_cancel_tasks_button())
                    .clicked()
                {
                    cancel_and_close = true;
                }
                if crate::ui_widgets::primary_action(ui, strings::close_keep_open_button())
                    .clicked()
                {
                    keep_open = true;
                }
            });
        });

        if cancel_and_close {
            self.close_and_cancel_all();
            Self::close_native_viewports(ctx);
            ctx.request_repaint();
        } else if keep_open || !modal_open {
            self.confirm_close_modal = false;
            self.close_modal_focus_pending = false;
            self.visible = true;
            ctx.request_repaint();
        }
    }

    fn compute_window_title(&self) -> String {
        let target_label = match &self.active_target {
            Some(target) if self.streamer_mode => target.endpoint.masked_label(),
            Some(target) => format!(
                "{} · {}",
                target.endpoint.protocol().badge(),
                target.endpoint.display_label()
            ),
            None => return QuasarTroyStrings.app_title().into_owned(),
        };
        strings::window_title_with_target(&target_label)
    }

    fn current_source_memory_key(&self) -> Option<String> {
        self.active_target
            .as_ref()
            .map(|t| t.endpoint.connection_memory_key())
    }

    fn apply_backup_prefs_to_dialog(&self, dialog: &mut troy_ui::BackupDialogState) {
        let Some(source_key) = self.current_source_memory_key() else {
            return;
        };
        let Some(saved) = self.backup_prefs.by_source.get(&source_key) else {
            return;
        };
        if saved.use_saved_connection {
            if let Some(ref pid) = saved.selected_profile_id {
                if let Some(entry) = self.catalog.iter().find(|e| e.id == *pid) {
                    dialog.use_saved_connection = true;
                    dialog.selected_profile_id = Some(pid.clone());
                    let path = if !saved.remote_path.trim().is_empty() {
                        saved.remote_path.clone()
                    } else if let Some(p) = self.backup_prefs.remote_path_by_profile.get(pid) {
                        p.clone()
                    } else {
                        entry.default_path.clone()
                    };
                    dialog.remote_path = path;
                    dialog.remote_entries.clear();
                    dialog.remote_browse_error = None;
                }
            }
        } else {
            dialog.use_saved_connection = false;
            if !saved.local_dir.trim().is_empty() {
                dialog.destination_dir = saved.local_dir.clone();
            }
        }
    }

    fn record_confirmed_local_backup(&mut self, dest_dir: &Path) {
        let Some(source_key) = self.current_source_memory_key() else {
            return;
        };
        self.backup_prefs.by_source.insert(
            source_key,
            BackupSourceChoice {
                use_saved_connection: false,
                selected_profile_id: None,
                remote_path: String::new(),
                local_dir: dest_dir.to_string_lossy().into_owned(),
            },
        );
        let _ = crate::storage::save(TROY_BACKUP_PREFS_FILE, &self.backup_prefs);
    }

    fn record_confirmed_remote_backup(
        &mut self,
        profile_id: &str,
        remote_path: &str,
        ctx: Option<&egui::Context>,
    ) {
        let clean_path = remote_path.trim().to_string();
        if !profile_id.trim().is_empty() && !clean_path.is_empty() {
            self.backup_prefs
                .remote_path_by_profile
                .insert(profile_id.to_string(), clean_path.clone());
        }
        if let Some(source_key) = self.current_source_memory_key() {
            self.backup_prefs.by_source.insert(
                source_key,
                BackupSourceChoice {
                    use_saved_connection: true,
                    selected_profile_id: Some(profile_id.to_string()),
                    remote_path: clean_path,
                    local_dir: String::new(),
                },
            );
        }
        let _ = crate::storage::save(TROY_BACKUP_PREFS_FILE, &self.backup_prefs);
        self.rebuild_destination_picker(ctx);
    }

    fn rebuild_destination_picker(&mut self, ctx: Option<&egui::Context>) {
        let repaint = ctx.map(|c| {
            let wake = c.clone();
            Arc::new(move || wake.request_repaint()) as Arc<dyn Fn() + Send + Sync>
        });
        let browser = Arc::new(DefaultRemoteBrowser::with_hooks(build_browse_hooks(
            self.ssh_session_resolver.clone(),
            self.ssh_transport.clone(),
        )));
        let mut catalog_with_paths = self.catalog.clone();
        for entry in &mut catalog_with_paths {
            if let Some(saved_path) = self.backup_prefs.remote_path_by_profile.get(&entry.id) {
                if !saved_path.trim().is_empty() {
                    entry.default_path = saved_path.clone();
                }
            }
        }
        let picker = Arc::new(QuasarDestinationPicker::with_browser(
            catalog_with_paths,
            self.streamer_mode,
            self.streamer_cfg,
            self.secret_resolver.clone(),
            browser,
            repaint,
        ));
        self.ui_app.host_config.destination_picker =
            Some(Arc::new(SharedDestinationPicker(Arc::clone(&picker))));
        self.picker = Some(picker);
    }

    fn cancel_active_scan(&mut self) {
        if let Some(handle) = self.active_scan.take() {
            handle.cancel.cancel();
            self.ui_app.state.cancel_scan(handle.session_id);
        }
    }

    fn ensure_task_queue_with_repaint(&mut self, ctx: &egui::Context) -> &TaskQueueManager {
        let mgr = self.ui_app.ensure_task_queue();
        let wake = ctx.clone();
        mgr.set_repaint_callback(Arc::new(move || {
            wake.request_repaint();
        }));
        mgr
    }

    fn enqueue_remote_delete(&mut self, ctx: &egui::Context) {
        let Some(backend) = self.active_backend_slot.get() else {
            return;
        };
        let items = self.ui_app.state.collector.staged_paths_with_sizes();
        if items.is_empty() {
            return;
        }
        let scope = Some(backend.backend_label().to_string());
        let task_id = self
            .ensure_task_queue_with_repaint(ctx)
            .enqueue_delete_with_backend(items, DeleteMode::Permanent, scope, backend);
        self.clear_preview_cache();
        self.ui_app.state.collector.lock_entries_for_task(task_id);
        self.ui_app.state.collector.cancel_delete();
        self.ui_app.state.collector.clear_delete_cancelled_flash();
        self.ui_app.state.clock.motion.set_rolling_bytes(0.0);
        self.ui_app.task_queue_expanded = true;
    }

    fn enqueue_cross_protocol_to_local(&mut self, ctx: &egui::Context, req: BackupRequest) {
        let Some(source_backend) = self.active_backend_slot.get() else {
            return;
        };
        let dest_endpoint = QuasarEndpoint::Local {
            root_path: req.destination_dir.clone(),
        };
        let local_dest = Arc::new(QuasarStorageOpsBackend::new(
            dest_endpoint,
            Arc::new(LocalStorageOpsBackend::new()),
            self.streamer_mode,
            None,
        ));
        let task_id = {
            let queue = self.ensure_task_queue_with_repaint(ctx);
            CrossProtocolTransferEngine::enqueue_backup_task(
                queue,
                source_backend,
                local_dest,
                req,
            )
        };
        self.ui_app.state.collector.lock_entries_for_task(task_id);
        self.ui_app.state.clock.motion.set_rolling_bytes(0.0);
        self.ui_app.task_queue_expanded = true;
        let msg = self
            .ui_app
            .host_config
            .strings
            .toast_backup_queued()
            .into_owned();
        self.ui_app.state.set_toast(ToastMessage::info(msg));
    }

    fn enqueue_remote_backup(
        &mut self,
        ctx: &egui::Context,
        mut request: BackupRequest,
        selection: RemoteDestinationSelection,
    ) -> Result<(), String> {
        let Some(picker) = self.picker.as_ref() else {
            let err = "Destination picker is unavailable".to_string();
            self.ui_app.state.set_toast(ToastMessage::error(err.clone()));
            return Err(err);
        };
        let resolved: RemoteDestination = match picker.resolve_destination(&selection) {
            Ok(d) => d,
            Err(err) => {
                self.ui_app.state.set_toast(ToastMessage::error(err.clone()));
                return Err(err);
            }
        };

        let source_backend = match self.active_backend_slot.get() {
            Some(b) => b,
            None => Arc::new(QuasarStorageOpsBackend::new(
                QuasarEndpoint::Local {
                    root_path: PathBuf::from("."),
                },
                Arc::new(LocalStorageOpsBackend::new()),
                self.streamer_mode,
                None,
            )),
        };

        let matching_handles = self.active_handles.as_ref().filter(|h| {
            h.matches(&resolved.endpoint, hash_audit_auth(&resolved.auth))
        });
        let dest_backend = match build_storage_backend_with_handles(
            &resolved.endpoint,
            &resolved.auth,
            self.streamer_mode,
            &self.reveal_tx,
            self.ssh_session_resolver.as_ref(),
            &self.ssh_transport,
            matching_handles,
        ) {
            Ok(b) => b,
            Err(err) => {
                self.ui_app.state.set_toast(ToastMessage::error(err.clone()));
                return Err(err);
            }
        };

        // Ensure request destination_dir matches the resolved remote target path.
        if !resolved.remote_path.trim().is_empty() {
            let dest_path = if resolved.endpoint.protocol().is_posix_remote() {
                resolved.remote_path.replace('\\', "/")
            } else {
                resolved.remote_path.clone()
            };
            request.destination_dir = PathBuf::from(&dest_path);
        }

        let task_id = {
            let queue = self.ensure_task_queue_with_repaint(ctx);
            CrossProtocolTransferEngine::enqueue_backup_task(
                queue,
                source_backend,
                dest_backend,
                request,
            )
        };
        self.ui_app.state.collector.lock_entries_for_task(task_id);
        self.ui_app.state.clock.motion.set_rolling_bytes(0.0);
        self.ui_app.task_queue_expanded = true;
        Ok(())
    }

    fn process_host_commands(&mut self, ctx: &egui::Context) {
        let drained: Vec<HostUiCommand> = self
            .commands
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();

        for cmd in drained {
            match cmd {
                HostUiCommand::RescanPath { path, is_admin } => {
                    if let Some(cur) = self.active_target.clone() {
                        if path.as_os_str().is_empty() {
                            self.switch_scan_target(ctx, cur, is_admin);
                        } else {
                            let (next_ep, next_path) = endpoint_with_path(&cur.endpoint, &path);
                            let mut next =
                                AuditTarget::new(next_ep, next_path, self.streamer_mode);
                            next.auth = cur.auth;
                            next.live_ssh = cur.live_ssh;
                            self.switch_scan_target(ctx, next, is_admin);
                        }
                    }
                }
                HostUiCommand::NavigateParent => {
                    if let Some(cur) = self.active_target.clone() {
                        if let Some((parent_ep, parent_path)) = endpoint_parent(&cur.endpoint) {
                            let mut next =
                                AuditTarget::new(parent_ep, parent_path, self.streamer_mode);
                            next.auth = cur.auth;
                            next.live_ssh = cur.live_ssh;
                            self.switch_scan_target(ctx, next, false);
                        }
                    }
                }
                HostUiCommand::NavigateRoot => {
                    if let Some(cur) = self.active_target.clone() {
                        if let Some((root_ep, root_path)) = endpoint_root(&cur.endpoint) {
                            let mut next =
                                AuditTarget::new(root_ep, root_path, self.streamer_mode);
                            next.auth = cur.auth;
                            next.live_ssh = cur.live_ssh;
                            self.switch_scan_target(ctx, next, false);
                        }
                    }
                }
                HostUiCommand::StopAndShowPartial(session_id) => {
                    if let Some(ref handle) = self.active_scan {
                        if handle.session_id == session_id {
                            handle.cancel.stop_and_show_partial();
                        }
                    }
                }
                HostUiCommand::RequestIndexOwners => {
                    self.start_deferred_owner_indexing(ctx);
                }
                HostUiCommand::RetryFailedDelete { paths } => {
                    if !paths.is_empty() {
                        let items: Vec<(PathBuf, u64)> = paths.into_iter().map(|p| (p, 0)).collect();
                        let is_remote = self
                            .active_target
                            .as_ref()
                            .is_some_and(|t| !matches!(t.endpoint, QuasarEndpoint::Local { .. }));
                        let task_id = if is_remote {
                            self.active_backend_slot.get().map(|backend| {
                                let scope = Some(backend.backend_label().to_string());
                                self.ensure_task_queue_with_repaint(ctx)
                                    .enqueue_delete_with_backend(
                                        items,
                                        DeleteMode::Permanent,
                                        scope,
                                        backend,
                                    )
                            })
                        } else {
                            let mode = self.ui_app.delete_mode;
                            let policy = Arc::clone(&self.ui_app.services.policy);
                            let trash = Arc::clone(&self.ui_app.services.trash);
                            Some(
                                self.ensure_task_queue_with_repaint(ctx)
                                    .enqueue_delete(items, mode, policy, trash),
                            )
                        };
                        if let Some(task_id) = task_id {
                            self.clear_preview_cache();
                            self.ui_app.state.collector.lock_entries_for_task(task_id);
                            self.ui_app.state.clock.motion.set_rolling_bytes(0.0);
                            self.ui_app.task_queue_expanded = true;
                        }
                    }
                }
                HostUiCommand::RemoteBackupConfirm {
                    request,
                    destination,
                } => {
                    let _ = self.enqueue_remote_backup(ctx, request, destination);
                }
            }
        }
    }

    fn switch_scan_target(&mut self, ctx: &egui::Context, target: AuditTarget, is_admin: bool) {
        self.cancel_active_scan();
        self.cancel_active_owner_index();
        self.clear_preview_cache();
        self.ui_app.host_config.source_info = Some(target.endpoint.to_host_source_info());
        if let Ok(handles) = self.ensure_protocol_handles(&target.endpoint, &target.auth) {
            if let Ok(backend) = build_storage_backend_with_handles(
                &target.endpoint,
                &target.auth,
                self.streamer_mode,
                &self.reveal_tx,
                self.ssh_session_resolver.as_ref(),
                &self.ssh_transport,
                handles.as_ref(),
            ) {
                self.active_backend_slot.set(Some(backend));
            }
        }
        self.active_target = Some(target.clone());
        self.spawn_scan_worker(ctx, target, is_admin);
        ctx.request_repaint();
    }

    fn cancel_active_owner_index(&mut self) {
        if let Some(handle) = self.active_owner_index.take() {
            handle.cancel.store(true, Ordering::Release);
        }
    }

    fn start_deferred_owner_indexing(&mut self, ctx: &egui::Context) {
        if self.active_owner_index.is_some() {
            return;
        }
        let Some(tree) = self.ui_app.state.tree.clone() else {
            return;
        };
        self.ui_app.state.owner_indexing = true;
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        let _ = thread::Builder::new()
            .name("troy-audit-owners".into())
            .spawn(move || {
                let mut owned_tree = tree;
                if let Some((owners, node_owners)) =
                    index_tree_owners(&owned_tree, &worker_cancel)
                {
                    owned_tree.set_owner_table(owners, node_owners);
                    let _ = tx.send(owned_tree);
                }
                wake.request_repaint();
            });
        self.active_owner_index = Some(ActiveOwnerIndexHandle {
            cancel,
            result_rx: rx,
        });
    }

    fn poll_owner_index(&mut self, ctx: &egui::Context) {
        let result = match self.active_owner_index.as_ref() {
            Some(handle) => handle.result_rx.try_recv(),
            None => return,
        };
        match result {
            Ok(updated_tree) => {
                self.active_owner_index = None;
                self.ui_app.state.owner_indexing = false;
                self.ui_app.state.owner_totals = updated_tree.owner_byte_totals();
                self.ui_app.state.tree = Some(updated_tree);
                self.ui_app.state.tree_revision = self.ui_app.state.tree_revision.wrapping_add(1);
                ctx.request_repaint();
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.active_owner_index = None;
                self.ui_app.state.owner_indexing = false;
            }
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }

    fn spawn_scan_worker(&mut self, ctx: &egui::Context, target: AuditTarget, is_admin: bool) {
        let label = if self.streamer_mode {
            target.endpoint.masked_label()
        } else {
            target.endpoint.display_label()
        };
        let target_path_buf = if target.endpoint.protocol().is_posix_remote() {
            PathBuf::from(target.target_path.replace('\\', "/"))
        } else {
            PathBuf::from(&target.target_path)
        };
        let session_id = self.ui_app.state.start_scan(
            target_path_buf.clone(),
            label,
            is_admin,
            0.0,
            false,
        );

        let cancel = CancellationToken::new();
        let worker_cancel = cancel.clone();
        let (event_tx, event_rx) = crossbeam_channel::unbounded();
        let (result_tx, result_rx) = mpsc::channel();
        let wake_ctx = ctx.clone();
        let ssh_resolver = self.ssh_session_resolver.clone();
        let ssh_transport = self.ssh_transport.clone();
        let shared_handles = self.active_handles.clone();
        let tail_label = QuasarTroyStrings.marker_smaller_items().into_owned();

        let _ = thread::Builder::new()
            .name(format!("troy-audit-scan-{session_id}"))
            .spawn(move || {
                let outcome = run_target_scan(
                    session_id,
                    &target,
                    is_admin,
                    &tail_label,
                    &worker_cancel,
                    &event_tx,
                    ssh_resolver.as_ref(),
                    &ssh_transport,
                    shared_handles.as_ref(),
                );
                let _ = result_tx.send(outcome);
                wake_ctx.request_repaint();
            });

        self.active_scan = Some(ActiveScanHandle {
            session_id,
            cancel,
            event_rx,
            result_rx,
        });
    }

    fn poll_scan_events(&mut self, ctx: &egui::Context) {
        let Some(ref handle) = self.active_scan else {
            return;
        };
        let session_id = handle.session_id;
        let mut received_any = false;
        while let Ok(ev) = handle.event_rx.try_recv() {
            self.ui_app.state.on_scan_event(ev);
            received_any = true;
        }
        // Detect if user cancelled the scan via the Scanning UI's Cancel button.
        let still_tracked = self
            .ui_app
            .state
            .active_scans
            .iter()
            .any(|s| s.id == session_id);
        if !still_tracked && !handle.cancel.is_cancelled() {
            handle.cancel.cancel();
        }

        match handle.result_rx.try_recv() {
            Ok(ScanWorkerOutcome::Completed(tree)) => {
                self.active_scan = None;
                self.sync_resolved_remote_root(&tree.root_path);
                if let Some(ep) = self.active_target.as_ref().map(|t| t.endpoint.clone()) {
                    self.log_remote_target(
                        &ep,
                        false,
                        format!(
                            "Disk Auditor scan completed ({})",
                            tree.root_path.display()
                        ),
                    );
                }
                self.ui_app.state.complete_scan_with_tree(session_id, tree);
                ctx.request_repaint();
            }
            Ok(ScanWorkerOutcome::Cancelled) => {
                self.active_scan = None;
                self.ui_app.state.cancel_scan(session_id);
                ctx.request_repaint();
            }
            Ok(ScanWorkerOutcome::Error(message)) => {
                self.active_scan = None;
                if let Some(ep) = self.active_target.as_ref().map(|t| t.endpoint.clone()) {
                    self.log_remote_target(&ep, true, message.clone());
                }
                self.ui_app.state.on_scan_event(ScanStreamEvent::Error {
                    request_id: session_id,
                    kind: ScanErrorKind::Io,
                    message,
                });
                ctx.request_repaint();
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.active_scan = None;
                self.ui_app.state.cancel_scan(session_id);
            }
            Err(mpsc::TryRecvError::Empty) => {
                if received_any {
                    ctx.request_repaint();
                }
            }
        }
    }

    fn sync_resolved_remote_root(&mut self, resolved_path: &Path) {
        let resolved_str = resolved_path.to_string_lossy().replace('\\', "/");
        if resolved_str.trim().is_empty() {
            return;
        }
        let updated_target = if let Some(cur) = self.active_target.as_mut() {
            let is_ssh_or_sftp = matches!(
                cur.endpoint,
                QuasarEndpoint::Ssh { .. } | QuasarEndpoint::Sftp { .. }
            );
            if is_ssh_or_sftp && cur.target_path != resolved_str {
                let (next_ep, next_path) = endpoint_with_path(&cur.endpoint, resolved_path);
                cur.endpoint = next_ep;
                cur.target_path = next_path;
                cur.source_scope = if self.streamer_mode {
                    cur.endpoint.masked_label()
                } else {
                    cur.endpoint.display_label()
                };
                Some(cur.clone())
            } else {
                None
            }
        } else {
            None
        };
        if let Some(target) = updated_target {
            self.ui_app.host_config.source_info = Some(target.endpoint.to_host_source_info());
            let handles = self.active_handles.as_ref().filter(|h| {
                h.matches(&target.endpoint, hash_audit_auth(&target.auth))
            });
            if let Ok(backend) = build_storage_backend_with_handles(
                &target.endpoint,
                &target.auth,
                self.streamer_mode,
                &self.reveal_tx,
                self.ssh_session_resolver.as_ref(),
                &self.ssh_transport,
                handles,
            ) {
                self.active_backend_slot.set(Some(backend));
            }
        }
    }

    

    

    
}

#[allow(clippy::too_many_arguments)]
fn run_target_scan(
    session_id: u64,
    target: &AuditTarget,
    is_admin: bool,
    tail_label: &str,
    cancel: &CancellationToken,
    event_tx: &crossbeam_channel::Sender<ScanStreamEvent>,
    ssh_resolver: Option<&SshSessionResolver>,
    ssh_transport: &crate::run_on_hosts::TransportContext,
    shared_handles: Option<&ActiveProtocolHandles>,
) -> ScanWorkerOutcome {
    let root_path = if target.endpoint.protocol().is_posix_remote() {
        PathBuf::from(target.target_path.replace('\\', "/"))
    } else {
        PathBuf::from(&target.target_path)
    };

    let stream_cfg = |source_kind: SourceKind, root: PathBuf| StreamScanConfig {
        request_id: session_id,
        root_path: root,
        source_kind,
        soft_node_cap: DEFAULT_SOFT_NODE_CAP,
        tail_label: tail_label.to_string(),
        progress_interval: Duration::from_millis(33),
        snapshot_interval: Duration::from_millis(180),
    };

    match &target.endpoint {
        QuasarEndpoint::Local { root_path: ep_root } => {
            let scan_root = if target.target_path.is_empty() {
                ep_root.clone()
            } else {
                root_path
            };
            let driver = LocalSmbScanDriver::new_local(scan_root.clone(), is_admin, false)
                .with_request_id(session_id);
            match driver.scan_os(&scan_root, cancel, Some(event_tx)) {
                Ok(mut res) => {
                    if res.tree.protocol_badge.is_none() {
                        res.tree.protocol_badge = Some(strings::protocol_mode_local().to_string());
                    }
                    ScanWorkerOutcome::Completed(res.tree)
                }
                Err(ScanError::Cancelled) => ScanWorkerOutcome::Cancelled,
                Err(err) => ScanWorkerOutcome::Error(err.to_string()),
            }
        }
        QuasarEndpoint::Smb {
            share_root,
            mount_path,
            is_active_lease,
            ..
        } => {
            let scan_root = if target.target_path.is_empty() {
                mount_path.clone()
            } else {
                root_path
            };
            let lease = SmbLeaseContext {
                is_active_lease: *is_active_lease,
                share_root: share_root.clone(),
            };
            if let Err(err) = lease.ensure_accessible(&scan_root, &target.auth) {
                return ScanWorkerOutcome::Error(err);
            }
            let driver =
                LocalSmbScanDriver::new_smb(target.endpoint.clone()).with_request_id(session_id);
            match driver.scan_os(&scan_root, cancel, Some(event_tx)) {
                Ok(mut res) => {
                    res.tree.protocol_badge = Some(strings::protocol_mode_smb_network().to_string());
                    ScanWorkerOutcome::Completed(res.tree)
                }
                Err(ScanError::Cancelled) => ScanWorkerOutcome::Cancelled,
                Err(err) => ScanWorkerOutcome::Error(err.to_string()),
            }
        }
        QuasarEndpoint::Ssh {
            root_path: ep_root,
            allow_exec,
            ..
        } => {
            let (exec_transport, factory) = match shared_handles {
                Some(ActiveProtocolHandles::Ssh { exec, factory, .. }) => {
                    (Arc::clone(exec), Arc::clone(factory))
                }
                _ => {
                    let Some(session) = synthesize_ssh_session(&target.endpoint, ssh_resolver)
                    else {
                        return ScanWorkerOutcome::Error("Invalid SSH target endpoint".to_string());
                    };
                    let (password, passphrase) = extract_ssh_secrets(&target.auth);
                    build_hybrid_ssh_transports(
                        session,
                        password,
                        passphrase,
                        ssh_transport.clone(),
                    )
                }
            };
            let driver = SshScanDriver::for_scan(
                (*allow_exec).then_some(exec_transport),
                factory,
                target.live_ssh.as_ref(),
            );
            let mut scan_root = if target.target_path.is_empty() {
                PathBuf::from(ep_root)
            } else {
                root_path
            };
            if let Some(resolved) = driver.resolve_root_if_home_alias(&scan_root, cancel) {
                scan_root = PathBuf::from(resolved);
            }
            if cancel.is_stopping() {
                return ScanWorkerOutcome::Cancelled;
            }
            let cfg = stream_cfg(SourceKind::CloudRemote, scan_root);
            match run_scan_driver(&driver, cfg, cancel, Some(event_tx), None) {
                Ok(mut res) => {
                    if let Some(resolved) = driver.resolved_root() {
                        if res.tree.root_path.to_string_lossy() != resolved {
                            res.tree.root_path = PathBuf::from(resolved);
                        }
                    }
                    ScanWorkerOutcome::Completed(res.tree)
                }
                Err(ScanError::Cancelled) => ScanWorkerOutcome::Cancelled,
                Err(err) => ScanWorkerOutcome::Error(err.to_string()),
            }
        }
        QuasarEndpoint::Sftp {
            root_path: ep_root, ..
        } => {
            let factory = match shared_handles {
                Some(ActiveProtocolHandles::Ssh { factory, .. }) => Arc::clone(factory),
                _ => {
                    let Some(session) = synthesize_ssh_session(&target.endpoint, ssh_resolver)
                    else {
                        return ScanWorkerOutcome::Error(
                            "Invalid SFTP target endpoint".to_string(),
                        );
                    };
                    let (password, passphrase) = extract_ssh_secrets(&target.auth);
                    build_hybrid_ssh_transports(
                        session,
                        password,
                        passphrase,
                        ssh_transport.clone(),
                    )
                    .1
                }
            };
            let driver = SftpScanDriver::for_scan(factory, target.live_ssh.as_ref());
            let mut scan_root = if target.target_path.is_empty() {
                PathBuf::from(ep_root)
            } else {
                root_path
            };
            if let Some(resolved) = driver.resolve_root_if_home_alias(&scan_root, cancel) {
                scan_root = PathBuf::from(resolved);
            }
            if cancel.is_stopping() {
                return ScanWorkerOutcome::Cancelled;
            }
            let cfg = stream_cfg(SourceKind::CloudRemote, scan_root);
            match run_scan_driver(&driver, cfg, cancel, Some(event_tx), None) {
                Ok(mut res) => {
                    if let Some(resolved) = driver.resolved_root() {
                        if res.tree.root_path.to_string_lossy() != resolved {
                            res.tree.root_path = PathBuf::from(resolved);
                        }
                    }
                    ScanWorkerOutcome::Completed(res.tree)
                }
                Err(ScanError::Cancelled) => ScanWorkerOutcome::Cancelled,
                Err(err) => ScanWorkerOutcome::Error(err.to_string()),
            }
        }
        QuasarEndpoint::Ftp {
            root_path: ep_root, ..
        } => {
            let driver = match shared_handles {
                Some(ActiveProtocolHandles::Ftp { pool, .. }) => {
                    FtpScanDriver::with_pool(Arc::clone(pool))
                }
                _ => {
                    let cfg_ftp =
                        match FtpAuditConfig::from_endpoint(&target.endpoint, &target.auth) {
                            Ok(c) => c,
                            Err(err) => return ScanWorkerOutcome::Error(err),
                        };
                    FtpScanDriver::new(cfg_ftp)
                }
            };
            let scan_root = if target.target_path.is_empty() {
                PathBuf::from(ep_root)
            } else {
                root_path
            };
            let cfg = stream_cfg(SourceKind::CloudRemote, scan_root);
            match run_scan_driver(&driver, cfg, cancel, Some(event_tx), None) {
                Ok(res) => ScanWorkerOutcome::Completed(res.tree),
                Err(ScanError::Cancelled) => ScanWorkerOutcome::Cancelled,
                Err(err) => ScanWorkerOutcome::Error(err.to_string()),
            }
        }
        QuasarEndpoint::S3 { prefix, .. } => {
            let scan_root = if target.target_path.is_empty() {
                PathBuf::from(prefix)
            } else {
                root_path
            };
            let driver = match shared_handles {
                Some(ActiveProtocolHandles::S3 { backend, .. }) => {
                    backend.create_scan_driver(&scan_root.to_string_lossy())
                }
                _ => {
                    let cfg_s3 =
                        match S3AuditConfig::from_endpoint(&target.endpoint, target.auth.clone()) {
                            Ok(c) => c,
                            Err(err) => return ScanWorkerOutcome::Error(err.to_string()),
                        };
                    S3ScanDriver::new(cfg_s3)
                }
            };
            let cfg = stream_cfg(SourceKind::CloudRemote, scan_root);
            match run_scan_driver(&driver, cfg, cancel, Some(event_tx), None) {
                Ok(res) => ScanWorkerOutcome::Completed(res.tree),
                Err(ScanError::Cancelled) => ScanWorkerOutcome::Cancelled,
                Err(err) => ScanWorkerOutcome::Error(err.to_string()),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 20-thread-safe unit & 6-language x 75–175% DPI headless UI tests
// ---------------------------------------------------------------------------


